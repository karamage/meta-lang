//! Dependency-free multi-language symbol extraction, formatter-invariant
//! signature normalization, and `@meta-label` protected section hashing.
//!
//! Supports Rust, TypeScript/JavaScript, Python, Go, and C/C++.
//! Signatures are normalized so `rustfmt`/`prettier`/`gofmt`/`ruff` wrapping
//! never causes spurious lock drift, while parameter/return type changes do.
//! `@meta-label <tag>` anchors hash the comment-stripped tokens of the
//! enclosing block or immediately following declaration.

use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::lock;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SymbolInfo {
    pub file: String,
    pub name: String,
    pub kind: &'static str,
    pub public: bool,
    pub line: usize,
    pub signature: String,
    pub signature_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LabelInfo {
    pub file: String,
    pub tag: String,
    pub line: usize,
    pub end_line: usize,
    pub scope_hash: String,
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("static symbol regex"))
}

/// Normalize a declaration signature so cosmetic whitespace and trailing
/// commas do not alter its hash, while string literals and semantic tokens
/// remain exact.
pub fn normalize_signature(raw: &str) -> String {
    let mut tokens = Vec::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // Skip line comments inside multiline signatures
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // Preserve string literals verbatim
        if c == '"' || c == '\'' {
            let quote = c;
            let mut s = String::new();
            s.push(quote);
            i += 1;
            while i < chars.len() {
                let ch = chars[i];
                s.push(ch);
                i += 1;
                if ch == '\\' && i < chars.len() {
                    s.push(chars[i]);
                    i += 1;
                    continue;
                }
                if ch == quote {
                    break;
                }
            }
            tokens.push(s);
            continue;
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            let mut w = String::new();
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                w.push(chars[i]);
                i += 1;
            }
            tokens.push(w);
            continue;
        }
        // Two-character operators commonly appearing in signatures
        if i + 1 < chars.len() {
            let two: String = [c, chars[i + 1]].iter().collect();
            if matches!(
                two.as_str(),
                "->" | "=>" | "::" | ".." | "&&" | "||" | "!=" | "==" | "<=" | ">="
            ) {
                tokens.push(two);
                i += 2;
                continue;
            }
        }
        tokens.push(c.to_string());
        i += 1;
    }

    // Strip cosmetic trailing commas before `)` / `]` / `>` (except single-element tuples `(T,)`)
    let mut cleaned = Vec::with_capacity(tokens.len());
    for idx in 0..tokens.len() {
        if tokens[idx] == "," {
            if let Some(next) = tokens.get(idx + 1) {
                if matches!(next.as_str(), ")" | "]" | ">") {
                    let prev_prev = idx.checked_sub(2).and_then(|p| tokens.get(p));
                    if next == ")" && prev_prev.map(String::as_str) == Some("(") {
                        cleaned.push(tokens[idx].clone());
                    }
                    continue;
                }
            }
        }
        cleaned.push(tokens[idx].clone());
    }

    let mut out = String::new();
    for (idx, tok) in cleaned.iter().enumerate() {
        if idx > 0 {
            let prev = cleaned[idx - 1].as_str();
            let cur = tok.as_str();
            let no_space = matches!(prev, "(" | "[" | "<" | "::" | "." | "&" | "*" | "!" | "@")
                || matches!(cur, ")" | "]" | ">" | "," | ";" | ":" | "::" | "." | "(")
                    && !(prev == "fn" || prev == "if" || prev == "for" || prev == "while");
            if !no_space {
                out.push(' ');
            }
        }
        out.push_str(tok);
    }
    out
}

/// Hash comment-stripped tokens of a code section (length-prefixed tokens
/// prevent boundary collisions).
pub fn hash_code_tokens(code: &str, ext: &str) -> String {
    let stripped = strip_comments(code, ext);
    let mut buf = Vec::with_capacity(stripped.len());
    for word in stripped.split_whitespace() {
        buf.extend_from_slice(&(word.len() as u64).to_le_bytes());
        buf.extend_from_slice(word.as_bytes());
    }
    lock::hash_bytes(&buf)
}

pub fn strip_comments(src: &str, ext: &str) -> String {
    let hash_comments = matches!(
        ext,
        "py" | "pyi" | "sh" | "bash" | "zsh" | "rb" | "yaml" | "yml" | "toml"
    );
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // String literals stay intact
        if c == '"' || c == '\'' || c == '`' {
            let q = c;
            out.push(q);
            i += 1;
            while i < chars.len() {
                let ch = chars[i];
                out.push(ch);
                i += 1;
                if ch == '\\' && i < chars.len() {
                    out.push(chars[i]);
                    i += 1;
                    continue;
                }
                if ch == q {
                    break;
                }
            }
            continue;
        }
        if hash_comments && c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if !hash_comments && c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if !hash_comments && c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Extract declarations (functions, methods, structs/classes, traits/interfaces,
/// enums, type aliases) and normalized signatures from a source file.
pub fn extract_symbols(path: &str, text: &str) -> Vec<SymbolInfo> {
    let ext = path.rsplit('.').next().unwrap_or("");
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    match ext {
        "rs" => extract_rust(path, &lines, &mut out),
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => {
            extract_ts_js(path, &lines, &mut out)
        }
        "py" | "pyi" => extract_python(path, &lines, &mut out),
        "go" => extract_go(path, &lines, &mut out),
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" => extract_c(path, &lines, &mut out),
        "java" | "kt" | "kts" | "scala" => extract_jvm(path, &lines, &mut out),
        _ => {}
    }
    out
}

/// Collect a declaration header across up to 24 lines, tracking `(...)`, `<...>`,
/// `[...]` and string literals so `{` inside TS object-type parameters or `where`
/// clauses does not prematurely truncate the signature.
fn collect_header(lines: &[&str], start: usize, stop_chars: &[char]) -> String {
    let mut buf = String::new();
    let max_end = (start + 24).min(lines.len());
    let mut paren: i32 = 0;
    let mut bracket: i32 = 0;
    let mut angle: i32 = 0;
    let mut in_str: Option<char> = None;

    for line in &lines[start..max_end] {
        let chars: Vec<char> = line.trim().chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let ch = chars[i];
            if let Some(q) = in_str {
                buf.push(ch);
                if ch == '\\' && i + 1 < chars.len() {
                    i += 1;
                    buf.push(chars[i]);
                } else if ch == q {
                    in_str = None;
                }
                i += 1;
                continue;
            }
            if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
                break;
            }
            if ch == '"' || ch == '\'' {
                in_str = Some(ch);
                buf.push(ch);
                i += 1;
                continue;
            }
            if paren == 0 && bracket == 0 && angle == 0 && stop_chars.contains(&ch) {
                return buf;
            }
            match ch {
                '(' => paren += 1,
                ')' => paren = (paren - 1).max(0),
                '[' => bracket += 1,
                ']' => bracket = (bracket - 1).max(0),
                '<' => angle += 1,
                '>' => {
                    // Don't treat `->` or `=>` as closing `<`
                    let prev = i.checked_sub(1).map(|p| chars[p]);
                    if !matches!(prev, Some('-') | Some('=')) {
                        angle = (angle - 1).max(0);
                    }
                }
                _ => {}
            }
            buf.push(ch);
            i += 1;
        }
        buf.push(' ');
    }
    buf
}

fn push_sym(
    out: &mut Vec<SymbolInfo>,
    path: &str,
    name: String,
    kind: &'static str,
    public: bool,
    line: usize,
    raw_sig: &str,
) {
    let signature = normalize_signature(raw_sig);
    let signature_hash = lock::hash_bytes(signature.as_bytes());
    out.push(SymbolInfo {
        file: path.to_string(),
        name,
        kind,
        public,
        line,
        signature,
        signature_hash,
    });
}

fn count_code_braces(line: &str, ext: &str) -> (i32, i32) {
    let stripped = strip_comments(line, ext);
    let mut opens = 0i32;
    let mut closes = 0i32;
    let mut in_str: Option<char> = None;
    let chars: Vec<char> = stripped.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = in_str {
            if c == '\\' && i + 1 < chars.len() {
                i += 2;
                continue;
            }
            if c == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if c == '"' || (c == '\'' && ext != "rs") || c == '`' {
            in_str = Some(c);
            i += 1;
            continue;
        }
        if c == '{' {
            opens += 1;
        } else if c == '}' {
            closes += 1;
        }
        i += 1;
    }
    (opens, closes)
}

fn extract_rust(path: &str, lines: &[&str], out: &mut Vec<SymbolInfo>) {
    static DECL: OnceLock<Regex> = OnceLock::new();
    static IMPL: OnceLock<Regex> = OnceLock::new();
    let decl = re(
        &DECL,
        r"^\s*(pub(?:\([^)]*\))?\s+)?(?:(?:async|unsafe|const|extern(?:\s+\x22[^\x22]*\x22)?)\s+)*(fn|struct|enum|trait|type)\s+([A-Za-z_][A-Za-z0-9_]*)",
    );
    let impl_re = re(
        &IMPL,
        r"^\s*(?:unsafe\s+)?impl(?:<[^>]*>)?\s+(?:[A-Za-z_][A-Za-z0-9_:<>]*\s+for\s+)?([A-Za-z_][A-Za-z0-9_]*)",
    );
    let mut in_cfg_test = false;
    let mut cfg_saw_brace = false;
    let mut cfg_depth: i32 = 0;
    let mut brace_depth: i32 = 0;
    // Stack of `(impl_type_name, depth_at_impl_entry)`
    let mut impl_stack: Vec<(String, i32)> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let (opens, closes) = count_code_braces(line, "rs");
        if trimmed.starts_with("#[cfg(test)]") {
            in_cfg_test = true;
            cfg_saw_brace = false;
            cfg_depth = 0;
            continue;
        }
        if in_cfg_test {
            if trimmed.starts_with("#[") || trimmed.is_empty() {
                continue;
            }
            if opens > 0 {
                cfg_saw_brace = true;
            }
            cfg_depth += opens - closes;
            if (cfg_saw_brace && cfg_depth <= 0) || (!cfg_saw_brace && trimmed.ends_with(';')) {
                in_cfg_test = false;
            }
            continue;
        }

        if let Some(cap) = impl_re.captures(line) {
            let ty = cap[1].to_string();
            impl_stack.push((ty, brace_depth));
        }

        if let Some(cap) = decl.captures(line) {
            let vis = cap.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            let public = vis == "pub";
            let raw_kind = cap.get(2).map(|m| m.as_str()).unwrap_or("");
            let base_name = cap[3].to_string();
            let (name, kind) = if raw_kind == "fn" {
                if let Some((ty, entry_d)) = impl_stack.last() {
                    if brace_depth > *entry_d {
                        (format!("{ty}::{base_name}"), "method")
                    } else {
                        (base_name, "fn")
                    }
                } else {
                    (base_name, "fn")
                }
            } else {
                let k = match raw_kind {
                    "struct" => "struct",
                    "enum" => "enum",
                    "trait" => "trait",
                    _ => "type",
                };
                (base_name, k)
            };
            let raw = collect_header(lines, idx, &['{', ';']);
            push_sym(out, path, name, kind, public, idx + 1, &raw);
        }

        brace_depth = (brace_depth + opens - closes).max(0);
        while let Some(&(_, entry_d)) = impl_stack.last() {
            if brace_depth <= entry_d && closes > 0 {
                impl_stack.pop();
            } else {
                break;
            }
        }
    }
}

fn extract_ts_js(path: &str, lines: &[&str], out: &mut Vec<SymbolInfo>) {
    static DECL: OnceLock<Regex> = OnceLock::new();
    static CONST_FN: OnceLock<Regex> = OnceLock::new();
    static METHOD: OnceLock<Regex> = OnceLock::new();
    static TEST_BLOCK: OnceLock<Regex> = OnceLock::new();
    let decl = re(
        &DECL,
        r"^\s*(export\s+(?:default\s+)?)?(?:(?:declare|async|abstract)\s+)*(function\*?|class|interface|type|enum)\s+([A-Za-z_$][A-Za-z0-9_$]*)",
    );
    let const_fn = re(
        &CONST_FN,
        r"^\s*(export\s+)?const\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*(?::[^=]+)?=\s*(?:async\s*)?\(",
    );
    let method_re = re(
        &METHOD,
        r"^\s*(?:(?:public|private|protected|static|readonly|async|override|get|set)\s+)*([A-Za-z_$][A-Za-z0-9_$]*)\s*(?:<[^>]*>)?\s*\(",
    );
    let test_re = re(
        &TEST_BLOCK,
        r#"^\s*(?:describe|it|test|Deno\.test)\s*\(\s*['"]([^'"]+)['"]"#,
    );

    let mut brace_depth: i32 = 0;
    let mut class_stack: Vec<(String, i32)> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let (opens, closes) = count_code_braces(line, "ts");
        if let Some(cap) = decl.captures(line) {
            let public = cap.get(1).is_some();
            let raw_kind = cap.get(2).map(|m| m.as_str()).unwrap_or("");
            let kind = match raw_kind {
                "function" | "function*" => "fn",
                "class" => "class",
                "interface" => "interface",
                "enum" => "enum",
                _ => "type",
            };
            let name = cap[3].to_string();
            if kind == "class" {
                class_stack.push((name.clone(), brace_depth));
            }
            let raw = collect_header(lines, idx, &['{', ';']);
            push_sym(out, path, name, kind, public, idx + 1, &raw);
        } else if let Some(cap) = const_fn.captures(line) {
            let public = cap.get(1).is_some();
            let name = cap[2].to_string();
            let raw = collect_header(lines, idx, &['{', ';']);
            push_sym(out, path, name, "fn", public, idx + 1, &raw);
        } else if let Some((cls, entry_d)) = class_stack.last() {
            if brace_depth == *entry_d + 1 {
                if let Some(cap) = method_re.captures(line) {
                    let mname = &cap[1];
                    if !matches!(
                        mname,
                        "if" | "for" | "while" | "switch" | "catch" | "return" | "constructor"
                    ) {
                        let public = !line.trim().starts_with("private")
                            && !line.trim().starts_with("protected")
                            && !mname.starts_with('#');
                        let raw = collect_header(lines, idx, &['{', ';']);
                        push_sym(
                            out,
                            path,
                            format!("{cls}::{mname}"),
                            "method",
                            public,
                            idx + 1,
                            &raw,
                        );
                    }
                }
            }
        } else if let Some(cap) = test_re.captures(line) {
            let slug: String = cap[1]
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let raw = line.trim();
            push_sym(out, path, slug, "test", false, idx + 1, raw);
        }
        brace_depth = (brace_depth + opens - closes).max(0);
        while let Some(&(_, entry_d)) = class_stack.last() {
            if brace_depth <= entry_d && closes > 0 {
                class_stack.pop();
            } else {
                break;
            }
        }
    }
}

fn extract_jvm(path: &str, lines: &[&str], out: &mut Vec<SymbolInfo>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static KT_FN: OnceLock<Regex> = OnceLock::new();
    static JAVA_METHOD: OnceLock<Regex> = OnceLock::new();
    let type_re = re(
        &TYPE_RE,
        r"^\s*(?:(?:public|private|protected|internal|abstract|final|sealed|data|open|static)\s+)*(class|interface|enum|record|object|trait)\s+([A-Za-z_][A-Za-z0-9_]*)",
    );
    let kt_fn = re(
        &KT_FN,
        r"^\s*(?:(?:public|private|protected|internal|suspend|inline|override|open|final)\s+)*fun\s+(?:<[^>]*>\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*\(",
    );
    let java_m = re(
        &JAVA_METHOD,
        r"^\s*(public|private|protected)\s+(?:(?:static|final|synchronized|abstract|default|native)\s+)*(?:<[^>]*>\s+)?[A-Za-z_][A-Za-z0-9_<>\[\].,\s?]*\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(",
    );
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            continue;
        }
        if let Some(cap) = type_re.captures(line) {
            let public = !trimmed.starts_with("private") && !trimmed.starts_with("protected");
            let kind = match &cap[1] {
                "interface" | "trait" => "interface",
                "enum" => "enum",
                _ => "class",
            };
            let raw = collect_header(lines, idx, &['{', ';']);
            push_sym(out, path, cap[2].to_string(), kind, public, idx + 1, &raw);
        } else if let Some(cap) = kt_fn.captures(line) {
            let public = !trimmed.starts_with("private") && !trimmed.starts_with("protected");
            let raw = collect_header(lines, idx, &['{', '=']);
            push_sym(out, path, cap[1].to_string(), "fn", public, idx + 1, &raw);
        } else if let Some(cap) = java_m.captures(line) {
            let public = &cap[1] == "public";
            let raw = collect_header(lines, idx, &['{', ';']);
            push_sym(
                out,
                path,
                cap[2].to_string(),
                "method",
                public,
                idx + 1,
                &raw,
            );
        }
    }
}

fn extract_python(path: &str, lines: &[&str], out: &mut Vec<SymbolInfo>) {
    static DECL: OnceLock<Regex> = OnceLock::new();
    let decl = re(
        &DECL,
        r"^(\s*)(?:async\s+)?(def|class)\s+([A-Za-z_][A-Za-z0-9_]*)",
    );
    let mut cur_class: Option<(usize, String)> = None;
    for (idx, line) in lines.iter().enumerate() {
        if let Some(cap) = decl.captures(line) {
            let indent = cap[1].len();
            let kw = &cap[2];
            let base = cap[3].to_string();
            if kw == "class" {
                cur_class = Some((indent, base.clone()));
            } else if let Some((ci, _)) = &cur_class {
                if indent <= *ci {
                    cur_class = None;
                }
            }
            let (name, kind) = if kw == "def" {
                if let Some((ci, cls)) = &cur_class {
                    if indent > *ci {
                        (format!("{cls}::{base}"), "method")
                    } else {
                        (base.clone(), "fn")
                    }
                } else {
                    (base.clone(), "fn")
                }
            } else {
                (base.clone(), "class")
            };
            let public = !base.starts_with('_');
            let raw = collect_header(lines, idx, &[':']);
            push_sym(out, path, name, kind, public, idx + 1, &raw);
        }
    }
}

fn extract_go(path: &str, lines: &[&str], out: &mut Vec<SymbolInfo>) {
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    let fn_re = re(
        &FN_RE,
        r"^\s*func\s+(?:\([^)]*\*?([A-Za-z_][A-Za-z0-9_]*)\)\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*\(",
    );
    let type_re = re(
        &TYPE_RE,
        r"^\s*type\s+([A-Za-z_][A-Za-z0-9_]*)\s+(struct|interface|\S+)",
    );
    for (idx, line) in lines.iter().enumerate() {
        if let Some(cap) = fn_re.captures(line) {
            let base = cap[2].to_string();
            let public = base.chars().next().is_some_and(|c| c.is_ascii_uppercase());
            let name = match cap.get(1) {
                Some(recv) => format!("{}::{base}", recv.as_str()),
                None => base,
            };
            let raw = collect_header(lines, idx, &['{']);
            push_sym(out, path, name, "fn", public, idx + 1, &raw);
        } else if let Some(cap) = type_re.captures(line) {
            let name = cap[1].to_string();
            let public = name.chars().next().is_some_and(|c| c.is_ascii_uppercase());
            let kind = match &cap[2] {
                "struct" => "struct",
                "interface" => "interface",
                _ => "type",
            };
            let raw = collect_header(lines, idx, &['{']);
            push_sym(out, path, name, kind, public, idx + 1, &raw);
        }
    }
}

fn extract_c(path: &str, lines: &[&str], out: &mut Vec<SymbolInfo>) {
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    let fn_re = re(
        &FN_RE,
        r"^(static\s+|extern\s+)?(?:(?:inline|const|unsigned|signed|struct|enum)\s+)*[A-Za-z_][A-Za-z0-9_*\s]*\b([A-Za-z_][A-Za-z0-9_]*)\s*\([^;]*$",
    );
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.starts_with("if")
            || trimmed.starts_with("for")
            || trimmed.starts_with("while")
            || trimmed.starts_with("switch")
            || trimmed.starts_with("return")
        {
            continue;
        }
        if let Some(cap) = fn_re.captures(line) {
            let storage = cap.get(1).map(|m| m.as_str().trim()).unwrap_or("");
            let public = storage != "static";
            let name = cap[2].to_string();
            let raw = collect_header(lines, idx, &['{', ';']);
            if !raw.trim().is_empty() {
                push_sym(out, path, name, "fn", public, idx + 1, &raw);
            }
        }
    }
}

/// Extract `@meta-label <tag>` (and `@ael-label <tag>` alias) protected scopes
/// from comments in any language.
///
/// Scope resolution:
/// - If a matching `// @meta-label end` (or `# @meta-label end`) marker exists
///   after the opening label, hashes the exact span between start and end.
/// - Otherwise hashes the balanced `{ ... }` block (or indented Python block)
///   containing or immediately following the label comment.
pub fn extract_labels(path: &str, text: &str) -> Vec<LabelInfo> {
    static LABEL_RE: OnceLock<Regex> = OnceLock::new();
    let label_re = re(
        &LABEL_RE,
        r"(?://|/\*|#)\s*@(?:meta|ael)-label\s+([A-Za-z0-9_.:#-]+)",
    );
    let ext = path.rsplit('.').next().unwrap_or("");
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let Some(cap) = label_re.captures(line) else {
            continue;
        };
        let tag = cap[1].to_string();
        if tag == "end" {
            continue;
        }

        // Check for explicit `@meta-label end` closing marker.
        // Stop searching if another opening `@meta-label <other>` appears first
        // so an unclosed label never swallows a later label's `end`.
        let mut end_idx = None;
        for (j, next_line) in lines.iter().enumerate().skip(idx + 1) {
            if let Some(c2) = label_re.captures(next_line) {
                if &c2[1] == "end" {
                    end_idx = Some(j);
                }
                break;
            }
        }

        let (end_line_idx, slice) = if let Some(ei) = end_idx {
            let s = lines[idx..=ei.min(lines.len().saturating_sub(1))].join("\n");
            (ei, s)
        } else if matches!(ext, "py" | "pyi") {
            let (s, e) = python_scope(&lines, idx);
            (
                e,
                lines[s..=e.min(lines.len().saturating_sub(1))].join("\n"),
            )
        } else {
            let (s, e) = brace_scope(&lines, idx, ext);
            let joined = lines[s..=e.min(lines.len().saturating_sub(1))].join("\n");
            let body = match joined.find('{') {
                Some(pos) => joined[pos..].to_string(),
                None => joined,
            };
            (e, body)
        };
        let scope_hash = hash_code_tokens(&slice, ext);
        out.push(LabelInfo {
            file: path.to_string(),
            tag,
            line: idx + 1,
            end_line: end_line_idx + 1,
            scope_hash,
        });
    }
    out
}

fn brace_scope(lines: &[&str], idx: usize, ext: &str) -> (usize, usize) {
    // Walk backward to see if we're already inside an open `{` block; if so,
    // cover that enclosing block; otherwise cover the next balanced `{ ... }`
    // declaration (or next non-empty statement). Ignore braces in comments/strings.
    let mut depth: i32 = 0;
    let mut enclosing_start = None;
    for j in (0..idx).rev() {
        let (opens, closes) = count_code_braces(lines[j], ext);
        depth += closes - opens;
        if depth < 0 {
            enclosing_start = Some(j);
            break;
        }
    }
    let start = enclosing_start.unwrap_or(idx);
    let mut bal: i32 = 0;
    let mut saw_open = false;
    for (j, l) in lines.iter().enumerate().skip(start) {
        let (opens, closes) = count_code_braces(l, ext);
        if opens > 0 {
            saw_open = true;
        }
        bal += opens - closes;
        if saw_open && bal <= 0 {
            return (start, j);
        }
        if !saw_open && j > idx && l.trim().ends_with(';') {
            return (start, j);
        }
    }
    (start, (idx + 1).min(lines.len().saturating_sub(1)))
}

fn python_scope(lines: &[&str], idx: usize) -> (usize, usize) {
    let label_indent = lines[idx].chars().take_while(|c| c.is_whitespace()).count();
    let mut end = idx;
    for (j, l) in lines.iter().enumerate().skip(idx + 1) {
        if l.trim().is_empty() {
            continue;
        }
        let ind = l.chars().take_while(|c| c.is_whitespace()).count();
        if j == idx + 1 && ind >= label_indent {
            end = j;
            continue;
        }
        if ind > label_indent {
            end = j;
        } else {
            break;
        }
    }
    (idx, end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_signatures_ignore_formatting_changes() {
        let a = "pub fn verify(\n    gate: &Gate,\n    opts: Options,\n) -> Report";
        let b = "pub fn verify(gate: &Gate, opts: Options) -> Report";
        assert_eq!(normalize_signature(a), normalize_signature(b));

        let c = "pub fn verify(gate: &Gate, opts: Options) -> bool";
        assert_ne!(normalize_signature(a), normalize_signature(c));
    }

    #[test]
    fn extracts_rust_and_ts_symbols() {
        let rs = "pub fn parse(src: &str) -> Ast {\n  todo!()\n}\nfn helper() {}\n#[cfg(test)]\nmod tests {\n  pub fn fake() {}\n}\n";
        let syms = extract_symbols("src/lib.rs", rs);
        assert_eq!(syms.len(), 2);
        assert_eq!(syms[0].name, "parse");
        assert!(syms[0].public);
        assert_eq!(syms[1].name, "helper");
        assert!(!syms[1].public);

        let ts = "export async function charge(cents: number): Promise<void> {\n}\n";
        let tsyms = extract_symbols("src/pay.ts", ts);
        assert_eq!(tsyms.len(), 1);
        assert_eq!(tsyms[0].name, "charge");
        assert!(tsyms[0].public);
    }

    #[test]
    fn label_hashes_ignore_comments_and_detect_logic_changes() {
        let a = "fn guard(ok: bool) {\n  // @meta-label auth-check\n  if !ok {\n    panic!(\"nope\");\n  }\n}\n";
        let b = "fn guard(ok: bool) {\n  // @meta-label auth-check\n  // extra comment\n  if !ok {\n    panic!(\"nope\");\n  }\n}\n";
        let c = "fn guard(ok: bool) {\n  // @meta-label auth-check\n  if ok {\n    panic!(\"nope\");\n  }\n}\n";
        let la = extract_labels("src/auth.rs", a);
        let lb = extract_labels("src/auth.rs", b);
        let lc = extract_labels("src/auth.rs", c);
        assert_eq!(la.len(), 1);
        assert_eq!(la[0].tag, "auth-check");
        assert_eq!(la[0].scope_hash, lb[0].scope_hash);
        assert_ne!(la[0].scope_hash, lc[0].scope_hash);
    }
}

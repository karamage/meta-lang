//! Best-effort, dependency-free import extraction for architecture boundary
//! checks. Supports JavaScript/TypeScript, Python, Rust, Go, C/C++, Java and Kotlin.

use std::sync::OnceLock;

use regex::Regex;

use crate::engine::fs::line_starts;

#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    /// One-based line of the module specifier.
    pub line: usize,
    /// The module as written, e.g. `../infra/db` or `crate::infra::db`.
    pub raw: String,
    /// Normalized forms to match against: repo-relative resolved paths for
    /// relative imports, `/`-separated module paths otherwise.
    pub candidates: Vec<String>,
    /// The names in Python's `from module import a, b`.
    pub names: Vec<String>,
    /// The target cannot be determined statically: a computed module name or
    /// an alias no configuration explains. Checks report these.
    pub unresolved: bool,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static import regex"))
}

/// One import as found in the source, before normalization.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Found {
    offset: usize,
    raw: String,
    names: Vec<String>,
    unresolved: bool,
}

impl Found {
    fn module(offset: usize, raw: &str) -> Found {
        Found {
            offset,
            raw: raw.to_string(),
            names: Vec::new(),
            unresolved: false,
        }
    }
}

/// Extract imports from the text alone. Checks go through
/// `Workspace::imports`, which also resolves them against the file tree.
pub fn extract(path: &str, text: &str) -> Vec<Import> {
    let ext = path.rsplit('.').next().unwrap_or("");
    let cleaned = mask_comments_for_imports(ext, text);
    let mut found: Vec<Found> = Vec::new();
    // Inline `mod name { ... }` blocks, which shift what `super` means.
    let mut inline_mods: Vec<(usize, usize, String)> = Vec::new();
    let mut captures = |r: &Regex, src: &str| {
        for c in r.captures_iter(src) {
            let m = c.get(1).expect("group 1");
            found.push(Found::module(m.start(), m.as_str()));
        }
    };
    match ext {
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte"
        | "astro" => {
            static FROM: OnceLock<Regex> = OnceLock::new();
            static BARE: OnceLock<Regex> = OnceLock::new();
            static CALL: OnceLock<Regex> = OnceLock::new();
            captures(
                re(
                    &FROM,
                    r#"(?m)^\s*(?:import|export)\s+(?:type\s+)?[\w*{}\s,$]*?\s*from\s*['"]([^'"\n]+)['"]"#,
                ),
                &cleaned,
            );
            captures(
                re(&BARE, r#"(?m)^\s*import\s*['"]([^'"\n]+)['"]"#),
                &cleaned,
            );
            let call = re(&CALL, r"\b(?:require|import)\s*\(");
            extract_calls(&cleaned, call, &mut found);
        }
        "py" | "pyi" => {
            static FROM: OnceLock<Regex> = OnceLock::new();
            static IMPORT: OnceLock<Regex> = OnceLock::new();
            static CALL: OnceLock<Regex> = OnceLock::new();
            let from = re(
                &FROM,
                r"(?m)^\s*from\s+(\.*[\w.]*)\s+import\b[ \t]*(\([^)]*\)|(?:[^\n\\]|\\\r?\n)*)",
            );
            let import = re(
                &IMPORT,
                r"(?m)^\s*import\s+([\w.]+(?:\s+as\s+\w+)?(?:\s*,\s*[\w.]+(?:\s+as\s+\w+)?)*)",
            );
            for c in from.captures_iter(&cleaned) {
                let m = c.get(1).expect("group 1");
                let names = c[2]
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|n| {
                        n.trim_matches(|c: char| c.is_whitespace() || "()\\".contains(c))
                            .split_whitespace()
                            .next()
                    })
                    .filter(|n| *n != "*")
                    .map(str::to_string)
                    .collect();
                found.push(Found {
                    names,
                    ..Found::module(m.start(), m.as_str())
                });
            }
            for c in import.captures_iter(&cleaned) {
                let m = c.get(1).expect("group 1");
                for part in m.as_str().split(',') {
                    let name = part.split_whitespace().next().unwrap_or("");
                    if !name.is_empty() {
                        found.push(Found::module(m.start(), name));
                    }
                }
            }
            let call = re(&CALL, r"\b(?:import_module|__import__)\s*\(");
            extract_calls(&cleaned, call, &mut found);
        }
        "rs" => {
            let no_tests = mask_rust_cfg_test(&cleaned);
            inline_mods = rust_inline_mods(&no_tests);
            let paths = extract_rust_uses(&no_tests, &mut found);
            extract_rust_paths(&paths, &mut found);
            static EXTERN: OnceLock<Regex> = OnceLock::new();
            let ext_re = re(&EXTERN, r"(?m)^\s*extern\s+crate\s+(\w+)");
            for c in ext_re.captures_iter(&no_tests) {
                let m = c.get(1).expect("group 1");
                found.push(Found::module(m.start(), m.as_str()));
            }
        }
        "go" => {
            static SINGLE: OnceLock<Regex> = OnceLock::new();
            static BLOCK: OnceLock<Regex> = OnceLock::new();
            static ITEM: OnceLock<Regex> = OnceLock::new();
            let single = re(&SINGLE, r#"(?m)^\s*import\s+(?:[\w.]+\s+)?"([^"]+)""#);
            let block = re(&BLOCK, r"(?ms)^\s*import\s*\((.*?)\)");
            let item = re(&ITEM, r#""([^"]+)""#);
            for c in single.captures_iter(&cleaned) {
                let m = c.get(1).expect("group 1");
                found.push(Found::module(m.start(), m.as_str()));
            }
            for c in block.captures_iter(&cleaned) {
                let body = c.get(1).expect("group 1");
                for i in item.captures_iter(body.as_str()) {
                    let m = i.get(1).expect("group 1");
                    found.push(Found::module(body.start() + m.start(), m.as_str()));
                }
            }
        }
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" => {
            static INC: OnceLock<Regex> = OnceLock::new();
            let inc = re(&INC, r#"(?m)^\s*#\s*include\s*([<"][^>"\n]+[>"])"#);
            for c in inc.captures_iter(&cleaned) {
                let m = c.get(1).expect("group 1");
                found.push(Found::module(m.start(), m.as_str()));
            }
        }
        "java" | "kt" | "kts" | "scala" => {
            static IMPORT: OnceLock<Regex> = OnceLock::new();
            let import = re(&IMPORT, r"(?m)^\s*import\s+(?:static\s+)?([\w.]+)");
            for c in import.captures_iter(&cleaned) {
                let m = c.get(1).expect("group 1");
                found.push(Found::module(m.start(), m.as_str()));
            }
        }
        _ => {}
    }

    found.sort();
    found.dedup();
    let starts = line_starts(text);
    let mut out: Vec<Import> = Vec::with_capacity(found.len());
    for f in found {
        let line = match starts.binary_search(&f.offset) {
            Ok(i) => i + 1,
            Err(i) => i,
        };
        // One report per path and line is enough for `a::b::x(a::b::y())`.
        if ext == "rs"
            && out
                .iter()
                .rev()
                .take_while(|i| i.line == line)
                .any(|i| i.raw == f.raw)
        {
            continue;
        }
        let candidates = if f.unresolved {
            vec![f.raw.clone()]
        } else {
            let mods: Vec<&str> = inline_mods
                .iter()
                .filter(|(start, end, _)| (*start..*end).contains(&f.offset))
                .map(|(_, _, name)| name.as_str())
                .collect();
            normalize(ext, path, &mods, &f.raw)
        };
        out.push(Import {
            line,
            raw: f.raw,
            candidates,
            names: f.names,
            unresolved: f.unresolved,
        });
    }
    out
}

/// Module-loading calls. A literal argument is an import; anything computed
/// is recorded as unresolved, because its target is unknown until run time.
fn extract_calls(cleaned: &str, call: &Regex, found: &mut Vec<Found>) {
    // Search with string contents blanked so quoted code never matches.
    let code = blank_strings(cleaned);
    let bytes = code.as_bytes();
    for m in call.find_iter(&code) {
        let before = code[..m.start()].trim_end();
        let args = code[m.end()..].trim_start();
        let start = code.len() - args.len();
        let Some(first) = args.chars().next().filter(|c| *c != ')') else {
            continue;
        };
        if matches!(first, '"' | '\'' | '`') {
            if let Some(len) = args[1..].find(first) {
                let literal = &cleaned[start + 1..start + 1 + len];
                let next = args[len + 2..].trim_start().chars().next();
                let interpolated = first == '`' && literal.contains("${");
                if matches!(next, Some(')' | ',')) && !interpolated {
                    if !literal.is_empty() {
                        found.push(Found::module(start + 1, literal));
                    }
                    continue;
                }
            }
        }
        // Another object's method, or a declaration rather than a call.
        if (before.ends_with('.') && !before.ends_with("importlib."))
            || before.ends_with("function")
            || before.ends_with("def")
        {
            continue;
        }
        let mut depth = 1usize;
        let mut end = m.end();
        while end < bytes.len() && depth > 0 {
            match bytes[end] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            end += 1;
        }
        let after = code[end..].trim_start();
        if after.starts_with('{') || after.starts_with(':') || after.starts_with("=>") {
            continue;
        }
        let text: String = cleaned[m.start()..end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        found.push(Found {
            unresolved: true,
            ..Found::module(m.start(), &crate::engine::fs::shorten(&text, 60))
        });
    }
}

/// Blank the contents of quoted strings, keeping quotes, newlines and offsets.
fn blank_strings(cleaned: &str) -> String {
    let mut out = cleaned.as_bytes().to_vec();
    let mut i = 0;
    while i < out.len() {
        let q = out[i];
        i += 1;
        if !matches!(q, b'"' | b'\'' | b'`') {
            continue;
        }
        while i < out.len() && out[i] != q {
            if out[i] == b'\n' {
                if q != b'`' {
                    break;
                }
            } else if out[i] == b'\\' && i + 1 < out.len() && out[i + 1] != b'\n' {
                out[i] = b' ';
                out[i + 1] = b' ';
                i += 1;
            } else {
                out[i] = b' ';
            }
            i += 1;
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| cleaned.to_string())
}

/// Replace comments with spaces while keeping byte offsets and newlines identical,
/// so regex matches never fire on commented-out imports and line numbers stay exact.
fn mask_comments_for_imports(ext: &str, text: &str) -> String {
    let hash_comments = matches!(ext, "py" | "pyi");
    let js = matches!(
        ext,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" | "astro"
    );
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0;
    let n = bytes.len();
    while i < n {
        let b = bytes[i];
        // Rust raw strings r#"..."# (mask interior so fake `use` statements inside test fixtures don't trigger)
        if ext == "rs" && b == b'r' && i + 1 < n && (bytes[i + 1] == b'#' || bytes[i + 1] == b'"') {
            let mut hashes = 0usize;
            let mut j = i + 1;
            while j < n && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < n && bytes[j] == b'"' {
                j += 1;
                while j < n {
                    if bytes[j] == b'"' {
                        let mut h = 0usize;
                        while h < hashes && j + 1 + h < n && bytes[j + 1 + h] == b'#' {
                            h += 1;
                        }
                        if h == hashes {
                            j += 1 + hashes;
                            break;
                        }
                    }
                    if out[j] != b'\n' {
                        out[j] = b' ';
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        // Python docstrings: mask, they often quote example imports.
        if hash_comments && (bytes[i..].starts_with(b"\"\"\"") || bytes[i..].starts_with(b"'''")) {
            i += 3;
            while i < n && !(bytes[i] == b && bytes[i..].starts_with(&[b; 3])) {
                let step = if bytes[i] == b'\\' { 2 } else { 1 };
                for o in &mut out[i..(i + step).min(n)] {
                    if *o != b'\n' {
                        *o = b' ';
                    }
                }
                i += step;
            }
            i += 3;
            continue;
        }
        // Rust character literals, so that `'"'` and `'{'` are not syntax.
        if ext == "rs" && b == b'\'' {
            let close = if bytes.get(i + 1) == Some(&b'\\') {
                (i + 3..n.min(i + 13)).find(|&j| bytes[j] == b'\'')
            } else {
                let width = text[i + 1..].chars().next().map_or(0, char::len_utf8);
                Some(i + 1 + width).filter(|&j| width > 0 && bytes.get(j) == Some(&b'\''))
            };
            if let Some(close) = close {
                out[i + 1..close].fill(b' ');
                i = close;
            }
            // Otherwise a lifetime or a loop label.
            i += 1;
            continue;
        }
        // Quoted strings: preserve for languages whose imports are quoted, keep intact so `//` inside URLs isn't a comment
        if b == b'"' || (b == b'\'' && ext != "rs") || (b == b'`' && ext != "rs") {
            let q = b;
            i += 1;
            while i < n {
                if bytes[i] == b'\\' && i + 1 < n {
                    if ext == "rs" {
                        // Escapes are string content too.
                        for o in &mut out[i..i + 2] {
                            if *o != b'\n' {
                                *o = b' ';
                            }
                        }
                    }
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                // An apostrophe in markup or a regex must not swallow the file.
                if bytes[i] == b'\n' && (hash_comments || (js && q != b'`')) {
                    break;
                }
                // In Rust regular strings, mask interior so `use crate::...` inside test strings isn't parsed as an import.
                if ext == "rs" && out[i] != b'\n' {
                    out[i] = b' ';
                }
                i += 1;
            }
            continue;
        }
        if hash_comments && b == b'#' {
            while i < n && bytes[i] != b'\n' {
                out[i] = b' ';
                i += 1;
            }
            continue;
        }
        if !hash_comments && b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            while i < n && bytes[i] != b'\n' {
                out[i] = b' ';
                i += 1;
            }
            continue;
        }
        if !hash_comments && b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            out[i] = b' ';
            out[i + 1] = b' ';
            i += 2;
            let mut depth = 1usize;
            while i < n && depth > 0 {
                if ext == "rs" && bytes[i] == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
                    depth += 1;
                    out[i] = b' ';
                    out[i + 1] = b' ';
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < n && bytes[i + 1] == b'/' {
                    depth -= 1;
                    out[i] = b' ';
                    out[i + 1] = b' ';
                    i += 2;
                } else {
                    if out[i] != b'\n' {
                        out[i] = b' ';
                    }
                    i += 1;
                }
            }
            continue;
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// Mask `#[cfg(test)]` items (both `mod tests { ... }` blocks and single-item
/// `#[cfg(test)] use ...;` / `fn ...`) with spaces, preserving byte offsets and newlines.
fn mask_rust_cfg_test(cleaned: &str) -> String {
    let bytes = cleaned.as_bytes();
    let mut out = bytes.to_vec();
    let n = bytes.len();
    let mut i = 0;
    while i < n {
        if bytes[i..].starts_with(b"#[cfg(test)]") {
            let mut j = i + b"#[cfg(test)]".len();
            // Skip whitespace and any stacked attributes `#[...]`
            loop {
                while j < n && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j + 1 < n && bytes[j] == b'#' && bytes[j + 1] == b'[' {
                    let mut adepth = 0i32;
                    while j < n {
                        if bytes[j] == b'[' {
                            adepth += 1;
                        } else if bytes[j] == b']' {
                            adepth -= 1;
                            if adepth <= 0 {
                                j += 1;
                                break;
                            }
                        }
                        j += 1;
                    }
                } else {
                    break;
                }
            }
            // Scan to either `;` at depth 0 or matching `{ ... }`
            let mut depth = 0i32;
            let mut saw_brace = false;
            while j < n {
                match bytes[j] {
                    b'{' => {
                        depth += 1;
                        saw_brace = true;
                    }
                    b'}' => {
                        depth -= 1;
                        if saw_brace && depth <= 0 {
                            j += 1;
                            break;
                        }
                    }
                    b';' if !saw_brace && depth == 0 => {
                        j += 1;
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            for b in &mut out[i..j.min(n)] {
                if *b != b'\n' {
                    *b = b' ';
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| cleaned.to_string())
}

/// Parse Rust `use` statements (including multi-line and nested brace groups
/// like `use crate::{a, b::{self, c as d}};`) and emit every concrete path
/// with its exact byte offset in `src`. Returns `src` with them masked.
fn extract_rust_uses(src: &str, found: &mut Vec<Found>) -> String {
    static USE_START: OnceLock<Regex> = OnceLock::new();
    let use_start = re(&USE_START, r"\buse\s+");
    let bytes = src.as_bytes();
    let mut rest = bytes.to_vec();
    for m in use_start.find_iter(src) {
        let start = m.end();
        // Find terminating `;`
        let mut end = start;
        let mut depth = 0i32;
        while end < bytes.len() {
            match bytes[end] {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                b';' if depth <= 0 => break,
                _ => {}
            }
            end += 1;
        }
        if end > start {
            expand_rust_use_tree(&src[start..end], start, "", found);
            for b in &mut rest[start..end] {
                if *b != b'\n' {
                    *b = b' ';
                }
            }
        }
    }
    String::from_utf8(rest).unwrap_or_else(|_| src.to_string())
}

/// Paths written in place, such as `crate::infra::db::connect()`. They reach
/// another module without any `use`.
fn extract_rust_paths(src: &str, found: &mut Vec<Found>) {
    static PATH: OnceLock<Regex> = OnceLock::new();
    let path = re(
        &PATH,
        r"\b(?:crate|super|self)(?:\s*::\s*(?:r#)?[A-Za-z_]\w*)+",
    );
    for m in path.find_iter(src) {
        let before = src[..m.start()].trim_end();
        // `$crate::` is another crate; `pub(in crate::a)` imports nothing.
        if before.ends_with('$') || before.ends_with("(in") {
            continue;
        }
        let raw: String = m.as_str().split_whitespace().collect();
        found.push(Found::module(m.start(), &raw));
    }
}

fn rust_inline_mods(src: &str) -> Vec<(usize, usize, String)> {
    static MOD: OnceLock<Regex> = OnceLock::new();
    let bytes = src.as_bytes();
    re(&MOD, r"\bmod\s+(\w+)\s*\{")
        .captures_iter(src)
        .map(|c| {
            let start = c.get(0).expect("match").end();
            let mut end = start;
            let mut depth = 1usize;
            while end < bytes.len() && depth > 0 {
                match bytes[end] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                end += 1;
            }
            (start, end, c[1].to_string())
        })
        .collect()
}

/// The directory holding the crate root of the Rust file at `path`.
pub(super) fn rust_root(path: &str) -> &str {
    let mut root = None;
    let mut start = 0;
    for (end, _) in path.match_indices('/') {
        match &path[start..end] {
            "src" => root = Some(&path[..end]),
            "tests" | "examples" | "benches" if root.is_none() => root = Some(&path[..end]),
            _ => {}
        }
        start = end + 1;
    }
    root.unwrap_or("src")
}

/// Turn a `crate::`, `self::` or `super::` path into segments below the crate
/// root. `None` for other crates.
fn rust_segments(path: &str, inline_mods: &[&str], raw: &str) -> Option<Vec<String>> {
    let mut segments = raw.split("::").peekable();
    let mut module: Vec<String> = match *segments.peek()? {
        "crate" => {
            segments.next();
            Vec::new()
        }
        "self" | "super" => {
            let inner = path
                .strip_prefix(rust_root(path))
                .unwrap_or(path)
                .trim_start_matches('/')
                .trim_end_matches(".rs");
            let mut m: Vec<String> = inner.split('/').map(str::to_string).collect();
            let root_file = m.len() == 1 && matches!(m[0].as_str(), "lib" | "main");
            if root_file || m.last().is_some_and(|l| l == "mod") {
                m.pop();
            }
            m.extend(inline_mods.iter().map(|s| s.to_string()));
            m
        }
        _ => return None,
    };
    while let Some(s) = segments.next_if(|s| matches!(*s, "self" | "super")) {
        if s == "super" {
            module.pop();
        }
    }
    module.extend(segments.map(|s| s.trim_start_matches("r#").to_string()));
    Some(module)
}

fn expand_rust_use_tree(tree: &str, base_offset: usize, prefix: &str, found: &mut Vec<Found>) {
    // Split `tree` by top-level commas (outside `{ ... }`)
    let bytes = tree.as_bytes();
    let mut seg_start = 0usize;
    let mut depth = 0i32;
    for (idx, &b) in bytes.iter().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b',' if depth == 0 => {
                expand_rust_use_item(
                    &tree[seg_start..idx],
                    base_offset + seg_start,
                    prefix,
                    found,
                );
                seg_start = idx + 1;
            }
            _ => {}
        }
    }
    expand_rust_use_item(&tree[seg_start..], base_offset + seg_start, prefix, found);
}

fn expand_rust_use_item(raw_item: &str, offset: usize, prefix: &str, found: &mut Vec<Found>) {
    let lead = raw_item.len() - raw_item.trim_start().len();
    let item = raw_item.trim();
    if item.is_empty() {
        return;
    }
    let item_offset = offset + lead;
    // Check if this item contains a `{ ... }` group
    if let Some(open) = item.find('{') {
        if let Some(close) = item.rfind('}') {
            let head = item[..open]
                .trim()
                .trim_end_matches("::")
                .trim_start_matches("::");
            let next_prefix = join_rust_path(prefix, head);
            expand_rust_use_tree(
                &item[open + 1..close],
                item_offset + open + 1,
                &next_prefix,
                found,
            );
            return;
        }
    }
    // Leaf item: strip `as Alias`, trim leading `::`
    let leaf = item
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_start_matches("::");
    if leaf.is_empty() {
        return;
    }
    let full = if leaf == "self" || leaf == "*" {
        prefix.to_string()
    } else {
        join_rust_path(prefix, leaf)
    };
    if !full.is_empty() {
        found.push(Found::module(item_offset, &full));
    }
}

fn join_rust_path(prefix: &str, part: &str) -> String {
    let part = part.trim_matches(':');
    if prefix.is_empty() {
        part.to_string()
    } else if part.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}::{part}")
    }
}

/// The directory a relative Python import starts from.
pub(super) fn python_package(path: &str, raw: &str) -> String {
    let dots = raw.chars().take_while(|c| *c == '.').count();
    let mut base: Vec<&str> = path.split('/').collect();
    for _ in 0..dots {
        base.pop();
    }
    base.join("/")
}

fn normalize(ext: &str, path: &str, inline_mods: &[&str], raw: &str) -> Vec<String> {
    let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut out = Vec::new();
    match ext {
        "py" | "pyi" => {
            let dots = raw.chars().take_while(|c| *c == '.').count();
            let rest = &raw[dots..];
            let module = rest.replace('.', "/");
            if dots > 0 {
                // `from ..pkg import x` is relative to the file's package.
                let mut joined = python_package(path, raw);
                if !module.is_empty() {
                    if !joined.is_empty() {
                        joined.push('/');
                    }
                    joined.push_str(&module);
                }
                out.push(joined);
            } else {
                out.push(module);
            }
            out.push(raw.to_string());
        }
        "rs" => {
            let segments = rust_segments(path, inline_mods, raw);
            if segments.as_ref().is_some_and(Vec::is_empty) {
                return vec![raw.to_string()];
            }
            // The real location first: `crate` is a different directory in
            // each crate of a workspace.
            let mut absolute = raw.to_string();
            if let Some(s) = segments {
                let file = format!("{}/{}", rust_root(path), s.join("/"));
                let parent = file.rsplit_once('/').map(|(p, _)| p.to_string());
                out.push(file);
                if s.len() > 1 {
                    out.extend(parent);
                }
                absolute = format!("crate::{}", s.join("::"));
            }
            let slash = absolute.replace("::", "/");
            out.push(slash.clone());
            // For `crate::infra::db::Pool`, also offer parent module `crate/infra/db`
            // so symbol imports match component files/globs cleanly.
            if let Some((parent, _)) = slash.rsplit_once('/') {
                if !parent.is_empty() && parent != "crate" {
                    out.push(parent.to_string());
                }
            }
            out.push(absolute);
            out.push(raw.to_string());
        }
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" => {
            if let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                if !dir.is_empty() {
                    out.push(resolve(dir, inner));
                }
                out.push(inner.to_string());
                if let Some((stem, _)) = inner.rsplit_once('.') {
                    out.push(stem.to_string());
                    if !dir.is_empty() {
                        out.push(resolve(dir, stem));
                    }
                }
            } else if let Some(inner) = raw.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
                out.push(inner.to_string());
            }
        }
        "java" | "kt" | "kts" | "scala" => {
            out.push(raw.replace('.', "/"));
            out.push(raw.to_string());
        }
        _ => {
            if raw.starts_with("./") || raw.starts_with("../") || raw == "." || raw == ".." {
                let resolved = resolve(dir, raw);
                // Also offer the path without a source extension.
                if let Some((stem, e)) = resolved.rsplit_once('.') {
                    if matches!(
                        e,
                        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts"
                    ) && !stem.ends_with('/')
                    {
                        out.push(stem.to_string());
                    }
                }
                out.push(resolved);
            } else {
                out.push(raw.to_string());
            }
        }
    }
    out.retain(|c| !c.is_empty());
    out.dedup();
    out
}

/// Extract the top-level external package/crate/header name when an import
/// clearly refers to an external dependency (not a relative or `crate::` import).
pub fn external_package(path: &str, raw: &str) -> Option<String> {
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "rs" => {
            let root = raw.split("::").next().unwrap_or("");
            if matches!(
                root,
                "" | "crate" | "self" | "super" | "std" | "core" | "alloc"
            ) {
                None
            } else {
                Some(root.to_string())
            }
        }
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte"
        | "astro" => {
            if raw.starts_with('.') || raw.starts_with('/') || raw.starts_with("node:") {
                return None;
            }
            if raw.starts_with('@') {
                let mut parts = raw.splitn(3, '/');
                let scope = parts.next()?;
                let pkg = parts.next()?;
                Some(format!("{scope}/{pkg}"))
            } else {
                raw.split('/').next().map(str::to_string)
            }
        }
        "py" | "pyi" => {
            if raw.starts_with('.') {
                return None;
            }
            raw.split('.').next().map(str::to_string)
        }
        "go" => {
            if raw.contains('.') {
                let parts: Vec<&str> = raw.split('/').collect();
                if parts.len() >= 3 {
                    Some(parts[..3].join("/"))
                } else {
                    Some(raw.to_string())
                }
            } else {
                None
            }
        }
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" => raw
            .strip_prefix('<')
            .and_then(|s| s.strip_suffix('>'))
            .map(str::to_string),
        "java" | "kt" | "kts" | "scala" => {
            let parts: Vec<&str> = raw.split('.').collect();
            if parts.len() >= 2 && !matches!(parts[0], "java" | "javax" | "kotlin" | "scala") {
                Some(parts[..parts.len().min(3)].join("."))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Join `rel` onto `dir` and normalize `.`/`..` segments.
pub fn resolve(dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raws(path: &str, text: &str) -> Vec<String> {
        extract(path, text).into_iter().map(|i| i.raw).collect()
    }

    #[test]
    fn typescript_imports() {
        let src = "import { a,\n  b } from '../infra/db'\nimport type { T } from \"./types\";\nimport 'polyfill'\nconst x = require('lodash')\nconst y = await import('./lazy')\nexport * from './re'\n";
        assert_eq!(
            raws("src/domain/x.ts", src),
            vec![
                "../infra/db",
                "./types",
                "polyfill",
                "lodash",
                "./lazy",
                "./re"
            ]
        );
        let imps = extract("src/domain/x.ts", src);
        assert_eq!(imps[0].line, 2);
        assert_eq!(imps[0].candidates, vec!["src/infra/db"]);
    }

    #[test]
    fn python_imports() {
        let src =
            "import os, app.infra.db as db\nfrom ..infra import repo\nfrom app.core import x\n";
        let imps = extract("app/domain/svc.py", src);
        let c: Vec<_> = imps.iter().map(|i| i.candidates[0].clone()).collect();
        assert_eq!(c, vec!["app/infra/db", "os", "app/infra", "app/core"]);
    }

    #[test]
    fn rust_imports() {
        let src =
            "use crate::infra::db::{Pool, Conn};\npub(crate) use std::fmt;\nextern crate serde;\n";
        let imps = extract("src/domain/mod.rs", src);
        let raws: Vec<&str> = imps.iter().map(|i| i.raw.as_str()).collect();
        assert_eq!(
            raws,
            vec![
                "crate::infra::db::Pool",
                "crate::infra::db::Conn",
                "std::fmt",
                "serde"
            ]
        );
        assert!(imps[0].candidates.contains(&"crate/infra/db".to_string()));
    }

    #[test]
    fn rust_grouped_use_comments_and_cfg_test() {
        let src = r#"
// use crate::serve::secret;
/* use crate::evil::bad; */
use crate::{
    engine::{self, arch as a},
    intel::scan::run,
};
#[cfg(test)]
mod tests {
    use crate::serve::only_in_tests;
}
#[cfg(test)]
use crate::serve::single_test_import;
"#;
        let raws = raws("src/lib.rs", src);
        assert_eq!(
            raws,
            vec![
                "crate::engine",
                "crate::engine::arch",
                "crate::intel::scan::run"
            ]
        );
    }

    #[test]
    fn go_imports() {
        let src = "package x\n\nimport (\n\t\"fmt\"\n\tdb \"example.com/app/internal/infra\"\n)\nimport \"os\"\n";
        assert_eq!(
            raws("x.go", src),
            vec!["fmt", "example.com/app/internal/infra", "os"]
        );
    }

    #[test]
    fn resolves_paths() {
        assert_eq!(resolve("src/a/b", "../../c/d"), "src/c/d");
        assert_eq!(resolve("", "./x"), "x");
    }
}

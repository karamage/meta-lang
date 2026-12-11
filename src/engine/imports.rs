//! Best-effort, dependency-free import extraction for architecture boundary
//! checks. Supports JavaScript/TypeScript, Python, Rust, Go, C/C++, Java and Kotlin.

use std::sync::OnceLock;

use regex::Regex;

#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    /// One-based line of the module specifier.
    pub line: usize,
    /// The module as written, e.g. `../infra/db` or `crate::infra::db`.
    pub raw: String,
    /// Normalized forms to match against: repo-relative resolved paths for
    /// relative imports, `/`-separated module paths otherwise.
    pub candidates: Vec<String>,
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static import regex"))
}

pub fn extract(path: &str, text: &str) -> Vec<Import> {
    let ext = path.rsplit('.').next().unwrap_or("");
    let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let mut found: Vec<(usize, String)> = Vec::new();
    match ext {
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte"
        | "astro" => {
            static FROM: OnceLock<Regex> = OnceLock::new();
            static BARE: OnceLock<Regex> = OnceLock::new();
            static CALL: OnceLock<Regex> = OnceLock::new();
            let from = re(
                &FROM,
                r#"(?m)^\s*(?:import|export)\s+(?:type\s+)?[\w*{}\s,$]*?\s*from\s*['"]([^'"\n]+)['"]"#,
            );
            let bare = re(&BARE, r#"(?m)^\s*import\s*['"]([^'"\n]+)['"]"#);
            let call = re(
                &CALL,
                r#"\b(?:require|import)\s*\(\s*['"]([^'"\n]+)['"]\s*\)"#,
            );
            for r in [from, bare, call] {
                for c in r.captures_iter(text) {
                    let m = c.get(1).expect("group 1");
                    found.push((m.start(), m.as_str().to_string()));
                }
            }
        }
        "py" | "pyi" => {
            static FROM: OnceLock<Regex> = OnceLock::new();
            static IMPORT: OnceLock<Regex> = OnceLock::new();
            let from = re(&FROM, r"(?m)^\s*from\s+(\.*[\w.]*)\s+import\b");
            let import = re(
                &IMPORT,
                r"(?m)^\s*import\s+([\w.]+(?:\s+as\s+\w+)?(?:\s*,\s*[\w.]+(?:\s+as\s+\w+)?)*)",
            );
            for c in from.captures_iter(text) {
                let m = c.get(1).expect("group 1");
                found.push((m.start(), m.as_str().to_string()));
            }
            for c in import.captures_iter(text) {
                let m = c.get(1).expect("group 1");
                for part in m.as_str().split(',') {
                    let name = part.split_whitespace().next().unwrap_or("");
                    if !name.is_empty() {
                        found.push((m.start(), name.to_string()));
                    }
                }
            }
        }
        "rs" => {
            static USE: OnceLock<Regex> = OnceLock::new();
            static EXTERN: OnceLock<Regex> = OnceLock::new();
            let use_ = re(
                &USE,
                r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?use\s+((?:::)?[\w]+(?:::[\w]+)*)",
            );
            let ext = re(&EXTERN, r"(?m)^\s*extern\s+crate\s+(\w+)");
            for r in [use_, ext] {
                for c in r.captures_iter(text) {
                    let m = c.get(1).expect("group 1");
                    found.push((m.start(), m.as_str().trim_start_matches("::").to_string()));
                }
            }
        }
        "go" => {
            static SINGLE: OnceLock<Regex> = OnceLock::new();
            static BLOCK: OnceLock<Regex> = OnceLock::new();
            static ITEM: OnceLock<Regex> = OnceLock::new();
            let single = re(&SINGLE, r#"(?m)^\s*import\s+(?:[\w.]+\s+)?"([^"]+)""#);
            let block = re(&BLOCK, r"(?ms)^\s*import\s*\((.*?)\)");
            let item = re(&ITEM, r#""([^"]+)""#);
            for c in single.captures_iter(text) {
                let m = c.get(1).expect("group 1");
                found.push((m.start(), m.as_str().to_string()));
            }
            for c in block.captures_iter(text) {
                let body = c.get(1).expect("group 1");
                for i in item.captures_iter(body.as_str()) {
                    let m = i.get(1).expect("group 1");
                    found.push((body.start() + m.start(), m.as_str().to_string()));
                }
            }
        }
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" => {
            static INC: OnceLock<Regex> = OnceLock::new();
            let inc = re(&INC, r#"(?m)^\s*#\s*include\s*([<"][^>"\n]+[>"])"#);
            for c in inc.captures_iter(text) {
                let m = c.get(1).expect("group 1");
                found.push((m.start(), m.as_str().to_string()));
            }
        }
        "java" | "kt" | "kts" | "scala" => {
            static IMPORT: OnceLock<Regex> = OnceLock::new();
            let import = re(&IMPORT, r"(?m)^\s*import\s+(?:static\s+)?([\w.]+)");
            for c in import.captures_iter(text) {
                let m = c.get(1).expect("group 1");
                found.push((m.start(), m.as_str().to_string()));
            }
        }
        _ => {}
    }

    found.sort();
    found.dedup();
    let starts = crate::engine::workspace::line_starts(text);
    found
        .into_iter()
        .map(|(offset, raw)| {
            let line = match starts.binary_search(&offset) {
                Ok(i) => i + 1,
                Err(i) => i,
            };
            let candidates = normalize(ext, dir, &raw);
            Import {
                line,
                raw,
                candidates,
            }
        })
        .collect()
}

fn normalize(ext: &str, dir: &str, raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    match ext {
        "py" | "pyi" => {
            let dots = raw.chars().take_while(|c| *c == '.').count();
            let rest = &raw[dots..];
            let module = rest.replace('.', "/");
            if dots > 0 {
                // `from ..pkg import x` is relative to the file's package.
                let mut base: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
                for _ in 1..dots {
                    base.pop();
                }
                let mut joined = base.join("/");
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
            out.push(raw.replace("::", "/"));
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
        let c: Vec<_> = extract("src/domain/mod.rs", src)
            .into_iter()
            .map(|i| i.candidates[0].clone())
            .collect();
        assert_eq!(c, vec!["crate/infra/db", "std/fmt", "serde"]);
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

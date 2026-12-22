//! Resolves extracted imports against the workspace: Rust module files,
//! `tsconfig.json` path aliases, and Python submodules and source roots.
//! What cannot be resolved statically is marked, never silently allowed.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use crate::engine::fs::read_text;
use crate::engine::imports::{self, resolve, Import};

const JS_EXTS: [&str; 12] = [
    "ts", "tsx", "d.ts", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "svelte", "astro",
];

pub struct Resolver {
    files: HashSet<String>,
    /// Directories holding at least one Python file, at any depth.
    py_dirs: HashSet<String>,
    ts: Vec<TsScope>,
}

/// The aliases one `tsconfig.json` gives to the files beneath `dir`.
struct TsScope {
    dir: String,
    configs: Vec<TsConfig>,
}

#[derive(Clone, Default)]
struct TsConfig {
    base_url: Option<String>,
    /// The directory `paths` is relative to without a `baseUrl`.
    paths_dir: String,
    paths: Vec<(String, Vec<String>)>,
}

impl Resolver {
    pub fn new(root: &Path, files: &[String]) -> Resolver {
        let mut py_dirs = HashSet::new();
        for f in files.iter().filter(|f| f.ends_with(".py")) {
            let mut dir = f.as_str();
            while let Some((parent, _)) = dir.rsplit_once('/') {
                if !py_dirs.insert(parent.to_string()) {
                    break;
                }
                dir = parent;
            }
        }
        let mut ts: Vec<TsScope> = files
            .iter()
            .filter_map(|f| {
                let (dir, name) = split_dir(f);
                matches!(name, "tsconfig.json" | "jsconfig.json").then(|| ts_scope(root, dir, f))
            })
            .collect();
        // Nearest configuration first.
        ts.sort_by_key(|s| std::cmp::Reverse(s.dir.len()));
        Resolver {
            files: files.iter().cloned().collect(),
            py_dirs,
            ts,
        }
    }

    /// Every import in `text`, resolved from the file at `path`.
    pub fn imports(&self, path: &str, text: &str) -> Vec<Import> {
        let found = imports::extract(path, text);
        match path.rsplit('.').next().unwrap_or("") {
            "rs" => found.into_iter().map(|i| self.rust(path, i)).collect(),
            "py" | "pyi" => found
                .into_iter()
                .flat_map(|i| self.python(path, i))
                .collect(),
            "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte"
            | "astro" => found
                .into_iter()
                .map(|i| self.javascript(path, i))
                .collect(),
            _ => found,
        }
    }

    /// Put the module file that declares the path first, so that
    /// `crate::style::Tone::Dim` points at `src/style.rs`.
    fn rust(&self, path: &str, mut imp: Import) -> Import {
        let head = imp.raw.split("::").next().unwrap_or("");
        if !matches!(head, "crate" | "self" | "super") {
            return imp;
        }
        let root = imports::rust_root(path);
        let mut module = imp.candidates.first().cloned().unwrap_or_default();
        while module.len() > root.len() {
            for file in [format!("{module}.rs"), format!("{module}/mod.rs")] {
                if self.files.contains(&file) {
                    imp.candidates.insert(0, file);
                    return imp;
                }
            }
            match module.rsplit_once('/') {
                Some((parent, _)) => module.truncate(parent.len()),
                None => break,
            }
        }
        imp
    }

    /// `from pkg import name` imports the module `pkg.name` when there is one.
    fn python(&self, path: &str, mut imp: Import) -> Vec<Import> {
        if imp.unresolved {
            return vec![imp];
        }
        let mut base = imp.candidates.first().cloned().unwrap_or_default();
        if imp.raw.starts_with('.') {
            if imp.raw.trim_start_matches('.').is_empty() {
                // `from . import x` in a top-level file: the package is the root.
                base = imports::python_package(path, &imp.raw);
            }
        } else if let Some(root) = self.python_root(path, &base) {
            base = join(&root, &base);
            imp.candidates.insert(0, base.clone());
        }
        let (modules, others): (Vec<String>, Vec<String>) = std::mem::take(&mut imp.names)
            .into_iter()
            .partition(|n| self.is_py_module(&join(&base, n)));
        let mut out: Vec<Import> = modules
            .iter()
            .map(|name| {
                let raw = if imp.raw.ends_with('.') {
                    format!("{}{name}", imp.raw)
                } else {
                    format!("{}.{name}", imp.raw)
                };
                let mut candidates = vec![join(&base, name), raw.clone()];
                candidates.extend(imp.candidates.iter().cloned());
                Import {
                    raw,
                    candidates,
                    ..imp.clone()
                }
            })
            .collect();
        if modules.is_empty() || !others.is_empty() {
            out.push(imp);
        }
        out
    }

    /// The non-root source directory an absolute module is importable from,
    /// such as `src` or `services/api`.
    fn python_root(&self, path: &str, module: &str) -> Option<String> {
        let top = module.split('/').next()?;
        if self.is_py_module(top) {
            return None;
        }
        let mut roots = vec!["src".to_string()];
        let (dir, _) = split_dir(path);
        for (i, _) in dir.match_indices('/') {
            roots.push(dir[..i].to_string());
        }
        roots.push(dir.to_string());
        roots.into_iter().find(|r| {
            // A package is not a source root: Python 3 has no implicit
            // relative imports.
            !r.is_empty()
                && !self.files.contains(&format!("{r}/__init__.py"))
                && self.is_py_module(&join(r, top))
        })
    }

    fn is_py_module(&self, path: &str) -> bool {
        self.py_dirs.contains(path)
            || self.files.contains(&format!("{path}.py"))
            || self.files.contains(&format!("{path}.pyi"))
    }

    fn javascript(&self, path: &str, mut imp: Import) -> Import {
        if imp.unresolved {
            return imp;
        }
        let spec = imp.raw.split('?').next().unwrap_or("").to_string();
        if spec.starts_with('.') {
            let (dir, _) = split_dir(path);
            if let Some(file) = self.js_file(&resolve(dir, &spec)) {
                imp.candidates.push(file);
            }
            return imp;
        }
        // The first place an alias points at when no target exists.
        let mut missing = None;
        for scope in self.ts.iter().filter(|s| is_under(path, &s.dir)) {
            for cfg in &scope.configs {
                if let Some((pattern, targets)) = cfg.targets(&spec) {
                    for t in &targets {
                        if let Some(file) = self.js_file(t) {
                            imp.candidates.splice(0..0, [js_module(t), file]);
                            return imp;
                        }
                    }
                    if pattern != "*" && missing.is_none() {
                        missing = targets.first().cloned();
                    }
                }
                if let Some(base) = &cfg.base_url {
                    let t = resolve(base, &spec);
                    if let Some(file) = self.js_file(&t) {
                        imp.candidates.splice(0..0, [js_module(&t), file]);
                        return imp;
                    }
                }
            }
        }
        // None of these prefixes can start an npm package name.
        let alias_only = ["@/", "~", "#"].iter().any(|p| spec.starts_with(p));
        if missing.is_some() || alias_only {
            imp.unresolved = true;
        }
        if let Some(t) = missing {
            imp.candidates.insert(0, js_module(&t));
        }
        imp
    }

    fn js_file(&self, path: &str) -> Option<String> {
        if self.files.contains(path) {
            return Some(path.to_string());
        }
        // TypeScript sources are imported as `./x.js` under ESM.
        let stem = js_module(path);
        for p in [path, stem.as_str()] {
            for ext in JS_EXTS {
                for file in [format!("{p}.{ext}"), format!("{p}/index.{ext}")] {
                    if self.files.contains(&file) {
                        return Some(file);
                    }
                }
            }
        }
        None
    }
}

impl TsConfig {
    /// The best matching `paths` pattern and the locations it maps `spec` to.
    fn targets(&self, spec: &str) -> Option<(&str, Vec<String>)> {
        let (pattern, targets, star) = self
            .paths
            .iter()
            .filter_map(|(pattern, targets)| match pattern.split_once('*') {
                None => (pattern == spec).then_some((pattern, targets, "", usize::MAX)),
                Some((pre, post)) => {
                    let star = spec.strip_prefix(pre)?.strip_suffix(post)?;
                    Some((pattern, targets, star, pre.len()))
                }
            })
            .max_by_key(|m| m.3)
            .map(|(p, t, star, _)| (p, t, star))?;
        let base = self.base_url.as_deref().unwrap_or(&self.paths_dir);
        let out = targets
            .iter()
            .map(|t| {
                let t = t.replacen('*', star, 1);
                match t.strip_prefix('/') {
                    Some(from_root) => resolve("", from_root),
                    None => resolve(base, &t),
                }
            })
            .collect();
        Some((pattern, out))
    }
}

fn ts_scope(root: &Path, dir: &str, file: &str) -> TsScope {
    let mut configs = vec![load_tsconfig(root, file, dir, 0)];
    // Vite-style solutions keep the aliases in `tsconfig.app.json`.
    let refs = read_jsonc(root, file).unwrap_or(Value::Null);
    for r in refs["references"].as_array().into_iter().flatten() {
        if let Some(p) = r["path"].as_str().filter(|p| p.ends_with(".json")) {
            let target = resolve(dir, p);
            let (ref_dir, _) = split_dir(&target);
            configs.push(load_tsconfig(root, &target, ref_dir, 0));
        }
    }
    TsScope {
        dir: dir.to_string(),
        configs,
    }
}

/// Load a config with everything it `extends`. `leaf` is the directory
/// `${configDir}` stands for.
fn load_tsconfig(root: &Path, file: &str, leaf: &str, depth: usize) -> TsConfig {
    let mut cfg = TsConfig::default();
    let Some(json) = read_jsonc(root, file).filter(|_| depth < 8) else {
        return cfg;
    };
    let (dir, _) = split_dir(file);
    let parents = match &json["extends"] {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    for p in parents.into_iter().filter(|p| p.starts_with('.')) {
        let mut target = resolve(dir, p);
        if !target.ends_with(".json") {
            target.push_str(".json");
        }
        let parent = load_tsconfig(root, &target, leaf, depth + 1);
        if parent.base_url.is_some() {
            cfg.base_url = parent.base_url;
        }
        if !parent.paths.is_empty() {
            cfg.paths = parent.paths;
            cfg.paths_dir = parent.paths_dir;
        }
    }
    let expand = |s: &str| match s.strip_prefix("${configDir}") {
        // A leading `/` marks a path relative to the repository root.
        Some(rest) => format!("/{}", resolve(leaf, rest.trim_start_matches('/'))),
        None => s.to_string(),
    };
    let options = &json["compilerOptions"];
    if let Some(b) = options["baseUrl"].as_str() {
        let b = expand(b);
        cfg.base_url = Some(match b.strip_prefix('/') {
            Some(from_root) => from_root.to_string(),
            None => resolve(dir, &b),
        });
    }
    if let Some(paths) = options["paths"].as_object() {
        cfg.paths_dir = dir.to_string();
        cfg.paths = paths
            .iter()
            .map(|(pattern, targets)| {
                let targets = targets.as_array().into_iter().flatten();
                let targets = targets.filter_map(Value::as_str).map(expand).collect();
                (pattern.clone(), targets)
            })
            .collect();
    }
    cfg
}

/// Read JSON with comments and trailing commas, as TypeScript accepts it.
fn read_jsonc(root: &Path, file: &str) -> Option<Value> {
    let text = read_text(&root.join(file))?;
    let text = text.trim_start_matches('\u{feff}');
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                out.extend(&bytes[start..i]);
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < bytes.len() && !bytes[i..].starts_with(b"*/") {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b @ (b']' | b'}') => {
                while out.last().is_some_and(u8::is_ascii_whitespace) {
                    out.pop();
                }
                if out.last() == Some(&b',') {
                    out.pop();
                }
                out.push(b);
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    serde_json::from_slice(&out).ok()
}

/// The module path of a JavaScript file: its path without a source extension.
fn js_module(path: &str) -> String {
    match path.rsplit_once('.') {
        Some((stem, "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts")) => {
            stem.to_string()
        }
        _ => path.to_string(),
    }
}

fn split_dir(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn join(dir: &str, rest: &str) -> String {
    if dir.is_empty() {
        rest.to_string()
    } else {
        format!("{dir}/{rest}")
    }
}

fn is_under(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests;

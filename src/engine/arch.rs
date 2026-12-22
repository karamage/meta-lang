//! Architecture Dependency Algebra: topological `layers [...]` DAG verification
//! and Tarjan's Strongly Connected Components (SCC) circular-import detector.

use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::diag::suggest;
use crate::engine::imports;
use crate::engine::symbols::{self, LabelInfo, SymbolInfo};
use crate::engine::workspace::{line_starts, shorten, Workspace};
use crate::engine::{Finding, Outcome, Status};
use crate::ir::{CheckKind, FileSet, Gate, LayerSpec, Tier};
use crate::lock::{self, Entries, LOCK_FILE};
use crate::style::plural;

pub(super) fn check_layers(ws: &Workspace, tier: Tier, layers: &[LayerSpec]) -> Outcome {
    let mut total_files = 0usize;
    let mut findings = Vec::new();
    let mut unresolved = Vec::new();

    for (i, lower) in layers.iter().enumerate() {
        let selected: Vec<&str> = ws
            .files
            .iter()
            .filter(|f| lower.files.matches(f))
            .map(String::as_str)
            .collect();
        total_files += selected.len();

        for rel in selected {
            let Some(text) = ws.read_text(rel) else {
                continue;
            };
            let starts = line_starts(&text);
            for imp in ws.imports(rel, &text) {
                let mut hit = false;
                for higher in &layers[i + 1..] {
                    let hits_files = import_hits_fileset(&imp, &higher.files);
                    let hits_targets = higher
                        .targets
                        .iter()
                        .any(|t| imp.candidates.iter().any(|c| t.set.is_match(c)));

                    if hits_files || hits_targets {
                        let raw_line = starts
                            .get(imp.line - 1)
                            .map(|&s| {
                                let end = starts.get(imp.line).map(|e| e - 1).unwrap_or(text.len());
                                shorten(text[s..end].trim_end_matches('\r'), 160)
                            })
                            .unwrap_or_default();
                        findings.push(
                            Finding::at(
                                rel,
                                Some(imp.line),
                                None,
                                format!(
                                    "layer {} (`{}`) imports `{}` from higher layer {} (`{}`)",
                                    lower.index, lower.label, imp.raw, higher.index, higher.label
                                ),
                            )
                            .snippet(raw_line),
                        );
                        hit = true;
                        break;
                    }
                }
                if imp.unresolved && !hit && i + 1 < layers.len() {
                    unresolved.push(unresolved_finding(rel, &imp));
                }
            }
        }
    }

    if total_files == 0 {
        let msg = "no files matched any declared architecture layer";
        return if tier == Tier::Critical {
            Outcome::fail(msg, vec![Finding::msg("check layer globs")])
        } else {
            Outcome::warn(msg)
        };
    }

    let outcome = if findings.is_empty() {
        Outcome::pass(format!(
            "verified {}-layer architecture DAG across {total_files} file{}",
            layers.len(),
            plural(total_files)
        ))
    } else {
        Outcome::fail(
            format!(
                "{} upward layer violation{}",
                findings.len(),
                plural(findings.len())
            ),
            findings,
        )
    };
    with_unresolved(outcome, unresolved)
}

pub(super) fn check_acyclic_imports(ws: &Workspace, tier: Tier, files: &FileSet) -> Outcome {
    let selected: Vec<&str> = ws
        .files
        .iter()
        .filter(|f| files.matches(f))
        .map(String::as_str)
        .collect();
    if selected.is_empty() {
        let msg = format!("no files match {}", files.display());
        return if tier == Tier::Critical {
            Outcome::fail(msg, vec![Finding::msg("check the file glob")])
        } else {
            Outcome::warn(format!("{msg}; check is vacuous"))
        };
    }

    // Map normalized module keys -> node index `0..n`
    let mut key_to_node: HashMap<String, usize> = HashMap::new();
    for (idx, &rel) in selected.iter().enumerate() {
        key_to_node.insert(rel.to_string(), idx);
        let no_ext = strip_ext(rel);
        key_to_node.insert(no_ext.to_string(), idx);
        for suffix in ["/mod", "/index", "/__init__"] {
            if let Some(dir) = no_ext.strip_suffix(suffix) {
                key_to_node.insert(dir.to_string(), idx);
            }
        }
        if rel.ends_with(".rs") {
            if let Some(sub) = no_ext.strip_prefix("src/") {
                let rust_mod = format!("crate/{sub}");
                if let Some(dir) = rust_mod.strip_suffix("/mod") {
                    key_to_node.insert(dir.to_string(), idx);
                }
                key_to_node.insert(rust_mod, idx);
            }
        }
    }

    // Build directed adjacency list: `adj[u]` holds `(v, line, raw)`
    let n = selected.len();
    let mut adj: Vec<BTreeMap<usize, (usize, String)>> = vec![BTreeMap::new(); n];
    let mut unresolved = Vec::new();
    for (u, &rel) in selected.iter().enumerate() {
        let Some(text) = ws.read_text(rel) else {
            continue;
        };
        for imp in ws.imports(rel, &text) {
            if imp.unresolved {
                unresolved.push(unresolved_finding(rel, &imp));
                continue;
            }
            let mut target_node = None;
            for cand in &imp.candidates {
                if let Some(&v) = key_to_node.get(cand) {
                    target_node = Some(v);
                    break;
                }
                if let Some((parent, _)) = cand.rsplit_once('/') {
                    if let Some(&v) = key_to_node.get(parent) {
                        target_node = Some(v);
                        break;
                    }
                }
            }
            if let Some(v) = target_node {
                // A submodule using items of the module that declares it is how
                // Rust modules nest, not a cycle between peers.
                let nests = imp.raw.starts_with("super")
                    && selected[v]
                        .strip_suffix("mod.rs")
                        .is_some_and(|dir| rel.starts_with(dir));
                if v != u && !nests {
                    adj[u].entry(v).or_insert((imp.line, imp.raw.clone()));
                }
            }
        }
    }

    // Tarjan's Strongly Connected Components algorithm
    struct Tarjan<'a> {
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        adj: &'a [BTreeMap<usize, (usize, String)>],
        sccs: Vec<Vec<usize>>,
    }

    impl<'a> Tarjan<'a> {
        fn strongconnect(&mut self, v: usize) {
            self.indices[v] = Some(self.index);
            self.lowlink[v] = self.index;
            self.index += 1;
            self.stack.push(v);
            self.on_stack[v] = true;

            for &w in self.adj[v].keys() {
                if self.indices[w].is_none() {
                    self.strongconnect(w);
                    self.lowlink[v] = self.lowlink[v].min(self.lowlink[w]);
                } else if self.on_stack[w] {
                    self.lowlink[v] = self.lowlink[v].min(self.indices[w].unwrap());
                }
            }

            if Some(self.lowlink[v]) == self.indices[v] {
                let mut comp = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack[w] = false;
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                if comp.len() > 1 {
                    comp.sort();
                    self.sccs.push(comp);
                }
            }
        }
    }

    let mut tarjan = Tarjan {
        index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        adj: &adj,
        sccs: Vec::new(),
    };
    for v in 0..n {
        if tarjan.indices[v].is_none() {
            tarjan.strongconnect(v);
        }
    }

    if tarjan.sccs.is_empty() {
        let outcome = Outcome::pass(format!(
            "no circular imports across {} file{}",
            selected.len(),
            plural(selected.len())
        ));
        return with_unresolved(outcome, unresolved);
    }

    let mut findings = Vec::new();
    for comp in &tarjan.sccs {
        let start = comp[0];
        let cycle = shortest_cycle_in_scc(start, comp, &adj);
        let chain = cycle
            .windows(2)
            .map(|pair| {
                let u = pair[0];
                let v = pair[1];
                let (line, _) = &adj[u][&v];
                format!("{}:{line}", selected[u])
            })
            .chain(std::iter::once(selected[start].to_string()))
            .collect::<Vec<_>>()
            .join(" -> ");
        let first_next = cycle.get(1).copied().unwrap_or(start);
        let (first_line, ref first_raw) = adj[start][&first_next];
        findings.push(Finding::at(
            selected[start],
            Some(first_line),
            None,
            format!("circular import cycle ({first_raw}): {chain}"),
        ));
    }

    Outcome::fail(
        format!(
            "{} circular import cycle{} detected",
            findings.len(),
            plural(findings.len())
        ),
        findings,
    )
}

fn shortest_cycle_in_scc(
    start: usize,
    comp: &[usize],
    adj: &[BTreeMap<usize, (usize, String)>],
) -> Vec<usize> {
    let in_comp = |x: usize| comp.binary_search(&x).is_ok();
    let mut parent: HashMap<usize, usize> = HashMap::new();
    let mut q = VecDeque::new();
    for &next in adj[start].keys() {
        if in_comp(next) {
            if next == start {
                return vec![start, start];
            }
            parent.insert(next, start);
            q.push_back(next);
        }
    }
    while let Some(u) = q.pop_front() {
        for &v in adj[u].keys() {
            if !in_comp(v) {
                continue;
            }
            if v == start {
                let mut path = vec![start, u];
                let mut cur = u;
                while let Some(&p) = parent.get(&cur) {
                    path.push(p);
                    if p == start {
                        break;
                    }
                    cur = p;
                }
                path.reverse();
                return path;
            }
            if let std::collections::hash_map::Entry::Vacant(e) = parent.entry(v) {
                e.insert(u);
                q.push_back(v);
            }
        }
    }
    vec![start]
}

fn strip_ext(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.contains('/') => stem,
        _ => path,
    }
}

pub(super) fn unresolved_finding(rel: &str, imp: &imports::Import) -> Finding {
    Finding::at(
        rel,
        Some(imp.line),
        None,
        format!("cannot resolve `{}` statically", imp.raw),
    )
}

/// An import nobody could resolve may cross the boundary, so a clean result
/// becomes a warning, which `--strict` turns into a failure.
pub(super) fn with_unresolved(mut outcome: Outcome, unresolved: Vec<Finding>) -> Outcome {
    if unresolved.is_empty() {
        return outcome;
    }
    outcome.summary.push_str(&format!(
        "; {} unresolved import{} not checked",
        unresolved.len(),
        plural(unresolved.len())
    ));
    if outcome.status == Status::Pass {
        outcome.status = Status::Warn;
        outcome.findings = unresolved;
    }
    outcome
}

/// Returns true if an extracted import candidate matches any file in `target_files`.
pub fn import_hits_fileset(imp: &imports::Import, target_files: &FileSet) -> bool {
    if target_files.is_empty() {
        return false;
    }
    imp.candidates.iter().any(|c| {
        target_files.matches(c)
            || MODULE_SUFFIXES
                .iter()
                .any(|suffix| target_files.matches(&format!("{c}{suffix}")))
    })
}

/// What a module path may be missing to name its file.
const MODULE_SUFFIXES: [&str; 25] = [
    ".rs",
    ".ts",
    ".tsx",
    ".mts",
    ".cts",
    ".js",
    ".jsx",
    ".mjs",
    ".cjs",
    ".py",
    ".go",
    ".c",
    ".h",
    ".cc",
    ".cpp",
    ".hpp",
    ".java",
    ".kt",
    ".scala",
    "/mod.rs",
    "/index.ts",
    "/index.tsx",
    "/index.js",
    "/index.jsx",
    "/__init__.py",
];

/// Returns true if an extracted import matches any declared external package.
pub fn import_hits_packages(path: &str, imp: &imports::Import, packages: &[String]) -> bool {
    if packages.is_empty() {
        return false;
    }
    let ext_pkg = imports::external_package(path, &imp.raw);
    packages.iter().any(|pkg| {
        let norm = pkg.replace('-', "_");
        ext_pkg.as_deref() == Some(pkg.as_str())
            || ext_pkg.as_deref() == Some(norm.as_str())
            || imp.raw == *pkg
            || imp.raw.starts_with(&format!("{pkg}::"))
            || imp.raw.starts_with(&format!("{norm}::"))
            || imp.raw.starts_with(&format!("{pkg}/"))
            || imp.candidates.iter().any(|c| c == pkg || c == &norm)
    })
}

pub(super) struct ForbidCheck<'a> {
    pub component: &'a str,
    pub files: &'a FileSet,
    pub target: &'a str,
    pub target_files: &'a FileSet,
    pub target_packages: &'a [String],
    pub reason: Option<&'a str>,
}

pub(super) fn check_component_forbid(ws: &Workspace, tier: Tier, cfg: &ForbidCheck<'_>) -> Outcome {
    let ForbidCheck {
        component,
        files,
        target,
        target_files,
        target_packages,
        reason,
    } = *cfg;
    let selected: Vec<&str> = ws
        .files
        .iter()
        .filter(|f| files.matches(f))
        .map(String::as_str)
        .collect();
    if selected.is_empty() {
        let msg = format!(
            "component `{component}` owns no files matching {}",
            files.display()
        );
        return if tier == Tier::Critical {
            Outcome::fail(msg, vec![Finding::msg("check the component `owns` globs")])
        } else {
            Outcome::warn(format!("{msg}; boundary check is vacuous"))
        };
    }

    // Collect a live non-violating import precedent in the same component when
    // helpful so agents see how peer files route dependencies cleanly.
    let mut findings = Vec::new();
    let mut allowed_precedent: Option<String> = None;
    let mut unresolved = Vec::new();

    for &rel in &selected {
        let Some(text) = ws.read_text(rel) else {
            continue;
        };
        let starts = line_starts(&text);
        for imp in ws.imports(rel, &text) {
            let hits_internal = import_hits_fileset(&imp, target_files);
            let hits_pkg = import_hits_packages(rel, &imp, target_packages);
            if hits_internal || hits_pkg {
                let raw_line = starts
                    .get(imp.line - 1)
                    .map(|&s| {
                        let end = starts.get(imp.line).map(|e| e - 1).unwrap_or(text.len());
                        shorten(text[s..end].trim_end_matches('\r'), 160)
                    })
                    .unwrap_or_default();
                let why = reason.map(|r| format!(" ({r})")).unwrap_or_default();
                findings.push(
                    Finding::at(
                        rel,
                        Some(imp.line),
                        None,
                        format!(
                            "component `{component}` imports `{}` (forbidden target `{target}`){why}",
                            imp.raw
                        ),
                    )
                    .snippet(raw_line),
                );
            } else if imp.unresolved {
                unresolved.push(unresolved_finding(rel, &imp));
            } else if allowed_precedent.is_none()
                && !import_hits_fileset(&imp, files)
                && !imp.raw.starts_with("std::")
            {
                allowed_precedent = Some(format!("{rel}:{} imports `{}`", imp.line, imp.raw));
            }
        }
    }

    let outcome = if findings.is_empty() {
        Outcome::pass(format!(
            "component `{component}` respects `forbids {target}` across {} file{}",
            selected.len(),
            plural(selected.len())
        ))
    } else {
        if let Some(prec) = allowed_precedent {
            if let Some(first) = findings.first_mut() {
                first
                    .message
                    .push_str(&format!("  [allowed peer precedent: {prec}]"));
            }
        }
        Outcome::fail(
            format!(
                "{} forbidden dependency violation{} (`{component}` -> `{target}`)",
                findings.len(),
                plural(findings.len())
            ),
            findings,
        )
    };
    with_unresolved(outcome, unresolved)
}

/// Resolve all symbols matching `symbol` (optionally scoped to `file`) in `ws`.
/// Accepts `.` as an alias for `::` (e.g. `Class.method` == `Class::method`),
/// and falls back to matching trailing `::symbol` when unambiguous.
pub fn resolve_symbol(ws: &Workspace, symbol: &str, file: Option<&str>) -> Vec<SymbolInfo> {
    let norm = symbol.replace('.', "::");
    let mut exact = Vec::new();
    let mut suffix = Vec::new();
    let files: Vec<&str> = match file {
        Some(f) => vec![f],
        None => ws.files.iter().map(String::as_str).collect(),
    };
    for rel in files {
        let Some(text) = ws.read_text(rel) else {
            continue;
        };
        for s in symbols::extract_symbols(rel, &text) {
            if s.name == norm {
                exact.push(s);
            } else if !norm.contains("::") && s.name.rsplit("::").next() == Some(norm.as_str()) {
                suffix.push(s);
            }
        }
    }
    if !exact.is_empty() {
        exact
    } else {
        suffix
    }
}

/// Resolve all `@meta-label <tag>` occurrences in `ws`.
pub fn resolve_label(ws: &Workspace, tag: &str) -> Vec<LabelInfo> {
    let mut matches = Vec::new();
    for rel in &ws.files {
        let Some(text) = ws.read_text(rel) else {
            continue;
        };
        if !text.contains("@meta-label") && !text.contains("@ael-label") {
            continue;
        }
        for l in symbols::extract_labels(rel, &text) {
            if l.tag == tag {
                matches.push(l);
            }
        }
    }
    matches
}

/// Compute lockfile entries for all `lock symbol` and `lock label` declarations
/// in `gate` (both inside `component` blocks and standalone `req` checks).
pub fn compute_anchor_locks(gate: &Gate, ws: &Workspace) -> Entries {
    let mut entries = Entries::new();
    for req in &gate.requirements {
        for ch in &req.checks {
            match &ch.kind {
                CheckKind::LockSymbol { symbol, file } => {
                    let found = resolve_symbol(ws, symbol, file.as_deref());
                    if found.len() == 1 {
                        let s = &found[0];
                        entries
                            .insert(lock::symbol_key(&s.file, &s.name), s.signature_hash.clone());
                    }
                }
                CheckKind::LockLabel { tag } => {
                    let found = resolve_label(ws, tag);
                    if !found.is_empty() {
                        let mut hashes: Vec<&str> =
                            found.iter().map(|l| l.scope_hash.as_str()).collect();
                        hashes.sort();
                        let combined = hashes.join("\n");
                        entries.insert(lock::label_key(tag), lock::hash_bytes(combined.as_bytes()));
                    }
                }
                CheckKind::LockVerifier { path, .. } => {
                    let abs = ws.abs(path);
                    if let Ok(h) = lock::hash_file(&abs) {
                        entries.insert(lock::verifier_key(path), h);
                    }
                }
                _ => {}
            }
        }
    }
    entries
}

pub(super) fn check_lock_symbol(
    ws: &Workspace,
    symbol: &str,
    file: Option<&str>,
    locked: Option<&Entries>,
) -> Outcome {
    let found = resolve_symbol(ws, symbol, file);
    if found.is_empty() {
        let mut msg = match file {
            Some(f) => format!("locked symbol `{symbol}` not found in `{f}`"),
            None => format!("locked symbol `{symbol}` not found in workspace"),
        };
        if let Some(f) = file {
            if let Some(text) = ws.read_text(f) {
                let syms = symbols::extract_symbols(f, &text);
                let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
                if let Some(near) = suggest(symbol, names) {
                    msg.push_str(&format!(
                        " (near: `{near}` — fix: `lock symbol \"{near}\" in \"{f}\"`)"
                    ));
                }
            }
        } else {
            let mut candidates: Vec<(String, String)> = Vec::new();
            for rel in &ws.files {
                if let Some(text) = ws.read_text(rel) {
                    for s in symbols::extract_symbols(rel, &text) {
                        candidates.push((s.name, s.file));
                    }
                }
            }
            if let Some(near) = suggest(symbol, candidates.iter().map(|(n, _)| n.as_str())) {
                if let Some((_, nf)) = candidates.iter().find(|(n, _)| n == near) {
                    msg.push_str(&format!(
                        " (near: `{near}` in `{nf}` — fix: `lock symbol \"{near}\" in \"{nf}\"`)"
                    ));
                }
            }
        }
        return Outcome::fail(
            format!("broken symbol anchor `{symbol}`"),
            vec![Finding::at(file.unwrap_or("."), None, None, msg)],
        );
    }
    if found.len() > 1 {
        let locs: Vec<Finding> = found
            .iter()
            .map(|s| {
                Finding::at(
                    &s.file,
                    Some(s.line),
                    None,
                    format!("candidate `{}`: {}", s.name, s.signature),
                )
            })
            .collect();
        return Outcome::fail(
            format!(
                "ambiguous symbol `{symbol}` ({} matches); specify `in \"<file>\"`",
                found.len()
            ),
            locs,
        );
    }
    let sym = &found[0];
    let key = lock::symbol_key(&sym.file, &sym.name);
    if let Some(entries) = locked {
        match entries.get(&key) {
            Some(h) if h == &sym.signature_hash => Outcome::pass(format!(
                "signature `{}` in {}:{} matches {LOCK_FILE}",
                sym.name, sym.file, sym.line
            )),
            Some(prev) => Outcome::fail(
                format!("locked signature `{}` changed", sym.name),
                vec![Finding::at(
                    &sym.file,
                    Some(sym.line),
                    None,
                    format!(
                        "signature hash {} differs from locked {} (`{}`)",
                        &sym.signature_hash[..12],
                        &prev[..12],
                        sym.signature
                    ),
                )],
            ),
            None => Outcome::warn(format!(
                "symbol `{}` resolved at {}:{} but not pinned in {LOCK_FILE} (run `meta lock`)",
                sym.name, sym.file, sym.line
            )),
        }
    } else {
        Outcome::pass(format!(
            "symbol `{}` resolved at {}:{} (run `meta lock` to pin signature)",
            sym.name, sym.file, sym.line
        ))
    }
}

pub(super) fn check_lock_label(ws: &Workspace, tag: &str, locked: Option<&Entries>) -> Outcome {
    let found = resolve_label(ws, tag);
    if found.is_empty() {
        return Outcome::fail(
            format!("missing `@meta-label {tag}` anchor"),
            vec![Finding::msg(format!(
                "no source file contains `// @meta-label {tag}` or `# @meta-label {tag}`"
            ))],
        );
    }
    let mut hashes: Vec<&str> = found.iter().map(|l| l.scope_hash.as_str()).collect();
    hashes.sort();
    let combined_hash = lock::hash_bytes(hashes.join("\n").as_bytes());
    let key = lock::label_key(tag);
    if let Some(entries) = locked {
        match entries.get(&key) {
            Some(h) if h == &combined_hash => Outcome::pass(format!(
                "`@meta-label {tag}` ({} section{}) matches {LOCK_FILE}",
                found.len(),
                plural(found.len())
            )),
            Some(prev) => {
                let findings = found
                    .iter()
                    .map(|l| {
                        Finding::at(
                            &l.file,
                            Some(l.line),
                            None,
                            format!(
                                "`@meta-label {tag}` (lines {}-{}) changed (hash {}, locked {})",
                                l.line,
                                l.end_line,
                                &combined_hash[..12],
                                &prev[..12]
                            ),
                        )
                    })
                    .collect();
                Outcome::fail(format!("locked `@meta-label {tag}` was modified"), findings)
            }
            None => Outcome::warn(format!(
                "`@meta-label {tag}` found ({} section{}) but not pinned in {LOCK_FILE} (run `meta lock`)",
                found.len(),
                plural(found.len())
            )),
        }
    } else {
        Outcome::pass(format!(
            "`@meta-label {tag}` resolved ({} section{}; run `meta lock` to pin)",
            found.len(),
            plural(found.len())
        ))
    }
}

/// Enforce `internal` component visibility: no file outside `parent`'s subtree
/// may import files owned by `component`.
pub(super) fn check_component_visibility(
    ws: &Workspace,
    component: &str,
    parent: &str,
    allowed_files: &FileSet,
    target_files: &FileSet,
) -> Outcome {
    let mut findings = Vec::new();
    let mut scanned = 0usize;
    let mut unresolved = Vec::new();
    for rel in &ws.files {
        if allowed_files.matches(rel) || target_files.matches(rel) {
            continue;
        }
        let Some(text) = ws.read_text(rel) else {
            continue;
        };
        scanned += 1;
        let starts = line_starts(&text);
        for imp in ws.imports(rel, &text) {
            if import_hits_fileset(&imp, target_files) {
                let raw_line = starts
                    .get(imp.line - 1)
                    .map(|&s| {
                        let end = starts.get(imp.line).map(|e| e - 1).unwrap_or(text.len());
                        shorten(text[s..end].trim_end_matches('\r'), 160)
                    })
                    .unwrap_or_default();
                findings.push(
                    Finding::at(
                        rel,
                        Some(imp.line),
                        None,
                        format!(
                            "`{rel}` imports `{}` from internal component `{component}` (private to `{parent}`)",
                            imp.raw
                        ),
                    )
                    .snippet(raw_line),
                );
            } else if imp.unresolved {
                unresolved.push(unresolved_finding(rel, &imp));
            }
        }
    }
    let outcome = if findings.is_empty() {
        Outcome::pass(format!(
            "internal component `{component}` stays private to `{parent}` across {scanned} external file{}",
            plural(scanned)
        ))
    } else {
        Outcome::fail(
            format!(
                "{} visibility violation{} against internal component `{component}`",
                findings.len(),
                plural(findings.len())
            ),
            findings,
        )
    };
    with_unresolved(outcome, unresolved)
}

/// Verify that a component's `verified_by` verifier file exists and (when
/// `meta.lock` is present) has not been tampered with since it was locked.
pub(super) fn check_lock_verifier(
    ws: &Workspace,
    component: &str,
    path: &str,
    locked: Option<&Entries>,
) -> Outcome {
    let abs = ws.abs(path);
    if !abs.exists() {
        let mut msg = format!("bound verifier `{path}` for component `{component}` does not exist");
        if let Some(near) = suggest(path, ws.files.iter().map(String::as_str)) {
            msg.push_str(&format!(
                " (near: `{near}` — fix: `verified_by \"{near}\"`)"
            ));
        }
        return Outcome::fail(
            format!("missing verifier `{path}`"),
            vec![Finding::at(path, None, None, msg)],
        );
    }
    let Ok(cur_hash) = lock::hash_file(&abs) else {
        return Outcome::fail(
            format!("unreadable verifier `{path}`"),
            vec![Finding::at(
                path,
                None,
                None,
                format!("cannot read bound verifier `{path}`"),
            )],
        );
    };
    let key = lock::verifier_key(path);
    if let Some(entries) = locked {
        match entries.get(&key) {
            Some(h) if h == &cur_hash => Outcome::pass(format!(
                "verifier `{path}` matches {LOCK_FILE} ({})",
                &cur_hash[..12]
            )),
            Some(prev) => Outcome::fail(
                format!("bound verifier `{path}` was modified"),
                vec![Finding::at(
                    path,
                    None,
                    None,
                    format!(
                        "verifier hash {} differs from locked {} in {LOCK_FILE}; do not weaken bound tests",
                        &cur_hash[..12],
                        &prev[..12]
                    ),
                )],
            ),
            None => Outcome::warn(format!(
                "verifier `{path}` exists but is not pinned in {LOCK_FILE} (run `meta lock`)"
            )),
        }
    } else {
        Outcome::pass(format!(
            "verifier `{path}` exists (run `meta lock` to pin integrity hash)"
        ))
    }
}

/// Current UTC date formatted as `YYYY-MM-DD` (zero external dependencies via
/// Howard Hinnant's civil-from-days formula). Honors `META_TODAY=YYYY-MM-DD`
/// for deterministic tests.
pub fn today_iso() -> String {
    if let Ok(override_date) = std::env::var("META_TODAY") {
        let s = override_date.trim();
        if s.len() == 10 && s.as_bytes()[4] == b'-' && s.as_bytes()[7] == b'-' {
            return s.to_string();
        }
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let z = (secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

pub(super) fn finding_fingerprint(req_id: &str, kind: &str, f: &Finding) -> String {
    format!(
        "{req_id}|{kind}|{}|{}",
        f.file.as_deref().unwrap_or(""),
        f.message
    )
}

pub(super) fn compute_base_finding_keys(
    gate: &Gate,
    root: &std::path::Path,
    base: &str,
    spec_rel: &str,
) -> Option<std::collections::HashSet<String>> {
    let tmp = std::env::temp_dir().join(format!(
        "meta-only-new-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp).ok()?;
    let tar = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["archive", "--format=tar", base])
        .output()
        .ok()?;
    if !tar.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        return None;
    }
    let mut untar = std::process::Command::new("tar")
        .arg("-xf")
        .arg("-")
        .arg("-C")
        .arg(&tmp)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = untar.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(&tar.stdout);
    }
    let ok = untar.wait().ok().is_some_and(|s| s.success());
    if !ok {
        let _ = std::fs::remove_dir_all(&tmp);
        return None;
    }
    let base_rep = crate::engine::run(
        gate,
        &crate::engine::Options {
            root: tmp.clone(),
            spec_rel: spec_rel.to_string(),
            base: Some(base.to_string()),
            only: Vec::new(),
            fail_fast: false,
            allow_ruler_changes: true,
            strict: false,
            only_new: false,
            skip_exec: true,
            save_failure: None,
        },
    );
    let _ = std::fs::remove_dir_all(&tmp);
    let mut keys = std::collections::HashSet::new();
    for req in &base_rep.requirements {
        let req_id = req.id.as_deref().unwrap_or("");
        for ch in &req.checks {
            if ch.status == crate::engine::Status::Fail {
                for f in &ch.findings {
                    keys.insert(finding_fingerprint(req_id, ch.kind, f));
                }
            }
        }
    }
    Some(keys)
}

//! Architecture Dependency Algebra: topological `layers [...]` DAG verification
//! and Tarjan's Strongly Connected Components (SCC) circular-import detector.

use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::engine::imports;
use crate::engine::workspace::{line_starts, shorten, Workspace};
use crate::engine::{Finding, Outcome};
use crate::ir::{FileSet, LayerSpec, Tier};
use crate::style::plural;

pub(super) fn check_layers(ws: &Workspace, tier: Tier, layers: &[LayerSpec]) -> Outcome {
    let mut total_files = 0usize;
    let mut findings = Vec::new();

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
            for imp in imports::extract(rel, &text) {
                for higher in &layers[i + 1..] {
                    let hits_files = imp.candidates.iter().any(|c| {
                        higher.files.matches(c)
                            || higher.files.matches(&format!("{c}.rs"))
                            || higher.files.matches(&format!("{c}.ts"))
                            || higher.files.matches(&format!("{c}.tsx"))
                            || higher.files.matches(&format!("{c}.js"))
                            || higher.files.matches(&format!("{c}.py"))
                            || higher.files.matches(&format!("{c}/mod.rs"))
                            || higher.files.matches(&format!("{c}/index.ts"))
                    });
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
                        break;
                    }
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

    if findings.is_empty() {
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
    }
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
    for (u, &rel) in selected.iter().enumerate() {
        let Some(text) = ws.read_text(rel) else {
            continue;
        };
        for imp in imports::extract(rel, &text) {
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
                if v != u {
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
        return Outcome::pass(format!(
            "no circular imports across {} file{}",
            selected.len(),
            plural(selected.len())
        ));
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

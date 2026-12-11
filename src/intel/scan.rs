//! `meta scan`: neutral codebase topology, manifest discovery, import graph,
//! Tarjan SCC cycle detection, one-way boundary candidates, Git churn hotspots,
//! and hidden temporal coupling (co-change without imports). Works with or
//! without a `gate.meta` file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde::Serialize;

use crate::engine::imports;
use crate::engine::symbols;
use crate::engine::workspace::Workspace;
use crate::intel::{
    git_activity, is_non_production, is_source_file, CoChange, Hotspot, DEFAULT_GIT_WINDOW,
};
use crate::style::{paint, Tone};

#[derive(Debug, Clone, Serialize)]
pub struct ManifestUnit {
    pub kind: &'static str,
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupSummary {
    pub group: String,
    pub files: usize,
    pub loc: usize,
    pub public_symbols: usize,
    pub fan_in: usize,
    pub fan_out: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct EdgeCount {
    pub from: String,
    pub to: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExternalDep {
    pub package: String,
    pub files: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub root: String,
    pub total_files: usize,
    pub source_files: usize,
    pub test_files: usize,
    pub total_loc: usize,
    pub public_symbols: usize,
    pub languages: BTreeMap<String, usize>,
    pub units: Vec<ManifestUnit>,
    pub groups: Vec<GroupSummary>,
    pub one_way_boundaries: Vec<EdgeCount>,
    pub cycles: Vec<Vec<String>>,
    pub external_deps: Vec<ExternalDep>,
    pub hotspots: Vec<Hotspot>,
    pub cochange: Vec<CoChange>,
    pub commits_scanned: usize,
}

pub struct ScanOptions {
    pub git_window: usize,
    pub limit: usize,
    pub section: Option<String>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            git_window: DEFAULT_GIT_WINDOW,
            limit: 15,
            section: None,
        }
    }
}

pub fn run(root: &Path, opts: &ScanOptions) -> ScanReport {
    let ws = Workspace::scan(root, "HEAD");
    let units = discover_manifests(&ws);

    let mut languages: BTreeMap<String, usize> = BTreeMap::new();
    let mut source_files = Vec::new();
    let mut test_files = 0usize;
    let mut total_loc = 0usize;
    let mut total_pub_syms = 0usize;

    let mut group_files: BTreeMap<String, usize> = BTreeMap::new();
    let mut group_loc: BTreeMap<String, usize> = BTreeMap::new();
    let mut group_syms: BTreeMap<String, usize> = BTreeMap::new();
    let mut file_loc: HashMap<String, usize> = HashMap::new();

    // Normalized lookup for resolving imports -> target source file
    let mut key_to_file: HashMap<String, String> = HashMap::new();
    for rel in &ws.files {
        if !is_source_file(rel) {
            continue;
        }
        if is_non_production(rel) {
            test_files += 1;
            continue;
        }
        source_files.push(rel.clone());
        let ext = rel.rsplit('.').next().unwrap_or("other");
        *languages.entry(lang_name(ext).to_string()).or_insert(0) += 1;

        key_to_file.insert(rel.clone(), rel.clone());
        let no_ext = strip_ext(rel);
        key_to_file.insert(no_ext.to_string(), rel.clone());
        for suffix in ["/mod", "/index", "/__init__"] {
            if let Some(dir) = no_ext.strip_suffix(suffix) {
                key_to_file.insert(dir.to_string(), rel.clone());
            }
        }
        if rel.ends_with(".rs") {
            if let Some(sub) = no_ext.strip_prefix("src/") {
                let rust_mod = format!("crate/{sub}");
                if let Some(dir) = rust_mod.strip_suffix("/mod") {
                    key_to_file.insert(dir.to_string(), rel.clone());
                }
                key_to_file.insert(rust_mod, rel.clone());
            }
        }
    }

    let mut group_edges: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut file_import_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    let mut ext_pkg_files: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for rel in &source_files {
        let Some(text) = ws.read_text(rel) else {
            continue;
        };
        let loc = text.lines().count();
        total_loc += loc;
        file_loc.insert(rel.clone(), loc);

        let syms = symbols::extract_symbols(rel, &text);
        let pub_count = syms.iter().filter(|s| s.public).count();
        total_pub_syms += pub_count;

        let g = group_of(rel);
        *group_files.entry(g.clone()).or_insert(0) += 1;
        *group_loc.entry(g.clone()).or_insert(0) += loc;
        *group_syms.entry(g.clone()).or_insert(0) += pub_count;

        for imp in imports::extract(rel, &text) {
            let mut target_file = None;
            for cand in &imp.candidates {
                if let Some(tf) = key_to_file.get(cand) {
                    target_file = Some(tf.clone());
                    break;
                }
                if let Some((parent, _)) = cand.rsplit_once('/') {
                    if let Some(tf) = key_to_file.get(parent) {
                        target_file = Some(tf.clone());
                        break;
                    }
                }
            }
            if let Some(tf) = target_file {
                let tg = group_of(&tf);
                let pair = if rel < &tf {
                    (rel.clone(), tf.clone())
                } else {
                    (tf.clone(), rel.clone())
                };
                file_import_pairs.insert(pair);
                if tg != g {
                    *group_edges.entry((g.clone(), tg)).or_insert(0) += 1;
                }
            } else if let Some(pkg) = imports::external_package(rel, &imp.raw) {
                ext_pkg_files.entry(pkg).or_default().insert(rel.clone());
            }
        }
    }

    // Fan-in / fan-out & one-way edges
    let mut fan_in: HashMap<String, usize> = HashMap::new();
    let mut fan_out: HashMap<String, usize> = HashMap::new();
    let mut one_way = Vec::new();
    for ((from, to), &cnt) in &group_edges {
        *fan_out.entry(from.clone()).or_insert(0) += 1;
        *fan_in.entry(to.clone()).or_insert(0) += 1;
        if !group_edges.contains_key(&(to.clone(), from.clone())) {
            one_way.push(EdgeCount {
                from: from.clone(),
                to: to.clone(),
                count: cnt,
            });
        }
    }
    one_way.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.from.cmp(&b.from)));

    // Tarjan SCC on group graph
    let group_names: Vec<String> = group_files.keys().cloned().collect();
    let cycles = find_group_cycles(&group_names, &group_edges);

    let mut groups: Vec<GroupSummary> = group_names
        .iter()
        .map(|g| GroupSummary {
            group: g.clone(),
            files: group_files.get(g).copied().unwrap_or(0),
            loc: group_loc.get(g).copied().unwrap_or(0),
            public_symbols: group_syms.get(g).copied().unwrap_or(0),
            fan_in: fan_in.get(g).copied().unwrap_or(0),
            fan_out: fan_out.get(g).copied().unwrap_or(0),
        })
        .collect();
    groups.sort_by(|a, b| b.loc.cmp(&a.loc).then_with(|| a.group.cmp(&b.group)));

    let mut external_deps: Vec<ExternalDep> = ext_pkg_files
        .into_iter()
        .map(|(package, fs)| ExternalDep {
            package,
            files: fs.len(),
        })
        .collect();
    external_deps.sort_by(|a, b| {
        b.files
            .cmp(&a.files)
            .then_with(|| a.package.cmp(&b.package))
    });

    // Git churn hotspots & co-change
    let git = git_activity(root, opts.git_window);
    let mut hotspots: Vec<Hotspot> = git
        .file_commits
        .iter()
        .filter_map(|(f, &commits)| {
            let &loc = file_loc.get(f)?;
            Some(Hotspot {
                file: f.clone(),
                commits,
                loc,
                score: commits * loc,
            })
        })
        .collect();
    hotspots.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.file.cmp(&b.file)));

    let mut cochange: Vec<CoChange> = git
        .pair_commits
        .into_iter()
        .filter(|(a, b, _, _)| file_loc.contains_key(a) || file_loc.contains_key(b))
        .map(|(a, b, shared_commits, jaccard)| {
            let pair = if a < b {
                (a.clone(), b.clone())
            } else {
                (b.clone(), a.clone())
            };
            CoChange {
                a,
                b,
                shared_commits,
                jaccard,
                has_import: file_import_pairs.contains(&pair),
            }
        })
        .collect();
    // Rank hidden coupling (no direct import) first
    cochange.sort_by(|x, y| {
        x.has_import
            .cmp(&y.has_import)
            .then_with(|| y.shared_commits.cmp(&x.shared_commits))
            .then_with(|| y.jaccard.total_cmp(&x.jaccard))
    });

    let cap = |n: usize| if opts.limit == 0 { usize::MAX } else { n };
    one_way.truncate(cap(opts.limit));
    external_deps.truncate(cap(opts.limit));
    hotspots.truncate(cap(opts.limit));
    cochange.truncate(cap(opts.limit));

    ScanReport {
        root: root.display().to_string(),
        total_files: ws.files.len(),
        source_files: source_files.len(),
        test_files,
        total_loc,
        public_symbols: total_pub_syms,
        languages,
        units,
        groups,
        one_way_boundaries: one_way,
        cycles,
        external_deps,
        hotspots,
        cochange,
        commits_scanned: git.commits_scanned,
    }
}

pub fn render_human(r: &ScanReport, section: Option<&str>, color: bool) -> String {
    let mut out = String::new();
    let langs = r
        .languages
        .iter()
        .map(|(k, v)| format!("{k} ({v})"))
        .collect::<Vec<_>>()
        .join(", ");
    out.push_str(&format!(
        "{}  {} source files ({} test) · {} LOC · {} public symbols\n",
        paint("meta scan", Tone::Accent, color),
        r.source_files,
        r.test_files,
        r.total_loc,
        r.public_symbols
    ));
    if !langs.is_empty() {
        out.push_str(&format!("  languages: {langs}\n"));
    }

    let show = |name: &str| section.is_none() || section == Some(name);

    if show("units") && !r.units.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint("Units / Manifests", Tone::Strong, color)
        ));
        for u in &r.units {
            out.push_str(&format!("  [{}] {} ({})\n", u.kind, u.name, u.path));
        }
    }

    if show("groups") && !r.groups.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint(
                "Module Groups (candidates for `component`)",
                Tone::Strong,
                color
            )
        ));
        for g in &r.groups {
            out.push_str(&format!(
                "  {:<24} {:>3} files  {:>6} LOC  {:>4} pub  in:{} out:{}\n",
                g.group, g.files, g.loc, g.public_symbols, g.fan_in, g.fan_out
            ));
        }
    }

    if show("cycles") {
        out.push_str(&format!(
            "\n{}\n",
            paint("Circular Dependencies", Tone::Strong, color)
        ));
        if r.cycles.is_empty() {
            out.push_str(&format!(
                "  {} none detected across {} groups\n",
                paint("✓", Tone::Ok, color),
                r.groups.len()
            ));
        } else {
            for cyc in &r.cycles {
                out.push_str(&format!(
                    "  {} {}\n",
                    paint("✗", Tone::Error, color),
                    cyc.join(" <-> ")
                ));
            }
        }
    }

    if show("one-way") && !r.one_way_boundaries.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint(
                "One-Way Edges (candidates for `layers` / `forbids`)",
                Tone::Strong,
                color
            )
        ));
        for e in &r.one_way_boundaries {
            out.push_str(&format!(
                "  {} -> {}  ({} imports)\n",
                e.from, e.to, e.count
            ));
        }
    }

    if show("external") && !r.external_deps.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint("External Dependencies", Tone::Strong, color)
        ));
        for e in &r.external_deps {
            out.push_str(&format!("  {:<28} ({} files)\n", e.package, e.files));
        }
    }

    if show("hotspots") && !r.hotspots.is_empty() {
        out.push_str(&format!(
            "\n{} {}\n",
            paint("Git Churn Hotspots", Tone::Strong, color),
            paint(
                &format!("(last {} commits)", r.commits_scanned),
                Tone::Dim,
                color
            )
        ));
        for h in &r.hotspots {
            out.push_str(&format!(
                "  {:<36} {:>3} commits × {:>5} LOC  (score {})\n",
                h.file, h.commits, h.loc, h.score
            ));
        }
    }

    if show("cochange") && !r.cochange.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint(
                "Git Co-Change (hidden temporal coupling first)",
                Tone::Strong,
                color
            )
        ));
        for c in &r.cochange {
            let tag = if c.has_import {
                paint("linked", Tone::Dim, color)
            } else {
                paint("HIDDEN (no import)", Tone::Warn, color)
            };
            out.push_str(&format!(
                "  {} <-> {}  ({} shared, J={:.2})  {tag}\n",
                c.a, c.b, c.shared_commits, c.jaccard
            ));
        }
    }

    out
}

fn discover_manifests(ws: &Workspace) -> Vec<ManifestUnit> {
    let mut out = Vec::new();
    for rel in &ws.files {
        let base = rel.rsplit('/').next().unwrap_or(rel);
        match base {
            "Cargo.toml" => {
                if let Some(txt) = ws.read_text(rel) {
                    let name = txt
                        .lines()
                        .find_map(|l| {
                            let t = l.trim();
                            t.strip_prefix("name")
                                .and_then(|r| r.trim().strip_prefix('='))
                                .map(|v| v.trim().trim_matches('"').to_string())
                        })
                        .unwrap_or_else(|| "workspace".into());
                    out.push(ManifestUnit {
                        kind: "rust",
                        path: rel.clone(),
                        name,
                    });
                }
            }
            "package.json" => {
                if let Some(txt) = ws.read_text(rel) {
                    let name = serde_json::from_str::<serde_json::Value>(&txt)
                        .ok()
                        .and_then(|v| v.get("name")?.as_str().map(str::to_string))
                        .unwrap_or_else(|| rel.clone());
                    out.push(ManifestUnit {
                        kind: "node",
                        path: rel.clone(),
                        name,
                    });
                }
            }
            "go.mod" => {
                if let Some(txt) = ws.read_text(rel) {
                    let name = txt
                        .lines()
                        .find_map(|l| l.trim().strip_prefix("module ").map(str::trim))
                        .unwrap_or("go")
                        .to_string();
                    out.push(ManifestUnit {
                        kind: "go",
                        path: rel.clone(),
                        name,
                    });
                }
            }
            "pyproject.toml" => {
                out.push(ManifestUnit {
                    kind: "python",
                    path: rel.clone(),
                    name: rel.clone(),
                });
            }
            _ => {}
        }
    }
    out
}

pub fn group_of(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() >= 3
        && matches!(
            parts[0],
            "src" | "crates" | "packages" | "lib" | "app" | "pkg"
        )
    {
        format!("{}/{}", parts[0], parts[1])
    } else if parts.len() >= 2 {
        parts[0].to_string()
    } else {
        ".".to_string()
    }
}

fn lang_name(ext: &str) -> &'static str {
    match ext {
        "rs" => "Rust",
        "ts" | "tsx" | "mts" | "cts" => "TypeScript",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "py" | "pyi" => "Python",
        "go" => "Go",
        "c" | "h" => "C",
        "cc" | "cpp" | "cxx" | "hpp" => "C++",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "scala" => "Scala",
        _ => "Other",
    }
}

fn strip_ext(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.contains('/') => stem,
        _ => path,
    }
}

fn find_group_cycles(
    nodes: &[String],
    edges: &BTreeMap<(String, String), usize>,
) -> Vec<Vec<String>> {
    let idx: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let n = nodes.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u, v) in edges.keys() {
        if let (Some(&ui), Some(&vi)) = (idx.get(u.as_str()), idx.get(v.as_str())) {
            adj[ui].push(vi);
        }
    }

    struct Tarjan<'a> {
        index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        adj: &'a [Vec<usize>],
        sccs: Vec<Vec<usize>>,
    }
    impl Tarjan<'_> {
        fn dfs(&mut self, v: usize) {
            self.indices[v] = Some(self.index);
            self.lowlink[v] = self.index;
            self.index += 1;
            self.stack.push(v);
            self.on_stack[v] = true;
            for &w in &self.adj[v] {
                if self.indices[w].is_none() {
                    self.dfs(w);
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

    let mut t = Tarjan {
        index: 0,
        indices: vec![None; n],
        lowlink: vec![0; n],
        on_stack: vec![false; n],
        stack: Vec::new(),
        adj: &adj,
        sccs: Vec::new(),
    };
    for v in 0..n {
        if t.indices[v].is_none() {
            t.dfs(v);
        }
    }
    t.sccs
        .into_iter()
        .map(|comp| comp.into_iter().map(|i| nodes[i].clone()).collect())
        .collect()
}

pub fn default_window() -> usize {
    DEFAULT_GIT_WINDOW
}

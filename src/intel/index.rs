//! Agent workflows on top of the Cognition Index: scope resolution from the
//! gate, the authoring work queue (`meta index plan`), impact analysis along
//! authored `R` relations, chunked whole-index delivery, search, and stats.
//!
//! Everything here is derived: the index file and the source tree remain the
//! only authorities, and nothing is persisted except through
//! [`cognition::apply`].

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use serde::Serialize;

use crate::engine::cognition::{self, Audit, Entry, Index, SourceFacts};
use crate::engine::imports;
use crate::engine::workspace::Workspace;
use crate::intel::{estimate_tokens, is_non_production, is_source_file};
use crate::ir::{CheckKind, Component, FileSet, Gate, DEFAULT_INDEX};

/// Which files an index must cover, as declared by `must be indexed` checks.
#[derive(Clone, Debug)]
pub struct Scope {
    pub index: String,
    pub sets: Vec<FileSet>,
    /// True when no gate check declares the scope and the default (every
    /// production source file) applies.
    pub implicit: bool,
}

impl Scope {
    pub fn contains(&self, path: &str) -> bool {
        if path == self.index {
            return false;
        }
        if self.implicit {
            is_source_file(path) && !is_non_production(path)
        } else {
            self.sets.iter().any(|s| s.matches(path))
        }
    }

    pub fn describe(&self) -> String {
        if self.implicit {
            "production source files (no `must be indexed` check in the gate)".into()
        } else {
            self.sets
                .iter()
                .map(|s| s.display())
                .collect::<Vec<_>>()
                .join(" + ")
        }
    }
}

/// Resolve the index path and scope. `index_override` picks one index when
/// the gate declares several; without a gate the default applies.
pub fn resolve_scope(gate: Option<&Gate>, index_override: Option<&str>) -> Scope {
    let mut by_index: BTreeMap<String, Vec<FileSet>> = BTreeMap::new();
    if let Some(g) = gate {
        for r in &g.requirements {
            for c in &r.checks {
                if let CheckKind::Indexed { files, index } = &c.kind {
                    by_index
                        .entry(index.clone())
                        .or_default()
                        .push(files.clone());
                }
            }
        }
    }
    let wanted = index_override.map(|s| s.trim_start_matches("./").to_string());
    let chosen = match &wanted {
        Some(w) => by_index.remove_entry(w),
        None => by_index
            .remove_entry(DEFAULT_INDEX)
            .or_else(|| by_index.into_iter().next()),
    };
    match chosen {
        Some((index, sets)) => Scope {
            index,
            sets,
            implicit: false,
        },
        None => Scope {
            index: wanted.unwrap_or_else(|| DEFAULT_INDEX.to_string()),
            sets: Vec::new(),
            implicit: true,
        },
    }
}

pub fn audit(ws: &Workspace, scope: &Scope) -> Audit {
    cognition::audit(ws, &scope.index, &|f| scope.contains(f))
}

/// File-level import graph over the workspace's source files.
#[derive(Default)]
pub struct ImportGraph {
    pub forward: BTreeMap<String, BTreeSet<String>>,
    pub reverse: BTreeMap<String, BTreeSet<String>>,
}

impl ImportGraph {
    pub fn build(ws: &Workspace) -> ImportGraph {
        let mut key_to_file: HashMap<String, String> = HashMap::new();
        let sources: Vec<&String> = ws.files.iter().filter(|f| is_source_file(f)).collect();
        for rel in &sources {
            let rel = rel.as_str();
            key_to_file.insert(rel.to_string(), rel.to_string());
            let no_ext = rel.rsplit_once('.').map(|(a, _)| a).unwrap_or(rel);
            key_to_file.insert(no_ext.to_string(), rel.to_string());
            for suffix in ["/mod", "/index", "/__init__"] {
                if let Some(dir) = no_ext.strip_suffix(suffix) {
                    key_to_file.insert(dir.to_string(), rel.to_string());
                }
            }
            if rel.ends_with(".rs") {
                if let Some(sub) = no_ext.strip_prefix("src/") {
                    let m = format!("crate/{sub}");
                    if let Some(dir) = m.strip_suffix("/mod") {
                        key_to_file.insert(dir.to_string(), rel.to_string());
                    }
                    key_to_file.insert(m, rel.to_string());
                }
            }
        }
        let mut g = ImportGraph::default();
        for rel in sources {
            let Some(text) = ws.read_text(rel) else {
                continue;
            };
            for imp in imports::extract(rel, &text) {
                let mut target = None;
                for cand in &imp.candidates {
                    let mut c = cand.as_str();
                    // `crate/a/b/Item` -> try `crate/a/b`, then `crate/a`.
                    for _ in 0..3 {
                        if let Some(t) = key_to_file.get(c) {
                            target = Some(t.clone());
                            break;
                        }
                        match c.rsplit_once('/') {
                            Some((parent, _)) => c = parent,
                            None => break,
                        }
                    }
                    if target.is_some() {
                        break;
                    }
                }
                if let Some(t) = target.filter(|t| t != rel) {
                    g.forward.entry(rel.clone()).or_default().insert(t.clone());
                    g.reverse.entry(t).or_default().insert(rel.clone());
                }
            }
        }
        g
    }

    pub fn imports_of(&self, path: &str) -> Vec<String> {
        self.forward
            .get(path)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn importers_of(&self, path: &str) -> Vec<String> {
        self.reverse
            .get(path)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default()
    }
}

/// The most specific non-external component owning `path`.
pub fn owner_of<'g>(gate: Option<&'g Gate>, path: &str) -> Option<&'g Component> {
    let g = gate?;
    g.components
        .iter()
        .filter(|c| !c.external && !c.owns.is_empty() && c.owns.matches(path))
        .max_by_key(|c| {
            c.owns
                .include
                .iter()
                .map(|g| g.chars().take_while(|c| *c != '*' && *c != '?').count())
                .max()
                .unwrap_or(0)
        })
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkItem {
    pub path: String,
    /// `stale`, `invalid` or `missing`.
    pub reason: &'static str,
    pub source_sha: String,
    pub lines: usize,
    pub scale: char,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    pub public_symbols: Vec<String>,
    pub imports: Vec<String>,
    pub imported_by: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// Public symbols the current entry's `A` does not mention.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlisted_public: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    pub index: String,
    pub scope: String,
    pub exists: bool,
    pub fresh: usize,
    pub in_scope: usize,
    pub stale: usize,
    pub missing: usize,
    pub invalid: usize,
    pub orphan: Vec<String>,
    pub parse_issues: Vec<String>,
    pub dictionary: PlanDictionary,
    pub items: Vec<WorkItem>,
    pub remaining: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlanDictionary {
    pub layers: String,
    pub domains: String,
    pub s_budget: String,
}

fn dict_line(v: &[(char, String)]) -> String {
    v.iter()
        .map(|(c, n)| format!("{c}={n}"))
        .collect::<Vec<_>>()
        .join(" ")
}

pub const AUTHORING_RULES: &str = "\
F  what the file is responsible for, in one clause (not a summary of its code).
R  repository paths that must be read together to change this file safely; strong relations only.
A  identifiers callers depend on; each must appear in the file (meta checks this).
S  what cannot be inferred from the code but must not be broken: invariants, ordering, compatibility, failure semantics. `-` if nothing qualifies.
Tags <Layer><Domain><Importance 1-9>; meta computes the scale from the line count.";

/// Build the authoring work queue: stale entries first (existing knowledge is
/// now wrong), then invalid ones, then missing files ordered by how many
/// files import them.
pub fn plan(
    ws: &Workspace,
    gate: Option<&Gate>,
    scope: &Scope,
    only: &[String],
    limit: usize,
) -> Plan {
    let audit = audit(ws, scope);
    let idx = cognition::load(ws, &scope.index).unwrap_or_else(Index::starter);
    let graph = ImportGraph::build(ws);
    // Each filter is a file or a directory prefix.
    let only: Vec<String> = only
        .iter()
        .map(|p| {
            cognition::normalize_rel(ws, p)
                .trim_end_matches('/')
                .to_string()
        })
        .collect();
    let keep = |p: &str| {
        only.is_empty()
            || only.iter().any(|o| {
                o.is_empty()
                    || p == o
                    || p.strip_prefix(o.as_str())
                        .is_some_and(|r| r.starts_with('/'))
            })
    };

    let mut queue: Vec<(u8, usize, String, &'static str, Vec<String>)> = Vec::new();
    for s in &audit.stale {
        if keep(&s.path) {
            queue.push((0, 0, s.path.clone(), "stale", Vec::new()));
        }
    }
    for i in &audit.invalid {
        if keep(&i.path) {
            queue.push((1, 0, i.path.clone(), "invalid", i.errors.clone()));
        }
    }
    for m in &audit.missing {
        if keep(m) {
            let fan_in = graph.reverse.get(m).map(|s| s.len()).unwrap_or(0);
            queue.push((2, usize::MAX - fan_in, m.clone(), "missing", Vec::new()));
        }
    }
    queue.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    // An entry that is both stale and invalid is listed once, as stale, with
    // its errors attached.
    let mut seen = BTreeSet::new();
    let mut merged: Vec<(String, &'static str, Vec<String>)> = Vec::new();
    for (_, _, p, why, errs) in queue {
        if seen.insert(p.clone()) {
            merged.push((p, why, errs));
        } else if let Some(m) = merged.iter_mut().find(|m| m.0 == p) {
            m.2.extend(errs);
        }
    }
    let total = merged.len();
    let take = if limit == 0 { total } else { limit.min(total) };

    let items = merged
        .into_iter()
        .take(take)
        .filter_map(|(path, reason, errors)| {
            let facts = SourceFacts::read(ws, &path)?;
            let current = idx.entries.get(&path);
            let unlisted_public = current
                .map(|e| {
                    facts
                        .public
                        .iter()
                        .filter(|s| !e.a.iter().any(|a| a.ends_with(s.as_str())))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            Some(WorkItem {
                reason,
                source_sha: facts.hash.clone(),
                lines: facts.lines,
                scale: cognition::scale_for(facts.lines),
                component: owner_of(gate, &path).map(|c| c.id.clone()),
                public_symbols: facts.public.clone(),
                imports: graph.imports_of(&path),
                imported_by: graph.importers_of(&path),
                current: current.map(Entry::render_full),
                errors,
                unlisted_public,
                path,
            })
        })
        .collect();

    Plan {
        index: scope.index.clone(),
        scope: scope.describe(),
        exists: audit.exists,
        fresh: audit.fresh.len(),
        in_scope: audit.coverage.files,
        stale: audit.stale.len(),
        missing: audit.missing.len(),
        invalid: audit.invalid.len(),
        orphan: audit.orphan.iter().map(|o| o.path.clone()).collect(),
        parse_issues: audit
            .parse_issues
            .iter()
            .map(|p| format!("{}:{}: {}", scope.index, p.line, p.message))
            .collect(),
        dictionary: PlanDictionary {
            layers: dict_line(&idx.dict.layers),
            domains: dict_line(&idx.dict.domains),
            s_budget: (1..=9)
                .rev()
                .map(|i| format!("{i}={}", idx.dict.s_budget[i]))
                .collect::<Vec<_>>()
                .join(" "),
        },
        items,
        remaining: total.saturating_sub(take),
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn render_plan_markdown(p: &Plan) -> String {
    let mut out = format!("# Cognition index plan: {}\n\n", p.index);
    out.push_str(&format!(
        "scope {} | {} fresh of {} | {} stale | {} missing | {} invalid | {} orphan\n",
        p.scope,
        p.fresh,
        p.in_scope,
        p.stale,
        p.missing,
        p.invalid,
        p.orphan.len()
    ));
    if !p.exists {
        out.push_str(&format!(
            "\n`{}` does not exist yet: the first `meta index set` creates it with the starter dictionary (or run `meta index init`).\n",
            p.index
        ));
    }
    for issue in &p.parse_issues {
        out.push_str(&format!("- malformed: {issue}\n"));
    }
    if !p.orphan.is_empty() {
        out.push_str(&format!(
            "\nRemove orphan entries: `meta index rm {}`\n",
            p.orphan.join(" ")
        ));
    }
    if p.items.is_empty() {
        out.push_str("\nNothing to author: every file in scope has a fresh, valid entry.\n");
        return out;
    }
    out.push_str("\n## How to write an entry\n");
    out.push_str(AUTHORING_RULES);
    out.push_str(&format!(
        "\nLayer: {}\nDomain: {}\nS budget by importance (chars): {}\n",
        p.dictionary.layers, p.dictionary.domains, p.dictionary.s_budget
    ));
    out.push_str("\n## Work queue\n");
    for it in &p.items {
        let comp = it
            .component
            .as_ref()
            .map(|c| format!(", component `{c}`"))
            .unwrap_or_default();
        out.push_str(&format!(
            "\n### {} ({}, {} lines, scale {}{comp})\n",
            it.path, it.reason, it.lines, it.scale
        ));
        if let Some(c) = &it.current {
            out.push_str(&format!("current: `{c}`\n"));
        }
        for e in &it.errors {
            out.push_str(&format!("- fix: {e}\n"));
        }
        if !it.public_symbols.is_empty() {
            out.push_str(&format!("public: {}\n", it.public_symbols.join(", ")));
        }
        if !it.unlisted_public.is_empty() {
            out.push_str(&format!(
                "not in A yet: {}\n",
                it.unlisted_public.join(", ")
            ));
        }
        if !it.imports.is_empty() {
            out.push_str(&format!("imports: {}\n", it.imports.join(", ")));
        }
        if !it.imported_by.is_empty() {
            out.push_str(&format!("imported by: {}\n", it.imported_by.join(", ")));
        }
        out.push_str(&format!(
            "write: `meta index set {} --sha {} --tags <LDI> --f {} --r <paths> --a <symbols> --s {}`\n",
            shell_quote(&it.path),
            it.source_sha,
            shell_quote("<responsibility>"),
            shell_quote("<non-obvious constraint or ->")
        ));
    }
    if p.remaining > 0 {
        out.push_str(&format!(
            "\n{} more file{} after these; run `meta index plan` again after writing this batch.\n",
            p.remaining,
            if p.remaining == 1 { "" } else { "s" }
        ));
    }
    out
}

#[derive(Clone, Debug, Serialize)]
pub struct Dependent {
    pub path: String,
    pub depth: usize,
    /// The file through which this dependent reaches the target.
    pub via: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Impact {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// Entries whose `R` reaches the target, breadth-first.
    pub dependents: Vec<Dependent>,
    /// Files that import the target (code evidence, not authored).
    pub importers: Vec<String>,
    /// Importers that are not among the authored dependents: candidates for
    /// a missing `R` relation.
    pub unrecorded_importers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    /// Components that declare `uses <owner>`.
    pub consumer_components: Vec<String>,
}

/// Reverse closure over authored `R` relations, plus import and component
/// evidence. Unlike a call graph this only follows relations the model
/// declared to be strong, so the answer is short enough to act on.
pub fn impact(
    ws: &Workspace,
    gate: Option<&Gate>,
    idx: &Index,
    raw_path: &str,
    max_depth: usize,
) -> Impact {
    let path = cognition::normalize_rel(ws, raw_path);
    let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in idx.entries.values() {
        for r in &e.r {
            reverse.entry(r.as_str()).or_default().push(e.path.as_str());
        }
    }
    let mut dependents = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::from([path.clone()]);
    let mut queue: VecDeque<(String, usize)> = VecDeque::from([(path.clone(), 0)]);
    while let Some((cur, d)) = queue.pop_front() {
        if d >= max_depth.max(1) {
            continue;
        }
        if let Some(srcs) = reverse.get(cur.as_str()) {
            for s in srcs {
                if seen.insert(s.to_string()) {
                    dependents.push(Dependent {
                        path: s.to_string(),
                        depth: d + 1,
                        via: cur.clone(),
                    });
                    queue.push_back((s.to_string(), d + 1));
                }
            }
        }
    }
    let graph = ImportGraph::build(ws);
    let importers = graph.importers_of(&path);
    let direct: BTreeSet<&str> = dependents
        .iter()
        .filter(|d| d.depth == 1)
        .map(|d| d.path.as_str())
        .collect();
    let target_r: BTreeSet<&str> = idx
        .entries
        .get(&path)
        .map(|e| e.r.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let unrecorded_importers = importers
        .iter()
        .filter(|i| !direct.contains(i.as_str()) && !target_r.contains(i.as_str()))
        .filter(|i| idx.entries.contains_key(i.as_str()))
        .cloned()
        .collect();
    let owner = owner_of(gate, &path);
    let consumer_components = match (gate, owner) {
        (Some(g), Some(o)) => g
            .components
            .iter()
            .filter(|c| c.uses.iter().any(|u| u == &o.id))
            .map(|c| c.id.clone())
            .collect(),
        _ => Vec::new(),
    };
    Impact {
        entry: idx.entries.get(&path).map(Entry::render_full),
        dependents,
        importers,
        unrecorded_importers,
        component: owner.map(|c| c.id.clone()),
        consumer_components,
        path,
    }
}

pub fn render_impact_markdown(i: &Impact) -> String {
    let mut out = format!("# Impact: {}\n\n", i.path);
    match &i.entry {
        Some(e) => out.push_str(&format!("`{e}`\n")),
        None => out.push_str("(no index entry)\n"),
    }
    if let Some(c) = &i.component {
        out.push_str(&format!("\ncomponent `{c}`"));
        if !i.consumer_components.is_empty() {
            out.push_str(&format!(
                "; used by components {}",
                i.consumer_components
                    .iter()
                    .map(|c| format!("`{c}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        out.push('\n');
    }
    out.push_str("\n## Re-check together (authored R relations)\n");
    if i.dependents.is_empty() {
        out.push_str("- none: no entry lists this file in R\n");
    }
    for d in &i.dependents {
        let via = if d.depth > 1 {
            format!(" (via {})", d.via)
        } else {
            String::new()
        };
        out.push_str(&format!("- [{}] {}{via}\n", d.depth, d.path));
    }
    if !i.importers.is_empty() {
        out.push_str(&format!(
            "\n## Code importers\n- {}\n",
            i.importers.join(", ")
        ));
    }
    if !i.unrecorded_importers.is_empty() {
        out.push_str(&format!(
            "\nImported by but not related in R: {}. If the dependency is strong, add it to their R.\n",
            i.unrecorded_importers.join(", ")
        ));
    }
    out
}

/// One chunk of whole-index delivery.
#[derive(Clone, Debug, Serialize)]
pub struct Chunk {
    pub index: String,
    /// Identity of the delivered index; a client that sees it change between
    /// chunks must restart from cursor 0.
    pub index_sha: String,
    pub cursor: usize,
    pub chunks: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<usize>,
    pub tokens: usize,
    pub text: String,
}

/// Split the canonical index into chunks of at most `max_tokens`, cutting
/// only between lines and repeating the current `== dir ==` header at the
/// start of a continued section.
pub fn chunks(index_rel: &str, text: &str, max_tokens: usize) -> Vec<Chunk> {
    let budget = max_tokens.max(500);
    let sha = cognition::content_hash(text);
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut section: Option<&str> = None;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("== ") && t.ends_with(" ==") {
            section = Some(line);
        }
        let need = estimate_tokens(line) + 1;
        if !cur.is_empty() && estimate_tokens(&cur) + need > budget {
            out.push(std::mem::take(&mut cur));
            if let Some(s) = section {
                if s != line {
                    cur.push_str(s);
                    cur.push('\n');
                }
            }
        }
        cur.push_str(line);
        cur.push('\n');
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    let n = out.len();
    out.into_iter()
        .enumerate()
        .map(|(i, text)| Chunk {
            index: index_rel.to_string(),
            index_sha: sha.clone(),
            cursor: i,
            chunks: n,
            next_cursor: (i + 1 < n).then_some(i + 1),
            tokens: estimate_tokens(&text),
            text,
        })
        .collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchHit {
    pub path: String,
    pub score: usize,
    pub entry: String,
}

/// Case-insensitive search over entries. Every term must match; paths and
/// `A` names weigh more than prose.
pub fn search(idx: &Index, query: &str, limit: usize) -> Vec<SearchHit> {
    let terms: Vec<String> = query.split_whitespace().map(|t| t.to_lowercase()).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<SearchHit> = idx
        .entries
        .values()
        .filter_map(|e| {
            let line = e.render_full();
            let lower = line.to_lowercase();
            let path = e.path.to_lowercase();
            let api = e.a.join(" ").to_lowercase();
            let mut score = 0;
            for t in &terms {
                let n = lower.matches(t.as_str()).count();
                if n == 0 {
                    return None;
                }
                score += n;
                if path.contains(t.as_str()) {
                    score += 5;
                }
                if api.contains(t.as_str()) {
                    score += 3;
                }
            }
            Some(SearchHit {
                path: e.path.clone(),
                score: score + e.importance as usize,
                entry: line,
            })
        })
        .collect();
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
    hits.truncate(if limit == 0 { 20 } else { limit });
    hits
}

#[derive(Clone, Debug, Serialize)]
pub struct Stats {
    pub index: String,
    pub scope: String,
    pub exists: bool,
    pub entries: usize,
    pub in_scope: usize,
    pub fresh: usize,
    pub stale: usize,
    pub missing: usize,
    pub invalid: usize,
    pub orphan: usize,
    pub covered_lines: usize,
    pub source_tokens: usize,
    pub index_tokens: usize,
    pub compression: f64,
    pub by_layer: BTreeMap<String, usize>,
    pub by_domain: BTreeMap<String, usize>,
    pub by_importance: BTreeMap<u8, usize>,
}

pub fn stats(ws: &Workspace, scope: &Scope) -> (Stats, Audit, Index) {
    let audit = audit(ws, scope);
    let idx = cognition::load(ws, &scope.index).unwrap_or_else(Index::starter);
    let mut by_layer = BTreeMap::new();
    let mut by_domain = BTreeMap::new();
    let mut by_importance = BTreeMap::new();
    for e in idx.entries.values() {
        let l = idx
            .dict
            .layer_name(e.layer)
            .map(|n| format!("{} {n}", e.layer))
            .unwrap_or_else(|| e.layer.to_string());
        let d = idx
            .dict
            .domain_name(e.domain)
            .map(|n| format!("{} {n}", e.domain))
            .unwrap_or_else(|| e.domain.to_string());
        *by_layer.entry(l).or_insert(0) += 1;
        *by_domain.entry(d).or_insert(0) += 1;
        *by_importance.entry(e.importance).or_insert(0) += 1;
    }
    let s = Stats {
        index: scope.index.clone(),
        scope: scope.describe(),
        exists: audit.exists,
        entries: idx.entries.len(),
        in_scope: audit.coverage.files,
        fresh: audit.fresh.len(),
        stale: audit.stale.len(),
        missing: audit.missing.len(),
        invalid: audit.invalid.len(),
        orphan: audit.orphan.len(),
        covered_lines: audit.coverage.lines,
        source_tokens: audit.coverage.source_tokens,
        index_tokens: audit.coverage.index_tokens,
        compression: audit.coverage.compression(),
        by_layer,
        by_domain,
        by_importance,
    };
    (s, audit, idx)
}

/// What `meta contract` shows about a file's index entry.
#[derive(Clone, Debug, Serialize)]
pub struct ContractCognition {
    pub index: String,
    /// `fresh`, `stale`, `invalid`, `missing` or `out_of_scope`.
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
    /// Entries that list this file in `R`: re-check them after editing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependents: Vec<String>,
}

pub fn contract_view(ws: &Workspace, gate: &Gate, file: &str) -> Option<ContractCognition> {
    let scope = resolve_scope(Some(gate), None);
    let idx = cognition::load(ws, &scope.index)?;
    let entry = idx.entries.get(file);
    let dependents: Vec<String> = idx
        .entries
        .values()
        .filter(|e| e.r.iter().any(|r| r == file))
        .map(|e| e.path.clone())
        .collect();
    let in_scope = scope.contains(file);
    if entry.is_none() && !in_scope && dependents.is_empty() {
        return None;
    }
    let facts = SourceFacts::read(ws, file);
    let (state, errors) = match (entry, &facts) {
        (None, _) if in_scope => ("missing", Vec::new()),
        (None, _) => ("out_of_scope", Vec::new()),
        (Some(e), Some(f)) => {
            let errs = cognition::validate_entry(ws, &idx.dict, e, Some(f));
            if f.hash != e.hash {
                ("stale", errs)
            } else if !errs.is_empty() {
                ("invalid", errs)
            } else {
                ("fresh", errs)
            }
        }
        (Some(_), None) => ("stale", Vec::new()),
    };
    Some(ContractCognition {
        index: scope.index,
        state,
        entry: entry.map(Entry::render_full),
        errors,
        dependents,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_respect_budget_and_repeat_section_headers() {
        let mut text = String::from("#META-INDEX 1\n\n== src/ ==\n");
        for i in 0..200 {
            text.push_str(&format!(
                "f{i}.rs [KG5T] @0123456789ab F: does thing number {i} with some words | R: - | A: - | S: -\n"
            ));
        }
        let cs = chunks("meta.index", &text, 600);
        assert!(cs.len() > 3);
        for c in &cs {
            assert!(
                c.tokens <= 650,
                "chunk {} has {} tokens",
                c.cursor,
                c.tokens
            );
            assert_eq!(c.chunks, cs.len());
        }
        assert!(cs[1].text.starts_with("== src/ =="));
        assert_eq!(cs.last().unwrap().next_cursor, None);
        let total: usize = cs
            .iter()
            .map(|c| c.text.lines().filter(|l| l.starts_with('f')).count())
            .sum();
        assert_eq!(total, 200);
    }

    #[test]
    fn search_requires_every_term_and_ranks_paths() {
        let idx = cognition::parse(
            "#META-INDEX 1\n\n== src/ ==\nlock.rs [KG7T] @0123456789ab F: Pins hashes | R: - | A: hash_bytes | S: -\nother.rs [KG3T] @0123456789ab F: Mentions lock once | R: - | A: - | S: -\n",
        );
        let hits = search(&idx, "lock", 10);
        assert_eq!(hits[0].path, "src/lock.rs");
        assert_eq!(hits.len(), 2);
        assert_eq!(search(&idx, "lock hashes", 10).len(), 1);
        assert!(search(&idx, "nothing-here", 10).is_empty());
    }
}

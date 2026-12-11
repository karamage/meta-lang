//! `meta reconcile`: reflexion-model reconciliation comparing declared
//! `component`s / `layers` / `forbids` in `gate.meta` against live source
//! imports and Git co-change.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde::Serialize;

use crate::engine::arch::{import_hits_fileset, import_hits_packages};
use crate::engine::imports;
use crate::engine::symbols;
use crate::engine::workspace::Workspace;
use crate::intel::{git_activity, is_non_production, is_source_file};
use crate::ir::{Component, Gate};
use crate::style::{paint, Tone};

#[derive(Debug, Clone, Serialize)]
pub struct ComponentEdge {
    pub from: String,
    pub to: String,
    pub imports: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComponentMetrics {
    pub id: String,
    pub files: usize,
    pub public_symbols: usize,
    pub internal_edges: usize,
    pub fan_in: usize,
    pub fan_out: usize,
    pub cohesion: f64,
    pub instability: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComponentCoChange {
    pub a: String,
    pub b: String,
    pub shared_commits: usize,
    pub has_import: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MultiOwnedFile {
    pub file: String,
    pub owners: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReconcileReport {
    pub spec: String,
    pub modeled_files: usize,
    pub total_source_files: usize,
    pub modeled_public_symbols: usize,
    pub total_public_symbols: usize,
    pub unowned_files: Vec<String>,
    pub multi_owned: Vec<MultiOwnedFile>,
    pub agreements: Vec<ComponentEdge>,
    pub divergences: Vec<ComponentEdge>,
    pub absences: Vec<(String, String)>,
    pub failing_forbids: Vec<ComponentEdge>,
    pub one_way_candidates: Vec<ComponentEdge>,
    pub metrics: Vec<ComponentMetrics>,
    pub cross_cochange: Vec<ComponentCoChange>,
}

pub fn run(gate: &Gate, spec_rel: &str, root: &Path, git_window: usize) -> ReconcileReport {
    let ws = Workspace::scan(root, "HEAD");
    let internal_comps: Vec<&Component> = gate.components.iter().filter(|c| !c.external).collect();
    let external_comps: Vec<&Component> = gate.components.iter().filter(|c| c.external).collect();
    let by_id: HashMap<&str, &Component> =
        gate.components.iter().map(|c| (c.id.as_str(), c)).collect();

    let is_ancestor = |a: &str, b: &str| -> bool {
        let mut cur = by_id.get(b).and_then(|c| c.parent.as_deref());
        let mut seen = BTreeSet::new();
        while let Some(p) = cur {
            if !seen.insert(p) {
                break;
            }
            if p == a {
                return true;
            }
            cur = by_id.get(p).and_then(|c| c.parent.as_deref());
        }
        false
    };

    let mut prod_files = Vec::new();
    let mut file_owner: HashMap<String, String> = HashMap::new();
    let mut unowned_files = Vec::new();
    let mut multi_owned = Vec::new();
    let mut comp_file_counts: HashMap<String, usize> = HashMap::new();
    let mut comp_pub_syms: HashMap<String, usize> = HashMap::new();
    let mut modeled_public_symbols = 0usize;
    let mut total_public_symbols = 0usize;

    for rel in &ws.files {
        if !is_source_file(rel) || is_non_production(rel) {
            continue;
        }
        prod_files.push(rel.clone());
        let pub_syms = ws
            .read_text(rel)
            .map(|t| {
                symbols::extract_symbols(rel, &t)
                    .into_iter()
                    .filter(|s| s.public)
                    .count()
            })
            .unwrap_or(0);
        total_public_symbols += pub_syms;

        let mut owners: Vec<&Component> = internal_comps
            .iter()
            .copied()
            .filter(|c| !c.owns.is_empty() && c.owns.matches(rel))
            .collect();

        if owners.is_empty() {
            unowned_files.push(rel.clone());
            continue;
        }
        modeled_public_symbols += pub_syms;
        // Choose most specific owner (longest literal prefix in owns glob)
        owners.sort_by(|a, b| {
            glob_specificity(b)
                .cmp(&glob_specificity(a))
                .then_with(|| a.id.cmp(&b.id))
        });
        let primary = owners[0].id.clone();
        file_owner.insert(rel.clone(), primary.clone());
        *comp_file_counts.entry(primary.clone()).or_insert(0) += 1;
        *comp_pub_syms.entry(primary).or_insert(0) += pub_syms;

        if owners.len() > 1 {
            let mut unrelated = Vec::new();
            for o in &owners {
                let is_rel = owners.iter().any(|other| {
                    other.id != o.id
                        && (is_ancestor(&o.id, &other.id) || is_ancestor(&other.id, &o.id))
                });
                if !is_rel {
                    unrelated.push(o.id.clone());
                }
            }
            if unrelated.len() > 1 {
                multi_owned.push(MultiOwnedFile {
                    file: rel.clone(),
                    owners: unrelated,
                });
            }
        }
    }

    // Observe direct component-to-component imports
    let mut observed: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut internal_edges: HashMap<String, usize> = HashMap::new();
    for rel in &prod_files {
        let Some(from_comp) = file_owner.get(rel) else {
            continue;
        };
        let Some(text) = ws.read_text(rel) else {
            continue;
        };
        for imp in imports::extract(rel, &text) {
            let mut matched = None;
            for target in &internal_comps {
                if !target.owns.is_empty() && import_hits_fileset(&imp, &target.owns) {
                    matched = Some(target.id.clone());
                    break;
                }
            }
            if matched.is_none() {
                for target in &external_comps {
                    if import_hits_packages(rel, &imp, &target.packages) {
                        matched = Some(target.id.clone());
                        break;
                    }
                }
            }
            if let Some(to_comp) = matched {
                if &to_comp == from_comp {
                    *internal_edges.entry(from_comp.clone()).or_insert(0) += 1;
                } else {
                    *observed.entry((from_comp.clone(), to_comp)).or_insert(0) += 1;
                }
            }
        }
    }

    // Classify agreements, divergences, absences, failing forbids, one-way
    let mut agreements = Vec::new();
    let mut divergences = Vec::new();
    let mut absences = Vec::new();
    let mut failing_forbids = Vec::new();
    let mut one_way_candidates = Vec::new();

    for c in &internal_comps {
        for u in &c.uses {
            if let Some(&cnt) = observed.get(&(c.id.clone(), u.clone())) {
                agreements.push(ComponentEdge {
                    from: c.id.clone(),
                    to: u.clone(),
                    imports: cnt,
                });
            } else {
                absences.push((c.id.clone(), u.clone()));
            }
        }
        for f in &c.forbids {
            if let Some(&cnt) = observed.get(&(c.id.clone(), f.target.clone())) {
                failing_forbids.push(ComponentEdge {
                    from: c.id.clone(),
                    to: f.target.clone(),
                    imports: cnt,
                });
            }
        }
    }

    for ((from, to), &cnt) in &observed {
        let declared_use = by_id
            .get(from.as_str())
            .is_some_and(|c| c.uses.iter().any(|u| u == to));
        let declared_forbid = by_id
            .get(from.as_str())
            .is_some_and(|c| c.forbids.iter().any(|f| f.target == *to));
        if !declared_use && !declared_forbid {
            divergences.push(ComponentEdge {
                from: from.clone(),
                to: to.clone(),
                imports: cnt,
            });
        }
        let target_is_internal = by_id.get(to.as_str()).is_some_and(|c| !c.external);
        if target_is_internal && !observed.contains_key(&(to.clone(), from.clone())) {
            one_way_candidates.push(ComponentEdge {
                from: from.clone(),
                to: to.clone(),
                imports: cnt,
            });
        }
    }

    // Cohesion & Robert Martin instability per internal component
    let mut fan_in: HashMap<String, usize> = HashMap::new();
    let mut fan_out: HashMap<String, usize> = HashMap::new();
    let mut ext_edges: HashMap<String, usize> = HashMap::new();
    for ((from, to), &cnt) in &observed {
        *fan_out.entry(from.clone()).or_insert(0) += 1;
        *fan_in.entry(to.clone()).or_insert(0) += 1;
        *ext_edges.entry(from.clone()).or_insert(0) += cnt;
    }
    let metrics: Vec<ComponentMetrics> = internal_comps
        .iter()
        .map(|c| {
            let ie = internal_edges.get(&c.id).copied().unwrap_or(0);
            let ee = ext_edges.get(&c.id).copied().unwrap_or(0);
            let fi = fan_in.get(&c.id).copied().unwrap_or(0);
            let fo = fan_out.get(&c.id).copied().unwrap_or(0);
            let cohesion = if ie + ee == 0 {
                1.0
            } else {
                ((ie as f64 / (ie + ee) as f64) * 100.0).round() / 100.0
            };
            let instability = if fi + fo == 0 {
                0.0
            } else {
                ((fo as f64 / (fi + fo) as f64) * 100.0).round() / 100.0
            };
            ComponentMetrics {
                id: c.id.clone(),
                files: comp_file_counts.get(&c.id).copied().unwrap_or(0),
                public_symbols: comp_pub_syms.get(&c.id).copied().unwrap_or(0),
                internal_edges: ie,
                fan_in: fi,
                fan_out: fo,
                cohesion,
                instability,
            }
        })
        .collect();

    // Cross-component Git co-change
    let git = git_activity(root, git_window);
    let mut comp_pairs: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (fa, fb, shared, _) in &git.pair_commits {
        let (Some(ca), Some(cb)) = (file_owner.get(fa), file_owner.get(fb)) else {
            continue;
        };
        if ca == cb {
            continue;
        }
        let key = if ca < cb {
            (ca.clone(), cb.clone())
        } else {
            (cb.clone(), ca.clone())
        };
        let entry = comp_pairs.entry(key).or_insert(0);
        *entry = (*entry).max(*shared);
    }
    let mut cross_cochange: Vec<ComponentCoChange> = comp_pairs
        .into_iter()
        .map(|((a, b), shared_commits)| {
            let has_import = observed.contains_key(&(a.clone(), b.clone()))
                || observed.contains_key(&(b.clone(), a.clone()));
            ComponentCoChange {
                a,
                b,
                shared_commits,
                has_import,
            }
        })
        .collect();
    cross_cochange.sort_by(|x, y| {
        x.has_import
            .cmp(&y.has_import)
            .then_with(|| y.shared_commits.cmp(&x.shared_commits))
    });

    ReconcileReport {
        spec: spec_rel.to_string(),
        modeled_files: prod_files.len().saturating_sub(unowned_files.len()),
        total_source_files: prod_files.len(),
        modeled_public_symbols,
        total_public_symbols,
        unowned_files,
        multi_owned,
        agreements,
        divergences,
        absences,
        failing_forbids,
        one_way_candidates,
        metrics,
        cross_cochange,
    }
}

pub fn render_human(r: &ReconcileReport, color: bool) -> String {
    let mut out = String::new();
    let file_pct = (r.modeled_files * 100)
        .checked_div(r.total_source_files)
        .unwrap_or(100);
    let sym_pct = (r.modeled_public_symbols * 100)
        .checked_div(r.total_public_symbols)
        .unwrap_or(100);
    out.push_str(&format!(
        "{}  {}\n",
        paint("meta reconcile", Tone::Accent, color),
        paint(&r.spec, Tone::Dim, color)
    ));
    out.push_str(&format!(
        "  coverage:  {}/{} source files ({file_pct}%) · {}/{} public symbols ({sym_pct}%)\n",
        r.modeled_files, r.total_source_files, r.modeled_public_symbols, r.total_public_symbols
    ));

    if !r.failing_forbids.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint("Failing Forbids", Tone::Error, color)
        ));
        for e in &r.failing_forbids {
            out.push_str(&format!(
                "  {} {} -> {} ({} imports)\n",
                paint("✗", Tone::Error, color),
                e.from,
                e.to,
                e.imports
            ));
        }
    }
    if !r.agreements.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint("Agreements (declared `uses` observed)", Tone::Strong, color)
        ));
        for e in &r.agreements {
            out.push_str(&format!(
                "  {} {} -> {} ({} imports)\n",
                paint("✓", Tone::Ok, color),
                e.from,
                e.to,
                e.imports
            ));
        }
    }
    if !r.divergences.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint("Divergences (undeclared imports)", Tone::Warn, color)
        ));
        for e in &r.divergences {
            out.push_str(&format!(
                "  {} {} -> {} ({} imports)\n",
                paint("!", Tone::Warn, color),
                e.from,
                e.to,
                e.imports
            ));
        }
    }
    if !r.absences.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint(
                "Absences (declared `uses` with 0 imports)",
                Tone::Dim,
                color
            )
        ));
        for (a, b) in &r.absences {
            out.push_str(&format!("  - {a} -> {b}\n"));
        }
    }
    if !r.unowned_files.is_empty() {
        out.push_str(&format!(
            "\n{} ({})\n",
            paint("Unowned Source Files", Tone::Warn, color),
            r.unowned_files.len()
        ));
        for f in r.unowned_files.iter().take(20) {
            out.push_str(&format!("  - {f}\n"));
        }
        if r.unowned_files.len() > 20 {
            out.push_str(&format!("  … and {} more\n", r.unowned_files.len() - 20));
        }
    }
    if !r.metrics.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint("Component Cohesion & Instability", Tone::Strong, color)
        ));
        for m in &r.metrics {
            out.push_str(&format!(
                "  {:<18} {:>3} files  {:>4} pub  in:{:<2} out:{:<2}  cohesion:{:.2}  instability:{:.2}\n",
                m.id, m.files, m.public_symbols, m.fan_in, m.fan_out, m.cohesion, m.instability
            ));
        }
    }
    if !r.cross_cochange.is_empty() {
        out.push_str(&format!(
            "\n{}\n",
            paint("Cross-Component Git Co-Change", Tone::Strong, color)
        ));
        for c in r.cross_cochange.iter().take(10) {
            let tag = if c.has_import {
                paint("imported", Tone::Dim, color)
            } else {
                paint("HIDDEN coupling", Tone::Warn, color)
            };
            out.push_str(&format!(
                "  {} <-> {} ({} commits)  {tag}\n",
                c.a, c.b, c.shared_commits
            ));
        }
    }
    out
}

fn glob_specificity(c: &Component) -> usize {
    c.owns
        .include
        .iter()
        .map(|g| {
            g.chars()
                .take_while(|ch| *ch != '*' && *ch != '?' && *ch != '[')
                .count()
        })
        .max()
        .unwrap_or(0)
}

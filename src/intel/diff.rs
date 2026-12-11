//! `meta diff`: structured semantic diff of `gate.meta` and `meta.lock`
//! between two Git revisions (or base vs working tree), with breaking-change
//! classification and collapsible GitHub PR comment output.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use serde::Serialize;

use crate::compile;
use crate::diag::Source;
use crate::ir::Gate;
use crate::lock::{self, LOCK_FILE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffTier {
    Breaking,
    ReviewRequired,
    NonBreaking,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffItem {
    pub tier: DiffTier,
    pub category: &'static str,
    pub id: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiffReport {
    pub spec: String,
    pub base: String,
    pub head: String,
    pub breaking_count: usize,
    pub review_count: usize,
    pub non_breaking_count: usize,
    pub items: Vec<DiffItem>,
    pub lock_delta: Vec<String>,
}

pub fn run(
    root: &Path,
    spec_rel: &str,
    base_rev: &str,
    head_rev: Option<&str>,
) -> Result<DiffReport, String> {
    let base_spec_text = git_show(root, base_rev, spec_rel);
    let head_spec_text = match head_rev {
        Some(rev) => git_show(root, rev, spec_rel)
            .ok_or_else(|| format!("cannot read `{spec_rel}` at revision `{rev}`"))?,
        None => std::fs::read_to_string(root.join(spec_rel))
            .map_err(|e| format!("cannot read `{spec_rel}`: {e}"))?,
    };

    let head_gate = compile_text(spec_rel, &head_spec_text, root)?;
    let base_gate = match base_spec_text {
        Some(text) => Some(compile_text(spec_rel, &text, root)?),
        None => None,
    };

    let mut items = Vec::new();
    match base_gate {
        None => {
            items.push(DiffItem {
                tier: DiffTier::NonBreaking,
                category: "spec",
                id: head_gate.name.clone(),
                message: format!(
                    "new spec `{}` added (tier {}, {} requirement(s), {} component(s))",
                    head_gate.name,
                    head_gate.tier.name(),
                    head_gate
                        .requirements
                        .iter()
                        .filter(|r| !r.synthetic)
                        .count(),
                    head_gate.components.len()
                ),
            });
        }
        Some(base) => {
            diff_gates(&base, &head_gate, &mut items);
        }
    }

    // Lockfile diff
    let base_lock = git_show(root, base_rev, LOCK_FILE)
        .and_then(|t| lock::parse(&t).ok())
        .unwrap_or_default();
    let head_lock = match head_rev {
        Some(rev) => git_show(root, rev, LOCK_FILE)
            .and_then(|t| lock::parse(&t).ok())
            .unwrap_or_default(),
        None => std::fs::read_to_string(root.join(LOCK_FILE))
            .ok()
            .and_then(|t| lock::parse(&t).ok())
            .unwrap_or_default(),
    };
    let lock_delta = lock::format_delta(&base_lock, &head_lock);
    for line in &lock_delta {
        let tier = if line.starts_with('-') {
            DiffTier::Breaking
        } else {
            DiffTier::ReviewRequired
        };
        items.push(DiffItem {
            tier,
            category: "lock",
            id: LOCK_FILE.into(),
            message: format!("meta.lock: {line}"),
        });
    }

    let breaking_count = items
        .iter()
        .filter(|i| i.tier == DiffTier::Breaking)
        .count();
    let review_count = items
        .iter()
        .filter(|i| i.tier == DiffTier::ReviewRequired)
        .count();
    let non_breaking_count = items
        .iter()
        .filter(|i| i.tier == DiffTier::NonBreaking)
        .count();

    Ok(DiffReport {
        spec: spec_rel.to_string(),
        base: base_rev.to_string(),
        head: head_rev.unwrap_or("worktree").to_string(),
        breaking_count,
        review_count,
        non_breaking_count,
        items,
        lock_delta,
    })
}

fn diff_gates(base: &Gate, head: &Gate, items: &mut Vec<DiffItem>) {
    // 1. Tier changes
    if head.tier < base.tier {
        items.push(DiffItem {
            tier: DiffTier::Breaking,
            category: "tier",
            id: head.name.clone(),
            message: format!(
                "gate tier weakened: `{}` -> `{}`",
                base.tier.name(),
                head.tier.name()
            ),
        });
    } else if head.tier > base.tier {
        items.push(DiffItem {
            tier: DiffTier::NonBreaking,
            category: "tier",
            id: head.name.clone(),
            message: format!(
                "gate tier strengthened: `{}` -> `{}`",
                base.tier.name(),
                head.tier.name()
            ),
        });
    }

    // 2. Protected globs
    let base_prot: BTreeSet<&str> = base.protect.include.iter().map(String::as_str).collect();
    let head_prot: BTreeSet<&str> = head.protect.include.iter().map(String::as_str).collect();
    for p in base_prot.difference(&head_prot) {
        items.push(DiffItem {
            tier: DiffTier::Breaking,
            category: "protect",
            id: (*p).to_string(),
            message: format!("removed protected glob `{p}`"),
        });
    }
    for p in head_prot.difference(&base_prot) {
        items.push(DiffItem {
            tier: DiffTier::NonBreaking,
            category: "protect",
            id: (*p).to_string(),
            message: format!("added protected glob `{p}`"),
        });
    }

    // 3. Components & forbids
    let base_comps: BTreeMap<&str, _> =
        base.components.iter().map(|c| (c.id.as_str(), c)).collect();
    let head_comps: BTreeMap<&str, _> =
        head.components.iter().map(|c| (c.id.as_str(), c)).collect();
    for (id, bc) in &base_comps {
        match head_comps.get(id) {
            None => items.push(DiffItem {
                tier: DiffTier::Breaking,
                category: "component",
                id: (*id).to_string(),
                message: format!("removed component `{id}`"),
            }),
            Some(hc) => {
                let bf: BTreeSet<&str> = bc.forbids.iter().map(|f| f.target.as_str()).collect();
                let hf: BTreeSet<&str> = hc.forbids.iter().map(|f| f.target.as_str()).collect();
                for removed in bf.difference(&hf) {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "forbids",
                        id: format!("{id}->{removed}"),
                        message: format!("removed `forbids {removed}` from component `{id}`"),
                    });
                }
                for added in hf.difference(&bf) {
                    items.push(DiffItem {
                        tier: DiffTier::NonBreaking,
                        category: "forbids",
                        id: format!("{id}->{added}"),
                        message: format!("added `forbids {added}` to component `{id}`"),
                    });
                }
            }
        }
    }
    for id in head_comps.keys() {
        if !base_comps.contains_key(id) {
            items.push(DiffItem {
                tier: DiffTier::NonBreaking,
                category: "component",
                id: (*id).to_string(),
                message: format!("added component `{id}`"),
            });
        }
    }

    // 4. ADRs
    let base_adrs: BTreeMap<&str, _> = base.adrs.iter().map(|a| (a.id.as_str(), a)).collect();
    let head_adrs: BTreeMap<&str, _> = head.adrs.iter().map(|a| (a.id.as_str(), a)).collect();
    for (id, ba) in &base_adrs {
        match head_adrs.get(id) {
            None => items.push(DiffItem {
                tier: DiffTier::Breaking,
                category: "adr",
                id: (*id).to_string(),
                message: format!("removed ADR `{id}`"),
            }),
            Some(ha) => {
                if ba.statement != ha.statement
                    || ba.rationale != ha.rationale
                    || ba.status != ha.status
                {
                    items.push(DiffItem {
                        tier: DiffTier::ReviewRequired,
                        category: "adr",
                        id: (*id).to_string(),
                        message: format!("modified ADR `{id}` statement/rationale/status"),
                    });
                }
            }
        }
    }
    for id in head_adrs.keys() {
        if !base_adrs.contains_key(id) {
            items.push(DiffItem {
                tier: DiffTier::NonBreaking,
                category: "adr",
                id: (*id).to_string(),
                message: format!("added ADR `{id}`"),
            });
        }
    }

    // 5. Requirements
    let base_reqs: BTreeMap<&str, _> = base
        .requirements
        .iter()
        .filter(|r| !r.synthetic)
        .filter_map(|r| r.id.as_deref().map(|id| (id, r)))
        .collect();
    let head_reqs: BTreeMap<&str, _> = head
        .requirements
        .iter()
        .filter(|r| !r.synthetic)
        .filter_map(|r| r.id.as_deref().map(|id| (id, r)))
        .collect();
    for (id, br) in &base_reqs {
        match head_reqs.get(id) {
            None => items.push(DiffItem {
                tier: DiffTier::Breaking,
                category: "req",
                id: (*id).to_string(),
                message: format!("removed requirement `{id}`"),
            }),
            Some(hr) => {
                if hr.checks.len() < br.checks.len() {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "req",
                        id: (*id).to_string(),
                        message: format!(
                            "requirement `{id}` lost checks ({} -> {})",
                            br.checks.len(),
                            hr.checks.len()
                        ),
                    });
                } else if hr.title != br.title {
                    items.push(DiffItem {
                        tier: DiffTier::ReviewRequired,
                        category: "req",
                        id: (*id).to_string(),
                        message: format!("requirement `{id}` title reworded"),
                    });
                }
            }
        }
    }
    for id in head_reqs.keys() {
        if !base_reqs.contains_key(id) {
            items.push(DiffItem {
                tier: DiffTier::NonBreaking,
                category: "req",
                id: (*id).to_string(),
                message: format!("added requirement `{id}`"),
            });
        }
    }

    // 6. Waivers
    if head.waivers.len() > base.waivers.len() {
        items.push(DiffItem {
            tier: DiffTier::ReviewRequired,
            category: "waive",
            id: "waivers".into(),
            message: format!(
                "waivers increased ({} -> {})",
                base.waivers.len(),
                head.waivers.len()
            ),
        });
    }

    // 7. Formal models
    let base_machines: BTreeSet<&str> = base
        .proof
        .machines
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    let head_machines: BTreeSet<&str> = head
        .proof
        .machines
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    for m in base_machines.difference(&head_machines) {
        items.push(DiffItem {
            tier: DiffTier::Breaking,
            category: "machine",
            id: (*m).to_string(),
            message: format!("removed formal state machine `{m}`"),
        });
    }
    for m in head_machines.difference(&base_machines) {
        items.push(DiffItem {
            tier: DiffTier::NonBreaking,
            category: "machine",
            id: (*m).to_string(),
            message: format!("added formal state machine `{m}`"),
        });
    }
}

pub fn render_human(r: &DiffReport) -> String {
    let mut out = format!("meta diff: `{}` ({} -> {})\n", r.spec, r.base, r.head);
    out.push_str(&format!(
        "  summary: {} breaking · {} review required · {} non-breaking\n",
        r.breaking_count, r.review_count, r.non_breaking_count
    ));
    if r.items.is_empty() {
        out.push_str("  no spec or lockfile changes detected.\n");
        return out;
    }
    for item in &r.items {
        let tag = match item.tier {
            DiffTier::Breaking => "[BREAKING]",
            DiffTier::ReviewRequired => "[REVIEW]  ",
            DiffTier::NonBreaking => "[OK]      ",
        };
        out.push_str(&format!("  {tag} [{}] {}\n", item.category, item.message));
    }
    out
}

pub fn render_pr_comment(r: &DiffReport) -> String {
    let verdict = if r.breaking_count > 0 {
        "### ⚠️ meta-lang Contract Diff — Breaking Changes Detected"
    } else if r.review_count > 0 {
        "### 🔍 meta-lang Contract Diff — Architect Review Required"
    } else {
        "### ✅ meta-lang Contract Diff — Non-Breaking"
    };
    let mut out = format!(
        "{verdict}\n\nSpec `{}` (`{}` → `{}`): **{} breaking**, **{} review required**, **{} non-breaking**.\n\n",
        r.spec, r.base, r.head, r.breaking_count, r.review_count, r.non_breaking_count
    );
    if !r.items.is_empty() {
        out.push_str("<details open>\n<summary>Contract changes</summary>\n\n| Severity | Category | Change |\n|---|---|---|\n");
        for i in &r.items {
            let sev = match i.tier {
                DiffTier::Breaking => "🔴 Breaking",
                DiffTier::ReviewRequired => "🟡 Review",
                DiffTier::NonBreaking => "🟢 Non-breaking",
            };
            out.push_str(&format!("| {sev} | `{}` | {} |\n", i.category, i.message));
        }
        out.push_str("\n</details>\n");
    }
    out
}

fn compile_text(name: &str, text: &str, root: &Path) -> Result<Gate, String> {
    let src = Source::new(name, text);
    let compiled = compile::compile_with_dir(&src, Some(root));
    if let Some(gate) = compiled.gate {
        Ok(gate)
    } else {
        let errs: Vec<String> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.is_error())
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect();
        Err(format!(
            "spec `{name}` failed to compile: {}",
            errs.join("; ")
        ))
    }
}

fn git_show(root: &Path, rev: &str, path: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", &format!("{rev}:{path}")])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

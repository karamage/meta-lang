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
    // Each revision is compiled with its own `include`s, never the worktree's.
    let head_gate = match head_rev {
        Some(rev) => match snapshot(root, rev, spec_rel)? {
            Snapshot::Files(files) => compile_snapshot(spec_rel, &files)?,
            Snapshot::NoSpec => {
                return Err(format!("cannot read `{spec_rel}` at revision `{rev}`"))
            }
            Snapshot::Missing(path) => {
                return Err(format!(
                    "cannot read `{path}`, included by `{spec_rel}`, at revision `{rev}`"
                ))
            }
        },
        None => {
            let text = std::fs::read_to_string(root.join(spec_rel))
                .map_err(|e| format!("cannot read `{spec_rel}`: {e}"))?;
            let dir = root.join(Path::new(spec_rel).parent().unwrap_or(Path::new("")));
            compile_text(spec_rel, &text, &dir)?
        }
    };
    let mut incomparable = None;
    let base_gate = match snapshot(root, base_rev, spec_rel)? {
        Snapshot::Files(files) => Some(compile_snapshot(spec_rel, &files)?),
        Snapshot::NoSpec => None,
        Snapshot::Missing(path) => {
            incomparable = Some(path);
            None
        }
    };

    let mut items = Vec::new();
    match base_gate {
        None if incomparable.is_some() => {
            let path = incomparable.unwrap_or_default();
            items.push(DiffItem {
                tier: DiffTier::ReviewRequired,
                category: "include",
                id: path.clone(),
                message: format!(
                    "cannot compare: `{path}`, included by `{spec_rel}`, is missing at `{base_rev}`"
                ),
            });
        }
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

/// Pairs of checks that differ only in the number of their `at most N`.
fn moved_limits<'a>(
    base: &'a crate::ir::Requirement,
    head: &'a crate::ir::Requirement,
) -> Vec<(&'a crate::ir::Check, &'a crate::ir::Check)> {
    fn rule(c: &crate::ir::Check) -> Option<(&'static str, String)> {
        let n = c.limit()?;
        let (before, after) = c.label.rsplit_once(&format!(" at most {n} "))?;
        Some((c.kind.name(), format!("{before} at most _ {after}")))
    }
    let kept = |c: &crate::ir::Check, other: &crate::ir::Requirement| {
        other.checks.iter().any(|o| o.label == c.label)
    };
    let mut pairs: Vec<(&crate::ir::Check, &crate::ir::Check)> = Vec::new();
    for b in base.checks.iter().filter(|c| !kept(c, head)) {
        let Some(key) = rule(b) else { continue };
        let moved = head.checks.iter().find(|h| {
            !kept(h, base)
                && rule(h).as_ref() == Some(&key)
                && !pairs.iter().any(|(_, taken)| std::ptr::eq(*taken, *h))
        });
        pairs.extend(moved.map(|h| (b, h)));
    }
    pairs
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
                if bc.internal && !hc.internal {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "visibility",
                        id: (*id).to_string(),
                        message: format!("component `{id}` relaxed from `internal` to public"),
                    });
                } else if !bc.internal && hc.internal {
                    items.push(DiffItem {
                        tier: DiffTier::NonBreaking,
                        category: "visibility",
                        id: (*id).to_string(),
                        message: format!("component `{id}` tightened to `internal`"),
                    });
                }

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

                let bo: BTreeSet<&str> = bc.owns.include.iter().map(String::as_str).collect();
                let ho: BTreeSet<&str> = hc.owns.include.iter().map(String::as_str).collect();
                for removed in bo.difference(&ho) {
                    items.push(DiffItem {
                        tier: DiffTier::ReviewRequired,
                        category: "owns",
                        id: (*id).to_string(),
                        message: format!("component `{id}` dropped ownership glob `{removed}`"),
                    });
                }
                for added in ho.difference(&bo) {
                    items.push(DiffItem {
                        tier: DiffTier::NonBreaking,
                        category: "owns",
                        id: (*id).to_string(),
                        message: format!("component `{id}` added ownership glob `{added}`"),
                    });
                }

                let bp: BTreeSet<&str> = bc.packages.iter().map(String::as_str).collect();
                let hp: BTreeSet<&str> = hc.packages.iter().map(String::as_str).collect();
                for removed in bp.difference(&hp) {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "packages",
                        id: (*id).to_string(),
                        message: format!("external component `{id}` dropped package `{removed}`"),
                    });
                }

                let bs: BTreeSet<(&str, Option<&str>)> = bc
                    .lock_symbols
                    .iter()
                    .map(|s| (s.symbol.as_str(), s.file.as_deref()))
                    .collect();
                let hs: BTreeSet<(&str, Option<&str>)> = hc
                    .lock_symbols
                    .iter()
                    .map(|s| (s.symbol.as_str(), s.file.as_deref()))
                    .collect();
                for (sym, file) in bs.difference(&hs) {
                    let loc = file.map(|f| format!(" in `{f}`")).unwrap_or_default();
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "lock_symbol",
                        id: format!("{id}::{sym}"),
                        message: format!("component `{id}` removed `lock symbol \"{sym}\"`{loc}"),
                    });
                }
                for (sym, file) in hs.difference(&bs) {
                    let loc = file.map(|f| format!(" in `{f}`")).unwrap_or_default();
                    items.push(DiffItem {
                        tier: DiffTier::NonBreaking,
                        category: "lock_symbol",
                        id: format!("{id}::{sym}"),
                        message: format!("component `{id}` added `lock symbol \"{sym}\"`{loc}"),
                    });
                }

                let bl: BTreeSet<&str> = bc.lock_labels.iter().map(String::as_str).collect();
                let hl: BTreeSet<&str> = hc.lock_labels.iter().map(String::as_str).collect();
                for tag in bl.difference(&hl) {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "lock_label",
                        id: format!("{id}::{tag}"),
                        message: format!("component `{id}` removed `lock label \"{tag}\"`"),
                    });
                }
                for tag in hl.difference(&bl) {
                    items.push(DiffItem {
                        tier: DiffTier::NonBreaking,
                        category: "lock_label",
                        id: format!("{id}::{tag}"),
                        message: format!("component `{id}` added `lock label \"{tag}\"`"),
                    });
                }

                let bv: BTreeSet<&str> = bc.verified_by.iter().map(String::as_str).collect();
                let hv: BTreeSet<&str> = hc.verified_by.iter().map(String::as_str).collect();
                for v in bv.difference(&hv) {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "verified_by",
                        id: (*id).to_string(),
                        message: format!("component `{id}` removed bound verifier `{v}`"),
                    });
                }
                for v in hv.difference(&bv) {
                    items.push(DiffItem {
                        tier: DiffTier::NonBreaking,
                        category: "verified_by",
                        id: (*id).to_string(),
                        message: format!("component `{id}` added bound verifier `{v}`"),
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
                let br: BTreeMap<&str, &str> = ba
                    .rejected
                    .iter()
                    .map(|r| (r.slug.as_str(), r.reason.as_str()))
                    .collect();
                let hr: BTreeMap<&str, &str> = ha
                    .rejected
                    .iter()
                    .map(|r| (r.slug.as_str(), r.reason.as_str()))
                    .collect();
                for slug in br.keys() {
                    if !hr.contains_key(slug) {
                        items.push(DiffItem {
                            tier: DiffTier::Breaking,
                            category: "adr",
                            id: format!("{id}::{slug}"),
                            message: format!("ADR `{id}` removed rejected alternative `{slug}`"),
                        });
                    }
                }
                for (slug, reason) in &hr {
                    match br.get(slug) {
                        None => items.push(DiffItem {
                            tier: DiffTier::NonBreaking,
                            category: "adr",
                            id: format!("{id}::{slug}"),
                            message: format!("ADR `{id}` recorded rejected alternative `{slug}`"),
                        }),
                        Some(old_r) if old_r != reason => items.push(DiffItem {
                            tier: DiffTier::ReviewRequired,
                            category: "adr",
                            id: format!("{id}::{slug}"),
                            message: format!(
                                "ADR `{id}` changed rationale for rejected alternative `{slug}`"
                            ),
                        }),
                        _ => {}
                    }
                }
                let bg: BTreeSet<&str> = ba.governs.iter().map(String::as_str).collect();
                let hg: BTreeSet<&str> = ha.governs.iter().map(String::as_str).collect();
                for dropped in bg.difference(&hg) {
                    items.push(DiffItem {
                        tier: DiffTier::ReviewRequired,
                        category: "adr",
                        id: (*id).to_string(),
                        message: format!("ADR `{id}` no longer governs `{dropped}`"),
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
                let mut b_checks: BTreeMap<(&str, &str), bool> = br
                    .checks
                    .iter()
                    .map(|c| ((c.kind.name(), c.label.as_str()), c.advisory))
                    .collect();
                let mut h_checks: BTreeMap<(&str, &str), bool> = hr
                    .checks
                    .iter()
                    .map(|c| ((c.kind.name(), c.label.as_str()), c.advisory))
                    .collect();
                for (b, h) in moved_limits(br, hr) {
                    let (was, now) = (b.limit(), h.limit());
                    let (tier, verb) = if now > was || (!b.advisory && h.advisory) {
                        (DiffTier::Breaking, "loosened")
                    } else {
                        (DiffTier::NonBreaking, "tightened")
                    };
                    items.push(DiffItem {
                        tier,
                        category: "req",
                        id: (*id).to_string(),
                        message: format!(
                            "requirement `{id}` {verb} `{}` to `{}`",
                            b.label, h.label
                        ),
                    });
                    b_checks.remove(&(b.kind.name(), b.label.as_str()));
                    h_checks.remove(&(h.kind.name(), h.label.as_str()));
                }
                for ((kind, label), &was_adv) in &b_checks {
                    match h_checks.get(&(*kind, *label)) {
                        None => items.push(DiffItem {
                            tier: DiffTier::Breaking,
                            category: "req",
                            id: (*id).to_string(),
                            message: format!("requirement `{id}` removed check `{label}` ({kind})"),
                        }),
                        Some(&now_adv) if !was_adv && now_adv => items.push(DiffItem {
                            tier: DiffTier::Breaking,
                            category: "req",
                            id: (*id).to_string(),
                            message: format!(
                                "requirement `{id}` downgraded `{label}` to `advisory`"
                            ),
                        }),
                        Some(&now_adv) if was_adv && !now_adv => items.push(DiffItem {
                            tier: DiffTier::NonBreaking,
                            category: "req",
                            id: (*id).to_string(),
                            message: format!(
                                "requirement `{id}` promoted `{label}` from `advisory` to blocking"
                            ),
                        }),
                        _ => {}
                    }
                }
                for (kind, label) in h_checks.keys() {
                    if !b_checks.contains_key(&(*kind, *label)) {
                        items.push(DiffItem {
                            tier: DiffTier::NonBreaking,
                            category: "req",
                            id: (*id).to_string(),
                            message: format!("requirement `{id}` added check `{label}` ({kind})"),
                        });
                    }
                }
                if hr.title != br.title {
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

    // 6. Waivers (individual diff + expiry extension detection)
    let waiver_key = |w: &crate::ir::Waiver| -> (String, String) {
        let sc = w
            .scope
            .as_ref()
            .map(|s| s.include.join(","))
            .unwrap_or_default();
        (w.target.clone(), sc)
    };
    let base_w: BTreeMap<(String, String), &crate::ir::Waiver> =
        base.waivers.iter().map(|w| (waiver_key(w), w)).collect();
    let head_w: BTreeMap<(String, String), &crate::ir::Waiver> =
        head.waivers.iter().map(|w| (waiver_key(w), w)).collect();
    for (k, hw) in &head_w {
        match base_w.get(k) {
            None => {
                let exp = hw
                    .expires
                    .as_deref()
                    .map(|e| format!(", expires {e}"))
                    .unwrap_or_default();
                items.push(DiffItem {
                    tier: DiffTier::ReviewRequired,
                    category: "waive",
                    id: hw.target.clone(),
                    message: format!("added waiver for `{}` ({}{exp})", hw.target, hw.reason),
                });
            }
            Some(bw) => {
                let extended = match (&bw.expires, &hw.expires) {
                    (Some(_), None) => true,
                    (Some(b), Some(h)) => h > b,
                    _ => false,
                };
                if extended {
                    items.push(DiffItem {
                        tier: DiffTier::ReviewRequired,
                        category: "waive",
                        id: hw.target.clone(),
                        message: format!(
                            "extended/removed waiver expiry for `{}` ({} -> {})",
                            hw.target,
                            bw.expires.as_deref().unwrap_or("none"),
                            hw.expires.as_deref().unwrap_or("none")
                        ),
                    });
                }
            }
        }
    }
    for (k, bw) in &base_w {
        if !head_w.contains_key(k) {
            items.push(DiffItem {
                tier: DiffTier::NonBreaking,
                category: "waive",
                id: bw.target.clone(),
                message: format!("removed waiver for `{}`", bw.target),
            });
        }
    }

    // 7. Formal models (machines, decisions, laws)
    let base_machines: BTreeMap<&str, _> = base
        .proof
        .machines
        .iter()
        .map(|m| (m.name.as_str(), m))
        .collect();
    let head_machines: BTreeMap<&str, _> = head
        .proof
        .machines
        .iter()
        .map(|m| (m.name.as_str(), m))
        .collect();
    for (m, bm) in &base_machines {
        match head_machines.get(m) {
            None => items.push(DiffItem {
                tier: DiffTier::Breaking,
                category: "machine",
                id: (*m).to_string(),
                message: format!("removed formal state machine `{m}`"),
            }),
            Some(hm) => {
                let bi: BTreeSet<&str> = bm.invariants_proved.iter().map(String::as_str).collect();
                let hi: BTreeSet<&str> = hm.invariants_proved.iter().map(String::as_str).collect();
                for inv in bi.difference(&hi) {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "machine",
                        id: format!("{m}.{inv}"),
                        message: format!("machine `{m}` removed invariant `{inv}`"),
                    });
                }
                let bl: BTreeSet<&str> = bm.liveness_proved.iter().map(String::as_str).collect();
                let hl: BTreeSet<&str> = hm.liveness_proved.iter().map(String::as_str).collect();
                for prop in bl.difference(&hl) {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "machine",
                        id: format!("{m}.{prop}"),
                        message: format!("machine `{m}` removed liveness property `{prop}`"),
                    });
                }
                let bm_exp: BTreeSet<&str> = bm
                    .markov
                    .as_ref()
                    .map(|mk| mk.expects_proved.iter().map(String::as_str).collect())
                    .unwrap_or_default();
                let hm_exp: BTreeSet<&str> = hm
                    .markov
                    .as_ref()
                    .map(|mk| mk.expects_proved.iter().map(String::as_str).collect())
                    .unwrap_or_default();
                for exp in bm_exp.difference(&hm_exp) {
                    items.push(DiffItem {
                        tier: DiffTier::Breaking,
                        category: "machine",
                        id: (*m).to_string(),
                        message: format!("machine `{m}` removed Markov SLA `{exp}`"),
                    });
                }
            }
        }
    }
    for m in head_machines.keys() {
        if !base_machines.contains_key(m) {
            items.push(DiffItem {
                tier: DiffTier::NonBreaking,
                category: "machine",
                id: (*m).to_string(),
                message: format!("added formal state machine `{m}`"),
            });
        }
    }

    let base_decs: BTreeMap<&str, _> = base
        .proof
        .decisions
        .iter()
        .map(|d| (d.name.as_str(), d))
        .collect();
    let head_decs: BTreeMap<&str, _> = head
        .proof
        .decisions
        .iter()
        .map(|d| (d.name.as_str(), d))
        .collect();
    for (d, bd) in &base_decs {
        match head_decs.get(d) {
            None => items.push(DiffItem {
                tier: DiffTier::Breaking,
                category: "decision",
                id: (*d).to_string(),
                message: format!("removed formal decision table `{d}`"),
            }),
            Some(hd) if hd.decl.rows.len() != bd.decl.rows.len() => items.push(DiffItem {
                tier: DiffTier::ReviewRequired,
                category: "decision",
                id: (*d).to_string(),
                message: format!(
                    "decision table `{d}` row count changed ({} -> {})",
                    bd.decl.rows.len(),
                    hd.decl.rows.len()
                ),
            }),
            _ => {}
        }
    }
    for d in head_decs.keys() {
        if !base_decs.contains_key(d) {
            items.push(DiffItem {
                tier: DiffTier::NonBreaking,
                category: "decision",
                id: (*d).to_string(),
                message: format!("added formal decision table `{d}`"),
            });
        }
    }

    let base_laws: BTreeSet<&str> = base.proof.laws.iter().map(|l| l.name.as_str()).collect();
    let head_laws: BTreeSet<&str> = head.proof.laws.iter().map(|l| l.name.as_str()).collect();
    for l in base_laws.difference(&head_laws) {
        items.push(DiffItem {
            tier: DiffTier::Breaking,
            category: "law",
            id: (*l).to_string(),
            message: format!("removed formal law `{l}`"),
        });
    }
    for l in head_laws.difference(&base_laws) {
        items.push(DiffItem {
            tier: DiffTier::NonBreaking,
            category: "law",
            id: (*l).to_string(),
            message: format!("added formal law `{l}`"),
        });
    }

    diff_meaning(base, head, items);
}

/// Same-named claims whose meaning changed, assumptions that changed under
/// them, and proofs that became bounded or sampled.
fn diff_meaning(base: &Gate, head: &Gate, items: &mut Vec<DiffItem>) {
    if base.model.proof_exhaustive && !head.model.proof_exhaustive {
        items.push(DiffItem {
            tier: DiffTier::Breaking,
            category: "proof",
            id: head.name.clone(),
            message: "`proof exhaustive` removed: bounded and sampled results are accepted again"
                .into(),
        });
    }

    let base_status: BTreeMap<String, &'static str> = base
        .condition_results()
        .into_iter()
        .map(|r| (r.id, r.status))
        .collect();
    for r in head.condition_results() {
        let Some(was) = base_status.get(&r.id) else {
            continue;
        };
        if *was == "proved" && r.status != "proved" {
            items.push(DiffItem {
                tier: DiffTier::Breaking,
                category: r.kind,
                id: r.id.clone(),
                message: format!(
                    "`{}` is no longer proved outright: {} -> {}{}",
                    r.id,
                    was,
                    r.status,
                    if r.reasons.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", r.reasons.join(", "))
                    }
                ),
            });
        }
    }

    let old = base.fingerprints();
    let new = head.fingerprints();
    let changed: BTreeSet<&str> = old
        .iter()
        .filter(|(id, f)| new.get(*id).is_some_and(|g| g.text != f.text))
        .map(|(id, _)| id.as_str())
        .collect();
    for (id, f) in &old {
        let Some(g) = new.get(id) else {
            if matches!(f.kind, "assume" | "fairness" | "setting" | "terminal") {
                items.push(DiffItem {
                    tier: DiffTier::ReviewRequired,
                    category: f.kind,
                    id: id.clone(),
                    message: format!("`{id}` removed (was `{}`)", f.text),
                });
            }
            continue;
        };
        if g.text == f.text {
            continue;
        }
        // An explicit `assume` change already explains the effective fairness.
        if let Some(prop) = id.split("/effective/").nth(1) {
            let assume = id.replace(&format!("/effective/{prop}"), &format!("/assume/{prop}"));
            if changed.contains(assume.as_str()) {
                continue;
            }
        }
        let mut message = format!("`{id}` changed: `{}` -> `{}`", show(&f.text), show(&g.text));
        if matches!(f.kind, "function" | "decision") {
            let name = id.rsplit('/').next().unwrap_or(id);
            let users: Vec<&str> = new
                .iter()
                .filter(|(uid, u)| *uid != id && u.calls.contains(name))
                .map(|(uid, _)| uid.as_str())
                .collect();
            if !users.is_empty() {
                message.push_str(&format!("; used by {}", users.join(", ")));
            }
        }
        items.push(DiffItem {
            tier: DiffTier::ReviewRequired,
            category: f.kind,
            id: id.clone(),
            message,
        });
    }
    for (id, g) in &new {
        if !old.contains_key(id) && matches!(g.kind, "assume" | "fairness" | "setting" | "terminal")
        {
            items.push(DiffItem {
                tier: DiffTier::ReviewRequired,
                category: g.kind,
                id: id.clone(),
                message: format!("`{id}` added: `{}`", show(&g.text)),
            });
        }
    }
}

fn show(text: &str) -> &str {
    if text.is_empty() {
        "(none)"
    } else {
        text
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
        "<!-- meta-pr-review -->\n{verdict}\n\nSpec `{}` (`{}` → `{}`): **{} breaking**, **{} review required**, **{} non-breaking**.\n\n",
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
            let escaped = i
                .message
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('|', "\\|");
            out.push_str(&format!("| {sev} | `{}` | {escaped} |\n", i.category));
        }
        out.push_str("\n</details>\n");
    }
    out
}

/// The spec and its recursive `include`s as one revision stores them.
enum Snapshot {
    /// By path relative to the spec's directory.
    Files(BTreeMap<String, String>),
    /// The revision has no such spec.
    NoSpec,
    /// The revision lacks this included file (repository-relative path).
    Missing(String),
}

fn snapshot(root: &Path, rev: &str, spec_rel: &str) -> Result<Snapshot, String> {
    let include = regex::Regex::new(r#"(?m)^\s*include\s+"([^"]+)""#).map_err(|e| e.to_string())?;
    let spec_dir = Path::new(spec_rel)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let in_repo = |rel: &str| {
        if spec_dir.is_empty() {
            rel.to_string()
        } else {
            format!("{spec_dir}/{rel}")
        }
    };
    let name = Path::new(spec_rel)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| spec_rel.to_string());
    let Some(text) = git_show(root, rev, spec_rel) else {
        return Ok(Snapshot::NoSpec);
    };
    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::from([name.clone()]);
    let mut queue = vec![(name, text)];
    while let Some((rel, text)) = queue.pop() {
        let dir = Path::new(&rel)
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        for cap in include.captures_iter(&text) {
            let inc = &cap[1];
            let child = if dir.is_empty() {
                inc.to_string()
            } else {
                format!("{dir}/{inc}")
            };
            if !seen.insert(child.clone()) {
                continue;
            }
            match git_show(root, rev, &in_repo(&child)) {
                Some(t) => queue.push((child, t)),
                None => return Ok(Snapshot::Missing(in_repo(&child))),
            }
        }
        files.insert(rel, text);
    }
    Ok(Snapshot::Files(files))
}

/// Compile a snapshot from a private directory holding exactly its files.
fn compile_snapshot(spec_rel: &str, files: &BTreeMap<String, String>) -> Result<Gate, String> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("meta-diff-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let write = || -> std::io::Result<()> {
        for (rel, text) in files {
            let path = dir.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, text)?;
        }
        Ok(())
    };
    let name = Path::new(spec_rel)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| spec_rel.to_string());
    let result = match write() {
        Ok(()) => compile_text(spec_rel, &files[&name], &dir),
        Err(e) => Err(format!("cannot stage `{spec_rel}` for comparison: {e}")),
    };
    let _ = std::fs::remove_dir_all(&dir);
    result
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Repo(tempfile::TempDir);

    impl Repo {
        fn new(files: &[(&str, &str)]) -> Repo {
            let dir = tempfile::tempdir().expect("tempdir");
            let r = Repo(dir);
            r.git(&["init", "-q"]);
            r.git(&["config", "user.email", "test@example.com"]);
            r.git(&["config", "user.name", "test"]);
            for (p, t) in files {
                r.write(p, t);
            }
            r.git(&["add", "."]);
            r.git(&["commit", "-qm", "base"]);
            r
        }

        fn git(&self, args: &[&str]) {
            let ok = Command::new("git")
                .arg("-C")
                .arg(self.0.path())
                .args(args)
                .status()
                .expect("git")
                .success();
            assert!(ok, "git {args:?}");
        }

        fn write(&self, rel: &str, text: &str) {
            let path = self.0.path().join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, text).expect("write");
        }

        fn diff(&self) -> DiffReport {
            run(self.0.path(), "gate.meta", "HEAD", None).expect("diff")
        }
    }

    fn worker() -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/concurrency/retries.meta"),
        )
        .expect("example")
    }

    fn ids(r: &DiffReport) -> Vec<(DiffTier, &str)> {
        r.items.iter().map(|i| (i.tier, i.id.as_str())).collect()
    }

    #[test]
    fn an_added_assumption_needs_review() {
        let base = worker();
        let r = Repo::new(&[("gate.meta", &base)]);
        r.write(
            "gate.meta",
            &base.replace(
                "property Completes {",
                "property Completes assume { strong fair succeed } {",
            ),
        );
        let d = r.diff();
        assert_eq!(
            ids(&d),
            [(DiffTier::ReviewRequired, "JOB-001/Worker/assume/Completes")],
            "{:#?}",
            d.items
        );
        assert!(d.items[0].message.contains("strong fair succeed"));
    }

    #[test]
    fn a_weakened_property_under_the_same_name_needs_review() {
        let base = worker();
        let r = Repo::new(&[("gate.meta", &base)]);
        r.write(
            "gate.meta",
            &base.replace("eventually job == Done", "eventually true"),
        );
        let d = r.diff();
        assert_eq!(
            ids(&d),
            [(
                DiffTier::ReviewRequired,
                "JOB-001/Worker/property/Completes"
            )]
        );
        assert!(
            d.items[0]
                .message
                .contains("`eventually job == Done` -> `eventually true`"),
            "{}",
            d.items[0].message
        );
    }

    #[test]
    fn moving_parentheses_in_a_property_is_a_change() {
        let spec = |formula: &str| {
            format!("spec s {{\n  machine M {{\n    state {{ done: Bool, failed: Bool }}\n    init {{ done: true, failed: false }}\n    fair action fail() {{ require not failed step {{ failed = true }} }}\n    reachable Failed {{ failed }}\n    property P {{ {formula} }}\n  }}\n}}\n")
        };
        let r = Repo::new(&[("gate.meta", &spec("(eventually done) or failed"))]);
        r.write("gate.meta", &spec("eventually (done or failed)"));
        let d = r.diff();
        assert_eq!(
            ids(&d),
            [(DiffTier::ReviewRequired, "M/property/P")],
            "{:#?}",
            d.items
        );
    }

    #[test]
    fn formatting_alone_changes_nothing() {
        let base = worker();
        let r = Repo::new(&[("gate.meta", &base)]);
        let reformatted = format!(
            "// reformatted\n{}",
            base.replace("eventually job == Done", "eventually   (job == Done)")
                .replace("\n\n", "\n\n\n")
        );
        r.write("gate.meta", &reformatted);
        let d = r.diff();
        assert!(d.items.is_empty(), "{:#?}", d.items);
    }

    #[test]
    fn a_default_fairness_change_shows_every_affected_property() {
        let base = worker();
        let r = Repo::new(&[("gate.meta", &base)]);
        r.write(
            "gate.meta",
            &base.replace("fair action succeed", "strong fair action succeed"),
        );
        let d = r.diff();
        let got = ids(&d);
        assert!(
            got.contains(&(DiffTier::ReviewRequired, "JOB-001/Worker/fairness/succeed")),
            "{got:?}"
        );
        assert!(
            got.contains(&(
                DiffTier::ReviewRequired,
                "JOB-001/Worker/effective/Completes"
            )),
            "{got:?}"
        );
    }

    const SHARED: &str = "fn cap(x: Int) -> Int = min(x, 10)\n";
    const NESTED: &str = "include \"inner.meta\"\nfn limit(x: Int) -> Int = cap(x)\n";
    const GATE: &str = r#"include "lib/outer.meta"
spec s {
  law Capped { forall x in 0..=20: limit(x) <= 10 }
}
"#;

    #[test]
    fn nested_includes_are_read_from_each_revision() {
        let r = Repo::new(&[
            ("gate.meta", GATE),
            ("lib/outer.meta", NESTED),
            ("lib/inner.meta", SHARED),
        ]);
        // Only the innermost shared function changes, in the worktree.
        r.write("lib/inner.meta", "fn cap(x: Int) -> Int = min(x, 9)\n");
        let d = r.diff();
        let item = d
            .items
            .iter()
            .find(|i| i.id == "function/cap")
            .unwrap_or_else(|| panic!("{:#?}", d.items));
        assert_eq!(item.tier, DiffTier::ReviewRequired);
        assert!(item.message.contains("min(x, 10)"), "{}", item.message);
        assert!(
            item.message.contains("used by") && item.message.contains("law/Capped"),
            "{}",
            item.message
        );
        assert!(item.message.contains("function/limit"), "{}", item.message);
    }

    #[test]
    fn a_missing_base_include_is_reported_as_incomparable() {
        let r = Repo::new(&[("gate.meta", GATE), ("lib/outer.meta", NESTED)]);
        r.write("lib/inner.meta", SHARED);
        let d = r.diff();
        assert_eq!(d.items.len(), 1, "{:#?}", d.items);
        assert_eq!(d.items[0].category, "include");
        assert_eq!(d.items[0].id, "lib/inner.meta");
    }

    #[test]
    fn dropping_proof_exhaustive_or_exhaustiveness_is_breaking() {
        let base = "spec s {\n  proof exhaustive\n  law L { forall x in 0..=3: x >= 0 }\n}\n";
        let r = Repo::new(&[("gate.meta", base)]);
        r.write("gate.meta", &base.replace("  proof exhaustive\n", ""));
        let d = r.diff();
        assert_eq!(ids(&d), [(DiffTier::Breaking, "s")], "{:#?}", d.items);

        let r = Repo::new(&[("gate.meta", base)]);
        r.write(
            "gate.meta",
            &base
                .replace("  proof exhaustive\n", "")
                .replace("0..=3", "0..=100000"),
        );
        let d = r.diff();
        let got = ids(&d);
        assert!(got.contains(&(DiffTier::Breaking, "law/L")), "{got:?}");
    }

    #[test]
    fn raising_a_limit_is_breaking_and_lowering_it_is_not() {
        let gate = |todo: u32, lines: u32| {
            format!(
                "spec s {{\n  req R \"r\" {{\n    files \"src/**\" must contain \"TODO\" at most {todo} times\n    files \"src/**\" must have at most {lines} lines\n  }}\n}}\n"
            )
        };
        let r = Repo::new(&[("gate.meta", &gate(5, 100))]);
        r.write("gate.meta", &gate(3, 200));
        let d = r.diff();
        let got: Vec<(DiffTier, &str)> = d
            .items
            .iter()
            .map(|i| (i.tier, i.message.as_str()))
            .collect();
        assert_eq!(got.len(), 2, "{got:?}");
        for (tier, words) in [
            (
                DiffTier::Breaking,
                ["loosened", "at most 100 lines", "at most 200 lines"],
            ),
            (
                DiffTier::NonBreaking,
                ["tightened", "at most 5 times", "at most 3 times"],
            ),
        ] {
            assert!(
                got.iter()
                    .any(|(t, m)| *t == tier && words.iter().all(|w| m.contains(w))),
                "{got:?}"
            );
        }
    }
}

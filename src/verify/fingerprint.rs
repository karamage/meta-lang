//! Canonical text of every claim and assumption of a verified spec, keyed by
//! the same ids as [`super::evidence`], for `meta diff` to compare two
//! revisions by meaning: positions, spacing and comments never enter it.

use std::collections::{BTreeMap, BTreeSet};

use super::evidence::{condition_results, fairness_word};
use super::ProofCertificate;
use crate::sema::SemanticModel;
use crate::syntax::pretty;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    /// `law`, `decision`, `function`, `invariant`, `property`, `transition`,
    /// `reachable`, `terminal`, `assume`, `fairness` or `setting`.
    pub kind: &'static str,
    pub text: String,
    /// Functions and decision tables the text calls, directly or through
    /// other definitions.
    pub calls: BTreeSet<String>,
}

/// Every fingerprint of the spec, by id.
pub fn fingerprints(
    proof: &ProofCertificate,
    model: &SemanticModel,
) -> BTreeMap<String, Fingerprint> {
    let defs: Vec<String> = model
        .fns
        .keys()
        .cloned()
        .chain(model.decisions.iter().map(|(_, d)| d.name.name.clone()))
        .collect();
    let mut texts: BTreeMap<String, (&'static str, String)> = BTreeMap::new();

    for (name, sig) in &model.fns {
        let params: Vec<String> = sig
            .params
            .iter()
            .map(|(n, t)| format!("{n}: {}", t.display()))
            .collect();
        texts.insert(
            format!("function/{name}"),
            (
                "function",
                format!(
                    "({}) -> {} = {}",
                    params.join(", "),
                    sig.ret_ty.display(),
                    pretty::expr(&sig.body)
                ),
            ),
        );
    }
    for (req, law) in &model.laws {
        texts.insert(
            format!("{}law/{}", req_prefix(req.as_deref()), law.name.name),
            ("law", pretty::expr(&law.body)),
        );
    }
    for dec in &proof.decisions {
        let rows: Vec<String> = dec
            .decl
            .rows
            .iter()
            .map(|r| {
                let pats: Vec<String> = r.pats.iter().map(pretty::pat).collect();
                format!("| {} | -> {}", pats.join(" | "), pretty::expr(&r.output))
            })
            .collect();
        let params: Vec<String> = dec
            .params
            .iter()
            .map(|(n, t)| format!("{n}: {}", t.display()))
            .collect();
        texts.insert(
            format!("{}decision/{}", req_prefix(dec.req_id.as_deref()), dec.name),
            (
                "decision",
                format!(
                    "({}) -> {} {} {}",
                    params.join(", "),
                    dec.ret_ty.display(),
                    dec.policy,
                    rows.join(" ")
                ),
            ),
        );
    }

    let results = condition_results(proof);
    for m in &proof.machines {
        let mac = &m.decl;
        let pre = format!("{}{}/", req_prefix(m.req_id.as_deref()), m.name);
        for inv in &mac.invariants {
            texts.insert(
                format!("{pre}invariant/{}", inv.name.name),
                ("invariant", pretty::expr(&inv.expr)),
            );
        }
        for rule in &mac.transitions {
            texts.insert(
                format!("{pre}transition/{}", rule.name.name),
                ("transition", pretty::expr(&rule.expr)),
            );
        }
        for goal in &mac.reachables {
            texts.insert(
                format!("{pre}reachable/{}", goal.name.name),
                ("reachable", pretty::expr(&goal.expr)),
            );
        }
        for prop in &mac.properties {
            let id = format!("{pre}property/{}", prop.name.name);
            texts.insert(id.clone(), ("property", pretty::temporal(&prop.formula)));
            let assumes: Vec<String> = prop
                .assumes
                .iter()
                .map(|o| format!("{} {}", fairness_word(o.fairness), o.action.name))
                .collect();
            texts.insert(
                format!("{pre}assume/{}", prop.name.name),
                ("assume", assumes.join(", ")),
            );
            // The fairness actually in effect, declared defaults included.
            if let Some(a) = results
                .iter()
                .find(|r| r.id == id)
                .and_then(|r| r.assumptions.as_ref())
            {
                if prop.formula.as_safety_invariant().is_none() {
                    texts.insert(
                        format!("{pre}effective/{}", prop.name.name),
                        (
                            "assume",
                            format!(
                                "fair [{}]; strong fair [{}]; faults [{}]",
                                a.fair.join(", "),
                                a.strong_fair.join(", "),
                                a.faults.join(", ")
                            ),
                        ),
                    );
                }
            }
        }
        if let Some(t) = &mac.terminal {
            texts.insert(format!("{pre}terminal"), ("terminal", pretty::expr(t)));
        }
        for act in &mac.actions {
            texts.insert(
                format!("{pre}fairness/{}", act.name.name),
                ("fairness", fairness_word(act.fairness).to_string()),
            );
        }
        let cfg = mac.verify_cfg.as_deref();
        let show = |v: Option<String>| v.unwrap_or_else(|| "default".into());
        let ephemeral: Vec<&str> = mac
            .state
            .iter()
            .filter(|f| f.ephemeral)
            .map(|f| f.name.name.as_str())
            .collect();
        for (key, val) in [
            (
                "depth",
                show(cfg.and_then(|c| c.depth).map(|(d, _)| d.to_string())),
            ),
            (
                "max_states",
                show(cfg.and_then(|c| c.max_states).map(|(d, _)| d.to_string())),
            ),
            (
                "threads",
                show(cfg.and_then(|c| c.threads).map(|(d, _)| d.to_string())),
            ),
            (
                "crashes",
                format!(
                    "{}; ephemeral [{}]",
                    show(cfg.and_then(|c| c.crashes).map(|(b, _)| b.to_string())),
                    ephemeral.join(", ")
                ),
            ),
            (
                "deadlocks",
                show(cfg.and_then(|c| c.deadlocks).map(|(b, _)| b.to_string())),
            ),
        ] {
            texts.insert(format!("{pre}setting/{key}"), ("setting", val));
        }
    }

    // Direct calls, then their closure through definitions.
    let direct: BTreeMap<String, BTreeSet<String>> = texts
        .iter()
        .map(|(id, (_, t))| (id.clone(), calls_in(t, &defs)))
        .collect();
    let def_calls: BTreeMap<String, BTreeSet<String>> = defs
        .iter()
        .map(|d| {
            let id = texts
                .keys()
                .find(|k| {
                    k.as_str() == format!("function/{d}") || k.ends_with(&format!("decision/{d}"))
                })
                .cloned()
                .unwrap_or_default();
            (d.clone(), direct.get(&id).cloned().unwrap_or_default())
        })
        .collect();
    texts
        .into_iter()
        .map(|(id, (kind, text))| {
            let mut calls = direct.get(&id).cloned().unwrap_or_default();
            let mut queue: Vec<String> = calls.iter().cloned().collect();
            while let Some(d) = queue.pop() {
                for c in def_calls.get(&d).into_iter().flatten() {
                    if calls.insert(c.clone()) {
                        queue.push(c.clone());
                    }
                }
            }
            (id, Fingerprint { kind, text, calls })
        })
        .collect()
}

fn req_prefix(req: Option<&str>) -> String {
    req.map(|r| format!("{r}/")).unwrap_or_default()
}

/// Names of `defs` that `text` calls, as `name(` at a word boundary.
fn calls_in(text: &str, defs: &[String]) -> BTreeSet<String> {
    defs.iter()
        .filter(|d| {
            let pat = format!("{d}(");
            text.match_indices(&pat).any(|(i, _)| {
                i == 0
                    || !text[..i]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_alphanumeric() || c == '_')
            })
        })
        .cloned()
        .collect()
}

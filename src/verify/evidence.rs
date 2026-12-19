//! Per-condition verification results: what each law, table, invariant,
//! property, goal, scenario and quantitative bound was shown to satisfy, how,
//! within which limits and under which assumptions.
//!
//! Everything here is derived from the [`ProofCertificate`] of one run, in
//! declaration order, so the same input and settings give the same list.
//! A condition that was not proved outright says so (`checked_within_bounds`,
//! `holds_on_sample`, `not_found_within_bounds`, ...) instead of disappearing.

use serde::Serialize;

use super::{ProofCertificate, VerifiedDecision, VerifiedLaw, VerifiedMachine};
use crate::diag::Span;
use crate::syntax::ast::Fairness;

/// Version of the `evidence` object, independent of the outer `schema`.
pub const EVIDENCE_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize)]
pub struct SearchLimits {
    pub depth: usize,
    pub max_states: usize,
    pub states: usize,
    pub transitions: usize,
}

/// The assumptions a machine result rests on.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Assumptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<usize>,
    pub crashes: bool,
    pub symmetry_reduced: bool,
    /// Weakly fair actions in effect for this condition.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fair: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub strong_fair: Vec<String>,
    /// Actions that may happen only finitely often.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<String>,
    /// Per-property `assume` overrides, as `action: declared -> effective`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ConditionResult {
    /// `[REQ/][machine/]kind/name`, unique within the run.
    pub id: String,
    pub kind: &'static str,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// `proved`, `checked_within_bounds`, `holds_on_sample`, `vacuous`,
    /// `reached`, `not_found_within_bounds`, `passed` or `generated_not_run`.
    pub status: &'static str,
    /// `bfs`, `enumeration`, `partition`, `sample`, `passage_solve`,
    /// `cost_distribution`, `scenario_replay` or `synthesis`.
    pub method: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<SearchLimits>,
    /// Why the result is bounded: `depth`, `max_states`, `sampled_inputs`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assumptions: Option<Assumptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instances: Option<usize>,
    /// Length of the shortest witness found, for a reached goal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<usize>,
    /// Certified bounds on a quantitative metric.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f64; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Where the condition is declared, to attach warnings to it.
    #[serde(skip)]
    pub span: Span,
}

impl ConditionResult {
    fn new(
        prefix: &str,
        machine: Option<&str>,
        kind: &'static str,
        name: &str,
        status: &'static str,
        method: &'static str,
        span: Span,
    ) -> Self {
        ConditionResult {
            id: format!("{prefix}{kind}/{name}"),
            kind,
            name: name.to_string(),
            machine: machine.map(str::to_string),
            status,
            method,
            limits: None,
            reasons: Vec::new(),
            diagnostics: Vec::new(),
            assumptions: None,
            instances: None,
            steps: None,
            bounds: None,
            detail: None,
            span,
        }
    }

    /// Settled without a bound: nothing for a reader to follow up.
    pub fn is_definitive(&self) -> bool {
        matches!(self.status, "proved" | "reached" | "passed")
    }
}

/// One result per declared condition of the run.
pub fn condition_results(proof: &ProofCertificate) -> Vec<ConditionResult> {
    let mut out = Vec::new();
    for law in &proof.laws {
        out.push(law_result(law));
    }
    for dec in &proof.decisions {
        out.push(decision_result(dec));
        if dec.decl.bind.is_some() {
            let mut r = ConditionResult::new(
                &prefix(dec.req_id.as_deref(), None),
                None,
                "conformance",
                &format!("{}/vectors", dec.name),
                "generated_not_run",
                "synthesis",
                dec.decl.name.span,
            );
            r.instances = Some(dec.vectors.len());
            r.detail = Some("vectors are run against the implementation by `meta check`".into());
            out.push(r);
        }
    }
    for m in &proof.machines {
        machine_results(m, &mut out);
    }
    out
}

fn prefix(req: Option<&str>, machine: Option<&str>) -> String {
    let mut p = String::new();
    if let Some(r) = req {
        p.push_str(r);
        p.push('/');
    }
    if let Some(m) = machine {
        p.push_str(m);
        p.push('/');
    }
    p
}

fn law_result(law: &VerifiedLaw) -> ConditionResult {
    let (status, method) = if law.instances_checked == 0 || law.vacuous {
        (
            "vacuous",
            if law.exhaustive {
                "enumeration"
            } else {
                "sample"
            },
        )
    } else if law.exhaustive {
        ("proved", "enumeration")
    } else {
        ("holds_on_sample", "sample")
    };
    let mut r = ConditionResult::new(
        &prefix(law.req_id.as_deref(), None),
        None,
        "law",
        &law.name,
        status,
        method,
        Span::default(),
    );
    r.instances = Some(law.instances_checked);
    if !law.exhaustive {
        r.reasons.push("sampled_inputs");
    }
    r
}

fn decision_result(dec: &VerifiedDecision) -> ConditionResult {
    let (status, method) = match (dec.exhaustive, dec.inputs_enumerated) {
        (true, true) => ("proved", "enumeration"),
        (true, false) => ("proved", "partition"),
        (false, _) => ("holds_on_sample", "sample"),
    };
    let mut r = ConditionResult::new(
        &prefix(dec.req_id.as_deref(), None),
        None,
        "decision",
        &dec.name,
        status,
        method,
        dec.decl.name.span,
    );
    r.instances = Some(dec.combinations_proved);
    r.detail = Some(format!("{} policy, {} rows", dec.policy, dec.row_count));
    if !dec.exhaustive {
        r.reasons.push("sampled_inputs");
    }
    r
}

fn bound_reasons(m: &VerifiedMachine) -> Vec<&'static str> {
    m.bounds
        .iter()
        .map(|b| {
            if b.starts_with("depth") {
                "depth"
            } else if b.ends_with("states") {
                "max_states"
            } else {
                "sampled_inputs"
            }
        })
        .collect()
}

fn machine_results(m: &VerifiedMachine, out: &mut Vec<ConditionResult>) {
    let mac = &m.decl;
    let name = Some(m.name.as_str());
    let pre = prefix(m.req_id.as_deref(), name);
    let limits = SearchLimits {
        depth: m.depth_limit,
        max_states: m.state_limit,
        states: m.reachable_states,
        transitions: m.transitions_explored,
    };
    let reasons = bound_reasons(m);
    let searched = if m.exhaustive {
        "proved"
    } else {
        "checked_within_bounds"
    };
    let base = Assumptions {
        threads: m.threads,
        crashes: m.crashes,
        symmetry_reduced: m.symmetry_reduced,
        ..Default::default()
    };
    let search = |kind: &'static str, n: &str, span: Span, assumptions: Assumptions| {
        let mut r = ConditionResult::new(&pre, name, kind, n, searched, "bfs", span);
        r.limits = Some(limits.clone());
        r.reasons = reasons.clone();
        r.assumptions = Some(assumptions);
        r
    };

    for inv in &mac.invariants {
        out.push(search("invariant", &inv.name.name, inv.span, base.clone()));
    }
    for prop in &mac.properties {
        let assumptions = if prop.formula.as_safety_invariant().is_some() {
            base.clone()
        } else {
            fairness(m, prop, &base)
        };
        out.push(search("property", &prop.name.name, prop.span, assumptions));
    }
    for rule in &mac.transitions {
        out.push(search(
            "transition",
            &rule.name.name,
            rule.span,
            base.clone(),
        ));
    }
    if m.deadlocks_checked {
        out.push(search("deadlock", "freedom", mac.name.span, base.clone()));
    }
    for goal in &mac.reachables {
        let n = &goal.name.name;
        let mut r = match m.reachable_witnesses.iter().find(|w| &w.name == n) {
            Some(w) => {
                let mut r =
                    ConditionResult::new(&pre, name, "reachable", n, "reached", "bfs", goal.span);
                r.steps = Some(w.steps);
                r
            }
            None => {
                let mut r = ConditionResult::new(
                    &pre,
                    name,
                    "reachable",
                    n,
                    "not_found_within_bounds",
                    "bfs",
                    goal.span,
                );
                r.reasons = reasons.clone();
                r.diagnostics.push("W0541");
                r
            }
        };
        r.limits = Some(limits.clone());
        out.push(r);
    }
    for sc in &mac.scenarios {
        let status = if m.scenarios_passed.contains(&sc.name.name) {
            "passed"
        } else {
            "not_run"
        };
        out.push(ConditionResult::new(
            &pre,
            name,
            "scenario",
            &sc.name.name,
            status,
            "scenario_replay",
            sc.span,
        ));
    }
    for (i, ex) in mac.expects.iter().enumerate() {
        let text = crate::syntax::pretty::quant_expect(ex);
        let ev = m
            .markov
            .as_ref()
            .and_then(|mk| mk.evidence.iter().find(|e| e.expect == text));
        let (status, method) = match ev {
            Some(e) => ("proved", e.method),
            None => ("not_evaluated", "passage_solve"),
        };
        let mut r = ConditionResult::new(
            &pre,
            name,
            "expect",
            &format!("{}", i + 1),
            status,
            method,
            ex.span,
        );
        r.detail = Some(text);
        r.bounds = ev.map(|e| e.bounds);
        if let Some(why) = &m.markov_withheld {
            r.reasons = reasons.clone();
            r.detail = Some(format!("{}; {why}", r.detail.unwrap_or_default()));
        }
        out.push(r);
    }
    if mac.bind.is_some() {
        let mut r = ConditionResult::new(
            &pre,
            name,
            "conformance",
            "traces",
            "generated_not_run",
            "synthesis",
            mac.name.span,
        );
        r.instances = Some(m.traces.len());
        r.detail = Some("traces are run against the implementation by `meta check`".into());
        out.push(r);
    }
}

/// The fairness in effect for one temporal property, declared or overridden.
fn fairness(
    m: &VerifiedMachine,
    prop: &crate::syntax::ast::PropertyDecl,
    base: &Assumptions,
) -> Assumptions {
    let mut a = base.clone();
    for act in &m.decl.actions {
        let declared = act.fairness;
        let effective = prop
            .assumes
            .iter()
            .find(|o| o.action.name == act.name.name)
            .map_or(declared, |o| o.fairness);
        if effective != declared {
            a.overrides.push(format!(
                "{}: {} -> {}",
                act.name.name,
                fairness_word(declared),
                fairness_word(effective)
            ));
        }
        let n = act.name.name.clone();
        match effective {
            Fairness::Weak => a.fair.push(n),
            Fairness::Strong => a.strong_fair.push(n),
            Fairness::Fault => a.faults.push(n),
            Fairness::None => {}
        }
    }
    a
}

pub(crate) fn fairness_word(f: Fairness) -> &'static str {
    match f {
        Fairness::None => "none",
        Fairness::Weak => "fair",
        Fairness::Strong => "strong fair",
        Fairness::Fault => "fault",
    }
}

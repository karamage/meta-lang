//! Mutation testing of a spec: plant small bugs in its behaviour and see
//! whether its own claims notice. A claim nobody has seen fail proves little.
//!
//! Every mutant goes through the same checker as `meta verify`. One that still
//! verifies is either *equivalent* (its explored behaviour is identical, decided
//! by comparing state graphs or function values, never guessed) or a *survivor*:
//! a real change of behaviour that no claim forbids, reported with the shortest
//! run that shows the difference.

mod ops;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Instant;

use rayon::prelude::*;
use serde::Serialize;

use super::machine::{self, StateGraph, VerifiedMachine};
use super::VerifyOverrides;
use crate::diag::{Diagnostic, Span};
use crate::sema::check::SemanticModel;
use crate::sema::domain::{collect_expr_ints, collect_pat_ints};
use crate::sema::eval::{
    bounded_integers, checked_type_domain, domain_is_complete, eval_expr, EvalCtx, Val,
};
use crate::sema::types::Ty;
use crate::syntax::ast::*;
use ops::{Change, Mutant};

pub struct Options {
    /// Only mutate this machine, decision or function.
    pub target: Option<String>,
    /// Check at most this many mutants, evenly spread over the spec.
    pub max_mutants: usize,
    /// `tier prototype` reports unreachable actions as warnings, as in `meta verify`.
    pub strict_reachability: bool,
    pub overrides: VerifyOverrides,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// The checker rejects the mutant.
    Killed { code: &'static str, by: String },
    /// The mutant behaves differently and every claim still holds.
    Survived { difference: String },
    /// The mutant behaves exactly like the spec on every input and state.
    Equivalent,
    /// A fairness assumption was weakened and every property still holds.
    Unneeded,
    /// Neither killed nor told apart within the search bounds.
    Undecided { reason: String },
}

#[derive(Clone, Debug, Serialize)]
pub struct MutantReport {
    pub target: String,
    pub place: String,
    pub operator: &'static str,
    #[serde(skip)]
    pub span: Span,
    /// The span belongs to an `include`d file, not to the spec.
    pub included: bool,
    pub from: String,
    pub to: String,
    #[serde(flatten)]
    pub verdict: Verdict,
}

/// A claim that rejected no mutant of its machine, even with every other claim removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IdleClaim {
    pub machine: String,
    pub kind: &'static str,
    pub name: String,
    #[serde(skip)]
    pub span: Span,
}

#[derive(Clone, Debug, Serialize)]
pub struct MutationReport {
    pub killed: usize,
    pub survived: usize,
    pub equivalent: usize,
    pub undecided: usize,
    /// Fairness assumptions that no property needs. Not part of the score.
    pub unneeded: usize,
    /// Mutants generated; more than were checked when `--max-mutants` cut them.
    pub generated: usize,
    pub mutants: Vec<MutantReport>,
    pub idle_claims: Vec<IdleClaim>,
    /// Decisions and functions that no law, machine or other table uses, so no mutant of them could be caught.
    pub unclaimed: Vec<String>,
    pub duration_ms: u64,
}

impl MutationReport {
    pub fn checked(&self) -> usize {
        self.mutants.len()
    }

    /// Percentage of behaviour-changing mutants that were caught. Undecided
    /// mutants count against it. `None` when there was nothing to catch.
    pub fn score(&self) -> Option<f64> {
        let total = self.killed + self.survived + self.undecided;
        (total > 0).then_some(100.0 * self.killed as f64 / total as f64)
    }
}

/// Codes that mean "the checker could not decide", not "the checker found a bug".
const INDETERMINATE: [&str; 3] = ["E0509", "E0539", "E0544"];

/// Mutate `model` and check every mutant. The unmodified model has to verify
/// first; otherwise its diagnostics are returned.
pub fn run(model: &SemanticModel, opts: &Options) -> Result<MutationReport, Vec<Diagnostic>> {
    let started = Instant::now();
    let mut base = model.clone();
    // Only expressions and types matter from here on: drop what clones would copy,
    // and the conformance traces nobody runs.
    base.merged_items = Vec::new();
    base.included_files = BTreeMap::new();
    base.machines.iter_mut().for_each(|(_, m)| m.bind = None);
    base.decisions.iter_mut().for_each(|(_, d)| d.bind = None);

    let overrides = VerifyOverrides {
        keep_graph: true,
        ..opts.overrides
    };
    let baseline = super::verify_model_with_overrides(&base, opts.strict_reachability, &overrides);
    if baseline.diagnostics.iter().any(Diagnostic::is_error) {
        return Err(baseline.diagnostics);
    }

    let wanted = |name: &str| opts.target.as_deref().is_none_or(|t| t == name);
    let mut mutants = Vec::new();
    let mut unclaimed = Vec::new();
    for (i, (_, mac)) in base.machines.iter().enumerate() {
        if wanted(&mac.name.name) {
            mutants.extend(ops::machine(i, mac, &base));
        }
    }
    for (i, (_, dec)) in base.decisions.iter().enumerate() {
        let name = &dec.name.name;
        if wanted(name) {
            if Dependents::of(name, &base).is_empty() {
                unclaimed.push(format!("decision {name}"));
            } else {
                mutants.extend(ops::decision(i, dec, &base));
            }
        }
    }
    for name in base.fns.keys().filter(|n| wanted(n)) {
        if Dependents::of(name, &base).is_empty() {
            unclaimed.push(format!("fn {name}"));
        } else {
            mutants.extend(ops::function(name, &base));
        }
    }
    let mut seen = HashSet::new();
    mutants.retain(|m| {
        seen.insert((
            m.target.clone(),
            m.place.clone(),
            m.span,
            m.from.clone(),
            m.to.clone(),
        ))
    });
    let generated = mutants.len();
    if generated > opts.max_mutants {
        let keep: HashSet<usize> = (0..opts.max_mutants)
            .map(|k| k * generated / opts.max_mutants)
            .collect();
        let mut i = 0;
        mutants.retain(|_| {
            i += 1;
            keep.contains(&(i - 1))
        });
    }

    let cx = Checker {
        base: &base,
        machines: &baseline.proof.machines,
        strict: opts.strict_reachability,
        overrides,
    };
    let verdicts: Vec<Verdict> = mutants.par_iter().map(|m| cx.judge(m)).collect();
    // With mutants left out, "no mutant breaks it" would be a statement about the sample.
    let idle_claims = if mutants.len() == generated {
        cx.idle_claims(&mutants, &verdicts)
    } else {
        Vec::new()
    };

    let count = |f: fn(&Verdict) -> bool| verdicts.iter().filter(|v| f(v)).count();
    Ok(MutationReport {
        killed: count(|v| matches!(v, Verdict::Killed { .. })),
        survived: count(|v| matches!(v, Verdict::Survived { .. })),
        equivalent: count(|v| matches!(v, Verdict::Equivalent)),
        undecided: count(|v| matches!(v, Verdict::Undecided { .. })),
        unneeded: count(|v| matches!(v, Verdict::Unneeded)),
        generated,
        idle_claims,
        unclaimed,
        mutants: mutants
            .into_iter()
            .zip(verdicts)
            .map(|(m, verdict)| MutantReport {
                included: matches!(m.change, Change::Fn(..))
                    && model.included_fns.contains(&m.target),
                target: m.target,
                place: m.place,
                operator: m.operator,
                span: m.span,
                from: m.from,
                to: m.to,
                verdict,
            })
            .collect(),
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/// The laws, tables and machines that use a function or table, directly or
/// through other definitions.
struct Dependents {
    laws: BTreeSet<usize>,
    machines: BTreeSet<usize>,
}

impl Dependents {
    fn of(name: &str, model: &SemanticModel) -> Dependents {
        let mut reached: BTreeSet<&str> = BTreeSet::from([name]);
        loop {
            let before = reached.len();
            for (f, sig) in &model.fns {
                if calls_any(&sig.body, &reached) {
                    reached.insert(f);
                }
            }
            for (_, d) in &model.decisions {
                if d.rows.iter().any(|r| calls_any(&r.output, &reached)) {
                    reached.insert(&d.name.name);
                }
            }
            if reached.len() == before {
                break;
            }
        }
        Dependents {
            laws: (0..model.laws.len())
                .filter(|&i| calls_any(&model.laws[i].1.body, &reached))
                .collect(),
            machines: (0..model.machines.len())
                .filter(|&i| {
                    machine::machine_exprs(&model.machines[i].1)
                        .iter()
                        .any(|e| calls_any(e, &reached))
                })
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.laws.is_empty() && self.machines.is_empty()
    }
}

fn calls_any(e: &Expr, names: &BTreeSet<&str>) -> bool {
    let mut hit = false;
    e.walk(&mut |x| {
        if let Expr::Call { func, .. } = x {
            hit |= names.contains(func.name.as_str());
        }
    });
    hit
}

struct Checker<'a> {
    base: &'a SemanticModel,
    machines: &'a [VerifiedMachine],
    strict: bool,
    overrides: VerifyOverrides,
}

impl Checker<'_> {
    fn judge(&self, m: &Mutant) -> Verdict {
        match &m.change {
            Change::Machine(i, mac) => match self.judge_machine(*i, mac) {
                // The steps are the same, so only a liveness property can object.
                Verdict::Equivalent if m.operator == ops::WEAKEN_FAIRNESS => Verdict::Unneeded,
                v => v,
            },
            Change::Decision(i, dec) => {
                let mut changed = self.base.clone();
                changed.decisions[*i].1 = (**dec).clone();
                self.judge_definition(&m.target, changed)
            }
            Change::Fn(name, body) => {
                let mut changed = self.base.clone();
                if let Some(sig) = changed.fns.get_mut(name) {
                    sig.body = body.clone();
                }
                self.judge_definition(name, changed)
            }
        }
    }

    fn judge_machine(&self, idx: usize, mac: &MachineDecl) -> Verdict {
        let orig = &self.machines[idx];
        // A mutant that removes a guard can blow up the state space. A search a few
        // times the size of the original is enough to tell the two apart.
        let overrides = VerifyOverrides {
            max_states: Some(orig.state_limit.min((orig.reachable_states * 4).max(2_000))),
            ..self.overrides
        };
        let mut diags = Vec::new();
        let vm = machine::verify_machine_with_overrides(
            None,
            mac,
            self.base,
            self.strict,
            &overrides,
            &mut diags,
        );
        let vm = match (rejection(&diags), vm) {
            (Some(v), _) => return v,
            (None, Some(vm)) => vm,
            (None, None) => {
                return Verdict::Undecided {
                    reason: "the checker gave no result".into(),
                }
            }
        };
        let (Some(a), Some(b)) = (&orig.graph, &vm.graph) else {
            return Verdict::Undecided {
                reason: "the state graph was not recorded".into(),
            };
        };
        match behaviour_difference(a, b) {
            Some(difference) => Verdict::Survived { difference },
            None if orig.exhaustive
                && vm.exhaustive
                && orig.symmetry_reduced == vm.symmetry_reduced =>
            {
                Verdict::Equivalent
            }
            None => Verdict::Undecided {
                reason: "no difference within the search bounds".into(),
            },
        }
    }

    /// `changed` differs from the base only in the body of `name`.
    fn judge_definition(&self, name: &str, mut changed: SemanticModel) -> Verdict {
        let uses = Dependents::of(name, &changed);
        // Everything that does not reach `name` would give the same result again.
        let mut i = 0;
        changed.laws.retain(|_| {
            i += 1;
            uses.laws.contains(&(i - 1))
        });
        let mut i = 0;
        changed.machines.retain(|_| {
            i += 1;
            uses.machines.contains(&(i - 1))
        });
        let v = super::verify_model_with_overrides(&changed, self.strict, &self.overrides);
        if let Some(verdict) = rejection(&v.diagnostics) {
            return verdict;
        }
        match value_difference(name, self.base, &changed) {
            (Some(difference), _) => Verdict::Survived { difference },
            (None, true) => Verdict::Equivalent,
            (None, false) => Verdict::Undecided {
                reason: "no difference on the sampled inputs".into(),
            },
        }
    }

    /// Claims of each machine that reject no mutant at all. A claim that never
    /// comes first is run again on its own before it is called idle.
    fn idle_claims(&self, mutants: &[Mutant], verdicts: &[Verdict]) -> Vec<IdleClaim> {
        let mut out = Vec::new();
        for (idx, (_, mac)) in self.base.machines.iter().enumerate() {
            let killed: Vec<(&MachineDecl, &str)> = mutants
                .iter()
                .zip(verdicts)
                .filter_map(|(m, v)| match (&m.change, v) {
                    (Change::Machine(i, d), Verdict::Killed { by, .. }) if *i == idx => {
                        Some((&**d, by.as_str()))
                    }
                    _ => None,
                })
                .collect();
            if killed.is_empty() {
                continue;
            }
            let named = |k: &'static str, name: &Ident, span: Span| (k, name.name.clone(), span);
            let claims = (mac.invariants.iter())
                .map(|c| named("invariant", &c.name, c.span))
                .chain(
                    mac.transitions
                        .iter()
                        .map(|c| named("transition", &c.name, c.span)),
                )
                .chain(
                    mac.properties
                        .iter()
                        .map(|c| named("property", &c.name, c.span)),
                );
            for (kind, name, span) in claims {
                let quoted = format!("`{name}`");
                if killed.iter().any(|(_, by)| by.contains(&quoted)) {
                    continue;
                }
                let catches_alone = killed.par_iter().any(|(d, _)| {
                    let mut diags = Vec::new();
                    machine::verify_machine_with_overrides(
                        None,
                        &only_claim(d, kind, &name),
                        self.base,
                        false,
                        &self.overrides,
                        &mut diags,
                    );
                    diags
                        .iter()
                        .any(|d| d.is_error() && d.message.contains(&quoted))
                });
                if !catches_alone {
                    out.push(IdleClaim {
                        machine: mac.name.name.clone(),
                        kind,
                        name,
                        span,
                    });
                }
            }
        }
        out
    }
}

/// How the checker rejected a mutant, if it did.
fn rejection(diags: &[Diagnostic]) -> Option<Verdict> {
    let mut errors = diags.iter().filter(|d| d.is_error()).peekable();
    let first = *errors.peek()?;
    Some(match errors.find(|d| !INDETERMINATE.contains(&d.code)) {
        Some(d) => Verdict::Killed {
            code: d.code,
            by: d.message.clone(),
        },
        None => Verdict::Undecided {
            reason: first.message.clone(),
        },
    })
}

/// `mac` with every claim removed except the named one. State types stay.
fn only_claim(mac: &MachineDecl, kind: &str, name: &str) -> MachineDecl {
    let mut m = mac.clone();
    m.invariants
        .retain(|c| kind == "invariant" && c.name.name == name);
    m.transitions
        .retain(|c| kind == "transition" && c.name.name == name);
    m.properties
        .retain(|c| kind == "property" && c.name.name == name);
    m.reachables.clear();
    m.scenarios.clear();
    m.expects.clear();
    for a in m.actions.iter_mut().filter(|a| !a.steps.is_empty()) {
        a.ensure = None;
    }
    let span = m.span;
    let cfg = m.verify_cfg.get_or_insert_with(|| {
        Box::new(VerifyCfg {
            depth: None,
            max_states: None,
            deadlocks: None,
            reachability: None,
            threads: None,
            crashes: None,
            span,
        })
    });
    cfg.deadlocks = Some((false, span));
    cfg.reachability = Some((false, span));
    m
}

/// The first step, in breadth-first order, that only one of the graphs has.
fn behaviour_difference(orig: &StateGraph, mutant: &StateGraph) -> Option<String> {
    let (Some(a0), Some(b0)) = (orig.states.first(), mutant.states.first()) else {
        return None;
    };
    if a0 != b0 {
        return Some(format!("starts in {b0} instead of {a0}"));
    }
    if let Some((path, from, label, to)) = first_extra_step(mutant, orig) {
        let before = reached_by(orig, from, label);
        let instead = if before.is_empty() {
            "the spec does not allow this step".to_string()
        } else {
            format!("the spec reaches {}", before.join(" or "))
        };
        return Some(format!("{path}{label} reaches {to}; {instead}"));
    }
    let (path, _, label, _) = first_extra_step(orig, mutant)?;
    Some(format!("{path}{label} is no longer possible"))
}

fn reached_by<'g>(g: &'g StateGraph, from: &str, label: &str) -> Vec<&'g str> {
    g.edges
        .iter()
        .filter(|(f, _, l)| g.states[*f] == from && l == label)
        .map(|(_, t, _)| g.states[*t].as_str())
        .collect()
}

/// `(path to the step, state before it, label, state after it)`.
fn first_extra_step<'g>(
    g: &'g StateGraph,
    other: &StateGraph,
) -> Option<(String, &'g str, &'g str, &'g str)> {
    let known: HashSet<(&str, &str, &str)> = other
        .edges
        .iter()
        .map(|(f, t, l)| {
            (
                other.states[*f].as_str(),
                l.as_str(),
                other.states[*t].as_str(),
            )
        })
        .collect();
    let (from, to, label) = g.edges.iter().find(|(f, t, l)| {
        !known.contains(&(g.states[*f].as_str(), l.as_str(), g.states[*t].as_str()))
    })?;
    // States are numbered in discovery order, so the first edge into one is its parent.
    let mut parent: HashMap<usize, (usize, &str)> = HashMap::new();
    for (f, t, l) in &g.edges {
        if *t != 0 {
            parent.entry(*t).or_insert((*f, l));
        }
    }
    let mut steps = Vec::new();
    let mut at = *from;
    while let Some((f, l)) = parent.get(&at) {
        steps.push(*l);
        at = *f;
    }
    steps.reverse();
    let path = if steps.is_empty() {
        "from the initial state, ".to_string()
    } else {
        format!("after {}, ", steps.join(", "))
    };
    Some((path, &g.states[*from], label, &g.states[*to]))
}

const MAX_INPUTS: usize = 20_000;

/// The first input on which `name` returns something else, and whether every
/// possible input was compared.
fn value_difference(
    name: &str,
    orig: &SemanticModel,
    mutant: &SemanticModel,
) -> (Option<String>, bool) {
    let Some((params, _)) = signature(name, orig) else {
        return (None, false);
    };
    let mut ints = BTreeSet::new();
    for model in [orig, mutant] {
        if let Some(sig) = model.fns.get(name) {
            collect_expr_ints(&sig.body, &mut ints);
        }
        for (_, d) in model.decisions.iter().filter(|(_, d)| d.name.name == name) {
            for row in &d.rows {
                row.pats.iter().for_each(|p| collect_pat_ints(p, &mut ints));
                collect_expr_ints(&row.output, &mut ints);
            }
        }
    }
    let mut complete = true;
    let mut inputs: Vec<BTreeMap<String, Val>> = vec![BTreeMap::new()];
    for (p, ty) in &params {
        let bounded = bounded_integers(ty, &EvalCtx::new(orig)).ok().flatten();
        let values = match bounded {
            Some(v) => v,
            None => {
                let v = checked_type_domain(ty, orig, &ints).unwrap_or_default();
                complete &= domain_is_complete(ty, &v, orig);
                v
            }
        };
        if inputs.len() * values.len() > MAX_INPUTS {
            complete = false;
        }
        inputs = inputs
            .iter()
            .flat_map(|row| {
                values.iter().map(move |v| {
                    let mut row = row.clone();
                    row.insert(p.clone(), v.clone());
                    row
                })
            })
            .take(MAX_INPUTS)
            .collect();
    }
    let ident = |name: &str| Ident {
        name: name.to_string(),
        span: Span::default(),
    };
    let call = Expr::Call {
        func: ident(name),
        args: params.iter().map(|(p, _)| Expr::Var(ident(p))).collect(),
        span: Span::default(),
    };
    let value = |model: &SemanticModel, row: &BTreeMap<String, Val>| {
        eval_expr(&call, &EvalCtx::with_vars(model, row.clone()))
            .map(|v| v.display())
            .unwrap_or_else(|_| "an error".into())
    };
    for row in &inputs {
        let (was, now) = (value(orig, row), value(mutant, row));
        if was != now {
            let args: Vec<String> = params
                .iter()
                .map(|(p, _)| format!("{p}: {}", row[p].display()))
                .collect();
            let d = format!("{name}({}) returns {now} instead of {was}", args.join(", "));
            return (Some(d), complete);
        }
    }
    (None, complete)
}

fn signature(name: &str, model: &SemanticModel) -> Option<(Vec<(String, Ty)>, Ty)> {
    model
        .fns
        .get(name)
        .map(|s| (s.params.clone(), s.ret_ty.clone()))
        .or_else(|| model.decision_signature(name))
}

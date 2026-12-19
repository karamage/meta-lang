//! Explicit-state model checker and conformance trace synthesizer for
//! `machine` specs.
//!
//! The search is breadth-first, so every safety counterexample is a shortest
//! trace from `init`. Actions with one `step` are atomic. Actions with several
//! steps run as threads: each step is its own transition, so other actions
//! (and other threads) interleave between them, and with `crashes true` a
//! thread may stop between any two steps. Liveness properties are checked on
//! the explored graph afterwards (see [`super::liveness`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use super::liveness::Hop;
use super::markov::{self, MarkovSummary};
use super::symmetry::SymmetrySpec;

mod explore;
mod inputs;
mod live;
pub mod record;
mod safety;
pub mod scenario;
pub mod sim;
#[cfg(test)]
mod tests;
mod traces;

use crate::diag::{Diagnostic, Span};
use crate::sema::check::SemanticModel;
use crate::sema::eval::{collect_expr_ints, eval_expr, EvalCtx, Val, ENABLED_KEY, THREADS_KEY};
use crate::sema::types::Ty;
use crate::syntax::ast::*;
use traces::synthesize_traces;

#[derive(Clone, Debug, Serialize)]
pub struct TraceStep {
    pub action: String,
    pub args: Vec<(String, Val)>,
    pub expect_ok: bool,
    pub expected_state: Option<BTreeMap<String, Val>>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ConformanceTrace {
    pub label: String,
    pub steps: Vec<TraceStep>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
    pub action: String,
}

/// A `reachable` goal and the length of the shortest trace that reaches it.
#[derive(Clone, Debug, Serialize)]
pub struct ReachWitness {
    pub name: String,
    pub steps: usize,
}

/// The explored state graph, kept for `--emit dot` and `--emit html` when it is small enough to draw.
#[derive(Clone, Debug, Default, Serialize)]
pub struct StateGraph {
    pub states: Vec<String>,
    /// Structured field values per state (for interactive diffing in `--emit html`).
    pub fields: Vec<BTreeMap<String, String>>,
    /// Shortest BFS depth from `init` for each state (for layered graph layout).
    pub depths: Vec<usize>,
    pub terminal: Vec<usize>,
    /// `(from, to, label)`
    pub edges: Vec<(usize, usize, String)>,
}

/// States beyond which the state graph is not kept for `--emit dot`.
pub const MAX_DRAWN_STATES: usize = 400;

#[derive(Clone, Debug, Serialize)]
pub struct VerifiedMachine {
    pub name: String,
    pub doc: Option<String>,
    pub req_id: Option<String>,
    pub state_fields: Vec<(String, Ty)>,
    pub init_state: BTreeMap<String, Val>,
    pub reachable_states: usize,
    pub transitions_explored: usize,
    pub max_depth_reached: usize,
    pub invariants_proved: Vec<String>,
    /// `transition` rules that held on every explored step.
    pub transitions_proved: Vec<String>,
    /// Liveness `property`s with no fair counterexample in the explored graph.
    pub liveness_proved: Vec<String>,
    pub reachable_witnesses: Vec<ReachWitness>,
    /// Named `scenario` regression tests that passed on this machine (reported
    /// separately from proof exhaustiveness).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenarios_passed: Vec<String>,
    pub actions_reachable: Vec<String>,
    pub deadlocks_checked: bool,
    /// Running threads that can never continue were looked for.
    pub threads_checked: bool,
    /// Bound on concurrently running multi-step actions, when the machine has any.
    pub threads: Option<usize>,
    pub crashes: bool,
    /// Nominal symmetry reduction was active during verification.
    pub symmetry_reduced: bool,
    /// The whole state space was explored with every action input enumerated,
    /// so the properties are proved rather than checked up to a bound.
    pub exhaustive: bool,
    /// Why the search is bounded, when it is (`depth 10`, `sampled inputs`).
    pub bounds: Vec<String>,
    /// The effective search depth limit.
    pub depth_limit: usize,
    /// The effective state limit.
    pub state_limit: usize,
    pub diagram_initial: String,
    pub diagram_terminals: Vec<String>,
    pub diagram_edges: Vec<DiagramEdge>,
    pub traces: Vec<ConformanceTrace>,
    /// Present when the machine declares Markov weights, costs, or quantitative `expect`s.
    pub markov: Option<Box<MarkovSummary>>,
    /// Why a declared Markov model was not analysed (the explored graph was incomplete).
    /// Distinguishes "no Markov model" (`markov` absent, this absent) from "not analysable".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub markov_withheld: Option<String>,
    /// Present when the graph has at most [`MAX_DRAWN_STATES`] states.
    #[serde(skip)]
    pub graph: Option<Box<StateGraph>>,
    #[serde(skip)]
    pub decl: Box<MachineDecl>,
}

impl VerifiedMachine {
    /// One-line, honest summary: "proved" only when the search was exhaustive.
    pub fn verdict(&self) -> String {
        use crate::style::plural;
        let mut out = format!(
            "{} states, {} transitions",
            self.reachable_states, self.transitions_explored
        );
        if let Some(t) = self.threads {
            out.push_str(&format!(
                " ({t} thread{}{})",
                plural(t),
                if self.crashes { ", crashes" } else { "" }
            ));
        } else if self.crashes {
            out.push_str(" (crashes)");
        }
        if self.symmetry_reduced {
            out.push_str(" [symmetry reduced]");
        }
        let mut props = Vec::new();
        let invs = self.invariants_proved.len();
        if invs > 0 {
            props.push(format!("{invs} invariant{}", plural(invs)));
        }
        let trs = self.transitions_proved.len();
        if trs > 0 {
            props.push(format!("{trs} transition rule{}", plural(trs)));
        }
        let lives = self.liveness_proved.len();
        if lives > 0 {
            props.push(format!(
                "{lives} liveness propert{}",
                if lives == 1 { "y" } else { "ies" }
            ));
        }
        if self.threads.is_some() && self.threads_checked && !self.deadlocks_checked {
            props.push("no stuck threads".to_string());
        }
        let mut props = props.join(", ");
        if self.deadlocks_checked {
            if props.is_empty() {
                props = "deadlock freedom".into();
            } else {
                props.push_str(" + deadlock freedom");
            }
        }
        match (props.is_empty(), self.exhaustive) {
            (false, true) => out.push_str(&format!(", {props} proved over the full state space")),
            (false, false) => out.push_str(&format!(
                ", {props} checked (bounded: {})",
                self.bounds.join(", ")
            )),
            (true, true) => out.push_str(", full state space explored"),
            (true, false) => {
                out.push_str(&format!(" explored (bounded: {})", self.bounds.join(", ")))
            }
        }
        let goals = self.reachable_witnesses.len();
        if goals > 0 {
            out.push_str(&format!(
                "; {goals} reachability goal{} witnessed",
                plural(goals)
            ));
        }
        let missed: Vec<&str> = self
            .decl
            .reachables
            .iter()
            .map(|g| g.name.name.as_str())
            .filter(|g| !self.reachable_witnesses.iter().any(|w| w.name == *g))
            .collect();
        if !missed.is_empty() {
            out.push_str(&format!(
                "; goal{} {} not reached within the bound",
                plural(missed.len()),
                missed.join(", ")
            ));
        }
        let scs = self.scenarios_passed.len();
        if scs > 0 {
            out.push_str(&format!("; {scs} scenario{} passed", plural(scs)));
        }
        if let Some(m) = &self.markov {
            let note = m.short_note();
            if !note.is_empty() {
                out.push_str(&format!("; {note}"));
            }
        }
        if let Some(why) = &self.markov_withheld {
            out.push_str(&format!("; Markov analysis withheld ({why})"));
        }
        out
    }
}

pub(crate) type StateMap = BTreeMap<String, Val>;
type ArgList = Vec<(String, Val)>;

/// What a transition of the state graph does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeKind {
    /// A whole single-step (or relational) action.
    Atomic,
    /// The first step of a multi-step action; a thread starts.
    Start,
    /// Step `n` (0-based) of a running thread.
    Step(usize),
    /// A running thread crashes before step `n`.
    Crash(usize),
    /// A node crash resets all `ephemeral` state fields to `init` and drops running threads.
    NodeCrash,
}

impl EdgeKind {
    pub fn is_crash(self) -> bool {
        matches!(self, EdgeKind::Crash(_) | EdgeKind::NodeCrash)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Edge {
    pub act: usize,
    pub args: ArgList,
    pub choices: ArgList,
    pub kind: EdgeKind,
    pub to: usize,
}

/// How multi-step actions execute.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Every step is its own transition (the model that `meta verify` checks).
    Interleaved,
    /// Each action runs all its steps at once: the sequential view that a
    /// bound implementation is tested against.
    Atomic,
}

/// Search bounds and which deadlocks to report.
#[derive(Clone, Copy)]
struct Limits {
    max_depth: usize,
    max_states: usize,
    /// A non-terminal state with nothing enabled.
    deadlocks: bool,
    /// Running threads that can never continue.
    blocked: bool,
}

/// Successors of a state and the calls it rejects, or the failure (with the
/// call that caused it) that stopped the search.
type SuccResult = Result<(Vec<Succ>, Vec<(usize, ArgList)>), (StepErr, usize, ArgList, EdgeKind)>;

struct StepErr {
    code: &'static str,
    msg: String,
    span: Span,
}

/// A successor of a state, before it is checked and recorded.
struct Succ {
    act: usize,
    args: ArgList,
    choices: ArgList,
    kind: EdgeKind,
    next: StateMap,
}

/// Everything the search needs to know about one machine.
struct Mc<'a> {
    mac: &'a MachineDecl,
    model: &'a SemanticModel,
    fields: Vec<(String, Ty)>,
    ephemeral_init: BTreeMap<String, Val>,
    input_plans: Vec<inputs::ActionInputPlan>,
    thresholds: BTreeSet<i64>,
    max_threads: usize,
    crashes: bool,
    uses_enabled: bool,
    symmetry: SymmetrySpec,
    act_index: HashMap<String, usize>,
}

impl Mc<'_> {
    pub(super) fn all_inputs_complete(&self) -> bool {
        self.input_plans.iter().all(|p| p.complete)
    }

    pub(super) fn sampled_action_reasons(&self) -> Vec<String> {
        self.input_plans
            .iter()
            .filter_map(|p| (!p.complete).then(|| p.truncation_reason.clone()).flatten())
            .collect()
    }
}

/// The result of one breadth-first exploration.
struct Explored {
    states: Vec<StateMap>,
    depths: Vec<usize>,
    /// The hop (source state, edge index) that discovered each state.
    parents: Vec<Option<Hop>>,
    adj: Vec<Vec<Edge>>,
    complete: Vec<bool>,
    disabled: Vec<Vec<(usize, ArgList)>>,
    first_fire: Vec<Option<(usize, usize)>>,
    action_hits: Vec<usize>,
    transitions: usize,
    truncated: bool,
    max_depth_reached: usize,
    terminal: BTreeSet<usize>,
}

pub fn verify_machine(
    req_id: Option<String>,
    mac: &MachineDecl,
    model: &SemanticModel,
    strict_reachability: bool,
    diags: &mut Vec<Diagnostic>,
) -> Option<VerifiedMachine> {
    verify_machine_with_overrides(
        req_id,
        mac,
        model,
        strict_reachability,
        &crate::verify::VerifyOverrides::default(),
        diags,
    )
}

pub fn verify_machine_with_overrides(
    req_id: Option<String>,
    mac: &MachineDecl,
    model: &SemanticModel,
    strict_reachability: bool,
    overrides: &crate::verify::VerifyOverrides,
    diags: &mut Vec<Diagnostic>,
) -> Option<VerifiedMachine> {
    verify_machine_with_trace(
        req_id,
        mac,
        model,
        strict_reachability,
        overrides,
        None,
        diags,
    )
    .0
}

pub(crate) fn verify_machine_with_trace(
    req_id: Option<String>,
    mac: &MachineDecl,
    model: &SemanticModel,
    strict_reachability: bool,
    overrides: &crate::verify::VerifyOverrides,
    trace_goal: Option<Option<&str>>,
    diags: &mut Vec<Diagnostic>,
) -> (Option<VerifiedMachine>, Option<crate::verify::TraceCapture>) {
    let capture_requested = trace_goal.is_some();
    let requested_goal = trace_goal.flatten();
    let mut fields: Vec<(String, Ty)> = Vec::new();
    for f in &mac.state {
        let Some(ty) = model.resolve_type_expr_pure(&f.ty) else {
            return (None, None);
        };
        fields.push((f.name.name.clone(), ty));
    }
    let concurrent = mac.actions.iter().any(ActionDecl::is_multi_step);
    let cfg = mac.verify_cfg.as_ref();

    let max_depth = overrides
        .depth
        .or_else(|| cfg.and_then(|c| c.depth.map(|(d, _)| d)))
        .unwrap_or(10);
    let max_states = overrides
        .max_states
        .or_else(|| cfg.and_then(|c| c.max_states.map(|(m, _)| m)))
        .unwrap_or(5_000);
    let max_threads = overrides
        .threads
        .or_else(|| cfg.and_then(|c| c.threads.map(|(n, _)| n)))
        .unwrap_or(2);
    let crashes = overrides
        .crashes
        .or_else(|| cfg.and_then(|c| c.crashes.map(|(b, _)| b)))
        .unwrap_or(false);

    let base_trace_opts = record::TraceOptions {
        depth: Some(max_depth),
        max_states: Some(max_states),
        threads: concurrent.then_some(max_threads),
        crashes: crashes.then_some(true),
        goal: requested_goal.map(str::to_string),
        ..Default::default()
    };

    // 1. Evaluate `init` and check field types in state 0 via shared safety logic.
    let (mut init_state, globals_init) = match safety::eval_init_state(mac, model, &fields) {
        Ok(pair) => pair,
        Err(sf) => {
            diags.push(safety_failure_to_diag(&sf, None));
            let cap = (capture_requested && requested_goal.is_none()).then(|| {
                crate::verify::TraceCapture::Captured(Box::new(record::build_init_failure_record(
                    mac,
                    &BTreeMap::new(),
                    req_id.clone(),
                    "verify",
                    base_trace_opts.clone(),
                    record::safety_failure_to_outcome(&sf),
                )))
            });
            return (None, cap);
        }
    };

    // 2. Integer thresholds across the machine partition the action input domains.
    let mut thresholds = BTreeSet::new();
    let all_exprs = machine_exprs(mac);
    let uses_enabled = all_exprs.iter().any(|e| expr_uses_call(e, "enabled"));
    let symmetry = SymmetrySpec::for_machine(mac, model, &all_exprs, diags);
    for e in &all_exprs {
        collect_expr_ints(e, &mut thresholds);
    }
    let ephemeral_init: BTreeMap<String, Val> = mac
        .state
        .iter()
        .filter(|f| f.ephemeral)
        .filter_map(|f| {
            globals_init
                .get(&f.name.name)
                .map(|v| (f.name.name.clone(), v.clone()))
        })
        .collect();

    let input_plans = match inputs::build_action_inputs(mac, model, &thresholds) {
        Ok(plans) => plans,
        Err(d) => {
            diags.push(*d);
            return (None, None);
        }
    };
    let inputs_complete = input_plans.iter().all(|p| p.complete);

    let mc = Mc {
        mac,
        model,
        fields: fields.clone(),
        ephemeral_init,
        input_plans,
        thresholds,
        max_threads,
        crashes,
        uses_enabled,
        symmetry,
        act_index: mac
            .actions
            .iter()
            .enumerate()
            .map(|(i, a)| (a.name.name.clone(), i))
            .collect(),
    };
    if mc.symmetry.is_active() {
        init_state = mc.symmetry.canonicalize(&init_state);
    }

    if let Err(sf) = safety::check_init_safety(&mc, &init_state) {
        let diag = match *sf.clone() {
            safety::SafetyFailure::Violated {
                code,
                message,
                span,
                label,
                help,
                ..
            } => {
                let mut d = Diagnostic::error(code, message, span).label(label);
                if let Some(note) = help {
                    d = d.note(note);
                }
                d
            }
            safety::SafetyFailure::EvalError {
                code,
                message,
                span,
                ..
            } => Diagnostic::error(code, message, span),
        };
        diags.push(diag);
        let cap = (capture_requested && requested_goal.is_none()).then(|| {
            if mc.symmetry.is_active() {
                crate::verify::TraceCapture::Unavailable(format!(
                    "machine `{}` uses symmetry reduction; concrete trace extraction is not supported yet",
                    mac.name.name
                ))
            } else {
                crate::verify::TraceCapture::Captured(Box::new(record::build_init_failure_record(
                    mac,
                    &init_state,
                    req_id.clone(),
                    "verify",
                    base_trace_opts.clone(),
                    record::safety_failure_to_outcome(&sf),
                )))
            }
        });
        return (None, cap);
    }
    let check_deadlocks = cfg
        .and_then(|c| c.deadlocks.map(|(b, _)| b))
        .unwrap_or(mac.terminal.is_some());
    let check_blocked = cfg
        .and_then(|c| c.deadlocks.map(|(b, _)| b))
        .unwrap_or(true);
    let check_reachability = cfg
        .and_then(|c| c.reachability.map(|(b, _)| b))
        .unwrap_or(true);

    // 3. Breadth-first search with every safety check on every transition.
    let limits = Limits {
        max_depth,
        max_states,
        deadlocks: check_deadlocks,
        blocked: check_blocked,
    };
    let mut fail_trace_slot: Option<Result<record::TraceRecord, String>> = None;
    let trace_ctx =
        (capture_requested && requested_goal.is_none()).then_some(explore::ExploreTraceCtx {
            slot: &mut fail_trace_slot,
            req_id: req_id.as_deref(),
            base_opts: &base_trace_opts,
        });
    let Some(ex) = mc.explore(&init_state, Mode::Interleaved, limits, diags, trace_ctx) else {
        let cap = fail_trace_slot.map(|res| match res {
            Ok(rec) => crate::verify::TraceCapture::Captured(Box::new(rec)),
            Err(why) => crate::verify::TraceCapture::Unavailable(why),
        });
        return (None, cap);
    };

    // 4. Action reachability (vacuity).
    if check_reachability {
        let mut failed = false;
        for (idx, &hits) in ex.action_hits.iter().enumerate() {
            if hits > 0 {
                continue;
            }
            let act = &mac.actions[idx];
            if !mc.input_plans[idx].complete {
                let mut found_outside_sample = false;
                let mut any_unknown = false;
                for st in &ex.states {
                    match inputs::probe_action_enabled(&mc, st, idx, Mode::Interleaved) {
                        Ok(inputs::EnabledProbe::Enabled) => {
                            found_outside_sample = true;
                            break;
                        }
                        Ok(inputs::EnabledProbe::Disabled) => {}
                        Ok(inputs::EnabledProbe::Unknown) => {
                            any_unknown = true;
                        }
                        Err(e) => {
                            diags.push(Diagnostic::error(e.code, e.msg, e.span));
                            return (None, None);
                        }
                    }
                }
                if found_outside_sample {
                    continue;
                }
                if any_unknown {
                    let reason = mc.input_plans[idx]
                        .truncation_reason
                        .as_deref()
                        .unwrap_or("action inputs were sampled");
                    if strict_reachability {
                        diags.push(
                            Diagnostic::error(
                                "E0539",
                                format!(
                                    "reachability of action `{}` in machine `{}` is unknown: {reason}",
                                    act.name.name, mac.name.name
                                ),
                                act.name.span,
                            )
                            .label("indeterminate under sampled inputs")
                            .help("narrow the action's parameter domain so all inputs can be enumerated, or disable `verify { reachability false }`"),
                        );
                        failed = true;
                    } else {
                        diags.push(Diagnostic::warning(
                            "W0536",
                            format!(
                                "action `{}` in machine `{}` was never enabled in sampled inputs ({reason})",
                                act.name.name, mac.name.name
                            ),
                            act.name.span,
                        ));
                    }
                    continue;
                }
            }
            if strict_reachability {
                diags.push(
                    Diagnostic::error(
                        "E0536",
                        format!(
                            "action `{}` in machine `{}` is unreachable (never enabled within depth {max_depth})",
                            act.name.name, mac.name.name
                        ),
                        act.name.span,
                    )
                    .label("dead action")
                    .help("check its `require` precondition or increase `verify { depth ... }`"),
                );
                failed = true;
            } else {
                diags.push(Diagnostic::warning(
                    "W0536",
                    format!(
                        "action `{}` in machine `{}` was never enabled within depth {max_depth}",
                        act.name.name, mac.name.name
                    ),
                    act.name.span,
                ));
            }
        }
        if failed {
            return (None, None);
        }
    }

    let exhaustive = inputs_complete && !ex.truncated;
    let bounds = {
        let mut b = Vec::new();
        if ex.truncated {
            b.push(if ex.states.len() >= max_states {
                format!("{max_states} states")
            } else {
                format!("depth {max_depth}")
            });
        }
        if !inputs_complete {
            b.push("sampled action inputs".into());
        }
        b
    };

    // 5. `reachable` goals: some explored state satisfies each one.
    let mut reachable_witnesses = Vec::new();
    let mut goal_capture: Option<crate::verify::TraceCapture> = None;
    for goal in &mac.reachables {
        let mut hit = None;
        for (sid, st) in ex.states.iter().enumerate() {
            match mc.eval_pred_in(&goal.expr, st) {
                Ok(true) => {
                    hit = Some(sid);
                    break;
                }
                Ok(false) => {}
                Err(e) => {
                    diags.push(Diagnostic::error("E0541", e, goal.expr.span()));
                    return (None, None);
                }
            }
        }
        match hit {
            Some(sid) => {
                reachable_witnesses.push(ReachWitness {
                    name: goal.name.name.clone(),
                    steps: ex.depths[sid],
                });
                if requested_goal == Some(goal.name.name.as_str()) {
                    let mut opts = base_trace_opts.clone();
                    opts.shortest = Some(exhaustive);
                    opts.bounds = bounds.clone();
                    goal_capture = Some(
                        match record::build_bfs_trace_record(
                            &mc,
                            &ex,
                            sid,
                            None,
                            req_id.clone(),
                            opts,
                            record::TraceOutcome::GoalReached {
                                goal: goal.name.name.clone(),
                            },
                        ) {
                            Ok(rec) => crate::verify::TraceCapture::Captured(Box::new(rec)),
                            Err(why) => crate::verify::TraceCapture::Unavailable(why),
                        },
                    );
                }
            }
            None if exhaustive && strict_reachability => {
                if requested_goal == Some(goal.name.name.as_str()) {
                    goal_capture = Some(crate::verify::TraceCapture::Unavailable(format!(
                        "reachability goal `{}` of machine `{}` is unreachable in the full state space",
                        goal.name.name, mac.name.name
                    )));
                }
                diags.push(
                    Diagnostic::error(
                        "E0541",
                        format!(
                            "reachability goal `{}` of machine `{}` is impossible: no reachable state satisfies it",
                            goal.name.name, mac.name.name
                        ),
                        goal.expr.span(),
                    )
                    .label("false in all reachable states")
                    .note(format!(
                        "searched the full state space ({} states)",
                        ex.states.len()
                    )),
                );
                return (None, goal_capture);
            }
            None => {
                if requested_goal == Some(goal.name.name.as_str()) {
                    let status = if exhaustive {
                        "unreachable"
                    } else {
                        "not_found_within_bounds"
                    };
                    goal_capture = Some(crate::verify::TraceCapture::Unavailable(format!(
                        "reachability goal `{}` of machine `{}` was not reached ({status}: {})",
                        goal.name.name,
                        mac.name.name,
                        if bounds.is_empty() {
                            "full state space".to_string()
                        } else {
                            bounds.join(", ")
                        }
                    )));
                }
                diags.push(Diagnostic::warning(
                    "W0541",
                    format!(
                        "reachability goal `{}` of machine `{}` was not reached within the search bound",
                        goal.name.name, mac.name.name
                    ),
                    goal.expr.span(),
                ));
            }
        }
    }

    if let Some(wanted_goal) = requested_goal {
        if goal_capture.is_none() {
            goal_capture = Some(crate::verify::TraceCapture::Unavailable(format!(
                "machine `{}` has no `reachable` goal named `{wanted_goal}`",
                mac.name.name
            )));
        }
    }

    // 6. Liveness properties on the explored graph.
    let mut liveness_proved = Vec::new();
    for prop in mac.properties.iter().filter(|p| p.formula.is_liveness()) {
        if !mc.check_liveness(prop, &ex, diags) {
            return (None, goal_capture);
        }
        liveness_proved.push(prop.name.name.clone());
    }

    // 6b. Discrete-Time Markov Chain analysis & quantitative `expect` checks.
    // Only an exhaustive graph is a Markov chain of the model: a truncated
    // search or sampled inputs drop transitions, and the probability they
    // carry would silently land on the states that remain.
    let mut markov_withheld = None;
    let markov = if !markov::has_markov_model(mac) {
        None
    } else if !exhaustive {
        let why = format!("the explored graph is incomplete: {}", bounds.join(", "));
        let open = ex.complete.iter().filter(|c| !**c).count();
        let note = format!(
            "{open} explored state{} had transitions that were not recorded; a missing transition's probability and cost would be redistributed over the rest",
            crate::style::plural(open)
        );
        let help = "raise `--depth` / `--max-states` (or `verify { depth ... }`) until the search is exhaustive, or narrow sampled input domains";
        if mac.expects.is_empty() {
            diags.push(
                Diagnostic::warning(
                    "W0544",
                    format!(
                        "Markov analysis of machine `{}` skipped: {why}",
                        mac.name.name
                    ),
                    mac.name.span,
                )
                .note(note)
                .help(help),
            );
            markov_withheld = Some(why);
            None
        } else {
            for ex_decl in &mac.expects {
                diags.push(
                    Diagnostic::error(
                        "E0544",
                        format!(
                            "cannot decide `expect {}` in machine `{}`: {why}",
                            crate::syntax::pretty::quant_expect(ex_decl),
                            mac.name.name
                        ),
                        ex_decl.span,
                    )
                    .label("indeterminate")
                    .note(note.clone())
                    .help(help),
                );
            }
            return (None, goal_capture);
        }
    } else {
        let Some(m) = markov::analyze_markov(
            mac,
            &ex.states,
            &ex.adj,
            &ex.terminal,
            overrides.markov_work.unwrap_or(markov::DEFAULT_WORK_BUDGET),
            |e, st| mc.eval_pred_in(e, st),
            diags,
        ) else {
            return (None, goal_capture);
        };
        Some(Box::new(m))
    };

    // 6c. Named `scenario` regression tests (never affect exploration inputs or exhaustiveness).
    let Some(scenarios_passed) = scenario::verify_machine_scenarios(&mc, &init_state, diags) else {
        return (None, goal_capture);
    };

    // 7. Mermaid projection and (small) full state graph.
    let (diagram_initial, diagram_terminals, diagram_edges) =
        project_state_diagram(&fields, &ex.states, &ex.adj, &ex.terminal, mac);
    let mcr = &mc;
    let graph = (ex.states.len() <= MAX_DRAWN_STATES).then(|| {
        let fields = ex
            .states
            .iter()
            .map(|st| {
                let mut m: BTreeMap<String, String> = st
                    .iter()
                    .filter(|(k, _)| k.as_str() != THREADS_KEY)
                    .map(|(k, v)| (k.clone(), v.display()))
                    .collect();
                let ts = threads_of(st);
                if !ts.is_empty() {
                    let tstr = ts.iter().map(fmt_thread).collect::<Vec<_>>().join(", ");
                    m.insert("‖ threads".into(), tstr);
                }
                m
            })
            .collect();
        Box::new(StateGraph {
            states: ex.states.iter().map(fmt_state).collect(),
            fields,
            depths: ex.depths.clone(),
            terminal: ex.terminal.iter().copied().collect(),
            edges: ex
                .adj
                .iter()
                .enumerate()
                .flat_map(|(from, out)| {
                    out.iter().map(move |e| {
                        (
                            from,
                            e.to,
                            mcr.edge_label(e.act, &e.args, &e.choices, e.kind),
                        )
                    })
                })
                .collect(),
        })
    });

    // 8. Conformance traces, from the sequential view of the machine.
    let traces = if mac.bind.is_none() {
        Vec::new()
    } else if concurrent {
        let mut ignored = Vec::new();
        let sequential = Limits {
            deadlocks: false,
            blocked: false,
            ..limits
        };
        match mc.explore(&globals_init, Mode::Atomic, sequential, &mut ignored, None) {
            Some(seq) => synthesize_traces(mac, &seq),
            None => Vec::new(),
        }
    } else {
        synthesize_traces(mac, &ex)
    };

    let final_capture = if goal_capture.is_some() {
        goal_capture
    } else if capture_requested {
        Some(crate::verify::TraceCapture::Unavailable(format!(
            "machine `{}` passed verification with no safety counterexample; pass `--goal NAME` to extract a `reachable` witness",
            mac.name.name
        )))
    } else {
        None
    };

    (
        Some(VerifiedMachine {
            name: mac.name.name.clone(),
            doc: mac.doc.as_ref().map(|d| d.value.clone()),
            req_id,
            state_fields: fields,
            init_state: globals_init,
            reachable_states: ex.states.len(),
            transitions_explored: ex.transitions,
            max_depth_reached: ex.max_depth_reached,
            invariants_proved: mac
                .invariants
                .iter()
                .map(|i| i.name.name.clone())
                .chain(
                    mac.properties
                        .iter()
                        .filter(|p| !p.formula.is_liveness())
                        .map(|p| p.name.name.clone()),
                )
                .collect(),
            transitions_proved: mac
                .transitions
                .iter()
                .map(|t| t.name.name.clone())
                .collect(),
            liveness_proved,
            reachable_witnesses,
            scenarios_passed,
            actions_reachable: mac
                .actions
                .iter()
                .enumerate()
                .filter(|(i, _)| ex.action_hits[*i] > 0)
                .map(|(_, a)| a.name.name.clone())
                .collect(),
            exhaustive,
            bounds,
            depth_limit: max_depth,
            state_limit: max_states,
            deadlocks_checked: check_deadlocks,
            threads_checked: check_blocked,
            threads: concurrent.then_some(mc.max_threads),
            crashes: mc.crashes && (concurrent || !mc.ephemeral_init.is_empty()),
            symmetry_reduced: mc.symmetry.is_active(),
            diagram_initial,
            diagram_terminals,
            diagram_edges,
            traces,
            markov,
            markov_withheld,
            graph,
            decl: Box::new(mac.clone()),
        }),
        final_capture,
    )
}

/// Convert a [`safety::SafetyFailure`] into a [`Diagnostic`], optionally attaching
/// a counterexample trace note.
pub(super) fn safety_failure_to_diag(
    sf: &safety::SafetyFailure,
    trace_note: Option<String>,
) -> Diagnostic {
    match sf {
        safety::SafetyFailure::Violated {
            code,
            message,
            span,
            label,
            help,
            ..
        } => {
            let mut d = Diagnostic::error(code, message.clone(), *span).label(label.clone());
            if let Some(note) = trace_note {
                d = d.note(note);
            }
            if let Some(h) = help {
                d = d.help(h.clone());
            }
            d
        }
        safety::SafetyFailure::EvalError {
            code,
            message,
            span,
            ..
        } => {
            let mut d = Diagnostic::error(code, message.clone(), *span);
            if let Some(note) = trace_note {
                d = d.note(note);
            }
            d
        }
    }
}

/// Invariants and plain `always <atom>` properties: predicates checked in every state.
fn safety_props(mac: &MachineDecl) -> Vec<(&str, &Expr, &'static str)> {
    let mut out: Vec<(&str, &Expr, &'static str)> = mac
        .invariants
        .iter()
        .map(|i| (i.name.name.as_str(), &i.expr, "invariant"))
        .collect();
    for p in &mac.properties {
        if let Some(e) = p.formula.as_safety_invariant() {
            out.push((p.name.name.as_str(), e, "property"));
        }
    }
    out
}

fn expr_uses_call(e: &Expr, target: &str) -> bool {
    match e {
        Expr::Call { func, args, .. } => {
            func.name == target || args.iter().any(|a| expr_uses_call(a, target))
        }
        Expr::Unary { expr, .. } | Expr::Field { base: expr, .. } => expr_uses_call(expr, target),
        Expr::Binary { lhs, rhs, .. }
        | Expr::Index {
            base: lhs,
            index: rhs,
            ..
        }
        | Expr::Range {
            lo: lhs, hi: rhs, ..
        } => expr_uses_call(lhs, target) || expr_uses_call(rhs, target),
        Expr::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            expr_uses_call(cond, target)
                || expr_uses_call(then_branch, target)
                || expr_uses_call(else_branch, target)
        }
        Expr::LetIn { value, body, .. } => {
            expr_uses_call(value, target) || expr_uses_call(body, target)
        }
        Expr::List(xs, _) | Expr::Set(xs, _) => xs.iter().any(|x| expr_uses_call(x, target)),
        Expr::Map(entries, _) => entries
            .iter()
            .any(|(k, v)| expr_uses_call(k, target) || expr_uses_call(v, target)),
        Expr::Record { fields, .. } => fields.iter().any(|(_, v)| expr_uses_call(v, target)),
        Expr::With { base, updates, .. } => {
            expr_uses_call(base, target) || updates.iter().any(|(_, v)| expr_uses_call(v, target))
        }
        Expr::Quantifier { bindings, body, .. } => {
            bindings.iter().any(|b| match &b.domain {
                QuantDomain::Expr(d) => expr_uses_call(d, target),
                QuantDomain::Type(_) => false,
            }) || expr_uses_call(body, target)
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            expr_uses_call(scrutinee, target)
                || arms.iter().any(|a| expr_uses_call(&a.body, target))
        }
        Expr::Int(..) | Expr::Bool(..) | Expr::Str(_) | Expr::Var(_) => false,
    }
}

/// Every expression of a machine, for collecting partition thresholds and checking symmetry.
fn machine_exprs(mac: &MachineDecl) -> Vec<&Expr> {
    let mut out: Vec<&Expr> = Vec::new();
    out.extend(mac.init.iter().map(|(_, e)| e));
    out.extend(mac.invariants.iter().map(|i| &i.expr));
    out.extend(mac.reachables.iter().map(|i| &i.expr));
    out.extend(mac.transitions.iter().map(|i| &i.expr));
    for p in &mac.properties {
        out.extend(p.formula.exprs());
    }
    for ex in &mac.expects {
        if let QuantMetric::Prob(e) = &ex.metric {
            out.push(e);
        }
    }
    out.extend(mac.terminal.iter());
    for act in &mac.actions {
        out.extend(act.require.iter());
        out.extend(act.ensure.iter());
        out.extend(act.locals.iter().map(|l| &l.init));
        for st in &act.steps {
            out.extend(st.choices.iter().map(|(_, e)| e));
            out.extend(st.await_.iter());
            out.extend(st.assigns.iter().map(|(_, e)| e));
        }
    }
    out
}

/// Evaluate an action-level expression.
///
/// Without `next` (`require`, `step` right-hand sides) bare field names refer
/// to the current state. With `next` (`ensure`) bare field names refer to the
/// post-state and `old.field` to the pre-state, as in Dafny, Eiffel and JML.
pub fn eval_action_expr(
    expr: &Expr,
    state: &BTreeMap<String, Val>,
    args: &[(String, Val)],
    next: Option<&BTreeMap<String, Val>>,
    model: &SemanticModel,
) -> Result<Val, String> {
    let mut vars = match next {
        Some(ns) => {
            let mut v = ns.clone();
            v.insert("old".into(), Val::Record(globals_of(state)));
            v
        }
        None => state.clone(),
    };
    for (k, v) in args {
        vars.insert(k.clone(), v.clone());
    }
    let ctx = EvalCtx::with_vars(model, vars);
    eval_expr(expr, &ctx).map_err(|e| e.message)
}

/// The state without its running threads.
fn globals_of(state: &StateMap) -> StateMap {
    let mut g = state.clone();
    g.remove(THREADS_KEY);
    g
}

fn threads_of(state: &StateMap) -> Vec<Val> {
    match state.get(THREADS_KEY) {
        Some(Val::List(ts)) => ts.clone(),
        _ => Vec::new(),
    }
}

/// The checker and replay must explore the same branches. Exceeding the
/// finite budget is an error, never a successful prefix of a range.
fn choice_values(collection: Val, used: usize) -> Result<Vec<Val>, String> {
    const MAX: usize = 4096;
    let limit = "choose exceeds 4096 combinations per step. Narrow the choice domain";
    let values = match collection {
        Val::List(xs) => xs,
        Val::Set(xs) => xs.into_iter().collect(),
        Val::Map(entries) => entries.into_keys().collect(),
        Val::Range { lo, hi } => {
            if hi as i128 - (lo as i128) + 1 > (MAX - used) as i128 {
                return Err(limit.into());
            }
            (lo..=hi).map(Val::Int).collect()
        }
        other => {
            return Err(format!(
                "choose expected a collection or range, got {}",
                other.display()
            ))
        }
    };
    if values.len() > MAX - used {
        return Err(limit.into());
    }
    Ok(values)
}

/// All post-states of firing `act` as one atomic step from `state`, running
/// every step of a multi-step action back to back (and branching on `choose`).
/// Empty when the action is not enabled (`require` or a later `await` is false,
/// or a `choose` domain is empty).
pub fn atomic_successors(
    act: &ActionDecl,
    state: &StateMap,
    args: &[(String, Val)],
    model: &SemanticModel,
) -> Result<Vec<StateMap>, String> {
    if let Some(req) = &act.require {
        if eval_action_expr(req, state, args, None, model)? != Val::Bool(true) {
            return Ok(Vec::new());
        }
    }
    let mut init_locals = BTreeMap::new();
    for l in &act.locals {
        let v = eval_action_expr(&l.init, state, args, None, model)?;
        init_locals.insert(l.name.name.clone(), v);
    }
    let mut states = vec![(state.clone(), init_locals)];
    for st in &act.steps {
        let mut next_states = Vec::new();
        for (cur, locals) in states {
            let mut base_vars = cur.clone();
            base_vars.extend(args.iter().cloned());
            base_vars.extend(locals.clone());
            let mut envs = vec![base_vars];
            for (cvar, cexpr) in &st.choices {
                let mut next_envs = Vec::new();
                for vars in envs {
                    let ctx = EvalCtx::with_vars(model, vars.clone());
                    let collection = eval_expr(cexpr, &ctx).map_err(|e| e.message)?;
                    let items = choice_values(collection, next_envs.len())?;
                    for item in items {
                        let mut v2 = vars.clone();
                        v2.insert(cvar.name.clone(), item);
                        next_envs.push(v2);
                    }
                }
                envs = next_envs;
                if envs.is_empty() {
                    break;
                }
            }
            for vars in envs {
                let ctx = EvalCtx::with_vars(model, vars);
                if let Some(aw) = &st.await_ {
                    if eval_expr(aw, &ctx).map_err(|e| e.message)? != Val::Bool(true) {
                        continue;
                    }
                }
                let mut writes = Vec::with_capacity(st.assigns.len());
                for (f, e) in &st.assigns {
                    writes.push((f.name.clone(), eval_expr(e, &ctx).map_err(|e| e.message)?));
                }
                let mut next = cur.clone();
                let mut next_locals = locals.clone();
                for (f, v) in writes {
                    match next_locals.get_mut(&f) {
                        Some(slot) => *slot = v,
                        None => {
                            next.insert(f, v);
                        }
                    }
                }
                next_states.push((next, next_locals));
            }
        }
        states = next_states;
        if states.is_empty() {
            break;
        }
    }
    Ok(states.into_iter().map(|(s, _)| s).collect())
}

fn path_to(sid: usize, parents: &[Option<Hop>]) -> Vec<Hop> {
    let mut chain = Vec::new();
    let mut cur = sid;
    while let Some((prev, ei)) = parents[cur] {
        chain.push((prev, ei));
        cur = prev;
    }
    chain.reverse();
    chain
}

/// `{ a: 1, b: true }`, followed by the running threads, if any:
/// `{ count: 1 } ‖ increment() at write [tmp: 0]`.
pub(crate) fn fmt_state(state: &StateMap) -> String {
    let inner = state
        .iter()
        .filter(|(k, _)| k.as_str() != THREADS_KEY)
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = format!("{{ {inner} }}");
    let threads = threads_of(state);
    if !threads.is_empty() {
        let mut shown: Vec<String> = Vec::new();
        let mut i = 0;
        while i < threads.len() {
            let same = threads[i..]
                .iter()
                .take_while(|t| **t == threads[i])
                .count();
            let one = fmt_thread(&threads[i]);
            shown.push(if same > 1 {
                format!("{same}× {one}")
            } else {
                one
            });
            i += same;
        }
        out.push_str(" ‖ ");
        out.push_str(&shown.join(", "));
    }
    out
}

fn fmt_thread(t: &Val) -> String {
    let Val::Record(r) = t else {
        return t.display();
    };
    let name = match r.get("action") {
        Some(Val::Str(s)) => s.clone(),
        _ => "?".into(),
    };
    let args = match r.get("args") {
        Some(Val::Record(a)) => a
            .iter()
            .map(|(k, v)| format!("{k}: {}", v.display()))
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    };
    let at = match r.get("at") {
        Some(Val::Str(s)) => s.clone(),
        _ => "?".into(),
    };
    let locals = match r.get("locals") {
        Some(Val::Record(l)) if !l.is_empty() => format!(
            " [{}]",
            l.iter()
                .map(|(k, v)| format!("{k}: {}", v.display()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => String::new(),
    };
    format!("{name}({args}) at {at}{locals}")
}

fn fmt_call(action: &str, args: &[(String, Val)]) -> String {
    let inner = args
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{action}({inner})")
}

fn project_state_diagram(
    state_fields: &[(String, Ty)],
    states: &[StateMap],
    adj: &[Vec<Edge>],
    terminal_sids: &BTreeSet<usize>,
    mac: &MachineDecl,
) -> (String, Vec<String>, Vec<DiagramEdge>) {
    // Project onto Enum + Bool control fields when there are > 10 concrete states,
    // otherwise label states concisely using all fields.
    let control_fields: Vec<&str> = state_fields
        .iter()
        .filter(|(_, ty)| matches!(ty.base(), Ty::Enum(_) | Ty::Bool))
        .map(|(n, _)| n.as_str())
        .collect();

    let label_of = |s: &StateMap| -> String {
        if states.len() > 10 && !control_fields.is_empty() {
            control_fields
                .iter()
                .filter_map(|k| {
                    let v = s.get(*k)?;
                    match v {
                        Val::Enum { variant, .. } => Some(variant.clone()),
                        Val::Bool(true) => Some((*k).to_string()),
                        Val::Bool(false) => None,
                        _ => Some(format!("{k}={}", v.display())),
                    }
                })
                .collect::<Vec<_>>()
                .join("_")
        } else {
            s.iter()
                .filter(|(k, _)| k.as_str() != THREADS_KEY)
                .map(|(k, v)| format!("{k}={}", v.display()))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };

    let norm = |s: String| if s.is_empty() { "Init".into() } else { s };
    let initial = norm(label_of(&states[0]));
    let mut terminals = BTreeSet::new();
    for &tsid in terminal_sids {
        terminals.insert(norm(label_of(&states[tsid])));
    }
    let mut edges = BTreeSet::new();
    for (sid, outs) in adj.iter().enumerate() {
        let from = norm(label_of(&states[sid]));
        for e in outs {
            if matches!(e.kind, EdgeKind::Crash(_)) {
                continue;
            }
            let to = norm(label_of(&states[e.to]));
            if from == to && !matches!(e.kind, EdgeKind::Atomic) {
                continue;
            }
            edges.insert(DiagramEdge {
                from: from.clone(),
                to,
                action: mac.actions[e.act].name.name.clone(),
            });
        }
    }
    (
        initial,
        terminals.into_iter().collect(),
        edges.into_iter().collect(),
    )
}

/// The assignment that produced `field` in a step of an action, or the action itself.
fn step_span(act: &ActionDecl, kind: EdgeKind, field: &str) -> Span {
    let steps: Vec<&StepBlock> = match kind {
        EdgeKind::Start => act.steps.first().into_iter().collect(),
        EdgeKind::Step(i) => act.steps.get(i).into_iter().collect(),
        _ => act.steps.iter().collect(),
    };
    steps
        .iter()
        .flat_map(|s| s.assigns.iter())
        .find(|(f, _)| f.name == field)
        .map(|(f, e)| f.span.to(e.span()))
        .unwrap_or(act.span)
}

fn subsample_keeping_edges(vals: &[Val], k: usize) -> Vec<Val> {
    if vals.len() <= k || k < 2 {
        return vals.to_vec();
    }
    let mut out = Vec::with_capacity(k);
    for i in 0..k {
        let idx = i * (vals.len() - 1) / (k - 1);
        if !out.contains(&vals[idx]) {
            out.push(vals[idx].clone());
        }
    }
    out
}

fn cartesian_args(domains: &[(String, Vec<Val>)], cap: usize) -> Vec<Vec<(String, Val)>> {
    let mut acc: Vec<Vec<(String, Val)>> = vec![Vec::new()];
    for (name, vals) in domains {
        let mut next = Vec::new();
        'outer: for prefix in &acc {
            for v in vals {
                let mut row = prefix.clone();
                row.push((name.clone(), v.clone()));
                next.push(row);
                if next.len() >= cap {
                    break 'outer;
                }
            }
        }
        acc = next;
    }
    acc
}

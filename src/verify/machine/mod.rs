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
mod live;
pub mod sim;
mod traces;

use crate::diag::{Diagnostic, Span};
use crate::sema::check::SemanticModel;
use crate::sema::eval::{
    collect_expr_ints, eval_expr, sample_type_domain, satisfies_type, EvalCtx, Val, ENABLED_KEY,
    THREADS_KEY,
};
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
    pub diagram_initial: String,
    pub diagram_terminals: Vec<String>,
    pub diagram_edges: Vec<DiagramEdge>,
    pub traces: Vec<ConformanceTrace>,
    /// Present when the machine declares Markov weights, costs, or quantitative `expect`s.
    pub markov: Option<Box<MarkovSummary>>,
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
        if let Some(m) = &self.markov {
            let note = m.short_note();
            if !note.is_empty() {
                out.push_str(&format!("; {note}"));
            }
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
    arg_tuples: Vec<Vec<ArgList>>,
    thresholds: BTreeSet<i64>,
    max_threads: usize,
    crashes: bool,
    uses_enabled: bool,
    symmetry: SymmetrySpec,
    act_index: HashMap<String, usize>,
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
    let mut fields: Vec<(String, Ty)> = Vec::new();
    for f in &mac.state {
        let ty = model.resolve_type_expr_pure(&f.ty)?;
        fields.push((f.name.name.clone(), ty));
    }
    let field_map: BTreeMap<String, Ty> = fields.iter().cloned().collect();
    let concurrent = mac.actions.iter().any(ActionDecl::is_multi_step);
    let cfg = mac.verify_cfg.as_ref();

    // 1. Evaluate `init` and check field types and invariants in state 0.
    let empty_ctx = EvalCtx::new(model);
    let mut init_state = BTreeMap::new();
    for (fname, fexpr) in &mac.init {
        match eval_expr(fexpr, &empty_ctx) {
            Ok(v) => {
                if let Some(fty) = field_map.get(&fname.name) {
                    if !satisfies_type(&v, fty, model).unwrap_or(false) {
                        diags.push(Diagnostic::error(
                            "E0530",
                            format!(
                                "`init` value `{}` for `{}` violates refinement type `{}`",
                                v.display(),
                                fname.name,
                                fty.display()
                            ),
                            fexpr.span(),
                        ));
                        return None;
                    }
                }
                init_state.insert(fname.name.clone(), v);
            }
            Err(e) => {
                diags.push(Diagnostic::error("E0530", e.message, e.span));
                return None;
            }
        }
    }
    let globals_init = init_state.clone();
    if concurrent {
        init_state.insert(THREADS_KEY.into(), Val::List(Vec::new()));
    }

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

    let mut inputs_complete = true;
    let mut arg_tuples: Vec<Vec<ArgList>> = Vec::with_capacity(mac.actions.len());
    for act in &mac.actions {
        let mut param_domains = Vec::new();
        for p in &act.params {
            let pty = model.resolve_type_expr_pure(&p.ty)?;
            let mut vals = match crate::sema::eval::checked_type_domain(&pty, model, &thresholds) {
                Ok(values) => values,
                Err(e) => {
                    diags.push(Diagnostic::error("E0530", e.message, e.span));
                    return None;
                }
            };
            inputs_complete &= crate::sema::eval::domain_is_complete(&pty, &vals, model);
            // Keep per-parameter branching tractable while preserving boundary extremes & midpoints.
            if vals.len() > 8 {
                inputs_complete = false;
                vals = subsample_keeping_edges(&vals, 8);
            }
            if vals.is_empty() {
                diags.push(Diagnostic::error(
                    "E0505",
                    format!(
                        "parameter `{}` of action `{}` has an empty domain",
                        p.name.name, act.name.name
                    ),
                    p.span,
                ));
                return None;
            }
            param_domains.push((p.name.name.clone(), vals));
        }
        let product = param_domains
            .iter()
            .fold(1usize, |acc, (_, v)| acc.saturating_mul(v.len()));
        inputs_complete &= product <= 64;
        arg_tuples.push(cartesian_args(&param_domains, 64));
    }

    let mc = Mc {
        mac,
        model,
        fields: fields.clone(),
        ephemeral_init,
        arg_tuples,
        thresholds,
        max_threads: overrides
            .threads
            .or_else(|| cfg.and_then(|c| c.threads.map(|(n, _)| n)))
            .unwrap_or(2),
        crashes: overrides
            .crashes
            .or_else(|| cfg.and_then(|c| c.crashes.map(|(b, _)| b)))
            .unwrap_or(false),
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

    for (name, expr, kind) in safety_props(mac) {
        match mc.eval_pred_in(expr, &init_state) {
            Ok(true) => {}
            Ok(false) => {
                diags.push(
                    Diagnostic::error(
                        "E0531",
                        format!(
                            "{kind} `{name}` is violated in `init` state of machine `{}`",
                            mac.name.name
                        ),
                        expr.span(),
                    )
                    .label("false in the initial state")
                    .note(format!("state 0 (init): {}", fmt_state(&init_state))),
                );
                return None;
            }
            Err(e) => {
                diags.push(Diagnostic::error("E0531", e, expr.span()));
                return None;
            }
        }
    }
    let max_depth = overrides
        .depth
        .or_else(|| cfg.and_then(|c| c.depth.map(|(d, _)| d)))
        .unwrap_or(10);
    let max_states = overrides
        .max_states
        .or_else(|| cfg.and_then(|c| c.max_states.map(|(m, _)| m)))
        .unwrap_or(5_000);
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
    let ex = mc.explore(&init_state, Mode::Interleaved, limits, diags)?;

    // 4. Action reachability (vacuity).
    if check_reachability {
        let mut failed = false;
        for (idx, &hits) in ex.action_hits.iter().enumerate() {
            if hits > 0 {
                continue;
            }
            let act = &mac.actions[idx];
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
            return None;
        }
    }

    let exhaustive = inputs_complete && !ex.truncated;

    // 5. `reachable` goals: some explored state satisfies each one.
    let mut reachable_witnesses = Vec::new();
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
                    return None;
                }
            }
        }
        match hit {
            Some(sid) => {
                reachable_witnesses.push(ReachWitness {
                    name: goal.name.name.clone(),
                    steps: ex.depths[sid],
                });
            }
            None if exhaustive && strict_reachability => {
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
                return None;
            }
            None => {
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

    // 6. Liveness properties on the explored graph.
    let mut liveness_proved = Vec::new();
    for prop in mac.properties.iter().filter(|p| p.formula.is_liveness()) {
        if !mc.check_liveness(prop, &ex, diags) {
            return None;
        }
        liveness_proved.push(prop.name.name.clone());
    }

    // 6b. Exact Discrete-Time Markov Chain analysis & quantitative `expect` checks.
    let markov = if markov::has_markov_model(mac) {
        Some(Box::new(markov::analyze_markov(
            mac,
            &ex.states,
            &ex.adj,
            &ex.terminal,
            |e, st| mc.eval_pred_in(e, st),
            diags,
        )?))
    } else {
        None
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
        match mc.explore(&globals_init, Mode::Atomic, sequential, &mut ignored) {
            Some(seq) => synthesize_traces(mac, &seq),
            None => Vec::new(),
        }
    } else {
        synthesize_traces(mac, &ex)
    };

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
        actions_reachable: mac
            .actions
            .iter()
            .enumerate()
            .filter(|(i, _)| ex.action_hits[*i] > 0)
            .map(|(_, a)| a.name.name.clone())
            .collect(),
        exhaustive,
        bounds: {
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
        },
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
        graph,
        decl: Box::new(mac.clone()),
    })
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

fn eval_pred(expr: &Expr, state: &StateMap, model: &SemanticModel) -> Result<bool, String> {
    let ctx = EvalCtx::with_vars(model, state.clone());
    match eval_expr(expr, &ctx) {
        Ok(Val::Bool(b)) => Ok(b),
        Ok(other) => Err(format!("expected `Bool`, got `{}`", other.display())),
        Err(e) => Err(e.message),
    }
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

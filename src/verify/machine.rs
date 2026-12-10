//! Explicit-state + partitioned-input Breadth-First Search (BFS) Bounded Model
//! Checker and stateful conformance trace synthesizer for `machine` specs.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use serde::Serialize;

use crate::diag::Diagnostic;
use crate::sema::check::SemanticModel;
use crate::sema::eval::{
    collect_expr_ints, eval_expr, sample_type_domain, satisfies_type, EvalCtx, Val,
};
use crate::sema::types::Ty;
use crate::syntax::ast::*;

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
    pub actions_reachable: Vec<String>,
    pub deadlocks_checked: bool,
    /// The whole state space was explored with every action input enumerated,
    /// so the properties are proved rather than checked up to a bound.
    pub exhaustive: bool,
    /// Why the search is bounded, when it is (`depth 10`, `sampled inputs`).
    pub bounds: Vec<String>,
    pub diagram_initial: String,
    pub diagram_terminals: Vec<String>,
    pub diagram_edges: Vec<DiagramEdge>,
    pub traces: Vec<ConformanceTrace>,
    #[serde(skip)]
    pub decl: MachineDecl,
}

impl VerifiedMachine {
    /// One-line, honest summary: "proved" only when the search was exhaustive.
    pub fn verdict(&self) -> String {
        let invs = self.invariants_proved.len();
        let mut out = format!(
            "{} states, {} transitions",
            self.reachable_states, self.transitions_explored
        );
        let props = match (invs, self.deadlocks_checked) {
            (0, false) => None,
            (0, true) => Some("deadlock freedom".to_string()),
            (n, d) => Some(format!(
                "{n} invariant{}{}",
                if n == 1 { "" } else { "s" },
                if d { " + deadlock freedom" } else { "" }
            )),
        };
        match (props, self.exhaustive) {
            (Some(p), true) => out.push_str(&format!(", {p} proved over the full state space")),
            (Some(p), false) => out.push_str(&format!(
                ", {p} checked (bounded: {})",
                self.bounds.join(", ")
            )),
            (None, true) => out.push_str(", full state space explored"),
            (None, false) => {
                out.push_str(&format!(" explored (bounded: {})", self.bounds.join(", ")))
            }
        }
        out
    }
}

type StateMap = BTreeMap<String, Val>;
type ArgList = Vec<(String, Val)>;
type FireSample = (usize, ArgList, StateMap);
type GraphEdge = (usize, ArgList, usize);
type DisabledCall = (usize, ArgList);

struct StepErr {
    code: &'static str,
    msg: String,
    span: crate::diag::Span,
}

struct ParentLink {
    prev: usize,
    action: String,
    args: ArgList,
}

pub fn verify_machine(
    req_id: Option<String>,
    mac: &MachineDecl,
    model: &SemanticModel,
    strict_reachability: bool,
    diags: &mut Vec<Diagnostic>,
) -> Option<VerifiedMachine> {
    let mut state_fields: Vec<(String, Ty)> = Vec::new();
    let mut field_map: BTreeMap<String, Ty> = BTreeMap::new();
    for f in &mac.state {
        let ty = model.resolve_type_expr_pure(&f.ty)?;
        state_fields.push((f.name.name.clone(), ty.clone()));
        field_map.insert(f.name.name.clone(), ty);
    }

    // 1. Evaluate `init` state and verify field refinements + invariants at state 0.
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

    for inv in &mac.invariants {
        match eval_state_pred(&inv.expr, &init_state, model) {
            Ok(true) => {}
            Ok(false) => {
                diags.push(
                    Diagnostic::error(
                        "E0531",
                        format!(
                            "invariant `{}` is violated in `init` state of machine `{}`",
                            inv.name.name, mac.name.name
                        ),
                        inv.expr.span(),
                    )
                    .label("false in the initial state")
                    .note(format!("state 0 (init): {}", fmt_state(&init_state))),
                );
                return None;
            }
            Err(e) => {
                diags.push(Diagnostic::error("E0531", e, inv.expr.span()));
                return None;
            }
        }
    }

    // 2. Collect integer thresholds across machine expressions to partition action input domains.
    let mut thresholds = BTreeSet::new();
    for inv in &mac.invariants {
        collect_expr_ints(&inv.expr, &mut thresholds);
    }
    if let Some(term) = &mac.terminal {
        collect_expr_ints(term, &mut thresholds);
    }
    for act in &mac.actions {
        if let Some(r) = &act.require {
            collect_expr_ints(r, &mut thresholds);
        }
        if let Some(steps) = &act.step {
            for (_, e) in steps {
                collect_expr_ints(e, &mut thresholds);
            }
        }
        if let Some(e) = &act.ensure {
            collect_expr_ints(e, &mut thresholds);
        }
    }

    let mut inputs_complete = true;
    let mut action_arg_tuples: Vec<Vec<Vec<(String, Val)>>> = Vec::with_capacity(mac.actions.len());
    for act in &mac.actions {
        let mut param_domains = Vec::new();
        for p in &act.params {
            let pty = model.resolve_type_expr_pure(&p.ty)?;
            let mut vals = sample_type_domain(&pty, model, &thresholds);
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
        action_arg_tuples.push(cartesian_args(&param_domains, 64));
    }

    let max_depth = mac
        .verify_cfg
        .as_ref()
        .and_then(|c| c.depth.map(|(d, _)| d))
        .unwrap_or(10);
    let max_states = mac
        .verify_cfg
        .as_ref()
        .and_then(|c| c.max_states.map(|(m, _)| m))
        .unwrap_or(5_000);
    let check_deadlocks = mac
        .verify_cfg
        .as_ref()
        .and_then(|c| c.deadlocks.map(|(b, _)| b))
        .unwrap_or(mac.terminal.is_some());
    let check_reachability = mac
        .verify_cfg
        .as_ref()
        .and_then(|c| c.reachability.map(|(b, _)| b))
        .unwrap_or(true);

    // 3. Breadth-first search over reachable states, so every trace is shortest.
    let mut states: Vec<BTreeMap<String, Val>> = vec![init_state.clone()];
    let mut depths: Vec<usize> = vec![0];
    let mut parents: Vec<Option<ParentLink>> = vec![None];
    let mut visited: HashMap<BTreeMap<String, Val>, usize> = HashMap::new();
    visited.insert(init_state.clone(), 0);

    let mut queue: VecDeque<usize> = VecDeque::new();
    queue.push_back(0);

    let mut transitions_explored = 0usize;
    let mut truncated = false;
    let mut max_depth_reached = 0usize;
    let mut action_hits = vec![0usize; mac.actions.len()];
    let mut first_fire_edge: Vec<Option<FireSample>> = vec![None; mac.actions.len()];
    let mut adj: Vec<Vec<GraphEdge>> = vec![Vec::new()];
    let mut disabled_samples: Vec<Vec<DisabledCall>> = vec![Vec::new()];
    let mut terminal_sids: BTreeSet<usize> = BTreeSet::new();

    while let Some(sid) = queue.pop_front() {
        let cur_state = states[sid].clone();
        let cur_depth = depths[sid];
        max_depth_reached = max_depth_reached.max(cur_depth);

        let is_terminal = match &mac.terminal {
            Some(texpr) => eval_state_pred(texpr, &cur_state, model).unwrap_or(false),
            None => false,
        };
        if is_terminal {
            terminal_sids.insert(sid);
        }

        let mut any_enabled = false;

        for (act_idx, act) in mac.actions.iter().enumerate() {
            for args in &action_arg_tuples[act_idx] {
                let guard_ok = match &act.require {
                    Some(req) => match eval_action_expr(req, &cur_state, args, None, model) {
                        Ok(Val::Bool(b)) => b,
                        Ok(_) => false,
                        Err(msg) => {
                            diags.push(
                                Diagnostic::error("E0530", msg, req.span())
                                    .note(reconstruct_trace(sid, &states, &parents, None)),
                            );
                            return None;
                        }
                    },
                    None => true,
                };

                if !guard_ok {
                    if disabled_samples[sid].len() < 6 {
                        disabled_samples[sid].push((act_idx, args.clone()));
                    }
                    continue;
                }

                any_enabled = true;
                action_hits[act_idx] += 1;
                transitions_explored += 1;

                let next_candidates = match compute_next_states(
                    act,
                    &cur_state,
                    args,
                    &state_fields,
                    &thresholds,
                    model,
                ) {
                    Ok(ns) => ns,
                    Err(StepErr {
                        code,
                        msg,
                        span: sp,
                    }) => {
                        diags.push(Diagnostic::error(code, msg, sp).note(reconstruct_trace(
                            sid,
                            &states,
                            &parents,
                            Some((&act.name.name, args)),
                        )));
                        return None;
                    }
                };

                for next_state in next_candidates {
                    // Verify state field refinements on `next_state`
                    for (fname, fty) in &state_fields {
                        if let Some(fv) = next_state.get(fname) {
                            if !satisfies_type(fv, fty, model).unwrap_or(false) {
                                diags.push(
                                    Diagnostic::error(
                                        "E0532",
                                        format!(
                                            "action `{}` produced `{fname} = {}`, violating refinement type `{}`",
                                            act.name.name,
                                            fv.display(),
                                            fty.display()
                                        ),
                                        step_span(act, fname),
                                    )
                                    .label(format!("can leave `{fname}` outside `{}`", fty.display()))
                                    .note(reconstruct_trace_with_broken(
                                        sid,
                                        &states,
                                        &parents,
                                        &act.name.name,
                                        args,
                                        &next_state,
                                    )),
                                );
                                return None;
                            }
                        }
                    }

                    // Verify `ensure` postcondition
                    if let Some(ens) = &act.ensure {
                        match eval_action_expr(ens, &cur_state, args, Some(&next_state), model) {
                            Ok(Val::Bool(true)) => {}
                            Ok(Val::Bool(false)) => {
                                diags.push(
                                    Diagnostic::error(
                                        "E0533",
                                        format!(
                                            "action `{}` violated its `ensure` postcondition",
                                            act.name.name
                                        ),
                                        ens.span(),
                                    )
                                    .label("postcondition falsified")
                                    .note(
                                        reconstruct_trace_with_broken(
                                            sid,
                                            &states,
                                            &parents,
                                            &act.name.name,
                                            args,
                                            &next_state,
                                        ),
                                    ),
                                );
                                return None;
                            }
                            Ok(_) => {}
                            Err(msg) => {
                                diags.push(Diagnostic::error("E0533", msg, ens.span()));
                                return None;
                            }
                        }
                    }

                    // Verify EVERY `invariant` on `next_state`
                    for inv in &mac.invariants {
                        match eval_state_pred(&inv.expr, &next_state, model) {
                            Ok(true) => {}
                            Ok(false) => {
                                let steps_taken = cur_depth + 1;
                                diags.push(
                                    Diagnostic::error(
                                        "E0534",
                                        format!(
                                            "invariant `{}` violated in machine `{}` after {steps_taken} step(s)",
                                            inv.name.name, mac.name.name
                                        ),
                                        inv.expr.span(),
                                    )
                                    .label("false in the last state below")
                                    .note(reconstruct_trace_with_broken(
                                        sid,
                                        &states,
                                        &parents,
                                        &act.name.name,
                                        args,
                                        &next_state,
                                    ))
                                    .help(format!(
                                        "strengthen `{}`'s `require` guard or fix its `step` transition",
                                        act.name.name
                                    )),
                                );
                                return None;
                            }
                            Err(msg) => {
                                diags.push(Diagnostic::error("E0534", msg, inv.expr.span()));
                                return None;
                            }
                        }
                    }

                    if first_fire_edge[act_idx].is_none() {
                        first_fire_edge[act_idx] = Some((sid, args.clone(), next_state.clone()));
                    }

                    let next_sid = if let Some(&existing) = visited.get(&next_state) {
                        existing
                    } else if cur_depth < max_depth && states.len() < max_states {
                        let new_id = states.len();
                        states.push(next_state.clone());
                        depths.push(cur_depth + 1);
                        parents.push(Some(ParentLink {
                            prev: sid,
                            action: act.name.name.clone(),
                            args: args.clone(),
                        }));
                        adj.push(Vec::new());
                        disabled_samples.push(Vec::new());
                        visited.insert(next_state, new_id);
                        queue.push_back(new_id);
                        new_id
                    } else {
                        truncated = true;
                        continue;
                    };

                    adj[sid].push((act_idx, args.clone(), next_sid));
                }
            }
        }

        if check_deadlocks && !is_terminal && !any_enabled {
            diags.push(
                Diagnostic::error(
                    "E0535",
                    format!(
                        "deadlock in non-terminal state of machine `{}` after {} step(s)",
                        mac.name.name, cur_depth
                    ),
                    mac.name.span,
                )
                .label("no action enabled in reachable non-terminal state")
                .note(reconstruct_trace(sid, &states, &parents, None))
                .help("mark legitimate end states with `terminal { ... }` or relax an action's `require` guard"),
            );
            return None;
        }
    }

    // 4. Action Reachability / Vacuity check
    if check_reachability {
        let mut unreachable_failed = false;
        for (idx, &hits) in action_hits.iter().enumerate() {
            if hits == 0 {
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
                    unreachable_failed = true;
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
        }
        if unreachable_failed {
            return None;
        }
    }

    // 5. Build clean Mermaid State Diagram projection from the verified state graph!
    let (diagram_initial, diagram_terminals, diagram_edges) =
        project_state_diagram(&state_fields, &states, &adj, &terminal_sids, mac);

    // 6. Synthesize high-coverage Conformance Trace Suite (valid + adversarial steps)!
    let traces = synthesize_traces(
        mac,
        &states,
        &parents,
        &adj,
        &disabled_samples,
        &first_fire_edge,
    );

    Some(VerifiedMachine {
        name: mac.name.name.clone(),
        doc: mac.doc.as_ref().map(|d| d.value.clone()),
        req_id,
        state_fields,
        init_state,
        reachable_states: states.len(),
        transitions_explored,
        max_depth_reached,
        invariants_proved: mac.invariants.iter().map(|i| i.name.name.clone()).collect(),
        actions_reachable: mac
            .actions
            .iter()
            .enumerate()
            .filter(|(i, _)| action_hits[*i] > 0)
            .map(|(_, a)| a.name.name.clone())
            .collect(),
        exhaustive: inputs_complete && !truncated,
        bounds: {
            let mut b = Vec::new();
            if truncated {
                b.push(if states.len() >= max_states {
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
        diagram_initial,
        diagram_terminals,
        diagram_edges,
        traces,
        decl: mac.clone(),
    })
}

fn eval_state_pred(
    expr: &Expr,
    state: &BTreeMap<String, Val>,
    model: &SemanticModel,
) -> Result<bool, String> {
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
            v.insert("old".into(), Val::Record(state.clone()));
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

fn compute_next_states(
    act: &ActionDecl,
    cur_state: &StateMap,
    args: &[(String, Val)],
    state_fields: &[(String, Ty)],
    thresholds: &BTreeSet<i64>,
    model: &SemanticModel,
) -> Result<Vec<StateMap>, StepErr> {
    if let Some(steps) = &act.step {
        let mut next = cur_state.clone();
        for (fname, fexpr) in steps {
            let v = eval_action_expr(fexpr, cur_state, args, None, model).map_err(|m| StepErr {
                code: "E0532",
                msg: m,
                span: fexpr.span(),
            })?;
            next.insert(fname.name.clone(), v);
        }
        return Ok(vec![next]);
    }

    // Pure relational `ensure`: enumerate finite state domain when small.
    let Some(ens) = &act.ensure else {
        return Ok(vec![cur_state.clone()]);
    };
    let mut field_domains = Vec::new();
    let mut product_est = 1usize;
    for (fname, fty) in state_fields {
        let vals = sample_type_domain(fty, model, thresholds);
        product_est = product_est.saturating_mul(vals.len().max(1));
        if product_est > 1_024 {
            return Err(StepErr {
                code: "E0537",
                msg: format!(
                    "relational action `{}` without `step {{ ... }}` has state domain > 1024 ({product_est}); add a `step {{ ... }}` block",
                    act.name.name
                ),
                span: act.span,
            });
        }
        field_domains.push((fname.clone(), vals));
    }

    let candidates = cartesian_args(&field_domains, 1_024);
    let mut valid = Vec::new();
    for cand in candidates {
        let map: StateMap = cand.into_iter().collect();
        if matches!(
            eval_action_expr(ens, cur_state, args, Some(&map), model),
            Ok(Val::Bool(true))
        ) {
            valid.push(map);
        }
    }
    if valid.is_empty() {
        return Err(StepErr {
            code: "E0533",
            msg: format!(
                "relational action `{}` has an unsatisfiable `ensure` postcondition from reachable state {}",
                act.name.name,
                fmt_state(cur_state)
            ),
            span: ens.span(),
        });
    }
    Ok(valid)
}

fn fmt_state(state: &BTreeMap<String, Val>) -> String {
    let inner = state
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{ {inner} }}")
}

fn fmt_call(action: &str, args: &[(String, Val)]) -> String {
    let inner = args
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{action}({inner})")
}

fn path_to(sid: usize, parents: &[Option<ParentLink>]) -> Vec<(usize, Option<&ParentLink>)> {
    let mut chain = Vec::new();
    let mut cur = sid;
    while let Some(link) = &parents[cur] {
        chain.push((cur, Some(link)));
        cur = link.prev;
    }
    chain.push((0, None));
    chain.reverse();
    chain
}

fn reconstruct_trace(
    sid: usize,
    states: &[BTreeMap<String, Val>],
    parents: &[Option<ParentLink>],
    failing_call: Option<(&str, &[(String, Val)])>,
) -> String {
    let chain = path_to(sid, parents);
    let mut out = format!(
        "counterexample trace (shortest path, {} transition(s)):\n",
        chain.len().saturating_sub(1) + usize::from(failing_call.is_some())
    );
    for (step_no, (s_idx, link)) in chain.into_iter().enumerate() {
        if let Some(l) = link {
            out.push_str(&format!(
                "  step  {step_no}:          {}\n  state {step_no}:          {}\n",
                fmt_call(&l.action, &l.args),
                fmt_state(&states[s_idx])
            ));
        } else {
            out.push_str(&format!("  state 0 (init):   {}\n", fmt_state(&states[0])));
        }
    }
    if let Some((act, args)) = failing_call {
        out.push_str(&format!("  failing step:     {}", fmt_call(act, args)));
    }
    out.trim_end().to_string()
}

fn reconstruct_trace_with_broken(
    sid: usize,
    states: &[BTreeMap<String, Val>],
    parents: &[Option<ParentLink>],
    act: &str,
    args: &[(String, Val)],
    broken: &BTreeMap<String, Val>,
) -> String {
    let chain = path_to(sid, parents);
    let total_steps = chain.len();
    let mut out = format!("counterexample trace (shortest path, {total_steps} transition(s)):\n");
    for (step_no, (s_idx, link)) in chain.into_iter().enumerate() {
        if let Some(l) = link {
            out.push_str(&format!(
                "  step  {step_no}:          {}\n  state {step_no}:          {}\n",
                fmt_call(&l.action, &l.args),
                fmt_state(&states[s_idx])
            ));
        } else {
            out.push_str(&format!("  state 0 (init):   {}\n", fmt_state(&states[0])));
        }
    }
    out.push_str(&format!(
        "  step  {total_steps}:          {}\n  state {total_steps} (broken): {}",
        fmt_call(act, args),
        fmt_state(broken)
    ));
    out
}

fn project_state_diagram(
    state_fields: &[(String, Ty)],
    states: &[StateMap],
    adj: &[Vec<GraphEdge>],
    terminal_sids: &BTreeSet<usize>,
    mac: &MachineDecl,
) -> (String, Vec<String>, Vec<DiagramEdge>) {
    // Project onto Enum + Bool control fields when there are > 12 concrete states,
    // otherwise label states concisely using all fields.
    let control_fields: Vec<&str> = state_fields
        .iter()
        .filter(|(_, ty)| matches!(ty.base(), Ty::Enum(_) | Ty::Bool))
        .map(|(n, _)| n.as_str())
        .collect();

    let label_of = |s: &BTreeMap<String, Val>| -> String {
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
        for (act_idx, _, next_sid) in outs {
            let to = norm(label_of(&states[*next_sid]));
            edges.insert(DiagramEdge {
                from: from.clone(),
                to,
                action: mac.actions[*act_idx].name.name.clone(),
            });
        }
    }
    (
        initial,
        terminals.into_iter().collect(),
        edges.into_iter().collect(),
    )
}

/// The assignment that produced `field` in an action, or the action itself.
fn step_span(act: &ActionDecl, field: &str) -> crate::diag::Span {
    act.step
        .iter()
        .flatten()
        .find(|(f, _)| f.name == field)
        .map(|(f, e)| f.span.to(e.span()))
        .unwrap_or(act.span)
}

/// Upper bound on synthesized transition-coverage traces per machine.
const MAX_EDGE_TRACES: usize = 128;

fn synthesize_traces(
    mac: &MachineDecl,
    states: &[StateMap],
    parents: &[Option<ParentLink>],
    adj: &[Vec<GraphEdge>],
    disabled_samples: &[Vec<DisabledCall>],
    first_fire_edge: &[Option<FireSample>],
) -> Vec<ConformanceTrace> {
    let mut traces = Vec::new();
    let is_deterministic = mac.actions.iter().all(|a| a.step.is_some());

    // 1. Shortest-path action coverage traces (+ 1 adversarial disabled check at end if available!)
    for (act_idx, fire) in first_fire_edge.iter().enumerate() {
        let Some((from_sid, args, post_state)) = fire else {
            continue;
        };
        let chain = path_to(*from_sid, parents);
        let mut steps = Vec::new();
        for (s_idx, link) in chain {
            if let Some(l) = link {
                steps.push(TraceStep {
                    action: l.action.clone(),
                    args: l.args.clone(),
                    expect_ok: true,
                    expected_state: is_deterministic.then(|| states[s_idx].clone()),
                    note: None,
                });
            }
        }
        steps.push(TraceStep {
            action: mac.actions[act_idx].name.name.clone(),
            args: args.clone(),
            expect_ok: true,
            expected_state: is_deterministic.then(|| post_state.clone()),
            note: None,
        });

        // Append an adversarial guard check from `post_state` if known in graph
        if let Some((post_sid, _)) = states.iter().enumerate().find(|(_, s)| *s == post_state) {
            if let Some((bad_act_idx, bad_args)) = disabled_samples[post_sid].first() {
                steps.push(TraceStep {
                    action: mac.actions[*bad_act_idx].name.name.clone(),
                    args: bad_args.clone(),
                    expect_ok: false,
                    expected_state: is_deterministic.then(|| post_state.clone()),
                    note: Some(format!(
                        "`require` guard of `{}` is false; SUT must reject without mutating state",
                        mac.actions[*bad_act_idx].name.name
                    )),
                });
            }
        }

        traces.push(ConformanceTrace {
            label: format!("cover:{}", mac.actions[act_idx].name.name),
            steps,
        });
    }

    // 2. Transition coverage: every explored edge, with every action that is
    //    disabled at its source and target probed for rejection.
    let probes_at = |sid: usize| -> Vec<TraceStep> {
        let mut seen = BTreeSet::new();
        disabled_samples[sid]
            .iter()
            .filter(|(a, _)| seen.insert(*a))
            .map(|(a, args)| TraceStep {
                action: mac.actions[*a].name.name.clone(),
                args: args.clone(),
                expect_ok: false,
                expected_state: is_deterministic.then(|| states[sid].clone()),
                note: Some(format!(
                    "`require` guard of `{}` is false; SUT must reject without mutating state",
                    mac.actions[*a].name.name
                )),
            })
            .collect()
    };
    let mut edge_no = 0usize;
    'edges: for (sid, edges) in adj.iter().enumerate() {
        for (act_idx, args, next_sid) in edges {
            if edge_no >= MAX_EDGE_TRACES {
                break 'edges;
            }
            edge_no += 1;
            let mut steps: Vec<TraceStep> = path_to(sid, parents)
                .into_iter()
                .filter_map(|(s_idx, link)| {
                    link.map(|l| TraceStep {
                        action: l.action.clone(),
                        args: l.args.clone(),
                        expect_ok: true,
                        expected_state: is_deterministic.then(|| states[s_idx].clone()),
                        note: None,
                    })
                })
                .collect();
            steps.extend(probes_at(sid));
            steps.push(TraceStep {
                action: mac.actions[*act_idx].name.name.clone(),
                args: args.clone(),
                expect_ok: true,
                expected_state: is_deterministic.then(|| states[*next_sid].clone()),
                note: None,
            });
            steps.extend(probes_at(*next_sid));
            traces.push(ConformanceTrace {
                label: format!("edge#{edge_no}"),
                steps,
            });
        }
    }

    // 3. Seeded random walks mixing valid transitions (75%) and invalid guard probes (25%)
    let walk_count = mac
        .bind
        .as_ref()
        .and_then(|b| b.traces.map(|(n, _)| n))
        .unwrap_or(16);
    let walk_steps = mac
        .bind
        .as_ref()
        .and_then(|b| b.steps.map(|(n, _)| n))
        .unwrap_or(6);
    let mut rng_state = mac
        .bind
        .as_ref()
        .and_then(|b| b.seed.map(|(s, _)| s))
        .unwrap_or(2026)
        ^ 0x9E37_79B9_7F4A_7C15;

    let mut next_u64 = || -> u64 {
        rng_state ^= rng_state << 13;
        rng_state ^= rng_state >> 7;
        rng_state ^= rng_state << 17;
        rng_state
    };

    for w in 0..walk_count {
        let mut cur_sid = 0usize;
        let mut steps = Vec::new();
        for _ in 0..walk_steps {
            let try_invalid = (next_u64() % 4 == 0) && !disabled_samples[cur_sid].is_empty();
            if try_invalid {
                let pick = (next_u64() as usize) % disabled_samples[cur_sid].len();
                let (bad_act, ref bad_args) = disabled_samples[cur_sid][pick];
                steps.push(TraceStep {
                    action: mac.actions[bad_act].name.name.clone(),
                    args: bad_args.clone(),
                    expect_ok: false,
                    expected_state: is_deterministic.then(|| states[cur_sid].clone()),
                    note: Some(format!(
                        "`require` guard of `{}` is false",
                        mac.actions[bad_act].name.name
                    )),
                });
            } else if !adj[cur_sid].is_empty() {
                let pick = (next_u64() as usize) % adj[cur_sid].len();
                let (act_idx, ref args, next_sid) = adj[cur_sid][pick];
                steps.push(TraceStep {
                    action: mac.actions[act_idx].name.name.clone(),
                    args: args.clone(),
                    expect_ok: true,
                    expected_state: is_deterministic.then(|| states[next_sid].clone()),
                    note: None,
                });
                cur_sid = next_sid;
            } else if !disabled_samples[cur_sid].is_empty() {
                let pick = (next_u64() as usize) % disabled_samples[cur_sid].len();
                let (bad_act, ref bad_args) = disabled_samples[cur_sid][pick];
                steps.push(TraceStep {
                    action: mac.actions[bad_act].name.name.clone(),
                    args: bad_args.clone(),
                    expect_ok: false,
                    expected_state: is_deterministic.then(|| states[cur_sid].clone()),
                    note: Some(format!(
                        "`require` guard of `{}` is false in terminal state",
                        mac.actions[bad_act].name.name
                    )),
                });
                break;
            } else {
                break;
            }
        }
        if !steps.is_empty() {
            traces.push(ConformanceTrace {
                label: format!("walk#{}", w + 1),
                steps,
            });
        }
    }

    traces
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

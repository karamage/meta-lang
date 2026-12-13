//! Shared action input enumeration (with completeness tracking) and direct
//! execution of explicitly specified action calls.
//!
//! Exploration (`verify`, `sim`) enumerates action parameter domains up to a
//! bounded cartesian budget while recording whether enumeration was complete
//! or sampled. Explicit invocations (`trace`, strict replay, `scenario`) bypass
//! the exploration sample table and evaluate the supplied arguments directly
//! against the parameter types and refinement predicates.

use std::collections::BTreeSet;

use crate::diag::Diagnostic;
use crate::sema::check::SemanticModel;
use crate::sema::eval::{
    checked_type_domain, domain_is_complete, eval_expr, satisfies_type, EvalCtx, Val, THREADS_KEY,
};
use crate::sema::types::Ty;
use crate::syntax::ast::{Expr, MachineDecl};

use super::{
    cartesian_args, subsample_keeping_edges, ArgList, EdgeKind, Mc, Mode, StateMap, StepErr, Succ,
};

/// Maximum number of argument tuples explored per action per state.
pub const MAX_ACTION_TUPLES: usize = 64;

/// Additional argument combinations probed on-demand when an action with
/// sampled inputs appears disabled in a state.
const EXTRA_PROBE_BUDGET: usize = 256;

/// Prepared argument candidates and completeness metadata for one action.
#[derive(Clone, Debug)]
pub(super) struct ActionInputPlan {
    pub action: String,
    pub tuples: Vec<ArgList>,
    pub complete: bool,
    pub truncation_reason: Option<String>,
    pub total_candidates: Option<usize>,
    pub param_tys: Vec<(String, Ty)>,
    /// Un-subsampled domain values from `checked_type_domain` per parameter,
    /// kept for on-demand bounded probing when `complete == false`.
    pub full_param_domains: Vec<(String, Vec<Val>, bool)>,
}

/// Build shared input plans for every action in `mac`.
///
/// Small finite cartesian products (`<= MAX_ACTION_TUPLES`, i.e. 64) are
/// enumerated in full even when a single parameter has more than 8 values.
/// Larger products are subsampled without allocating the full product.
pub(super) fn build_action_inputs(
    mac: &MachineDecl,
    model: &SemanticModel,
    thresholds: &BTreeSet<i64>,
) -> Result<Vec<ActionInputPlan>, Box<Diagnostic>> {
    let mut plans = Vec::with_capacity(mac.actions.len());
    for act in &mac.actions {
        let mut param_tys = Vec::with_capacity(act.params.len());
        let mut full_param_domains = Vec::with_capacity(act.params.len());
        let mut all_params_complete = true;
        let mut total_candidates: Option<usize> = Some(1);
        let mut incomplete_param: Option<String> = None;

        for p in &act.params {
            let Some(pty) = model.resolve_type_expr_pure(&p.ty) else {
                return Err(Box::new(Diagnostic::error(
                    "E0530",
                    format!(
                        "unresolved type for parameter `{}` of action `{}`",
                        p.name.name, act.name.name
                    ),
                    p.span,
                )));
            };
            let vals = match checked_type_domain(&pty, model, thresholds) {
                Ok(values) => values,
                Err(e) => {
                    return Err(Box::new(Diagnostic::error("E0530", e.message, e.span)));
                }
            };
            if vals.is_empty() {
                return Err(Box::new(Diagnostic::error(
                    "E0505",
                    format!(
                        "parameter `{}` of action `{}` has an empty domain",
                        p.name.name, act.name.name
                    ),
                    p.span,
                )));
            }
            let p_complete = domain_is_complete(&pty, &vals, model);
            if !p_complete && incomplete_param.is_none() {
                incomplete_param = Some(p.name.name.clone());
            }
            all_params_complete &= p_complete;
            total_candidates = total_candidates.and_then(|acc| acc.checked_mul(vals.len()));
            param_tys.push((p.name.name.clone(), pty));
            full_param_domains.push((p.name.name.clone(), vals, p_complete));
        }

        let fits_budget = total_candidates.is_some_and(|n| n <= MAX_ACTION_TUPLES);
        let (tuples, complete, truncation_reason) = if fits_budget {
            let doms: Vec<(String, Vec<Val>)> = full_param_domains
                .iter()
                .map(|(n, v, _)| (n.clone(), v.clone()))
                .collect();
            let reason = if all_params_complete {
                None
            } else {
                Some(format!(
                    "parameter `{}` of `{}` has a sampled domain",
                    incomplete_param.unwrap_or_default(),
                    act.name.name
                ))
            };
            (
                cartesian_args(&doms, MAX_ACTION_TUPLES),
                all_params_complete,
                reason,
            )
        } else {
            // Subsample each parameter proportionally so the cartesian product fits
            // within MAX_ACTION_TUPLES without allocating the full product.
            let n_params = full_param_domains.len().max(1);
            let per_param_cap = if n_params == 1 {
                MAX_ACTION_TUPLES
            } else {
                // Keep per-parameter cap generous while ensuring balanced sampling.
                let root = (MAX_ACTION_TUPLES as f64)
                    .powf(1.0 / n_params as f64)
                    .ceil() as usize;
                root.clamp(2, 8)
            };
            let sampled: Vec<(String, Vec<Val>)> = full_param_domains
                .iter()
                .map(|(n, v, _)| {
                    let sub = if v.len() > per_param_cap {
                        subsample_keeping_edges(v, per_param_cap)
                    } else {
                        v.clone()
                    };
                    (n.clone(), sub)
                })
                .collect();
            let desc = match total_candidates {
                Some(n) => format!(
                    "action `{}` has {n} parameter combinations (budget {MAX_ACTION_TUPLES})",
                    act.name.name
                ),
                None => format!(
                    "action `{}` parameter product overflows usize (budget {MAX_ACTION_TUPLES})",
                    act.name.name
                ),
            };
            (
                cartesian_args(&sampled, MAX_ACTION_TUPLES),
                false,
                Some(desc),
            )
        };

        plans.push(ActionInputPlan {
            action: act.name.name.clone(),
            tuples,
            complete,
            truncation_reason,
            total_candidates,
            param_tys,
            full_param_domains,
        });
    }
    Ok(plans)
}

/// Whether an action's enabledness in a state was proved true, proved false, or
/// left unknown because its parameter domain was sampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnabledProbe {
    Enabled,
    Disabled,
    Unknown,
}

/// Probe whether `act_idx` has ANY enabled call in `state` when the primary
/// sampled tuples found none.
///
/// If a valid successor is found within `EXTRA_PROBE_BUDGET`, returns `Enabled`.
/// If the entire finite product was checked and none were enabled, returns
/// `Disabled`. Otherwise returns `Unknown`.
pub(super) fn probe_action_enabled(
    mc: &Mc<'_>,
    state: &StateMap,
    act_idx: usize,
    mode: Mode,
) -> Result<EnabledProbe, StepErr> {
    let plan = &mc.input_plans[act_idx];
    if plan.complete {
        return Ok(EnabledProbe::Disabled);
    }
    // Check if every parameter domain in `full_param_domains` is complete and
    // their product fits within EXTRA_PROBE_BUDGET.
    let all_doms_complete = plan.full_param_domains.iter().all(|(_, _, c)| *c);
    let mut probed = 0usize;
    let total = plan.total_candidates;
    let mut indices = vec![0usize; plan.full_param_domains.len()];
    let dims: Vec<usize> = plan
        .full_param_domains
        .iter()
        .map(|(_, v, _)| v.len())
        .collect();
    if dims.contains(&0) {
        return Ok(EnabledProbe::Disabled);
    }

    let mut exhausted_all = true;
    loop {
        let args: ArgList = plan
            .full_param_domains
            .iter()
            .enumerate()
            .map(|(i, (name, vals, _))| (name.clone(), vals[indices[i]].clone()))
            .collect();
        if !plan.tuples.contains(&args) {
            probed += 1;
            if probed > EXTRA_PROBE_BUDGET {
                exhausted_all = false;
                break;
            }
            if !mc
                .eval_action_call_succs(act_idx, state, &args, mode)?
                .is_empty()
            {
                return Ok(EnabledProbe::Enabled);
            }
        }
        // Advance odometer.
        let mut carry = true;
        for i in (0..dims.len()).rev() {
            if carry {
                indices[i] += 1;
                if indices[i] >= dims[i] {
                    indices[i] = 0;
                } else {
                    carry = false;
                }
            }
        }
        if carry {
            break;
        }
    }

    if all_doms_complete && exhausted_all && total.is_some() {
        Ok(EnabledProbe::Disabled)
    } else {
        Ok(EnabledProbe::Unknown)
    }
}

/// Result of executing an explicitly named action call `action(args...) [choices...]`.
pub(super) enum ExplicitCallResult {
    /// All enabled successors matching the call (and any choice filter).
    Enabled(Vec<Succ>),
    /// Action guard (`require` / `await` / empty `choose` / thread cap) rejected the call.
    Blocked(String),
    /// Unknown action name, missing/extra argument, or argument violated its type/refinement.
    InvalidCall(String),
}

/// Evaluate an explicit action call directly from its AST argument expressions,
/// independent of exploration input sampling.
pub(super) fn execute_explicit_call_exprs(
    mc: &Mc<'_>,
    cur: &StateMap,
    action_name: &str,
    raw_args: &[(String, Expr)],
    raw_choices: &[(String, Expr)],
    mode: Mode,
) -> Result<ExplicitCallResult, StepErr> {
    let Some(&act_idx) = mc.act_index.get(action_name) else {
        return Ok(ExplicitCallResult::InvalidCall(format!(
            "unknown action `{action_name}` in machine `{}`",
            mc.mac.name.name
        )));
    };
    let decl = &mc.mac.actions[act_idx];
    let plan = &mc.input_plans[act_idx];
    let eval_ctx = EvalCtx::new(mc.model);

    // Evaluate arguments and verify names + parameter types/refinements.
    let mut provided = std::collections::BTreeMap::new();
    for (k, expr) in raw_args {
        if provided.contains_key(k) {
            return Ok(ExplicitCallResult::InvalidCall(format!(
                "duplicate argument `{k}` for action `{action_name}`"
            )));
        }
        let val = eval_expr(expr, &eval_ctx).map_err(|e| StepErr {
            code: "E0530",
            msg: e.message,
            span: expr.span(),
        })?;
        provided.insert(k.clone(), (val, expr.span()));
    }

    let mut ordered_args = Vec::with_capacity(plan.param_tys.len());
    for (pname, pty) in &plan.param_tys {
        let Some((val, span)) = provided.remove(pname) else {
            return Ok(ExplicitCallResult::InvalidCall(format!(
                "missing argument `{pname}` for action `{action_name}`"
            )));
        };
        match satisfies_type(&val, pty, mc.model) {
            Ok(true) => {}
            Ok(false) => {
                return Ok(ExplicitCallResult::InvalidCall(format!(
                    "argument `{pname} = {}` for `{action_name}` violates type `{}`",
                    val.display(),
                    pty.display()
                )));
            }
            Err(e) => {
                return Err(StepErr {
                    code: "E0530",
                    msg: e.message,
                    span,
                });
            }
        }
        ordered_args.push((pname.clone(), val));
    }
    if let Some((extra, _)) = provided.into_iter().next() {
        return Ok(ExplicitCallResult::InvalidCall(format!(
            "unknown argument `{extra}` for action `{action_name}`"
        )));
    }

    let mut explicit_choices = Vec::with_capacity(raw_choices.len());
    for (k, expr) in raw_choices {
        let val = eval_expr(expr, &eval_ctx).map_err(|e| StepErr {
            code: "E0530",
            msg: e.message,
            span: expr.span(),
        })?;
        explicit_choices.push((k.clone(), val));
    }

    execute_explicit_call_vals(mc, cur, act_idx, &ordered_args, &explicit_choices, mode).map(
        |res| match res {
            ExplicitCallResult::Blocked(why) if why.is_empty() => {
                ExplicitCallResult::Blocked(format!(
                    "action `{}` is not enabled in the current state",
                    decl.name.name
                ))
            }
            other => other,
        },
    )
}

/// Evaluate an explicit action call with already-evaluated typed values,
/// validating parameter types/refinements and reusing the exact successor
/// engine from `explore.rs`.
pub(super) fn execute_explicit_call_vals(
    mc: &Mc<'_>,
    cur: &StateMap,
    act_idx: usize,
    args: &ArgList,
    explicit_choices: &ArgList,
    mode: Mode,
) -> Result<ExplicitCallResult, StepErr> {
    let decl = &mc.mac.actions[act_idx];
    let plan = &mc.input_plans[act_idx];

    if args.len() != plan.param_tys.len() {
        return Ok(ExplicitCallResult::InvalidCall(format!(
            "action `{}` expects {} argument(s), got {}",
            decl.name.name,
            plan.param_tys.len(),
            args.len()
        )));
    }
    for ((got_name, val), (exp_name, pty)) in args.iter().zip(&plan.param_tys) {
        if got_name != exp_name {
            return Ok(ExplicitCallResult::InvalidCall(format!(
                "action `{}` expected parameter `{exp_name}`, got `{got_name}`",
                decl.name.name
            )));
        }
        match satisfies_type(val, pty, mc.model) {
            Ok(true) => {}
            Ok(false) => {
                return Ok(ExplicitCallResult::InvalidCall(format!(
                    "argument `{got_name} = {}` for `{}` violates type `{}`",
                    val.display(),
                    decl.name.name,
                    pty.display()
                )));
            }
            Err(e) => {
                return Err(StepErr {
                    code: "E0530",
                    msg: e.message,
                    span: decl.span,
                });
            }
        }
    }

    let mut succs = mc.eval_action_call_succs(act_idx, cur, args, mode)?;
    if !explicit_choices.is_empty() {
        succs.retain(|s| s.choices == *explicit_choices);
    }
    if succs.is_empty() {
        Ok(ExplicitCallResult::Blocked(format!(
            "action `{}` is not enabled in the current state",
            decl.name.name
        )))
    } else {
        Ok(ExplicitCallResult::Enabled(succs))
    }
}

/// Shared single-action successor evaluation used by both BFS exploration and
/// explicit call execution.
impl Mc<'_> {
    pub(super) fn eval_action_call_succs(
        &self,
        ai: usize,
        state: &StateMap,
        args: &ArgList,
        mode: Mode,
    ) -> Result<Vec<Succ>, StepErr> {
        let act = &self.mac.actions[ai];
        let kind = if act.is_multi_step() && mode == Mode::Interleaved {
            EdgeKind::Start
        } else {
            EdgeKind::Atomic
        };

        if let Some(req) = &act.require {
            let mut vars = state.clone();
            for (k, v) in args {
                vars.insert(k.clone(), v.clone());
            }
            let guard_ctx = EvalCtx::with_vars(self.model, vars);
            match eval_expr(req, &guard_ctx) {
                Ok(Val::Bool(true)) => {}
                Ok(Val::Bool(false)) => return Ok(Vec::new()),
                Ok(other) => {
                    return Err(StepErr {
                        code: "E0530",
                        msg: format!("`require` expected `Bool`, got `{}`", other.display()),
                        span: req.span(),
                    });
                }
                Err(e) => {
                    return Err(StepErr {
                        code: "E0530",
                        msg: e.message,
                        span: req.span(),
                    });
                }
            }
        }

        if act.steps.is_empty() {
            let mut out = Vec::new();
            for next in self.relational_successors(act, state, args)? {
                out.push(Succ {
                    act: ai,
                    args: args.clone(),
                    choices: Vec::new(),
                    kind,
                    next,
                });
            }
            return Ok(out);
        }

        let locals = self.init_locals(ai, state, args)?;
        let mut out = Vec::new();
        if kind == EdgeKind::Start {
            let threads = super::threads_of(state);
            if threads.len() >= self.max_threads {
                return Ok(Vec::new());
            }
            for (mut next, next_locals, choices) in
                self.run_step_branches(ai, 0, state, args, &locals)?
            {
                let mut ts = threads.clone();
                ts.push(self.thread_record(ai, args, 1, next_locals));
                ts.sort();
                next.insert(THREADS_KEY.into(), Val::List(ts));
                out.push(Succ {
                    act: ai,
                    args: args.clone(),
                    choices,
                    kind,
                    next,
                });
            }
            return Ok(out);
        }

        for (next, choices) in self.run_atomic_branches(ai, state, args, &locals)? {
            out.push(Succ {
                act: ai,
                args: args.clone(),
                choices,
                kind,
                next,
            });
        }
        Ok(out)
    }
}

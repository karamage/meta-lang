//! Executable named `scenario` regression tests declared inside a `machine`.
//!
//! Scenarios run from `init` without altering BFS exploration inputs or
//! `proof exhaustive` verdicts. `call` requires a unique, deterministic atomic
//! transition; `reject` requires a well-typed call whose guard (`require`) is
//! false so state remains unchanged; `expect` asserts a pure `Bool` predicate
//! over the current state.

use serde::Serialize;

use crate::diag::{Diagnostic, Span};
use crate::sema::check::SemanticModel;
use crate::syntax::ast::{MachineDecl, ScenarioDecl, ScenarioStep};
use crate::syntax::pretty;

use super::sim::{setup_mc, state_diff, SetupError, SimStep};
use super::{fmt_state, inputs, safety, Mc, Mode, StateMap};

#[derive(Clone, Debug, Serialize)]
pub struct ScenarioReport {
    pub machine: String,
    pub scenario: String,
    pub passed: bool,
    pub steps_executed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_step: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_state: Option<String>,
    pub init: String,
    pub trace: Vec<SimStep>,
    #[serde(skip)]
    pub failure_span: Option<Span>,
}

/// Run every `scenario` declared on `mc.mac` during `meta verify` / `meta check`,
/// appending `E0543` diagnostics for any failing scenario and returning the
/// names of scenarios that passed.
pub(super) fn verify_machine_scenarios(
    mc: &Mc<'_>,
    init_state: &StateMap,
    diags: &mut Vec<Diagnostic>,
) -> Option<Vec<String>> {
    let mut passed_names = Vec::with_capacity(mc.mac.scenarios.len());
    let mut all_ok = true;
    for sc in &mc.mac.scenarios {
        let rep = run_scenario_on_mc(mc, init_state, sc);
        if rep.passed {
            passed_names.push(sc.name.name.clone());
        } else {
            all_ok = false;
            let msg = rep
                .failure
                .unwrap_or_else(|| format!("scenario `{}` failed", sc.name.name));
            let mut d = Diagnostic::error(
                "E0543",
                format!(
                    "scenario `{}` failed in machine `{}`: {msg}",
                    sc.name.name, mc.mac.name.name
                ),
                rep.failure_span.unwrap_or(sc.span),
            );
            if let Some(exp) = rep.expected {
                d = d.note(format!("expected: {exp}"));
            }
            if let Some(act) = rep.actual_state {
                d = d.note(format!("actual state: {act}"));
            }
            diags.push(d);
        }
    }
    all_ok.then_some(passed_names)
}

/// Execute one named `scenario` on `mac` (used by `meta trace --scenario NAME`).
pub fn run_named_scenario(
    mac: &MachineDecl,
    model: &SemanticModel,
    scenario_name: &str,
) -> Result<ScenarioReport, String> {
    let Some(sc) = mac.scenarios.iter().find(|s| s.name.name == scenario_name) else {
        let avail: Vec<&str> = mac.scenarios.iter().map(|s| s.name.name.as_str()).collect();
        let hint = if avail.is_empty() {
            "this machine declares no `scenario` blocks".to_string()
        } else {
            format!("available scenarios: {}", avail.join(", "))
        };
        return Err(format!(
            "no `scenario` named `{scenario_name}` found on machine `{}` ({hint})",
            mac.name.name
        ));
    };

    let (mc, init_state) = match setup_mc(mac, model) {
        Ok(pair) => pair,
        Err(SetupError::InitFailure(sf)) => {
            return Ok(ScenarioReport {
                machine: mac.name.name.clone(),
                scenario: sc.name.name.clone(),
                passed: false,
                steps_executed: 0,
                failed_step: Some(0),
                failure: Some(format!("[{}] {}", sf.code(), sf.message())),
                expected: None,
                actual_state: None,
                init: "{ <init failed> }".into(),
                trace: Vec::new(),
                failure_span: Some(sf.span()),
            });
        }
        Err(SetupError::Error(msg)) => return Err(msg),
    };

    if let Err(sf) = safety::check_init_safety(&mc, &init_state) {
        return Ok(ScenarioReport {
            machine: mac.name.name.clone(),
            scenario: sc.name.name.clone(),
            passed: false,
            steps_executed: 0,
            failed_step: Some(0),
            failure: Some(format!("[{}] {}", sf.code(), sf.message())),
            expected: None,
            actual_state: Some(fmt_state(&init_state)),
            init: fmt_state(&init_state),
            trace: Vec::new(),
            failure_span: Some(sf.span()),
        });
    }

    Ok(run_scenario_on_mc(&mc, &init_state, sc))
}

fn run_scenario_on_mc(mc: &Mc<'_>, init_state: &StateMap, sc: &ScenarioDecl) -> ScenarioReport {
    let init_str = fmt_state(init_state);
    let mut cur = init_state.clone();
    let mut trace = Vec::new();

    for (idx, step) in sc.steps.iter().enumerate() {
        let step_no = idx + 1;
        match step {
            ScenarioStep::Call { action, args, span } => {
                let raw_args: Vec<(String, crate::syntax::ast::Expr)> = args
                    .iter()
                    .map(|(k, e)| (k.name.clone(), e.clone()))
                    .collect();
                let Some(&act_idx) = mc.act_index.get(&action.name) else {
                    return fail_rep(
                        mc,
                        sc,
                        FailArgs {
                            init_str: &init_str,
                            trace,
                            step_no,
                            reason: format!("unknown action `{}`", action.name),
                            expected: None,
                            state: &cur,
                            span: *span,
                        },
                    );
                };
                if mc.mac.actions[act_idx].is_multi_step() {
                    return fail_rep(
                        mc,
                        sc,
                        FailArgs {
                            init_str: &init_str,
                            trace,
                            step_no,
                            reason: format!(
                                "multi-step action `{}` is not supported in `scenario`",
                                action.name
                            ),
                            expected: None,
                            state: &cur,
                            span: *span,
                        },
                    );
                }
                match inputs::execute_explicit_call_exprs(
                    mc,
                    &cur,
                    &action.name,
                    &raw_args,
                    &[],
                    Mode::Atomic,
                ) {
                    Ok(inputs::ExplicitCallResult::Enabled(mut succs)) => {
                        if succs.len() > 1 {
                            return fail_rep(
                                mc,
                                sc,
                                FailArgs {
                                    init_str: &init_str,
                                    trace,
                                    step_no,
                                    reason: format!(
                                        "step {step_no} `call {}` has {} possible post-states (nondeterministic actions are not supported in `scenario`)",
                                        action.name,
                                        succs.len()
                                    ),
                                    expected: None,
                                    state: &cur,
                                    span: *span,
                                },
                            );
                        }
                        let succ = succs.remove(0);
                        let label = mc.edge_label(succ.act, &succ.args, &succ.choices, succ.kind);
                        let diff = state_diff(&cur, &succ.next);
                        trace.push(SimStep {
                            action: label,
                            state: fmt_state(&succ.next),
                            diff,
                        });
                        if let Err(sf) = safety::check_step_safety(mc, &cur, &succ, step_no) {
                            return fail_rep(
                                mc,
                                sc,
                                FailArgs {
                                    init_str: &init_str,
                                    trace,
                                    step_no,
                                    reason: format!(
                                        "step {step_no} violated [{}]: {}",
                                        sf.code(),
                                        sf.message()
                                    ),
                                    expected: None,
                                    state: &succ.next,
                                    span: *span,
                                },
                            );
                        }
                        cur = succ.next;
                    }
                    Ok(inputs::ExplicitCallResult::Blocked(why)) => {
                        return fail_rep(
                            mc,
                            sc,
                            FailArgs {
                                init_str: &init_str,
                                trace,
                                step_no,
                                reason: format!(
                                    "step {step_no} `call {}` was rejected: {why}",
                                    action.name
                                ),
                                expected: Some(format!("`{}` to be enabled", action.name)),
                                state: &cur,
                                span: *span,
                            },
                        );
                    }
                    Ok(inputs::ExplicitCallResult::InvalidCall(msg)) => {
                        return fail_rep(
                            mc,
                            sc,
                            FailArgs {
                                init_str: &init_str,
                                trace,
                                step_no,
                                reason: format!("step {step_no}: {msg}"),
                                expected: None,
                                state: &cur,
                                span: *span,
                            },
                        );
                    }
                    Err(e) => {
                        return fail_rep(
                            mc,
                            sc,
                            FailArgs {
                                init_str: &init_str,
                                trace,
                                step_no,
                                reason: format!(
                                    "step {step_no} evaluation error [{}]: {}",
                                    e.code, e.msg
                                ),
                                expected: None,
                                state: &cur,
                                span: *span,
                            },
                        );
                    }
                }
            }
            ScenarioStep::Reject { action, args, span } => {
                let raw_args: Vec<(String, crate::syntax::ast::Expr)> = args
                    .iter()
                    .map(|(k, e)| (k.name.clone(), e.clone()))
                    .collect();
                match inputs::execute_explicit_call_exprs(
                    mc,
                    &cur,
                    &action.name,
                    &raw_args,
                    &[],
                    Mode::Atomic,
                ) {
                    Ok(inputs::ExplicitCallResult::Blocked(_)) => {
                        trace.push(SimStep {
                            action: format!("reject {}()", action.name),
                            state: fmt_state(&cur),
                            diff: Vec::new(),
                        });
                    }
                    Ok(inputs::ExplicitCallResult::Enabled(_)) => {
                        return fail_rep(
                            mc,
                            sc,
                            FailArgs {
                                init_str: &init_str,
                                trace,
                                step_no,
                                reason: format!(
                                    "step {step_no} `reject {}` unexpectedly succeeded (action was enabled)",
                                    action.name
                                ),
                                expected: Some(format!(
                                    "`{}` to be rejected by its guard",
                                    action.name
                                )),
                                state: &cur,
                                span: *span,
                            },
                        );
                    }
                    Ok(inputs::ExplicitCallResult::InvalidCall(msg)) => {
                        return fail_rep(
                            mc,
                            sc,
                            FailArgs {
                                init_str: &init_str,
                                trace,
                                step_no,
                                reason: format!(
                                    "step {step_no} `reject {}` failed type/refinement validation (not a guard rejection): {msg}",
                                    action.name
                                ),
                                expected: None,
                                state: &cur,
                                span: *span,
                            },
                        );
                    }
                    Err(e) => {
                        return fail_rep(
                            mc,
                            sc,
                            FailArgs {
                                init_str: &init_str,
                                trace,
                                step_no,
                                reason: format!(
                                    "step {step_no} `reject {}` hit evaluation error [{}] (not a guard rejection): {}",
                                    action.name, e.code, e.msg
                                ),
                                expected: None,
                                state: &cur,
                                span: *span,
                            },
                        );
                    }
                }
            }
            ScenarioStep::Expect { expr, span } => match mc.eval_pred_in(expr, &cur) {
                Ok(true) => {}
                Ok(false) => {
                    let pred_str = pretty::expr_top(expr);
                    return fail_rep(
                        mc,
                        sc,
                        FailArgs {
                            init_str: &init_str,
                            trace,
                            step_no,
                            reason: format!(
                                "step {step_no} `expect {pred_str}` evaluated to false"
                            ),
                            expected: Some(pred_str),
                            state: &cur,
                            span: *span,
                        },
                    );
                }
                Err(msg) => {
                    return fail_rep(
                        mc,
                        sc,
                        FailArgs {
                            init_str: &init_str,
                            trace,
                            step_no,
                            reason: format!("step {step_no} `expect` evaluation error: {msg}"),
                            expected: Some(pretty::expr_top(expr)),
                            state: &cur,
                            span: *span,
                        },
                    );
                }
            },
        }
    }

    ScenarioReport {
        machine: mc.mac.name.name.clone(),
        scenario: sc.name.name.clone(),
        passed: true,
        steps_executed: sc.steps.len(),
        failed_step: None,
        failure: None,
        expected: None,
        actual_state: Some(fmt_state(&cur)),
        init: init_str,
        trace,
        failure_span: None,
    }
}

struct FailArgs<'a> {
    init_str: &'a str,
    trace: Vec<SimStep>,
    step_no: usize,
    reason: String,
    expected: Option<String>,
    state: &'a StateMap,
    span: Span,
}

fn fail_rep(mc: &Mc<'_>, sc: &ScenarioDecl, args: FailArgs<'_>) -> ScenarioReport {
    ScenarioReport {
        machine: mc.mac.name.name.clone(),
        scenario: sc.name.name.clone(),
        passed: false,
        steps_executed: args.step_no,
        failed_step: Some(args.step_no),
        failure: Some(args.reason),
        expected: args.expected,
        actual_state: Some(fmt_state(args.state)),
        init: args.init_str.to_string(),
        trace: args.trace,
        failure_span: Some(args.span),
    }
}

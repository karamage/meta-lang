//! Black-box formal conformance engine (`bind cli` & `bind json`) for verified
//! `decision` tables and `machine` state machines, featuring dynamic
//! model-guided stateful trace shrinking.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use crate::engine::process::{self, strip_ansi, Invocation};
use crate::engine::{CommandOutput, Finding, Outcome};
use rayon::prelude::*;

use crate::ir::{fill_placeholders, DecisionConformPlan, MachineConformPlan, Protocol, RunPlan};
use crate::sema::eval::sample_type_domain;
use crate::sema::{satisfies_type, SemanticModel, Ty, Val};
use crate::style::plural;
use crate::syntax::pretty;
use crate::verify::machine::{atomic_successors, eval_action_expr};
use crate::verify::{DecisionVector, TraceStep, VerifiedMachine};

pub(super) fn check_decision_conform(
    root: &Path,
    spec_rel: &str,
    plan: &DecisionConformPlan,
    model: &SemanticModel,
) -> Outcome {
    let cwd = match &plan.run.cwd {
        Some(d) => root.join(d),
        None => root.to_path_buf(),
    };
    let timeout = Duration::from_millis(plan.run.timeout_ms);
    // Vectors are independent, so drive them in parallel; results keep table order.
    let results: Vec<Option<(Finding, CommandOutput)>> = plan
        .vectors
        .par_iter()
        .map(|vec| run_vector(vec, plan, spec_rel, &cwd, timeout, model))
        .collect();

    let mut failures = Vec::new();
    let mut first_output = None;
    for (finding, output) in results.into_iter().flatten() {
        failures.push(finding);
        first_output.get_or_insert(output);
    }

    let n = plan.vectors.len();
    if failures.is_empty() {
        return Outcome::pass(format!(
            "all {n} synthesized vector{} matched `{}`",
            plural(n),
            plan.decision_name
        ));
    }
    let mut o = Outcome::fail(
        format!(
            "{} of {n} decision vector{} failed",
            failures.len(),
            plural(n)
        ),
        failures,
    );
    if let Some(cmd_out) = first_output {
        o = o.with_output(cmd_out);
    }
    o
}

/// Drive one test vector through the implementation. `None` means it matched.
fn run_vector(
    vec: &DecisionVector,
    plan: &DecisionConformPlan,
    spec_rel: &str,
    cwd: &Path,
    timeout: Duration,
    model: &SemanticModel,
) -> Option<(Finding, CommandOutput)> {
    let (cmd, stdin) = match plan.protocol {
        Protocol::Cli => {
            let vars: Vec<(String, String)> = vec
                .args
                .iter()
                .map(|(k, v)| (k.clone(), v.to_cli_string()))
                .collect();
            (
                fill_placeholders(&plan.run.cmd, &vars, true),
                plan.run.stdin.clone(),
            )
        }
        Protocol::Json => {
            let args: serde_json::Map<String, serde_json::Value> = vec
                .args
                .iter()
                .map(|(k, v)| (k.clone(), v.to_json()))
                .collect();
            let payload = serde_json::json!({
                "protocol": "meta-decision/v1",
                "decision": plan.decision_name,
                "args": args,
            });
            (plan.run.cmd.clone(), Some(payload.to_string()))
        }
    };
    let out = process::run(&Invocation {
        cmd: &cmd,
        cwd,
        env: &plan.run.env,
        stdin: stdin.as_deref(),
        timeout,
    });
    let fail = |msg: String| {
        Some((
            Finding::at(spec_rel, Some(vec.row_line), None, msg),
            super::command_output(&cmd, &out),
        ))
    };
    let inputs = fmt_args(&vec.args);
    if out.code != Some(0) || out.timed_out || out.spawn_error.is_some() {
        return fail(format!(
            "({inputs}): implementation failed ({})",
            out.describe_exit()
        ));
    }
    let raw = strip_ansi(&out.stdout).trim().to_string();
    let ret_ty = &plan.verified.ret_ty;
    let got = match serde_json::from_str::<serde_json::Value>(&raw) {
        Ok(j) => Val::from_json(&j, ret_ty, model).or_else(|e| {
            // `{"result": value}` is accepted as an envelope.
            j.get("result")
                .map(|r| Val::from_json(r, ret_ty, model))
                .unwrap_or(Err(e))
        }),
        // CLI adapters may print bare words such as `Approved` or `true`.
        Err(_) if plan.protocol == Protocol::Cli => {
            Val::from_json(&serde_json::Value::String(raw.clone()), ret_ty, model)
        }
        Err(e) => Err(format!("invalid JSON ({e})")),
    };
    match got {
        Ok(v) if v == vec.expected => None,
        Ok(v) => fail(format!(
            "`{}` row {}: ({inputs}) expected `{}`, got `{}`",
            plan.decision_name,
            vec.row_index + 1,
            vec.expected.display(),
            v.display()
        )),
        Err(e) => fail(format!(
            "({inputs}): output {raw:?} is not a `{}`: {e}",
            ret_ty.display()
        )),
    }
}

// ============================================================================
// State Machine Conformance + Model-Guided Delta-Debugging Trace Shrinker
// ============================================================================

#[derive(Clone, Debug)]
struct RawCall {
    action: String,
    args: Vec<(String, Val)>,
}

struct TraceFailure {
    failed_step_idx: usize,
    reason: String,
    rendered_steps: Vec<String>,
    cmd_output: Box<CommandOutput>,
}

struct TraceEnv<'a> {
    machine: &'a VerifiedMachine,
    protocol: Protocol,
    run: &'a RunPlan,
    cwd: &'a Path,
    timeout: Duration,
    model: &'a SemanticModel,
}

pub(super) fn check_machine_conform(
    root: &Path,
    spec_rel: &str,
    check_line: usize,
    plan: &MachineConformPlan,
    model: &SemanticModel,
) -> Outcome {
    let cwd = match &plan.run.cwd {
        Some(d) => root.join(d),
        None => root.to_path_buf(),
    };
    let env = TraceEnv {
        machine: &plan.machine,
        protocol: plan.protocol,
        run: &plan.run,
        cwd: &cwd,
        timeout: Duration::from_millis(plan.run.timeout_ms),
        model,
    };
    let traces: Vec<(&str, Vec<RawCall>)> = plan
        .machine
        .traces
        .iter()
        .map(|t| {
            let calls = t
                .steps
                .iter()
                .map(|ts: &TraceStep| RawCall {
                    action: ts.action.clone(),
                    args: ts.args.clone(),
                })
                .collect();
            (t.label.as_str(), calls)
        })
        .collect();
    let total_steps: usize = traces.iter().map(|(_, c)| c.len()).sum();

    // Traces are independent processes: run them in parallel, then report the
    // first failure in synthesis order so the result is deterministic.
    let first_failure = traces
        .par_iter()
        .map(|(label, calls)| {
            execute_and_verify_trace(calls, &env)
                .err()
                .map(|f| (*label, calls, f))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .flatten()
        .next();

    let Some((label, original, initial_fail)) = first_failure else {
        let n = traces.len();
        return Outcome::pass(format!(
            "`{}` conformed on {n} synthesized trace{} ({total_steps} transitions)",
            plan.machine.name,
            plural(n)
        ));
    };

    let (calls, fail) = shrink(original, initial_fail, &env);
    let from = original.len();
    let shrunk = if calls.len() < from {
        format!(
            "shrunk from {from} to {} step{}",
            calls.len(),
            plural(calls.len())
        )
    } else {
        format!("{from} step{}", plural(from))
    };
    let finding = Finding::at(spec_rel, Some(check_line), None, fail.reason)
        .snippet(fail.rendered_steps.join("\n"));
    Outcome::fail(
        format!(
            "`{}` diverged from the spec on trace `{label}` ({shrunk})",
            plan.machine.name
        ),
        vec![finding],
    )
    .with_output(*fail.cmd_output)
}

/// Model-guided delta debugging: cut the trace at the failing step, delete
/// steps that are not needed to reproduce, then shrink integer arguments.
/// Every candidate is replayed against the implementation, and the model
/// re-derives which steps should be accepted, so the result stays a genuine
/// counterexample.
fn shrink(
    original: &[RawCall],
    initial: TraceFailure,
    env: &TraceEnv<'_>,
) -> (Vec<RawCall>, TraceFailure) {
    const MAX_PROBES: usize = 64;
    let probes = std::cell::Cell::new(0usize);
    let try_calls = |c: &[RawCall]| -> Option<TraceFailure> {
        probes.set(probes.get() + 1);
        execute_and_verify_trace(c, env).err()
    };
    let cut = |c: &[RawCall], f: &TraceFailure| c[..=f.failed_step_idx.min(c.len() - 1)].to_vec();

    let mut best = cut(original, &initial);
    let mut best_fail = initial;
    if best.len() < original.len() {
        match try_calls(&best) {
            Some(f) => best_fail = f,
            None => best = original.to_vec(),
        }
    }

    let mut idx = 0;
    while best.len() > 1 && idx < best.len() && probes.get() < MAX_PROBES {
        let mut cand = best.clone();
        cand.remove(idx);
        match try_calls(&cand) {
            Some(f) => {
                best = cut(&cand, &f);
                best_fail = f;
            }
            None => idx += 1,
        }
    }

    for step in 0..best.len() {
        let Some(decl) = env
            .machine
            .decl
            .actions
            .iter()
            .find(|a| a.name.name == best[step].action)
        else {
            continue;
        };
        for arg in 0..best[step].args.len() {
            let Val::Int(cur) = best[step].args[arg].1 else {
                continue;
            };
            let ty = decl
                .params
                .get(arg)
                .and_then(|p| env.model.resolve_type_expr_pure(&p.ty))
                .unwrap_or(Ty::Int);
            let mut candidates: Vec<i64> = sample_type_domain(&ty, env.model, &BTreeSet::new())
                .into_iter()
                .filter_map(|v| match v {
                    Val::Int(n) if n.unsigned_abs() < cur.unsigned_abs() => Some(n),
                    _ => None,
                })
                .collect();
            candidates.sort_by_key(|n| n.unsigned_abs());
            candidates.extend(shrink_int_candidates(cur));
            for n in candidates {
                if probes.get() >= MAX_PROBES {
                    break;
                }
                let v = Val::Int(n);
                if n == cur || !satisfies_type(&v, &ty, env.model).unwrap_or(false) {
                    continue;
                }
                let mut cand = best.clone();
                cand[step].args[arg].1 = v;
                if let Some(f) = try_calls(&cand) {
                    if f.failed_step_idx + 1 == cand.len() {
                        best = cand;
                        best_fail = f;
                        break;
                    }
                }
            }
        }
    }
    (best, best_fail)
}

fn execute_and_verify_trace(calls: &[RawCall], env: &TraceEnv<'_>) -> Result<(), TraceFailure> {
    let TraceEnv {
        machine,
        protocol,
        run,
        cwd,
        timeout,
        model,
    } = *env;
    let steps_json: Vec<serde_json::Value> = calls
        .iter()
        .map(|c| {
            let mut m = serde_json::Map::new();
            for (k, v) in &c.args {
                m.insert(k.clone(), v.to_json());
            }
            serde_json::json!({
                "action": c.action,
                "args": m,
            })
        })
        .collect();

    let payload = serde_json::json!({
        "protocol": "meta-machine/v1",
        "machine": machine.name,
        "steps": steps_json,
    });
    let payload_str = serde_json::to_string(&payload).expect("json");

    let (actual_cmd, stdin_opt) = match protocol {
        Protocol::Json => (run.cmd.clone(), Some(payload_str)),
        Protocol::Cli => {
            if run.cmd.contains("{trace}") {
                let vars = vec![("trace".to_string(), payload_str)];
                (fill_placeholders(&run.cmd, &vars, true), None)
            } else {
                (run.cmd.clone(), Some(payload_str))
            }
        }
    };

    let out = process::run(&Invocation {
        cmd: &actual_cmd,
        cwd,
        env: &run.env,
        stdin: stdin_opt.as_deref(),
        timeout,
    });

    if out.code != Some(0) || out.timed_out || out.spawn_error.is_some() {
        return Err(TraceFailure {
            failed_step_idx: calls.len().saturating_sub(1),
            reason: format!(
                "conformance driver `{actual_cmd}` failed ({})",
                out.describe_exit()
            ),
            rendered_steps: vec![format!("driver exited abnormally: {}", out.describe_exit())],
            cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
        });
    }

    let resp: serde_json::Value =
        serde_json::from_str(out.stdout.trim()).map_err(|e| TraceFailure {
            failed_step_idx: calls.len().saturating_sub(1),
            reason: format!("conformance driver returned invalid JSON: {e}"),
            rendered_steps: vec![format!("stdout: {}", out.stdout.trim())],
            cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
        })?;

    let state_ty = Ty::AnonRecord(machine.state_fields.iter().cloned().collect());

    // Optional `init` check if driver reports initial state
    if let Some(init_json) = resp.get("init") {
        let Val::Record(sut_init) =
            Val::from_json(init_json, &state_ty, model).map_err(|e| TraceFailure {
                failed_step_idx: 0,
                reason: format!("ill-typed `init` state from driver: {e}"),
                rendered_steps: vec![format!("init JSON: {init_json}")],
                cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
            })?
        else {
            unreachable!()
        };
        if sut_init != machine.init_state {
            return Err(TraceFailure {
                failed_step_idx: 0,
                reason: format!(
                    "SUT `init` state does not match spec: expected {}, got {}",
                    fmt_state(&machine.init_state),
                    fmt_state(&sut_init)
                ),
                rendered_steps: vec![format!(
                    "init -> EXPECTED {}, ACTUAL {}",
                    fmt_state(&machine.init_state),
                    fmt_state(&sut_init)
                )],
                cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
            });
        }
    }

    let Some(resp_steps) = resp.get("steps").and_then(|s| s.as_array()) else {
        return Err(TraceFailure {
            failed_step_idx: calls.len().saturating_sub(1),
            reason: "driver JSON response is missing `\"steps\": [...]` array".into(),
            rendered_steps: vec![format!("response: {resp}")],
            cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
        });
    };

    if resp_steps.len() != calls.len() {
        return Err(TraceFailure {
            failed_step_idx: resp_steps.len().min(calls.len().saturating_sub(1)),
            reason: format!(
                "driver returned {} step result(s) for {} sent step(s)",
                resp_steps.len(),
                calls.len()
            ),
            rendered_steps: Vec::new(),
            cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
        });
    }

    let mut cur_state = machine.init_state.clone();
    let mut rendered = vec![format!("0. init -> {}", fmt_state(&cur_state))];

    for (idx, (call, step_json)) in calls.iter().zip(resp_steps.iter()).enumerate() {
        let step_no = idx + 1;
        let call_str = format!("{}({})", call.action, fmt_args(&call.args));
        let Some(act_decl) = machine
            .decl
            .actions
            .iter()
            .find(|a| a.name.name == call.action)
        else {
            continue;
        };

        let sut_ok = step_json
            .get("ok")
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        let sut_state_opt = step_json
            .get("state")
            .map(|sj| Val::from_json(sj, &state_ty, model))
            .transpose()
            .map_err(|e| {
                let mut r = rendered.clone();
                r.push(format!("{step_no}. {call_str} -> ill-typed state ({e})"));
                TraceFailure {
                    failed_step_idx: idx,
                    reason: format!("step {step_no} (`{call_str}`): ill-typed `state` JSON: {e}"),
                    rendered_steps: r,
                    cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
                }
            })?
            .and_then(|v| match v {
                Val::Record(m) => Some(m),
                _ => None,
            });

        // The model's view of this call: actions with steps run them back to
        // back (the sequential view of a multi-step action, branching on any
        // `choose`); relational actions are judged by `require` and `ensure`.
        let atomic = (!act_decl.steps.is_empty()).then(|| {
            atomic_successors(act_decl, &cur_state, &call.args, model).unwrap_or_default()
        });
        let guard_holds = match &atomic {
            Some(nexts) => !nexts.is_empty(),
            None => match &act_decl.require {
                Some(req_expr) => eval_action_expr(req_expr, &cur_state, &call.args, None, model)
                    .map(|v| matches!(v, Val::Bool(true)))
                    .unwrap_or(false),
                None => true,
            },
        };

        if !guard_holds {
            let guard = act_decl
                .require
                .as_ref()
                .map(pretty::expr_top)
                .unwrap_or_default();
            if sut_ok {
                rendered.push(format!(
                    "{step_no}. {call_str} -> accepted, but `require {guard}` is false here; expected a rejection"
                ));
                return Err(TraceFailure {
                    failed_step_idx: idx,
                    reason: format!(
                        "step {step_no}: the implementation accepted `{call_str}` although `require {guard}` is false in {}",
                        fmt_state(&cur_state)
                    ),
                    rendered_steps: rendered,
                    cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
                });
            }
            if let Some(ref s_after) = sut_state_opt {
                if s_after != &cur_state {
                    rendered.push(format!(
                        "{step_no}. {call_str} -> rejected (`ok: false`) BUT mutated state to {} (expected unchanged {})",
                        fmt_state(s_after),
                        fmt_state(&cur_state)
                    ));
                    return Err(TraceFailure {
                        failed_step_idx: idx,
                        reason: format!(
                            "state mutated on rejected action at step {step_no}: `{call_str}` changed state despite `ok: false`"
                        ),
                        rendered_steps: rendered,
                        cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
                    });
                }
            }
            rendered.push(format!(
                "{step_no}. {call_str} -> rejected (guard false, state unchanged)"
            ));
            continue;
        }

        // `require` holds: SUT must accept (`ok: true`) and return a valid post-state!
        if !sut_ok {
            let err_detail = step_json
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("ok: false");
            rendered.push(format!(
                "{step_no}. {call_str} -> rejected ({err_detail}), but its `require` holds; expected ok"
            ));
            return Err(TraceFailure {
                failed_step_idx: idx,
                reason: format!(
                    "step {step_no}: the implementation rejected `{call_str}` ({err_detail}) although its `require` holds in {}",
                    fmt_state(&cur_state)
                ),
                rendered_steps: rendered,
                cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
            });
        }

        let Some(next_sut) = sut_state_opt else {
            rendered.push(format!(
                "{step_no}. {call_str} -> missing `state` object on `ok: true` response"
            ));
            return Err(TraceFailure {
                failed_step_idx: idx,
                reason: format!("step {step_no} (`{call_str}`) omitted `state` in response"),
                rendered_steps: rendered,
                cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
            });
        };

        // 1. Check field refinements
        for (fname, fty) in &machine.state_fields {
            if let Some(fv) = next_sut.get(fname) {
                if !satisfies_type(fv, fty, model).unwrap_or(false) {
                    rendered.push(format!(
                        "{step_no}. {call_str} -> {} (field `{fname} = {}` violates `{}`)",
                        fmt_state(&next_sut),
                        fv.display(),
                        fty.display()
                    ));
                    return Err(TraceFailure {
                        failed_step_idx: idx,
                        reason: format!(
                            "refinement violated at step {step_no} (`{call_str}`): `{fname} = {}` violates `{}`",
                            fv.display(),
                            fty.display()
                        ),
                        rendered_steps: rendered,
                        cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
                    });
                }
            }
        }

        // 2. Check invariants first so domain invariant violations are named clearly
        for inv in &machine.decl.invariants {
            let holds = eval_action_expr(&inv.expr, &next_sut, &[], None, model)
                .map(|v| v == Val::Bool(true))
                .unwrap_or(false);
            if !holds {
                rendered.push(format!(
                    "{step_no}. {call_str} -> {} (VIOLATES invariant `{}`)",
                    fmt_state(&next_sut),
                    inv.name.name
                ));
                return Err(TraceFailure {
                    failed_step_idx: idx,
                    reason: format!(
                        "invariant `{}` violated at step {step_no} after `{call_str}`",
                        inv.name.name
                    ),
                    rendered_steps: rendered,
                    cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
                });
            }
        }

        // 3. Check `ensure` postcondition
        if let Some(ens) = &act_decl.ensure {
            let holds = eval_action_expr(ens, &cur_state, &call.args, Some(&next_sut), model)
                .map(|v| v == Val::Bool(true))
                .unwrap_or(false);
            if !holds {
                rendered.push(format!(
                    "{step_no}. {call_str} -> {} (VIOLATES `ensure` postcondition)",
                    fmt_state(&next_sut)
                ));
                return Err(TraceFailure {
                    failed_step_idx: idx,
                    reason: format!(
                        "`ensure` postcondition of `{}` violated at step {step_no}",
                        act_decl.name.name
                    ),
                    rendered_steps: rendered,
                    cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
                });
            }
        }

        // 4. Check `step { ... }` transition equality (allowing any valid `choose` branch)
        if let Some(expected_nexts) = &atomic {
            if !expected_nexts.is_empty() && !expected_nexts.iter().any(|e| e == &next_sut) {
                let expected_next = &expected_nexts[0];
                let diffs: Vec<String> = expected_next
                    .iter()
                    .filter_map(|(k, want)| {
                        let got = next_sut.get(k)?;
                        (got != want).then(|| {
                            format!("`{k}` expected {}, got {}", want.display(), got.display())
                        })
                    })
                    .collect();
                let exp_desc = if expected_nexts.len() == 1 {
                    fmt_state(expected_next)
                } else {
                    format!(
                        "one of {} valid states (e.g. {})",
                        expected_nexts.len(),
                        fmt_state(expected_next)
                    )
                };
                rendered.push(format!(
                    "{step_no}. {call_str} -> EXPECTED {exp_desc}, ACTUAL {}",
                    fmt_state(&next_sut)
                ));
                return Err(TraceFailure {
                    failed_step_idx: idx,
                    reason: format!(
                        "state mismatch at step {step_no} (`{call_str}`): {}",
                        diffs.join("; ")
                    ),
                    rendered_steps: rendered,
                    cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
                });
            }
        }

        rendered.push(format!(
            "{step_no}. {call_str} -> ok {}",
            fmt_state(&next_sut)
        ));
        cur_state = next_sut;
    }

    Ok(())
}

fn shrink_int_candidates(n: i64) -> Vec<i64> {
    let mut out = vec![0, 1, -1];
    let mut cur = n / 2;
    while cur != 0 && !out.contains(&cur) {
        out.push(cur);
        cur /= 2;
    }
    if n > 0 {
        out.push(n - 1);
    } else if n < 0 {
        out.push(n + 1);
    }
    out
}

fn fmt_args(args: &[(String, Val)]) -> String {
    args.iter()
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn fmt_state(state: &BTreeMap<String, Val>) -> String {
    let inner = state
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{ {inner} }}")
}

//! Monte Carlo simulation (`meta sim`) and guided trace execution (`meta trace`)
//! for `machine` specs.
//!
//! Both engines share [`super::safety`] and [`super::inputs`] with the BFS
//! verifier so initial-state checks, step safety checks, evaluation errors,
//! and explicit action calls behave identically across `verify`, `sim`, and `trace`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::Serialize;

use crate::syntax::parse_action_call_str;

use super::*;

#[derive(Clone, Debug)]
pub struct SimOptions {
    pub runs: usize,
    pub steps: usize,
    pub seed: u64,
    pub observe: Option<String>,
    pub stop_on_hit: bool,
    pub capture_trace: bool,
    pub req_id: Option<String>,
}

impl Default for SimOptions {
    fn default() -> Self {
        Self {
            runs: 200,
            steps: 50,
            seed: 2026,
            observe: None,
            stop_on_hit: false,
            capture_trace: false,
            req_id: None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ObservationReport {
    pub goal: String,
    pub runs_executed: usize,
    pub observed_runs: usize,
    pub stopped_on_hit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_hit_run: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_hit_step: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SimStep {
    pub action: String,
    pub state: String,
    pub diff: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SimViolation {
    pub run: usize,
    pub step: usize,
    pub code: String,
    pub message: String,
    pub init: String,
    pub trace: Vec<SimStep>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub eval_error: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<(usize, usize)>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SimReport {
    pub machine: String,
    pub runs: usize,
    pub total_steps: usize,
    pub unique_states: usize,
    pub terminals_reached: usize,
    pub seed: u64,
    pub action_hits: BTreeMap<String, usize>,
    pub cost_means: BTreeMap<String, f64>,
    pub violation: Option<SimViolation>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inputs_sampled: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sampled_actions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation: Option<ObservationReport>,
    #[serde(skip)]
    pub captured_trace: Option<Box<record::TraceRecord>>,
}

impl SimReport {
    pub fn has_eval_error(&self) -> bool {
        self.violation.as_ref().is_some_and(|v| v.eval_error)
    }

    pub fn missed_stop_on_hit(&self) -> bool {
        self.observation
            .as_ref()
            .is_some_and(|o| o.stopped_on_hit && o.observed_runs == 0)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BlockedStep {
    pub index: usize,
    pub requested: String,
    pub available: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TraceExtension {
    pub path: Vec<String>,
    pub state: String,
    pub terminal: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct TraceReport {
    pub machine: String,
    pub init: String,
    pub steps: Vec<SimStep>,
    pub completed: bool,
    pub blocked_at: Option<BlockedStep>,
    pub violation: Option<SimViolation>,
    pub extensions: Vec<TraceExtension>,
}

impl TraceReport {
    pub fn has_eval_error(&self) -> bool {
        self.violation.as_ref().is_some_and(|v| v.eval_error)
    }
}

/// Deterministic SplitMix64 PRNG for reproducible simulations.
pub(super) struct Rng(pub(super) u64);

impl Rng {
    pub(super) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    pub(super) fn pick_weighted(&mut self, weights: &[u64]) -> usize {
        let total: u64 = weights.iter().sum();
        if total == 0 {
            return (self.next_u64() as usize) % weights.len();
        }
        let mut r = self.next_u64() % total;
        for (i, &w) in weights.iter().enumerate() {
            if r < w {
                return i;
            }
            r -= w;
        }
        weights.len() - 1
    }
}

pub(super) enum SetupError {
    InitFailure(Box<safety::SafetyFailure>),
    Error(String),
}

pub(super) fn setup_mc<'a>(
    mac: &'a MachineDecl,
    model: &'a SemanticModel,
) -> Result<(Mc<'a>, StateMap), SetupError> {
    let mut fields: Vec<(String, Ty)> = Vec::new();
    for f in &mac.state {
        let ty = model.resolve_type_expr_pure(&f.ty).ok_or_else(|| {
            SetupError::Error(format!("unresolved type for field `{}`", f.name.name))
        })?;
        fields.push((f.name.name.clone(), ty));
    }
    let cfg = mac.verify_cfg.as_ref();

    let (init_state, globals_init) =
        safety::eval_init_state(mac, model, &fields).map_err(SetupError::InitFailure)?;

    let mut thresholds = BTreeSet::new();
    let all_exprs = machine_exprs(mac);
    let uses_enabled = all_exprs.iter().any(|e| expr_uses_call(e, "enabled"));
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

    let input_plans = inputs::build_action_inputs(mac, model, &thresholds)
        .map_err(|d| SetupError::Error(format!("[{}] {}", d.code, d.message)))?;

    let mc = Mc {
        mac,
        model,
        fields,
        ephemeral_init,
        input_plans,
        thresholds,
        max_threads: cfg.and_then(|c| c.threads.map(|(n, _)| n)).unwrap_or(2),
        crashes: cfg.and_then(|c| c.crashes.map(|(b, _)| b)).unwrap_or(false),
        uses_enabled,
        symmetry: SymmetrySpec::default(),
        act_index: mac
            .actions
            .iter()
            .enumerate()
            .map(|(i, a)| (a.name.name.clone(), i))
            .collect(),
    };
    Ok((mc, init_state))
}

pub(super) fn state_diff(before: &StateMap, after: &StateMap) -> Vec<String> {
    let mut diffs = Vec::new();
    for (k, new_v) in after {
        if k == THREADS_KEY {
            continue;
        }
        if let Some(old_v) = before.get(k) {
            if old_v != new_v {
                diffs.push(format!("{k}: {} -> {}", old_v.display(), new_v.display()));
            }
        }
    }
    diffs
}

fn failure_to_sim_violation(
    sf: &safety::SafetyFailure,
    run: usize,
    step: usize,
    init: String,
    trace: Vec<SimStep>,
) -> SimViolation {
    let span = sf.span();
    SimViolation {
        run,
        step,
        code: sf.code().to_string(),
        message: sf.message().to_string(),
        init,
        trace,
        eval_error: sf.is_eval_error(),
        target: Some(sf.target().to_string()),
        span: (span.start != 0 || span.end != 0).then_some((span.start, span.end)),
    }
}

/// Run Monte Carlo random walks through `mac`, verifying invariants, types,
/// `ensure`, `transition` rules, deadlocks, and optional `reachable` observations
/// at every step without perturbing the RNG stream.
pub fn simulate_machine(
    mac: &MachineDecl,
    model: &SemanticModel,
    opts: &SimOptions,
) -> Result<SimReport, String> {
    let observed_goal = if let Some(goal_name) = &opts.observe {
        let matches: Vec<_> = mac
            .reachables
            .iter()
            .filter(|g| g.name.name == *goal_name)
            .collect();
        if matches.is_empty() {
            return Err(format!(
                "machine `{}` has no `reachable` goal named `{goal_name}`",
                mac.name.name
            ));
        }
        if matches.len() > 1 {
            return Err(format!(
                "machine `{}` declares duplicate `reachable` goal `{goal_name}`",
                mac.name.name
            ));
        }
        Some(matches[0])
    } else {
        if opts.stop_on_hit {
            return Err("`--stop-on-hit` requires `--observe NAME`".into());
        }
        None
    };

    let action_hits_init: BTreeMap<String, usize> = mac
        .actions
        .iter()
        .map(|a| (a.name.name.clone(), 0usize))
        .collect();

    let base_sim_opts = |run: usize| record::TraceOptions {
        seed: Some(opts.seed.to_string()),
        run: Some(run),
        goal: opts.observe.clone(),
        ..Default::default()
    };

    let (mc, init_state) = match setup_mc(mac, model) {
        Ok(pair) => pair,
        Err(SetupError::InitFailure(sf)) => {
            let captured = opts.capture_trace.then(|| {
                Box::new(record::build_init_failure_record(
                    mac,
                    &BTreeMap::new(),
                    opts.req_id.clone(),
                    "sim",
                    base_sim_opts(1),
                    record::safety_failure_to_outcome(&sf),
                ))
            });
            return Ok(SimReport {
                machine: mac.name.name.clone(),
                runs: 0,
                total_steps: 0,
                unique_states: 0,
                terminals_reached: 0,
                seed: opts.seed,
                action_hits: action_hits_init,
                cost_means: BTreeMap::new(),
                violation: Some(failure_to_sim_violation(
                    &sf,
                    1,
                    0,
                    "{ <init failed> }".into(),
                    Vec::new(),
                )),
                inputs_sampled: false,
                sampled_actions: Vec::new(),
                observation: None,
                captured_trace: captured,
            });
        }
        Err(SetupError::Error(msg)) => return Err(msg),
    };

    let inputs_sampled = !mc.all_inputs_complete();
    let sampled_actions: Vec<String> = mc
        .input_plans
        .iter()
        .filter(|p| !p.complete)
        .map(|p| p.action.clone())
        .collect();

    let init_str = fmt_state(&init_state);
    let init_typed = opts
        .capture_trace
        .then(|| record::state_to_typed(&init_state));
    let mut rng = Rng(opts.seed);
    let mut visited: BTreeSet<StateMap> = BTreeSet::new();
    visited.insert(init_state.clone());

    let mut action_hits = action_hits_init;
    let mut cost_totals: BTreeMap<String, f64> = mac
        .actions
        .iter()
        .flat_map(|a| a.costs.iter().map(|(c, _, _)| (c.name.clone(), 0.0)))
        .collect();

    let cfg = mac.verify_cfg.as_ref();
    let check_deadlocks = cfg
        .and_then(|c| c.deadlocks.map(|(b, _)| b))
        .unwrap_or(mac.terminal.is_some());
    let check_blocked = cfg
        .and_then(|c| c.deadlocks.map(|(b, _)| b))
        .unwrap_or(true);

    let mut total_steps = 0usize;
    let mut terminals_reached = 0usize;
    let mut observed_runs = 0usize;
    let mut first_hit_run: Option<usize> = None;
    let mut first_hit_step: Option<usize> = None;
    let mut first_hit_trace: Option<Box<record::TraceRecord>> = None;

    let make_record = |run: usize,
                       rec_steps: Vec<record::RecordedStep>,
                       outcome: record::TraceOutcome|
     -> Option<Box<record::TraceRecord>> {
        init_typed.as_ref().map(|initial| {
            Box::new(record::TraceRecord {
                schema: record::TRACE_SCHEMA_V1.to_string(),
                source: "sim".to_string(),
                machine: mac.name.name.clone(),
                req_id: opts.req_id.clone(),
                spec_digest: String::new(),
                tool_version: env!("CARGO_PKG_VERSION").to_string(),
                generator_version: record::GENERATOR_VERSION.to_string(),
                options: base_sim_opts(run),
                initial: initial.clone(),
                steps: rec_steps,
                outcome,
            })
        })
    };

    let make_obs_report = |runs_executed: usize,
                           observed_runs: usize,
                           first_hit_run: Option<usize>,
                           first_hit_step: Option<usize>| {
        observed_goal.map(|g| ObservationReport {
            goal: g.name.name.clone(),
            runs_executed,
            observed_runs,
            stopped_on_hit: opts.stop_on_hit,
            first_hit_run,
            first_hit_step,
        })
    };

    // Check init state invariants & plain `always` properties first (violation takes priority over observation).
    if let Err(sf) = safety::check_init_safety(&mc, &init_state) {
        let captured = make_record(1, Vec::new(), record::safety_failure_to_outcome(&sf));
        return Ok(SimReport {
            machine: mac.name.name.clone(),
            runs: 0,
            total_steps: 0,
            unique_states: 1,
            terminals_reached: 0,
            seed: opts.seed,
            action_hits,
            cost_means: BTreeMap::new(),
            violation: Some(failure_to_sim_violation(&sf, 1, 0, init_str, Vec::new())),
            inputs_sampled,
            sampled_actions,
            observation: make_obs_report(0, 0, None, None),
            captured_trace: captured,
        });
    }

    let mut runs_executed = 0usize;
    for run_idx in 1..=opts.runs {
        runs_executed = run_idx;
        let mut cur = init_state.clone();
        let mut trace = Vec::new();
        let mut rec_steps: Vec<record::RecordedStep> = Vec::new();
        let mut hit_this_run = false;

        // Evaluate observation at step 0 (initial state), without touching RNG.
        if let Some(goal) = observed_goal {
            match mc.eval_pred_in(&goal.expr, &cur) {
                Ok(true) => {
                    hit_this_run = true;
                    observed_runs += 1;
                    if first_hit_run.is_none() {
                        first_hit_run = Some(run_idx);
                        first_hit_step = Some(0);
                        first_hit_trace = make_record(
                            run_idx,
                            Vec::new(),
                            record::TraceOutcome::GoalReached {
                                goal: goal.name.name.clone(),
                            },
                        );
                    }
                    if opts.stop_on_hit {
                        break;
                    }
                }
                Ok(false) => {}
                Err(msg) => {
                    let sp = goal.expr.span();
                    let span = (sp.start != 0 || sp.end != 0).then_some((sp.start, sp.end));
                    let outcome = record::TraceOutcome::EvalError {
                        code: "E0541".into(),
                        message: msg.clone(),
                        target: Some(goal.name.name.clone()),
                        span,
                    };
                    let captured = make_record(run_idx, rec_steps, outcome);
                    return Ok(SimReport {
                        machine: mac.name.name.clone(),
                        runs: run_idx,
                        total_steps,
                        unique_states: visited.len(),
                        terminals_reached,
                        seed: opts.seed,
                        action_hits,
                        cost_means: BTreeMap::new(),
                        violation: Some(SimViolation {
                            run: run_idx,
                            step: 0,
                            code: "E0541".into(),
                            message: msg,
                            init: init_str,
                            trace,
                            eval_error: true,
                            target: Some(goal.name.name.clone()),
                            span,
                        }),
                        inputs_sampled,
                        sampled_actions,
                        observation: make_obs_report(
                            run_idx,
                            observed_runs,
                            first_hit_run,
                            first_hit_step,
                        ),
                        captured_trace: captured,
                    });
                }
            }
        }

        let mut stopped_run_on_hit = false;
        for step_idx in 1..=opts.steps {
            let is_term = match safety::eval_terminal(&mc, &cur) {
                Ok(b) => b,
                Err(sf) => {
                    let captured =
                        make_record(run_idx, rec_steps, record::safety_failure_to_outcome(&sf));
                    return Ok(SimReport {
                        machine: mac.name.name.clone(),
                        runs: run_idx,
                        total_steps,
                        unique_states: visited.len(),
                        terminals_reached,
                        seed: opts.seed,
                        action_hits,
                        cost_means: BTreeMap::new(),
                        violation: Some(failure_to_sim_violation(
                            &sf,
                            run_idx,
                            step_idx - 1,
                            init_str,
                            trace,
                        )),
                        inputs_sampled,
                        sampled_actions,
                        observation: make_obs_report(
                            run_idx,
                            observed_runs,
                            first_hit_run,
                            first_hit_step,
                        ),
                        captured_trace: captured,
                    });
                }
            };
            if is_term {
                terminals_reached += 1;
                break;
            }
            let (succs, _) = match mc.successors(&cur, Mode::Interleaved) {
                Ok(r) => r,
                Err((e, act, args, kind)) => {
                    let label = mc.edge_label(act, &args, &[], kind);
                    trace.push(SimStep {
                        action: label.clone(),
                        state: fmt_state(&cur),
                        diff: Vec::new(),
                    });
                    if opts.capture_trace {
                        rec_steps.push(record::RecordedStep {
                            kind: kind.into(),
                            action: mac.actions[act].name.name.clone(),
                            args: args
                                .iter()
                                .map(|(k, v)| record::NamedTypedVal {
                                    name: k.clone(),
                                    value: record::TypedVal::from_val(v),
                                })
                                .collect(),
                            choices: Vec::new(),
                            state: None,
                            label: Some(label),
                        });
                    }
                    let span = (e.span.start != 0 || e.span.end != 0)
                        .then_some((e.span.start, e.span.end));
                    let captured = make_record(
                        run_idx,
                        rec_steps,
                        record::TraceOutcome::EvalError {
                            code: e.code.into(),
                            message: e.msg.clone(),
                            target: Some(mac.actions[act].name.name.clone()),
                            span,
                        },
                    );
                    return Ok(SimReport {
                        machine: mac.name.name.clone(),
                        runs: run_idx,
                        total_steps,
                        unique_states: visited.len(),
                        terminals_reached,
                        seed: opts.seed,
                        action_hits,
                        cost_means: BTreeMap::new(),
                        violation: Some(SimViolation {
                            run: run_idx,
                            step: step_idx,
                            code: e.code.into(),
                            message: e.msg,
                            init: init_str,
                            trace,
                            eval_error: true,
                            target: Some(mac.actions[act].name.name.clone()),
                            span,
                        }),
                        inputs_sampled,
                        sampled_actions,
                        observation: make_obs_report(
                            run_idx,
                            observed_runs,
                            first_hit_run,
                            first_hit_step,
                        ),
                        captured_trace: captured,
                    });
                }
            };
            let has_progress = succs.iter().any(|s| !s.kind.is_crash());
            if !has_progress {
                if inputs_sampled {
                    let mut indeterminate = false;
                    for ai in 0..mac.actions.len() {
                        if mc.input_plans[ai].complete {
                            continue;
                        }
                        match inputs::probe_action_enabled(&mc, &cur, ai, Mode::Interleaved) {
                            Ok(inputs::EnabledProbe::Enabled)
                            | Ok(inputs::EnabledProbe::Unknown) => {
                                indeterminate = true;
                                break;
                            }
                            Ok(inputs::EnabledProbe::Disabled) => {}
                            Err(e) => {
                                let span = (e.span.start != 0 || e.span.end != 0)
                                    .then_some((e.span.start, e.span.end));
                                let captured = make_record(
                                    run_idx,
                                    rec_steps,
                                    record::TraceOutcome::EvalError {
                                        code: e.code.into(),
                                        message: e.msg.clone(),
                                        target: Some(mac.actions[ai].name.name.clone()),
                                        span,
                                    },
                                );
                                return Ok(SimReport {
                                    machine: mac.name.name.clone(),
                                    runs: run_idx,
                                    total_steps,
                                    unique_states: visited.len(),
                                    terminals_reached,
                                    seed: opts.seed,
                                    action_hits,
                                    cost_means: BTreeMap::new(),
                                    violation: Some(SimViolation {
                                        run: run_idx,
                                        step: step_idx,
                                        code: e.code.into(),
                                        message: e.msg,
                                        init: init_str,
                                        trace,
                                        eval_error: true,
                                        target: Some(mac.actions[ai].name.name.clone()),
                                        span,
                                    }),
                                    inputs_sampled,
                                    sampled_actions,
                                    observation: make_obs_report(
                                        run_idx,
                                        observed_runs,
                                        first_hit_run,
                                        first_hit_step,
                                    ),
                                    captured_trace: captured,
                                });
                            }
                        }
                    }
                    if indeterminate {
                        break;
                    }
                }
                let threads = threads_of(&cur);
                if !threads.is_empty() && check_blocked {
                    let msg = format!(
                        "deadlock: {} running thread(s) can never continue",
                        threads.len()
                    );
                    let captured = make_record(
                        run_idx,
                        rec_steps,
                        record::TraceOutcome::Violation {
                            code: "E0535".into(),
                            message: msg.clone(),
                            target: Some(mac.name.name.clone()),
                            span: None,
                        },
                    );
                    return Ok(SimReport {
                        machine: mac.name.name.clone(),
                        runs: run_idx,
                        total_steps,
                        unique_states: visited.len(),
                        terminals_reached,
                        seed: opts.seed,
                        action_hits,
                        cost_means: BTreeMap::new(),
                        violation: Some(SimViolation {
                            run: run_idx,
                            step: step_idx,
                            code: "E0535".into(),
                            message: msg,
                            init: init_str,
                            trace,
                            eval_error: false,
                            target: Some(mac.name.name.clone()),
                            span: None,
                        }),
                        inputs_sampled,
                        sampled_actions,
                        observation: make_obs_report(
                            run_idx,
                            observed_runs,
                            first_hit_run,
                            first_hit_step,
                        ),
                        captured_trace: captured,
                    });
                }
                if check_deadlocks && !is_term {
                    let msg = "deadlock in non-terminal state".to_string();
                    let captured = make_record(
                        run_idx,
                        rec_steps,
                        record::TraceOutcome::Violation {
                            code: "E0535".into(),
                            message: msg.clone(),
                            target: Some(mac.name.name.clone()),
                            span: None,
                        },
                    );
                    return Ok(SimReport {
                        machine: mac.name.name.clone(),
                        runs: run_idx,
                        total_steps,
                        unique_states: visited.len(),
                        terminals_reached,
                        seed: opts.seed,
                        action_hits,
                        cost_means: BTreeMap::new(),
                        violation: Some(SimViolation {
                            run: run_idx,
                            step: step_idx,
                            code: "E0535".into(),
                            message: msg,
                            init: init_str,
                            trace,
                            eval_error: false,
                            target: Some(mac.name.name.clone()),
                            span: None,
                        }),
                        inputs_sampled,
                        sampled_actions,
                        observation: make_obs_report(
                            run_idx,
                            observed_runs,
                            first_hit_run,
                            first_hit_step,
                        ),
                        captured_trace: captured,
                    });
                }
                break;
            }

            let weights: Vec<u64> = succs
                .iter()
                .map(|s| {
                    if s.kind.is_crash() {
                        1
                    } else {
                        mac.actions[s.act].weight.map(|(w, _)| w).unwrap_or(1)
                    }
                })
                .collect();
            let chosen = &succs[rng.pick_weighted(&weights)];
            let label = mc.edge_label(chosen.act, &chosen.args, &chosen.choices, chosen.kind);
            let diff = state_diff(&cur, &chosen.next);
            total_steps += 1;
            if matches!(chosen.kind, EdgeKind::Atomic | EdgeKind::Start) {
                *action_hits
                    .entry(mac.actions[chosen.act].name.name.clone())
                    .or_insert(0) += 1;
            }
            if !chosen.kind.is_crash() {
                for (cname, cval, _) in &mac.actions[chosen.act].costs {
                    if let Some(slot) = cost_totals.get_mut(&cname.name) {
                        *slot += *cval as f64;
                    }
                }
            }
            trace.push(SimStep {
                action: label.clone(),
                state: fmt_state(&chosen.next),
                diff,
            });
            if opts.capture_trace {
                let act_name = if chosen.kind == EdgeKind::NodeCrash {
                    "node_crash".to_string()
                } else {
                    mac.actions[chosen.act].name.name.clone()
                };
                rec_steps.push(record::RecordedStep {
                    kind: chosen.kind.into(),
                    action: act_name,
                    args: chosen
                        .args
                        .iter()
                        .map(|(k, v)| record::NamedTypedVal {
                            name: k.clone(),
                            value: record::TypedVal::from_val(v),
                        })
                        .collect(),
                    choices: chosen
                        .choices
                        .iter()
                        .map(|(k, v)| record::NamedTypedVal {
                            name: k.clone(),
                            value: record::TypedVal::from_val(v),
                        })
                        .collect(),
                    state: Some(record::state_to_typed(&chosen.next)),
                    label: Some(label),
                });
            }

            // Safety violation ALWAYS takes priority over an observation hit on the same state.
            if let Err(sf) = safety::check_step_safety(&mc, &cur, chosen, step_idx) {
                let captured =
                    make_record(run_idx, rec_steps, record::safety_failure_to_outcome(&sf));
                return Ok(SimReport {
                    machine: mac.name.name.clone(),
                    runs: run_idx,
                    total_steps,
                    unique_states: visited.len(),
                    terminals_reached,
                    seed: opts.seed,
                    action_hits,
                    cost_means: BTreeMap::new(),
                    violation: Some(failure_to_sim_violation(
                        &sf, run_idx, step_idx, init_str, trace,
                    )),
                    inputs_sampled,
                    sampled_actions,
                    observation: make_obs_report(
                        run_idx,
                        observed_runs,
                        first_hit_run,
                        first_hit_step,
                    ),
                    captured_trace: captured,
                });
            }

            cur = chosen.next.clone();
            visited.insert(cur.clone());

            // Evaluate observation after safety succeeded, without consuming RNG.
            if let Some(goal) = observed_goal {
                if !hit_this_run {
                    match mc.eval_pred_in(&goal.expr, &cur) {
                        Ok(true) => {
                            hit_this_run = true;
                            observed_runs += 1;
                            if first_hit_run.is_none() {
                                first_hit_run = Some(run_idx);
                                first_hit_step = Some(step_idx);
                                first_hit_trace = make_record(
                                    run_idx,
                                    rec_steps.clone(),
                                    record::TraceOutcome::GoalReached {
                                        goal: goal.name.name.clone(),
                                    },
                                );
                            }
                            if opts.stop_on_hit {
                                stopped_run_on_hit = true;
                                break;
                            }
                        }
                        Ok(false) => {}
                        Err(msg) => {
                            let sp = goal.expr.span();
                            let span = (sp.start != 0 || sp.end != 0).then_some((sp.start, sp.end));
                            let captured = make_record(
                                run_idx,
                                rec_steps,
                                record::TraceOutcome::EvalError {
                                    code: "E0541".into(),
                                    message: msg.clone(),
                                    target: Some(goal.name.name.clone()),
                                    span,
                                },
                            );
                            return Ok(SimReport {
                                machine: mac.name.name.clone(),
                                runs: run_idx,
                                total_steps,
                                unique_states: visited.len(),
                                terminals_reached,
                                seed: opts.seed,
                                action_hits,
                                cost_means: BTreeMap::new(),
                                violation: Some(SimViolation {
                                    run: run_idx,
                                    step: step_idx,
                                    code: "E0541".into(),
                                    message: msg,
                                    init: init_str,
                                    trace,
                                    eval_error: true,
                                    target: Some(goal.name.name.clone()),
                                    span,
                                }),
                                inputs_sampled,
                                sampled_actions,
                                observation: make_obs_report(
                                    run_idx,
                                    observed_runs,
                                    first_hit_run,
                                    first_hit_step,
                                ),
                                captured_trace: captured,
                            });
                        }
                    }
                }
            }
        }
        if stopped_run_on_hit {
            break;
        }
    }

    let denom = runs_executed.max(1) as f64;
    let cost_means = cost_totals
        .into_iter()
        .map(|(k, v)| (k, v / denom))
        .collect();

    Ok(SimReport {
        machine: mac.name.name.clone(),
        runs: runs_executed,
        total_steps,
        unique_states: visited.len(),
        terminals_reached,
        seed: opts.seed,
        action_hits,
        cost_means,
        violation: None,
        inputs_sampled,
        sampled_actions,
        observation: make_obs_report(runs_executed, observed_runs, first_hit_run, first_hit_step),
        captured_trace: first_hit_trace,
    })
}

/// Replay a user-supplied list of step labels against `mac`, checking initial-state
/// and per-step safety via [`super::safety`], evaluating explicit calls directly
/// via [`super::inputs`], and optionally exploring `extend` steps beyond the final state.
pub fn run_guided_trace(
    mac: &MachineDecl,
    model: &SemanticModel,
    wanted: &[String],
    extend: usize,
) -> Result<TraceReport, String> {
    let (mc, init_state) = match setup_mc(mac, model) {
        Ok(pair) => pair,
        Err(SetupError::InitFailure(sf)) => {
            return Ok(TraceReport {
                machine: mac.name.name.clone(),
                init: "{ <init failed> }".into(),
                steps: Vec::new(),
                completed: false,
                blocked_at: None,
                violation: Some(failure_to_sim_violation(
                    &sf,
                    1,
                    0,
                    "{ <init failed> }".into(),
                    Vec::new(),
                )),
                extensions: Vec::new(),
            });
        }
        Err(SetupError::Error(msg)) => return Err(msg),
    };
    let init_str = fmt_state(&init_state);

    // Always verify initial-state safety and terminal predicate (step 0) before executing any step.
    if let Err(sf) = safety::check_init_safety(&mc, &init_state)
        .and_then(|()| safety::eval_terminal(&mc, &init_state).map(|_| ()))
    {
        return Ok(TraceReport {
            machine: mac.name.name.clone(),
            init: init_str.clone(),
            steps: Vec::new(),
            completed: false,
            blocked_at: None,
            violation: Some(failure_to_sim_violation(&sf, 1, 0, init_str, Vec::new())),
            extensions: Vec::new(),
        });
    }

    let mut cur = init_state;
    let mut steps = Vec::new();
    let mut blocked_at = None;
    let mut violation = None;

    for (idx, req) in wanted.iter().enumerate() {
        let req_norm = req.trim();

        // If the step is an explicit call like `pick(x: 8)` or `deposit(amount: 2500)`,
        // evaluate it directly without depending on exploration sample candidates.
        let chosen_owned: Option<Succ> = match parse_action_call_str(req_norm) {
            Ok(Some(parsed_call)) => {
                match inputs::execute_explicit_call_exprs(
                    &mc,
                    &cur,
                    &parsed_call.action,
                    &parsed_call.args,
                    &parsed_call.choices,
                    Mode::Interleaved,
                ) {
                    Ok(inputs::ExplicitCallResult::Enabled(mut succs)) => Some(succs.remove(0)),
                    Ok(inputs::ExplicitCallResult::Blocked(_)) => {
                        let available = mc
                            .successors(&cur, Mode::Interleaved)
                            .map(|(ss, _)| {
                                ss.iter()
                                    .map(|s| mc.edge_label(s.act, &s.args, &s.choices, s.kind))
                                    .collect()
                            })
                            .unwrap_or_default();
                        blocked_at = Some(BlockedStep {
                            index: idx + 1,
                            requested: req_norm.to_string(),
                            available,
                        });
                        break;
                    }
                    Ok(inputs::ExplicitCallResult::InvalidCall(msg)) => {
                        violation = Some(SimViolation {
                            run: 1,
                            step: idx + 1,
                            code: "E0530".into(),
                            message: msg,
                            init: init_str.clone(),
                            trace: steps.clone(),
                            eval_error: true,
                            target: Some(parsed_call.action),
                            span: None,
                        });
                        break;
                    }
                    Err(e) => {
                        violation = Some(SimViolation {
                            run: 1,
                            step: idx + 1,
                            code: e.code.into(),
                            message: e.msg,
                            init: init_str.clone(),
                            trace: steps.clone(),
                            eval_error: true,
                            target: Some(parsed_call.action),
                            span: (e.span.start != 0 || e.span.end != 0)
                                .then_some((e.span.start, e.span.end)),
                        });
                        break;
                    }
                }
            }
            Ok(None) => None,
            Err(parse_err) => {
                violation = Some(SimViolation {
                    run: 1,
                    step: idx + 1,
                    code: "E0530".into(),
                    message: parse_err,
                    init: init_str.clone(),
                    trace: steps.clone(),
                    eval_error: true,
                    target: None,
                    span: None,
                });
                break;
            }
        };

        let chosen = if let Some(s) = chosen_owned {
            s
        } else {
            let (mut succs, _) = match mc.successors(&cur, Mode::Interleaved) {
                Ok(r) => r,
                Err((e, act, _, _)) => {
                    violation = Some(SimViolation {
                        run: 1,
                        step: idx + 1,
                        code: e.code.into(),
                        message: e.msg,
                        init: init_str.clone(),
                        trace: steps.clone(),
                        eval_error: true,
                        target: Some(mac.actions[act].name.name.clone()),
                        span: (e.span.start != 0 || e.span.end != 0)
                            .then_some((e.span.start, e.span.end)),
                    });
                    break;
                }
            };
            let labels: Vec<String> = succs
                .iter()
                .map(|s| mc.edge_label(s.act, &s.args, &s.choices, s.kind))
                .collect();

            // Match exact label first, then whitespace-normalized, then prefix
            // (e.g. `deposit` matches `deposit(amount: 100)`).
            let matched = labels
                .iter()
                .position(|l| l == req_norm)
                .or_else(|| {
                    let norm = req_norm.replace(' ', "");
                    labels.iter().position(|l| l.replace(' ', "") == norm)
                })
                .or_else(|| labels.iter().position(|l| l.starts_with(req_norm)));

            let Some(pos) = matched else {
                blocked_at = Some(BlockedStep {
                    index: idx + 1,
                    requested: req_norm.to_string(),
                    available: labels,
                });
                break;
            };
            succs.swap_remove(pos)
        };

        let label = mc.edge_label(chosen.act, &chosen.args, &chosen.choices, chosen.kind);
        let diff = state_diff(&cur, &chosen.next);
        steps.push(SimStep {
            action: label,
            state: fmt_state(&chosen.next),
            diff,
        });
        if let Err(sf) = safety::check_step_safety(&mc, &cur, &chosen, idx + 1) {
            violation = Some(failure_to_sim_violation(
                &sf,
                1,
                idx + 1,
                init_str.clone(),
                steps.clone(),
            ));
            cur = chosen.next;
            break;
        }
        cur = chosen.next;
    }

    let completed = blocked_at.is_none() && violation.is_none();
    let mut extensions = Vec::new();
    if completed && extend > 0 {
        let mut queue: VecDeque<(StateMap, Vec<String>)> = VecDeque::from([(cur, Vec::new())]);
        let mut seen: BTreeSet<(StateMap, usize)> = BTreeSet::new();
        while let Some((st, path)) = queue.pop_front() {
            if path.len() >= extend {
                continue;
            }
            let (succs, _) = match mc.successors(&st, Mode::Interleaved) {
                Ok(r) => r,
                Err((e, act, _, _)) => {
                    violation = Some(SimViolation {
                        run: 1,
                        step: steps.len() + path.len() + 1,
                        code: e.code.into(),
                        message: e.msg,
                        init: init_str.clone(),
                        trace: steps.clone(),
                        eval_error: true,
                        target: Some(mac.actions[act].name.name.clone()),
                        span: (e.span.start != 0 || e.span.end != 0)
                            .then_some((e.span.start, e.span.end)),
                    });
                    break;
                }
            };
            for s in succs {
                let lbl = mc.edge_label(s.act, &s.args, &s.choices, s.kind);
                let mut next_path = path.clone();
                next_path.push(lbl);
                let is_term = match safety::eval_terminal(&mc, &s.next) {
                    Ok(b) => b,
                    Err(sf) => {
                        violation = Some(failure_to_sim_violation(
                            &sf,
                            1,
                            steps.len() + next_path.len(),
                            init_str.clone(),
                            steps.clone(),
                        ));
                        break;
                    }
                };
                extensions.push(TraceExtension {
                    path: next_path.clone(),
                    state: fmt_state(&s.next),
                    terminal: is_term,
                });
                if extensions.len() >= 128 {
                    break;
                }
                if next_path.len() < extend && seen.insert((s.next.clone(), next_path.len())) {
                    queue.push_back((s.next, next_path));
                }
            }
            if violation.is_some() || extensions.len() >= 128 {
                break;
            }
        }
    }

    let completed = blocked_at.is_none() && violation.is_none();
    Ok(TraceReport {
        machine: mac.name.name.clone(),
        init: init_str,
        steps,
        completed,
        blocked_at,
        violation,
        extensions,
    })
}

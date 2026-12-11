//! Monte Carlo simulation (`meta sim`) and guided trace execution (`meta trace`)
//! for `machine` specs.
//!
//! Inspired by FizzBee's simulation (`-x --max_runs --seed`) and guided trace
//! (`--trace` / `--trace-extend`) workflows. Simulation explores randomized
//! runs on arbitrarily large state spaces without building the full BFS graph;
//! guided traces replay a concrete scenario step by step, displaying field
//! diffs, verifying every invariant/type/transition rule, and optionally
//! fanning out `N` steps ahead (`--extend N`) to show what is enabled next.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::Serialize;

use super::*;

#[derive(Clone, Debug)]
pub struct SimOptions {
    pub runs: usize,
    pub steps: usize,
    pub seed: u64,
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

/// Deterministic SplitMix64 PRNG for reproducible simulations.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    fn pick_weighted(&mut self, weights: &[u64]) -> usize {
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

fn setup_mc<'a>(
    mac: &'a MachineDecl,
    model: &'a SemanticModel,
) -> Result<(Mc<'a>, StateMap), String> {
    let mut fields: Vec<(String, Ty)> = Vec::new();
    for f in &mac.state {
        let ty = model
            .resolve_type_expr_pure(&f.ty)
            .ok_or_else(|| format!("unresolved type for field `{}`", f.name.name))?;
        fields.push((f.name.name.clone(), ty));
    }
    let concurrent = mac.actions.iter().any(ActionDecl::is_multi_step);
    let cfg = mac.verify_cfg.as_ref();

    let empty_ctx = EvalCtx::new(model);
    let mut init_state = BTreeMap::new();
    for (fname, fexpr) in &mac.init {
        let v = eval_expr(fexpr, &empty_ctx).map_err(|e| e.message)?;
        init_state.insert(fname.name.clone(), v);
    }
    let globals_init = init_state.clone();
    if concurrent {
        init_state.insert(THREADS_KEY.into(), Val::List(Vec::new()));
    }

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

    let mut arg_tuples: Vec<Vec<ArgList>> = Vec::with_capacity(mac.actions.len());
    for act in &mac.actions {
        let mut param_domains = Vec::new();
        for p in &act.params {
            let pty = model
                .resolve_type_expr_pure(&p.ty)
                .ok_or_else(|| format!("unresolved parameter type `{}`", p.name.name))?;
            let mut vals = sample_type_domain(&pty, model, &thresholds);
            if vals.len() > 8 {
                vals = subsample_keeping_edges(&vals, 8);
            }
            param_domains.push((p.name.name.clone(), vals));
        }
        arg_tuples.push(cartesian_args(&param_domains, 64));
    }

    let mc = Mc {
        mac,
        model,
        fields,
        ephemeral_init,
        arg_tuples,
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

fn state_diff(before: &StateMap, after: &StateMap) -> Vec<String> {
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

fn check_step_safety(mc: &Mc<'_>, cur: &StateMap, succ: &Succ) -> Option<(&'static str, String)> {
    let decl = &mc.mac.actions[succ.act];
    for (fname, fty) in &mc.fields {
        let Some(fv) = succ.next.get(fname) else {
            continue;
        };
        if !satisfies_type(fv, fty, mc.model).unwrap_or(false) {
            return Some((
                "E0532",
                format!(
                    "action `{}` produced `{fname} = {}`, violating refinement type `{}`",
                    decl.name.name,
                    fv.display(),
                    fty.display()
                ),
            ));
        }
    }
    if succ.kind == EdgeKind::Atomic && !decl.is_multi_step() {
        if let Some(ens) = &decl.ensure {
            if matches!(
                eval_action_expr(ens, cur, &succ.args, Some(&succ.next), mc.model),
                Ok(Val::Bool(false))
            ) {
                return Some((
                    "E0533",
                    format!(
                        "action `{}` violated its `ensure` postcondition",
                        decl.name.name
                    ),
                ));
            }
        }
    }
    for (name, expr, what) in safety_props(mc.mac) {
        if matches!(mc.eval_pred_in(expr, &succ.next), Ok(false)) {
            return Some((
                "E0534",
                format!("{what} `{name}` violated in machine `{}`", mc.mac.name.name),
            ));
        }
    }
    if !mc.mac.transitions.is_empty() {
        let pre = globals_of(cur);
        if pre != globals_of(&succ.next) {
            for rule in &mc.mac.transitions {
                let mut vars = succ.next.clone();
                vars.insert("old".into(), Val::Record(pre.clone()));
                let ctx = EvalCtx::with_vars(mc.model, vars);
                if matches!(eval_expr(&rule.expr, &ctx), Ok(Val::Bool(false))) {
                    return Some((
                        "E0538",
                        format!(
                            "transition rule `{}` broken by `{}` in machine `{}`",
                            rule.name.name, decl.name.name, mc.mac.name.name
                        ),
                    ));
                }
            }
        }
    }
    None
}

/// Run Monte Carlo random walks through `mac`, verifying invariants, types,
/// `ensure`, `transition` rules, and deadlocks at every step.
pub fn simulate_machine(
    mac: &MachineDecl,
    model: &SemanticModel,
    opts: &SimOptions,
) -> Result<SimReport, String> {
    let (mc, init_state) = setup_mc(mac, model)?;
    let init_str = fmt_state(&init_state);
    let mut rng = Rng(opts.seed);
    let mut visited: BTreeSet<StateMap> = BTreeSet::new();
    visited.insert(init_state.clone());

    let mut action_hits: BTreeMap<String, usize> = mac
        .actions
        .iter()
        .map(|a| (a.name.name.clone(), 0usize))
        .collect();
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

    // Check init state invariants first.
    for (name, expr, what) in safety_props(mac) {
        if matches!(mc.eval_pred_in(expr, &init_state), Ok(false)) {
            return Ok(SimReport {
                machine: mac.name.name.clone(),
                runs: 0,
                total_steps: 0,
                unique_states: 1,
                terminals_reached: 0,
                seed: opts.seed,
                action_hits,
                cost_means: BTreeMap::new(),
                violation: Some(SimViolation {
                    run: 1,
                    step: 0,
                    code: "E0531".into(),
                    message: format!("{what} `{name}` is violated in `init`"),
                    init: init_str,
                    trace: Vec::new(),
                }),
            });
        }
    }

    for run_idx in 1..=opts.runs {
        let mut cur = init_state.clone();
        let mut trace = Vec::new();
        for step_idx in 1..=opts.steps {
            let is_term = mac
                .terminal
                .as_ref()
                .is_some_and(|t| mc.eval_pred_in(t, &cur).unwrap_or(false));
            if is_term {
                terminals_reached += 1;
                break;
            }
            let (succs, _) = match mc.successors(&cur, Mode::Interleaved) {
                Ok(r) => r,
                Err((e, act, args, kind)) => {
                    let label = mc.edge_label(act, &args, &[], kind);
                    trace.push(SimStep {
                        action: label,
                        state: fmt_state(&cur),
                        diff: Vec::new(),
                    });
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
                        }),
                    });
                }
            };
            let has_progress = succs.iter().any(|s| !s.kind.is_crash());
            if !has_progress {
                let threads = threads_of(&cur);
                if !threads.is_empty() && check_blocked {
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
                            message: format!(
                                "deadlock: {} running thread(s) can never continue",
                                threads.len()
                            ),
                            init: init_str,
                            trace,
                        }),
                    });
                }
                if check_deadlocks && !is_term {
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
                            message: "deadlock in non-terminal state".into(),
                            init: init_str,
                            trace,
                        }),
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
                action: label,
                state: fmt_state(&chosen.next),
                diff,
            });
            if let Some((code, msg)) = check_step_safety(&mc, &cur, chosen) {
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
                        code: code.into(),
                        message: msg,
                        init: init_str,
                        trace,
                    }),
                });
            }
            cur = chosen.next.clone();
            visited.insert(cur.clone());
        }
    }

    let denom = opts.runs.max(1) as f64;
    let cost_means = cost_totals
        .into_iter()
        .map(|(k, v)| (k, v / denom))
        .collect();

    Ok(SimReport {
        machine: mac.name.name.clone(),
        runs: opts.runs,
        total_steps,
        unique_states: visited.len(),
        terminals_reached,
        seed: opts.seed,
        action_hits,
        cost_means,
        violation: None,
    })
}

/// Replay a user-supplied list of step labels against `mac`, checking safety on
/// every step, and optionally exploring `extend` steps beyond the final state.
pub fn run_guided_trace(
    mac: &MachineDecl,
    model: &SemanticModel,
    wanted: &[String],
    extend: usize,
) -> Result<TraceReport, String> {
    let (mc, init_state) = setup_mc(mac, model)?;
    let init_str = fmt_state(&init_state);
    let mut cur = init_state;
    let mut steps = Vec::new();
    let mut blocked_at = None;
    let mut violation = None;

    for (idx, req) in wanted.iter().enumerate() {
        let req_norm = req.trim();
        let (succs, _) = mc
            .successors(&cur, Mode::Interleaved)
            .map_err(|(e, _, _, _)| e.msg)?;
        let labels: Vec<String> = succs
            .iter()
            .map(|s| mc.edge_label(s.act, &s.args, &s.choices, s.kind))
            .collect();

        // Match exact label first, then prefix (e.g. `deposit` matches `deposit(amount: 100)`).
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

        let chosen = &succs[pos];
        let diff = state_diff(&cur, &chosen.next);
        steps.push(SimStep {
            action: labels[pos].clone(),
            state: fmt_state(&chosen.next),
            diff,
        });
        if let Some((code, msg)) = check_step_safety(&mc, &cur, chosen) {
            violation = Some(SimViolation {
                run: 1,
                step: idx + 1,
                code: code.into(),
                message: msg,
                init: init_str.clone(),
                trace: steps.clone(),
            });
            cur = chosen.next.clone();
            break;
        }
        cur = chosen.next.clone();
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
            let Ok((succs, _)) = mc.successors(&st, Mode::Interleaved) else {
                continue;
            };
            for s in succs {
                let lbl = mc.edge_label(s.act, &s.args, &s.choices, s.kind);
                let mut next_path = path.clone();
                next_path.push(lbl);
                let is_term = mac
                    .terminal
                    .as_ref()
                    .is_some_and(|t| mc.eval_pred_in(t, &s.next).unwrap_or(false));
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
            if extensions.len() >= 128 {
                break;
            }
        }
    }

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

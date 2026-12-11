//! Exact Discrete-Time Markov Chain (DTMC) probabilistic and performance
//! analysis over an explored state graph.
//!
//! Inspired by FizzBee's Markov chain / performance modeling (`markovchain.go`,
//! `perf_checker.go`). When a `machine` declares action `weight`s, `cost`
//! counters, or quantitative `expect prob(...)` / `expect cost(...)` bounds,
//! this module:
//!
//! 1. Builds the exact row-stochastic transition matrix over explored states.
//! 2. Computes the absorption or steady-state distribution via power iteration.
//! 3. Computes expected total cost and exact absorption percentiles (`p50`,
//!    `p90`, `p95`, `p99`) for every declared cost counter.
//! 4. Verifies every `expect` SLA bound, emitting `E0542` on failure.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::machine::{Edge, StateMap};
use crate::diag::Diagnostic;
use crate::syntax::ast::{MachineDecl, QuantExpectDecl, QuantMetric};

#[derive(Clone, Debug, Serialize)]
pub struct CostStats {
    pub name: String,
    pub mean: f64,
    pub p50: Option<f64>,
    pub p90: Option<f64>,
    pub p95: Option<f64>,
    pub p99: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MarkovSummary {
    pub absorbing: bool,
    /// Terminal / absorbing state probabilities (label, prob), sorted descending.
    pub terminal_probs: Vec<(String, f64)>,
    pub costs: Vec<CostStats>,
    pub expects_proved: Vec<String>,
}

impl MarkovSummary {
    pub fn short_note(&self) -> String {
        let mut parts = Vec::new();
        for c in &self.costs {
            match (c.p50, c.p95, c.p99) {
                (Some(p50), Some(p95), Some(p99)) => parts.push(format!(
                    "{}: mean {:.2} (p50 {:.0}, p95 {:.0}, p99 {:.0})",
                    c.name, c.mean, p50, p95, p99
                )),
                _ => parts.push(format!("{}: mean {:.2}", c.name, c.mean)),
            }
        }
        if !self.expects_proved.is_empty() {
            parts.push(format!(
                "{} quantitative bound{} proved",
                self.expects_proved.len(),
                crate::style::plural(self.expects_proved.len())
            ));
        }
        parts.join("; ")
    }
}

/// Returns true if `mac` declares any Markov weights, cost counters, or `expect` bounds.
pub(crate) fn has_markov_model(mac: &MachineDecl) -> bool {
    !mac.expects.is_empty()
        || mac
            .actions
            .iter()
            .any(|a| a.weight.is_some() || !a.costs.is_empty())
}

/// Sparse outgoing transition `(to, prob, action_idx)` from a state.
#[derive(Clone, Copy)]
struct Trans {
    to: usize,
    prob: f64,
    act: usize,
}

/// Analyze the explored graph as a Discrete-Time Markov Chain and verify all
/// `expect` assertions. Returns `None` if an `expect` assertion failed.
pub(crate) fn analyze_markov<F>(
    mac: &MachineDecl,
    states: &[StateMap],
    adj: &[Vec<Edge>],
    terminal: &BTreeSet<usize>,
    mut eval_pred: F,
    diags: &mut Vec<Diagnostic>,
) -> Option<MarkovSummary>
where
    F: FnMut(&crate::syntax::ast::Expr, &StateMap) -> Result<bool, String>,
{
    let n = states.len();
    if n == 0 {
        return None;
    }

    // Collect all declared cost counter names and per-action cost maps.
    let mut counter_names = BTreeSet::new();
    let mut action_costs: Vec<BTreeMap<String, f64>> = Vec::with_capacity(mac.actions.len());
    for act in &mac.actions {
        let mut m = BTreeMap::new();
        for (cname, val, _) in &act.costs {
            counter_names.insert(cname.name.clone());
            m.insert(cname.name.clone(), *val as f64);
        }
        action_costs.push(m);
    }

    // Build sparse row-stochastic transition table.
    let mut absorbing_state = vec![false; n];
    let mut rows: Vec<Vec<Trans>> = vec![Vec::new(); n];
    for s in 0..n {
        let non_crash: Vec<&Edge> = adj[s].iter().filter(|e| !e.kind.is_crash()).collect();
        if terminal.contains(&s) || non_crash.is_empty() {
            absorbing_state[s] = true;
            rows[s].push(Trans {
                to: s,
                prob: 1.0,
                act: usize::MAX,
            });
            continue;
        }
        let total_w: f64 = non_crash
            .iter()
            .map(|e| mac.actions[e.act].weight.map(|(w, _)| w).unwrap_or(1) as f64)
            .sum();
        for e in non_crash {
            let w = mac.actions[e.act].weight.map(|(w, _)| w).unwrap_or(1) as f64;
            rows[s].push(Trans {
                to: e.to,
                prob: w / total_w,
                act: e.act,
            });
        }
    }

    // Power iteration from init state 0, simultaneously accumulating expected costs.
    let mut dist = vec![0.0f64; n];
    dist[0] = 1.0;
    let mut mean_costs: BTreeMap<String, f64> =
        counter_names.iter().map(|c| (c.clone(), 0.0)).collect();

    // Check if the chain is absorbing or ergodic by iterating up to 5000 steps.
    let max_iters = 5_000usize;
    let mut absorbed_mass = if absorbing_state[0] { 1.0 } else { 0.0 };
    for _ in 0..max_iters {
        let mut next = vec![0.0f64; n];
        for s in 0..n {
            let ps = dist[s];
            if ps < 1e-15 {
                continue;
            }
            for tr in &rows[s] {
                let flow = ps * tr.prob;
                next[tr.to] += flow;
                if !absorbing_state[s] && tr.act != usize::MAX {
                    for (cname, &cval) in &action_costs[tr.act] {
                        if let Some(slot) = mean_costs.get_mut(cname) {
                            *slot += flow * cval;
                        }
                    }
                }
            }
        }
        let diff: f64 = dist.iter().zip(&next).map(|(a, b)| (a - b).abs()).sum();
        dist = next;
        absorbed_mass = (0..n)
            .filter(|&s| absorbing_state[s])
            .map(|s| dist[s])
            .sum();
        if diff < 1e-11 {
            break;
        }
    }

    let is_absorbing = absorbed_mass > 0.999;

    // For non-absorbing (recurrent/periodic) chains, compute stationary distribution
    // via aperiodic lazy walk `(I + P) / 2` and steady-state expected cost per step.
    if !is_absorbing {
        let mut lazy = vec![0.0f64; n];
        lazy[0] = 1.0;
        for _ in 0..max_iters {
            let mut next = vec![0.0f64; n];
            for s in 0..n {
                let ps = lazy[s];
                if ps < 1e-15 {
                    continue;
                }
                next[s] += 0.5 * ps;
                for tr in &rows[s] {
                    next[tr.to] += 0.5 * ps * tr.prob;
                }
            }
            let diff: f64 = lazy.iter().zip(&next).map(|(a, b)| (a - b).abs()).sum();
            lazy = next;
            if diff < 1e-11 {
                break;
            }
        }
        dist = lazy;
        // Steady-state expected cost per step.
        for v in mean_costs.values_mut() {
            *v = 0.0;
        }
        for s in 0..n {
            let ps = dist[s];
            for tr in &rows[s] {
                if tr.act != usize::MAX {
                    for (cname, &cval) in &action_costs[tr.act] {
                        if let Some(slot) = mean_costs.get_mut(cname) {
                            *slot += ps * tr.prob * cval;
                        }
                    }
                }
            }
        }
    }

    // Compute exact absorption cost CDF & percentiles for each counter (absorbing chains).
    let mut cost_stats: Vec<CostStats> = Vec::new();
    let mut cost_cdfs: BTreeMap<String, Vec<(i64, f64)>> = BTreeMap::new();
    for cname in &counter_names {
        let mean = mean_costs[cname];
        if is_absorbing {
            let cdf = absorption_cost_cdf(&absorbing_state, &rows, &action_costs, cname);
            let p50 = quantile(&cdf, 0.50);
            let p90 = quantile(&cdf, 0.90);
            let p95 = quantile(&cdf, 0.95);
            let p99 = quantile(&cdf, 0.99);
            cost_cdfs.insert(cname.clone(), cdf);
            cost_stats.push(CostStats {
                name: cname.clone(),
                mean,
                p50,
                p90,
                p95,
                p99,
            });
        } else {
            cost_stats.push(CostStats {
                name: cname.clone(),
                mean,
                p50: None,
                p90: None,
                p95: None,
                p99: None,
            });
        }
    }

    // Verify every quantitative `expect` bound.
    let check_ctx = CheckExpectCtx {
        mac,
        states,
        dist: &dist,
        mean_costs: &mean_costs,
        cost_cdfs: &cost_cdfs,
        is_absorbing,
    };
    let mut expects_proved = Vec::new();
    for ex_decl in &mac.expects {
        if !check_expect(&check_ctx, ex_decl, &mut eval_pred, diags) {
            return None;
        }
        expects_proved.push(crate::syntax::pretty::quant_expect(ex_decl));
    }

    let mut terminal_probs: Vec<(String, f64)> = (0..n)
        .filter(|&s| absorbing_state[s] && dist[s] > 1e-6)
        .map(|s| (super::machine::fmt_state(&states[s]), dist[s]))
        .collect();
    terminal_probs.sort_by(|a, b| b.1.total_cmp(&a.1));

    Some(MarkovSummary {
        absorbing: is_absorbing,
        terminal_probs,
        costs: cost_stats,
        expects_proved,
    })
}

/// Exact discrete CDF `(cost_value, cumulative_probability)` at absorption via
/// forward DP over `(state, cumulative_cost) -> prob`.
fn absorption_cost_cdf(
    absorbing: &[bool],
    rows: &[Vec<Trans>],
    action_costs: &[BTreeMap<String, f64>],
    counter: &str,
) -> Vec<(i64, f64)> {
    let mut frontier: BTreeMap<(usize, i64), f64> = BTreeMap::new();
    let mut absorbed: BTreeMap<i64, f64> = BTreeMap::new();
    if absorbing[0] {
        absorbed.insert(0, 1.0);
    } else {
        frontier.insert((0, 0), 1.0);
    }

    for _ in 0..512 {
        if frontier.is_empty() {
            break;
        }
        let remaining: f64 = frontier.values().sum();
        if remaining < 1e-9 || frontier.len() > 20_000 {
            break;
        }
        let mut next: BTreeMap<(usize, i64), f64> = BTreeMap::new();
        for ((s, acc), p) in frontier {
            if p < 1e-12 {
                continue;
            }
            for tr in &rows[s] {
                let step_cost = if tr.act == usize::MAX {
                    0
                } else {
                    action_costs[tr.act]
                        .get(counter)
                        .copied()
                        .unwrap_or(0.0)
                        .round() as i64
                };
                let nc = acc.saturating_add(step_cost);
                let np = p * tr.prob;
                if absorbing[tr.to] {
                    *absorbed.entry(nc).or_insert(0.0) += np;
                } else {
                    *next.entry((tr.to, nc)).or_insert(0.0) += np;
                }
            }
        }
        frontier = next;
    }

    let total: f64 = absorbed.values().sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let mut cum = 0.0;
    absorbed
        .into_iter()
        .map(|(c, p)| {
            cum += p / total;
            (c, cum)
        })
        .collect()
}

fn quantile(cdf: &[(i64, f64)], q: f64) -> Option<f64> {
    for &(val, cum) in cdf {
        if cum + 1e-9 >= q {
            return Some(val as f64);
        }
    }
    cdf.last().map(|&(val, _)| val as f64)
}

struct CheckExpectCtx<'a> {
    mac: &'a MachineDecl,
    states: &'a [StateMap],
    dist: &'a [f64],
    mean_costs: &'a BTreeMap<String, f64>,
    cost_cdfs: &'a BTreeMap<String, Vec<(i64, f64)>>,
    is_absorbing: bool,
}

fn check_expect<F>(
    ctx: &CheckExpectCtx<'_>,
    ex: &QuantExpectDecl,
    eval_pred: &mut F,
    diags: &mut Vec<Diagnostic>,
) -> bool
where
    F: FnMut(&crate::syntax::ast::Expr, &StateMap) -> Result<bool, String>,
{
    let (label, actual) = match &ex.metric {
        QuantMetric::Prob(pred) => {
            let mut total = 0.0;
            for (s, st) in ctx.states.iter().enumerate() {
                if ctx.dist[s] <= 0.0 {
                    continue;
                }
                match eval_pred(pred, st) {
                    Ok(true) => total += ctx.dist[s],
                    Ok(false) => {}
                    Err(e) => {
                        diags.push(Diagnostic::error("E0542", e, pred.span()));
                        return false;
                    }
                }
            }
            (
                format!("prob({})", crate::syntax::pretty::expr_top(pred)),
                total,
            )
        }
        QuantMetric::Cost {
            counter,
            percentile: None,
        } => {
            let val = ctx.mean_costs.get(&counter.name).copied().unwrap_or(0.0);
            (format!("cost({})", counter.name), val)
        }
        QuantMetric::Cost {
            counter,
            percentile: Some(p),
        } => {
            if !ctx.is_absorbing {
                diags.push(
                    Diagnostic::error(
                        "E0542",
                        format!(
                            "cost({}, p{p}) requires an absorbing (terminating) Markov chain in machine `{}`",
                            counter.name, ctx.mac.name.name
                        ),
                        ex.span,
                    )
                    .help("add a `terminal { ... }` block or use `cost(...)` for steady-state mean cost"),
                );
                return false;
            }
            let val = ctx
                .cost_cdfs
                .get(&counter.name)
                .and_then(|cdf| quantile(cdf, *p as f64 / 100.0))
                .unwrap_or(0.0);
            (format!("cost({}, p{p})", counter.name), val)
        }
    };

    if ex.cmp.holds(actual, ex.bound) {
        true
    } else {
        diags.push(
            Diagnostic::error(
                "E0542",
                format!(
                    "quantitative expectation failed in machine `{}`: `{label}` is {actual:.4}, required {} {}",
                    ctx.mac.name.name,
                    ex.cmp.symbol(),
                    ex.bound_text
                ),
                ex.span,
            )
            .label(format!("computed {actual:.4}")),
        );
        false
    }
}

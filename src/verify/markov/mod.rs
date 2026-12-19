//! Discrete-Time Markov Chain (DTMC) probabilistic and performance analysis
//! over a fully explored state graph.
//!
//! Inspired by FizzBee's Markov chain / performance modeling (`markovchain.go`,
//! `perf_checker.go`). When a `machine` declares action `weight`s, `cost`
//! counters, or quantitative `expect prob(...)` / `expect cost(...)` bounds,
//! this module:
//!
//! 1. Builds the row-stochastic transition matrix over the explored states and
//!    classifies its reachable closed classes: absorbing states and recurrent
//!    classes. The chain *terminates* when every closed class is absorbing.
//! 2. Bounds each quantity by an interval: probabilities and means come from
//!    first-passage solves with a residual certificate, percentiles from the
//!    exact cost distribution, whose unabsorbed mass widens the bounds instead
//!    of being renormalised away.
//! 3. Decides every `expect`: `E0542` when the whole interval violates it,
//!    `E0544` when the interval straddles the bound or the metric is undefined.
//!
//! The caller runs this only on an exhaustively explored graph: a truncated or
//! sampled graph is missing transitions and is not a Markov chain of the model.

mod solve;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::machine::{Edge, StateMap};
use crate::diag::Diagnostic;
use crate::syntax::ast::{Expr, MachineDecl, QuantCmp, QuantExpectDecl, QuantMetric};
use solve::{Budget, Chain, ClassKind, CostDp, Interval, Passage, Trans, PROB_EPS};

/// Default work budget (transition relaxations) for one machine's analysis.
pub const DEFAULT_WORK_BUDGET: u64 = 40_000_000;

#[derive(Clone, Debug, Serialize)]
pub struct CostStats {
    pub name: String,
    /// `total`: expected cost until termination. `per_step`: long-run average
    /// cost per step of a chain that never terminates.
    pub measure: &'static str,
    pub mean: f64,
    /// Certified bounds on the mean.
    pub mean_bounds: [f64; 2],
    pub p50: Option<f64>,
    pub p90: Option<f64>,
    pub p95: Option<f64>,
    pub p99: Option<f64>,
}

/// How one `expect` was decided.
#[derive(Clone, Debug, Serialize)]
pub struct ExpectEvidence {
    pub expect: String,
    /// `passage_solve` (probability or mean) or `cost_distribution` (percentile).
    pub method: &'static str,
    /// Bounds on the metric; for a percentile, bounds on `P(cost <= threshold)`.
    pub bounds: [f64; 2],
    /// The threshold whose cumulative probability decided a percentile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MarkovSummary {
    /// Every reachable closed class is absorbing: the behaviour terminates with probability 1.
    pub absorbing: bool,
    /// `absorbing`, `recurrent` (never terminates) or `mixed`.
    pub chain: &'static str,
    /// Terminal / absorbing state probabilities (label, lower bound), sorted descending.
    pub terminal_probs: Vec<(String, f64)>,
    pub costs: Vec<CostStats>,
    pub expects_proved: Vec<String>,
    pub evidence: Vec<ExpectEvidence>,
    /// Probability mass the display iteration had not yet resolved.
    pub unresolved_mass: f64,
    /// Summaries left out, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl MarkovSummary {
    pub fn short_note(&self) -> String {
        let mut parts = Vec::new();
        for c in &self.costs {
            let unit = if c.measure == "per_step" { "/step" } else { "" };
            match (c.p50, c.p95, c.p99) {
                (Some(p50), Some(p95), Some(p99)) => parts.push(format!(
                    "{}: mean {:.2}{unit} (p50 {:.0}, p95 {:.0}, p99 {:.0})",
                    c.name, c.mean, p50, p95, p99
                )),
                _ => parts.push(format!("{}: mean {:.2}{unit}", c.name, c.mean)),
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

/// Why a metric could not be decided.
enum Undecided {
    Budget(Option<Interval>),
    Mixed,
}

impl Undecided {
    fn reason(&self) -> String {
        match self {
            Undecided::Budget(Some((lo, hi))) => format!(
                "the work budget ran out with the value only known to lie in [{lo:.6}, {hi:.6}]"
            ),
            Undecided::Budget(None) => "the work budget ran out before the value was bounded".into(),
            Undecided::Mixed => "the chain terminates with some probability and runs forever with the rest, so neither its total cost nor its cost per step is defined".into(),
        }
    }
}

struct Analysis<'a> {
    chain: &'a Chain,
    trans: Passage<'a>,
    /// Renewal data per closed class (`None` for absorbing classes or when the budget ran out).
    renewals: Vec<Option<Renewal<'a>>>,
    budget: Budget,
}

/// A recurrent class seen as cycles that start and end at its first state.
struct Renewal<'a> {
    r: usize,
    passage: Passage<'a>,
    /// Expected cycle length.
    cycle: Interval,
}

/// Analyze the explored graph as a Discrete-Time Markov Chain and verify all
/// `expect` assertions. Returns `None` if an `expect` failed or could not be decided.
pub(crate) fn analyze_markov<F>(
    mac: &MachineDecl,
    states: &[StateMap],
    adj: &[Vec<Edge>],
    terminal: &BTreeSet<usize>,
    work_budget: u64,
    mut eval_pred: F,
    diags: &mut Vec<Diagnostic>,
) -> Option<MarkovSummary>
where
    F: FnMut(&Expr, &StateMap) -> Result<bool, String>,
{
    let n = states.len();
    if n == 0 {
        return None;
    }

    // Per-counter cost of every action.
    let mut counters: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for act in &mac.actions {
        for (cname, _, _) in &act.costs {
            counters
                .entry(cname.name.clone())
                .or_insert_with(|| vec![0; mac.actions.len()]);
        }
    }
    for (ai, act) in mac.actions.iter().enumerate() {
        for (cname, val, _) in &act.costs {
            if let Some(v) = counters.get_mut(&cname.name) {
                v[ai] = (*val).max(0);
            }
        }
    }

    let (rows, absorbing) = build_rows(mac, adj, terminal, n);
    let chain = Chain::classify(rows, absorbing);
    let has_abs = chain.has_kind(ClassKind::Absorbing);
    let has_rec = chain.has_kind(ClassKind::Recurrent);
    let chain_kind = match (has_abs, has_rec) {
        (_, false) => "absorbing",
        (false, true) => "recurrent",
        (true, true) => "mixed",
    };

    let mut an = Analysis {
        chain: &chain,
        trans: Passage::new(&chain.rows, chain.transient()),
        renewals: Vec::new(),
        budget: Budget::new(work_budget),
    };
    an.build_renewals();
    let mut display_budget = Budget::new((work_budget / 4).max(1));

    // Summaries of every cost counter.
    let mut notes = Vec::new();
    let mut means: BTreeMap<String, Result<Interval, Undecided>> = BTreeMap::new();
    let mut cost_stats = Vec::new();
    for (cname, cost) in &counters {
        let mean = an.mean_cost(cost);
        match &mean {
            Ok((lo, hi)) => {
                let quant = if chain_kind == "absorbing" {
                    display_quantiles(&chain, cost, &mut display_budget)
                } else {
                    [None; 4]
                };
                cost_stats.push(CostStats {
                    name: cname.clone(),
                    measure: if chain_kind == "absorbing" {
                        "total"
                    } else {
                        "per_step"
                    },
                    mean: (lo + hi) / 2.0,
                    mean_bounds: [*lo, *hi],
                    p50: quant[0],
                    p90: quant[1],
                    p95: quant[2],
                    p99: quant[3],
                });
            }
            Err(u) => notes.push(format!("cost `{cname}` is not summarised: {}", u.reason())),
        }
        means.insert(cname.clone(), mean);
    }

    // Decide every quantitative `expect`.
    let mut expects_proved = Vec::new();
    let mut evidence = Vec::new();
    let mut failed = false;
    for ex in &mac.expects {
        let text = crate::syntax::pretty::quant_expect(ex);
        let outcome = match &ex.metric {
            QuantMetric::Prob(pred) => {
                let mut holds = vec![false; n];
                let mut eval_failed = false;
                for (s, st) in states.iter().enumerate() {
                    if chain.class_of[s].is_none() {
                        continue;
                    }
                    match eval_pred(pred, st) {
                        Ok(b) => holds[s] = b,
                        Err(e) => {
                            diags.push(Diagnostic::error("E0542", e, pred.span()));
                            eval_failed = true;
                            break;
                        }
                    }
                }
                if eval_failed {
                    failed = true;
                    continue;
                }
                an.prob(&holds).map(|iv| (iv, None))
            }
            QuantMetric::Cost {
                counter,
                percentile: None,
            } => match means.get(&counter.name) {
                Some(Ok(iv)) => Ok((*iv, None)),
                Some(Err(Undecided::Mixed)) => Err(Undecided::Mixed),
                Some(Err(Undecided::Budget(iv))) => Err(Undecided::Budget(*iv)),
                None => Ok(((0.0, 0.0), None)),
            },
            QuantMetric::Cost {
                counter,
                percentile: Some(p),
            } => {
                if chain_kind == "recurrent" {
                    diags.push(
                        Diagnostic::error(
                            "E0542",
                            format!(
                                "cost({}, p{p}) requires an absorbing (terminating) Markov chain in machine `{}`",
                                counter.name, mac.name.name
                            ),
                            ex.span,
                        )
                        .help("add a `terminal { ... }` block or use `cost(...)` for steady-state mean cost"),
                    );
                    failed = true;
                    continue;
                }
                if chain_kind == "mixed" {
                    Err(Undecided::Mixed)
                } else {
                    let zero = vec![0; mac.actions.len()];
                    let cost = counters.get(&counter.name).unwrap_or(&zero);
                    match decide_percentile(&chain, cost, *p, ex.cmp, ex.bound, &mut an.budget) {
                        Ok((verdict, iv, thr)) => {
                            let label = format!("cost({}, p{p})", counter.name);
                            if verdict {
                                expects_proved.push(text.clone());
                                evidence.push(ExpectEvidence {
                                    expect: text,
                                    method: "cost_distribution",
                                    bounds: [iv.0, iv.1],
                                    threshold: Some(thr),
                                });
                            } else {
                                let stats = cost_stats.iter().find(|c| c.name == counter.name);
                                let shown = stats.and_then(|c| match p {
                                    50 => c.p50,
                                    90 => c.p90,
                                    95 => c.p95,
                                    99 => c.p99,
                                    _ => None,
                                });
                                let detail = match shown {
                                    Some(v) => format!("is {v:.0}"),
                                    None => format!(
                                        "has P({} <= {thr}) in [{:.4}, {:.4}]",
                                        counter.name, iv.0, iv.1
                                    ),
                                };
                                diags.push(
                                    Diagnostic::error(
                                        "E0542",
                                        format!(
                                            "quantitative expectation failed in machine `{}`: `{label}` {detail}, required {} {}",
                                            mac.name.name,
                                            ex.cmp.symbol(),
                                            ex.bound_text
                                        ),
                                        ex.span,
                                    )
                                    .label(format!(
                                        "P({} <= {thr}) is {}",
                                        counter.name,
                                        fmt_interval((iv.0, iv.1))
                                    )),
                                );
                                failed = true;
                            }
                            continue;
                        }
                        Err(u) => Err(u),
                    }
                }
            }
        };
        match outcome {
            Ok((iv, thr)) => match decide(ex.cmp, iv, ex.bound) {
                Some(true) => {
                    expects_proved.push(text.clone());
                    evidence.push(ExpectEvidence {
                        expect: text,
                        method: "passage_solve",
                        bounds: [iv.0, iv.1],
                        threshold: thr,
                    });
                }
                Some(false) => {
                    diags.push(expect_failed(mac, ex, iv));
                    failed = true;
                }
                None => {
                    diags.push(undecided(mac, ex, &Undecided::Budget(Some(iv))));
                    failed = true;
                }
            },
            Err(u) => {
                diags.push(undecided(mac, ex, &u));
                failed = true;
            }
        }
    }
    if failed {
        return None;
    }

    let (reach, unresolved) = chain.forward_reach(&mut display_budget);
    let mut terminal_probs: Vec<(String, f64)> = chain
        .classes
        .iter()
        .zip(&reach)
        .filter(|(c, &p)| c.kind == ClassKind::Absorbing && p > 1e-6)
        .map(|(c, &p)| (super::machine::fmt_state(&states[c.states[0]]), p))
        .collect();
    terminal_probs.sort_by(|a, b| b.1.total_cmp(&a.1));
    if chain_kind == "mixed" {
        notes.push("the chain terminates with some probability and runs forever with the rest; costs are not summarised".into());
    }

    Some(MarkovSummary {
        absorbing: chain_kind == "absorbing",
        chain: chain_kind,
        terminal_probs,
        costs: cost_stats,
        expects_proved,
        evidence,
        unresolved_mass: unresolved,
        notes,
    })
}

/// Row-stochastic transitions by action weight; crash edges carry no weight.
fn build_rows(
    mac: &MachineDecl,
    adj: &[Vec<Edge>],
    terminal: &BTreeSet<usize>,
    n: usize,
) -> (Vec<Vec<Trans>>, Vec<bool>) {
    let mut absorbing = vec![false; n];
    let mut rows: Vec<Vec<Trans>> = vec![Vec::new(); n];
    let weight = |act: usize| mac.actions[act].weight.map(|(w, _)| w).unwrap_or(1) as f64;
    for s in 0..n {
        let live: Vec<&Edge> = adj[s].iter().filter(|e| !e.kind.is_crash()).collect();
        if terminal.contains(&s) || live.is_empty() {
            absorbing[s] = true;
            continue;
        }
        let total: f64 = live.iter().map(|e| weight(e.act)).sum();
        for e in live {
            rows[s].push(Trans {
                to: e.to,
                prob: weight(e.act) / total,
                act: e.act,
            });
        }
    }
    (rows, absorbing)
}

impl<'a> Analysis<'a> {
    fn build_renewals(&mut self) {
        let chain = self.chain;
        for class in &chain.classes {
            if class.kind == ClassKind::Absorbing {
                self.renewals.push(None);
                continue;
            }
            let r = class.states[0];
            let mut passage = Passage::new(
                &chain.rows,
                class.states.iter().copied().filter(|&s| s != r),
            );
            let ones = vec![1.0; chain.rows.len()];
            let renewal = passage.solve(&ones, &mut self.budget).map(|sol| {
                let mut cycle = (0.0, 0.0);
                for tr in &chain.rows[r] {
                    let (lo, hi) = passage.interval(&sol, tr.to);
                    cycle.0 += tr.prob * (1.0 + lo.max(0.0));
                    cycle.1 += tr.prob * (1.0 + hi);
                }
                cycle.0 = cycle.0.max(1.0);
                Renewal { r, passage, cycle }
            });
            self.renewals.push(renewal);
        }
    }

    /// Long-run average of a per-transition reward over recurrent class `c`.
    fn long_run(
        &mut self,
        c: usize,
        reward: &dyn Fn(usize, &Trans) -> f64,
    ) -> Result<Interval, Undecided> {
        let chain = self.chain;
        let Some(ren) = self.renewals[c].as_mut() else {
            return Err(Undecided::Budget(None));
        };
        let mut rhs = vec![0.0; chain.rows.len()];
        for &s in &chain.classes[c].states {
            if s != ren.r {
                rhs[s] = chain.rows[s].iter().map(|tr| tr.prob * reward(s, tr)).sum();
            }
        }
        let sol = ren
            .passage
            .solve(&rhs, &mut self.budget)
            .ok_or(Undecided::Budget(None))?;
        let mut num = (0.0, 0.0);
        for tr in &chain.rows[ren.r] {
            let (lo, hi) = ren.passage.interval(&sol, tr.to);
            let w = reward(ren.r, tr);
            num.0 += tr.prob * (w + lo.max(0.0));
            num.1 += tr.prob * (w + hi);
        }
        Ok((num.0 / ren.cycle.1, num.1 / ren.cycle.0))
    }

    /// Bounds on `Σ_c P(end in class c) · v_c` from state 0.
    fn combine(&mut self, v: &[Interval]) -> Result<Interval, Undecided> {
        let chain = self.chain;
        if let Some(c) = chain.class_of[0] {
            return Ok(v[c]);
        }
        let n = chain.rows.len();
        let mut rhs_lo = vec![0.0; n];
        let mut rhs_hi = vec![0.0; n];
        for s in chain.transient() {
            for tr in &chain.rows[s] {
                if let Some(c) = chain.class_of[tr.to] {
                    rhs_lo[s] += tr.prob * v[c].0;
                    rhs_hi[s] += tr.prob * v[c].1;
                }
            }
        }
        let lo = self
            .trans
            .solve(&rhs_lo, &mut self.budget)
            .ok_or(Undecided::Budget(None))?;
        let hi = self
            .trans
            .solve(&rhs_hi, &mut self.budget)
            .ok_or(Undecided::Budget(None))?;
        Ok((
            self.trans.interval(&lo, 0).0.max(0.0),
            self.trans.interval(&hi, 0).1,
        ))
    }

    /// Long-run probability of being in a state where `holds` is true: the
    /// absorption probability for a terminating chain, the stationary
    /// probability (weighted by which class the behaviour settles in) otherwise.
    fn prob(&mut self, holds: &[bool]) -> Result<Interval, Undecided> {
        let chain = self.chain;
        let mut v = Vec::with_capacity(chain.classes.len());
        for (c, class) in chain.classes.iter().enumerate() {
            v.push(match class.kind {
                ClassKind::Absorbing => {
                    let b = if holds[class.states[0]] { 1.0 } else { 0.0 };
                    (b, b)
                }
                ClassKind::Recurrent => {
                    let (lo, hi) = self.long_run(c, &|s, _| if holds[s] { 1.0 } else { 0.0 })?;
                    (lo.max(0.0), hi.min(1.0))
                }
            });
        }
        let (lo, hi) = self.combine(&v)?;
        Ok((lo.clamp(0.0, 1.0), hi.clamp(0.0, 1.0)))
    }

    /// Expected total cost until termination, or long-run cost per step.
    fn mean_cost(&mut self, cost: &[i64]) -> Result<Interval, Undecided> {
        let chain = self.chain;
        let has_abs = chain.has_kind(ClassKind::Absorbing);
        let has_rec = chain.has_kind(ClassKind::Recurrent);
        if has_abs && has_rec {
            return Err(Undecided::Mixed);
        }
        let step_cost = |tr: &Trans| {
            if tr.act == usize::MAX {
                0.0
            } else {
                cost[tr.act] as f64
            }
        };
        if has_rec {
            let mut v = Vec::with_capacity(chain.classes.len());
            for c in 0..chain.classes.len() {
                v.push(self.long_run(c, &|_, tr| step_cost(tr))?);
            }
            return self.combine(&v);
        }
        if chain.class_of[0].is_some() {
            return Ok((0.0, 0.0));
        }
        let mut rhs = vec![0.0; chain.rows.len()];
        for s in chain.transient() {
            rhs[s] = chain.rows[s].iter().map(|tr| tr.prob * step_cost(tr)).sum();
        }
        let sol = self
            .trans
            .solve(&rhs, &mut self.budget)
            .ok_or(Undecided::Budget(None))?;
        let (lo, hi) = self.trans.interval(&sol, 0);
        Ok((lo.max(0.0), hi))
    }
}

/// Percentiles of a terminating chain's total cost, each reported only when
/// the cost distribution pins it to a single value.
fn display_quantiles(chain: &Chain, cost: &[i64], budget: &mut Budget) -> [Option<f64>; 4] {
    const LEVELS: [f64; 4] = [0.50, 0.90, 0.95, 0.99];
    let mut dp = CostDp::new(&chain.rows, &chain.absorbing, cost, i64::MAX);
    loop {
        let found: Vec<Option<i64>> = LEVELS.iter().map(|&q| dp.certified_quantile(q)).collect();
        if found.iter().all(Option::is_some) || dp.finished() || !dp.step(budget) {
            let mut out = [None; 4];
            for (slot, v) in out.iter_mut().zip(found) {
                *slot = v.map(|x| x as f64);
            }
            return out;
        }
    }
}

/// Decide `cost(c, pP) <cmp> bound` through `P(cost <= x) >= P/100`.
///
/// With non-negative costs, mass that has already passed `x` can never satisfy
/// it later, so the absorbed mass at or under `x` bounds the probability from
/// below and that plus the pending mass at or under `x` bounds it from above.
fn decide_percentile(
    chain: &Chain,
    cost: &[i64],
    p: u8,
    cmp: QuantCmp,
    bound: f64,
    budget: &mut Budget,
) -> Result<(bool, Interval, i64), Undecided> {
    let q = f64::from(p) / 100.0;
    let floor = (bound + 1e-9).floor() as i64;
    let below = (bound - 1e-9).ceil() as i64 - 1;
    // Conditions `reaches(x) == want`, all of which must hold.
    let conds: Vec<(i64, bool)> = match cmp {
        QuantCmp::Le => vec![(floor, true)],
        QuantCmp::Lt => vec![(below, true)],
        QuantCmp::Ge => vec![(below, false)],
        QuantCmp::Gt => vec![(floor, false)],
        QuantCmp::Eq => {
            let k = bound.round();
            if (bound - k).abs() > 1e-6 {
                return Ok((false, (0.0, 1.0), k as i64));
            }
            vec![(k as i64, true), (k as i64 - 1, false)]
        }
    };
    let main = conds[0].0;
    let cap = conds.iter().map(|c| c.0).max().unwrap_or(0).max(0);
    let mut dp = CostDp::new(&chain.rows, &chain.absorbing, cost, cap);
    loop {
        let mut all_known = true;
        for &(x, want) in &conds {
            let got = if x < 0 {
                Some(false)
            } else if dp.cdf_lo(x) + PROB_EPS >= q {
                Some(true)
            } else if dp.cdf_hi(x) + PROB_EPS < q {
                Some(false)
            } else {
                None
            };
            match got {
                Some(g) if g != want => {
                    return Ok((false, main_bounds(&dp, main), main));
                }
                Some(_) => {}
                None => all_known = false,
            }
        }
        if all_known {
            return Ok((true, main_bounds(&dp, main), main));
        }
        if dp.finished() || !dp.step(budget) {
            return Err(Undecided::Budget(Some(main_bounds(&dp, main))));
        }
    }
}

fn main_bounds(dp: &CostDp<'_>, x: i64) -> Interval {
    if x < 0 {
        (0.0, 0.0)
    } else {
        (dp.cdf_lo(x), dp.cdf_hi(x))
    }
}

/// `Some(true)` when every value in the interval satisfies the comparison,
/// `Some(false)` when none does.
fn decide(cmp: QuantCmp, (lo, hi): Interval, bound: f64) -> Option<bool> {
    let (a, b) = (cmp.holds(lo, bound), cmp.holds(hi, bound));
    if a && b {
        return Some(true);
    }
    let none = match cmp {
        QuantCmp::Eq => hi < bound - 1e-6 || lo > bound + 1e-6,
        _ => !a && !b,
    };
    none.then_some(false)
}

fn fmt_interval((lo, hi): Interval) -> String {
    if hi - lo <= 1e-9 * hi.abs().max(1.0) {
        format!("{:.4}", (lo + hi) / 2.0)
    } else {
        format!("in [{lo:.4}, {hi:.4}]")
    }
}

fn expect_label(ex: &QuantExpectDecl) -> String {
    match &ex.metric {
        QuantMetric::Prob(pred) => format!("prob({})", crate::syntax::pretty::expr_top(pred)),
        QuantMetric::Cost {
            counter,
            percentile: None,
        } => format!("cost({})", counter.name),
        QuantMetric::Cost {
            counter,
            percentile: Some(p),
        } => format!("cost({}, p{p})", counter.name),
    }
}

fn expect_failed(mac: &MachineDecl, ex: &QuantExpectDecl, iv: Interval) -> Diagnostic {
    let shown = fmt_interval(iv);
    let verb = if shown.starts_with("in ") {
        "lies"
    } else {
        "is"
    };
    Diagnostic::error(
        "E0542",
        format!(
            "quantitative expectation failed in machine `{}`: `{}` {verb} {shown}, required {} {}",
            mac.name.name,
            expect_label(ex),
            ex.cmp.symbol(),
            ex.bound_text
        ),
        ex.span,
    )
    .label(format!("computed {shown}"))
}

fn undecided(mac: &MachineDecl, ex: &QuantExpectDecl, why: &Undecided) -> Diagnostic {
    let help = match why {
        Undecided::Mixed => {
            "make every behaviour terminate (or none), or bound `prob(...)` instead of cost"
        }
        Undecided::Budget(_) => {
            "simplify the model, or move the bound away from the computed value"
        }
    };
    Diagnostic::error(
        "E0544",
        format!(
            "cannot decide `expect {}` in machine `{}`: {}",
            crate::syntax::pretty::quant_expect(ex),
            mac.name.name,
            why.reason()
        ),
        ex.span,
    )
    .label("indeterminate")
    .help(help)
}

//! Numerics behind the Markov analysis, each result paired with the evidence
//! that bounds it.
//!
//! - [`Chain::classify`] finds the reachable closed (bottom) strongly connected
//!   components: absorbing states and recurrent classes. Whether a chain
//!   terminates is a graph property, decided here and never by watching how
//!   much probability an iteration has absorbed so far.
//! - [`Passage`] solves first-passage systems `x = rhs + Q x` by Gauss–Seidel
//!   and turns the residual into an interval: with `t ≥ 1 + Q t` (an upper
//!   bound on the expected steps to the target), the true solution lies within
//!   `x̃ ± ‖ρ‖∞ · t`.
//! - [`CostDp`] propagates the exact distribution of accumulated integer cost.
//!   Absorbed mass bounds the CDF from below; unabsorbed mass that could still
//!   land at or under a threshold bounds it from above. Mass is never
//!   renormalised away.
//!
//! Every loop draws on a [`Budget`]; running out yields "undecided", not a value.

use std::collections::{BTreeMap, HashMap};

/// A positive-probability transition of the chain.
#[derive(Clone, Copy, Debug)]
pub(super) struct Trans {
    pub to: usize,
    pub prob: f64,
    pub act: usize,
}

/// Work allowance, counted in transition relaxations.
#[derive(Clone, Copy, Debug)]
pub(super) struct Budget {
    left: u64,
}

impl Budget {
    pub fn new(work: u64) -> Self {
        Budget { left: work }
    }

    /// Spend `n` units; false (and empty) when the budget cannot cover them.
    pub fn spend(&mut self, n: usize) -> bool {
        let n = n.max(1) as u64;
        if self.left < n {
            self.left = 0;
            false
        } else {
            self.left -= n;
            true
        }
    }
}

/// What a reachable closed class of the chain is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClassKind {
    /// A terminal (or dead) state: the behaviour stops there.
    Absorbing,
    /// A closed set of states the behaviour keeps moving within forever.
    Recurrent,
}

#[derive(Clone, Debug)]
pub(super) struct Class {
    pub kind: ClassKind,
    pub states: Vec<usize>,
}

/// The explored graph as a Markov chain, with its closed classes.
pub(super) struct Chain {
    /// Outgoing transitions; empty for absorbing states.
    pub rows: Vec<Vec<Trans>>,
    pub absorbing: Vec<bool>,
    pub reachable: Vec<bool>,
    /// The closed class a state belongs to, if any.
    pub class_of: Vec<Option<usize>>,
    pub classes: Vec<Class>,
}

impl Chain {
    pub fn classify(rows: Vec<Vec<Trans>>, absorbing: Vec<bool>) -> Chain {
        let n = rows.len();
        let mut reachable = vec![false; n];
        if n > 0 {
            reachable[0] = true;
            let mut stack = vec![0usize];
            while let Some(s) = stack.pop() {
                for tr in &rows[s] {
                    if !reachable[tr.to] {
                        reachable[tr.to] = true;
                        stack.push(tr.to);
                    }
                }
            }
        }
        let comps = strongly_connected(&rows, &reachable);
        let mut comp_of = vec![usize::MAX; n];
        for (ci, comp) in comps.iter().enumerate() {
            for &s in comp {
                comp_of[s] = ci;
            }
        }
        let mut class_of = vec![None; n];
        let mut classes = Vec::new();
        for (ci, comp) in comps.into_iter().enumerate() {
            let closed = comp
                .iter()
                .all(|&s| rows[s].iter().all(|tr| comp_of[tr.to] == ci));
            if !closed {
                continue;
            }
            let kind = if comp.len() == 1 && absorbing[comp[0]] {
                ClassKind::Absorbing
            } else {
                ClassKind::Recurrent
            };
            let mut states = comp;
            states.sort_unstable();
            classes.push(Class { kind, states });
        }
        classes.sort_by_key(|c| c.states[0]);
        for (i, c) in classes.iter().enumerate() {
            for &s in &c.states {
                class_of[s] = Some(i);
            }
        }
        Chain {
            rows,
            absorbing,
            reachable,
            class_of,
            classes,
        }
    }

    pub fn has_kind(&self, kind: ClassKind) -> bool {
        self.classes.iter().any(|c| c.kind == kind)
    }

    /// Reachable states outside every closed class.
    pub fn transient(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.rows.len()).filter(|&s| self.reachable[s] && self.class_of[s].is_none())
    }

    /// Lower bounds on the probability of ending in each class, by forward
    /// iteration from state 0, and the mass still unresolved when it stopped.
    pub fn forward_reach(&self, budget: &mut Budget) -> (Vec<f64>, f64) {
        let n = self.rows.len();
        let mut lo = vec![0.0; self.classes.len()];
        if n == 0 {
            return (lo, 0.0);
        }
        if let Some(c) = self.class_of[0] {
            lo[c] = 1.0;
            return (lo, 0.0);
        }
        let mut mass = vec![0.0f64; n];
        mass[0] = 1.0;
        let mut active = vec![0usize];
        let mut seen = vec![false; n];
        loop {
            let remaining: f64 = active.iter().map(|&s| mass[s]).sum();
            if remaining <= 1e-15 || active.is_empty() {
                return (lo, remaining.max(0.0));
            }
            let work: usize = active.iter().map(|&s| self.rows[s].len()).sum();
            if !budget.spend(work) {
                return (lo, remaining);
            }
            let mut next = vec![0.0f64; n];
            let mut next_active = Vec::new();
            for &s in &active {
                let m = mass[s];
                for tr in &self.rows[s] {
                    let flow = m * tr.prob;
                    match self.class_of[tr.to] {
                        Some(c) => lo[c] += flow,
                        None => {
                            if !seen[tr.to] {
                                seen[tr.to] = true;
                                next_active.push(tr.to);
                            }
                            next[tr.to] += flow;
                        }
                    }
                }
            }
            for &s in &next_active {
                seen[s] = false;
            }
            mass = next;
            active = next_active;
        }
    }
}

/// Tarjan's algorithm, iteratively, over the reachable states.
fn strongly_connected(rows: &[Vec<Trans>], reachable: &[bool]) -> Vec<Vec<usize>> {
    let n = rows.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    let mut next = 0usize;
    for root in 0..n {
        if !reachable[root] || index[root] != usize::MAX {
            continue;
        }
        let mut call: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(top) = call.len().checked_sub(1) {
            let (v, i) = call[top];
            if i < rows[v].len() {
                call[top].1 += 1;
                let w = rows[v][i].to;
                if index[w] == usize::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    call.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            call.pop();
            if let Some(&(u, _)) = call.last() {
                low[u] = low[u].min(low[v]);
            }
            if low[v] == index[v] {
                let mut comp = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                out.push(comp);
            }
        }
    }
    out
}

/// A closed interval `[lo, hi]`.
pub(super) type Interval = (f64, f64);

/// A first-passage system over the set `T`: `x(s) = rhs(s) + Σ_{t∈T} p(s,t)·x(t)`.
/// Every transition from `T` stays in `T` or enters the target, and the target
/// is reached with probability 1, so `I − Q` is invertible.
pub(super) struct Passage<'a> {
    rows: &'a [Vec<Trans>],
    order: Vec<usize>,
    in_t: Vec<bool>,
    edges: usize,
    /// `t` with `(I − Q)·t ≥ 1`: bounds the expected steps to the target.
    steps_ub: Option<Vec<f64>>,
}

/// An approximate solution with its residual bound.
pub(super) struct Solved {
    x: Vec<f64>,
    rho: f64,
}

impl<'a> Passage<'a> {
    pub fn new(rows: &'a [Vec<Trans>], members: impl Iterator<Item = usize>) -> Self {
        let mut in_t = vec![false; rows.len()];
        let mut order: Vec<usize> = members.collect();
        for &s in &order {
            in_t[s] = true;
        }
        // Breadth-first ids grow with depth; sweeping deepest-first lets
        // values flow back from the target in few sweeps.
        order.sort_unstable_by(|a, b| b.cmp(a));
        let edges = order.iter().map(|&s| rows[s].len()).sum();
        Passage {
            rows,
            order,
            in_t,
            edges,
            steps_ub: None,
        }
    }

    fn gauss_seidel(&self, rhs: &[f64], budget: &mut Budget) -> Option<Vec<f64>> {
        let mut x = vec![0.0f64; self.rows.len()];
        if self.order.is_empty() {
            return Some(x);
        }
        loop {
            if !budget.spend(self.edges + self.order.len()) {
                return None;
            }
            let mut delta = 0.0f64;
            let mut scale = 0.0f64;
            for &s in &self.order {
                let mut acc = rhs[s];
                let mut stay = 0.0;
                for tr in &self.rows[s] {
                    if tr.to == s {
                        stay += tr.prob;
                    } else if self.in_t[tr.to] {
                        acc += tr.prob * x[tr.to];
                    }
                }
                if stay >= 1.0 {
                    return None;
                }
                let v = acc / (1.0 - stay);
                if !v.is_finite() {
                    return None;
                }
                delta = delta.max((v - x[s]).abs());
                scale = scale.max(v.abs());
                x[s] = v;
            }
            if delta <= 4.0 * f64::EPSILON * scale.max(1.0) {
                return Some(x);
            }
        }
    }

    /// `max |rhs + Q x − x|`, padded for the rounding of computing it.
    fn residual(&self, rhs: &[f64], x: &[f64]) -> f64 {
        let mut rho = 0.0f64;
        for &s in &self.order {
            let mut acc = rhs[s];
            let mut mag = rhs[s].abs() + x[s].abs();
            for tr in &self.rows[s] {
                if self.in_t[tr.to] {
                    acc += tr.prob * x[tr.to];
                    mag += (tr.prob * x[tr.to]).abs();
                }
            }
            rho = rho.max((acc - x[s]).abs() + 8.0 * f64::EPSILON * mag);
        }
        rho
    }

    /// Find `t` with `(I − Q)·t ≥ 1`, from the expected steps scaled past
    /// their own residual and then checked.
    fn certify_steps(&mut self, budget: &mut Budget) -> bool {
        if self.steps_ub.is_some() {
            return true;
        }
        let ones: Vec<f64> = (0..self.rows.len())
            .map(|s| if self.in_t[s] { 1.0 } else { 0.0 })
            .collect();
        let Some(tau) = self.gauss_seidel(&ones, budget) else {
            return false;
        };
        let worst = self.residual(&ones, &tau);
        if worst >= 0.5 {
            return false;
        }
        let alpha = (1.0 + 1e-9) / (1.0 - worst);
        let t: Vec<f64> = tau.iter().map(|v| v * alpha).collect();
        const SLACK: f64 = 1e-9;
        for &s in &self.order {
            let mut out = t[s];
            for tr in &self.rows[s] {
                if self.in_t[tr.to] {
                    out -= tr.prob * t[tr.to];
                }
            }
            if out < 1.0 - SLACK {
                return false;
            }
        }
        // `(I − Q)·t ≥ 1 − SLACK` makes `t / (1 − SLACK)` a certificate.
        self.steps_ub = Some(t.into_iter().map(|v| v / (1.0 - SLACK)).collect());
        true
    }

    /// Solve `x = rhs + Q x`; `None` when the budget runs out first.
    pub fn solve(&mut self, rhs: &[f64], budget: &mut Budget) -> Option<Solved> {
        let x = self.gauss_seidel(rhs, budget)?;
        let rho = self.residual(rhs, &x);
        if rho > 0.0 && !self.order.is_empty() && !self.certify_steps(budget) {
            return None;
        }
        Some(Solved { x, rho })
    }

    /// Bounds on the true solution at `s` (zero outside `T`).
    pub fn interval(&self, sol: &Solved, s: usize) -> Interval {
        if !self.in_t[s] {
            return (0.0, 0.0);
        }
        let t = self.steps_ub.as_ref().map_or(0.0, |t| t[s]);
        let err = sol.rho * t;
        (sol.x[s] - err, sol.x[s] + err)
    }
}

/// The distribution of accumulated non-negative integer cost until absorption.
pub(super) struct CostDp<'a> {
    rows: &'a [Vec<Trans>],
    absorbing: &'a [bool],
    /// Cost of each action for this counter.
    cost: &'a [i64],
    /// Mass whose accumulated cost passes `cap` is dropped: with non-negative
    /// costs it can never come back under any threshold at or below `cap`.
    cap: i64,
    frontier: HashMap<(usize, i64), f64>,
    absorbed: BTreeMap<i64, f64>,
    /// Mass too small to track; its destination is unknown.
    lost: f64,
}

const MAX_FRONTIER: usize = 400_000;
const PRUNE: f64 = 1e-18;

impl<'a> CostDp<'a> {
    pub fn new(rows: &'a [Vec<Trans>], absorbing: &'a [bool], cost: &'a [i64], cap: i64) -> Self {
        let mut dp = CostDp {
            rows,
            absorbing,
            cost,
            cap,
            frontier: HashMap::new(),
            absorbed: BTreeMap::new(),
            lost: 0.0,
        };
        if absorbing.first().copied().unwrap_or(true) {
            dp.absorbed.insert(0, 1.0);
        } else {
            dp.frontier.insert((0, 0), 1.0);
        }
        dp
    }

    pub fn finished(&self) -> bool {
        self.frontier.is_empty()
    }

    /// Advance one step; false when the budget or the frontier size runs out.
    pub fn step(&mut self, budget: &mut Budget) -> bool {
        let work: usize = self.frontier.keys().map(|(s, _)| self.rows[*s].len()).sum();
        if !budget.spend(work) {
            return false;
        }
        let mut next: HashMap<(usize, i64), f64> = HashMap::with_capacity(self.frontier.len());
        for ((s, acc), p) in self.frontier.drain() {
            for tr in &self.rows[s] {
                let step = if tr.act == usize::MAX {
                    0
                } else {
                    self.cost[tr.act]
                };
                let nc = acc.saturating_add(step);
                if nc > self.cap {
                    continue;
                }
                let np = p * tr.prob;
                if self.absorbing[tr.to] {
                    *self.absorbed.entry(nc).or_insert(0.0) += np;
                } else if np < PRUNE {
                    self.lost += np;
                } else {
                    *next.entry((tr.to, nc)).or_insert(0.0) += np;
                }
            }
        }
        self.frontier = next;
        self.frontier.len() <= MAX_FRONTIER
    }

    /// `P(cost ≤ x)` is at least this.
    pub fn cdf_lo(&self, x: i64) -> f64 {
        self.absorbed.range(..=x).map(|(_, p)| p).sum()
    }

    /// `P(cost ≤ x)` is at most this.
    pub fn cdf_hi(&self, x: i64) -> f64 {
        let pending: f64 = self
            .frontier
            .iter()
            .filter(|((_, acc), _)| *acc <= x)
            .map(|(_, p)| p)
            .sum();
        (self.cdf_lo(x) + pending + self.lost).min(1.0)
    }

    /// The smallest absorbed cost whose lower CDF reaches `q`.
    pub fn candidate_quantile(&self, q: f64) -> Option<i64> {
        let mut cum = 0.0;
        for (&c, &p) in &self.absorbed {
            cum += p;
            if cum + PROB_EPS >= q {
                return Some(c);
            }
        }
        None
    }

    /// The `q`-quantile, when the bounds pin it to one value.
    pub fn certified_quantile(&self, q: f64) -> Option<i64> {
        let x = self.candidate_quantile(q)?;
        (self.cdf_hi(x - 1) + PROB_EPS < q).then_some(x)
    }
}

/// Tolerance for comparing probabilities against a quantile level.
pub(super) const PROB_EPS: f64 = 1e-9;

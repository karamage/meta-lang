//! General stutter-invariant LTL + `possibly` (CTL EF) model checker over an
//! explored state graph, using a Vardi–Wolper generalized Büchi automaton and
//! Emerson–Lei fair SCC refinement.
//!
//! Inspired by FizzBee's `modelchecker/liveness` engine. Every violation is
//! returned as a concrete [`Lasso`] (finite stem from `init` followed by either
//! a fair stutter or a fair repeating cycle).

use std::collections::{HashMap, VecDeque};

use super::liveness::{Graph, Hop, Lasso};
use crate::syntax::ast::Fairness;

/// Core LTL AST over up to 64 atomic propositions (0..63).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Ltl {
    True,
    Atom(u8),
    Not(Box<Ltl>),
    And(Box<Ltl>, Box<Ltl>),
    Or(Box<Ltl>, Box<Ltl>),
    Until(Box<Ltl>, Box<Ltl>),
}

impl Ltl {
    pub fn atom(i: u8) -> Self {
        Ltl::Atom(i)
    }

    pub fn not(a: Self) -> Self {
        Ltl::Not(Box::new(a))
    }

    pub fn and(a: Self, b: Self) -> Self {
        Ltl::And(Box::new(a), Box::new(b))
    }

    pub fn or(a: Self, b: Self) -> Self {
        Ltl::Or(Box::new(a), Box::new(b))
    }

    pub fn implies(a: Self, b: Self) -> Self {
        Ltl::or(Ltl::not(a), b)
    }

    pub fn until(a: Self, b: Self) -> Self {
        Ltl::Until(Box::new(a), Box::new(b))
    }

    pub fn eventually(a: Self) -> Self {
        Ltl::until(Ltl::True, a)
    }

    pub fn always(a: Self) -> Self {
        Ltl::not(Ltl::eventually(Ltl::not(a)))
    }

    /// Weak until (`a unless b`): `a U b ∨ □a`, encoded with a single `Until`:
    /// `¬(¬b U (¬a ∧ ¬b))`.
    pub fn unless(a: Self, b: Self) -> Self {
        let nb = Ltl::not(b);
        Ltl::not(Ltl::until(nb.clone(), Ltl::and(Ltl::not(a), nb)))
    }

    pub fn leads_to(a: Self, b: Self) -> Self {
        Ltl::always(Ltl::implies(a, Ltl::eventually(b)))
    }
}

/// Evaluate CTL `EF p` (`possibly p`) on the state graph: returns a bool per
/// state indicating whether some crash-free path of 0 or more steps reaches a
/// state where `p` holds.
pub(crate) fn eval_possibly(graph: &Graph<'_>, p: &[bool]) -> Vec<bool> {
    let n = graph.adj.len();
    let mut rev: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (u, edges) in graph.adj.iter().enumerate() {
        for e in edges {
            if !e.kind.is_crash() {
                rev[e.to].push(u);
            }
        }
    }
    let mut reached = p.to_vec();
    let mut queue = VecDeque::new();
    for (s, &ok) in reached.iter().enumerate() {
        if ok {
            queue.push_back(s);
        }
    }
    while let Some(v) = queue.pop_front() {
        for &u in &rev[v] {
            if !reached[u] {
                reached[u] = true;
                queue.push_back(u);
            }
        }
    }
    reached
}

/// Vardi–Wolper generalized Büchi automaton for a stutter-invariant LTL formula.
struct Automaton {
    root: Ltl,
    /// `Until` subformulas in bottom-up order (inner before outer).
    untils: Vec<(Ltl, Ltl)>,
    index: HashMap<Ltl, usize>,
}

impl Automaton {
    fn new(root: Ltl) -> Result<Self, String> {
        let mut untils = Vec::new();
        let mut index = HashMap::new();
        fn collect(f: &Ltl, untils: &mut Vec<(Ltl, Ltl)>, index: &mut HashMap<Ltl, usize>) {
            match f {
                Ltl::True | Ltl::Atom(_) => {}
                Ltl::Not(a) => collect(a, untils, index),
                Ltl::And(a, b) | Ltl::Or(a, b) => {
                    collect(a, untils, index);
                    collect(b, untils, index);
                }
                Ltl::Until(a, b) => {
                    collect(a, untils, index);
                    collect(b, untils, index);
                    if !index.contains_key(f) {
                        let id = untils.len();
                        index.insert(f.clone(), id);
                        untils.push(((**a).clone(), (**b).clone()));
                    }
                }
            }
        }
        collect(&root, &mut untils, &mut index);
        if untils.len() > 64 {
            return Err(format!(
                "temporal formula has {} temporal operators; at most 64 are supported",
                untils.len()
            ));
        }
        Ok(Automaton {
            root,
            untils,
            index,
        })
    }

    fn eval(&self, f: &Ltl, letter: u64, s: u64) -> bool {
        match f {
            Ltl::True => true,
            Ltl::Atom(i) => (letter & (1u64 << *i)) != 0,
            Ltl::Not(a) => !self.eval(a, letter, s),
            Ltl::And(a, b) => self.eval(a, letter, s) && self.eval(b, letter, s),
            Ltl::Or(a, b) => self.eval(a, letter, s) || self.eval(b, letter, s),
            Ltl::Until(..) => {
                let k = self.index[f];
                (s & (1u64 << k)) != 0
            }
        }
    }

    fn successors(
        &self,
        prev_letter: u64,
        prev_s: u64,
        first: bool,
        next_letter: u64,
        out: &mut Vec<u64>,
    ) {
        struct StepCtx<'a> {
            aut: &'a Automaton,
            prev_letter: u64,
            prev_s: u64,
            first: bool,
            next_letter: u64,
        }
        fn assign(ctx: &StepCtx<'_>, k: usize, t: u64, out: &mut Vec<u64>) {
            if k == ctx.aut.untils.len() {
                if !ctx.first || ctx.aut.eval(&ctx.aut.root, ctx.next_letter, t) {
                    out.push(t);
                }
                return;
            }
            let (ref lhs, ref rhs) = ctx.aut.untils[k];
            let bit = 1u64 << k;
            let left = ctx.aut.eval(lhs, ctx.next_letter, t);
            let right = ctx.aut.eval(rhs, ctx.next_letter, t);
            let mut can_false = !right;
            let mut can_true = right || left;
            if !ctx.first
                && ctx.aut.eval(lhs, ctx.prev_letter, ctx.prev_s)
                && !ctx.aut.eval(rhs, ctx.prev_letter, ctx.prev_s)
            {
                if (ctx.prev_s & bit) != 0 {
                    can_false = false;
                } else {
                    can_true = false;
                }
            }
            if can_false {
                assign(ctx, k + 1, t, out);
            }
            if can_true {
                assign(ctx, k + 1, t | bit, out);
            }
        }
        let ctx = StepCtx {
            aut: self,
            prev_letter,
            prev_s,
            first,
            next_letter,
        };
        assign(&ctx, 0, 0, out);
    }

    fn accept_mask(&self, letter: u64, s: u64) -> u64 {
        let mut mask = 0u64;
        for (k, (_, rhs)) in self.untils.iter().enumerate() {
            let bit = 1u64 << k;
            if (s & bit) == 0 || self.eval(rhs, letter, s) {
                mask |= bit;
            }
        }
        mask
    }

    fn all_accept(&self) -> u64 {
        match self.untils.len() {
            0 => 0,
            64 => u64::MAX,
            m => (1u64 << m) - 1,
        }
    }

    fn stuck_accepts(&self, letter: u64, s: u64) -> bool {
        let mut t = 0u64;
        for (k, (_, rhs)) in self.untils.iter().enumerate() {
            if self.eval(rhs, letter, t) {
                t |= 1u64 << k;
            }
        }
        s == t
    }
}

#[derive(Clone, Copy)]
struct ProdEdge {
    to: usize,
    /// Index of the underlying edge in `graph.adj[from_state]`.
    orig_edge: usize,
    act: usize,
    fault: bool,
}

/// Check an arbitrary LTL property `formula` against `graph` whose states are
/// labeled by atom bitmasks `letters[s]`. Returns `Ok(None)` when every fair
/// infinite run from state 0 satisfies `formula`, or `Ok(Some(lasso))` for a
/// counterexample.
pub(crate) fn check_ltl(
    graph: &Graph<'_>,
    formula: &Ltl,
    letters: &[u64],
) -> Result<Option<Lasso>, String> {
    let negated = Ltl::not(formula.clone());
    let aut = Automaton::new(negated)?;
    let all_accept = aut.all_accept();

    // Build the reachable product graph via BFS from state 0.
    let mut ids: HashMap<(usize, u64), usize> = HashMap::new();
    let mut prod_state: Vec<usize> = Vec::new();
    let mut prod_accept: Vec<u64> = Vec::new();
    let mut prod_stuck: Vec<bool> = Vec::new();
    let mut prod_dist: Vec<usize> = Vec::new();
    let mut prod_parent: Vec<Option<(usize, usize)>> = Vec::new(); // (prev_prod, prod_edge_idx)
    let mut prod_adj: Vec<Vec<ProdEdge>> = Vec::new();
    let mut queue = VecDeque::new();

    let mut succ_buf = Vec::new();
    aut.successors(0, 0, true, letters[0], &mut succ_buf);
    for s in succ_buf.drain(..) {
        let id = prod_state.len();
        ids.insert((0, s), id);
        prod_state.push(0);
        prod_accept.push(aut.accept_mask(letters[0], s));
        prod_stuck.push(aut.stuck_accepts(letters[0], s));
        prod_dist.push(0);
        prod_parent.push(None);
        prod_adj.push(Vec::new());
        queue.push_back(id);
    }

    // Track automaton state per product node for successor generation.
    let mut prod_aut: Vec<u64> =
        ids.iter()
            .fold(vec![0u64; prod_state.len()], |mut v, (&(_, s), &id)| {
                v[id] = s;
                v
            });

    while let Some(pid) = queue.pop_front() {
        let v = prod_state[pid];
        let s = prod_aut[pid];
        let d = prod_dist[pid];
        for (ei, e) in graph.adj[v].iter().enumerate() {
            let w = e.to;
            let fault = e.kind.is_crash() || graph.fairness[e.act] == Fairness::Fault;
            succ_buf.clear();
            aut.successors(letters[v], s, false, letters[w], &mut succ_buf);
            for t in succ_buf.drain(..) {
                let next_pid = match ids.get(&(w, t)) {
                    Some(&existing) => existing,
                    None => {
                        let id = prod_state.len();
                        ids.insert((w, t), id);
                        prod_state.push(w);
                        prod_aut.push(t);
                        prod_accept.push(aut.accept_mask(letters[w], t));
                        prod_stuck.push(aut.stuck_accepts(letters[w], t));
                        prod_dist.push(d + 1);
                        prod_parent.push(Some((pid, prod_adj[pid].len())));
                        prod_adj.push(Vec::new());
                        queue.push_back(id);
                        id
                    }
                };
                prod_adj[pid].push(ProdEdge {
                    to: next_pid,
                    orig_edge: ei,
                    act: e.act,
                    fault,
                });
            }
        }
    }

    // 1. Check for a fair stutter counterexample (shortest stem).
    let mut best_stutter: Option<(usize, usize)> = None; // (dist, pid)
    for pid in 0..prod_state.len() {
        let v = prod_state[pid];
        if !graph.complete[v] || !prod_stuck[pid] {
            continue;
        }
        let fair_enabled = (0..graph.fairness.len()).any(|a| {
            matches!(graph.fairness[a], Fairness::Weak | Fairness::Strong) && graph.enabled(v, a)
        });
        if !fair_enabled {
            let d = prod_dist[pid];
            if best_stutter.is_none_or(|(bd, _)| d < bd) {
                best_stutter = Some((d, pid));
            }
        }
    }

    // 2. Find the shallowest fair accepting SCC over complete nodes and non-fault edges.
    let pn = prod_state.len();
    let allowed: Vec<bool> = (0..pn).map(|p| graph.complete[prod_state[p]]).collect();
    let mut work = prod_sccs(&prod_adj, &allowed);
    let mut best_scc: Option<(usize, Vec<usize>)> = None;

    while let Some(comp) = work.pop() {
        let mut member = vec![false; pn];
        let mut acc = 0u64;
        for &p in &comp {
            member[p] = true;
            acc |= prod_accept[p];
        }
        if acc != all_accept {
            continue;
        }
        let mut has_edge = false;
        let mut taken = vec![false; graph.fairness.len()];
        for &p in &comp {
            for e in &prod_adj[p] {
                if !e.fault && member[e.to] {
                    has_edge = true;
                    taken[e.act] = true;
                }
            }
        }
        if !has_edge {
            continue;
        }
        // Emerson–Lei fairness check.
        let mut failed_weak = false;
        let mut split_strong: Option<usize> = None;
        for (a, &f) in graph.fairness.iter().enumerate() {
            match f {
                Fairness::Weak
                    if !taken[a] && comp.iter().all(|&p| graph.enabled(prod_state[p], a)) =>
                {
                    failed_weak = true;
                    break;
                }
                Fairness::Strong
                    if !taken[a] && comp.iter().any(|&p| graph.enabled(prod_state[p], a)) =>
                {
                    split_strong = Some(a);
                    break;
                }
                _ => {}
            }
        }
        if failed_weak {
            continue;
        }
        if let Some(a) = split_strong {
            let mut rest = vec![false; pn];
            for &p in &comp {
                if !graph.enabled(prod_state[p], a) {
                    rest[p] = true;
                }
            }
            work.extend(prod_sccs(&prod_adj, &rest));
            continue;
        }
        let d = comp
            .iter()
            .map(|&p| prod_dist[p])
            .min()
            .unwrap_or(usize::MAX);
        if best_scc.as_ref().is_none_or(|(bd, _)| d < *bd) {
            best_scc = Some((d, comp));
        }
    }

    // Prefer whichever counterexample has the shorter stem (stutter breaks ties).
    let use_stutter = match (&best_stutter, &best_scc) {
        (Some((sd, _)), Some((cd, _))) => *sd <= *cd,
        (Some(_), None) => true,
        _ => false,
    };

    if use_stutter {
        let (_, pid) = best_stutter.unwrap();
        let stem = prod_stem(pid, &prod_parent, &prod_state, &prod_adj);
        return Ok(Some(Lasso {
            stem,
            trigger: prod_state[pid],
            entry: prod_state[pid],
            cycle: Vec::new(),
        }));
    }

    let Some((_, comp)) = best_scc else {
        return Ok(None);
    };
    let entry_pid = *comp
        .iter()
        .min_by_key(|&&p| (prod_dist[p], p))
        .expect("non-empty SCC");
    let stem = prod_stem(entry_pid, &prod_parent, &prod_state, &prod_adj);
    let cycle = stitch_prod_cycle(
        graph,
        &comp,
        entry_pid,
        aut.untils.len(),
        &prod_state,
        &prod_accept,
        &prod_adj,
    );
    Ok(Some(Lasso {
        stem,
        trigger: prod_state[entry_pid],
        entry: prod_state[entry_pid],
        cycle,
    }))
}

fn prod_stem(
    target: usize,
    parents: &[Option<(usize, usize)>],
    prod_state: &[usize],
    prod_adj: &[Vec<ProdEdge>],
) -> Vec<Hop> {
    let mut hops = Vec::new();
    let mut cur = target;
    while let Some((prev, pei)) = parents[cur] {
        let e = prod_adj[prev][pei];
        hops.push((prod_state[prev], e.orig_edge));
        cur = prev;
    }
    hops.reverse();
    hops
}

fn stitch_prod_cycle(
    graph: &Graph<'_>,
    comp: &[usize],
    entry: usize,
    num_accept: usize,
    prod_state: &[usize],
    prod_accept: &[u64],
    prod_adj: &[Vec<ProdEdge>],
) -> Vec<Hop> {
    enum Waypoint {
        Node(usize),
        Edge(usize, usize), // (from_pid, prod_edge_idx)
    }

    let pn = prod_state.len();
    let mut member = vec![false; pn];
    for &p in comp {
        member[p] = true;
    }

    let internal_edge_of = |act: usize| -> Option<(usize, usize)> {
        comp.iter().find_map(|&p| {
            prod_adj[p]
                .iter()
                .position(|e| !e.fault && e.act == act && member[e.to])
                .map(|ei| (p, ei))
        })
    };

    let mut waypoints = Vec::new();
    let mut covered = prod_accept[entry];
    for k in 0..num_accept {
        let bit = 1u64 << k;
        if (covered & bit) == 0 {
            if let Some(&p) = comp.iter().find(|&&p| (prod_accept[p] & bit) != 0) {
                waypoints.push(Waypoint::Node(p));
                covered |= prod_accept[p];
            }
        }
    }
    for (a, &fair) in graph.fairness.iter().enumerate() {
        let everywhere = comp.iter().all(|&p| graph.enabled(prod_state[p], a));
        let somewhere = comp.iter().any(|&p| graph.enabled(prod_state[p], a));
        match fair {
            Fairness::Weak if everywhere => {
                if let Some((p, ei)) = internal_edge_of(a) {
                    waypoints.push(Waypoint::Edge(p, ei));
                }
            }
            Fairness::Weak if somewhere => {
                if let Some(&p) = comp.iter().find(|&&p| !graph.enabled(prod_state[p], a)) {
                    waypoints.push(Waypoint::Node(p));
                }
            }
            Fairness::Strong if somewhere => {
                if let Some((p, ei)) = internal_edge_of(a) {
                    waypoints.push(Waypoint::Edge(p, ei));
                }
            }
            _ => {}
        }
    }

    let mut prod_hops: Vec<(usize, usize)> = Vec::new();
    let mut cur = entry;
    for w in waypoints {
        match w {
            Waypoint::Node(t) => {
                prod_hops.extend(prod_path_within(prod_adj, &member, cur, t));
                cur = t;
            }
            Waypoint::Edge(from, ei) => {
                prod_hops.extend(prod_path_within(prod_adj, &member, cur, from));
                prod_hops.push((from, ei));
                cur = prod_adj[from][ei].to;
            }
        }
    }
    prod_hops.extend(prod_path_within(prod_adj, &member, cur, entry));

    // If all waypoints were satisfied right at `entry`, take one concrete cycle
    // through an internal non-fault edge out of `entry`.
    if prod_hops.is_empty() {
        if let Some(ei) = prod_adj[entry]
            .iter()
            .position(|e| !e.fault && member[e.to])
        {
            let next = prod_adj[entry][ei].to;
            prod_hops.push((entry, ei));
            prod_hops.extend(prod_path_within(prod_adj, &member, next, entry));
        }
    }

    prod_hops
        .into_iter()
        .map(|(p, ei)| (prod_state[p], prod_adj[p][ei].orig_edge))
        .collect()
}

fn prod_path_within(
    prod_adj: &[Vec<ProdEdge>],
    member: &[bool],
    from: usize,
    to: usize,
) -> Vec<(usize, usize)> {
    if from == to {
        return Vec::new();
    }
    let n = prod_adj.len();
    let mut via: Vec<Option<(usize, usize)>> = vec![None; n];
    let mut seen = vec![false; n];
    seen[from] = true;
    let mut queue = VecDeque::from([from]);
    while let Some(v) = queue.pop_front() {
        if v == to {
            break;
        }
        for (ei, e) in prod_adj[v].iter().enumerate() {
            if !e.fault && member[e.to] && !seen[e.to] {
                seen[e.to] = true;
                via[e.to] = Some((v, ei));
                queue.push_back(e.to);
            }
        }
    }
    let mut path = Vec::new();
    let mut cur = to;
    while let Some((prev, ei)) = via[cur] {
        path.push((prev, ei));
        cur = prev;
    }
    path.reverse();
    path
}

fn prod_sccs(prod_adj: &[Vec<ProdEdge>], inside: &[bool]) -> Vec<Vec<usize>> {
    let n = prod_adj.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut next = 0usize;
    let mut out = Vec::new();
    for root in 0..n {
        if !inside[root] || index[root] != usize::MAX {
            continue;
        }
        let mut calls: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&(v, ei)) = calls.last() {
            if ei < prod_adj[v].len() {
                if let Some(top) = calls.last_mut() {
                    top.1 += 1;
                }
                let e = &prod_adj[v][ei];
                if e.fault || !inside[e.to] {
                    continue;
                }
                let w = e.to;
                if index[w] == usize::MAX {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    calls.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
            } else {
                calls.pop();
                if let Some(&(u, _)) = calls.last() {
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
                    comp.sort_unstable();
                    out.push(comp);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::machine::{Edge, EdgeKind};

    fn edge(act: usize, to: usize) -> Edge {
        Edge {
            act,
            args: Vec::new(),
            choices: Vec::new(),
            kind: EdgeKind::Atomic,
            to,
        }
    }

    /// Exhaustively cross-check the general Büchi automaton (`check_ltl`)
    /// against the specialized fast-path (`Graph::find`) across all fairness
    /// combinations on a 3-state retry/toggle graph.
    #[test]
    fn buchi_agrees_with_specialized_liveness_across_fairness_combinations() {
        // State 0 -> 1 (act 0: start), 1 -> 0 (act 1: retry/fault), 1 -> 2 (act 2: succeed)
        let adj = vec![vec![edge(0, 1)], vec![edge(1, 0), edge(2, 2)], vec![]];
        let complete = vec![true, true, true];
        let parents = vec![None, Some((0, 0)), Some((1, 1))];
        // Atom 0: state == 2 (Done); Atom 1: state == 1 (Running)
        let letters = vec![0b00u64, 0b10u64, 0b01u64];

        let all_f = [
            Fairness::None,
            Fairness::Weak,
            Fairness::Strong,
            Fairness::Fault,
        ];
        for f0 in all_f {
            for f1 in all_f {
                for f2 in all_f {
                    let fairness = vec![f0, f1, f2];
                    let g = Graph {
                        adj: &adj,
                        complete: &complete,
                        fairness: &fairness,
                        parents: &parents,
                    };
                    // 1. `eventually Done`
                    let fast = g
                        .find(&[true, true, false], &[0], &[true, true, true])
                        .is_none();
                    let gen = check_ltl(&g, &Ltl::eventually(Ltl::atom(0)), &letters)
                        .unwrap()
                        .is_none();
                    assert_eq!(fast, gen, "eventually mismatch for {fairness:?}");

                    // 2. `eventually always Done`
                    let fast = g
                        .find(&[true, true, true], &[0], &[true, true, false])
                        .is_none();
                    let gen = check_ltl(&g, &Ltl::eventually(Ltl::always(Ltl::atom(0))), &letters)
                        .unwrap()
                        .is_none();
                    assert_eq!(fast, gen, "eventually always mismatch for {fairness:?}");

                    // 3. `always eventually Done`
                    let fast = g
                        .find(&[true, true, false], &[0, 1], &[true, true, true])
                        .is_none();
                    let gen = check_ltl(&g, &Ltl::always(Ltl::eventually(Ltl::atom(0))), &letters)
                        .unwrap()
                        .is_none();
                    assert_eq!(fast, gen, "always eventually mismatch for {fairness:?}");

                    // 4. `Running leads_to Done`
                    let fast = g
                        .find(&[true, true, false], &[1], &[true, true, true])
                        .is_none();
                    let gen = check_ltl(&g, &Ltl::leads_to(Ltl::atom(1), Ltl::atom(0)), &letters)
                        .unwrap()
                        .is_none();
                    assert_eq!(fast, gen, "leads_to mismatch for {fairness:?}");
                }
            }
        }
    }

    #[test]
    fn eval_possibly_ignores_crash_edges() {
        // State 0 can only reach state 1 via a crash edge, so `possibly (s == 1)` is false at 0.
        let adj = vec![
            vec![Edge {
                act: 0,
                args: Vec::new(),
                choices: Vec::new(),
                kind: EdgeKind::NodeCrash,
                to: 1,
            }],
            vec![],
        ];
        let complete = vec![true, true];
        let fairness = vec![Fairness::None];
        let parents = vec![None, Some((0, 0))];
        let g = Graph {
            adj: &adj,
            complete: &complete,
            fairness: &fairness,
            parents: &parents,
        };
        let ef = eval_possibly(&g, &[false, true]);
        assert_eq!(ef, vec![false, true]);
    }
}

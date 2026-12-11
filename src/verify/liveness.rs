//! Liveness checking on an explored state graph.
//!
//! A liveness property fails when some *fair* infinite behaviour avoids what
//! the property promises. On a finite graph every infinite behaviour ends up
//! looping inside one strongly connected component (SCC), so a violation is a
//! lasso: a finite stem from `init` followed by a cycle repeated forever.
//!
//! Every property is reduced to one question: is there a fair cycle that
//! stays inside a `region` of states, is reachable inside that region from one
//! of the `starts`, and visits an `accept` state?
//!
//! | Property              | starts                 | region | accept |
//! |-----------------------|------------------------|--------|--------|
//! | `eventually p`        | `init`, if `!p` there  | `!p`   | all    |
//! | `always eventually p` | every `!p` state       | `!p`   | all    |
//! | `eventually always p` | `init`                 | all    | `!p`   |
//! | `p leads_to q`        | every `p and !q` state | `!q`   | all    |
//!
//! Behaviours may stutter (stay in a state forever) unless fairness forbids
//! it, exactly as in TLA+. Fairness is checked per SCC with the Emerson–Lei
//! refinement: weak fairness fails when an action is enabled in every state
//! of the cycle but never taken; strong fairness fails when it is enabled in
//! some state but never taken, and then the states where it is enabled are
//! removed and the remainder searched again. `fault` actions and crashes may
//! happen only finitely often, so they never appear on a cycle.

use std::collections::VecDeque;

use super::machine::{Edge, EdgeKind};
use crate::syntax::ast::Fairness;

/// One transition of a lasso: the source state and the index of the edge in
/// its adjacency list.
pub(crate) type Hop = (usize, usize);

pub(crate) struct Lasso {
    /// From state 0 to `entry`.
    pub stem: Vec<Hop>,
    /// Where a `leads_to` was triggered, or where the stem entered the region.
    pub trigger: usize,
    /// The first state of the cycle.
    pub entry: usize,
    /// From `entry` back to `entry`. Empty: the behaviour stutters in `entry`.
    pub cycle: Vec<Hop>,
}

pub(crate) struct Graph<'a> {
    pub adj: &'a [Vec<Edge>],
    /// States whose successors were all recorded (not cut off by a bound).
    pub complete: &'a [bool],
    pub fairness: &'a [Fairness],
    /// Shortest-path tree from `init`: the hop that discovered each state.
    pub parents: &'a [Option<Hop>],
}

impl Graph<'_> {
    fn is_fault(&self, e: &Edge) -> bool {
        matches!(e.kind, EdgeKind::Crash(_)) || self.fairness[e.act] == Fairness::Fault
    }

    /// Some transition of action `act` can fire in state `n`.
    pub fn enabled(&self, n: usize, act: usize) -> bool {
        self.adj[n]
            .iter()
            .any(|e| e.act == act && !matches!(e.kind, EdgeKind::Crash(_)))
    }

    pub fn find(&self, region: &[bool], starts: &[usize], accept: &[bool]) -> Option<Lasso> {
        let n = self.adj.len();
        let ok = |s: usize| region[s] && self.complete[s];

        // Multi-source BFS inside the region.
        let mut dist = vec![usize::MAX; n];
        let mut via: Vec<Option<Hop>> = vec![None; n];
        let mut queue = VecDeque::new();
        for &s in starts {
            if ok(s) && dist[s] == usize::MAX {
                dist[s] = 0;
                queue.push_back(s);
            }
        }
        while let Some(v) = queue.pop_front() {
            for (i, e) in self.adj[v].iter().enumerate() {
                if ok(e.to) && dist[e.to] == usize::MAX {
                    dist[e.to] = dist[v] + 1;
                    via[e.to] = Some((v, i));
                    queue.push_back(e.to);
                }
            }
        }
        let inside: Vec<bool> = dist.iter().map(|d| *d != usize::MAX).collect();

        let mut best: Option<(usize, Vec<usize>)> = None;
        for comp in self.sccs(&inside) {
            if let Some(part) = self.fair_part(comp, accept) {
                let d = part.iter().map(|s| dist[*s]).min().unwrap_or(usize::MAX);
                if best.as_ref().is_none_or(|(bd, _)| d < *bd) {
                    best = Some((d, part));
                }
            }
        }
        let (_, part) = best?;
        let entry = *part.iter().min_by_key(|s| (dist[**s], **s))?;

        // Stem: init -> trigger along the shortest-path tree, then trigger -> entry inside the region.
        let mut inner = Vec::new();
        let mut cur = entry;
        while let Some((prev, i)) = via[cur] {
            inner.push((prev, i));
            cur = prev;
        }
        inner.reverse();
        let trigger = cur;
        let mut stem = Vec::new();
        let mut c = trigger;
        while let Some((prev, i)) = self.parents[c] {
            stem.push((prev, i));
            c = prev;
        }
        stem.reverse();
        stem.extend(inner);

        let cycle = self.fair_cycle(&part, entry, accept);
        Some(Lasso {
            stem,
            trigger,
            entry,
            cycle,
        })
    }

    /// The fair sub-component of `nodes` that visits `accept`, if any.
    fn fair_part(&self, nodes: Vec<usize>, accept: &[bool]) -> Option<Vec<usize>> {
        if !nodes.iter().any(|s| accept[*s]) {
            return None;
        }
        let mut member = vec![false; self.adj.len()];
        for s in &nodes {
            member[*s] = true;
        }
        let mut taken = vec![false; self.fairness.len()];
        for &s in &nodes {
            for e in &self.adj[s] {
                if member[e.to] && !self.is_fault(e) {
                    taken[e.act] = true;
                }
            }
        }
        for (a, fair) in self.fairness.iter().enumerate() {
            match fair {
                Fairness::Weak if !taken[a] && nodes.iter().all(|s| self.enabled(*s, a)) => {
                    return None;
                }
                Fairness::Strong if !taken[a] && nodes.iter().any(|s| self.enabled(*s, a)) => {
                    // Only the states where `a` is disabled can host a fair cycle.
                    let rest: Vec<bool> = (0..self.adj.len())
                        .map(|s| member[s] && !self.enabled(s, a))
                        .collect();
                    return self
                        .sccs(&rest)
                        .into_iter()
                        .find_map(|c| self.fair_part(c, accept));
                }
                _ => {}
            }
        }
        Some(nodes)
    }

    /// A concrete cycle through `part` that is fair and visits `accept`.
    fn fair_cycle(&self, part: &[usize], entry: usize, accept: &[bool]) -> Vec<Hop> {
        enum Waypoint {
            State(usize),
            Edge(Hop),
        }
        let mut member = vec![false; self.adj.len()];
        for s in part {
            member[*s] = true;
        }
        let internal_edge = |act: usize| -> Option<Hop> {
            part.iter().find_map(|&s| {
                self.adj[s]
                    .iter()
                    .position(|e| e.act == act && member[e.to] && !self.is_fault(e))
                    .map(|i| (s, i))
            })
        };
        let mut waypoints = Vec::new();
        if !accept[entry] {
            if let Some(&a) = part.iter().find(|s| accept[**s]) {
                waypoints.push(Waypoint::State(a));
            }
        }
        for (a, fair) in self.fairness.iter().enumerate() {
            let everywhere = part.iter().all(|s| self.enabled(*s, a));
            let somewhere = part.iter().any(|s| self.enabled(*s, a));
            match fair {
                Fairness::Weak if everywhere => {
                    if let Some(h) = internal_edge(a) {
                        waypoints.push(Waypoint::Edge(h));
                    }
                }
                Fairness::Weak if somewhere => {
                    if let Some(&s) = part.iter().find(|s| !self.enabled(**s, a)) {
                        waypoints.push(Waypoint::State(s));
                    }
                }
                Fairness::Strong if somewhere => {
                    if let Some(h) = internal_edge(a) {
                        waypoints.push(Waypoint::Edge(h));
                    }
                }
                _ => {}
            }
        }

        let mut cycle = Vec::new();
        let mut cur = entry;
        for w in waypoints {
            match w {
                Waypoint::State(t) => {
                    cycle.extend(self.path_within(&member, cur, t));
                    cur = t;
                }
                Waypoint::Edge((from, i)) => {
                    cycle.extend(self.path_within(&member, cur, from));
                    cycle.push((from, i));
                    cur = self.adj[from][i].to;
                }
            }
        }
        cycle.extend(self.path_within(&member, cur, entry));
        cycle
    }

    /// Shortest path from `from` to `to` using non-fault edges inside `member`.
    fn path_within(&self, member: &[bool], from: usize, to: usize) -> Vec<Hop> {
        if from == to {
            return Vec::new();
        }
        let mut via: Vec<Option<Hop>> = vec![None; self.adj.len()];
        let mut seen = vec![false; self.adj.len()];
        seen[from] = true;
        let mut queue = VecDeque::from([from]);
        while let Some(v) = queue.pop_front() {
            if v == to {
                break;
            }
            for (i, e) in self.adj[v].iter().enumerate() {
                if member[e.to] && !seen[e.to] && !self.is_fault(e) {
                    seen[e.to] = true;
                    via[e.to] = Some((v, i));
                    queue.push_back(e.to);
                }
            }
        }
        let mut path = Vec::new();
        let mut cur = to;
        while let Some((prev, i)) = via[cur] {
            path.push((prev, i));
            cur = prev;
        }
        path.reverse();
        path
    }

    /// Tarjan's SCC algorithm over the states in `inside`, iteratively (state
    /// graphs can be deep enough to overflow a recursive version).
    fn sccs(&self, inside: &[bool]) -> Vec<Vec<usize>> {
        let n = self.adj.len();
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
                if ei < self.adj[v].len() {
                    if let Some(top) = calls.last_mut() {
                        top.1 += 1;
                    }
                    let e = &self.adj[v][ei];
                    if self.is_fault(e) || !inside[e.to] {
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
}

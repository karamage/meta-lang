//! Linearizability: could these overlapping calls have run one at a time, in an
//! order that respects real time, on the machine as specified?
//!
//! The machine is the sequential specification: every action runs all of its
//! steps at once ([`atomic_successors`]). The search is Wing and Gong's, with
//! Lowe's memo of `(linearized calls, state)`. A call without a known outcome
//! (a timeout, a crashed client) may take effect at any point after it started,
//! or never.
//!
//! Linearizability is closed under prefixes, so a failure is reported at the
//! first return that no order explains, found by bisection.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use super::graph::{fmt_state, ArgList, StateMap};
use super::machine::{atomic_successors, eval_action_expr};
use crate::sema::check::SemanticModel;
use crate::sema::eval::{eval_expr, satisfies_type, EvalCtx, Val};
use crate::sema::types::Ty;
use crate::syntax::ast::*;
use crate::syntax::pretty;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The call returned and was accepted.
    Accepted,
    /// The call returned and was refused: the state must not change.
    Rejected,
    /// Nobody knows whether it happened.
    Unknown,
}

/// One call of a recorded concurrent history.
#[derive(Clone, Debug)]
pub struct Call {
    pub process: String,
    /// `None` is an atomic read of `observed`.
    pub action: Option<String>,
    pub args: Vec<(String, Val)>,
    pub start: u64,
    /// Ignored when the outcome is unknown.
    pub end: u64,
    pub outcome: Outcome,
    /// State fields the caller saw right after its call took effect.
    pub observed: BTreeMap<String, Val>,
    /// One-based line in the history file.
    pub line: usize,
}

impl Call {
    pub fn describe(&self) -> String {
        let fields = |m: &mut dyn Iterator<Item = (&String, &Val)>| {
            m.map(|(k, v)| format!("{k}: {}", v.display()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let seen = fields(&mut self.observed.iter());
        match &self.action {
            None => format!("read {{ {seen} }}"),
            Some(a) => {
                let args = fields(&mut self.args.iter().map(|(k, v)| (k, v)));
                let result = match self.outcome {
                    Outcome::Accepted => "ok",
                    Outcome::Rejected => "rejected",
                    Outcome::Unknown => "?",
                };
                let saw = if seen.is_empty() {
                    String::new()
                } else {
                    format!(", saw {{ {seen} }}")
                };
                format!("{a}({args}) → {result}{saw}")
            }
        }
    }

    fn returned(&self) -> bool {
        self.outcome != Outcome::Unknown
    }
}

#[derive(Clone, Debug)]
pub enum Linearized {
    /// One valid order, as `(call index, state after it)`. Calls with an unknown
    /// outcome that are left out never took effect in this order.
    Yes { order: Vec<(usize, String)> },
    /// No order explains the history up to and including the return of `culprit`.
    No {
        culprit: usize,
        /// Calls that had started by then, in start order.
        prefix: Vec<usize>,
        /// Why the culprit does not fit, for states the machine could be in.
        reasons: Vec<String>,
    },
    /// The search hit `max_configs` before finding an answer.
    Undecided { configs: usize },
}

/// Decide whether `calls` is linearizable with respect to `mac`.
///
/// `Err` means that the machine cannot serve as a sequential specification for
/// these calls, or that evaluating it failed.
pub fn check(
    mac: &MachineDecl,
    model: &SemanticModel,
    calls: &[Call],
    max_configs: usize,
) -> Result<Linearized, String> {
    let mut spec = SeqSpec::new(mac, model, calls)?;
    let mut order: Vec<usize> = (0..calls.len()).collect();
    order.sort_by_key(|&i| (calls[i].start, i));

    match search(&mut spec, &order, None, max_configs, None)? {
        Found::Order(steps) => {
            let order = steps
                .into_iter()
                .map(|(c, s)| (c, fmt_state(&spec.states[s])))
                .collect();
            return Ok(Linearized::Yes { order });
        }
        Found::OverBudget(configs) => return Ok(Linearized::Undecided { configs }),
        Found::None => {}
    }

    // Bisect for the first return at which the history stops being explainable.
    let mut cuts: Vec<u64> = calls
        .iter()
        .filter(|c| c.returned())
        .map(|c| c.end)
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let (mut lo, mut hi) = (0, cuts.len() - 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        match search(&mut spec, &order, Some(cuts[mid]), max_configs, None)? {
            Found::Order(_) => lo = mid + 1,
            // Over budget here only makes the reported prefix longer, never wrong.
            Found::None => hi = mid,
            Found::OverBudget(_) => break,
        }
    }
    let cut = cuts[hi];
    let culprit = *order
        .iter()
        .rfind(|&&i| calls[i].returned() && calls[i].end == cut)
        .expect("a cut is the end of a call");
    let mut last_states = Vec::new();
    search(
        &mut spec,
        &order,
        Some(cut),
        max_configs,
        Some((culprit, &mut last_states)),
    )?;
    let reasons = last_states
        .iter()
        .map(|&s| spec.misfit(culprit, s))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Linearized::No {
        culprit,
        prefix: order
            .into_iter()
            .filter(|&i| calls[i].start <= cut)
            .collect(),
        reasons,
    })
}

/// The machine as a sequential specification, with interned states and
/// memoised steps.
struct SeqSpec<'a> {
    mac: &'a MachineDecl,
    model: &'a SemanticModel,
    calls: &'a [Call],
    fields: Vec<(String, Ty)>,
    states: Vec<StateMap>,
    ids: HashMap<StateMap, usize>,
    /// States after `(state, action, args)`.
    steps: HashMap<(usize, String, ArgList), Rc<Vec<usize>>>,
}

impl<'a> SeqSpec<'a> {
    fn new(
        mac: &'a MachineDecl,
        model: &'a SemanticModel,
        calls: &'a [Call],
    ) -> Result<Self, String> {
        for c in calls {
            let Some(name) = &c.action else { continue };
            let act = mac.actions.iter().find(|a| a.name.name == *name);
            let act =
                act.ok_or_else(|| format!("machine `{}` has no action `{name}`", mac.name.name))?;
            if act.steps.is_empty() {
                return Err(format!(
                    "action `{name}` only has an `ensure`, so it does not say which state follows; give it a `step`"
                ));
            }
        }
        let mut fields = Vec::new();
        for f in &mac.state {
            let ty = model
                .resolve_type_expr_pure(&f.ty)
                .ok_or_else(|| format!("unresolved type for state field `{}`", f.name.name))?;
            fields.push((f.name.name.clone(), ty));
        }
        let mut spec = SeqSpec {
            mac,
            model,
            calls,
            fields,
            states: Vec::new(),
            ids: HashMap::new(),
            steps: HashMap::new(),
        };
        let mut init = StateMap::new();
        for (field, value) in &mac.init {
            let v = eval_expr(value, &EvalCtx::new(model)).map_err(|e| e.message)?;
            init.insert(field.name.clone(), v);
        }
        spec.intern(init)?;
        Ok(spec)
    }

    fn intern(&mut self, s: StateMap) -> Result<usize, String> {
        if let Some(&id) = self.ids.get(&s) {
            return Ok(id);
        }
        for (f, ty) in &self.fields {
            let ok = match s.get(f) {
                Some(v) => satisfies_type(v, ty, self.model).map_err(|e| e.message)?,
                None => false,
            };
            if !ok {
                return Err(format!(
                    "the model itself reaches {}, where `{f}` is not a `{}`; run `meta verify` on the spec first",
                    fmt_state(&s),
                    ty.display()
                ));
            }
        }
        let id = self.states.len();
        self.states.push(s.clone());
        self.ids.insert(s, id);
        Ok(id)
    }

    /// States after the action of call `c`, ignoring what the caller reported.
    /// Empty when the action is not enabled.
    fn step(&mut self, c: usize, state: usize) -> Result<Rc<Vec<usize>>, String> {
        let call = &self.calls[c];
        let name = call.action.as_deref().expect("only actions step");
        let key = (state, name.to_string(), call.args.clone());
        if let Some(hit) = self.steps.get(&key) {
            return Ok(hit.clone());
        }
        let act = self.action(name);
        let mut next = Vec::new();
        for s in atomic_successors(act, &self.states[state], &call.args, self.model)? {
            let id = self.intern(s)?;
            if !next.contains(&id) {
                next.push(id);
            }
        }
        let next = Rc::new(next);
        self.steps.insert(key, next.clone());
        Ok(next)
    }

    fn action(&self, name: &str) -> &'a ActionDecl {
        self.mac
            .actions
            .iter()
            .find(|a| a.name.name == name)
            .expect("checked in `new`")
    }

    /// States in which the machine may be if call `c` takes effect in `state`
    /// with exactly the outcome that was recorded.
    fn after(&mut self, c: usize, state: usize) -> Result<Vec<usize>, String> {
        let next = match (&self.calls[c].action, self.calls[c].outcome) {
            (None, _) => vec![state],
            (Some(_), Outcome::Rejected) => {
                if self.step(c, state)?.is_empty() {
                    vec![state]
                } else {
                    Vec::new()
                }
            }
            (Some(_), _) => self.step(c, state)?.to_vec(),
        };
        Ok(next.into_iter().filter(|&s| self.matches(c, s)).collect())
    }

    fn matches(&self, c: usize, state: usize) -> bool {
        self.calls[c]
            .observed
            .iter()
            .all(|(k, v)| self.states[state].get(k) == Some(v))
    }

    /// Why call `c` cannot take effect in `state`.
    fn misfit(&mut self, c: usize, state: usize) -> Result<String, String> {
        let here = fmt_state(&self.states[state]);
        let call = &self.calls[c];
        let Some(name) = call.action.clone() else {
            return Ok(format!("in {here} the read would have returned that state"));
        };
        let next = self.step(c, state)?;
        Ok(match (next.first(), self.calls[c].outcome) {
            (Some(_), Outcome::Rejected) => {
                format!("in {here} the spec accepts `{name}`, but it was rejected")
            }
            (Some(&s), _) => format!("in {here} `{name}` leads to {}", fmt_state(&self.states[s])),
            (None, Outcome::Rejected) => {
                format!("in {here} `{name}` is rejected, and the state stays as it is")
            }
            (None, _) => match self.false_guard(c, state) {
                Some(g) => format!("in {here} `require {g}` is false, but `{name}` was accepted"),
                None => format!("in {here} `{name}` is not enabled, but it was accepted"),
            },
        })
    }

    fn false_guard(&self, c: usize, state: usize) -> Option<String> {
        let call = &self.calls[c];
        let req = self.action(call.action.as_deref()?).require.as_ref()?;
        let v = eval_action_expr(req, &self.states[state], &call.args, None, self.model).ok()?;
        (v != Val::Bool(true)).then(|| pretty::expr_top(req))
    }
}

enum Found {
    Order(Vec<(usize, usize)>),
    None,
    OverBudget(usize),
}

/// Calls not yet linearized, as a linked list in start order over `1..=n`
/// with `0` as the head, so that taking a call out and putting it back is O(1).
struct Pending {
    next: Vec<usize>,
    prev: Vec<usize>,
}

impl Pending {
    fn new(n: usize) -> Self {
        Pending {
            next: (0..=n).map(|i| (i + 1) % (n + 1)).collect(),
            prev: (0..=n).map(|i| (i + n) % (n + 1)).collect(),
        }
    }

    fn take(&mut self, i: usize) {
        self.next[self.prev[i]] = self.next[i];
        self.prev[self.next[i]] = self.prev[i];
    }

    /// Undo the latest `take` that has not been undone.
    fn put_back(&mut self, i: usize) {
        self.next[self.prev[i]] = i;
        self.prev[self.next[i]] = i;
    }
}

/// A configuration on the search path: what is left to try from it, and the
/// call that led to it.
struct Frame {
    choices: Vec<(usize, usize)>,
    taken: Option<usize>,
    state: usize,
    /// Highest linearized position so far.
    high: usize,
}

const MAX_REASONS: usize = 3;

/// Search for a linearization of `order`, or of what was known at time `cut`:
/// later calls are dropped and calls still running then have no outcome yet.
///
/// `probe` collects the states in which everything but the given call is explained.
fn search(
    spec: &mut SeqSpec,
    order: &[usize],
    cut: Option<u64>,
    max_configs: usize,
    mut probe: Option<(usize, &mut Vec<usize>)>,
) -> Result<Found, String> {
    let calls = spec.calls;
    let order: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&c| cut.is_none_or(|t| calls[c].start <= t))
        .collect();
    let required = |c: usize| calls[c].returned() && cut.is_none_or(|t| calls[c].end <= t);
    let mut open = order.iter().filter(|&&c| required(c)).count();
    let mut pending = Pending::new(order.len());
    let mut seen: HashSet<(usize, Vec<usize>, usize)> = HashSet::new();
    let mut stack: Vec<Frame> = Vec::new();
    // The configuration to enter next.
    let mut enter = Some((None, 0usize, 0usize));

    loop {
        if let Some((taken, state, high)) = enter.take() {
            if open == 0 {
                let mut steps: Vec<(usize, usize)> = stack
                    .iter()
                    .filter_map(|f| f.taken.map(|p| (order[p - 1], f.state)))
                    .collect();
                steps.extend(taken.map(|p: usize| (order[p - 1], state)));
                return Ok(Found::Order(steps));
            }
            // The gaps below the highest linearized call identify the set exactly.
            let mut gaps = Vec::new();
            let mut i = pending.next[0];
            while i != 0 && i < high {
                gaps.push(i);
                i = pending.next[i];
            }
            let mut choices = Vec::new();
            if seen.insert((high, gaps, state)) {
                if seen.len() > max_configs {
                    return Ok(Found::OverBudget(max_configs));
                }
                if let Some((culprit, states)) = &mut probe {
                    if open == 1
                        && states.len() < MAX_REASONS
                        && !states.contains(&state)
                        && still_pending(&pending, &order, *culprit)
                    {
                        states.push(state);
                    }
                }
                // A call may come next unless some pending call returned before it
                // started. Later calls start later, so the first such call ends the scan.
                let mut horizon = u64::MAX;
                let mut i = pending.next[0];
                while i != 0 {
                    let c = order[i - 1];
                    if calls[c].start > horizon {
                        break;
                    }
                    let next = if required(c) {
                        horizon = horizon.min(calls[c].end);
                        spec.after(c, state)?
                    } else if calls[c].action.is_some() {
                        // Its answer, if it ever came, is not known yet: it may
                        // have taken effect in any way, or not at all.
                        spec.step(c, state)?.to_vec()
                    } else {
                        Vec::new()
                    };
                    choices.extend(next.into_iter().map(|s| (i, s)));
                    i = pending.next[i];
                }
                // `pop` takes the last one: try the earliest call first.
                choices.reverse();
            }
            stack.push(Frame {
                choices,
                taken,
                state,
                high,
            });
        }

        let Some(top) = stack.last_mut() else {
            return Ok(Found::None);
        };
        if let Some((i, state)) = top.choices.pop() {
            let high = top.high.max(i);
            pending.take(i);
            open -= usize::from(required(order[i - 1]));
            enter = Some((Some(i), state, high));
        } else {
            let done = stack.pop().expect("not empty");
            if let Some(i) = done.taken {
                pending.put_back(i);
                open += usize::from(required(order[i - 1]));
            }
        }
    }
}

fn still_pending(pending: &Pending, order: &[usize], call: usize) -> bool {
    let mut i = pending.next[0];
    while i != 0 {
        if order[i - 1] == call {
            return true;
        }
        i = pending.next[i];
    }
    false
}

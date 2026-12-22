//! The explored state graph's vocabulary, shared by the explorer and by the
//! analyses that run on its result.

use std::collections::BTreeMap;

use crate::sema::eval::{Val, THREADS_KEY};

pub(crate) type StateMap = BTreeMap<String, Val>;

pub(crate) type ArgList = Vec<(String, Val)>;

/// What a transition of the state graph does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeKind {
    /// A whole single-step (or relational) action.
    Atomic,
    /// The first step of a multi-step action; a thread starts.
    Start,
    /// Step `n` (0-based) of a running thread.
    Step(usize),
    /// A running thread crashes before step `n`.
    Crash(usize),
    /// A node crash resets all `ephemeral` state fields to `init` and drops running threads.
    NodeCrash,
}

impl EdgeKind {
    pub fn is_crash(self) -> bool {
        matches!(self, EdgeKind::Crash(_) | EdgeKind::NodeCrash)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Edge {
    pub act: usize,
    pub args: ArgList,
    pub choices: ArgList,
    pub kind: EdgeKind,
    pub to: usize,
}

/// `{ a: 1, b: true }`, followed by the running threads, if any:
/// `{ count: 1 } ‖ increment() at write [tmp: 0]`.
pub(crate) fn fmt_state(state: &StateMap) -> String {
    let inner = state
        .iter()
        .filter(|(k, _)| k.as_str() != THREADS_KEY)
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = format!("{{ {inner} }}");
    let threads = threads_of(state);
    if !threads.is_empty() {
        let mut shown: Vec<String> = Vec::new();
        let mut i = 0;
        while i < threads.len() {
            let same = threads[i..]
                .iter()
                .take_while(|t| **t == threads[i])
                .count();
            let one = fmt_thread(&threads[i]);
            shown.push(if same > 1 {
                format!("{same}× {one}")
            } else {
                one
            });
            i += same;
        }
        out.push_str(" ‖ ");
        out.push_str(&shown.join(", "));
    }
    out
}

pub(crate) fn threads_of(state: &StateMap) -> Vec<Val> {
    match state.get(THREADS_KEY) {
        Some(Val::List(ts)) => ts.clone(),
        _ => Vec::new(),
    }
}

pub(crate) fn fmt_thread(t: &Val) -> String {
    let Val::Record(r) = t else {
        return t.display();
    };
    let name = match r.get("action") {
        Some(Val::Str(s)) => s.clone(),
        _ => "?".into(),
    };
    let args = match r.get("args") {
        Some(Val::Record(a)) => a
            .iter()
            .map(|(k, v)| format!("{k}: {}", v.display()))
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    };
    let at = match r.get("at") {
        Some(Val::Str(s)) => s.clone(),
        _ => "?".into(),
    };
    let locals = match r.get("locals") {
        Some(Val::Record(l)) if !l.is_empty() => format!(
            " [{}]",
            l.iter()
                .map(|(k, v)| format!("{k}: {}", v.display()))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => String::new(),
    };
    format!("{name}({args}) at {at}{locals}")
}

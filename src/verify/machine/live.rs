//! Liveness properties on the explored graph, and how their lasso-shaped
//! counterexamples are reported.

use std::collections::BTreeSet;

use super::*;
use crate::verify::liveness::{self, Lasso};

impl Mc<'_> {
    /// Check one liveness property; false (with a diagnostic) when it fails.
    pub(super) fn check_liveness(
        &self,
        prop: &PropertyDecl,
        ex: &Explored,
        diags: &mut Vec<Diagnostic>,
    ) -> bool {
        let n = ex.states.len();
        let eval_all = |e: &Expr, diags: &mut Vec<Diagnostic>| -> Option<Vec<bool>> {
            let mut out = Vec::with_capacity(n);
            for st in &ex.states {
                match eval_pred(e, st, self.model) {
                    Ok(b) => out.push(b),
                    Err(msg) => {
                        diags.push(Diagnostic::error("E0540", msg, e.span()));
                        return None;
                    }
                }
            }
            Some(out)
        };
        let all = vec![true; n];
        let (region, starts, accept): (Vec<bool>, Vec<usize>, Vec<bool>) = match &prop.formula {
            Temporal::Always(_) => return true,
            Temporal::Eventually(p) => {
                let Some(pv) = eval_all(p, diags) else {
                    return false;
                };
                let region: Vec<bool> = pv.iter().map(|b| !b).collect();
                (region, vec![0], all)
            }
            Temporal::AlwaysEventually(p) => {
                let Some(pv) = eval_all(p, diags) else {
                    return false;
                };
                let region: Vec<bool> = pv.iter().map(|b| !b).collect();
                let starts = (0..n).filter(|s| region[*s]).collect();
                (region, starts, all)
            }
            Temporal::EventuallyAlways(p) => {
                let Some(pv) = eval_all(p, diags) else {
                    return false;
                };
                let accept: Vec<bool> = pv.iter().map(|b| !b).collect();
                (all, vec![0], accept)
            }
            Temporal::LeadsTo(p, q) => {
                let Some(pv) = eval_all(p, diags) else {
                    return false;
                };
                let Some(qv) = eval_all(q, diags) else {
                    return false;
                };
                let region: Vec<bool> = qv.iter().map(|b| !b).collect();
                let starts = (0..n).filter(|s| pv[*s] && !qv[*s]).collect();
                (region, starts, all)
            }
        };
        let fairness: Vec<Fairness> = self.mac.actions.iter().map(|a| a.fairness).collect();
        let graph = liveness::Graph {
            adj: &ex.adj,
            complete: &ex.complete,
            fairness: &fairness,
            parents: &ex.parents,
        };
        let Some(lasso) = graph.find(&region, &starts, &accept) else {
            return true;
        };

        let what = match &prop.formula {
            Temporal::Eventually(_) => "this behaviour never reaches a state where it holds",
            Temporal::AlwaysEventually(_) => "in this behaviour it stops holding for good",
            Temporal::EventuallyAlways(_) => "in this behaviour it keeps becoming false forever",
            Temporal::LeadsTo(..) => {
                "in this behaviour the trigger holds but the response never follows"
            }
            Temporal::Always(_) => unreachable!(),
        };
        let mut d = Diagnostic::error(
            "E0540",
            format!(
                "liveness property `{}` of machine `{}` fails: {what}",
                prop.name.name, self.mac.name.name
            ),
            prop.span,
        )
        .label("violated by an infinite fair behaviour")
        .note(self.render_lasso(ex, &lasso, matches!(prop.formula, Temporal::LeadsTo(..))));

        // Which actions could have left the loop, and why did the scheduler not take them?
        let mut loop_set: BTreeSet<usize> = lasso.cycle.iter().map(|(s, _)| *s).collect();
        loop_set.insert(lasso.entry);
        // Prefer actions that escape the property's region (they would
        // satisfy it); otherwise any action that leaves the loop.
        let leaves = |ai: usize, escape: bool| {
            loop_set.iter().any(|s| {
                ex.adj[*s].iter().any(|e| {
                    e.act == ai
                        && !matches!(e.kind, EdgeKind::Crash(_))
                        && !loop_set.contains(&e.to)
                        && (!escape || !region[e.to])
                })
            })
        };
        let escape = (0..self.mac.actions.len()).any(|ai| leaves(ai, true));
        let mut unfair = Vec::new();
        let mut weak = Vec::new();
        for (ai, a) in self.mac.actions.iter().enumerate() {
            if a.fairness == Fairness::Fault || !leaves(ai, escape) {
                continue;
            }
            match a.fairness {
                Fairness::None => unfair.push(format!("`{}`", a.name.name)),
                Fairness::Weak => weak.push(format!("`{}`", a.name.name)),
                _ => {}
            }
        }
        let mut hints = Vec::new();
        if !unfair.is_empty() {
            let one = unfair.len() == 1;
            hints.push(format!(
                "{} could leave the loop but {} not `fair`, so the scheduler may ignore {} forever; write `fair action` if the system must eventually take {}",
                unfair.join(", "),
                if one { "is" } else { "are" },
                if one { "it" } else { "them" },
                if one { "it" } else { "one" },
            ));
        }
        if !weak.is_empty() {
            let one = weak.len() == 1;
            hints.push(format!(
                "{} could leave the loop but {} only weakly fair and the loop keeps disabling {}; `strong fair action` forces an action that is enabled again and again",
                weak.join(", "),
                if one { "is" } else { "are" },
                if one { "it" } else { "them" },
            ));
        }
        if hints.is_empty() && lasso.cycle.is_empty() {
            hints.push("no action can fire in the last state, so the behaviour stops there; add an action that makes progress, or weaken the property".to_string());
        }
        if !hints.is_empty() {
            d = d.help(hints.join("; also, "));
        }
        diags.push(d);
        false
    }

    pub(super) fn render_lasso(&self, ex: &Explored, lasso: &Lasso, mark_trigger: bool) -> String {
        let mut rows: Vec<(String, String)> = Vec::new();
        let tag = |sid: usize| -> &'static str {
            if mark_trigger && sid == lasso.trigger {
                " (trigger)"
            } else {
                ""
            }
        };
        rows.push((
            format!("state 0 (init){}", tag(0)),
            fmt_state(&ex.states[0]),
        ));
        let mut n = 0usize;
        for (from, ei) in &lasso.stem {
            let e = &ex.adj[*from][*ei];
            n += 1;
            rows.push((
                format!("step  {n}"),
                self.edge_label(e.act, &e.args, e.kind),
            ));
            rows.push((
                format!("state {n}{}", tag(e.to)),
                fmt_state(&ex.states[e.to]),
            ));
        }
        let loop_start = n;
        let mut tail = String::new();
        if lasso.cycle.is_empty() {
            tail =
                format!("  ...then it stays in state {n} forever: no fair action is enabled there");
        } else {
            rows.push((String::new(), format!("── loop from state {loop_start} ──")));
            for (i, (from, ei)) in lasso.cycle.iter().enumerate() {
                let e = &ex.adj[*from][*ei];
                n += 1;
                rows.push((
                    format!("step  {n}"),
                    self.edge_label(e.act, &e.args, e.kind),
                ));
                if i + 1 == lasso.cycle.len() {
                    tail = format!("  ...back in state {loop_start}; the loop repeats forever");
                } else {
                    rows.push((format!("state {n}"), fmt_state(&ex.states[e.to])));
                }
            }
        }
        let width = rows
            .iter()
            .map(|(l, _)| l.chars().count())
            .max()
            .unwrap_or(0)
            + 1;
        let mut out = if lasso.cycle.is_empty() {
            format!(
                "counterexample (an infinite behaviour: {} step(s), then nothing happens forever):\n",
                lasso.stem.len()
            )
        } else {
            format!(
                "counterexample (an infinite behaviour: {} step(s), then a {}-step loop forever):\n",
                lasso.stem.len(),
                lasso.cycle.len()
            )
        };
        for (label, content) in rows {
            if label.is_empty() {
                out.push_str(&format!("  {content}\n"));
            } else {
                let pad = width - label.chars().count();
                out.push_str(&format!("  {label}:{}{content}\n", " ".repeat(pad)));
            }
        }
        out.push_str(&tail);
        out
    }
}

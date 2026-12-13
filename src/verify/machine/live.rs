//! Temporal property checking (full LTL + `possibly` + per-property `assume`)
//! on the explored state graph, and lasso counterexample rendering.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::verify::liveness::{self, Lasso};
use crate::verify::ltl::{self, Ltl};

impl Mc<'_> {
    /// Effective fairness vector for `prop`, applying any `assume { ... }` overrides.
    fn effective_fairness(&self, prop: &PropertyDecl) -> Vec<Fairness> {
        let mut fairness: Vec<Fairness> = self.mac.actions.iter().map(|a| a.fairness).collect();
        for ov in &prop.assumes {
            if let Some(&idx) = self.act_index.get(&ov.action.name) {
                fairness[idx] = ov.fairness;
            }
        }
        fairness
    }

    /// Check one temporal property; false (with a diagnostic) when it fails.
    pub(super) fn check_liveness(
        &self,
        prop: &PropertyDecl,
        ex: &Explored,
        diags: &mut Vec<Diagnostic>,
    ) -> bool {
        if prop.formula.as_safety_invariant().is_some() {
            return true;
        }
        let n = ex.states.len();
        let fairness = self.effective_fairness(prop);
        for (ai, f) in fairness.iter().enumerate() {
            if matches!(f, Fairness::Weak | Fairness::Strong) && !self.input_plans[ai].complete {
                let reason = self.input_plans[ai]
                    .truncation_reason
                    .as_deref()
                    .unwrap_or("action inputs were sampled");
                diags.push(
                    Diagnostic::error(
                        "E0539",
                        format!(
                            "liveness property `{}` of machine `{}` is unknown: fair action `{}` has sampled inputs ({reason})",
                            prop.name.name, self.mac.name.name, self.mac.actions[ai].name.name
                        ),
                        prop.span,
                    )
                    .label("fairness depends on complete action enabledness")
                    .help("narrow the fair action's parameter domain so all inputs can be enumerated"),
                );
                return false;
            }
        }
        let graph = liveness::Graph {
            adj: &ex.adj,
            complete: &ex.complete,
            fairness: &fairness,
            parents: &ex.parents,
        };

        // Fast path for the 4 classic patterns (keeps trigger-marking and exact
        // region-escape hints identical to previous releases).
        let simple = self.check_simple_liveness(prop, ex, &graph, diags);
        let (lasso, escape_region, mark_trigger, what) = match simple {
            SimpleCheck::Handled(ok) => return ok,
            SimpleCheck::UseGeneral => {
                let mut atom_vals: Vec<Vec<bool>> = Vec::new();
                let mut atom_cache: BTreeMap<String, u8> = BTreeMap::new();
                let ltl_formula = match self.lower_temporal(
                    &prop.formula,
                    ex,
                    &graph,
                    &mut atom_vals,
                    &mut atom_cache,
                ) {
                    Ok(f) => f,
                    Err(msg) => {
                        diags.push(Diagnostic::error("E0540", msg, prop.span));
                        return false;
                    }
                };
                let mut letters = vec![0u64; n];
                for (bit, vals) in atom_vals.iter().enumerate() {
                    for (s, &v) in vals.iter().enumerate() {
                        if v {
                            letters[s] |= 1u64 << bit;
                        }
                    }
                }
                match ltl::check_ltl(&graph, &ltl_formula, &letters) {
                    Ok(None) => return true,
                    Ok(Some(lasso)) => (
                        lasso,
                        None::<Vec<bool>>,
                        false,
                        "violated by this fair infinite behaviour",
                    ),
                    Err(msg) => {
                        diags.push(Diagnostic::error("E0540", msg, prop.span));
                        return false;
                    }
                }
            }
        };

        self.emit_liveness_diag(
            prop,
            ex,
            &fairness,
            &LassoReport {
                lasso: &lasso,
                region: escape_region.as_deref(),
                mark_trigger,
                what,
            },
            diags,
        );
        false
    }

    fn check_simple_liveness(
        &self,
        prop: &PropertyDecl,
        ex: &Explored,
        graph: &liveness::Graph<'_>,
        diags: &mut Vec<Diagnostic>,
    ) -> SimpleCheck {
        let n = ex.states.len();
        let eval_all = |e: &Expr, diags: &mut Vec<Diagnostic>| -> Option<Vec<bool>> {
            let mut out = Vec::with_capacity(n);
            for st in &ex.states {
                match self.eval_pred_in(e, st) {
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
        let (region, starts, accept, mark_trigger, what) = match &prop.formula {
            Temporal::Eventually(inner) if matches!(inner.as_ref(), Temporal::Atom(_)) => {
                let Temporal::Atom(p) = inner.as_ref() else {
                    unreachable!()
                };
                let Some(pv) = eval_all(p, diags) else {
                    return SimpleCheck::Handled(false);
                };
                let region: Vec<bool> = pv.iter().map(|b| !b).collect();
                (
                    region,
                    vec![0],
                    all,
                    false,
                    "this behaviour never reaches a state where it holds",
                )
            }
            Temporal::Always(inner)
                if matches!(
                    inner.as_ref(),
                    Temporal::Eventually(a) if matches!(a.as_ref(), Temporal::Atom(_))
                ) =>
            {
                let Temporal::Eventually(a) = inner.as_ref() else {
                    unreachable!()
                };
                let Temporal::Atom(p) = a.as_ref() else {
                    unreachable!()
                };
                let Some(pv) = eval_all(p, diags) else {
                    return SimpleCheck::Handled(false);
                };
                let region: Vec<bool> = pv.iter().map(|b| !b).collect();
                let starts = (0..n).filter(|s| region[*s]).collect();
                (
                    region,
                    starts,
                    all,
                    false,
                    "in this behaviour it stops holding for good",
                )
            }
            Temporal::Eventually(inner)
                if matches!(
                    inner.as_ref(),
                    Temporal::Always(a) if matches!(a.as_ref(), Temporal::Atom(_))
                ) =>
            {
                let Temporal::Always(a) = inner.as_ref() else {
                    unreachable!()
                };
                let Temporal::Atom(p) = a.as_ref() else {
                    unreachable!()
                };
                let Some(pv) = eval_all(p, diags) else {
                    return SimpleCheck::Handled(false);
                };
                let accept: Vec<bool> = pv.iter().map(|b| !b).collect();
                (
                    all,
                    vec![0],
                    accept,
                    false,
                    "in this behaviour it keeps becoming false forever",
                )
            }
            Temporal::LeadsTo(lhs, rhs)
                if matches!(
                    (lhs.as_ref(), rhs.as_ref()),
                    (Temporal::Atom(_), Temporal::Atom(_))
                ) =>
            {
                let (Temporal::Atom(p), Temporal::Atom(q)) = (lhs.as_ref(), rhs.as_ref()) else {
                    unreachable!()
                };
                let Some(pv) = eval_all(p, diags) else {
                    return SimpleCheck::Handled(false);
                };
                let Some(qv) = eval_all(q, diags) else {
                    return SimpleCheck::Handled(false);
                };
                let region: Vec<bool> = qv.iter().map(|b| !b).collect();
                let starts = (0..n).filter(|s| pv[*s] && !qv[*s]).collect();
                (
                    region,
                    starts,
                    all,
                    true,
                    "in this behaviour the trigger holds but the response never follows",
                )
            }
            _ => return SimpleCheck::UseGeneral,
        };

        let Some(lasso) = graph.find(&region, &starts, &accept) else {
            return SimpleCheck::Handled(true);
        };
        self.emit_liveness_diag(
            prop,
            ex,
            graph.fairness,
            &LassoReport {
                lasso: &lasso,
                region: Some(&region),
                mark_trigger,
                what,
            },
            diags,
        );
        SimpleCheck::Handled(false)
    }

    fn lower_temporal(
        &self,
        t: &Temporal,
        ex: &Explored,
        graph: &liveness::Graph<'_>,
        atoms: &mut Vec<Vec<bool>>,
        cache: &mut BTreeMap<String, u8>,
    ) -> Result<Ltl, String> {
        let alloc_atom = |key: String,
                          vals: Vec<bool>,
                          atoms: &mut Vec<Vec<bool>>,
                          cache: &mut BTreeMap<String, u8>|
         -> Result<Ltl, String> {
            if let Some(&id) = cache.get(&key) {
                return Ok(Ltl::atom(id));
            }
            if atoms.len() >= 64 {
                return Err(
                    "temporal formula has more than 64 distinct atomic propositions".into(),
                );
            }
            let id = atoms.len() as u8;
            atoms.push(vals);
            cache.insert(key, id);
            Ok(Ltl::atom(id))
        };

        match t {
            Temporal::Atom(e) => {
                let key = format!("expr:{}", crate::syntax::pretty::expr(e));
                if let Some(&id) = cache.get(&key) {
                    return Ok(Ltl::atom(id));
                }
                let mut vals = Vec::with_capacity(ex.states.len());
                for st in &ex.states {
                    vals.push(self.eval_pred_in(e, st)?);
                }
                alloc_atom(key, vals, atoms, cache)
            }
            Temporal::Possibly(inner) => {
                let key = format!("EF:{}", crate::syntax::pretty::temporal(inner));
                if let Some(&id) = cache.get(&key) {
                    return Ok(Ltl::atom(id));
                }
                let inner_vals = self.eval_state_temporal(inner, ex, graph)?;
                let ef_vals = ltl::eval_possibly(graph, &inner_vals);
                alloc_atom(key, ef_vals, atoms, cache)
            }
            Temporal::Not(a) => Ok(Ltl::not(self.lower_temporal(a, ex, graph, atoms, cache)?)),
            Temporal::And(a, b) => Ok(Ltl::and(
                self.lower_temporal(a, ex, graph, atoms, cache)?,
                self.lower_temporal(b, ex, graph, atoms, cache)?,
            )),
            Temporal::Or(a, b) => Ok(Ltl::or(
                self.lower_temporal(a, ex, graph, atoms, cache)?,
                self.lower_temporal(b, ex, graph, atoms, cache)?,
            )),
            Temporal::Implies(a, b) => Ok(Ltl::implies(
                self.lower_temporal(a, ex, graph, atoms, cache)?,
                self.lower_temporal(b, ex, graph, atoms, cache)?,
            )),
            Temporal::Always(a) => Ok(Ltl::always(
                self.lower_temporal(a, ex, graph, atoms, cache)?,
            )),
            Temporal::Eventually(a) => Ok(Ltl::eventually(
                self.lower_temporal(a, ex, graph, atoms, cache)?,
            )),
            Temporal::Until(a, b) => Ok(Ltl::until(
                self.lower_temporal(a, ex, graph, atoms, cache)?,
                self.lower_temporal(b, ex, graph, atoms, cache)?,
            )),
            Temporal::Unless(a, b) => Ok(Ltl::unless(
                self.lower_temporal(a, ex, graph, atoms, cache)?,
                self.lower_temporal(b, ex, graph, atoms, cache)?,
            )),
            Temporal::LeadsTo(a, b) => Ok(Ltl::leads_to(
                self.lower_temporal(a, ex, graph, atoms, cache)?,
                self.lower_temporal(b, ex, graph, atoms, cache)?,
            )),
        }
    }

    /// Evaluate a state-only temporal subformula (atoms, boolean ops, nested `possibly`).
    fn eval_state_temporal(
        &self,
        t: &Temporal,
        ex: &Explored,
        graph: &liveness::Graph<'_>,
    ) -> Result<Vec<bool>, String> {
        let n = ex.states.len();
        match t {
            Temporal::Atom(e) => {
                let mut out = Vec::with_capacity(n);
                for st in &ex.states {
                    out.push(self.eval_pred_in(e, st)?);
                }
                Ok(out)
            }
            Temporal::Possibly(inner) => {
                let v = self.eval_state_temporal(inner, ex, graph)?;
                Ok(ltl::eval_possibly(graph, &v))
            }
            Temporal::Not(a) => Ok(self
                .eval_state_temporal(a, ex, graph)?
                .into_iter()
                .map(|b| !b)
                .collect()),
            Temporal::And(a, b) => {
                let va = self.eval_state_temporal(a, ex, graph)?;
                let vb = self.eval_state_temporal(b, ex, graph)?;
                Ok(va.into_iter().zip(vb).map(|(x, y)| x && y).collect())
            }
            Temporal::Or(a, b) => {
                let va = self.eval_state_temporal(a, ex, graph)?;
                let vb = self.eval_state_temporal(b, ex, graph)?;
                Ok(va.into_iter().zip(vb).map(|(x, y)| x || y).collect())
            }
            Temporal::Implies(a, b) => {
                let va = self.eval_state_temporal(a, ex, graph)?;
                let vb = self.eval_state_temporal(b, ex, graph)?;
                Ok(va.into_iter().zip(vb).map(|(x, y)| !x || y).collect())
            }
            _ => Err("`possibly` cannot contain linear temporal operators".into()),
        }
    }

    fn emit_liveness_diag(
        &self,
        prop: &PropertyDecl,
        ex: &Explored,
        fairness: &[Fairness],
        report: &LassoReport<'_>,
        diags: &mut Vec<Diagnostic>,
    ) {
        let LassoReport {
            lasso,
            region,
            mark_trigger,
            what,
        } = *report;
        let mut d = Diagnostic::error(
            "E0540",
            format!(
                "liveness property `{}` of machine `{}` fails: {what}",
                prop.name.name, self.mac.name.name
            ),
            prop.span,
        )
        .label("violated by an infinite fair behaviour")
        .note(self.render_lasso(ex, lasso, mark_trigger));

        // Which actions could have left the loop, and why did the scheduler not take them?
        let mut loop_set: BTreeSet<usize> = lasso.cycle.iter().map(|(s, _)| *s).collect();
        loop_set.insert(lasso.entry);
        let leaves = |ai: usize, escape: bool| {
            loop_set.iter().any(|s| {
                ex.adj[*s].iter().any(|e| {
                    e.act == ai
                        && !e.kind.is_crash()
                        && !loop_set.contains(&e.to)
                        && (!escape || region.is_none_or(|r| !r[e.to]))
                })
            })
        };
        let escape = region.is_some() && (0..self.mac.actions.len()).any(|ai| leaves(ai, true));
        let mut unfair = Vec::new();
        let mut weak = Vec::new();
        for (ai, a) in self.mac.actions.iter().enumerate() {
            let f = fairness[ai];
            if f == Fairness::Fault || !leaves(ai, escape) {
                continue;
            }
            match f {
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
                self.edge_label(e.act, &e.args, &e.choices, e.kind),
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
                    self.edge_label(e.act, &e.args, &e.choices, e.kind),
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

enum SimpleCheck {
    Handled(bool),
    UseGeneral,
}

struct LassoReport<'a> {
    lasso: &'a Lasso,
    region: Option<&'a [bool]>,
    mark_trigger: bool,
    what: &'a str,
}

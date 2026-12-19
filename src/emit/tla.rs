//! TLA+ module (`--emit tla`), ready for TLC or Apalache.
//!
//! Enums become string sets, functions and decision tables become operators,
//! and each machine becomes `Init`/`Next`/`Spec` with `TypeOK` and one
//! operator per invariant. Untranslatable definitions are left out with a
//! comment rather than approximated.

use std::collections::{BTreeMap, BTreeSet};

use super::coverage::{Coverage, Recorder};
use super::{collect_calls, definition_order, sanitize_ident, REPO_URL};
use crate::ir::Gate;
use crate::sema::eval::{explicit_int_bounds, sample_type_domain};
use crate::sema::{SemanticModel, Ty, Val};
use crate::syntax::ast::*;
use crate::verify::VerifiedMachine;

type Tr = Result<String, String>;

pub(super) fn tla(gate: &Gate, spec_rel: &str) -> (String, Coverage) {
    let model = &gate.model;
    let mut rec = Recorder::default();
    let module = sanitize_ident(&gate.name);
    let mut out = format!(
        "---- MODULE {module} ----\n\\* Generated from {spec_rel} by meta-lang ({REPO_URL})\nEXTENDS Integers, Sequences, FiniteSets, TLC\n\n"
    );
    for (name, def) in &model.enums {
        let vs: Vec<String> = def.variants.iter().map(|v| format!("\"{v}\"")).collect();
        out.push_str(&format!("{name} == {{{}}}\n", vs.join(", ")));
    }
    if !model.enums.is_empty() {
        out.push('\n');
    }

    let mut base = Tla {
        model,
        prefix: String::new(),
        state: Vec::new(),
        post: false,
        unavailable: BTreeMap::new(),
    };
    for name in definition_order(model) {
        let kind = if model.fns.contains_key(&name) {
            "function"
        } else {
            "decision"
        };
        let def = if let Some(sig) = model.fns.get(&name) {
            let params: Vec<&str> = sig.params.iter().map(|(n, _)| n.as_str()).collect();
            base.expr(&sig.body).map(|body| {
                let mut calls = BTreeSet::new();
                collect_calls(&sig.body, &mut calls);
                let rec = if calls.contains(&name) {
                    format!("RECURSIVE {name}({})\n", vec!["_"; params.len()].join(", "))
                } else {
                    String::new()
                };
                format!("{rec}{name}({}) == {body}\n", params.join(", "))
            })
        } else if let Some((_, dec)) = model.decisions.iter().find(|(_, d)| d.name.name == name) {
            base.decision(dec)
        } else {
            continue;
        };
        match def {
            Ok(def) => {
                out.push_str(&def);
                rec.emitted(kind, &name, None, "operator");
            }
            Err(why) => {
                out.push_str(&format!("\\* `{name}` not translated: {why}\n"));
                rec.skipped(kind, &name, None, &why);
                base.unavailable.insert(name, why);
            }
        }
    }
    if !model.fns.is_empty() || !model.decisions.is_empty() {
        out.push('\n');
    }
    // Laws are constant formulas: TLC evaluates every `ASSUME` before it
    // explores any state, so a false law stops the run.
    for (_, law) in &model.laws {
        let name = &law.name.name;
        match base.expr(&law.body) {
            Ok(body) => {
                out.push_str(&format!("{name} == {body}\nASSUME {name}\n"));
                rec.emitted("law", name, None, "assume");
            }
            Err(why) => {
                out.push_str(&format!("\\* law {name} not translated: {why}\n"));
                rec.skipped("law", name, None, &why);
            }
        }
    }
    if !model.laws.is_empty() {
        out.push('\n');
    }

    let many = gate.proof.machines.len() > 1;
    for vm in &gate.proof.machines {
        let cx = Tla {
            model,
            prefix: if many {
                format!("{}_", vm.name)
            } else {
                String::new()
            },
            state: vm.state_fields.iter().map(|(f, _)| f.clone()).collect(),
            post: false,
            unavailable: base.unavailable.clone(),
        };
        out.push_str(&cx.machine(vm, &mut rec));
        out.push('\n');
    }
    if gate.proof.machines.is_empty() {
        out.push_str("\\* No `machine` declarations in this spec.\n");
    }
    out.push_str("====\n");
    (out, rec.finish("tla", spec_rel))
}

/// Record every condition of a machine that is left out as a whole.
fn skip_machine(rec: &mut Recorder, vm: &VerifiedMachine, why: &str) {
    let m = Some(vm.name.as_str());
    let mac = &vm.decl;
    rec.skipped("machine", &vm.name, None, why);
    let inherited = format!("machine `{}` not translated", vm.name);
    for a in &mac.actions {
        rec.skipped("action", &a.name.name, m, &inherited);
    }
    for i in &mac.invariants {
        rec.skipped("invariant", &i.name.name, m, &inherited);
    }
    for p in &mac.properties {
        rec.skipped("property", &p.name.name, m, &inherited);
    }
    for t in &mac.transitions {
        rec.skipped("transition", &t.name.name, m, &inherited);
    }
    for g in &mac.reachables {
        rec.skipped("reachable", &g.name.name, m, &inherited);
    }
    out_of_scope_conditions(rec, vm);
}

/// Conditions TLA+ does not carry: Markov expectations and scenarios.
fn out_of_scope_conditions(rec: &mut Recorder, vm: &VerifiedMachine) {
    let m = Some(vm.name.as_str());
    for ex in &vm.decl.expects {
        rec.out_of_scope(
            "expect",
            &crate::syntax::pretty::quant_expect(ex),
            m,
            "quantitative Markov expectations are decided only by `meta verify`",
        );
    }
    for sc in &vm.decl.scenarios {
        rec.out_of_scope(
            "scenario",
            &sc.name.name,
            m,
            "scenarios are regression tests run by `meta verify`",
        );
    }
}

struct Tla<'a> {
    model: &'a SemanticModel,
    prefix: String,
    state: Vec<String>,
    /// Inside `ensure`: bare state names are primed, `old.x` is not.
    post: bool,
    /// Definitions that could not be translated, with the reason.
    unavailable: BTreeMap<String, String>,
}

impl Tla<'_> {
    fn machine(&self, vm: &VerifiedMachine, rec: &mut Recorder) -> String {
        let p = &self.prefix;
        let mac = &vm.decl;
        let m = Some(vm.name.as_str());
        if let Some(act) = mac.actions.iter().find(|a| a.is_multi_step()) {
            let why = format!(
                "action `{}` has several steps (threads), which this exporter does not encode",
                act.name.name
            );
            skip_machine(rec, vm, &why);
            return format!("\\* machine {} not translated: {why}\n", vm.name);
        }

        // Every action is a disjunct of `Next`: leaving one out would make
        // TLC check a different machine, so the module is all or nothing.
        let mut actions = Vec::new();
        for act in &mac.actions {
            match self.action(act) {
                Ok(body) => actions.push((act, body)),
                Err(why) => {
                    let why = format!("action `{}` not translated: {why}", act.name.name);
                    skip_machine(rec, vm, &why);
                    return format!("\\* machine {} not translated: {why}\n", vm.name);
                }
            }
        }
        let done = match mac.terminal.as_ref().map(|t| self.expr(t)).transpose() {
            Ok(d) => d,
            Err(why) => {
                let why = format!("`terminal` not translated: {why}");
                skip_machine(rec, vm, &why);
                return format!("\\* machine {} not translated: {why}\n", vm.name);
            }
        };

        let mut next = Vec::new();
        let mut body = String::new();
        // `(fairness, disjunct)` for every action, for `Spec`.
        let mut fair: Vec<(Fairness, String)> = Vec::new();
        for (act, text) in &actions {
            let name = format!("{p}{}", act.name.name);
            let params: Vec<&str> = act.params.iter().map(|x| x.name.name.as_str()).collect();
            let head = if params.is_empty() {
                name.clone()
            } else {
                format!("{name}({})", params.join(", "))
            };
            body.push_str(&format!("{head} ==\n{text}\n"));
            rec.emitted("action", &act.name.name, m, "operator");
            if params.is_empty() {
                next.push(format!("  \\/ {name}"));
                fair.push((act.fairness, name.clone()));
            } else {
                let binds: Vec<String> = act
                    .params
                    .iter()
                    .map(|x| {
                        let ty = self.model.resolve_type_expr_pure(&x.ty).unwrap_or(Ty::Int);
                        format!("{} \\in {}", x.name.name, self.domain(&ty, true))
                    })
                    .collect();
                next.push(format!("  \\/ \\E {} : {head}", binds.join(", ")));
                fair.push((act.fairness, format!("\\E {} : {head}", binds.join(", "))));
            }
        }
        if let Some(t) = &done {
            // Terminal states stutter instead of deadlocking under TLC.
            body.push_str(&format!(
                "{p}Done ==\n  /\\ {t}\n  /\\ UNCHANGED {p}vars\n\n"
            ));
            next.push(format!("  \\/ {p}Done"));
        }
        body.push_str(&format!("{p}Next ==\n{}\n\n", next.join("\n")));
        let mut spec = format!("{p}Init /\\ [][{p}Next]_{p}vars");
        for (f, a) in &fair {
            match f {
                Fairness::Weak => spec.push_str(&format!("\n  /\\ WF_{p}vars({a})")),
                Fairness::Strong => spec.push_str(&format!("\n  /\\ SF_{p}vars({a})")),
                _ => {}
            }
        }
        body.push_str(&format!("{p}Spec == {spec}\n\n"));

        // Only translated conditions go into the TLC configuration comment.
        let mut invariants: Vec<String> = Vec::new();
        let mut properties: Vec<String> = Vec::new();
        for inv in &mac.invariants {
            let n = &inv.name.name;
            match self.expr(&inv.expr) {
                Ok(e) => {
                    body.push_str(&format!("{p}{n} == {e}\n"));
                    invariants.push(format!(" {p}{n}"));
                    rec.emitted("invariant", n, m, "invariant");
                }
                Err(why) => {
                    body.push_str(&format!("\\* invariant {n} not translated: {why}\n"));
                    rec.skipped("invariant", n, m, &why);
                }
            }
        }

        // Faults happen only finitely often: liveness is claimed for the
        // behaviours in which they eventually stop.
        let faults: Vec<&String> = fair
            .iter()
            .filter(|(f, _)| *f == Fairness::Fault)
            .map(|(_, a)| a)
            .collect();
        let guard = if faults.is_empty() {
            String::new()
        } else {
            let any: Vec<String> = faults.iter().map(|a| format!("({a})")).collect();
            body.push_str(&format!(
                "{p}FaultsStop == <>[][~({})]_{p}vars\n",
                any.join(" \\/ ")
            ));
            format!("{p}FaultsStop => ")
        };
        for prop in &mac.properties {
            let n = &prop.name.name;
            let text = if !prop.assumes.is_empty() {
                Err("per-property `assume` overrides are not translated to TLA+".into())
            } else {
                self.temporal(&prop.formula, &guard)
            };
            match text {
                Ok(b) => {
                    body.push_str(&format!("{p}{n} == {b}\n"));
                    if prop.formula.as_safety_invariant().is_none() {
                        properties.push(format!(" {p}{n}"));
                        rec.emitted("property", n, m, "property");
                    } else {
                        invariants.push(format!(" {p}{n}"));
                        rec.emitted("property", n, m, "invariant");
                    }
                }
                Err(why) => {
                    body.push_str(&format!("\\* property {n} not translated: {why}\n"));
                    rec.skipped("property", n, m, &why);
                }
            }
        }
        for rule in &mac.transitions {
            let n = &rule.name.name;
            match self.post().expr(&rule.expr) {
                Ok(e) => {
                    body.push_str(&format!("{p}{n} == [][{e}]_{p}vars\n"));
                    properties.push(format!(" {p}{n}"));
                    rec.emitted("transition", n, m, "property");
                }
                Err(why) => {
                    body.push_str(&format!("\\* transition {n} not translated: {why}\n"));
                    rec.skipped("transition", n, m, &why);
                }
            }
        }
        for goal in &mac.reachables {
            let n = &goal.name.name;
            match self.expr(&goal.expr) {
                Ok(e) => {
                    body.push_str(&format!(
                        "\\* reachable {n}: check INVARIANT {p}{n}_Unreached and expect TLC to report a violation (the witness)\n{p}{n}_Unreached == ~({e})\n"
                    ));
                    rec.emitted("reachable", n, m, "invariant");
                }
                Err(why) => {
                    body.push_str(&format!("\\* reachable {n} not translated: {why}\n"));
                    rec.skipped("reachable", n, m, &why);
                }
            }
        }
        out_of_scope_conditions(rec, vm);
        rec.emitted("machine", &vm.name, None, "module");

        let vars: Vec<String> = self.state.iter().map(|f| format!("{p}{f}")).collect();
        let mut out = format!(
            "\\* machine {}\n\\* TLC: SPECIFICATION {p}Spec  INVARIANTS {p}TypeOK{}{}\nVARIABLES {}\n{p}vars == <<{}>>\n\n",
            vm.name,
            invariants.concat(),
            if properties.is_empty() {
                String::new()
            } else {
                format!("  PROPERTIES{}", properties.concat())
            },
            vars.join(", "),
            vars.join(", ")
        );
        let types: Vec<String> = vm
            .state_fields
            .iter()
            .map(|(f, ty)| format!("  /\\ {p}{f} \\in {}", self.domain(ty, false)))
            .collect();
        out.push_str(&format!("{p}TypeOK ==\n{}\n\n", types.join("\n")));
        out.push_str(&format!("{p}Init ==\n"));
        for (f, v) in &vm.init_state {
            out.push_str(&format!("  /\\ {p}{f} = {}\n", val(v)));
        }
        out.push('\n');
        out.push_str(&body);
        out
    }

    fn temporal(&self, t: &Temporal, guard: &str) -> Tr {
        if let Some(e) = t.as_safety_invariant() {
            return self.expr(e);
        }
        fn inner(tla: &Tla<'_>, t: &Temporal) -> Tr {
            match t {
                Temporal::Atom(e) => tla.expr(e),
                Temporal::Not(a) => Ok(format!("~({})", inner(tla, a)?)),
                Temporal::And(a, b) => {
                    Ok(format!("(({}) /\\ ({}))", inner(tla, a)?, inner(tla, b)?))
                }
                Temporal::Or(a, b) => {
                    Ok(format!("(({}) \\/ ({}))", inner(tla, a)?, inner(tla, b)?))
                }
                Temporal::Implies(a, b) => {
                    Ok(format!("(({}) => ({}))", inner(tla, a)?, inner(tla, b)?))
                }
                Temporal::Always(a) => Ok(format!("[]({})", inner(tla, a)?)),
                Temporal::Eventually(a) => Ok(format!("<>({})", inner(tla, a)?)),
                Temporal::LeadsTo(a, b) => {
                    Ok(format!("(({}) ~> ({}))", inner(tla, a)?, inner(tla, b)?))
                }
                Temporal::Until(..) => Err("`until` is not supported by TLC".into()),
                Temporal::Unless(..) => Err("`unless` is not supported by TLC".into()),
                Temporal::Possibly(_) => {
                    Err("`possibly` (CTL EF) cannot be expressed in TLA+".into())
                }
            }
        }
        match t {
            Temporal::Always(a) if matches!(a.as_ref(), Temporal::Eventually(p) if matches!(p.as_ref(), Temporal::Atom(_))) =>
            {
                let Temporal::Eventually(p) = a.as_ref() else {
                    unreachable!()
                };
                let Temporal::Atom(e) = p.as_ref() else {
                    unreachable!()
                };
                self.expr(e).map(|e| format!("{guard}[]<>({e})"))
            }
            Temporal::Eventually(a) if matches!(a.as_ref(), Temporal::Always(p) if matches!(p.as_ref(), Temporal::Atom(_))) =>
            {
                let Temporal::Always(p) = a.as_ref() else {
                    unreachable!()
                };
                let Temporal::Atom(e) = p.as_ref() else {
                    unreachable!()
                };
                self.expr(e).map(|e| format!("{guard}<>[]({e})"))
            }
            _ => inner(self, t).map(|s| format!("{guard}{s}")),
        }
    }

    fn action(&self, act: &ActionDecl) -> Tr {
        let p = &self.prefix;
        let mut lines = Vec::new();
        if let Some(req) = &act.require {
            lines.push(self.expr(req)?);
        }
        if act.is_multi_step() {
            return Err("multi-step actions (threads) are not encoded".into());
        }
        step_is_encodable(act)?;
        match act.step() {
            Some(steps) => {
                let mut assigned = BTreeSet::new();
                for (f, e) in steps {
                    assigned.insert(f.name.clone());
                    lines.push(format!("{p}{}' = {}", f.name, self.expr(e)?));
                }
                if let Some(ens) = &act.ensure {
                    lines.push(self.post().expr(ens)?);
                }
                let same: Vec<String> = self
                    .state
                    .iter()
                    .filter(|f| !assigned.contains(*f))
                    .map(|f| format!("{p}{f}"))
                    .collect();
                if !same.is_empty() {
                    lines.push(format!("UNCHANGED <<{}>>", same.join(", ")));
                }
            }
            None => {
                let ens = act.ensure.as_ref().ok_or("no `step` or `ensure`")?;
                lines.push(self.post().expr(ens)?);
            }
        }
        Ok(lines
            .iter()
            .map(|l| format!("  /\\ {l}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n")
    }

    fn post(&self) -> Tla<'_> {
        Tla {
            model: self.model,
            prefix: self.prefix.clone(),
            state: self.state.clone(),
            post: true,
            unavailable: self.unavailable.clone(),
        }
    }

    fn decision(&self, dec: &DecisionDecl) -> Tr {
        let params: Vec<&str> = dec.params.iter().map(|p| p.name.name.as_str()).collect();
        // Nested IF keeps first-match semantics; the last row is the
        // fallback because the table was proved complete.
        let mut body: Option<String> = None;
        for row in dec.rows.iter().rev() {
            let out = self.expr(&row.output)?;
            body = Some(match body {
                None => out,
                Some(rest) => {
                    let conds: Vec<String> = row
                        .pats
                        .iter()
                        .zip(&params)
                        .map(|(pat, v)| self.pat(pat, v))
                        .collect::<Result<_, _>>()?;
                    let conds: Vec<String> = conds.into_iter().filter(|c| c != "TRUE").collect();
                    let cond = if conds.is_empty() {
                        "TRUE".to_string()
                    } else {
                        conds.join(" /\\ ")
                    };
                    format!("IF {cond} THEN {out} ELSE {rest}")
                }
            });
        }
        Ok(format!(
            "{}({}) == {}\n",
            dec.name.name,
            params.join(", "),
            body.unwrap_or_default()
        ))
    }

    fn pat(&self, pat: &DecisionPat, var: &str) -> Tr {
        Ok(match pat {
            DecisionPat::Wildcard(_) => "TRUE".into(),
            DecisionPat::Bool(b, _) => format!("{var} = {}", if *b { "TRUE" } else { "FALSE" }),
            DecisionPat::Int(n, _) => format!("{var} = {n}"),
            DecisionPat::Str(s) => format!("{var} = {:?}", s.value),
            DecisionPat::Ident(id) => format!("{var} = \"{}\"", id.name),
            DecisionPat::Range {
                lo, hi, inclusive, ..
            } => {
                let hi = if *inclusive { *hi } else { hi - 1 };
                format!("{var} \\in {lo}..{hi}")
            }
            DecisionPat::Compare { op, val, .. } => {
                let o = match op {
                    CmpPatOp::Lt => "<",
                    CmpPatOp::Le => "<=",
                    CmpPatOp::Gt => ">",
                    CmpPatOp::Ge => ">=",
                    CmpPatOp::Ne => "#",
                };
                format!("{var} {o} {val}")
            }
            DecisionPat::Or(alts, _) => {
                let alts: Vec<String> = alts
                    .iter()
                    .map(|a| self.pat(a, var))
                    .collect::<Result<_, _>>()?;
                format!("({})", alts.join(" \\/ "))
            }
            DecisionPat::Some(..) => return Err("`Some(..)` patterns are not encoded".into()),
        })
    }

    /// A TLA+ set for a type. `finite` asks for a set TLC can enumerate
    /// (action parameters); it falls back to the values `meta verify` used.
    fn domain(&self, ty: &Ty, finite: bool) -> String {
        match ty.base() {
            Ty::Bool => return "BOOLEAN".into(),
            Ty::Str if !finite => return "STRING".into(),
            Ty::Enum(e) => return e.clone(),
            _ => {}
        }
        // `Int where self in [a, b]` is exactly the set `{a, b}`.
        if let [(
            b,
            Expr::Binary {
                op: BinOp::In,
                lhs,
                rhs,
                ..
            },
        )] = refinement_preds(ty).as_slice()
        {
            if let (Expr::Var(v), Expr::List(xs, _)) = (lhs.as_ref(), rhs.as_ref()) {
                if (v.name == *b || v.name == "self")
                    && xs.iter().all(|x| matches!(x, Expr::Int(..)))
                {
                    if let Ok(items) = self.list(xs) {
                        return format!("{{{items}}}");
                    }
                }
            }
        }
        if let (Ty::Int, Some((lo, hi))) = (ty.base(), explicit_int_bounds(ty)) {
            let range = format!("{lo}..{hi}");
            let preds = refinement_preds(ty);
            let only_bounds = preds.iter().all(|(b, p)| is_bound(p, b));
            if only_bounds {
                return range;
            }
            // Every layer of a refinement binds `self` (or its own binder);
            // the outermost binder names the set-comprehension variable.
            let var = preds.first().map(|(b, _)| b.clone()).unwrap_or_default();
            let conj: Result<Vec<String>, String> = preds
                .iter()
                .filter(|(b, p)| !is_bound(p, b))
                .map(|(_, p)| self.expr(p))
                .collect();
            if let (Ok(c), true) = (conj, preds.iter().all(|(b, _)| *b == var)) {
                return format!("{{{var} \\in {range} : {}}}", c.join(" /\\ "));
            }
        }
        if !finite {
            if let Ty::Int = ty.base() {
                return "Int".into();
            }
        }
        let sampled = sample_type_domain(ty, self.model, &BTreeSet::new());
        let items: Vec<String> = sampled.iter().map(val).collect();
        format!("{{{}}}", items.join(", "))
    }

    fn expr(&self, e: &Expr) -> Tr {
        let p = &self.prefix;
        Ok(match e {
            Expr::Int(n, _) => n.to_string(),
            Expr::Bool(b, _) => if *b { "TRUE" } else { "FALSE" }.into(),
            Expr::Str(s) => format!("{:?}", s.value),
            Expr::Var(id) if id.name == "None" => {
                return Err("`Option` values are not encoded".into())
            }
            Expr::Var(id) => {
                if self.model.variant_owner.contains_key(&id.name) {
                    format!("\"{}\"", id.name)
                } else if self.state.contains(&id.name) {
                    let prime = if self.post { "'" } else { "" };
                    format!("{p}{}{prime}", id.name)
                } else {
                    id.name.clone()
                }
            }
            Expr::Field { base, field, .. } => match base.as_ref() {
                Expr::Var(v) if self.post && v.name == "old" => format!("{p}{}", field.name),
                other => format!("{}.{}", self.expr(other)?, field.name),
            },
            Expr::List(xs, _) => format!("<<{}>>", self.list(xs)?),
            Expr::Set(xs, _) => format!("{{{}}}", self.list(xs)?),
            Expr::Map(..) => return Err("`Map` literals are not translated to TLA+".into()),
            Expr::Record { fields, .. } => {
                let fs: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| Ok(format!("{} |-> {}", k.name, self.expr(v)?)))
                    .collect::<Result<_, String>>()?;
                format!("[{}]", fs.join(", "))
            }
            Expr::With { base, updates, .. } => {
                let us: Vec<String> = updates
                    .iter()
                    .map(|(k, v)| Ok(format!("!.{} = {}", k.name, self.expr(v)?)))
                    .collect::<Result<_, String>>()?;
                format!("[{} EXCEPT {}]", self.expr(base)?, us.join(", "))
            }
            Expr::Range {
                lo, hi, inclusive, ..
            } => {
                let (l, h) = (self.expr(lo)?, self.expr(hi)?);
                if *inclusive {
                    format!("({l}..{h})")
                } else {
                    format!("({l}..({h} - 1))")
                }
            }
            Expr::Unary { op, expr, .. } => match op {
                UnaryOp::Neg => format!("(-{})", self.expr(expr)?),
                UnaryOp::Not => format!("~({})", self.expr(expr)?),
            },
            Expr::Binary { op, lhs, rhs, .. } => {
                let l = self.expr(lhs)?;
                // `x in [a, b]` is set membership in TLA+.
                let r = match (op, rhs.as_ref()) {
                    (BinOp::In | BinOp::NotIn, rhs) => self.collection(rhs)?,
                    _ => self.expr(rhs)?,
                };
                let sym = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "\\div",
                    BinOp::Rem => "%",
                    BinOp::Eq => "=",
                    BinOp::Ne => "#",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::In => "\\in",
                    BinOp::NotIn => "\\notin",
                    BinOp::And => "/\\",
                    BinOp::Or => "\\/",
                    BinOp::Implies => "=>",
                    BinOp::Iff => "<=>",
                };
                format!("({l} {sym} {r})")
            }
            Expr::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => format!(
                "(IF {} THEN {} ELSE {})",
                self.expr(cond)?,
                self.expr(then_branch)?,
                self.expr(else_branch)?
            ),
            Expr::LetIn {
                name, value, body, ..
            } => format!(
                "(LET {} == {} IN {})",
                name.name,
                self.expr(value)?,
                self.expr(body)?
            ),
            Expr::Quantifier {
                kind,
                bindings,
                body,
                ..
            } => {
                let q = match kind {
                    QuantKind::Forall => "\\A",
                    QuantKind::Exists => "\\E",
                };
                let bs: Vec<String> = bindings
                    .iter()
                    .map(|b| {
                        let d = match &b.domain {
                            QuantDomain::Expr(d) => self.expr(d)?,
                            QuantDomain::Type(te) => {
                                let ty = self
                                    .model
                                    .resolve_type_expr_pure(te)
                                    .ok_or("unresolved quantifier type")?;
                                self.domain(&ty, false)
                            }
                        };
                        Ok(format!("{} \\in {d}", b.name.name))
                    })
                    .collect::<Result<_, String>>()?;
                format!("({q} {} : {})", bs.join(", "), self.expr(body)?)
            }
            Expr::Call { func, .. } if self.unavailable.contains_key(&func.name) => {
                return Err(format!(
                    "uses `{}`, which was not translated ({})",
                    func.name, self.unavailable[&func.name]
                ))
            }
            Expr::Call { func, args, .. } => {
                let a: Vec<String> = args
                    .iter()
                    .map(|x| self.expr(x))
                    .collect::<Result<_, _>>()?;
                match (func.name.as_str(), a.as_slice()) {
                    ("abs", [x]) => format!("(IF {x} < 0 THEN -{x} ELSE {x})"),
                    ("min", [x, y]) => format!("(IF {x} <= {y} THEN {x} ELSE {y})"),
                    ("max", [x, y]) => format!("(IF {x} >= {y} THEN {x} ELSE {y})"),
                    ("len", [_]) if matches!(args[0], Expr::List(..)) => format!("Len({})", a[0]),
                    ("contains", [_, x]) => format!("({x} \\in {})", self.collection(&args[0])?),
                    (name, _)
                        if self.model.fns.contains_key(name)
                            || self.model.decision_signature(name).is_some() =>
                    {
                        format!("{name}({})", a.join(", "))
                    }
                    (name, _) => return Err(format!("built-in `{name}` is not encoded")),
                }
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                // `CASE` picks any true guard, so each guard excludes the
                // earlier arms to keep first-match semantics.
                let v = "match_value";
                let mut earlier: Vec<String> = Vec::new();
                let mut cases = Vec::new();
                let mut other = None;
                for arm in arms {
                    let body = self.expr(&arm.body)?;
                    let g = self.pat(&arm.pat, v)?;
                    if g == "TRUE" {
                        other = Some(body);
                        break;
                    }
                    let guard = earlier
                        .iter()
                        .map(|e| format!("~({e})"))
                        .chain(std::iter::once(g.clone()))
                        .collect::<Vec<_>>()
                        .join(" /\\ ");
                    cases.push(format!("{guard} -> {body}"));
                    earlier.push(g);
                }
                let mut case = format!("CASE {}", cases.join(" [] "));
                if let Some(o) = other {
                    case = if cases.is_empty() {
                        o
                    } else {
                        format!("{case} [] OTHER -> {o}")
                    };
                }
                format!("(LET {v} == {} IN {case})", self.expr(scrutinee)?)
            }
            Expr::Index { .. } => {
                return Err(format!(
                    "`{}` is not encoded",
                    crate::syntax::pretty::expr_top(e)
                ))
            }
        })
    }

    /// A collection as a TLA+ set. Lists are written as the set of their
    /// elements; anything that is not a literal is left out, because its
    /// type (sequence or set) is not known here.
    fn collection(&self, e: &Expr) -> Tr {
        match e {
            Expr::List(xs, _) | Expr::Set(xs, _) => Ok(format!("{{{}}}", self.list(xs)?)),
            Expr::Range { .. } => self.expr(e),
            _ => Err("membership in a non-literal collection is not encoded".into()),
        }
    }

    fn list(&self, xs: &[Expr]) -> Tr {
        let items: Vec<String> = xs.iter().map(|x| self.expr(x)).collect::<Result<_, _>>()?;
        Ok(items.join(", "))
    }
}

/// `(binder, predicate)` for every refinement layer of `ty`.
/// The parts of a single step that a list of assignments does not show.
pub(super) fn step_is_encodable(act: &ActionDecl) -> Result<(), String> {
    if !act.locals.is_empty() {
        return Err("`var` locals are not encoded".into());
    }
    for st in &act.steps {
        if let Some((v, _)) = st.choices.first() {
            return Err(format!(
                "`choose {}` in a step is not encoded (it would leave `{}` unbound)",
                v.name, v.name
            ));
        }
        if st.await_.is_some() {
            return Err("`await` in a step is not encoded".into());
        }
    }
    Ok(())
}

fn refinement_preds(ty: &Ty) -> Vec<(String, Expr)> {
    let mut out = Vec::new();
    let mut cur = ty;
    while let Ty::Refined {
        base, binder, pred, ..
    } = cur
    {
        out.push((binder.clone(), (**pred).clone()));
        cur = base;
    }
    out
}

/// Whether a refinement only states numeric bounds on its binder, so the
/// type is exactly `lo..hi`.
fn is_bound(e: &Expr, binder: &str) -> bool {
    let is_var = |e: &Expr| matches!(e, Expr::Var(v) if v.name == binder || v.name == "self");
    let is_lit = |e: &Expr| {
        matches!(e, Expr::Int(..))
            || matches!(e, Expr::Unary { op: UnaryOp::Neg, expr, .. } if matches!(**expr, Expr::Int(..)))
    };
    match e {
        Expr::Binary {
            op: BinOp::And,
            lhs,
            rhs,
            ..
        } => is_bound(lhs, binder) && is_bound(rhs, binder),
        Expr::Binary {
            op: BinOp::Le | BinOp::Lt | BinOp::Ge | BinOp::Gt,
            lhs,
            rhs,
            ..
        } => (is_var(lhs) && is_lit(rhs)) || (is_lit(lhs) && is_var(rhs)),
        Expr::Binary {
            op: BinOp::In,
            lhs,
            rhs,
            ..
        } => is_var(lhs) && matches!(**rhs, Expr::Range { .. }),
        _ => false,
    }
}

fn val(v: &Val) -> String {
    match v {
        Val::Int(n) => n.to_string(),
        Val::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Val::Str(s) => format!("{s:?}"),
        Val::Enum { variant, .. } => format!("\"{variant}\""),
        Val::List(xs) => format!("<<{}>>", xs.iter().map(val).collect::<Vec<_>>().join(", ")),
        Val::Set(xs) => format!("{{{}}}", xs.iter().map(val).collect::<Vec<_>>().join(", ")),
        Val::Record(fs) => format!(
            "[{}]",
            fs.iter()
                .map(|(k, v)| format!("{k} |-> {}", val(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => v.display(),
    }
}

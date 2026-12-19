//! SMT-LIB 2 proof obligations (`--emit smt2`).
//!
//! `meta verify` checks bounded domains by enumeration. This script restates
//! the same obligations over unbounded integers so an SMT solver can prove
//! them outright. Each obligation asserts the negation of a property, so
//! `unsat` means proved. Constructs the translation does not cover make an
//! obligation `skipped` (with the reason) instead of being approximated, so
//! an `unsat` answer is never a translation artifact.

use std::collections::{BTreeMap, BTreeSet};

use super::coverage::{Coverage, Recorder};
use super::{collect_calls, definition_order};
use crate::ir::Gate;
use crate::sema::{SemanticModel, Ty};
use crate::syntax::ast::*;

type Tr = Result<String, String>;

pub(super) fn smt2(gate: &Gate, spec_rel: &str) -> (String, Coverage) {
    let model = &gate.model;
    let mut rec = Recorder::default();
    let mut out = format!(
        "; SMT-LIB 2 proof obligations generated from {spec_rel} by meta-lang.\n\
         ; Run: z3 file.smt2   Every (check-sat) asserts a negated property: `unsat` = proved.\n\
         ; Invariant obligations prove the invariant is inductive (preserved by every\n\
         ; action from any state satisfying it). `sat` there means a real bug, or an\n\
         ; invariant that holds on reachable states but needs strengthening to be inductive.\n\
         ; Integers here are unbounded; meta-lang's are checked 64-bit, so an overflow that\n\
         ; `meta verify` reports as an error is not modelled. Division by a value that may\n\
         ; be zero is never encoded: SMT-LIB leaves it unspecified.\n\
         (set-logic ALL)\n\n"
    );

    for (name, def) in &model.enums {
        let ctors: Vec<String> = def.variants.iter().map(|v| format!("({v})")).collect();
        out.push_str(&format!(
            "(declare-datatypes (({name} 0)) (({})))\n",
            ctors.join(" ")
        ));
    }
    if !model.enums.is_empty() {
        out.push('\n');
    }

    let mut cx = Smt {
        model,
        renames: BTreeMap::new(),
        old: BTreeMap::new(),
        unavailable: BTreeMap::new(),
    };

    for name in definition_order(model) {
        let kind = if model.fns.contains_key(&name) {
            "function"
        } else {
            "decision"
        };
        match cx.definition(&name) {
            Ok(def) => {
                out.push_str(&def);
                rec.emitted(kind, &name, None, "definition");
            }
            Err(why) => {
                out.push_str(&format!("; `{name}` not translated: {why}\n"));
                rec.skipped(kind, &name, None, &why);
                cx.unavailable.insert(name, why);
            }
        }
    }
    out.push('\n');

    for (_, law) in &model.laws {
        out.push_str(&format!("; law {}\n", law.name.name));
        match cx.law(law) {
            Ok(body) => {
                out.push_str(&format!(
                    "(push)\n{body}(check-sat) ; expect unsat\n(pop)\n\n"
                ));
                rec.emitted("law", &law.name.name, None, "obligation");
            }
            Err(why) => {
                out.push_str(&format!("; skipped: {why}\n\n"));
                rec.skipped("law", &law.name.name, None, &why);
            }
        }
    }

    for vm in &gate.proof.machines {
        let m = Some(vm.name.as_str());
        for act in &vm.decl.actions {
            out.push_str(&format!(
                "; machine {}: `{}` preserves the invariants and state types\n",
                vm.name, act.name.name
            ));
            match cx.preservation(&vm.decl, &vm.state_fields, act) {
                Ok(body) => {
                    out.push_str(&format!(
                        "(push)\n{body}(check-sat) ; expect unsat\n(pop)\n\n"
                    ));
                    rec.emitted("preservation", &act.name.name, m, "obligation");
                }
                Err(Skip::Nothing(why)) => {
                    out.push_str(&format!("; skipped: {why}\n\n"));
                    rec.out_of_scope("preservation", &act.name.name, m, &why);
                }
                Err(Skip::Unsupported(why)) => {
                    out.push_str(&format!("; skipped: {why}\n\n"));
                    rec.skipped("preservation", &act.name.name, m, &why);
                }
            }
        }
        let temporal =
            "temporal and reachability conditions are not SMT obligations; export TLA+ for them";
        for p in &vm.decl.properties {
            rec.out_of_scope("property", &p.name.name, m, temporal);
        }
        for t in &vm.decl.transitions {
            rec.out_of_scope("transition", &t.name.name, m, temporal);
        }
        for g in &vm.decl.reachables {
            rec.out_of_scope("reachable", &g.name.name, m, temporal);
        }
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
    (out, rec.finish("smt2", spec_rel))
}

/// Why an action has no preservation obligation.
enum Skip {
    /// There is nothing to prove.
    Nothing(String),
    /// The translation does not cover a construct the action uses.
    Unsupported(String),
}

impl From<String> for Skip {
    fn from(s: String) -> Self {
        Skip::Unsupported(s)
    }
}

impl From<&str> for Skip {
    fn from(s: &str) -> Self {
        Skip::Unsupported(s.to_string())
    }
}

/// Functions and decision tables, callees first, so every `define-fun` only
/// refers to names already defined.
struct Smt<'a> {
    model: &'a SemanticModel,
    /// Variable renames in effect (state field -> `next_field`, binder -> var).
    renames: BTreeMap<String, String>,
    /// `old.field` targets inside `ensure`.
    old: BTreeMap<String, String>,
    /// Definitions that could not be translated, with the reason.
    unavailable: BTreeMap<String, String>,
}

impl Smt<'_> {
    fn sort(&self, ty: &Ty) -> Tr {
        match ty.base() {
            Ty::Int => Ok("Int".into()),
            Ty::Bool => Ok("Bool".into()),
            Ty::Str => Ok("String".into()),
            Ty::Enum(e) => Ok(e.clone()),
            other => Err(format!(
                "type `{}` has no SMT encoding here",
                other.display()
            )),
        }
    }

    /// The refinement predicate of `ty` applied to `var`, if any.
    fn refinement(&mut self, var: &str, ty: &Ty) -> Result<Option<String>, String> {
        let Ty::Refined {
            base, binder, pred, ..
        } = ty
        else {
            return Ok(None);
        };
        let mut parts = Vec::new();
        if let Some(p) = self.refinement(var, base)? {
            parts.push(p);
        }
        let saved = self.renames.clone();
        self.renames.insert(binder.clone(), var.to_string());
        self.renames.insert("self".into(), var.to_string());
        let p = self.expr(pred);
        self.renames = saved;
        parts.push(p?);
        Ok(Some(and(parts)))
    }

    fn declare(&mut self, name: &str, ty: &Ty, out: &mut String) -> Result<(), String> {
        out.push_str(&format!("(declare-const {name} {})\n", self.sort(ty)?));
        if let Some(r) = self.refinement(name, ty)? {
            out.push_str(&format!("(assert {r})\n"));
        }
        Ok(())
    }

    fn definition(&mut self, name: &str) -> Tr {
        if let Some(sig) = self.model.fns.get(name) {
            let params = self.params(&sig.params)?;
            let ret = self.sort(&sig.ret_ty)?;
            let recursive = {
                let mut calls = BTreeSet::new();
                collect_calls(&sig.body, &mut calls);
                calls.contains(name)
            };
            let kw = if recursive {
                "define-fun-rec"
            } else {
                "define-fun"
            };
            let body = self.expr(&sig.body)?;
            return Ok(format!("({kw} {name} ({params}) {ret} {body})\n"));
        }
        let Some((_, dec)) = self
            .model
            .decisions
            .iter()
            .find(|(_, d)| d.name.name == name)
        else {
            return Err("unknown definition".into());
        };
        let Some((params, ret_ty)) = self.model.decision_signature(name) else {
            return Err("unresolved signature".into());
        };
        let sig = self.params(&params)?;
        let ret = self.sort(&ret_ty)?;
        // Rows are tried in order; the last row is the fallback because the
        // table was proved complete.
        let mut body = None;
        for row in dec.rows.iter().rev() {
            let out = self.expr(&row.output)?;
            body = Some(match body {
                None => out,
                Some(rest) => {
                    let conds = row
                        .pats
                        .iter()
                        .zip(&params)
                        .map(|(p, (n, _))| self.pat(p, n))
                        .collect::<Result<Vec<_>, _>>()?;
                    format!("(ite {} {out} {rest})", and(conds))
                }
            });
        }
        Ok(format!(
            "(define-fun {name} ({sig}) {ret} {})\n",
            body.unwrap_or_default()
        ))
    }

    fn params(&self, params: &[(String, Ty)]) -> Tr {
        let ps = params
            .iter()
            .map(|(n, t)| Ok(format!("({n} {})", self.sort(t)?)))
            .collect::<Result<Vec<_>, String>>()?;
        Ok(ps.join(" "))
    }

    fn pat(&self, pat: &DecisionPat, var: &str) -> Tr {
        Ok(match pat {
            DecisionPat::Wildcard(_) => "true".into(),
            DecisionPat::Bool(b, _) => format!("(= {var} {b})"),
            DecisionPat::Int(n, _) => format!("(= {var} {})", int(*n)),
            DecisionPat::Str(s) => format!("(= {var} {})", string(&s.value)),
            DecisionPat::Ident(id) => format!("(= {var} {})", id.name),
            DecisionPat::Range {
                lo, hi, inclusive, ..
            } => {
                let up = if *inclusive { "<=" } else { "<" };
                format!("(and (>= {var} {}) ({up} {var} {}))", int(*lo), int(*hi))
            }
            DecisionPat::Compare { op, val, .. } => {
                let v = int(*val);
                match op {
                    CmpPatOp::Lt => format!("(< {var} {v})"),
                    CmpPatOp::Le => format!("(<= {var} {v})"),
                    CmpPatOp::Gt => format!("(> {var} {v})"),
                    CmpPatOp::Ge => format!("(>= {var} {v})"),
                    CmpPatOp::Ne => format!("(not (= {var} {v}))"),
                }
            }
            DecisionPat::Or(alts, _) => {
                let alts = alts
                    .iter()
                    .map(|a| self.pat(a, var))
                    .collect::<Result<Vec<_>, _>>()?;
                format!("(or {})", alts.join(" "))
            }
            DecisionPat::Some(..) => return Err("`Some(..)` patterns are not encoded".into()),
        })
    }

    fn law(&mut self, law: &LawDecl) -> Tr {
        let mut out = String::new();
        let body = match &law.body {
            Expr::Quantifier {
                kind: QuantKind::Forall,
                bindings,
                body,
                ..
            } => {
                for b in bindings {
                    self.binding(b, &mut out)?;
                }
                body
            }
            other => other,
        };
        out.push_str(&format!("(assert (not {}))\n", self.expr(body)?));
        Ok(out)
    }

    fn binding(&mut self, b: &QuantBind, out: &mut String) -> Result<(), String> {
        let name = &b.name.name;
        match &b.domain {
            QuantDomain::Type(te) => {
                let ty = self
                    .model
                    .resolve_type_expr_pure(te)
                    .ok_or_else(|| format!("unresolved type for `{name}`"))?;
                self.declare(name, &ty, out)
            }
            QuantDomain::Expr(e) => {
                out.push_str(&format!("(declare-const {name} Int)\n"));
                out.push_str(&format!("(assert {})\n", self.membership(name, e)?));
                Ok(())
            }
        }
    }

    fn preservation(
        &mut self,
        mac: &MachineDecl,
        fields: &[(String, Ty)],
        act: &ActionDecl,
    ) -> Result<String, Skip> {
        if act.is_multi_step() {
            return Err("multi-step actions (threads) are not encoded".into());
        }
        let Some(steps) = act.step() else {
            return Err("relational actions (no `step`) are not encoded".into());
        };
        super::tla::step_is_encodable(act)?;
        let mut out = String::new();
        for (f, ty) in fields {
            self.declare(f, ty, &mut out)?;
        }
        for p in &act.params {
            let ty = self
                .model
                .resolve_type_expr_pure(&p.ty)
                .ok_or("unresolved parameter type")?;
            self.declare(&p.name.name, &ty, &mut out)?;
        }
        let invs = mac
            .invariants
            .iter()
            .map(|i| self.expr(&i.expr))
            .collect::<Result<Vec<_>, _>>()?;
        if !invs.is_empty() {
            out.push_str(&format!("(assert {})\n", and(invs)));
        }
        if let Some(req) = &act.require {
            out.push_str(&format!("(assert {})\n", self.expr(req)?));
        }
        let assigned: BTreeMap<&str, &Expr> =
            steps.iter().map(|(k, v)| (k.name.as_str(), v)).collect();
        for (f, ty) in fields {
            let rhs = match assigned.get(f.as_str()) {
                Some(e) => self.expr(e)?,
                None => f.clone(),
            };
            out.push_str(&format!(
                "(define-fun next_{f} () {} {rhs})\n",
                self.sort(ty)?
            ));
        }

        // Post-state: rename every field to its `next_` value.
        let saved = (self.renames.clone(), self.old.clone());
        for (f, _) in fields {
            self.renames.insert(f.clone(), format!("next_{f}"));
            self.old.insert(f.clone(), f.clone());
        }
        let mut post = Vec::new();
        let result = (|| {
            for i in &mac.invariants {
                post.push(self.expr(&i.expr)?);
            }
            if let Some(ens) = &act.ensure {
                post.push(self.expr(ens)?);
            }
            Ok::<(), String>(())
        })();
        (self.renames, self.old) = saved;
        result?;
        for (f, ty) in fields {
            if let Some(r) = self.refinement(&format!("next_{f}"), ty)? {
                post.push(r);
            }
        }
        if post.is_empty() {
            return Err(Skip::Nothing(
                "nothing to prove (no invariants, `ensure` or refined fields)".into(),
            ));
        }
        out.push_str(&format!("(assert (not {}))\n", and(post)));
        Ok(out)
    }

    /// True when the arms end in `_` or name every variant of one enum.
    fn match_is_exhaustive(&self, arms: &[MatchArm]) -> bool {
        fn idents<'p>(p: &'p DecisionPat, out: &mut Vec<&'p str>) -> bool {
            match p {
                DecisionPat::Wildcard(_) => false,
                DecisionPat::Ident(id) => {
                    out.push(&id.name);
                    true
                }
                DecisionPat::Or(alts, _) => alts.iter().all(|a| idents(a, out)),
                _ => false,
            }
        }
        if matches!(arms.last().map(|a| &a.pat), Some(DecisionPat::Wildcard(_))) {
            return true;
        }
        let mut named = Vec::new();
        if !arms.iter().all(|a| idents(&a.pat, &mut named)) {
            return false;
        }
        let Some(owner) = named.first().and_then(|v| self.model.variant_owner.get(*v)) else {
            return false;
        };
        self.model
            .enums
            .get(owner)
            .is_some_and(|e| e.variants.iter().all(|v| named.contains(&v.as_str())))
    }

    fn membership(&mut self, x: &str, set: &Expr) -> Tr {
        match set {
            Expr::Range {
                lo, hi, inclusive, ..
            } => {
                let (l, h) = (self.expr(lo)?, self.expr(hi)?);
                let up = if *inclusive { "<=" } else { "<" };
                Ok(format!("(and (>= {x} {l}) ({up} {x} {h}))"))
            }
            Expr::List(xs, _) | Expr::Set(xs, _) => {
                if xs.is_empty() {
                    return Ok("false".into());
                }
                let eqs = xs
                    .iter()
                    .map(|i| Ok(format!("(= {x} {})", self.expr(i)?)))
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(format!("(or {})", eqs.join(" ")))
            }
            _ => Err("membership in a non-literal collection is not encoded".into()),
        }
    }

    fn expr(&mut self, e: &Expr) -> Tr {
        Ok(match e {
            Expr::Int(n, _) => int(*n),
            Expr::Bool(b, _) => b.to_string(),
            Expr::Str(s) => string(&s.value),
            Expr::Var(id) if id.name == "None" => {
                return Err("`Option` values are not encoded".into())
            }
            Expr::Var(id) => self
                .renames
                .get(&id.name)
                .cloned()
                .unwrap_or_else(|| id.name.clone()),
            Expr::Field { base, field, .. } => match base.as_ref() {
                Expr::Var(v) if v.name == "old" && self.old.contains_key(&field.name) => {
                    self.old[&field.name].clone()
                }
                _ => return Err("record fields are not encoded".into()),
            },
            Expr::Unary { op, expr, .. } => match op {
                UnaryOp::Neg => format!("(- {})", self.expr(expr)?),
                UnaryOp::Not => format!("(not {})", self.expr(expr)?),
            },
            Expr::Binary { op, lhs, rhs, .. } => {
                if matches!(op, BinOp::In | BinOp::NotIn) {
                    let x = self.expr(lhs)?;
                    let m = self.membership(&x, rhs)?;
                    return Ok(if *op == BinOp::In {
                        m
                    } else {
                        format!("(not {m})")
                    });
                }
                if matches!(op, BinOp::Div | BinOp::Rem)
                    && !matches!(rhs.as_ref(), Expr::Int(n, _) if *n != 0)
                {
                    return Err(format!(
                        "division by `{}`, which may be zero, is not encoded",
                        crate::syntax::pretty::expr_top(rhs)
                    ));
                }
                let (l, r) = (self.expr(lhs)?, self.expr(rhs)?);
                let f = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    // meta-lang `/` and `%` are Euclidean, exactly SMT-LIB `div`/`mod`.
                    BinOp::Div => "div",
                    BinOp::Rem => "mod",
                    BinOp::Eq | BinOp::Iff => "=",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::And => "and",
                    BinOp::Or => "or",
                    BinOp::Implies => "=>",
                    BinOp::Ne => return Ok(format!("(not (= {l} {r}))")),
                    BinOp::In | BinOp::NotIn => unreachable!("handled above"),
                };
                format!("({f} {l} {r})")
            }
            Expr::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => format!(
                "(ite {} {} {})",
                self.expr(cond)?,
                self.expr(then_branch)?,
                self.expr(else_branch)?
            ),
            Expr::LetIn {
                name, value, body, ..
            } => {
                let v = self.expr(value)?;
                let saved = self.renames.remove(&name.name);
                let b = self.expr(body);
                if let Some(s) = saved {
                    self.renames.insert(name.name.clone(), s);
                }
                format!("(let (({} {v})) {})", name.name, b?)
            }
            Expr::Quantifier {
                kind,
                bindings,
                body,
                ..
            } => {
                let mut decls = Vec::new();
                let mut guards = Vec::new();
                for b in bindings {
                    let n = b.name.name.clone();
                    match &b.domain {
                        QuantDomain::Type(te) => {
                            let ty = self
                                .model
                                .resolve_type_expr_pure(te)
                                .ok_or("unresolved quantifier type")?;
                            decls.push(format!("({n} {})", self.sort(&ty)?));
                            if let Some(r) = self.refinement(&n, &ty)? {
                                guards.push(r);
                            }
                        }
                        QuantDomain::Expr(d) => {
                            decls.push(format!("({n} Int)"));
                            guards.push(self.membership(&n, d)?);
                        }
                    }
                }
                let b = self.expr(body)?;
                let (q, inner) = match kind {
                    QuantKind::Forall => ("forall", format!("(=> {} {b})", and(guards))),
                    QuantKind::Exists => ("exists", format!("(and {} {b})", and(guards))),
                };
                format!("({q} ({}) {inner})", decls.join(" "))
            }
            Expr::Call { func, args, .. } => {
                let name = func.name.as_str();
                if let Some(why) = self.unavailable.get(name) {
                    return Err(format!("uses `{name}`, which was not translated ({why})"));
                }
                let a = args
                    .iter()
                    .map(|x| self.expr(x))
                    .collect::<Result<Vec<_>, _>>()?;
                match (name, a.as_slice()) {
                    ("abs", [x]) => format!("(ite (< {x} 0) (- {x}) {x})"),
                    ("min", [x, y]) => format!("(ite (<= {x} {y}) {x} {y})"),
                    ("max", [x, y]) => format!("(ite (>= {x} {y}) {x} {y})"),
                    ("clamp", [x, lo, hi]) => {
                        format!("(ite (< {x} {lo}) {lo} (ite (> {x} {hi}) {hi} {x}))")
                    }
                    _ if self.model.fns.contains_key(name)
                        || self.model.decision_signature(name).is_some() =>
                    {
                        if a.is_empty() {
                            name.to_string()
                        } else {
                            format!("({name} {})", a.join(" "))
                        }
                    }
                    _ => return Err(format!("built-in `{name}` is not encoded")),
                }
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                if !self.match_is_exhaustive(arms) {
                    return Err("a `match` without a final `_` arm that covers every variant is not encoded".into());
                }
                let v = "match_value";
                let scrut = self.expr(scrutinee)?;
                // The last arm is the fallback: the match was checked to be exhaustive.
                let mut body = self.expr(&arms[arms.len() - 1].body)?;
                for arm in arms[..arms.len() - 1].iter().rev() {
                    let g = self.pat(&arm.pat, v)?;
                    body = format!("(ite {g} {} {body})", self.expr(&arm.body)?);
                }
                format!("(let (({v} {scrut})) {body})")
            }
            Expr::List(..)
            | Expr::Set(..)
            | Expr::Map(..)
            | Expr::Record { .. }
            | Expr::With { .. }
            | Expr::Index { .. }
            | Expr::Range { .. } => {
                return Err(format!(
                    "`{}` is not encoded",
                    crate::syntax::pretty::expr_top(e)
                ))
            }
        })
    }
}

fn and(mut parts: Vec<String>) -> String {
    match parts.len() {
        0 => "true".into(),
        1 => parts.remove(0),
        _ => format!("(and {})", parts.join(" ")),
    }
}

fn int(n: i64) -> String {
    if n < 0 {
        format!("(- {})", n.unsigned_abs())
    } else {
        n.to_string()
    }
}

fn string(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

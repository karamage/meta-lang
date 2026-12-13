//! Expression type inference for the checker.

use std::collections::{BTreeMap, BTreeSet};

use super::check::{Checker, BUILTIN_FNS};
use crate::diag::{suggest, Diagnostic, Span};
use crate::sema::types::Ty;
use crate::syntax::ast::*;

impl Checker {
    // ========================================================================
    // Expression Type Inference
    // ========================================================================

    pub(super) fn expect_ty(&mut self, expected: &Ty, actual: &Ty, span: Span, context: &str) {
        if !expected.compatible(actual) {
            self.diags.push(Diagnostic::error(
                "E0230",
                format!(
                    "type mismatch in {context}: expected `{}`, found `{}`",
                    expected.display(),
                    actual.display()
                ),
                span,
            ));
        }
    }

    pub(super) fn infer_expr(&mut self, expr: &Expr, env: &BTreeMap<String, Ty>) -> Ty {
        match expr {
            Expr::Int(_, _) => Ty::Int,
            Expr::Bool(_, _) => Ty::Bool,
            Expr::Str(_) => Ty::Str,
            Expr::Var(id) => {
                if id.name == "None" {
                    return Ty::Option(Box::new(Ty::Unknown));
                }
                if let Some(ty) = env.get(&id.name) {
                    return ty.clone();
                }
                if let Some(ename) = self.model.variant_owner.get(&id.name) {
                    return Ty::Enum(ename.clone());
                }
                let mut cands: Vec<&str> = env.keys().map(String::as_str).collect();
                cands.extend(self.model.variant_owner.keys().map(String::as_str));
                let mut d = Diagnostic::error(
                    "E0222",
                    format!("unknown variable or variant `{}`", id.name),
                    id.span,
                );
                if let Some(s) = suggest(&id.name, cands) {
                    d = d.help(format!("did you mean `{s}`?"));
                }
                self.diags.push(d);
                Ty::Unknown
            }
            Expr::List(items, _) => {
                let Some(first) = items.first() else {
                    return Ty::List(Box::new(Ty::Unknown));
                };
                let elem = self.infer_expr(first, env);
                for it in &items[1..] {
                    let t = self.infer_expr(it, env);
                    self.expect_ty(&elem, &t, it.span(), "list literal element");
                }
                Ty::List(Box::new(elem))
            }
            Expr::Set(items, _) => {
                let Some(first) = items.first() else {
                    return Ty::Set(Box::new(Ty::Unknown));
                };
                let elem = self.infer_expr(first, env);
                for it in &items[1..] {
                    let t = self.infer_expr(it, env);
                    self.expect_ty(&elem, &t, it.span(), "set literal element");
                }
                Ty::Set(Box::new(elem))
            }
            Expr::Map(entries, _) => {
                let Some((fk, fv)) = entries.first() else {
                    return Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown));
                };
                let kty = self.infer_expr(fk, env);
                let vty = self.infer_expr(fv, env);
                for (k, v) in &entries[1..] {
                    let kt = self.infer_expr(k, env);
                    let vt = self.infer_expr(v, env);
                    self.expect_ty(&kty, &kt, k.span(), "map literal key");
                    self.expect_ty(&vty, &vt, v.span(), "map literal value");
                }
                Ty::Map(Box::new(kty), Box::new(vty))
            }
            Expr::Record { ty, fields, span } => {
                if let Some(tname) = ty {
                    let Some(rdef) = self.model.records.get(&tname.name).cloned() else {
                        self.diags.push(Diagnostic::error(
                            "E0244",
                            format!("unknown record type `{}`", tname.name),
                            tname.span,
                        ));
                        return Ty::Unknown;
                    };
                    let mut seen = BTreeSet::new();
                    for (k, v) in fields {
                        seen.insert(k.name.clone());
                        let vty = self.infer_expr(v, env);
                        if let Some(fty) = rdef.fields.get(&k.name) {
                            self.expect_ty(fty, &vty, v.span(), &format!("field `{}`", k.name));
                        } else {
                            self.diags.push(Diagnostic::error(
                                "E0231",
                                format!("record `{}` has no field `{}`", tname.name, k.name),
                                k.span,
                            ));
                        }
                    }
                    for expected_f in rdef.fields.keys() {
                        if !seen.contains(expected_f) {
                            self.diags.push(Diagnostic::error(
                                "E0231",
                                format!("missing field `{expected_f}` in `{}` literal", tname.name),
                                *span,
                            ));
                        }
                    }
                    Ty::Record(tname.name.clone())
                } else {
                    let mut map = BTreeMap::new();
                    for (k, v) in fields {
                        map.insert(k.name.clone(), self.infer_expr(v, env));
                    }
                    Ty::AnonRecord(map)
                }
            }
            Expr::With {
                base,
                updates,
                span,
            } => {
                let bty = self.infer_expr(base, env);
                match bty.base() {
                    Ty::Record(rname) => {
                        let rname = rname.clone();
                        if let Some(rdef) = self.model.records.get(&rname).cloned() {
                            for (k, v) in updates {
                                let vty = self.infer_expr(v, env);
                                if let Some(fty) = rdef.fields.get(&k.name) {
                                    self.expect_ty(
                                        fty,
                                        &vty,
                                        v.span(),
                                        &format!("field `{}`", k.name),
                                    );
                                } else {
                                    self.diags.push(Diagnostic::error(
                                        "E0231",
                                        format!("record `{rname}` has no field `{}`", k.name),
                                        k.span,
                                    ));
                                }
                            }
                        }
                        Ty::Record(rname)
                    }
                    Ty::AnonRecord(fields) => {
                        let fields = fields.clone();
                        for (k, v) in updates {
                            let vty = self.infer_expr(v, env);
                            if let Some(fty) = fields.get(&k.name) {
                                self.expect_ty(fty, &vty, v.span(), &format!("field `{}`", k.name));
                            } else {
                                self.diags.push(Diagnostic::error(
                                    "E0231",
                                    format!("record has no field `{}`", k.name),
                                    k.span,
                                ));
                            }
                        }
                        Ty::AnonRecord(fields)
                    }
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diags.push(Diagnostic::error(
                            "E0231",
                            format!(
                                "`with {{ ... }}` requires a record, found `{}`",
                                other.display()
                            ),
                            *span,
                        ));
                        Ty::Unknown
                    }
                }
            }
            Expr::Field { base, field, .. } => {
                let bty = self.infer_expr(base, env);
                match bty.base() {
                    Ty::Record(rname) => {
                        if let Some(rdef) = self.model.records.get(rname) {
                            if let Some(fty) = rdef.fields.get(&field.name) {
                                return fty.clone();
                            }
                        }
                        self.diags.push(Diagnostic::error(
                            "E0231",
                            format!("`{rname}` has no field `{}`", field.name),
                            field.span,
                        ));
                        Ty::Unknown
                    }
                    Ty::AnonRecord(fields) => {
                        if let Some(fty) = fields.get(&field.name) {
                            fty.clone()
                        } else {
                            let mut d = Diagnostic::error(
                                "E0231",
                                format!("no field `{}` on record", field.name),
                                field.span,
                            );
                            if let Some(s) = suggest(&field.name, fields.keys().map(String::as_str))
                            {
                                d = d.help(format!("did you mean `{s}`?"));
                            }
                            self.diags.push(d);
                            Ty::Unknown
                        }
                    }
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diags.push(Diagnostic::error(
                            "E0231",
                            format!(
                                "cannot access field `.{}` on `{}`",
                                field.name,
                                other.display()
                            ),
                            field.span,
                        ));
                        Ty::Unknown
                    }
                }
            }
            Expr::Index { base, index, span } => {
                let bty = self.infer_expr(base, env);
                let ity = self.infer_expr(index, env);
                match bty.base() {
                    Ty::List(inner) => {
                        self.expect_ty(&Ty::Int, &ity, index.span(), "list index");
                        (**inner).clone()
                    }
                    Ty::Map(k, v) => {
                        self.expect_ty(k, &ity, index.span(), "map key");
                        (**v).clone()
                    }
                    Ty::Unknown => Ty::Unknown,
                    other => {
                        self.diags.push(Diagnostic::error(
                            "E0232",
                            format!("cannot index into `{}`", other.display()),
                            *span,
                        ));
                        Ty::Unknown
                    }
                }
            }
            Expr::Range { lo, hi, .. } => {
                let a = self.infer_expr(lo, env);
                let b = self.infer_expr(hi, env);
                self.expect_ty(&Ty::Int, &a, lo.span(), "range start");
                self.expect_ty(&Ty::Int, &b, hi.span(), "range end");
                Ty::Range
            }
            Expr::Unary {
                op, expr: inner, ..
            } => {
                let t = self.infer_expr(inner, env);
                match op {
                    UnaryOp::Neg => {
                        self.expect_ty(&Ty::Int, &t, inner.span(), "unary `-`");
                        Ty::Int
                    }
                    UnaryOp::Not => {
                        self.expect_ty(&Ty::Bool, &t, inner.span(), "`not`");
                        Ty::Bool
                    }
                }
            }
            Expr::Binary { op, lhs, rhs, span } => {
                let l = self.infer_expr(lhs, env);
                let r = self.infer_expr(rhs, env);
                match op {
                    BinOp::And | BinOp::Or | BinOp::Implies | BinOp::Iff => {
                        self.expect_ty(&Ty::Bool, &l, lhs.span(), op.symbol());
                        self.expect_ty(&Ty::Bool, &r, rhs.span(), op.symbol());
                        Ty::Bool
                    }
                    BinOp::Eq | BinOp::Ne => {
                        self.expect_ty(&l, &r, *span, op.symbol());
                        Ty::Bool
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        self.expect_ty(&Ty::Int, &l, lhs.span(), op.symbol());
                        self.expect_ty(&Ty::Int, &r, rhs.span(), op.symbol());
                        Ty::Bool
                    }
                    BinOp::In | BinOp::NotIn => {
                        match r.base() {
                            Ty::Range => self.expect_ty(&Ty::Int, &l, lhs.span(), "`in` range"),
                            Ty::List(elem) | Ty::Set(elem) => {
                                self.expect_ty(elem, &l, lhs.span(), "`in` collection")
                            }
                            Ty::Map(k, _) => {
                                self.expect_ty(k, &l, lhs.span(), "`in` map")
                            }
                            Ty::Str => self.expect_ty(&Ty::Str, &l, lhs.span(), "`in` string"),
                            Ty::Unknown => {}
                            other => self.diags.push(Diagnostic::error(
                                "E0230",
                                format!(
                                    "`in` expects a `Range`, `List`, `Set` or `Str` on the right, found `{}`",
                                    other.display()
                                ),
                                rhs.span(),
                            )),
                        }
                        Ty::Bool
                    }
                    BinOp::Add => {
                        if matches!(l.base(), Ty::Str) || matches!(r.base(), Ty::Str) {
                            self.expect_ty(&Ty::Str, &l, lhs.span(), "string `+`");
                            self.expect_ty(&Ty::Str, &r, rhs.span(), "string `+`");
                            Ty::Str
                        } else {
                            self.expect_ty(&Ty::Int, &l, lhs.span(), "`+`");
                            self.expect_ty(&Ty::Int, &r, rhs.span(), "`+`");
                            Ty::Int
                        }
                    }
                    BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                        self.expect_ty(&Ty::Int, &l, lhs.span(), op.symbol());
                        self.expect_ty(&Ty::Int, &r, rhs.span(), op.symbol());
                        Ty::Int
                    }
                }
            }
            Expr::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                let c = self.infer_expr(cond, env);
                self.expect_ty(&Ty::Bool, &c, cond.span(), "`if` condition");
                let t = self.infer_expr(then_branch, env);
                let e = self.infer_expr(else_branch, env);
                self.expect_ty(&t, &e, else_branch.span(), "`if`/`else` branches");
                t.base().clone()
            }
            Expr::LetIn {
                name, value, body, ..
            } => {
                let vty = self.infer_expr(value, env);
                let mut next = env.clone();
                next.insert(name.name.clone(), vty);
                self.infer_expr(body, &next)
            }
            Expr::Call { func, args, span } => self.infer_call(func, args, *span, env),
            Expr::Quantifier { bindings, body, .. } => {
                let mut qenv = env.clone();
                let mut names = BTreeSet::new();
                for b in bindings {
                    if !names.insert(&b.name.name) {
                        self.diags.push(Diagnostic::error(
                            "E0221",
                            format!("duplicate quantifier variable '{}'", b.name.name),
                            b.name.span,
                        ));
                    }
                    let bty = match &b.domain {
                        QuantDomain::Type(te) => self.resolve_type_expr(te),
                        QuantDomain::Expr(e) => {
                            let dty = self.infer_expr(e, &qenv);
                            match dty.base() {
                                Ty::Range => Ty::Int,
                                Ty::List(inner) | Ty::Set(inner) => (**inner).clone(),
                                Ty::Map(k, _) => (**k).clone(),
                                Ty::Unknown => Ty::Unknown,
                                other => {
                                    self.diags.push(Diagnostic::error(
                                        "E0233",
                                        format!(
                                            "cannot quantify over `{}`; use a type, `lo..=hi` range, `List`, or `Set`",
                                            other.display()
                                        ),
                                        e.span(),
                                    ));
                                    Ty::Unknown
                                }
                            }
                        }
                    };
                    qenv.insert(b.name.name.clone(), bty);
                }
                let body_ty = self.infer_expr(body, &qenv);
                self.expect_ty(&Ty::Bool, &body_ty, body.span(), "quantifier body");
                Ty::Bool
            }
            Expr::Match {
                scrutinee,
                arms,
                span,
            } => {
                let sty = self.infer_expr(scrutinee, env);
                if arms.is_empty() {
                    self.diags.push(Diagnostic::error(
                        "E0234",
                        "`match` expression must have at least one arm",
                        *span,
                    ));
                    return Ty::Unknown;
                }
                let mut out_ty = Ty::Unknown;
                for (i, arm) in arms.iter().enumerate() {
                    self.check_pat(&arm.pat, &sty);
                    let aty = self.infer_expr(&arm.body, env);
                    if i == 0 {
                        out_ty = aty.base().clone();
                    } else {
                        self.expect_ty(&out_ty, &aty, arm.body.span(), "`match` arm");
                    }
                }
                out_ty
            }
        }
    }

    /// `running(action)` and `at(action.step)`: thread counts inside a machine.
    fn check_thread_query(&mut self, func: &Ident, args: &[Expr], span: Span) {
        let Some(actions) = self.machine_actions.clone() else {
            self.diags.push(Diagnostic::error(
                "E0526",
                format!("`{}` can only be used inside a `machine`", func.name),
                span,
            ));
            return;
        };
        let usage = if func.name == "running" {
            "`running(action)`"
        } else {
            "`at(action.step)`"
        };
        let (act, label) = match (func.name.as_str(), args) {
            ("running", [Expr::Var(a)]) => (a, None),
            ("at", [Expr::Field { base, field, .. }]) => match base.as_ref() {
                Expr::Var(a) => (a, Some(field)),
                _ => {
                    self.diags.push(Diagnostic::error(
                        "E0526",
                        format!("expected {usage}"),
                        span,
                    ));
                    return;
                }
            },
            _ => {
                self.diags.push(Diagnostic::error(
                    "E0526",
                    format!("expected {usage}"),
                    span,
                ));
                return;
            }
        };
        let Some((multi, labels)) = actions.get(&act.name) else {
            let mut d = Diagnostic::error(
                "E0526",
                format!("`{}` is not an action of this machine", act.name),
                act.span,
            );
            if let Some(s) = suggest(&act.name, actions.keys().map(String::as_str)) {
                d = d.help(format!("did you mean `{s}`?"));
            }
            self.diags.push(d);
            return;
        };
        if !multi {
            self.diags.push(
                Diagnostic::error(
                    "E0526",
                    format!(
                        "`{}` has a single step, so it never runs as a thread and `{}` would always be 0",
                        act.name, func.name
                    ),
                    act.span,
                )
                .help("thread queries count running multi-step actions; give the action two or more `step` blocks"),
            );
            return;
        }
        if let Some(l) = label {
            if !labels.contains(&l.name) {
                let mut d = Diagnostic::error(
                    "E0526",
                    format!("action `{}` has no step labelled `{}`", act.name, l.name),
                    l.span,
                );
                if let Some(s) = suggest(&l.name, labels.iter().map(String::as_str)) {
                    d = d.help(format!("did you mean `{s}`?"));
                }
                self.diags.push(d);
            }
        }
    }

    /// `enabled(action)`: true when `action` has at least one enabled transition from the state.
    pub(super) fn check_enabled_query(&mut self, func: &Ident, args: &[Expr], span: Span) {
        let Some(actions) = self.machine_actions.as_ref() else {
            self.diags.push(
                Diagnostic::error(
                    "E0526",
                    "`enabled(...)` can only be used inside a `machine`",
                    span,
                )
                .help("use `enabled(action)` inside an invariant, property or `reachable` goal"),
            );
            return;
        };
        let [Expr::Var(act)] = args else {
            self.diags.push(Diagnostic::error(
                "E0526",
                "`enabled` expects one action name, e.g. `enabled(refund)`",
                span,
            ));
            return;
        };
        if !actions.contains_key(&act.name) {
            let mut d = Diagnostic::error(
                "E0526",
                format!("unknown action `{}` in `{}`", act.name, func.name),
                act.span,
            );
            if let Some(s) = suggest(&act.name, actions.keys().map(String::as_str)) {
                d = d.help(format!("did you mean `{s}`?"));
            }
            self.diags.push(d);
        }
    }

    pub(super) fn infer_call(
        &mut self,
        func: &Ident,
        args: &[Expr],
        span: Span,
        env: &BTreeMap<String, Ty>,
    ) -> Ty {
        if func.name == "enabled" && !self.model.fns.contains_key(&func.name) {
            self.check_enabled_query(func, args, span);
            return Ty::Bool;
        }
        if matches!(func.name.as_str(), "running" | "at")
            && !self.model.fns.contains_key(&func.name)
        {
            self.check_thread_query(func, args, span);
            return Ty::Int;
        }
        let arg_tys: Vec<Ty> = args.iter().map(|a| self.infer_expr(a, env)).collect();
        let check_arity = |checker: &mut Self, want: usize| -> bool {
            if arg_tys.len() != want {
                checker.diags.push(Diagnostic::error(
                    "E0223",
                    format!(
                        "`{}` expects {want} argument(s), found {}",
                        func.name,
                        arg_tys.len()
                    ),
                    span,
                ));
                false
            } else {
                true
            }
        };

        match func.name.as_str() {
            "Some" => {
                if check_arity(self, 1) {
                    Ty::Option(Box::new(arg_tys[0].base().clone()))
                } else {
                    Ty::Unknown
                }
            }
            "abs" => {
                if check_arity(self, 1) {
                    self.expect_ty(&Ty::Int, &arg_tys[0], args[0].span(), "`abs`");
                }
                Ty::Int
            }
            "min" | "max" => {
                if check_arity(self, 2) {
                    self.expect_ty(&Ty::Int, &arg_tys[0], args[0].span(), &func.name);
                    self.expect_ty(&Ty::Int, &arg_tys[1], args[1].span(), &func.name);
                }
                Ty::Int
            }
            "clamp" => {
                if check_arity(self, 3) {
                    for (i, t) in arg_tys.iter().enumerate() {
                        self.expect_ty(&Ty::Int, t, args[i].span(), "`clamp`");
                    }
                }
                Ty::Int
            }
            "len" => {
                if check_arity(self, 1)
                    && !matches!(
                        arg_tys[0].base(),
                        Ty::List(_) | Ty::Set(_) | Ty::Map(..) | Ty::Str | Ty::Unknown
                    )
                {
                    self.diags.push(Diagnostic::error(
                        "E0230",
                        format!(
                            "`len` expects `List`, `Set`, `Map` or `Str`, found `{}`",
                            arg_tys[0].display()
                        ),
                        args[0].span(),
                    ));
                }
                Ty::Int
            }
            "is_empty" => {
                if check_arity(self, 1)
                    && !matches!(
                        arg_tys[0].base(),
                        Ty::List(_) | Ty::Set(_) | Ty::Map(..) | Ty::Str | Ty::Unknown
                    )
                {
                    self.diags.push(Diagnostic::error(
                        "E0230",
                        format!(
                            "`is_empty` expects `List`, `Set`, `Map` or `Str`, found `{}`",
                            arg_tys[0].display()
                        ),
                        args[0].span(),
                    ));
                }
                Ty::Bool
            }
            "sum" => {
                if check_arity(self, 1) {
                    match arg_tys[0].base() {
                        Ty::List(inner) | Ty::Set(inner) => {
                            self.expect_ty(&Ty::Int, inner, args[0].span(), "`sum`");
                        }
                        Ty::Unknown => {}
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!(
                                "`sum` expects `List<Int>` or `Set<Int>`, found `{}`",
                                other.display()
                            ),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Int
            }
            "contains" => {
                if check_arity(self, 2) {
                    match arg_tys[0].base() {
                        Ty::Str => {
                            self.expect_ty(&Ty::Str, &arg_tys[1], args[1].span(), "`contains`")
                        }
                        Ty::List(inner) | Ty::Set(inner) => {
                            self.expect_ty(inner, &arg_tys[1], args[1].span(), "`contains`")
                        }
                        Ty::Map(k, _) => {
                            self.expect_ty(k, &arg_tys[1], args[1].span(), "`contains`")
                        }
                        Ty::Unknown => {}
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!(
                                "`contains` expects `Str`, `List` or `Set`, found `{}`",
                                other.display()
                            ),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Bool
            }
            "starts_with" | "ends_with" => {
                if check_arity(self, 2) {
                    self.expect_ty(&Ty::Str, &arg_tys[0], args[0].span(), &func.name);
                    self.expect_ty(&Ty::Str, &arg_tys[1], args[1].span(), &func.name);
                }
                Ty::Bool
            }
            "is_some" | "is_none" => {
                if check_arity(self, 1) && !matches!(arg_tys[0].base(), Ty::Option(_) | Ty::Unknown)
                {
                    self.diags.push(Diagnostic::error(
                        "E0230",
                        format!(
                            "`{}` expects `Option<T>`, found `{}`",
                            func.name,
                            arg_tys[0].display()
                        ),
                        args[0].span(),
                    ));
                }
                Ty::Bool
            }
            "insert" | "remove" | "append" => {
                if check_arity(self, 2) {
                    match arg_tys[0].base() {
                        Ty::Set(inner) if func.name != "append" => {
                            self.expect_ty(inner, &arg_tys[1], args[1].span(), &func.name);
                            return Ty::Set(inner.clone());
                        }
                        Ty::List(inner) if func.name != "insert" => {
                            self.expect_ty(inner, &arg_tys[1], args[1].span(), &func.name);
                            return Ty::List(inner.clone());
                        }
                        Ty::Map(k, v) if func.name == "remove" => {
                            self.expect_ty(k, &arg_tys[1], args[1].span(), "`remove`");
                            return Ty::Map(k.clone(), v.clone());
                        }
                        Ty::Unknown => return Ty::Unknown,
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!(
                                "`{}` expects {}, found `{}`",
                                func.name,
                                match func.name.as_str() {
                                    "insert" => "a `Set`",
                                    "append" => "a `List`",
                                    _ => "a `Set` or `List`",
                                },
                                other.display()
                            ),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Unknown
            }
            "set_at" => {
                if check_arity(self, 3) {
                    self.expect_ty(&Ty::Int, &arg_tys[1], args[1].span(), "`set_at` index");
                    match arg_tys[0].base() {
                        Ty::List(inner) => {
                            self.expect_ty(inner, &arg_tys[2], args[2].span(), "`set_at` value");
                            return Ty::List(inner.clone());
                        }
                        Ty::Unknown => return Ty::Unknown,
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!("`set_at` expects a `List`, found `{}`", other.display()),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Unknown
            }
            "map" => {
                check_arity(self, 0);
                Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown))
            }
            "put" => {
                if check_arity(self, 3) {
                    match arg_tys[0].base() {
                        Ty::Map(k, v) => {
                            self.expect_ty(k, &arg_tys[1], args[1].span(), "`put` key");
                            self.expect_ty(v, &arg_tys[2], args[2].span(), "`put` value");
                            let kt = if matches!(k.base(), Ty::Unknown) {
                                arg_tys[1].base().clone()
                            } else {
                                (**k).clone()
                            };
                            let vt = if matches!(v.base(), Ty::Unknown) {
                                arg_tys[2].base().clone()
                            } else {
                                (**v).clone()
                            };
                            return Ty::Map(Box::new(kt), Box::new(vt));
                        }
                        Ty::Unknown => return Ty::Unknown,
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!("`put` expects a `Map`, found `{}`", other.display()),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Unknown
            }
            "get" => {
                if check_arity(self, 2) {
                    match arg_tys[0].base() {
                        Ty::Map(k, v) => {
                            self.expect_ty(k, &arg_tys[1], args[1].span(), "`get` key");
                            return Ty::Option(v.clone());
                        }
                        Ty::Unknown => return Ty::Unknown,
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!("`get` expects a `Map`, found `{}`", other.display()),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Unknown
            }
            "get_or" => {
                if check_arity(self, 3) {
                    match arg_tys[0].base() {
                        Ty::Map(k, v) => {
                            self.expect_ty(k, &arg_tys[1], args[1].span(), "`get_or` key");
                            self.expect_ty(v, &arg_tys[2], args[2].span(), "`get_or` default");
                            return if matches!(v.base(), Ty::Unknown) {
                                arg_tys[2].base().clone()
                            } else {
                                (**v).clone()
                            };
                        }
                        Ty::Unknown => return Ty::Unknown,
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!("`get_or` expects a `Map`, found `{}`", other.display()),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Unknown
            }
            "keys" => {
                if check_arity(self, 1) {
                    match arg_tys[0].base() {
                        Ty::Map(k, _) => return Ty::Set(k.clone()),
                        Ty::Unknown => return Ty::Unknown,
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!("`keys` expects a `Map`, found `{}`", other.display()),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Unknown
            }
            "values" => {
                if check_arity(self, 1) {
                    match arg_tys[0].base() {
                        Ty::Map(_, v) => return Ty::List(v.clone()),
                        Ty::Unknown => return Ty::Unknown,
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!("`values` expects a `Map`, found `{}`", other.display()),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Unknown
            }
            "unwrap_or" => {
                if check_arity(self, 2) {
                    match arg_tys[0].base() {
                        Ty::Option(inner) => {
                            self.expect_ty(
                                inner,
                                &arg_tys[1],
                                args[1].span(),
                                "`unwrap_or` default",
                            );
                            return (**inner).clone();
                        }
                        Ty::Unknown => return Ty::Unknown,
                        other => self.diags.push(Diagnostic::error(
                            "E0230",
                            format!(
                                "`unwrap_or` expects `Option<T>`, found `{}`",
                                other.display()
                            ),
                            args[0].span(),
                        )),
                    }
                }
                Ty::Unknown
            }
            other => {
                let sig = self
                    .model
                    .fns
                    .get(other)
                    .map(|sig| (sig.params.clone(), sig.ret_ty.clone()))
                    .or_else(|| self.model.decision_signature(other));
                let Some((sig_params, sig_ret)) = sig else {
                    let mut cands: Vec<&str> = BUILTIN_FNS.to_vec();
                    cands.extend(self.model.fns.keys().map(String::as_str));
                    cands.extend(
                        self.model
                            .decisions
                            .iter()
                            .map(|(_, d)| d.name.name.as_str()),
                    );
                    let mut d = Diagnostic::error(
                        "E0222",
                        format!("unknown function `{other}`"),
                        func.span,
                    );
                    if let Some(s) = suggest(other, cands) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                    self.diags.push(d);
                    return Ty::Unknown;
                };
                if check_arity(self, sig_params.len()) {
                    for ((pname, pty), (aty, aexpr)) in
                        sig_params.iter().zip(arg_tys.iter().zip(args.iter()))
                    {
                        self.expect_ty(
                            pty,
                            aty,
                            aexpr.span(),
                            &format!("argument `{pname}` of `{other}`"),
                        );
                    }
                }
                sig_ret
            }
        }
    }

    pub(super) fn check_machine_scenarios(
        &mut self,
        mac: &MachineDecl,
        state_env: &BTreeMap<String, Ty>,
    ) {
        if mac.scenarios.is_empty() {
            return;
        }
        let mut seen_names: BTreeSet<String> = mac
            .invariants
            .iter()
            .map(|i| i.name.name.clone())
            .chain(mac.properties.iter().map(|p| p.name.name.clone()))
            .chain(mac.reachables.iter().map(|r| r.name.name.clone()))
            .chain(mac.transitions.iter().map(|t| t.name.name.clone()))
            .collect();

        let action_sigs: BTreeMap<String, Vec<(String, Ty)>> = mac
            .actions
            .iter()
            .map(|a| {
                let params = a
                    .params
                    .iter()
                    .map(|p| (p.name.name.clone(), self.resolve_type_expr(&p.ty)))
                    .collect();
                (a.name.name.clone(), params)
            })
            .collect();
        let empty_env: BTreeMap<String, Ty> = BTreeMap::new();

        for sc in &mac.scenarios {
            if !seen_names.insert(sc.name.name.clone()) {
                self.diags.push(Diagnostic::error(
                    "E0525",
                    format!(
                        "duplicate scenario or property name `{}` in machine `{}`",
                        sc.name.name, mac.name.name
                    ),
                    sc.name.span,
                ));
            }
            for step in &sc.steps {
                match step {
                    ScenarioStep::Call { action, args, span }
                    | ScenarioStep::Reject { action, args, span } => {
                        let Some(params) = action_sigs.get(&action.name) else {
                            let mut d = Diagnostic::error(
                                "E0526",
                                format!(
                                    "scenario `{}` references unknown action `{}` in machine `{}`",
                                    sc.name.name, action.name, mac.name.name
                                ),
                                action.span,
                            );
                            if let Some(s) =
                                suggest(&action.name, action_sigs.keys().map(String::as_str))
                            {
                                d = d.help(format!("did you mean `{s}`?"));
                            }
                            self.diags.push(d);
                            continue;
                        };
                        let param_map: BTreeMap<&str, &Ty> =
                            params.iter().map(|(n, t)| (n.as_str(), t)).collect();
                        let mut seen_args = BTreeSet::new();
                        for (aname, aexpr) in args {
                            if !seen_args.insert(aname.name.clone()) {
                                self.diags.push(Diagnostic::error(
                                    "E0221",
                                    format!(
                                        "duplicate argument `{}` in call to `{}`",
                                        aname.name, action.name
                                    ),
                                    aname.span,
                                ));
                                continue;
                            }
                            let actual = self.infer_expr(aexpr, &empty_env);
                            if let Some(expected) = param_map.get(aname.name.as_str()) {
                                self.expect_ty(
                                    expected,
                                    &actual,
                                    aexpr.span(),
                                    &format!("argument `{}` of `{}`", aname.name, action.name),
                                );
                            } else {
                                self.diags.push(Diagnostic::error(
                                    "E0222",
                                    format!(
                                        "unknown argument `{}` for action `{}`",
                                        aname.name, action.name
                                    ),
                                    aname.span,
                                ));
                            }
                        }
                        for (pname, _) in params {
                            if !seen_args.contains(pname) {
                                self.diags.push(Diagnostic::error(
                                    "E0223",
                                    format!(
                                        "missing argument `{pname}` in call to `{}`",
                                        action.name
                                    ),
                                    *span,
                                ));
                            }
                        }
                    }
                    ScenarioStep::Expect { expr, .. } => {
                        let ty = self.infer_expr(expr, state_env);
                        self.expect_ty(&Ty::Bool, &ty, expr.span(), "`scenario` expect predicate");
                    }
                }
            }
        }
    }
}

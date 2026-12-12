//! Domain and threshold helpers shared by the evaluator's quantifiers and the
//! verifier: interesting integers in expressions, boundary partitions, and
//! finite samples of a type's values.

use std::collections::BTreeSet;

use crate::sema::types::Ty;
use crate::syntax::ast::*;

pub fn collect_expr_ints(expr: &Expr, out: &mut BTreeSet<i64>) {
    match expr {
        Expr::Int(n, _) => {
            out.insert(*n);
        }
        Expr::Unary {
            op: UnaryOp::Neg,
            expr: inner,
            ..
        } => {
            if let Expr::Int(n, _) = inner.as_ref() {
                out.insert(-*n);
            } else {
                collect_expr_ints(inner, out);
            }
        }
        Expr::Unary { expr: inner, .. } => collect_expr_ints(inner, out),
        Expr::Binary { lhs, rhs, .. }
        | Expr::Range {
            lo: lhs, hi: rhs, ..
        }
        | Expr::Index {
            base: lhs,
            index: rhs,
            ..
        } => {
            collect_expr_ints(lhs, out);
            collect_expr_ints(rhs, out);
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            collect_expr_ints(cond, out);
            collect_expr_ints(then_branch, out);
            collect_expr_ints(else_branch, out);
        }
        Expr::LetIn { value, body, .. } => {
            collect_expr_ints(value, out);
            collect_expr_ints(body, out);
        }
        Expr::Call { args, .. } | Expr::List(args, _) | Expr::Set(args, _) => {
            for a in args {
                collect_expr_ints(a, out);
            }
        }
        Expr::Map(entries, _) => {
            for (k, v) in entries {
                collect_expr_ints(k, out);
                collect_expr_ints(v, out);
            }
        }
        Expr::Record { fields, .. } => {
            for (_, v) in fields {
                collect_expr_ints(v, out);
            }
        }
        Expr::With { base, updates, .. } => {
            collect_expr_ints(base, out);
            for (_, v) in updates {
                collect_expr_ints(v, out);
            }
        }
        Expr::Field { base, .. } => collect_expr_ints(base, out),
        Expr::Quantifier { bindings, body, .. } => {
            for b in bindings {
                if let QuantDomain::Expr(e) = &b.domain {
                    collect_expr_ints(e, out);
                }
            }
            collect_expr_ints(body, out);
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            collect_expr_ints(scrutinee, out);
            for arm in arms {
                collect_pat_ints(&arm.pat, out);
                collect_expr_ints(&arm.body, out);
            }
        }
        Expr::Bool(_, _) | Expr::Str(_) | Expr::Var(_) => {}
    }
}

pub fn collect_pat_ints(pat: &DecisionPat, out: &mut BTreeSet<i64>) {
    match pat {
        DecisionPat::Int(n, _) => {
            out.insert(*n);
        }
        DecisionPat::Range {
            lo, hi, inclusive, ..
        } => {
            out.insert(*lo);
            out.insert(if *inclusive {
                *hi
            } else {
                hi.saturating_sub(1)
            });
        }
        DecisionPat::Compare { val, .. } => {
            out.insert(*val);
        }
        DecisionPat::Some(inner, _) => collect_pat_ints(inner, out),
        DecisionPat::Or(alts, _) => {
            for a in alts {
                collect_pat_ints(a, out);
            }
        }
        _ => {}
    }
}

pub fn collect_expr_strs(expr: &Expr, out: &mut BTreeSet<String>) {
    match expr {
        Expr::Str(s) => {
            out.insert(s.value.clone());
        }
        Expr::Unary { expr: inner, .. } | Expr::Field { base: inner, .. } => {
            collect_expr_strs(inner, out);
        }
        Expr::Binary { lhs, rhs, .. }
        | Expr::Range {
            lo: lhs, hi: rhs, ..
        }
        | Expr::Index {
            base: lhs,
            index: rhs,
            ..
        } => {
            collect_expr_strs(lhs, out);
            collect_expr_strs(rhs, out);
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            collect_expr_strs(cond, out);
            collect_expr_strs(then_branch, out);
            collect_expr_strs(else_branch, out);
        }
        Expr::LetIn { value, body, .. } => {
            collect_expr_strs(value, out);
            collect_expr_strs(body, out);
        }
        Expr::Call { args, .. } | Expr::List(args, _) | Expr::Set(args, _) => {
            for a in args {
                collect_expr_strs(a, out);
            }
        }
        Expr::Map(entries, _) => {
            for (k, v) in entries {
                collect_expr_strs(k, out);
                collect_expr_strs(v, out);
            }
        }
        Expr::Record { fields, .. } => {
            for (_, v) in fields {
                collect_expr_strs(v, out);
            }
        }
        Expr::With { base, updates, .. } => {
            collect_expr_strs(base, out);
            for (_, v) in updates {
                collect_expr_strs(v, out);
            }
        }
        Expr::Quantifier { body, .. } => collect_expr_strs(body, out),
        Expr::Match {
            scrutinee, arms, ..
        } => {
            collect_expr_strs(scrutinee, out);
            for arm in arms {
                collect_expr_strs(&arm.body, out);
            }
        }
        _ => {}
    }
}

/// Partition `[lo, hi]` using boundary points and AST thresholds `c - 1, c, c + 1`.
pub fn partition_interval(lo: i64, hi: i64, thresholds: &BTreeSet<i64>) -> Vec<i64> {
    if hi < lo {
        return Vec::new();
    }
    let span = (hi as i128) - (lo as i128);
    if span <= 128 {
        return (lo..=hi).collect();
    }
    let mut pts = BTreeSet::new();
    for cand in [
        lo,
        lo.saturating_add(1),
        -1,
        0,
        1,
        ((lo as i128 + hi as i128) / 2) as i64,
        hi.saturating_sub(1),
        hi,
    ] {
        if cand >= lo && cand <= hi {
            pts.insert(cand);
        }
    }
    for &t in thresholds {
        for cand in [t.saturating_sub(1), t, t.saturating_add(1)] {
            if cand >= lo && cand <= hi {
                pts.insert(cand);
            }
        }
    }
    pts.into_iter().collect()
}

/// The `[lo, hi]` bounds a refinement states explicitly, if it states both.
pub fn explicit_int_bounds(ty: &Ty) -> Option<(i64, i64)> {
    let (mut lo, mut hi, mut lo_set, mut hi_set) = (i64::MIN, i64::MAX, false, false);
    let mut cur = ty;
    while let Ty::Refined {
        base, binder, pred, ..
    } = cur
    {
        refine_bounds_from_pred(pred, binder, &mut lo, &mut hi, &mut lo_set, &mut hi_set);
        cur = base;
    }
    (lo_set && hi_set).then_some((lo, hi))
}

pub(crate) fn infer_int_bounds(ty: &Ty) -> (i64, i64, BTreeSet<i64>) {
    let mut lo = -100i64;
    let mut hi = 100i64;
    let mut lo_set = false;
    let mut hi_set = false;
    let mut thresholds = BTreeSet::new();
    let mut cur = ty;
    while let Ty::Refined {
        base, binder, pred, ..
    } = cur
    {
        collect_expr_ints(pred, &mut thresholds);
        refine_bounds_from_pred(pred, binder, &mut lo, &mut hi, &mut lo_set, &mut hi_set);
        cur = base;
    }
    if lo_set && !hi_set {
        hi = lo.saturating_add(1000);
    } else if hi_set && !lo_set {
        lo = hi.saturating_sub(1000);
    }
    (lo, hi, thresholds)
}

fn refine_bounds_from_pred(
    expr: &Expr,
    binder: &str,
    lo: &mut i64,
    hi: &mut i64,
    lo_set: &mut bool,
    hi_set: &mut bool,
) {
    let is_binder = |e: &Expr| matches!(e, Expr::Var(i) if i.name == binder || i.name == "self");
    let as_const = |e: &Expr| -> Option<i64> {
        match e {
            Expr::Int(n, _) => Some(*n),
            Expr::Unary {
                op: UnaryOp::Neg,
                expr: inner,
                ..
            } => match inner.as_ref() {
                Expr::Int(n, _) => Some(-*n),
                _ => None,
            },
            _ => None,
        }
    };

    match expr {
        Expr::Binary {
            op: BinOp::And,
            lhs,
            rhs,
            ..
        } => {
            refine_bounds_from_pred(lhs, binder, lo, hi, lo_set, hi_set);
            refine_bounds_from_pred(rhs, binder, lo, hi, lo_set, hi_set);
        }
        Expr::Binary { op, lhs, rhs, .. } if is_binder(lhs) => {
            if let Some(c) = as_const(rhs) {
                match op {
                    BinOp::Ge => {
                        *lo = if *lo_set { (*lo).max(c) } else { c };
                        *lo_set = true;
                    }
                    BinOp::Gt => {
                        let c1 = c.saturating_add(1);
                        *lo = if *lo_set { (*lo).max(c1) } else { c1 };
                        *lo_set = true;
                    }
                    BinOp::Le => {
                        *hi = if *hi_set { (*hi).min(c) } else { c };
                        *hi_set = true;
                    }
                    BinOp::Lt => {
                        let c1 = c.saturating_sub(1);
                        *hi = if *hi_set { (*hi).min(c1) } else { c1 };
                        *hi_set = true;
                    }
                    BinOp::Eq => {
                        *lo = c;
                        *hi = c;
                        *lo_set = true;
                        *hi_set = true;
                    }
                    _ => {}
                }
            } else if *op == BinOp::In {
                match rhs.as_ref() {
                    Expr::Range {
                        lo: rlo,
                        hi: rhi,
                        inclusive,
                        ..
                    } => {
                        if let (Some(a), Some(b)) = (as_const(rlo), as_const(rhi)) {
                            let b = if *inclusive { b } else { b.saturating_sub(1) };
                            *lo = if *lo_set { (*lo).max(a) } else { a };
                            *hi = if *hi_set { (*hi).min(b) } else { b };
                            *lo_set = true;
                            *hi_set = true;
                        }
                    }
                    Expr::List(items, _) | Expr::Set(items, _) => {
                        let Some(vals) = items.iter().map(as_const).collect::<Option<Vec<i64>>>()
                        else {
                            return;
                        };
                        if let (Some(&min_v), Some(&max_v)) = (vals.iter().min(), vals.iter().max())
                        {
                            *lo = if *lo_set { (*lo).max(min_v) } else { min_v };
                            *hi = if *hi_set { (*hi).min(max_v) } else { max_v };
                            *lo_set = true;
                            *hi_set = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

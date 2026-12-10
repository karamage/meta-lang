//! Single-line source rendering of expressions and patterns, for messages
//! and derived artifacts.

use crate::syntax::ast::*;

/// Render an expression without its outermost parentheses.
pub fn expr_top(e: &Expr) -> String {
    let s = expr(e);
    match e {
        Expr::Binary { .. } => s[1..s.len() - 1].to_string(),
        _ => s,
    }
}

pub fn pat(p: &DecisionPat) -> String {
    match p {
        DecisionPat::Wildcard(_) => "_".into(),
        DecisionPat::Bool(b, _) => b.to_string(),
        DecisionPat::Int(n, _) => n.to_string(),
        DecisionPat::Str(s) => format!("{:?}", s.value),
        DecisionPat::Ident(i) => i.name.clone(),
        DecisionPat::Some(p, _) => format!("Some({})", pat(p)),
        DecisionPat::Range {
            lo, hi, inclusive, ..
        } => {
            if *inclusive {
                format!("{lo}..={hi}")
            } else {
                format!("{lo}..{hi}")
            }
        }
        DecisionPat::Compare { op, val, .. } => {
            let sym = match op {
                CmpPatOp::Lt => "<",
                CmpPatOp::Le => "<=",
                CmpPatOp::Gt => ">",
                CmpPatOp::Ge => ">=",
                CmpPatOp::Ne => "!=",
            };
            format!("{sym} {val}")
        }
        DecisionPat::Or(alts, _) => alts.iter().map(pat).collect::<Vec<_>>().join(", "),
    }
}

pub fn expr(e: &Expr) -> String {
    match e {
        Expr::Int(n, _) => n.to_string(),
        Expr::Bool(b, _) => b.to_string(),
        Expr::Str(s) => format!("{:?}", s.value),
        Expr::Var(i) => i.name.clone(),
        Expr::List(xs, _) => format!("[{}]", xs.iter().map(expr).collect::<Vec<_>>().join(", ")),
        Expr::Set(xs, _) => format!("{{{}}}", xs.iter().map(expr).collect::<Vec<_>>().join(", ")),
        Expr::Record { ty, fields, .. } => {
            let inner = fields
                .iter()
                .map(|(k, v)| format!("{}: {}", k.name, expr(v)))
                .collect::<Vec<_>>()
                .join(", ");
            match ty {
                Some(t) => format!("{} {{ {inner} }}", t.name),
                None => format!("{{ {inner} }}"),
            }
        }
        Expr::With { base, updates, .. } => {
            let u = updates
                .iter()
                .map(|(k, v)| format!("{}: {}", k.name, expr(v)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} with {{ {u} }}", expr(base))
        }
        Expr::Field { base, field, .. } => format!("{}.{}", expr(base), field.name),
        Expr::Index { base, index, .. } => {
            format!("{}[{}]", expr(base), expr(index))
        }
        Expr::Range {
            lo, hi, inclusive, ..
        } => {
            let op = if *inclusive { "..=" } else { ".." };
            format!("{}{op}{}", expr(lo), expr(hi))
        }
        Expr::Unary {
            op, expr: inner, ..
        } => match op {
            UnaryOp::Neg => format!("-{}", expr(inner)),
            UnaryOp::Not => format!("not {}", expr(inner)),
        },
        Expr::Binary { op, lhs, rhs, .. } => {
            format!("({} {} {})", expr(lhs), op.symbol(), expr(rhs))
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => format!(
            "if {} then {} else {}",
            expr(cond),
            expr(then_branch),
            expr(else_branch)
        ),
        Expr::LetIn {
            name, value, body, ..
        } => format!("let {} = {} in {}", name.name, expr(value), expr(body)),
        Expr::Call { func, args, .. } => format!(
            "{}({})",
            func.name,
            args.iter().map(expr).collect::<Vec<_>>().join(", ")
        ),
        Expr::Quantifier {
            kind,
            bindings,
            body,
            ..
        } => {
            let kw = match kind {
                QuantKind::Forall => "forall",
                QuantKind::Exists => "exists",
            };
            let bs = bindings
                .iter()
                .map(|b| match &b.domain {
                    QuantDomain::Expr(e) => format!("{} in {}", b.name.name, expr(e)),
                    QuantDomain::Type(TypeExpr::Named(i)) => {
                        format!("{} in {}", b.name.name, i.name)
                    }
                    QuantDomain::Type(_) => b.name.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{kw} {bs}: {}", expr(body))
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            let a = arms
                .iter()
                .map(|m| format!("{} => {}", pat(&m.pat), expr(&m.body)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("match {} {{ {a} }}", expr(scrutinee))
        }
    }
}

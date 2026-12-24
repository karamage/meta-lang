//! Single-line source rendering of expressions and patterns, for messages
//! and derived artifacts.
//!
//! `meta fmt` writes properties with it and `meta diff` compares its output, so
//! the text must parse back to the same tree: parentheses may only be left out
//! where the parser would group the same way without them.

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
        DecisionPat::Str(s) => quoted(&s.value),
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

/// A string literal, using only the escapes the lexer knows.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn wrap_if(s: String, parens: bool) -> String {
    if parens {
        format!("({s})")
    } else {
        s
    }
}

/// Does [`expr`] end in a part that would swallow an operator written after it?
/// The bodies of `if`, `let` and quantifiers reach as far as they can.
fn open_ended(e: &Expr) -> bool {
    match e {
        Expr::If { .. } | Expr::LetIn { .. } | Expr::Quantifier { .. } => true,
        Expr::Unary { expr, .. } => open_ended(expr),
        _ => false,
    }
}

/// The base of `.field`, `[index]` and `with`, which bind tighter than any operator.
fn base(e: &Expr) -> String {
    wrap_if(
        expr(e),
        open_ended(e) || matches!(e, Expr::Unary { .. } | Expr::Range { .. }),
    )
}

/// An operand that more text follows, or that binds tighter than a range.
fn operand(e: &Expr) -> String {
    wrap_if(expr(e), open_ended(e) || matches!(e, Expr::Range { .. }))
}

pub fn expr(e: &Expr) -> String {
    match e {
        Expr::Int(n, _) => n.to_string(),
        Expr::Bool(b, _) => b.to_string(),
        Expr::Str(s) => quoted(&s.value),
        Expr::Var(i) => i.name.clone(),
        Expr::List(xs, _) => format!("[{}]", xs.iter().map(expr).collect::<Vec<_>>().join(", ")),
        Expr::Set(xs, _) => format!("{{{}}}", xs.iter().map(expr).collect::<Vec<_>>().join(", ")),
        Expr::Map(entries, _) => {
            if entries.is_empty() {
                "{=>}".into()
            } else {
                let inner = entries
                    .iter()
                    .map(|(k, v)| format!("{} => {}", expr(k), expr(v)))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{{ {inner} }}")
            }
        }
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
        Expr::With {
            base: b, updates, ..
        } => {
            let u = updates
                .iter()
                .map(|(k, v)| format!("{}: {}", k.name, expr(v)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} with {{ {u} }}", base(b))
        }
        Expr::Field { base: b, field, .. } => format!("{}.{}", base(b), field.name),
        Expr::Index { base: b, index, .. } => {
            format!("{}[{}]", base(b), expr(index))
        }
        Expr::Range {
            lo, hi, inclusive, ..
        } => {
            let op = if *inclusive { "..=" } else { ".." };
            format!("{}{op}{}", operand(lo), operand(hi))
        }
        Expr::Unary {
            op, expr: inner, ..
        } => {
            let inner = wrap_if(expr(inner), matches!(**inner, Expr::Range { .. }));
            match op {
                UnaryOp::Neg => format!("-{inner}"),
                UnaryOp::Not => format!("not {inner}"),
            }
        }
        Expr::Binary { op, lhs, rhs, .. } => {
            // A range binds tighter than a comparison and looser than arithmetic.
            let arithmetic = matches!(
                op,
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
            );
            let range = |e: &Expr| arithmetic && matches!(e, Expr::Range { .. });
            format!(
                "({} {} {})",
                wrap_if(expr(lhs), open_ended(lhs) || range(lhs)),
                op.symbol(),
                wrap_if(expr(rhs), range(rhs))
            )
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
        } => format!(
            "let {} = {} in {}",
            name.name,
            wrap_if(expr(value), open_ended(value)),
            expr(body)
        ),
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

/// Single-line rendering of a temporal formula.
pub fn temporal(t: &Temporal) -> String {
    // How tightly the parser binds the outermost operator, as written by `temporal`.
    fn binding(t: &Temporal) -> u8 {
        match t {
            Temporal::Atom(Expr::Binary { op, .. }) => match op {
                BinOp::Iff => 10,
                BinOp::Implies => 20,
                BinOp::Or => 30,
                BinOp::And => 40,
                _ => 50,
            },
            Temporal::Until(..) | Temporal::Unless(..) | Temporal::LeadsTo(..) => 15,
            Temporal::Implies(..) => 20,
            Temporal::Or(..) => 30,
            Temporal::And(..) => 40,
            _ => 50,
        }
    }
    // `eventually p or q` is `eventually (p or q)`: a state predicate after a
    // prefix operator takes every `and`, `or` and `implies` that follows.
    fn swallows(t: &Temporal) -> bool {
        match t {
            Temporal::Atom(Expr::Binary { rhs, .. }) => open_ended(rhs),
            Temporal::Atom(e) => open_ended(e),
            Temporal::Always(a) | Temporal::Eventually(a) | Temporal::Possibly(a) => {
                matches!(**a, Temporal::Atom(_)) || (binding(a) == 50 && swallows(a))
            }
            Temporal::Not(a) => {
                !matches!(**a, Temporal::Atom(_) | Temporal::Not(_))
                    && binding(a) == 50
                    && swallows(a)
            }
            Temporal::And(_, b)
            | Temporal::Or(_, b)
            | Temporal::Implies(_, b)
            | Temporal::Until(_, b)
            | Temporal::Unless(_, b)
            | Temporal::LeadsTo(_, b) => swallows(b),
        }
    }
    let prefix = |kw: &str, a: &Temporal| {
        let group = !matches!(a, Temporal::Atom(_)) && binding(a) < 50;
        format!("{kw} {}", wrap_if(temporal(a), group))
    };
    let connective = |a: &Temporal, op: &str, b: &Temporal, left: u8, right: u8| {
        format!(
            "{} {op} {}",
            wrap_if(temporal(a), binding(a) < left || swallows(a)),
            wrap_if(temporal(b), binding(b) < right)
        )
    };
    // The parser reads these at any level, but side by side they are hard to tell apart.
    let relation = |a: &Temporal, op: &str, b: &Temporal| {
        let group = |t: &Temporal, min: u8| match t {
            Temporal::Atom(_) => binding(t) < min,
            _ => binding(t) < 50,
        };
        format!(
            "{} {op} {}",
            wrap_if(temporal(a), group(a, 30)),
            wrap_if(temporal(b), group(b, 20))
        )
    };
    match t {
        Temporal::Atom(e) => expr_top(e),
        Temporal::Not(a) => {
            let group = binding(a) < 50 || matches!(**a, Temporal::Atom(_) | Temporal::Not(_));
            format!("not {}", wrap_if(temporal(a), group))
        }
        Temporal::Always(a) => prefix("always", a),
        Temporal::Eventually(a) => prefix("eventually", a),
        Temporal::Possibly(a) => prefix("possibly", a),
        Temporal::And(a, b) => connective(a, "and", b, 40, 41),
        Temporal::Or(a, b) => connective(a, "or", b, 30, 31),
        Temporal::Implies(a, b) => connective(a, "implies", b, 21, 20),
        Temporal::Until(a, b) => relation(a, "until", b),
        Temporal::Unless(a, b) => relation(a, "unless", b),
        Temporal::LeadsTo(a, b) => relation(a, "leads_to", b),
    }
}

/// Single-line rendering of a quantitative Markov expectation (`prob(...) >= ...`).
pub fn quant_expect(ex: &QuantExpectDecl) -> String {
    let m = match &ex.metric {
        QuantMetric::Prob(e) => format!("prob({})", expr_top(e)),
        QuantMetric::Cost {
            counter,
            percentile: None,
        } => format!("cost({})", counter.name),
        QuantMetric::Cost {
            counter,
            percentile: Some(p),
        } => format!("cost({}, p{p})", counter.name),
    };
    format!("{m} {} {}", ex.cmp.symbol(), ex.bound_text)
}

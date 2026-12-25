//! Mutation operators: every small, type-preserving change to the *behaviour*
//! of a spec (guards, steps, `init`, decision outputs, function bodies).
//!
//! Claims (`invariant`, `transition`, `property`, `reachable`, `ensure`, `law`,
//! `scenario`, `expect`) are never mutated: they are what the mutants test.

use crate::diag::Span;
use crate::sema::check::SemanticModel;
use crate::syntax::ast::*;
use crate::syntax::pretty;

/// What a mutant replaces in the model.
#[derive(Clone, Debug)]
pub(super) enum Change {
    Machine(usize, Box<MachineDecl>),
    Decision(usize, Box<DecisionDecl>),
    Fn(String, Expr),
}

/// One planted bug, before it is checked.
#[derive(Clone, Debug)]
pub(super) struct Mutant {
    /// The declaration it lives in: a machine, decision or function name.
    pub target: String,
    /// Where inside the target: `release require`, `row 3`, `init`.
    pub place: String,
    pub operator: &'static str,
    pub span: Span,
    pub from: String,
    pub to: String,
    pub change: Change,
}

/// One edit of a subtree, already rebuilt into a `T`.
struct Edit<T> {
    node: T,
    operator: &'static str,
    span: Span,
    from: String,
    to: String,
}

impl<T> Edit<T> {
    fn lift<U>(self, f: impl FnOnce(T) -> U) -> Edit<U> {
        Edit {
            node: f(self.node),
            operator: self.operator,
            span: self.span,
            from: self.from,
            to: self.to,
        }
    }
}

/// How the value of an expression is used, which decides what may replace it.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    /// A Boolean condition: atoms are negated.
    Cond,
    /// The whole right-hand side of an assignment or a decision output: enum
    /// values are replaced by several others, integers move both ways.
    Output,
    /// An operand of `<`, `<=`, `>` or `>=`: the operator covers its boundary.
    Bound,
    Other,
}

struct Scope<'a> {
    model: &'a SemanticModel,
    /// Names that shadow enum variants here.
    names: Vec<String>,
}

const MAX_ALTERNATIVES: usize = 3;

/// The one operator that changes an assumption instead of a step.
pub(super) const WEAKEN_FAIRNESS: &str = "weaken fairness";

impl Scope<'_> {
    fn with(&self, extra: impl IntoIterator<Item = String>) -> Scope<'_> {
        let mut names = self.names.clone();
        names.extend(extra);
        Scope {
            model: self.model,
            names,
        }
    }

    /// The other variants of the enum `id` belongs to, starting after it.
    fn sibling_variants(&self, id: &Ident) -> Vec<String> {
        if self.names.contains(&id.name) {
            return Vec::new();
        }
        let Some(def) = self
            .model
            .variant_owner
            .get(&id.name)
            .and_then(|owner| self.model.enums.get(owner))
        else {
            return Vec::new();
        };
        let at = def.variants.iter().position(|v| *v == id.name).unwrap_or(0);
        let n = def.variants.len();
        (1..n).map(|k| def.variants[(at + k) % n].clone()).collect()
    }
}

fn replace(orig: &Expr, node: Expr, operator: &'static str) -> Edit<Expr> {
    Edit {
        from: pretty::expr_top(orig),
        to: pretty::expr_top(&node),
        operator,
        span: orig.span(),
        node,
    }
}

fn negate(e: &Expr) -> Expr {
    Expr::Unary {
        op: UnaryOp::Not,
        expr: Box::new(e.clone()),
        span: e.span(),
    }
}

fn swapped_op(op: BinOp) -> Option<(BinOp, &'static str)> {
    Some(match op {
        BinOp::Lt => (BinOp::Le, "boundary"),
        BinOp::Le => (BinOp::Lt, "boundary"),
        BinOp::Gt => (BinOp::Ge, "boundary"),
        BinOp::Ge => (BinOp::Gt, "boundary"),
        BinOp::Eq => (BinOp::Ne, "negate condition"),
        BinOp::Ne => (BinOp::Eq, "negate condition"),
        BinOp::In => (BinOp::NotIn, "negate condition"),
        BinOp::NotIn => (BinOp::In, "negate condition"),
        BinOp::Add => (BinOp::Sub, "arithmetic"),
        BinOp::Sub => (BinOp::Add, "arithmetic"),
        BinOp::Mul => (BinOp::Add, "arithmetic"),
        BinOp::Div => (BinOp::Mul, "arithmetic"),
        BinOp::Rem | BinOp::And | BinOp::Or | BinOp::Implies | BinOp::Iff => return None,
    })
}

fn exprs(e: &Expr, role: Role, cx: &Scope) -> Vec<Edit<Expr>> {
    let mut out = Vec::new();
    match e {
        Expr::Int(n, sp) => {
            if role != Role::Bound {
                let mut to = vec![n.checked_add(1)];
                if role == Role::Output {
                    to.push(n.checked_sub(1));
                }
                for v in to.into_iter().flatten() {
                    out.push(replace(e, Expr::Int(v, *sp), "constant"));
                }
            }
        }
        Expr::Bool(b, sp) => out.push(replace(e, Expr::Bool(!b, *sp), "constant")),
        Expr::Var(id) => {
            let take = if role == Role::Output {
                MAX_ALTERNATIVES
            } else {
                1
            };
            for name in cx.sibling_variants(id).into_iter().take(take) {
                let node = Expr::Var(Ident {
                    name,
                    span: id.span,
                });
                out.push(replace(e, node, "enum value"));
            }
            if role == Role::Cond {
                out.push(replace(e, negate(e), "negate condition"));
            }
        }
        Expr::Unary { op, expr, span } => {
            let inner_role = match op {
                UnaryOp::Not => {
                    out.push(replace(e, (**expr).clone(), "negate condition"));
                    // Negating the atom below `not` would be the same change.
                    if matches!(**expr, Expr::Binary { .. }) {
                        Role::Cond
                    } else {
                        Role::Other
                    }
                }
                UnaryOp::Neg => role,
            };
            out.extend(exprs(expr, inner_role, cx).into_iter().map(|m| {
                m.lift(|x| Expr::Unary {
                    op: *op,
                    expr: Box::new(x),
                    span: *span,
                })
            }));
        }
        Expr::Binary { op, lhs, rhs, span } => {
            if let Some((new, operator)) = swapped_op(*op) {
                let node = Expr::Binary {
                    op: new,
                    lhs: lhs.clone(),
                    rhs: rhs.clone(),
                    span: *span,
                };
                out.push(replace(e, node, operator));
            }
            if matches!(op, BinOp::And | BinOp::Or) {
                out.push(replace(e, (**rhs).clone(), "drop condition"));
                out.push(replace(e, (**lhs).clone(), "drop condition"));
            }
            let role = match op {
                BinOp::And | BinOp::Or | BinOp::Implies | BinOp::Iff => Role::Cond,
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => Role::Bound,
                _ => Role::Other,
            };
            out.extend(pair(lhs, rhs, role, cx).into_iter().map(|m| {
                m.lift(|(l, r)| Expr::Binary {
                    op: *op,
                    lhs: l,
                    rhs: r,
                    span: *span,
                })
            }));
        }
        Expr::Range {
            lo,
            hi,
            inclusive,
            span,
        } => out.extend(pair(lo, hi, Role::Other, cx).into_iter().map(|m| {
            m.lift(|(lo, hi)| Expr::Range {
                lo,
                hi,
                inclusive: *inclusive,
                span: *span,
            })
        })),
        Expr::Index { base, index, span } => {
            out.extend(exprs(index, Role::Other, cx).into_iter().map(|m| {
                m.lift(|i| Expr::Index {
                    base: base.clone(),
                    index: Box::new(i),
                    span: *span,
                })
            }))
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
            span,
        } => {
            out.push(replace(e, (**then_branch).clone(), "force branch"));
            out.push(replace(e, (**else_branch).clone(), "force branch"));
            out.extend(exprs(cond, Role::Cond, cx).into_iter().map(|m| {
                m.lift(|c| Expr::If {
                    cond: Box::new(c),
                    then_branch: then_branch.clone(),
                    else_branch: else_branch.clone(),
                    span: *span,
                })
            }));
            out.extend(
                pair(then_branch, else_branch, role, cx)
                    .into_iter()
                    .map(|m| {
                        m.lift(|(t, f)| Expr::If {
                            cond: cond.clone(),
                            then_branch: t,
                            else_branch: f,
                            span: *span,
                        })
                    }),
            );
        }
        Expr::LetIn {
            name,
            value,
            body,
            span,
        } => {
            let rebuild = |v: Box<Expr>, b: Box<Expr>| Expr::LetIn {
                name: name.clone(),
                value: v,
                body: b,
                span: *span,
            };
            out.extend(
                exprs(value, Role::Other, cx)
                    .into_iter()
                    .map(|m| m.lift(|v| rebuild(Box::new(v), body.clone()))),
            );
            let inner = cx.with([name.name.clone()]);
            out.extend(
                exprs(body, role, &inner)
                    .into_iter()
                    .map(|m| m.lift(|b| rebuild(value.clone(), Box::new(b)))),
            );
        }
        Expr::Quantifier {
            kind,
            bindings,
            body,
            span,
        } => {
            let rebuild = |kind: QuantKind, b: Expr| Expr::Quantifier {
                kind,
                bindings: bindings.clone(),
                body: Box::new(b),
                span: *span,
            };
            let other = match kind {
                QuantKind::Forall => QuantKind::Exists,
                QuantKind::Exists => QuantKind::Forall,
            };
            out.push(replace(e, rebuild(other, (**body).clone()), "quantifier"));
            let inner = cx.with(bindings.iter().map(|b| b.name.name.clone()));
            out.extend(
                exprs(body, Role::Cond, &inner)
                    .into_iter()
                    .map(|m| m.lift(|b| rebuild(*kind, b))),
            );
        }
        Expr::Match {
            scrutinee,
            arms,
            span,
        } => {
            for (i, arm) in arms.iter().enumerate() {
                let inner = cx.with(pat_names(&arm.pat));
                out.extend(exprs(&arm.body, role, &inner).into_iter().map(|m| {
                    m.lift(|body| {
                        let mut arms = arms.clone();
                        arms[i].body = body;
                        Expr::Match {
                            scrutinee: scrutinee.clone(),
                            arms,
                            span: *span,
                        }
                    })
                }));
            }
        }
        Expr::Call { func, args, span } => {
            if role == Role::Cond {
                out.push(replace(e, negate(e), "negate condition"));
            }
            out.extend(items(args, cx).into_iter().map(|m| {
                m.lift(|args| Expr::Call {
                    func: func.clone(),
                    args,
                    span: *span,
                })
            }));
        }
        Expr::Field { .. } => {
            if role == Role::Cond {
                out.push(replace(e, negate(e), "negate condition"));
            }
        }
        Expr::List(xs, sp) | Expr::Set(xs, sp) => {
            let is_list = matches!(e, Expr::List(..));
            let rebuild = |xs: Vec<Expr>| {
                if is_list {
                    Expr::List(xs, *sp)
                } else {
                    Expr::Set(xs, *sp)
                }
            };
            if xs.len() > 1 {
                for i in 0..xs.len() {
                    let mut fewer = xs.clone();
                    fewer.remove(i);
                    out.push(replace(e, rebuild(fewer), "drop element"));
                }
            }
        }
        Expr::Record { ty, fields, span } => {
            out.extend(named(fields, cx).into_iter().map(|m| {
                m.lift(|fields| Expr::Record {
                    ty: ty.clone(),
                    fields,
                    span: *span,
                })
            }));
        }
        Expr::With {
            base,
            updates,
            span,
        } => {
            out.extend(named(updates, cx).into_iter().map(|m| {
                m.lift(|updates| Expr::With {
                    base: base.clone(),
                    updates,
                    span: *span,
                })
            }));
        }
        Expr::Map(..) | Expr::Str(_) => {}
    }
    out
}

type Pair = (Box<Expr>, Box<Expr>);

fn pair(a: &Expr, b: &Expr, role: Role, cx: &Scope) -> Vec<Edit<Pair>> {
    let left = exprs(a, role, cx)
        .into_iter()
        .map(|m| m.lift(|x| (Box::new(x), Box::new(b.clone()))));
    let right = exprs(b, role, cx)
        .into_iter()
        .map(|m| m.lift(|x| (Box::new(a.clone()), Box::new(x))));
    left.chain(right).collect()
}

fn items(xs: &[Expr], cx: &Scope) -> Vec<Edit<Vec<Expr>>> {
    let mut out = Vec::new();
    for (i, x) in xs.iter().enumerate() {
        out.extend(exprs(x, Role::Other, cx).into_iter().map(|m| {
            m.lift(|x| {
                let mut xs = xs.to_vec();
                xs[i] = x;
                xs
            })
        }));
    }
    out
}

type Fields = Vec<(Ident, Expr)>;

fn named(fields: &Fields, cx: &Scope) -> Vec<Edit<Fields>> {
    let mut out = Vec::new();
    for (i, (_, x)) in fields.iter().enumerate() {
        out.extend(exprs(x, Role::Output, cx).into_iter().map(|m| {
            m.lift(|x| {
                let mut fs = fields.clone();
                fs[i].1 = x;
                fs
            })
        }));
    }
    out
}

fn pat_names(p: &DecisionPat) -> Vec<String> {
    match p {
        DecisionPat::Ident(i) => vec![i.name.clone()],
        DecisionPat::Some(p, _) => pat_names(p),
        DecisionPat::Or(ps, _) => ps.iter().flat_map(pat_names).collect(),
        _ => Vec::new(),
    }
}

/// Edits of an optional Boolean guard, including removing it.
fn guard(g: &Expr, cx: &Scope) -> Vec<Edit<Option<Expr>>> {
    let mut out: Vec<Edit<Option<Expr>>> = exprs(g, Role::Cond, cx)
        .into_iter()
        .map(|m| m.lift(Some))
        .collect();
    // For `a and b`, dropping either side already covers the interesting cases.
    if !matches!(g, Expr::Binary { op: BinOp::And, .. }) {
        out.push(Edit {
            node: None,
            operator: "drop guard",
            span: g.span(),
            from: pretty::expr_top(g),
            to: "true".into(),
        });
    }
    out
}

/// Every mutant of machine `idx`.
pub(super) fn machine(idx: usize, mac: &MachineDecl, model: &SemanticModel) -> Vec<Mutant> {
    let mut out = Vec::new();
    let mut push = |place: String, edit: Edit<MachineDecl>| {
        out.push(Mutant {
            target: mac.name.name.clone(),
            place,
            operator: edit.operator,
            span: edit.span,
            from: edit.from,
            to: edit.to,
            change: Change::Machine(idx, Box::new(edit.node)),
        });
    };
    let fields: Vec<String> = mac.state.iter().map(|f| f.name.name.clone()).collect();
    let state = Scope {
        model,
        names: fields.clone(),
    };
    let plain = Scope {
        model,
        names: Vec::new(),
    };

    for (i, (field, value)) in mac.init.iter().enumerate() {
        for m in exprs(value, Role::Output, &plain) {
            push(
                format!("init {}", field.name),
                m.lift(|v| {
                    let mut d = mac.clone();
                    d.init[i].1 = v;
                    d
                }),
            );
        }
    }

    for (ai, act) in mac.actions.iter().enumerate() {
        // `ensure`-only actions have no step to mutate.
        let name = &act.name.name;
        let edit_act = |f: &dyn Fn(&mut ActionDecl)| {
            let mut d = mac.clone();
            f(&mut d.actions[ai]);
            d
        };
        let scope = state.with(
            act.params
                .iter()
                .map(|p| p.name.name.clone())
                .chain(act.locals.iter().map(|l| l.name.name.clone())),
        );
        let weaker = match act.fairness {
            Fairness::Strong => Some(Fairness::Weak),
            Fairness::Weak => Some(Fairness::None),
            Fairness::None | Fairness::Fault => None,
        };
        if let Some(weaker) = weaker {
            push(
                name.clone(),
                Edit {
                    node: edit_act(&|a| a.fairness = weaker),
                    operator: WEAKEN_FAIRNESS,
                    span: act.name.span,
                    from: format!("{}action {name}", act.fairness.keyword()),
                    to: format!("{}action {name}", weaker.keyword()),
                },
            );
        }
        if let Some(req) = &act.require {
            for m in guard(req, &scope) {
                push(
                    format!("{name} require"),
                    m.lift(|g| edit_act(&|a| a.require = g.clone())),
                );
            }
        }
        for (si, st) in act.steps.iter().enumerate() {
            let place = if act.is_multi_step() {
                format!("{name}.{}", act.step_label(si))
            } else {
                name.clone()
            };
            let scope = scope.with(st.choices.iter().map(|(c, _)| c.name.clone()));
            if let Some(aw) = &st.await_ {
                for m in guard(aw, &scope) {
                    push(
                        format!("{place} await"),
                        m.lift(|g| edit_act(&|a| a.steps[si].await_ = g.clone())),
                    );
                }
            }
            for (fi, (field, value)) in st.assigns.iter().enumerate() {
                push(
                    place.clone(),
                    Edit {
                        node: edit_act(&|a| {
                            a.steps[si].assigns.remove(fi);
                        }),
                        operator: "drop assignment",
                        span: field.span.to(value.span()),
                        from: format!("{} = {}", field.name, pretty::expr_top(value)),
                        to: format!("{} unchanged", field.name),
                    },
                );
                for mut m in exprs(value, Role::Output, &scope) {
                    // Name the field when its whole value was replaced.
                    if m.span == value.span() {
                        m.from = format!("{} = {}", field.name, m.from);
                        m.to = format!("{} = {}", field.name, m.to);
                    }
                    push(
                        place.clone(),
                        m.lift(|v| edit_act(&|a| a.steps[si].assigns[fi].1 = v.clone())),
                    );
                }
            }
            if si + 1 < act.steps.len() {
                push(
                    name.clone(),
                    Edit {
                        node: edit_act(&|a| a.steps.swap(si, si + 1)),
                        operator: "reorder steps",
                        span: st.span,
                        from: format!("{} then {}", act.step_label(si), act.step_label(si + 1)),
                        to: format!("{} then {}", act.step_label(si + 1), act.step_label(si)),
                    },
                );
            }
        }
    }
    out
}

/// Every mutant of a decision table: its outputs, row by row. Patterns are
/// left alone because the table's own completeness proof already covers them.
pub(super) fn decision(idx: usize, dec: &DecisionDecl, model: &SemanticModel) -> Vec<Mutant> {
    let scope = Scope {
        model,
        names: dec.params.iter().map(|p| p.name.name.clone()).collect(),
    };
    let mut out = Vec::new();
    for (ri, row) in dec.rows.iter().enumerate() {
        let pats: Vec<String> = row.pats.iter().map(pretty::pat).collect();
        for m in exprs(&row.output, Role::Output, &scope) {
            let mut d = dec.clone();
            d.rows[ri].output = m.node;
            out.push(Mutant {
                target: dec.name.name.clone(),
                place: format!("row | {} |", pats.join(" | ")),
                operator: m.operator,
                span: m.span,
                from: m.from,
                to: m.to,
                change: Change::Decision(idx, Box::new(d)),
            });
        }
    }
    out
}

/// Every mutant of a pure function's body.
pub(super) fn function(name: &str, model: &SemanticModel) -> Vec<Mutant> {
    let Some(sig) = model.fns.get(name) else {
        return Vec::new();
    };
    let scope = Scope {
        model,
        names: sig.params.iter().map(|(n, _)| n.clone()).collect(),
    };
    exprs(&sig.body, Role::Output, &scope)
        .into_iter()
        .map(|m| Mutant {
            target: name.to_string(),
            place: "body".into(),
            operator: m.operator,
            span: m.span,
            from: m.from,
            to: m.to,
            change: Change::Fn(name.to_string(), m.node),
        })
        .collect()
}

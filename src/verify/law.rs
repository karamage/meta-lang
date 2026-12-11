//! Compile-time verification of refinement type inhabitation and algebraic
//! `law` declarations.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::diag::Diagnostic;
use crate::sema::check::SemanticModel;
use crate::sema::eval::{
    collect_expr_ints, collect_pat_ints, eval_expr, partition_interval, sample_type_domain,
    EvalCtx, Val,
};
use crate::sema::types::Ty;
use crate::syntax::ast::*;

#[derive(Clone, Debug, Serialize)]
pub struct VerifiedLaw {
    pub name: String,
    pub title: Option<String>,
    pub req_id: Option<String>,
    pub instances_checked: usize,
    /// Every value of every quantified domain was enumerated, so the law is
    /// proved. Otherwise integer domains were boundary-partitioned.
    pub exhaustive: bool,
}

impl VerifiedLaw {
    pub fn verdict(&self) -> String {
        let n = self.instances_checked;
        if self.exhaustive {
            format!("proved exhaustively ({n} instance(s))")
        } else {
            format!("holds on {n} boundary-partitioned instance(s)")
        }
    }
}

/// Checks that every user-defined refinement type alias has at least one valid inhabitant.
pub fn check_type_inhabitation(model: &SemanticModel, diags: &mut Vec<Diagnostic>) {
    let empty_thresholds = BTreeSet::new();
    for (name, ty) in &model.aliases {
        if matches!(ty, Ty::Refined { .. }) {
            let domain = sample_type_domain(ty, model, &empty_thresholds);
            if domain.is_empty() {
                if let Some(&span) = model.type_spans.get(name) {
                    diags.push(
                        Diagnostic::error(
                            "E0505",
                            format!(
                                "refinement type `{name}` is uninhabited (no value satisfies its `where` predicate)"
                            ),
                            span,
                        )
                        .help("check for contradictory bounds in the `where` clause"),
                    );
                }
            }
        }
    }
}

pub fn verify_law(
    req_id: Option<String>,
    law: &LawDecl,
    model: &SemanticModel,
    diags: &mut Vec<Diagnostic>,
) -> Option<VerifiedLaw> {
    // Top-level `forall x1 in D1, ...: body` gets explicit counterexample extraction & vacuity check!
    if let Expr::Quantifier {
        kind: QuantKind::Forall,
        bindings,
        body,
        ..
    } = &law.body
    {
        let mut thresholds = BTreeSet::new();
        collect_expr_ints(body, &mut thresholds);
        for sig in model.fns.values() {
            collect_expr_ints(&sig.body, &mut thresholds);
        }
        for (_, d) in &model.decisions {
            for row in &d.rows {
                row.pats
                    .iter()
                    .for_each(|p| collect_pat_ints(p, &mut thresholds));
                collect_expr_ints(&row.output, &mut thresholds);
            }
        }

        let mut domains: Vec<(String, Vec<Val>)> = Vec::new();
        let empty_ctx = EvalCtx::new(model);
        let mut exhaustive = true;
        for b in bindings {
            let vals = match &b.domain {
                QuantDomain::Type(te) => {
                    let ty = model.resolve_type_expr_pure(te)?;
                    sample_type_domain(&ty, model, &thresholds)
                }
                QuantDomain::Expr(e) => match eval_expr(e, &empty_ctx) {
                    Ok(Val::List(xs)) => xs,
                    Ok(Val::Set(xs)) => xs.into_iter().collect(),
                    Ok(Val::Map(entries)) => entries.into_keys().collect(),
                    Ok(Val::Range { lo, hi }) => partition_interval(lo, hi, &thresholds)
                        .into_iter()
                        .map(Val::Int)
                        .collect(),
                    _ => Vec::new(),
                },
            };
            if vals.is_empty() {
                diags.push(Diagnostic::warning(
                    "W0501",
                    format!(
                        "law `{}` quantifies over an empty domain for `{}`",
                        law.name.name, b.name.name
                    ),
                    b.span,
                ));
                return Some(VerifiedLaw {
                    name: law.name.name.clone(),
                    title: law.title.as_ref().map(|t| t.value.clone()),
                    req_id,
                    instances_checked: 0,
                    exhaustive: true,
                });
            }
            exhaustive &= match &b.domain {
                QuantDomain::Type(te) => model
                    .resolve_type_expr_pure(te)
                    .is_some_and(|ty| crate::sema::eval::domain_is_complete(&ty, &vals, model)),
                QuantDomain::Expr(e) => match eval_expr(e, &empty_ctx) {
                    Ok(Val::Range { lo, hi }) => {
                        (hi as i128 - lo as i128 + 1) == vals.len() as i128
                    }
                    Ok(_) => true,
                    Err(_) => false,
                },
            };
            domains.push((b.name.name.clone(), vals));
        }

        let mut runner = ForallRunner {
            domains: &domains,
            body,
            model,
            vars: BTreeMap::new(),
            checked: 0,
            antecedent_satisfied: 0,
            diags,
            law,
        };
        let failed = runner.run(0);
        let checked = runner.checked;
        let antecedent_satisfied = runner.antecedent_satisfied;

        if failed {
            return None;
        }

        let is_implication = matches!(
            body.as_ref(),
            Expr::Binary {
                op: BinOp::Implies,
                ..
            }
        );
        if is_implication && checked > 0 && antecedent_satisfied == 0 {
            diags.push(
                Diagnostic::warning(
                    "W0502",
                    format!(
                        "law `{}` holds vacuously: the condition before `implies` was false for all {checked} checked inputs",
                        law.name.name
                    ),
                    law.body.span(),
                )
                .help("widen the quantifier domain or check the antecedent predicate"),
            );
        }

        return Some(VerifiedLaw {
            name: law.name.name.clone(),
            title: law.title.as_ref().map(|t| t.value.clone()),
            req_id,
            instances_checked: checked,
            exhaustive,
        });
    }

    // Ground (non-quantified) boolean law:
    let ctx = EvalCtx::new(model);
    match eval_expr(&law.body, &ctx) {
        Ok(Val::Bool(true)) => Some(VerifiedLaw {
            name: law.name.name.clone(),
            title: law.title.as_ref().map(|t| t.value.clone()),
            req_id,
            instances_checked: 1,
            exhaustive: true,
        }),
        Ok(Val::Bool(false)) => {
            diags.push(
                Diagnostic::error(
                    "E0506",
                    format!("algebraic law `{}` evaluated to `false`", law.name.name),
                    law.body.span(),
                )
                .label("falsified"),
            );
            None
        }
        Ok(_) => None,
        Err(err) => {
            diags.push(Diagnostic::error("E0507", err.message, err.span));
            None
        }
    }
}

struct ForallRunner<'a> {
    domains: &'a [(String, Vec<Val>)],
    body: &'a Expr,
    model: &'a SemanticModel,
    vars: BTreeMap<String, Val>,
    checked: usize,
    antecedent_satisfied: usize,
    diags: &'a mut Vec<Diagnostic>,
    law: &'a LawDecl,
}

impl ForallRunner<'_> {
    fn run(&mut self, idx: usize) -> bool {
        if self.checked >= 50_000 {
            return false;
        }
        if idx == self.domains.len() {
            self.checked += 1;
            let ctx = EvalCtx::with_vars(self.model, self.vars.clone());
            if let Expr::Binary {
                op: BinOp::Implies,
                lhs,
                ..
            } = self.body
            {
                if matches!(eval_expr(lhs, &ctx), Ok(Val::Bool(true))) {
                    self.antecedent_satisfied += 1;
                }
            }
            match eval_expr(self.body, &ctx) {
                Ok(Val::Bool(true)) => false,
                Ok(Val::Bool(false)) => {
                    let witness = self
                        .domains
                        .iter()
                        .map(|(k, _)| format!("{k} = {}", self.vars[k].display()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.diags.push(
                        Diagnostic::error(
                            "E0506",
                            format!("algebraic law `{}` falsified", self.law.name.name),
                            self.law.body.span(),
                        )
                        .label("does not hold for all inputs")
                        .note(format!("counterexample: ({witness})")),
                    );
                    true
                }
                Ok(_) => false,
                Err(err) => {
                    let witness = self
                        .domains
                        .iter()
                        .map(|(k, _)| format!("{k} = {}", self.vars[k].display()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.diags.push(
                        Diagnostic::error(
                            "E0507",
                            format!(
                                "runtime error in law `{}`: {}",
                                self.law.name.name, err.message
                            ),
                            err.span,
                        )
                        .note(format!("witness: ({witness})")),
                    );
                    true
                }
            }
        } else {
            let (ref name, ref vals) = self.domains[idx];
            for v in vals {
                self.vars.insert(name.clone(), v.clone());
                if self.run(idx + 1) {
                    return true;
                }
            }
            false
        }
    }
}

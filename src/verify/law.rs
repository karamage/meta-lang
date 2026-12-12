//! Compile-time verification of refinement type inhabitation and algebraic
//! `law` declarations.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::diag::Diagnostic;
use crate::sema::check::SemanticModel;
use crate::sema::eval::{
    checked_type_domain, collect_expr_ints, collect_pat_ints, eval_expr, quant_domain, EvalCtx, Val,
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
    pub vacuous: bool,
}

impl VerifiedLaw {
    pub fn verdict(&self) -> String {
        let n = self.instances_checked;
        if n == 0 {
            "vacuous (no inputs checked)".into()
        } else if self.vacuous {
            format!("vacuous (antecedent false on all {n} checked inputs)")
        } else if self.exhaustive {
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
            let domain = match checked_type_domain(ty, model, &empty_thresholds) {
                Ok(values) => values,
                Err(e) => {
                    diags.push(Diagnostic::error("E0507", e.message, e.span));
                    continue;
                }
            };
            if domain.is_empty() {
                if let Some(&span) = model.type_spans.get(name) {
                    diags.push(
                        Diagnostic::error(
                            "E0505",
                            format!(
                                "refinement type `{name}` has no valid value in the checked domain"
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

        let mut runner = ForallRunner {
            bindings,
            thresholds: &thresholds,
            body,
            ctx: EvalCtx::new(model),
            checked: 0,
            prefixes: 0,
            exhaustive: true,
            antecedent_satisfied: 0,
            diags,
            law,
        };
        if runner.run(0) {
            return None;
        }
        let checked = runner.checked;
        let exhaustive = runner.exhaustive;
        let antecedent_satisfied = runner.antecedent_satisfied;
        if checked == 0 {
            diags.push(
                Diagnostic::warning(
                    "W0501",
                    format!("law '{}' has no input tuples", law.name.name),
                    law.body.span(),
                )
                .help("check the quantifier domains and their dependencies"),
            );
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
            vacuous: checked == 0 || (is_implication && antecedent_satisfied == 0),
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
            vacuous: false,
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
        Ok(_) => {
            diags.push(Diagnostic::error(
                "E0507",
                "expected a Boolean law",
                law.body.span(),
            ));
            None
        }
        Err(err) => {
            diags.push(Diagnostic::error("E0507", err.message, err.span));
            None
        }
    }
}

struct ForallRunner<'a> {
    bindings: &'a [QuantBind],
    thresholds: &'a BTreeSet<i64>,
    exhaustive: bool,
    prefixes: usize,
    body: &'a Expr,
    ctx: EvalCtx<'a>,
    checked: usize,
    antecedent_satisfied: usize,
    diags: &'a mut Vec<Diagnostic>,
    law: &'a LawDecl,
}

impl ForallRunner<'_> {
    fn witness(&self, count: usize) -> String {
        self.bindings[..count]
            .iter()
            .map(|b| {
                let key = &b.name.name;
                format!("{key} = {}", self.ctx.vars[key].display())
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn run(&mut self, idx: usize) -> bool {
        if idx == self.bindings.len() {
            if self.checked == 50_000 {
                return self.limit("50000 inputs");
            }
            self.checked += 1;
            if let Expr::Binary {
                op: BinOp::Implies,
                lhs,
                ..
            } = self.body
            {
                if matches!(eval_expr(lhs, &self.ctx), Ok(Val::Bool(true))) {
                    self.antecedent_satisfied += 1;
                }
            }
            let diagnostic = match eval_expr(self.body, &self.ctx) {
                Ok(Val::Bool(true)) => return false,
                Ok(Val::Bool(false)) => Diagnostic::error(
                    "E0506",
                    format!("algebraic law '{}' falsified", self.law.name.name),
                    self.law.body.span(),
                )
                .label("does not hold for all inputs")
                .note(format!("counterexample: ({})", self.witness(idx))),
                Ok(_) => Diagnostic::error("E0507", "expected a Boolean law", self.body.span()),
                Err(e) => Diagnostic::error("E0507", e.message, e.span)
                    .note(format!("witness: ({})", self.witness(idx))),
            };
            self.diags.push(diagnostic);
            return true;
        }
        // Also bound work on empty suffixes where no full tuple is ever reached.
        if self.prefixes >= 100_000 || idx >= 64 {
            return self.limit("100000 prefixes or 64 bindings");
        }
        self.prefixes += 1;
        let binding = &self.bindings[idx];
        let (values, complete) = match quant_domain(binding, &self.ctx, self.thresholds) {
            Ok(domain) => domain,
            Err(e) => {
                self.diags
                    .push(Diagnostic::error("E0507", e.message, e.span).note(format!(
                        "while enumerating '{}' with ({})",
                        binding.name.name,
                        self.witness(idx)
                    )));
                return true;
            }
        };
        if values.is_empty() && !complete {
            self.diags.push(Diagnostic::error(
                "E0505",
                "no valid input found in sampled domain",
                binding.span,
            ));
            return true;
        }
        self.exhaustive &= complete;
        for value in values {
            self.ctx.vars.insert(binding.name.name.clone(), value);
            if self.run(idx + 1) {
                return true;
            }
        }
        self.ctx.vars.remove(&binding.name.name);
        false
    }

    fn limit(&mut self, limit: &str) -> bool {
        self.diags.push(
            Diagnostic::error(
                "E0508",
                format!(
                    "law '{}' exceeded the verification budget ({limit})",
                    self.law.name.name
                ),
                self.law.body.span(),
            )
            .note(format!(
                "checked {} inputs. The search is incomplete",
                self.checked
            ))
            .help("narrow the domains or split the law into independent cases"),
        );
        true
    }
}

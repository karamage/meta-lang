//! Decision table theorem prover (exhaustiveness, conflict-freedom, dead-row
//! detection, output refinement checking) and conformance test vector
//! synthesizer.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::diag::Diagnostic;
use crate::sema::check::SemanticModel;
use crate::sema::eval::{
    checked_type_domain, collect_expr_ints, collect_expr_strs, collect_pat_ints,
    domain_is_complete, eval_expr, matches_pat, satisfies_type, EvalCtx, Val,
};
use crate::sema::types::Ty;
use crate::syntax::ast::*;

#[derive(Clone, Debug, Serialize)]
pub struct DecisionVector {
    pub row_index: usize,
    pub row_line: usize,
    pub args: Vec<(String, Val)>,
    pub expected: Val,
}

#[derive(Clone, Debug, Serialize)]
pub struct VerifiedDecision {
    pub name: String,
    pub doc: Option<String>,
    pub req_id: Option<String>,
    pub params: Vec<(String, Ty)>,
    pub ret_ty: Ty,
    pub row_count: usize,
    pub combinations_proved: usize,
    /// Every input was evaluated, or all patterns and outputs are constant on
    /// every partition. Conformance vectors are a separate, bounded sample.
    pub exhaustive: bool,
    pub inputs_enumerated: bool,
    pub policy: &'static str,
    pub vectors: Vec<DecisionVector>,
    #[serde(skip)]
    pub decl: Box<DecisionDecl>,
}

impl VerifiedDecision {
    pub fn verdict(&self) -> String {
        if !self.exhaustive {
            return format!(
                "{} rows checked on {} sampled inputs ({} policy); {} test vectors",
                self.row_count,
                self.combinations_proved,
                self.policy,
                self.vectors.len()
            );
        }
        let shape = if self.policy == "disjoint" {
            "complete and disjoint"
        } else {
            "complete (first match wins)"
        };
        format!(
            "{shape}: {} rows cover all {} input partitions; {} test vectors",
            self.row_count,
            self.combinations_proved,
            self.vectors.len()
        )
    }
}

pub fn verify_decision(
    req_id: Option<String>,
    dec: &DecisionDecl,
    model: &SemanticModel,
    diags: &mut Vec<Diagnostic>,
) -> Option<VerifiedDecision> {
    if dec.rows.is_empty() {
        return None;
    }

    let mut params = Vec::new();
    for p in &dec.params {
        let ty = model.resolve_type_expr_pure(&p.ty)?;
        params.push((p.name.name.clone(), ty));
    }
    let ret_ty = model.resolve_type_expr_pure(&dec.ret_ty)?;

    // Collect per-column thresholds so piecewise intervals are partitioned exactly.
    let mut col_domains: Vec<Vec<Val>> = Vec::with_capacity(params.len());
    let constant_outputs = dec
        .rows
        .iter()
        .all(|r| matches!(r.output, Expr::Int(..) | Expr::Bool(..) | Expr::Str(_)));
    let mut inputs_enumerated = true;
    let mut exact_partitions = true;
    for (col_idx, (_, pty)) in params.iter().enumerate() {
        let mut ints = BTreeSet::new();
        let mut strs = BTreeSet::new();
        for row in &dec.rows {
            if let Some(pat) = row.pats.get(col_idx) {
                collect_pat_ints(pat, &mut ints);
                collect_pat_strs(pat, &mut strs);
            }
            collect_expr_ints(&row.output, &mut ints);
            collect_expr_strs(&row.output, &mut strs);
        }
        // A computed output can vary inside a pattern interval. Prefer full
        // enumeration on small bounded domains in that case.
        let domain = if constant_outputs && exact_pattern_domain(pty) {
            Ok(None)
        } else {
            crate::sema::eval::bounded_integers(pty, &EvalCtx::new(model))
        };
        let mut vals = match domain.and_then(|values| match values {
            Some(values) => Ok(values),
            None => checked_type_domain(pty, model, &ints),
        }) {
            Ok(vals) => vals,
            Err(e) => {
                diags.push(Diagnostic::error("E0514", e.message, e.span));
                return None;
            }
        };
        if matches!(pty.base(), Ty::Str) {
            // Include the complement even if rows mention all the usual samples.
            let mut other = String::new();
            while strs.contains(&other) {
                other.push('_');
            }
            strs.insert(other);
            for s in strs {
                let cand = Val::Str(s);
                match satisfies_type(&cand, pty, model) {
                    Ok(true) if !vals.contains(&cand) => vals.push(cand),
                    Ok(_) => {}
                    Err(e) => {
                        diags.push(Diagnostic::error("E0514", e.message, e.span));
                        return None;
                    }
                }
            }
        }
        let full = domain_is_complete(pty, &vals, model);
        inputs_enumerated &= full;
        exact_partitions &= full || exact_pattern_domain(pty);
        if vals.is_empty() {
            diags.push(Diagnostic::error(
                "E0505",
                format!(
                    "parameter `{}` of decision `{}` has an empty domain",
                    params[col_idx].0, dec.name.name
                ),
                dec.params[col_idx].span,
            ));
            return None;
        }
        col_domains.push(vals);
    }

    const MAX_TUPLES: usize = 100_000;
    let product = col_domains
        .iter()
        .fold(1usize, |n, values| n.saturating_mul(values.len()));
    if product > MAX_TUPLES || col_domains.len() > 64 {
        diags.push(
            Diagnostic::error(
                "E0508",
                format!("decision '{}' exceeds the verification budget", dec.name.name),
                dec.name.span,
            )
            .note(format!(
                "{} columns, {product} combinations. Limits are 64 columns and {MAX_TUPLES} combinations",
                col_domains.len()
            ))
            .help("narrow the input domains or split the table into smaller decisions")
        );
        return None;
    }

    let mut state = ProverState {
        dec,
        params: &params,
        ret_ty: &ret_ty,
        model,
        col_domains: &col_domains,
        current: Vec::with_capacity(params.len()),
        combinations: 0,
        uncovered_witness: None,
        conflict_witness: None,
        refinement_error: None,
        eval_error: None,
        row_hits: vec![Vec::new(); dec.rows.len()],
    };

    state.explore(0);

    let mut ok = true;

    if let Some((msg, span, witness)) = state.eval_error {
        diags.push(Diagnostic::error("E0514", msg, span).note(format!("witness: ({witness})")));
        ok = false;
    }

    if let Some(witness) = state.uncovered_witness {
        diags.push(
            Diagnostic::error(
                "E0510",
                format!("decision table `{}` is non-exhaustive", dec.name.name),
                dec.name.span,
            )
            .label("missing case(s)")
            .note(format!("uncovered input: ({witness})"))
            .help("add a row covering this case (or a final `| _ | ... |` fallback row)"),
        );
        ok = false;
    }

    if let Some((r1, out1, r2, out2, witness)) = state.conflict_witness {
        diags.push(
            Diagnostic::error(
                "E0511",
                format!(
                    "conflicting rows in decision table `{}`",
                    dec.name.name
                ),
                dec.rows[r2].span,
            )
            .label(format!("also matches and produces `{}`", out2.display()))
            .secondary(
                dec.rows[r1].span,
                format!("first matched here (produces `{}`)", out1.display()),
            )
            .note(format!("ambiguous witness: ({witness})"))
            .help("make row patterns disjoint, or declare `policy first_match` if top-to-bottom priority is intended"),
        );
        ok = false;
    }

    if let Some((row_idx, out_val, witness)) = state.refinement_error {
        diags.push(
            Diagnostic::error(
                "E0513",
                format!(
                    "decision `{}` output `{}` violates return refinement type `{}`",
                    dec.name.name,
                    out_val.display(),
                    ret_ty.display()
                ),
                dec.rows[row_idx].output.span(),
            )
            .note(format!("witness: ({witness})")),
        );
        ok = false;
    }

    for (idx, hits) in state.row_hits.iter().enumerate() {
        if hits.is_empty() && ok {
            diags.push(
                Diagnostic::error(
                    "E0512",
                    format!(
                        "row {} in decision `{}` is unreachable (completely shadowed or matches no valid inputs)",
                        idx + 1,
                        dec.name.name
                    ),
                    dec.rows[idx].span,
                )
                .label("dead row")
                .help("remove this row or tighten earlier wildcard patterns"),
            );
            ok = false;
        }
    }

    if !ok {
        return None;
    }

    let combinations_proved = state.combinations;
    // Only materialize the selected inputs. Keeping tuple indices during
    // verification avoids cloning every argument of up to 100,000 vectors.
    const PER_ROW: usize = 16;
    let mut vectors = Vec::new();
    for (row_index, hits) in state.row_hits.into_iter().enumerate() {
        let n = hits.len();
        for i in 0..n.min(PER_ROW) {
            let mut index = hits[if n <= PER_ROW {
                i
            } else {
                i * (n - 1) / (PER_ROW - 1)
            }];
            // explore() increments the last column fastest.
            let mut args: Vec<_> = params
                .iter()
                .zip(&col_domains)
                .rev()
                .map(|((name, _), domain)| {
                    let value = domain[index % domain.len()].clone();
                    index /= domain.len();
                    (name.clone(), value)
                })
                .collect();
            args.reverse();
            let row = &dec.rows[row_index];
            let ctx = EvalCtx::with_vars(model, args.iter().cloned().collect());
            let expected = eval_expr(&row.output, &ctx)
                .map_err(|e| {
                    diags.push(Diagnostic::error("E0514", e.message, e.span));
                })
                .ok()?;
            vectors.push(DecisionVector {
                row_index,
                row_line: row.line,
                args,
                expected,
            });
        }
    }

    Some(VerifiedDecision {
        name: dec.name.name.clone(),
        doc: dec.doc.as_ref().map(|d| d.value.clone()),
        req_id,
        params,
        ret_ty,
        row_count: dec.rows.len(),
        combinations_proved,
        inputs_enumerated,
        exhaustive: inputs_enumerated || (exact_partitions && constant_outputs),
        policy: match dec.policy {
            DecisionPolicy::Disjoint => "disjoint",
            DecisionPolicy::FirstMatch => "first_match",
        },
        vectors,
        decl: Box::new(dec.clone()),
    })
}

// Integer comparisons against literals change truth value only at the
// collected cut points. Arbitrary predicates (e.g. x % 7 == 3) do not.
fn exact_pattern_domain(ty: &Ty) -> bool {
    fn interval(expr: &Expr, binder: &str) -> bool {
        match expr {
            Expr::Binary {
                op: BinOp::And | BinOp::Or,
                lhs,
                rhs,
                ..
            } => interval(lhs, binder) && interval(rhs, binder),
            Expr::Binary {
                op: BinOp::Eq | BinOp::Ne | BinOp::Ge | BinOp::Gt | BinOp::Le | BinOp::Lt,
                lhs,
                rhs,
                ..
            } => {
                matches!(lhs.as_ref(),Expr::Var(id) if id.name == binder || id.name == "self")
                    && matches!(rhs.as_ref(), Expr::Int(..))
            }
            _ => false,
        }
    }
    match ty {
        Ty::Str | Ty::Int => true,
        Ty::Refined {
            base, binder, pred, ..
        } if matches!(base.base(), Ty::Int) => exact_pattern_domain(base) && interval(pred, binder),
        _ => false,
    }
}

fn collect_pat_strs(pat: &DecisionPat, out: &mut BTreeSet<String>) {
    match pat {
        DecisionPat::Str(s) => {
            out.insert(s.value.clone());
        }
        DecisionPat::Some(inner, _) => collect_pat_strs(inner, out),
        DecisionPat::Or(alts, _) => {
            for a in alts {
                collect_pat_strs(a, out);
            }
        }
        _ => {}
    }
}

struct ProverState<'a> {
    dec: &'a DecisionDecl,
    params: &'a [(String, Ty)],
    ret_ty: &'a Ty,
    model: &'a SemanticModel,
    col_domains: &'a [Vec<Val>],
    current: Vec<Val>,
    combinations: usize,
    uncovered_witness: Option<String>,
    conflict_witness: Option<(usize, Val, usize, Val, String)>,
    refinement_error: Option<(usize, Val, String)>,
    eval_error: Option<(String, crate::diag::Span, String)>,
    row_hits: Vec<Vec<usize>>,
}

impl<'a> ProverState<'a> {
    fn format_witness(&self) -> String {
        self.params
            .iter()
            .zip(&self.current)
            .map(|((name, _), val)| format!("{name}: {}", val.display()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn explore(&mut self, col: usize) {
        if col == self.col_domains.len() {
            self.combinations += 1;
            self.check_tuple();
            return;
        }
        for v in &self.col_domains[col] {
            self.current.push(v.clone());
            self.explore(col + 1);
            self.current.pop();
        }
    }

    fn check_tuple(&mut self) {
        let mut vars = BTreeMap::new();
        for ((pname, _), val) in self.params.iter().zip(&self.current) {
            vars.insert(pname.clone(), val.clone());
        }
        let ctx = EvalCtx::with_vars(self.model, vars);

        let mut first_match: Option<(usize, Val)> = None;

        for (r_idx, row) in self.dec.rows.iter().enumerate() {
            let matched = row
                .pats
                .iter()
                .zip(&self.current)
                .all(|(pat, val)| matches_pat(val, pat));
            if !matched {
                continue;
            }
            let out_val = match eval_expr(&row.output, &ctx) {
                Ok(v) => v,
                Err(e) => {
                    if self.eval_error.is_none() {
                        self.eval_error = Some((e.message, e.span, self.format_witness()));
                    }
                    return;
                }
            };

            match satisfies_type(&out_val, self.ret_ty, self.model) {
                Ok(false) if self.refinement_error.is_none() => {
                    self.refinement_error = Some((r_idx, out_val.clone(), self.format_witness()));
                }
                Err(e) if self.eval_error.is_none() => {
                    self.eval_error = Some((e.message, e.span, self.format_witness()));
                }
                _ => {}
            }

            if let Some((prev_idx, ref prev_out)) = first_match {
                if self.dec.policy == DecisionPolicy::Disjoint
                    && self.conflict_witness.is_none()
                    && prev_out != &out_val
                {
                    self.conflict_witness = Some((
                        prev_idx,
                        prev_out.clone(),
                        r_idx,
                        out_val,
                        self.format_witness(),
                    ));
                }
            } else {
                self.row_hits[r_idx].push(self.combinations - 1);
                first_match = Some((r_idx, out_val));
                if self.dec.policy == DecisionPolicy::FirstMatch {
                    break;
                }
            }
        }

        if first_match.is_none() && self.uncovered_witness.is_none() {
            self.uncovered_witness = Some(self.format_witness());
        }
    }
}

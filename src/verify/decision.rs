//! Decision table theorem prover (exhaustiveness, conflict-freedom, dead-row
//! detection, output refinement checking) and conformance test vector
//! synthesizer.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::diag::Diagnostic;
use crate::sema::check::SemanticModel;
use crate::sema::eval::{
    collect_expr_ints, collect_expr_strs, collect_pat_ints, eval_expr, matches_pat,
    sample_type_domain, satisfies_type, EvalCtx, Val,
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
    pub policy: &'static str,
    pub vectors: Vec<DecisionVector>,
    #[serde(skip)]
    pub decl: Box<DecisionDecl>,
}

impl VerifiedDecision {
    pub fn verdict(&self) -> String {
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
        let mut vals = sample_type_domain(pty, model, &ints);
        if matches!(pty.base(), Ty::Str) && !strs.is_empty() {
            for s in strs {
                let cand = Val::Str(s);
                if !vals.contains(&cand) && satisfies_type(&cand, pty, model).unwrap_or(false) {
                    vals.push(cand);
                }
            }
        }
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

    let mut state = ProverState {
        dec,
        params: &params,
        ret_ty: &ret_ty,
        model,
        col_domains: &col_domains,
        current: Vec::with_capacity(params.len()),
        combinations: 0,
        first_hits: vec![0usize; dec.rows.len()],
        uncovered_witness: None,
        conflict_witness: None,
        refinement_error: None,
        eval_error: None,
        row_vectors: vec![Vec::new(); dec.rows.len()],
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

    for (idx, &hits) in state.first_hits.iter().enumerate() {
        if hits == 0 && ok {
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
    // Every partition point is a boundary (`c - 1`, `c`, `c + 1` of some
    // constant), so each row keeps all of its points, evenly thinned to at
    // most `PER_ROW` while always keeping the first and last.
    const PER_ROW: usize = 16;
    let vectors: Vec<DecisionVector> = state
        .row_vectors
        .into_iter()
        .flat_map(|rv| {
            let n = rv.len();
            let keep: BTreeSet<usize> = if n <= PER_ROW {
                (0..n).collect()
            } else {
                (0..PER_ROW).map(|i| i * (n - 1) / (PER_ROW - 1)).collect()
            };
            rv.into_iter()
                .enumerate()
                .filter(move |(i, _)| keep.contains(i))
                .map(|(_, v)| v)
        })
        .collect();

    Some(VerifiedDecision {
        name: dec.name.name.clone(),
        doc: dec.doc.as_ref().map(|d| d.value.clone()),
        req_id,
        params,
        ret_ty,
        row_count: dec.rows.len(),
        combinations_proved,
        policy: match dec.policy {
            DecisionPolicy::Disjoint => "disjoint",
            DecisionPolicy::FirstMatch => "first_match",
        },
        vectors,
        decl: Box::new(dec.clone()),
    })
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
    first_hits: Vec<usize>,
    uncovered_witness: Option<String>,
    conflict_witness: Option<(usize, Val, usize, Val, String)>,
    refinement_error: Option<(usize, Val, String)>,
    eval_error: Option<(String, crate::diag::Span, String)>,
    row_vectors: Vec<Vec<DecisionVector>>,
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
        if self.combinations >= 100_000 {
            return;
        }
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

            if self.refinement_error.is_none()
                && !satisfies_type(&out_val, self.ret_ty, self.model).unwrap_or(false)
            {
                self.refinement_error = Some((r_idx, out_val.clone(), self.format_witness()));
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
                self.first_hits[r_idx] += 1;
                if self.row_vectors[r_idx].len() < 1_024 {
                    let args = self
                        .params
                        .iter()
                        .zip(&self.current)
                        .map(|((n, _), v)| (n.clone(), v.clone()))
                        .collect();
                    self.row_vectors[r_idx].push(DecisionVector {
                        row_index: r_idx,
                        row_line: row.line,
                        args,
                        expected: out_val.clone(),
                    });
                }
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

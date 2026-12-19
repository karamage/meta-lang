//! The `evidence` object of `meta verify --format json`, and the follow-up
//! lines the agent format prints for every result that is not definitive.

use serde_json::{json, Value};

use crate::diag::{Diagnostic, Source};
use crate::ir::Gate;
use crate::verify::evidence::{condition_results, ConditionResult, EVIDENCE_VERSION};
use crate::verify::VerifyOverrides;

/// What one `meta verify` run read and was told, for the evidence record.
pub struct VerifyRun<'a> {
    /// Digest of the spec and every file it includes, as read for this run.
    pub digest: &'a str,
    /// Included files, as their digest keys.
    pub includes: Vec<String>,
    pub overrides: &'a VerifyOverrides,
    /// Non-error diagnostics of the run.
    pub warnings: &'a [Diagnostic],
    pub src: &'a Source,
}

fn target_of<'r>(results: &'r [ConditionResult], d: &Diagnostic) -> Option<&'r ConditionResult> {
    results.iter().find(|r| {
        r.span.end > r.span.start && r.span.start <= d.span.start && d.span.end <= r.span.end
    })
}

pub fn evidence_json(gate: &Gate, spec_rel: &str, run: &VerifyRun<'_>) -> Value {
    let results = condition_results(&gate.proof);
    let warnings: Vec<Value> = run
        .warnings
        .iter()
        .map(|d| {
            let (line, column) = run.src.line_col(d.span.start);
            json!({
                "code": d.code,
                "target": target_of(&results, d).map(|r| r.id.clone()),
                "path": spec_rel,
                "line": line,
                "column": column,
                "message": d.message,
            })
        })
        .collect();
    let o = run.overrides;
    json!({
        "version": EVIDENCE_VERSION,
        "meta_version": env!("CARGO_PKG_VERSION"),
        "input": {
            "spec": spec_rel,
            "digest": run.digest,
            "includes": run.includes,
        },
        "settings": {
            "depth": o.depth,
            "max_states": o.max_states,
            "threads": o.threads,
            "crashes": o.crashes,
        },
        "type_checked": {
            "types": gate.proof.types_checked,
            "functions": gate.proof.functions_checked,
        },
        "results": results,
        "warnings": warnings,
    })
}

/// `  - kind name: status (reasons) [codes]` for every result a reader must
/// not mistake for a proof, then every warning of the run.
pub fn agent_followups(gate: &Gate, run: &VerifyRun<'_>) -> String {
    let results = condition_results(&gate.proof);
    let mut out = String::new();
    let open: Vec<&ConditionResult> = results.iter().filter(|r| !r.is_definitive()).collect();
    if !open.is_empty() {
        out.push_str("NOT PROVED OUTRIGHT:\n");
        for r in open {
            let mut line = format!("- {}: {}", r.id, r.status);
            if !r.reasons.is_empty() {
                line.push_str(&format!(" ({})", r.reasons.join(", ")));
            }
            if !r.diagnostics.is_empty() {
                line.push_str(&format!(" [{}]", r.diagnostics.join(", ")));
            }
            if let Some(d) = &r.detail {
                line.push_str(&format!(" — {d}"));
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    if !run.warnings.is_empty() {
        out.push_str("WARNINGS:\n");
        for d in run.warnings {
            out.push_str(&format!(
                "- {} {}: {}\n",
                d.code,
                run.src.location(d.span),
                d.message
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::compile::{compile_with_overrides, compile_with_trace};

    fn example(rel: &str) -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("examples")
                .join(rel),
        )
        .expect("example")
    }

    fn evidence(src: &str, ov: VerifyOverrides) -> (Value, String) {
        let source = Source::new("spec.meta", src);
        let compiled = compile_with_overrides(&source, None, &ov);
        assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
        let gate = compiled.gate.expect("gate");
        let run = VerifyRun {
            digest: "sha256:test",
            includes: Vec::new(),
            overrides: &ov,
            warnings: &compiled.diagnostics,
            src: &source,
        };
        (
            evidence_json(&gate, "spec.meta", &run),
            agent_followups(&gate, &run),
        )
    }

    fn result<'v>(ev: &'v Value, id: &str) -> &'v Value {
        ev["results"]
            .as_array()
            .expect("results")
            .iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no result {id} in {ev:#}"))
    }

    #[test]
    fn an_unreached_goal_keeps_its_name_and_reason() {
        let src = example("concurrency/retries.meta");
        let (ev, agent) = evidence(
            &src,
            VerifyOverrides {
                depth: Some(3),
                ..Default::default()
            },
        );
        let goal = result(&ev, "JOB-001/Worker/reachable/RetriedTwice");
        assert_eq!(goal["status"], "not_found_within_bounds");
        assert_eq!(goal["reasons"], json!(["depth"]));
        assert_eq!(goal["diagnostics"], json!(["W0541"]));
        assert_eq!(goal["limits"]["depth"], 3);
        assert_eq!(ev["settings"]["depth"], 3);
        assert_eq!(
            ev["warnings"][0]["target"],
            "JOB-001/Worker/reachable/RetriedTwice"
        );
        assert!(
            agent.contains(
                "JOB-001/Worker/reachable/RetriedTwice: not_found_within_bounds (depth) [W0541]"
            ),
            "{agent}"
        );

        // In full, the goal is reached in 4 steps and nothing is left open.
        let (ev, agent) = evidence(&src, VerifyOverrides::default());
        let goal = result(&ev, "JOB-001/Worker/reachable/RetriedTwice");
        assert_eq!(goal["status"], "reached");
        assert_eq!(goal["steps"], 4);
        assert_eq!(goal["limits"]["states"], 10);
        assert_eq!(goal["limits"]["transitions"], 10);
        assert!(agent.is_empty(), "{agent}");
    }

    #[test]
    fn effective_fairness_is_per_property() {
        let (ev, _) = evidence(
            &example("distributed/cache_recovery.meta"),
            VerifyOverrides::default(),
        );
        let catches = result(&ev, "REC-001/ReplicatedCache/property/CacheCatchesUp");
        assert_eq!(catches["assumptions"]["faults"], json!(["commit"]));
        assert_eq!(catches["assumptions"]["fair"], json!(["recover"]));
        assert_eq!(
            catches["assumptions"]["overrides"],
            json!(["commit: fair -> fault"])
        );
        let sync = result(&ev, "REC-001/ReplicatedCache/property/AlwaysSyncable");
        assert_eq!(sync["assumptions"]["fair"], json!(["commit", "recover"]));
        assert!(sync["assumptions"].get("faults").is_none());
        assert_eq!(sync["assumptions"]["threads"], 2);
    }

    #[test]
    fn sampling_partition_and_unrun_conformance_are_told_apart() {
        let (ev, _) = evidence(&example("escrow/escrow.meta"), VerifyOverrides::default());
        let law = result(&ev, "FEE-001/law/FeeNeverExceedsAmount");
        assert_eq!(
            (&law["status"], &law["method"], &law["instances"]),
            (&json!("holds_on_sample"), &json!("sample"), &json!(24))
        );
        let fee = result(&ev, "FEE-001/decision/fee");
        assert_eq!(
            (&fee["status"], &fee["method"], &fee["instances"]),
            (&json!("proved"), &json!("partition"), &json!(24))
        );
        let traces = result(&ev, "ESC-001/Escrow/conformance/traces");
        assert_eq!(traces["status"], "generated_not_run");
        assert_eq!(traces["instances"], 34);
        let vectors = result(&ev, "FEE-001/conformance/fee/vectors");
        assert_eq!(vectors["instances"], 24);
    }

    #[test]
    fn quantitative_bounds_are_recorded() {
        let (ev, _) = evidence(
            &example("performance/payment_sla.meta"),
            VerifyOverrides::default(),
        );
        let first = result(&ev, "SLA-001/PaymentRetry/expect/1");
        assert_eq!(first["status"], "proved");
        assert_eq!(first["method"], "passage_solve");
        assert_eq!(first["detail"], "prob(status == Succeeded) >= 99%");
        let p95 = result(&ev, "SLA-001/PaymentRetry/expect/4");
        assert_eq!(p95["method"], "cost_distribution");
    }

    #[test]
    fn results_are_deterministic_and_ids_unique() {
        let src = example("distributed/cache_recovery.meta");
        let (a, _) = evidence(&src, VerifyOverrides::default());
        let (b, _) = evidence(&src, VerifyOverrides::default());
        assert_eq!(a, b);
        let ids: Vec<&str> = a["results"]
            .as_array()
            .expect("results")
            .iter()
            .map(|r| r["id"].as_str().expect("id"))
            .collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(ids.len(), unique.len(), "{ids:?}");
    }

    #[test]
    fn editing_only_an_include_changes_the_digest() {
        let dir = tempfile::tempdir().expect("tempdir");
        let main = "include \"shared.meta\"\nspec s {\n  law L { forall x in Small: x >= 0 }\n}\n";
        let digest = |shared: &str| {
            std::fs::write(dir.path().join("shared.meta"), shared).expect("write");
            let src = Source::new("spec.meta", main);
            let res = compile_with_trace(&src, Some(dir.path()), &VerifyOverrides::default(), None);
            assert!(!res.compiled.has_errors(), "{:?}", res.compiled.diagnostics);
            crate::verify::compute_spec_digest("spec.meta", main, &res.included_files)
        };
        let a = digest("type Small = Int where self in 0..=3\n");
        let b = digest("type Small = Int where self in 0..=4\n");
        assert_ne!(a, b);
    }
}

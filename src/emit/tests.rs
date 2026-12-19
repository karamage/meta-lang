//! Exporter coverage: every condition is translated, skipped with a reason,
//! or declared out of scope, and the output agrees with the list.

use std::path::Path;

use super::coverage::{Coverage, Status};
use super::{emit_with_coverage, Emit};
use crate::compile::compile_with_dir;
use crate::diag::Source;

fn export(src: &str, what: Emit) -> (String, Coverage) {
    let compiled = compile_with_dir(&Source::new("spec.meta", src), None);
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let gate = compiled.gate.expect("gate");
    let out = emit_with_coverage(&gate, "spec.meta", what);
    (out.text, out.coverage.expect("coverage"))
}

fn example(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(rel);
    std::fs::read_to_string(path).expect("example")
}

/// Real `(check-sat)` commands, not the header comment that mentions them.
fn checks(smt: &str) -> usize {
    smt.lines().filter(|l| l.starts_with("(check-sat)")).count()
}

fn names(cov: &Coverage, kind: &str, status: Status) -> Vec<String> {
    cov.items
        .iter()
        .filter(|i| i.kind == kind && i.status == status)
        .map(|i| i.name.clone())
        .collect()
}

const PICK: &str = r#"
spec pick {
  machine Draw {
    state { n: Int where self in 0..=2 }
    init { n: 0 }
    terminal { n > 0 }
    invariant Nonnegative { n >= 0 }
    action draw() {
      require n == 0
      step {
        choose v in 1..=2
        n = v
      }
    }
  }
}
"#;

#[test]
fn choose_is_never_exported_as_a_free_variable() {
    let (tla, cov) = export(PICK, Emit::Tla);
    assert!(!tla.contains("n' = v"), "{tla}");
    assert!(!tla.contains("Spec =="), "{tla}");
    assert!(tla.contains("`choose v`"), "{tla}");
    assert!(!cov.complete);
    assert_eq!(names(&cov, "machine", Status::Skipped), ["Draw"]);
    assert_eq!(names(&cov, "invariant", Status::Skipped), ["Nonnegative"]);

    let (smt, cov) = export(PICK, Emit::Smt2);
    assert!(!smt.contains("Int v)"), "{smt}");
    assert_eq!(checks(&smt), 0, "{smt}");
    assert_eq!(names(&cov, "preservation", Status::Skipped), ["draw"]);
    assert!(!cov.complete);
}

#[test]
fn tlc_comment_lists_exactly_the_translated_conditions() {
    let (tla, cov) = export(&example("distributed/ticket_loophole.meta"), Emit::Tla);
    let header = tla
        .lines()
        .find(|l| l.starts_with("\\* TLC:"))
        .expect("TLC comment");
    let listed: Vec<&str> = header
        .split_whitespace()
        .skip_while(|w| *w != "INVARIANTS")
        .filter(|w| !matches!(*w, "INVARIANTS" | "PROPERTIES" | "TypeOK"))
        .collect();
    let mut emitted: Vec<String> = ["invariant", "property", "transition"]
        .iter()
        .flat_map(|k| names(&cov, k, Status::Emitted))
        .collect();
    emitted.sort();
    let mut listed: Vec<String> = listed.into_iter().map(str::to_string).collect();
    listed.sort();
    assert_eq!(listed, emitted, "{header}");
    assert_eq!(
        names(&cov, "property", Status::Skipped),
        ["RefundOnlyAfterBooking", "FlexCanRefund"]
    );
    for gone in ["RefundOnlyAfterBooking", "FlexCanRefund"] {
        assert!(!header.contains(gone), "{header}");
    }
}

#[test]
fn smt_without_obligations_says_why() {
    let (smt, cov) = export(&example("distributed/cache_recovery.meta"), Emit::Smt2);
    assert_eq!(checks(&smt), 0);
    let skipped: Vec<_> = cov
        .items
        .iter()
        .filter(|i| i.status == Status::Skipped)
        .collect();
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    assert!(skipped.iter().all(|i| i.reason.is_some()));
    assert!(!cov.complete);
}

#[test]
fn escrow_smt_counts_definitions_and_obligations_apart() {
    let (smt, cov) = export(&example("escrow/escrow.meta"), Emit::Smt2);
    assert_eq!(names(&cov, "law", Status::Emitted).len(), 1);
    assert_eq!(names(&cov, "preservation", Status::Emitted).len(), 4);
    assert_eq!(names(&cov, "decision", Status::Emitted), ["fee"]);
    assert!(cov.items.iter().any(|i| i.name == "fee" && !i.required));
    let obligations = cov
        .items
        .iter()
        .filter(|i| i.artifact == Some("obligation"))
        .count();
    assert_eq!(checks(&smt), obligations);
    assert!(cov.complete, "{:?}", cov.missing().collect::<Vec<_>>());
    assert_eq!(names(&cov, "property", Status::OutOfScope), ["Settles"]);
}

#[test]
fn nothing_to_translate_is_not_complete() {
    let src = "spec empty {\n  req R \"r\" {\n    run \"true\"\n  }\n}\n";
    for what in [Emit::Tla, Emit::Smt2] {
        let (_, cov) = export(src, what);
        assert_eq!(cov.required, 0);
        assert!(!cov.complete);
    }
}

#[test]
fn division_by_a_possible_zero_is_not_encoded() {
    let src = r#"
spec div {
  law Halves { forall a in 0..=4, b in 0..=2: b == 0 or a / b <= a }
  law Fixed { forall a in 0..=4: a / 2 <= a }
}
"#;
    let (smt, cov) = export(src, Emit::Smt2);
    assert_eq!(names(&cov, "law", Status::Skipped), ["Halves"]);
    assert_eq!(names(&cov, "law", Status::Emitted), ["Fixed"]);
    assert!(smt.contains("may be zero"), "{smt}");
}

#[test]
fn markov_expectations_are_listed_out_of_scope() {
    let (_, cov) = export(&example("performance/payment_sla.meta"), Emit::Tla);
    assert_eq!(names(&cov, "expect", Status::OutOfScope).len(), 6);
    assert!(cov.complete, "{:?}", cov.missing().collect::<Vec<_>>());
}

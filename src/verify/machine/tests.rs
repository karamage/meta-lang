//! Cross-engine parity and edge-case tests for `verify`, `sim`, and `trace`.

use crate::sema::analyze;
use crate::syntax::parse;
use crate::verify::machine::sim::{run_guided_trace, simulate_machine, SimOptions};
use crate::verify::{verify_model, ProofCertificate};

fn analyze_src(src: &str) -> crate::sema::SemanticModel {
    let parsed = parse(src);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.file, None);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    analyzed.model
}

fn verify_src(src: &str) -> (ProofCertificate, Vec<crate::diag::Diagnostic>) {
    let model = analyze_src(src);
    let v = verify_model(&model, true);
    (v.proof, v.diagnostics)
}

#[test]
fn p0_case_a_init_invariant_violation_consistent_across_engines() {
    let src = r#"
spec tiny {
  machine Counter {
    state { n: Int }
    init { n: 0 }
    invariant Defined { n > 0 }
    action advance() {
      require n == 0
      step { n = 1 }
    }
  }
}
"#;
    let model = analyze_src(src);
    let mac = &model.machines[0].1;

    // verify -> E0531
    let (_, diags) = verify_src(src);
    assert!(diags.iter().any(|d| d.code == "E0531"), "{diags:?}");

    // sim -> E0531 at step 0, not eval_error
    let sim = simulate_machine(
        mac,
        &model,
        &SimOptions {
            runs: 1,
            steps: 1,
            seed: 7,
            ..Default::default()
        },
    )
    .unwrap();
    let v = sim.violation.expect("sim should catch init violation");
    assert_eq!(v.code, "E0531");
    assert_eq!(v.step, 0);
    assert!(!v.eval_error);

    // trace (both with step and empty steps) -> E0531 at step 0
    for steps in [vec!["advance".to_string()], Vec::new()] {
        let tr = run_guided_trace(mac, &model, &steps, 0).unwrap();
        let v = tr.violation.expect("trace should catch init violation");
        assert_eq!(v.code, "E0531");
        assert_eq!(v.step, 0);
        assert!(!v.eval_error);
        assert!(!tr.completed);
    }
}

#[test]
fn p0_case_b_eval_error_in_invariant_never_silently_passes() {
    let src = r#"
spec tiny {
  machine Counter {
    state { n: Int }
    init { n: 0 }
    invariant SafeDiv { 10 / (1 - n) >= 0 }
    action advance() {
      require n == 0
      step { n = 1 }
    }
  }
}
"#;
    let model = analyze_src(src);
    let mac = &model.machines[0].1;

    // verify -> E0534
    let (_, diags) = verify_src(src);
    assert!(diags.iter().any(|d| d.code == "E0534"), "{diags:?}");

    // sim -> E0534 eval_error at step 1
    let sim = simulate_machine(
        mac,
        &model,
        &SimOptions {
            runs: 1,
            steps: 1,
            seed: 7,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(sim.has_eval_error(), "expected eval_error in sim: {sim:?}");
    let v = sim.violation.unwrap();
    assert_eq!(v.code, "E0534");
    assert_eq!(v.step, 1);

    // trace -> E0534 eval_error at step 1
    let tr = run_guided_trace(mac, &model, &["advance".into()], 0).unwrap();
    assert!(tr.has_eval_error(), "expected eval_error in trace: {tr:?}");
    let v = tr.violation.unwrap();
    assert_eq!(v.code, "E0534");
    assert_eq!(v.step, 1);
}

#[test]
fn p0_case_c_nine_value_domain_is_fully_enumerated_and_explicit_call_works() {
    let src = r#"
spec inputs {
  machine Sample {
    state { n: Int }
    init { n: 0 }
    terminal { n == 8 }
    action pick(x: Int where self in 1..=9) {
      require x == 8
      step { n = x }
    }
  }
}
"#;
    let model = analyze_src(src);
    let mac = &model.machines[0].1;

    // verify -> clean & exhaustive!
    let (proof, diags) = verify_src(src);
    assert!(diags.is_empty(), "{diags:?}");
    assert!(proof.machines[0].exhaustive);
    assert_eq!(proof.machines[0].reachable_states, 2);

    // sim -> reaches terminal n == 8 cleanly
    let sim = simulate_machine(
        mac,
        &model,
        &SimOptions {
            runs: 1,
            steps: 2,
            seed: 7,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(sim.violation.is_none(), "{sim:?}");
    assert_eq!(sim.terminals_reached, 1);
    assert!(!sim.inputs_sampled);

    // trace -> pick(x: 8) reaches n == 8
    let tr = run_guided_trace(mac, &model, &["pick(x: 8)".into()], 0).unwrap();
    assert!(tr.completed, "{tr:?}");
    assert!(tr.violation.is_none());
    assert!(tr.blocked_at.is_none());
    assert_eq!(tr.steps[0].state, "{ n: 8 }");
}

#[test]
fn p0_explicit_call_works_outside_exploration_sample_and_rejects_out_of_range() {
    let src = r#"
spec wide {
  machine Wide {
    state { n: Int }
    init { n: 0 }
    action pick(x: Int where self in 1..=200) {
      require x == 137
      step { n = x }
    }
  }
}
"#;
    let model = analyze_src(src);
    let mac = &model.machines[0].1;

    // Valid value outside sampled 64 candidates works directly in trace!
    let tr = run_guided_trace(mac, &model, &["pick(x: 137)".into()], 0).unwrap();
    assert!(tr.completed, "{tr:?}");
    assert_eq!(tr.steps[0].state, "{ n: 137 }");

    // Out-of-range value is rejected as an invalid call (eval_error), not silent pass.
    let bad = run_guided_trace(mac, &model, &["pick(x: 999)".into()], 0).unwrap();
    assert!(bad.has_eval_error(), "{bad:?}");
}

#[test]
fn p0_cartesian_boundary_64_complete_vs_65_sampled() {
    let exact_64 = r#"
spec s {
  machine Exact {
    state { sum: Int }
    init { sum: 0 }
    action add(a: Int where self in 1..=8, b: Int where self in 1..=8) {
      require sum == 0
      step { sum = a + b }
    }
  }
}
"#;
    let (proof, diags) = verify_src(exact_64);
    assert!(diags.is_empty(), "{diags:?}");
    assert!(proof.machines[0].exhaustive);

    let over_64 = r#"
spec s {
  machine Over {
    state { sum: Int }
    init { sum: 0 }
    action add(a: Int where self in 1..=13, b: Int where self in 1..=5) {
      require sum == 0
      step { sum = a + b }
    }
  }
}
"#;
    let (proof, diags) = verify_src(over_64);
    assert!(diags.is_empty(), "{diags:?}");
    assert!(
        !proof.machines[0].exhaustive,
        "65 combinations must NOT claim exhaustive: true"
    );
}

#[test]
fn p0_eval_errors_in_ensure_and_transition_and_init_type_violation() {
    let init_bad = r#"
spec s {
  machine M {
    state { n: Int where self >= 1 }
    init { n: 0 }
    action noop() {
      step { n = n }
    }
  }
}
"#;
    let model = analyze_src(init_bad);
    let mac = &model.machines[0].1;
    let (_, diags) = verify_src(init_bad);
    assert!(diags.iter().any(|d| d.code == "E0530"), "{diags:?}");
    let tr = run_guided_trace(mac, &model, &[], 0).unwrap();
    assert_eq!(tr.violation.as_ref().unwrap().code, "E0530");
    assert_eq!(tr.violation.as_ref().unwrap().step, 0);

    let ensure_err = r#"
spec s {
  machine M {
    state { n: Int }
    init { n: 0 }
    action step_one() {
      require n == 0
      step { n = 1 }
      ensure 10 / (1 - n) > 0
    }
  }
}
"#;
    let model = analyze_src(ensure_err);
    let mac = &model.machines[0].1;
    let tr = run_guided_trace(mac, &model, &["step_one()".into()], 0).unwrap();
    assert!(tr.has_eval_error(), "{tr:?}");
    assert_eq!(tr.violation.as_ref().unwrap().code, "E0533");

    let trans_err = r#"
spec s {
  machine M {
    state { n: Int }
    init { n: 0 }
    transition Safe { 10 / (n - old.n - 1) > 0 }
    action step_one() {
      require n == 0
      step { n = 1 }
    }
  }
}
"#;
    let model = analyze_src(trans_err);
    let mac = &model.machines[0].1;
    let tr = run_guided_trace(mac, &model, &["step_one()".into()], 0).unwrap();
    assert!(tr.has_eval_error(), "{tr:?}");
    assert_eq!(tr.violation.as_ref().unwrap().code, "E0538");
}

#[test]
fn p0_stuttering_step_skips_transition_rules() {
    let src = r#"
spec s {
  machine M {
    state { n: Int where self in 0..=1 }
    init { n: 0 }
    transition StrictlyIncreases { n > old.n }
    action noop() {
      step { n = n }
    }
  }
}
"#;
    let (proof, diags) = verify_src(src);
    assert!(diags.is_empty(), "{diags:?}");
    assert_eq!(proof.machines[0].reachable_states, 1);
    let model = analyze_src(src);
    let tr = run_guided_trace(&model.machines[0].1, &model, &["noop()".into()], 0).unwrap();
    assert!(tr.completed, "{tr:?}");
}

#[test]
fn p0_unknown_deadlock_reports_e0539_not_false_deadlock() {
    let src = r#"
spec s {
  machine Huge {
    state { n: Int }
    init { n: 0 }
    terminal { n == 1 }
    action pick(x: Int where self in 1..=10_000) {
      require x * x == 5929 and n == 0
      step { n = 1 }
    }
  }
}
"#;
    let (_, diags) = verify_src(src);
    assert!(
        diags.iter().any(|d| d.code == "E0539"),
        "expected E0539 unknown under sampled inputs, got: {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| d.code == "E0535"),
        "must not falsely report E0535 deadlock: {diags:?}"
    );
}

#[test]
fn p1_typed_val_lossless_roundtrip_all_variants_and_i64_extremes() {
    use crate::sema::Val;
    use crate::verify::TypedVal;
    use std::collections::{BTreeMap, BTreeSet};

    let mut m = BTreeMap::new();
    m.insert(Val::Int(i64::MIN), Val::Str("min".into()));
    m.insert(Val::Int(i64::MAX), Val::Str("max".into()));

    let mut s = BTreeSet::new();
    s.insert(Val::Enum {
        ty: "Job".into(),
        variant: "Done".into(),
    });
    s.insert(Val::Enum {
        ty: "Job".into(),
        variant: "Queued".into(),
    });

    let mut rec = BTreeMap::new();
    rec.insert("none".into(), Val::Option(None));
    rec.insert(
        "some".into(),
        Val::Option(Some(Box::new(Val::List(vec![
            Val::Bool(true),
            Val::Int(-42),
        ])))),
    );
    rec.insert("set".into(), Val::Set(s));
    rec.insert("map".into(), Val::Map(m));
    rec.insert("range".into(), Val::Range { lo: -5, hi: 5 });

    let original = Val::Record(rec);
    let tv = TypedVal::from_val(&original);
    let json = serde_json::to_string(&tv).unwrap();
    let decoded_tv: TypedVal = serde_json::from_str(&json).unwrap();
    let decoded = decoded_tv.to_val().unwrap();
    assert_eq!(original, decoded);
}

#[test]
fn p1_bfs_trace_extraction_and_strict_replay_roundtrip() {
    use crate::verify::{
        compute_spec_digest, parse_trace_record, render_scenario_draft, replay_trace_record,
        verify_model_with_trace, TraceCapture, TraceOutcome, TraceRequest, VerifyOverrides,
    };
    use std::collections::BTreeMap;

    let src = std::fs::read_to_string("examples/concurrency/retries.meta").unwrap();
    let model = analyze_src(&src);
    let digest = compute_spec_digest("retries.meta", &src, &model.included_files);

    // 1. Extract shortest 4-step BFS trace for Worker::RetriedTwice.
    let req = TraceRequest {
        machine: Some("Worker".into()),
        goal: Some("RetriedTwice".into()),
    };
    let (v, cap) = verify_model_with_trace(&model, true, &VerifyOverrides::default(), Some(&req));
    assert!(v.diagnostics.is_empty(), "{:?}", v.diagnostics);
    let TraceCapture::Captured(rec) = cap.expect("captured") else {
        panic!("expected Captured trace");
    };
    let rec = rec.with_spec_digest(digest.clone());
    assert_eq!(rec.steps.len(), 4);
    assert_eq!(rec.options.shortest, Some(true));
    let actions: Vec<&str> = rec.steps.iter().map(|s| s.action.as_str()).collect();
    assert_eq!(actions, vec!["start", "crash", "start", "succeed"]);

    // 2. Round-trip JSON + strict replay succeeds with exit 0.
    let raw = rec.to_json_pretty();
    let parsed_rec = parse_trace_record(&raw).unwrap();
    let (req_id, mac) = &model.machines[0];
    let rep = replay_trace_record(&parsed_rec, mac, req_id.as_deref(), &model, &digest).unwrap();
    assert!(rep.matched, "{rep:?}");
    assert_eq!(rep.exit_code(), 0);
    assert_eq!(
        rep.outcome,
        TraceOutcome::GoalReached {
            goal: "RetriedTwice".into()
        }
    );

    // 3. Emit scenario draft from passing trace.
    let draft = render_scenario_draft(&parsed_rec, "ReachesRetriedTwice").unwrap();
    assert!(draft.contains("call start()"), "{draft}");
    assert!(draft.contains("call crash()"), "{draft}");
    assert!(
        draft.contains("expect attempts == 2 and job == Done"),
        "{draft}"
    );

    // 4. Depth 3 cannot reach RetriedTwice -> Unavailable (not_found_within_bounds).
    let bounded = VerifyOverrides {
        depth: Some(3),
        ..Default::default()
    };
    let (_, cap3) = verify_model_with_trace(&model, true, &bounded, Some(&req));
    match cap3 {
        Some(TraceCapture::Unavailable(why)) => {
            assert!(why.contains("not_found_within_bounds"), "{why}");
        }
        other => panic!("expected Unavailable at depth 3, got {other:?}"),
    }

    // 5. Tampered state, spec digest mismatch, duplicate keys, unknown schema all rejected.
    let bad_digest = compute_spec_digest("retries.meta", &(src.clone() + "\n"), &BTreeMap::new());
    assert!(replay_trace_record(&parsed_rec, mac, req_id.as_deref(), &model, &bad_digest).is_err());
    assert!(parse_trace_record(&raw.replace("meta-trace/v1", "meta-trace/v99")).is_err());
    assert!(parse_trace_record(r#"{"schema":"meta-trace/v1","schema":"meta-trace/v1"}"#).is_err());

    let mut tampered = parsed_rec.clone();
    tampered.steps[0].state.as_mut().unwrap().insert(
        "attempts".into(),
        crate::verify::TypedVal::Int { value: "3".into() },
    );
    let tampered_rep =
        replay_trace_record(&tampered, mac, req_id.as_deref(), &model, &digest).unwrap();
    assert!(!tampered_rep.matched);
    assert_eq!(tampered_rep.exit_code(), 1);
}

#[test]
fn p1_strict_replay_distinguishes_choose_bindings_and_violation_exit_code() {
    use crate::verify::{
        compute_spec_digest, replay_trace_record, verify_model_with_trace, TraceCapture,
        TraceRequest, VerifyOverrides,
    };

    // Two distinct choose values produce the same final state `done = true`.
    let choose_src = r#"
spec ch {
  machine M {
    state { done: Bool }
    init { done: false }
    reachable Done { done }
    action go() {
      require not done
      step {
        choose k in 1..=2
        done = true
      }
    }
  }
}
"#;
    let model = analyze_src(choose_src);
    let digest = compute_spec_digest("ch.meta", choose_src, &model.included_files);
    let req = TraceRequest {
        machine: Some("M".into()),
        goal: Some("Done".into()),
    };
    let (_, cap) = verify_model_with_trace(&model, true, &VerifyOverrides::default(), Some(&req));
    let TraceCapture::Captured(rec) = cap.unwrap() else {
        panic!("expected captured");
    };
    let mut rec = rec.with_spec_digest(digest.clone());
    assert_eq!(rec.steps[0].choices.len(), 1);
    let rep = replay_trace_record(&rec, &model.machines[0].1, None, &model, &digest).unwrap();
    assert!(rep.matched);
    assert_eq!(rep.exit_code(), 0);

    // Changing the recorded choice to an out-of-domain value must fail replay.
    rec.steps[0].choices[0].value = crate::verify::TypedVal::Int { value: "99".into() };
    let bad = replay_trace_record(&rec, &model.machines[0].1, None, &model, &digest).unwrap();
    assert!(!bad.matched);
    assert_eq!(bad.exit_code(), 1);

    // Reproducing a safety violation must return matched=true AND exit_code=1 (never 0!).
    let broken_src = r#"
spec b {
  machine M {
    state { n: Int }
    init { n: 0 }
    invariant Low { n < 2 }
    action inc() {
      require n < 5
      step { n = n + 1 }
    }
  }
}
"#;
    let bmodel = analyze_src(broken_src);
    let bdigest = compute_spec_digest("b.meta", broken_src, &bmodel.included_files);
    let (bv, bcap) = verify_model_with_trace(
        &bmodel,
        true,
        &VerifyOverrides::default(),
        Some(&TraceRequest::default()),
    );
    assert!(bv.diagnostics.iter().any(|d| d.code == "E0534"));
    let TraceCapture::Captured(brec) = bcap.unwrap() else {
        panic!("expected counterexample trace");
    };
    let brec = brec.with_spec_digest(bdigest.clone());
    assert_eq!(brec.steps.len(), 2);
    let brep = replay_trace_record(&brec, &bmodel.machines[0].1, None, &bmodel, &bdigest).unwrap();
    assert!(brep.matched, "violation should faithfully reproduce");
    assert_eq!(brep.exit_code(), 1, "reproduced violation must NOT exit 0");

    // Scenario draft must NOT bake violated state as passing expect!
    let draft = crate::verify::render_scenario_draft(&brec, "Bug").unwrap();
    assert!(!draft.contains("expect n == 2"), "{draft}");
    assert!(
        draft.contains("NOTE: original trace violated [E0534]"),
        "{draft}"
    );
}

#[test]
fn p1_sim_observations_preserve_rng_and_prioritize_violations() {
    let src = std::fs::read_to_string("examples/concurrency/retries.meta").unwrap();
    let model = analyze_src(&src);
    let mac = &model.machines[0].1;

    let base = simulate_machine(
        mac,
        &model,
        &SimOptions {
            runs: 10,
            steps: 8,
            seed: 7,
            ..Default::default()
        },
    )
    .unwrap();
    let obs = simulate_machine(
        mac,
        &model,
        &SimOptions {
            runs: 10,
            steps: 8,
            seed: 7,
            observe: Some("RetriedTwice".into()),
            ..Default::default()
        },
    )
    .unwrap();

    // Adding `--observe` MUST NOT perturb the RNG stream!
    assert_eq!(base.total_steps, obs.total_steps);
    assert_eq!(base.action_hits, obs.action_hits);
    assert_eq!(base.unique_states, obs.unique_states);
    let orep = obs.observation.as_ref().unwrap();
    assert_eq!(orep.runs_executed, 10);
    assert!(orep.observed_runs >= 1);

    // Unknown goal rejected cleanly.
    assert!(simulate_machine(
        mac,
        &model,
        &SimOptions {
            observe: Some("NoSuchGoal".into()),
            ..Default::default()
        }
    )
    .is_err());

    // Violation takes priority when an observation and invariant fail on the same state.
    let both_src = r#"
spec s {
  machine M {
    state { n: Int }
    init { n: 0 }
    invariant Safe { n < 1 }
    reachable One { n == 1 }
    action inc() {
      require n == 0
      step { n = 1 }
    }
  }
}
"#;
    let bmodel = analyze_src(both_src);
    let brep = simulate_machine(
        &bmodel.machines[0].1,
        &bmodel,
        &SimOptions {
            runs: 1,
            steps: 2,
            seed: 1,
            observe: Some("One".into()),
            stop_on_hit: true,
            capture_trace: true,
            req_id: None,
        },
    )
    .unwrap();
    assert!(brep.violation.is_some());
    assert_eq!(brep.violation.as_ref().unwrap().code, "E0534");
}

#[test]
fn p2_named_scenarios_verify_format_and_catch_failures() {
    let escrow_with_scenario = r#"
type Status = Open | Funded | Disputed | Released | Refunded
type Cents = Int where self >= 0 and self <= 10_000

spec escrow {
  machine Escrow {
    state {
      status: Status,
      held: Cents,
    }
    init {
      status: Open,
      held: 0,
    }
    terminal {
      status in [Released, Refunded]
    }
    action deposit(amount: Int where self in [100, 2_500]) {
      require status == Open
      step {
        status = Funded
        held = amount
      }
    }
    action dispute() {
      require status == Funded
      step {
        status = Disputed
      }
    }
    action release() {
      require status == Funded
      step {
        status = Released
        held = 0
      }
    }
    action refund() {
      require status in [Funded, Disputed]
      step {
        status = Refunded
        held = 0
      }
    }
    scenario DisputeFreezesFunds {
      call deposit(amount: 100)
      expect status == Funded and held == 100
      call dispute()
      reject release()
      expect status == Disputed and held == 100
      call refund()
      expect status == Refunded and held == 0
    }
  }
}
"#;
    let (proof, diags) = verify_src(escrow_with_scenario);
    assert!(diags.is_empty(), "{diags:?}");
    assert!(proof.machines[0].exhaustive);
    assert_eq!(
        proof.machines[0].scenarios_passed,
        vec!["DisputeFreezesFunds"]
    );
    assert!(proof.machines[0].verdict().contains("1 scenario passed"));

    // Formatting round-trip is idempotent and re-parses cleanly.
    let fmt1 = crate::fmt::format(escrow_with_scenario).unwrap();
    let fmt2 = crate::fmt::format(&fmt1).unwrap();
    assert_eq!(fmt1, fmt2);
    let (_, fmt_diags) = verify_src(&fmt1);
    assert!(fmt_diags.is_empty(), "{fmt_diags:?}");

    // Wrong expect fails with E0543.
    let bad_expect = escrow_with_scenario.replace("held == 100", "held == 999");
    let (_, bad_diags) = verify_src(&bad_expect);
    assert!(bad_diags.iter().any(|d| d.code == "E0543"), "{bad_diags:?}");

    // Rejecting an enabled action fails with E0543.
    let bad_reject = escrow_with_scenario.replace("call dispute()", "reject dispute()");
    let (_, bad_diags) = verify_src(&bad_reject);
    assert!(bad_diags.iter().any(|d| d.code == "E0543"), "{bad_diags:?}");

    // Rejecting an out-of-range refinement arg is NOT a valid guard rejection -> E0543!
    let bad_type_reject = escrow_with_scenario.replace(
        "call deposit(amount: 100)",
        "reject deposit(amount: 999)\n      call deposit(amount: 100)",
    );
    let (_, bad_diags) = verify_src(&bad_type_reject);
    assert!(bad_diags.iter().any(|d| d.code == "E0543"), "{bad_diags:?}");

    // Static checks: unknown action -> E0526, duplicate scenario name -> E0525.
    let unknown_act = escrow_with_scenario.replace("call dispute()", "call nonexistent()");
    let p = parse(&unknown_act);
    let a = analyze(&p.file, None);
    assert!(
        a.diagnostics.iter().any(|d| d.code == "E0526"),
        "{:?}",
        a.diagnostics
    );

    let dup_sc = escrow_with_scenario.replace(
        "    scenario DisputeFreezesFunds {",
        "    scenario DisputeFreezesFunds {\n      expect held == 0\n    }\n    scenario DisputeFreezesFunds {",
    );
    let p = parse(&dup_sc);
    let a = analyze(&p.file, None);
    assert!(
        a.diagnostics.iter().any(|d| d.code == "E0525"),
        "{:?}",
        a.diagnostics
    );
}

#[test]
fn p0_terminal_and_extend_eval_errors_and_empty_choose() {
    let bad_term = r#"
spec s {
  machine M {
    state { n: Int }
    init { n: 0 }
    terminal { 10 / n == 1 }
    action inc() {
      require n == 0
      step { n = 1 }
    }
  }
}
"#;
    let (_, diags) = verify_src(bad_term);
    assert!(diags.iter().any(|d| d.code == "E0530"), "{diags:?}");
    let model = analyze_src(bad_term);
    let sim = simulate_machine(
        &model.machines[0].1,
        &model,
        &SimOptions {
            runs: 1,
            steps: 1,
            seed: 1,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(sim.has_eval_error(), "{sim:?}");

    // --extend must propagate terminal evaluation errors instead of swallowing them.
    let tr = run_guided_trace(&model.machines[0].1, &model, &[], 1).unwrap();
    assert!(tr.has_eval_error(), "{tr:?}");

    // Empty `choose` disables the action cleanly (no crash or fake successor).
    let empty_choose = r#"
spec s {
  machine M {
    state { n: Int where self in 0..=1 }
    init { n: 0 }
    terminal { n == 0 }
    action blocked_choose() {
      step {
        choose k in []
        n = 1
      }
    }
  }
}
"#;
    let model = analyze_src(empty_choose);
    let tr = run_guided_trace(
        &model.machines[0].1,
        &model,
        &["blocked_choose()".into()],
        0,
    )
    .unwrap();
    assert!(tr.blocked_at.is_some(), "{tr:?}");
}

#[test]
fn p1_zero_step_goal_large_machine_e0538_symmetry_and_include_digest() {
    use crate::verify::{
        compute_spec_digest, replay_trace_record, verify_model_with_trace, TraceCapture,
        TraceOutcome, TraceRequest, VerifyOverrides,
    };

    // 1. Goal satisfied at init (0 steps) + strict replay.
    let zero_src = r#"
spec z {
  machine Z {
    state { n: Int where self in 0..=1 }
    init { n: 0 }
    reachable AtInit { n == 0 }
    action inc() {
      require n == 0
      step { n = 1 }
    }
  }
}
"#;
    let zmodel = analyze_src(zero_src);
    let zdigest = compute_spec_digest("z.meta", zero_src, &zmodel.included_files);
    let req = TraceRequest {
        machine: Some("Z".into()),
        goal: Some("AtInit".into()),
    };
    let (_, cap) = verify_model_with_trace(&zmodel, true, &VerifyOverrides::default(), Some(&req));
    let TraceCapture::Captured(zrec) = cap.unwrap() else {
        panic!("expected 0-step trace");
    };
    let zrec = zrec.with_spec_digest(zdigest.clone());
    assert_eq!(zrec.steps.len(), 0);
    let zrep = replay_trace_record(&zrec, &zmodel.machines[0].1, None, &zmodel, &zdigest).unwrap();
    assert!(zrep.matched);
    assert_eq!(zrep.exit_code(), 0);

    // 2. Machine exceeding MAX_DRAWN_STATES (400) still extracts & replays trace cleanly!
    let big_src = r#"
spec big {
  machine Counter420 {
    state { n: Int where self in 0..=420 }
    init { n: 0 }
    reachable Far { n == 415 }
    action inc() {
      require n < 420
      step { n = n + 1 }
    }
    verify { depth 425  max_states 500 }
  }
}
"#;
    let bmodel = analyze_src(big_src);
    let bdigest = compute_spec_digest("big.meta", big_src, &bmodel.included_files);
    let breq = TraceRequest {
        machine: Some("Counter420".into()),
        goal: Some("Far".into()),
    };
    let (bv, bcap) =
        verify_model_with_trace(&bmodel, true, &VerifyOverrides::default(), Some(&breq));
    assert!(bv.diagnostics.is_empty(), "{:?}", bv.diagnostics);
    assert!(bv.proof.machines[0].graph.is_none());
    let TraceCapture::Captured(brec) = bcap.unwrap() else {
        panic!("expected trace even beyond MAX_DRAWN_STATES");
    };
    assert_eq!(brec.steps.len(), 415);
    let brec = brec.with_spec_digest(bdigest.clone());
    let brep = replay_trace_record(&brec, &bmodel.machines[0].1, None, &bmodel, &bdigest).unwrap();
    assert!(brep.matched);
    assert_eq!(brep.exit_code(), 0);

    // 3. E0538 transition rule counterexample extraction + replay (matched=true, exit=1).
    let trans_src = r#"
spec tr {
  machine M {
    state { n: Int where self in 0..=2 }
    init { n: 0 }
    transition Monotonic { n >= old.n }
    action inc() {
      require n < 2
      step { n = n + 1 }
    }
    action reset() {
      require n == 1
      step { n = 0 }
    }
  }
}
"#;
    let tmodel = analyze_src(trans_src);
    let tdigest = compute_spec_digest("tr.meta", trans_src, &tmodel.included_files);
    let (tv, tcap) = verify_model_with_trace(
        &tmodel,
        true,
        &VerifyOverrides::default(),
        Some(&TraceRequest::default()),
    );
    assert!(tv.diagnostics.iter().any(|d| d.code == "E0538"));
    let TraceCapture::Captured(trec) = tcap.unwrap() else {
        panic!("expected E0538 counterexample");
    };
    let trec = trec.with_spec_digest(tdigest.clone());
    assert!(matches!(trec.outcome, TraceOutcome::Violation { ref code, .. } if code == "E0538"));
    let trep = replay_trace_record(&trec, &tmodel.machines[0].1, None, &tmodel, &tdigest).unwrap();
    assert!(trep.matched);
    assert_eq!(trep.exit_code(), 1);

    // 4. Symmetry-reduced machine refuses concrete trace extraction cleanly.
    let sym_src = std::fs::read_to_string("examples/distributed/cache_recovery.meta").unwrap();
    let sym_model = analyze_src(&sym_src);
    let sym_req = TraceRequest {
        machine: Some("ReplicatedCache".into()),
        goal: Some("AllNodesCommitted".into()),
    };
    let (_, sym_cap) = verify_model_with_trace(
        &sym_model,
        true,
        &VerifyOverrides::default(),
        Some(&sym_req),
    );
    assert!(
        matches!(sym_cap, Some(TraceCapture::Unavailable(ref msg)) if msg.contains("symmetry")),
        "expected symmetry refusal, got {sym_cap:?}"
    );

    // 5. Real-filesystem `include` change invalidates `spec_digest` during strict replay!
    let dir = tempfile::tempdir().unwrap();
    let types_path = dir.path().join("shared.meta");
    let main_path = dir.path().join("main.meta");
    std::fs::write(&types_path, "type State = A | B\n").unwrap();
    let main_src = r#"include "shared.meta"
spec inc {
  machine M {
    state { s: State }
    init { s: A }
    reachable Done { s == B }
    action go() {
      require s == A
      step { s = B }
    }
  }
}
"#;
    std::fs::write(&main_path, main_src).unwrap();
    let p1 = parse(main_src);
    let a1 = analyze(&p1.file, Some(dir.path()));
    let d1 = compute_spec_digest("main.meta", main_src, &a1.model.included_files);
    assert!(a1.model.included_files.contains_key("shared.meta"));

    // Modify included file -> digest MUST change!
    std::fs::write(&types_path, "type State = A | B | C\n").unwrap();
    let p2 = parse(main_src);
    let a2 = analyze(&p2.file, Some(dir.path()));
    let d2 = compute_spec_digest("main.meta", main_src, &a2.model.included_files);
    assert_ne!(
        d1, d2,
        "modifying an included file must invalidate spec_digest"
    );
}

#[test]
fn p1_sim_observation_init_hit_revisit_final_step_and_miss() {
    // Revisit in same run counted once; init-state goal hits at step 0.
    let src = r#"
spec o {
  machine Ping {
    state { n: Int where self in 0..=2 }
    init { n: 0 }
    reachable AtZero { n == 0 }
    reachable AtTwo { n == 2 }
    reachable Never { n == 99 }
    action step_next() {
      step { n = if n == 2 then 0 else n + 1 }
    }
  }
}
"#;
    let model = analyze_src(src);
    let mac = &model.machines[0].1;

    // Step-0 init hit, revisited multiple times, still counted at most once per run!
    let r0 = simulate_machine(
        mac,
        &model,
        &SimOptions {
            runs: 3,
            steps: 6,
            seed: 1,
            observe: Some("AtZero".into()),
            stop_on_hit: false,
            capture_trace: true,
            req_id: None,
        },
    )
    .unwrap();
    let o0 = r0.observation.as_ref().unwrap();
    assert_eq!(o0.runs_executed, 3);
    assert_eq!(o0.observed_runs, 3);
    assert_eq!(o0.first_hit_step, Some(0));

    // Final-step hit (`step == 2` when `steps == 2`).
    let r2 = simulate_machine(
        mac,
        &model,
        &SimOptions {
            runs: 2,
            steps: 2,
            seed: 1,
            observe: Some("AtTwo".into()),
            stop_on_hit: true,
            capture_trace: true,
            req_id: None,
        },
    )
    .unwrap();
    let o2 = r2.observation.as_ref().unwrap();
    assert_eq!(o2.observed_runs, 1);
    assert_eq!(o2.first_hit_step, Some(2));
    assert!(!r2.missed_stop_on_hit());

    // Missed `--stop-on-hit` flags `missed_stop_on_hit() == true`.
    let rmiss = simulate_machine(
        mac,
        &model,
        &SimOptions {
            runs: 5,
            steps: 4,
            seed: 1,
            observe: Some("Never".into()),
            stop_on_hit: true,
            capture_trace: false,
            req_id: None,
        },
    )
    .unwrap();
    assert!(rmiss.missed_stop_on_hit());
}

#[test]
fn p3_concurrent_multi_step_counterexample_extracts_and_replays() {
    use crate::verify::{
        compute_spec_digest, replay_trace_record, verify_model_with_trace, TraceCapture,
        TraceRequest, VerifyOverrides,
    };

    let race_src = r#"
spec c {
  machine Counter {
    state { count: Int where self in 0..=3, done: Int where self in 0..=3 }
    init { count: 0, done: 0 }
    invariant NoLostUpdate { running(increment) == 0 implies count == done }
    action increment() {
      var tmp: Int = 0
      require done < 2
      step read { tmp = count }
      step write {
        count = tmp + 1
        done = done + 1
      }
    }
    verify { threads 2 }
  }
}
"#;
    let model = analyze_src(race_src);
    let digest = compute_spec_digest("c.meta", race_src, &model.included_files);
    let (v, cap) = verify_model_with_trace(
        &model,
        true,
        &VerifyOverrides::default(),
        Some(&TraceRequest::default()),
    );
    assert!(v.diagnostics.iter().any(|d| d.code == "E0534"));
    let TraceCapture::Captured(rec) = cap.unwrap() else {
        panic!("expected concurrent counterexample trace");
    };
    let rec = rec.with_spec_digest(digest.clone());
    assert_eq!(rec.steps.len(), 4);
    let rep = replay_trace_record(&rec, &model.machines[0].1, None, &model, &digest).unwrap();
    assert!(rep.matched, "{rep:?}");
    assert_eq!(rep.exit_code(), 1);
}

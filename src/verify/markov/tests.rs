//! Markov analysis: no verdict from an incomplete graph or an unresolved tail,
//! and exact answers on chains small enough to work out by hand.

use crate::diag::Diagnostic;
use crate::sema::analyze;
use crate::syntax::parse;
use crate::verify::{verify_model_with_overrides, ProofCertificate, VerifyOverrides};

fn run(src: &str, ov: VerifyOverrides) -> (ProofCertificate, Vec<Diagnostic>) {
    let parsed = parse(src);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.file, None);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let v = verify_model_with_overrides(&analyzed.model, true, &ov);
    (v.proof, v.diagnostics)
}

fn verify(src: &str) -> (ProofCertificate, Vec<Diagnostic>) {
    run(src, VerifyOverrides::default())
}

fn codes(diags: &[Diagnostic]) -> Vec<&str> {
    diags.iter().map(|d| d.code).collect()
}

fn has(diags: &[Diagnostic], code: &str) -> bool {
    diags.iter().any(|d| d.code == code)
}

const COST: &str = r#"
spec costtest {
  machine Job {
    state { n: Int where self in 0..=2 }
    init { n: 0 }
    terminal { n == 2 }
    action advance() cost latency = 10 {
      require n < 2
      step { n = n + 1 }
    }
    expect cost(latency) <= 15
  }
}
"#;

fn tail(bound: u32) -> String {
    format!(
        r#"
spec tail {{
  proof exhaustive
  machine Wait {{
    state {{ done: Bool }}
    init {{ done: false }}
    terminal {{ done }}
    action retry() weight 199 cost ticks = 1 {{
      require not done
      step {{ done = false }}
    }}
    action finish() weight 1 cost ticks = 1 {{
      require not done
      step {{ done = true }}
    }}
    expect cost(ticks, p99) <= {bound}
  }}
}}
"#
    )
}

#[test]
fn full_search_still_reports_the_true_mean() {
    let (_, diags) = verify(COST);
    assert!(has(&diags, "E0542"), "{diags:?}");
    assert!(
        diags.iter().any(|d| d.message.contains("is 20.0000")),
        "{diags:?}"
    );
}

#[test]
fn truncated_depth_is_indeterminate_not_a_pass() {
    let (proof, diags) = run(
        COST,
        VerifyOverrides {
            depth: Some(1),
            ..Default::default()
        },
    );
    assert_eq!(codes(&diags), ["E0544"], "{diags:?}");
    assert!(diags[0].message.contains("depth 1"), "{diags:?}");
    assert!(proof.machines.is_empty());
}

#[test]
fn state_cap_is_indeterminate_not_a_pass() {
    let (_, diags) = run(
        COST,
        VerifyOverrides {
            max_states: Some(2),
            ..Default::default()
        },
    );
    assert_eq!(codes(&diags), ["E0544"], "{diags:?}");
    assert!(diags[0].message.contains("2 states"), "{diags:?}");
}

#[test]
fn a_bound_that_exactly_fits_the_state_space_is_exhaustive() {
    // 3 states and depth 2 are exactly enough: the analysis runs and finds the real mean.
    for ov in [
        VerifyOverrides {
            max_states: Some(3),
            ..Default::default()
        },
        VerifyOverrides {
            depth: Some(2),
            ..Default::default()
        },
    ] {
        let (_, diags) = run(COST, ov);
        assert_eq!(codes(&diags), ["E0542"], "{diags:?}");
    }
    let relaxed = COST.replace("<= 15", "<= 20");
    let (proof, diags) = run(
        &relaxed,
        VerifyOverrides {
            max_states: Some(3),
            ..Default::default()
        },
    );
    assert!(diags.is_empty(), "{diags:?}");
    let m = &proof.machines[0];
    assert!(m.exhaustive);
    let mk = m.markov.as_ref().expect("analysed");
    assert_eq!(mk.expects_proved, ["cost(latency) <= 20"]);
}

#[test]
fn only_one_branch_unexpanded_is_still_incomplete() {
    // `short` reaches the terminal state in one step; the long branch is cut at depth 1.
    let src = r#"
spec branch {
  machine Fork {
    state { n: Int where self in 0..=3 }
    init { n: 0 }
    terminal { n == 3 }
    action short() cost c = 1 {
      require n == 0
      step { n = 3 }
    }
    action long() cost c = 5 {
      require n < 2
      step { n = n + 1 }
    }
    action last() cost c = 5 {
      require n == 2
      step { n = 3 }
    }
    expect cost(c) <= 100
    verify { reachability false }
  }
}
"#;
    let (_, diags) = run(
        src,
        VerifyOverrides {
            depth: Some(1),
            ..Default::default()
        },
    );
    assert_eq!(codes(&diags), ["E0544"], "{diags:?}");
    // In full: ½·1 + ½·(5 + 5 + 5) = 8.
    let (proof, diags) = verify(src);
    assert!(diags.is_empty(), "{diags:?}");
    let mk = proof.machines[0].markov.as_ref().expect("analysed");
    assert!((mk.costs[0].mean - 8.0).abs() < 1e-12, "{:?}", mk.costs);
    assert_eq!(mk.costs[0].p50, Some(1.0));
    assert_eq!(mk.costs[0].p90, Some(15.0));
}

#[test]
fn sampled_inputs_are_indeterminate() {
    let src = r#"
spec sampled {
  machine Over {
    state { sum: Int, done: Bool }
    init { sum: 0, done: false }
    terminal { done }
    action add(a: Int where self in 1..=13, b: Int where self in 1..=5) cost c = 1 {
      require not done
      step { sum = a + b  done = true }
    }
    expect cost(c) <= 1
  }
}
"#;
    let (_, diags) = verify(src);
    assert_eq!(codes(&diags), ["E0544"], "{diags:?}");
    assert!(
        diags[0].message.contains("sampled action inputs"),
        "{diags:?}"
    );
}

#[test]
fn weights_without_expect_warn_and_publish_no_numbers() {
    let src = COST.replace("    expect cost(latency) <= 15\n", "");
    let (proof, diags) = run(
        &src,
        VerifyOverrides {
            depth: Some(1),
            ..Default::default()
        },
    );
    assert_eq!(codes(&diags), ["W0544"], "{diags:?}");
    let m = &proof.machines[0];
    assert!(m.markov.is_none());
    assert!(m
        .markov_withheld
        .as_deref()
        .is_some_and(|w| w.contains("depth 1")));
    assert!(m.verdict().contains("Markov analysis withheld"));

    // Without a Markov model, neither field is set.
    let plain = r#"
spec plain {
  machine M {
    state { n: Int where self in 0..=1 }
    init { n: 0 }
    action go() { require n == 0  step { n = 1 } }
  }
}
"#;
    let (proof, _) = verify(plain);
    assert!(proof.machines[0].markov.is_none());
    assert!(proof.machines[0].markov_withheld.is_none());
}

#[test]
fn initial_terminal_state_costs_nothing() {
    let src = r#"
spec done {
  machine Idle {
    state { n: Int where self in 0..=1 }
    init { n: 1 }
    terminal { n == 1 }
    action go() cost c = 7 { require n == 0  step { n = 1 } }
    expect cost(c) <= 0
    expect cost(c, p99) <= 0
    expect prob(n == 1) == 1
    verify { reachability false }
  }
}
"#;
    let (proof, diags) = verify(src);
    assert!(diags.is_empty(), "{diags:?}");
    let mk = proof.machines[0].markov.as_ref().expect("analysed");
    assert_eq!(mk.expects_proved.len(), 3);
    assert_eq!(mk.costs[0].mean, 0.0);
    assert_eq!(mk.costs[0].p99, Some(0.0));
}

#[test]
fn heavy_tail_percentile_is_not_truncated() {
    // P(T > k) = (199/200)^k: p99 is 919, and P(T <= 512) is only about 92.3%.
    for (bound, ok) in [(512, false), (918, false), (919, true), (2000, true)] {
        let (proof, diags) = verify(&tail(bound));
        if ok {
            assert!(diags.is_empty(), "bound {bound}: {diags:?}");
            let mk = proof.machines[0].markov.as_ref().expect("analysed");
            assert_eq!(mk.costs[0].p99, Some(919.0));
            assert!((mk.costs[0].mean - 200.0).abs() < 1e-6, "{:?}", mk.costs);
            assert_eq!(mk.evidence[0].method, "cost_distribution");
            assert_eq!(mk.evidence[0].threshold, Some(bound as i64));
        } else {
            assert_eq!(codes(&diags), ["E0542"], "bound {bound}: {diags:?}");
            assert!(diags[0].message.contains("is 919"), "{diags:?}");
        }
    }
}

#[test]
fn a_starved_budget_decides_nothing() {
    let (proof, diags) = run(
        &tail(919),
        VerifyOverrides {
            markov_work: Some(200),
            ..Default::default()
        },
    );
    assert_eq!(codes(&diags), ["E0544"], "{diags:?}");
    assert!(diags[0].message.contains("work budget"), "{diags:?}");
    assert!(proof.machines.is_empty());
}

#[test]
fn percentile_comparisons_follow_the_quantile() {
    // PaymentRetry-shaped CDF: 20 → 0.8, 170 → 0.96, 320 → 0.992, 450 → 1.
    let base = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/performance/payment_sla.meta"
    ))
    .expect("example");
    for (expect, ok) in [
        ("cost(latency, p95) <= 170", true),
        ("cost(latency, p95) <= 169", false),
        ("cost(latency, p95) < 171", true),
        ("cost(latency, p95) < 170", false),
        ("cost(latency, p95) >= 170", true),
        ("cost(latency, p95) >= 171", false),
        ("cost(latency, p95) > 169", true),
        ("cost(latency, p95) > 170", false),
        ("cost(latency, p95) == 170", true),
        ("cost(latency, p95) == 171", false),
        ("cost(latency, p99) == 320", true),
        ("cost(latency, p50) == 20", true),
    ] {
        let src = base.replace(
            "expect cost(latency, p95) <= 200",
            &format!("expect {expect}"),
        );
        let (_, diags) = verify(&src);
        if ok {
            assert!(diags.is_empty(), "{expect}: {diags:?}");
        } else {
            assert_eq!(codes(&diags), ["E0542"], "{expect}: {diags:?}");
        }
    }
}

#[test]
fn payment_retry_numbers_are_unchanged() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/performance/payment_sla.meta"
    ))
    .expect("example");
    let (proof, diags) = verify(&src);
    assert!(diags.is_empty(), "{diags:?}");
    let m = &proof.machines[0];
    assert_eq!((m.reachable_states, m.transitions_explored), (7, 6));
    let mk = m.markov.as_ref().expect("analysed");
    assert_eq!(mk.chain, "absorbing");
    let lat = mk
        .costs
        .iter()
        .find(|c| c.name == "latency")
        .expect("latency");
    assert!((lat.mean - 57.04).abs() < 1e-9, "{lat:?}");
    assert!(lat.mean_bounds[1] - lat.mean_bounds[0] < 1e-9, "{lat:?}");
    assert_eq!((lat.p95, lat.p99), (Some(170.0), Some(320.0)));
    assert_eq!(mk.expects_proved.len(), 6);
    assert_eq!(mk.evidence.len(), 6);
    let succ = &mk.evidence[0];
    assert!((succ.bounds[0] - 0.992).abs() < 1e-9, "{succ:?}");
}

const RING: &str = r#"
spec ring {
  machine Ring {
    state { pos: Int where self in 0..=2 }
    init { pos: 0 }
    action fwd() weight 3 cost hops = 1 {
      require pos < 2
      step { pos = pos + 1 }
    }
    action wrap() cost hops = 4 {
      require pos == 2
      step { pos = 0 }
    }
    action stay() weight 1 {
      require pos < 2
      step { pos = pos }
    }
    EXPECT
  }
}
"#;

#[test]
fn recurrent_chain_uses_long_run_averages() {
    // Each of pos 0 and 1 is left after 4/3 steps on average; pos 2 after 1.
    // Stationary: π0 = π1 = 4/11, π2 = 3/11. Cost per step = (2·1 + 4) / (11/3) = 18/11.
    let src = RING.replace(
        "EXPECT",
        "expect prob(pos == 2) == 0.272727272727\n    expect cost(hops) <= 1.6364\n    expect cost(hops) >= 1.6363",
    );
    let (proof, diags) = verify(&src);
    assert!(diags.is_empty(), "{diags:?}");
    let mk = proof.machines[0].markov.as_ref().expect("analysed");
    assert_eq!(mk.chain, "recurrent");
    assert!(!mk.absorbing);
    assert_eq!(mk.costs[0].measure, "per_step");
    assert!(
        (mk.costs[0].mean - 18.0 / 11.0).abs() < 1e-9,
        "{:?}",
        mk.costs
    );

    let pct = RING.replace("EXPECT", "expect cost(hops, p99) <= 10");
    let (_, diags) = verify(&pct);
    assert_eq!(codes(&diags), ["E0542"], "{diags:?}");
    assert!(diags[0].message.contains("absorbing"), "{diags:?}");
}

#[test]
fn mixed_chain_decides_probabilities_but_not_costs() {
    // From 0: half the time stop for good, half the time loop between 1 and 2 forever.
    let src = r#"
spec mixed {
  machine Split {
    state { pos: Int where self in 0..=3 }
    init { pos: 0 }
    terminal { pos == 3 }
    action stop() cost c = 1 { require pos == 0  step { pos = 3 } }
    action spin() cost c = 1 { require pos == 0  step { pos = 1 } }
    action flip() cost c = 1 { require pos == 1 or pos == 2  step { pos = 3 - pos } }
    expect prob(pos == 3) == 0.5
    expect prob(pos == 1) <= 0.25
    EXPECT
    verify { deadlocks false }
  }
}
"#;
    let (proof, diags) = verify(&src.replace("EXPECT", ""));
    assert!(diags.is_empty(), "{diags:?}");
    let mk = proof.machines[0].markov.as_ref().expect("analysed");
    assert_eq!(mk.chain, "mixed");
    assert!(mk.costs.is_empty());
    assert!(!mk.notes.is_empty());

    for expect in ["expect cost(c) <= 100", "expect cost(c, p50) <= 100"] {
        let (_, diags) = verify(&src.replace("EXPECT", expect));
        assert_eq!(codes(&diags), ["E0544"], "{expect}: {diags:?}");
        assert!(diags[0].message.contains("runs forever"), "{diags:?}");
    }
}

#[test]
fn every_failed_expect_is_reported() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/performance/payment_sla.meta"
    ))
    .expect("example")
    .replace("expect cost(latency) <= 60", "expect cost(latency) <= 50")
    .replace(
        "expect cost(retries) <= 0.30",
        "expect cost(retries) <= 0.2",
    );
    let (_, diags) = verify(&src);
    assert_eq!(codes(&diags), ["E0542", "E0542"], "{diags:?}");
    assert!(diags[0].message.contains("57.0400"), "{diags:?}");
}

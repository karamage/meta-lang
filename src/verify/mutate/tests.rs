use super::*;
use crate::sema::analyze;
use crate::syntax::parse;

fn model(src: &str) -> SemanticModel {
    let p = parse(src);
    assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
    let a = analyze(&p.file, None);
    assert!(a.diagnostics.is_empty(), "{:?}", a.diagnostics);
    a.model
}

fn mutate_with(src: &str, max_mutants: usize) -> MutationReport {
    let opts = Options {
        target: None,
        max_mutants,
        strict_reachability: true,
        overrides: VerifyOverrides::default(),
    };
    run(&model(src), &opts).unwrap_or_else(|d| panic!("baseline must verify: {d:?}"))
}

fn mutate(src: &str) -> MutationReport {
    mutate_with(src, 1000)
}

fn find<'r>(r: &'r MutationReport, place: &str, from: &str, to: &str) -> &'r Verdict {
    let hits: Vec<_> = r
        .mutants
        .iter()
        .filter(|m| m.place == place && m.from == from && m.to == to)
        .collect();
    assert_eq!(hits.len(), 1, "{place}: {from} -> {to} in {:#?}", r.mutants);
    &hits[0].verdict
}

const DOOR: &str = r#"
type Lock = Open | Locked
spec door {
  machine Door {
    state { lock: Lock, alarm: Bool }
    init { lock: Locked, alarm: false }
    CLAIMS
    action unlock() {
      require lock == Locked and not alarm
      step { lock = Open }
    }
    action trip() {
      require lock == Locked and not alarm
      step { alarm = true }
    }
  }
}
"#;

#[test]
fn a_missing_claim_shows_up_as_a_survivor_with_the_shortest_run() {
    let r = mutate(&DOOR.replace("CLAIMS", ""));
    let v = find(
        &r,
        "unlock require",
        "(lock == Locked) and not alarm",
        "lock == Locked",
    );
    let Verdict::Survived { difference } = v else {
        panic!("{v:?}");
    };
    assert!(
        difference.starts_with("after trip(), unlock() reaches"),
        "{difference}"
    );
    assert!(
        difference.contains("the spec does not allow this step"),
        "{difference}"
    );

    // The claim that forbids it kills the mutant, and names itself.
    let r = mutate(&DOOR.replace(
        "CLAIMS",
        "invariant AlarmHolds { alarm implies lock == Locked }",
    ));
    let v = find(
        &r,
        "unlock require",
        "(lock == Locked) and not alarm",
        "lock == Locked",
    );
    assert!(
        matches!(v, Verdict::Killed { code: "E0534", by } if by.contains("AlarmHolds")),
        "{v:?}"
    );
    assert!(r.idle_claims.is_empty(), "{:?}", r.idle_claims);
}

#[test]
fn identical_behaviour_is_equivalent_and_not_scored() {
    // `n` never exceeds 2, so `< 3` and `<= 3` accept the same steps.
    let r = mutate(
        r#"
spec s {
  machine Two {
    state { n: Int where self in 0..=5 }
    init { n: 0 }
    invariant Even { n in [0, 2] }
    action up() { require n < 1  step { n = n + 2 } }
    action down() { require n > 0 and n < 3  step { n = 0 } }
  }
}
"#,
    );
    let v = find(&r, "down require", "n < 3", "n <= 3");
    assert_eq!(*v, Verdict::Equivalent);
    let counted = r.killed + r.survived + r.undecided;
    assert_eq!(counted + r.equivalent + r.unneeded, r.checked());
}

#[test]
fn a_bounded_search_never_calls_a_mutant_equivalent() {
    let r = mutate(
        r#"
spec s {
  machine Count {
    state { n: Int }
    init { n: 0 }
    invariant NonNegative { n >= 0 }
    action up() { require n < 1000  step { n = n + 1 } }
    verify { depth 5 }
  }
}
"#,
    );
    let v = find(&r, "up require", "n < 1000", "n <= 1000");
    assert!(matches!(v, Verdict::Undecided { .. }), "{v:?}");
    assert_eq!(r.equivalent, 0);
}

#[test]
fn an_idle_claim_is_reported_and_a_shadowed_one_is_not() {
    let r = mutate(
        r#"
spec s {
  machine M {
    state { a: Int where self in 0..=9, b: Int where self in 0..=9 }
    init { a: 0, b: 0 }
    invariant Same { a == b }
    invariant SameAgain { b == a }
    invariant Trivial { a >= 0 }
    action go() { require a == 0  step { a = 1  b = 1 } }
  }
}
"#,
    );
    // `SameAgain` never fails first, but would catch the same bugs alone.
    let names: Vec<&str> = r.idle_claims.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Trivial"]);
}

#[test]
fn fairness_is_weakened_and_unneeded_assumptions_are_reported() {
    let src = r#"
spec s {
  machine M {
    state { busy: Bool }
    init { busy: false }
    PROPERTY
    action start() { require not busy  step { busy = true } }
    fair action stop() { require busy  step { busy = false } }
  }
}
"#;
    let needed = mutate(&src.replace("PROPERTY", "property Stops { busy leads_to not busy }"));
    let v = find(&needed, "stop", "fair action stop", "action stop");
    assert!(matches!(v, Verdict::Killed { code: "E0540", .. }), "{v:?}");

    let unused = mutate(&src.replace("PROPERTY", ""));
    let v = find(&unused, "stop", "fair action stop", "action stop");
    assert_eq!(*v, Verdict::Unneeded);
}

#[test]
fn tables_and_functions_are_judged_by_the_laws_that_reach_them() {
    let r = mutate(
        r#"
type Count = Int where self >= 0
fn double(n: Count) -> Count = n + n
fn alone(n: Count) -> Count = n + 1
spec s {
  decision required(prod: Bool) -> Count {
    | prod  | -> | n         |
    | true  | -> | double(1) |
    | false | -> | 0         |
  }
  law Prod { required(true) >= 2 }
}
"#,
    );
    // `double` is only reached through the table.
    let v = find(&r, "body", "n + n", "n - n");
    assert!(matches!(v, Verdict::Killed { .. }), "{v:?}");
    let v = find(&r, "row | false |", "0", "1");
    let Verdict::Survived { difference } = v else {
        panic!("{v:?}");
    };
    assert_eq!(difference, "required(prod: false) returns 1 instead of 0");
    assert_eq!(r.unclaimed, ["fn alone"]);
}

#[test]
fn an_unverified_spec_is_refused() {
    let bad = model(
        r#"
spec s {
  machine M {
    state { n: Int }
    init { n: 0 }
    invariant Zero { n == 0 }
    action up() { require n < 2  step { n = n + 1 } }
  }
}
"#,
    );
    let opts = Options {
        target: None,
        max_mutants: 10,
        strict_reachability: true,
        overrides: VerifyOverrides::default(),
    };
    let diags = run(&bad, &opts).unwrap_err();
    assert!(diags.iter().any(|d| d.code == "E0534"), "{diags:?}");
}

#[test]
fn a_sample_is_labelled_and_makes_no_claim_about_idle_claims() {
    let src = DOOR.replace("CLAIMS", "invariant Trivial { lock in [Open, Locked] }");
    let all = mutate(&src);
    assert_eq!(all.idle_claims.len(), 1);
    let some = mutate_with(&src, 3);
    assert_eq!((some.checked(), some.generated), (3, all.generated));
    assert!(some.idle_claims.is_empty());
    // Deterministic: the same mutants every time.
    let again = mutate_with(&src, 3);
    let key = |r: &MutationReport| -> Vec<(String, String)> {
        r.mutants
            .iter()
            .map(|m| (m.from.clone(), m.to.clone()))
            .collect()
    };
    assert_eq!(key(&some), key(&again));
}

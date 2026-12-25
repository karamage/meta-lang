use super::*;
use crate::sema::analyze;
use crate::syntax::parse;

fn load(src: &str) -> SemanticModel {
    let p = parse(src);
    assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
    let a = analyze(&p.file, None);
    assert!(a.diagnostics.is_empty(), "{:?}", a.diagnostics);
    a.model
}

const REGISTER: &str = r#"
spec s {
  machine Reg {
    state { v: Int where self in 0..=9 }
    init { v: 0 }
    action write(x: Int where self in 0..=9) { step { v = x } }
    action take() { require v > 0  step { v = v - 1 } }
  }
}
"#;

fn act(process: u32, name: &str, arg: Option<i64>, start: u64, end: u64, outcome: Outcome) -> Call {
    Call {
        process: process.to_string(),
        action: Some(name.into()),
        args: arg.map(|x| ("x".into(), Val::Int(x))).into_iter().collect(),
        start,
        end,
        outcome,
        observed: BTreeMap::new(),
        line: 0,
    }
}

fn write(p: u32, x: i64, start: u64, end: u64) -> Call {
    act(p, "write", Some(x), start, end, Outcome::Accepted)
}

fn read(p: u32, v: i64, start: u64, end: u64) -> Call {
    Call {
        action: None,
        observed: BTreeMap::from([("v".into(), Val::Int(v))]),
        ..act(p, "", None, start, end, Outcome::Accepted)
    }
}

fn run(calls: &[Call]) -> Linearized {
    let model = load(REGISTER);
    check(&model.machines[0].1, &model, calls, 1_000_000).unwrap()
}

fn is_linearizable(calls: &[Call]) -> bool {
    match run(calls) {
        Linearized::Yes { .. } => true,
        Linearized::No { .. } => false,
        Linearized::Undecided { .. } => panic!("over budget"),
    }
}

#[test]
fn overlap_allows_either_order_but_real_time_does_not() {
    // A read that overlaps the write may see the old or the new value.
    assert!(is_linearizable(&[write(1, 5, 0, 10), read(2, 0, 3, 6)]));
    assert!(is_linearizable(&[write(1, 5, 0, 10), read(2, 5, 3, 6)]));
    // A read that starts after the write returned must see it.
    assert!(!is_linearizable(&[write(1, 5, 0, 10), read(2, 0, 11, 12)]));
    // Equal timestamps do not order two calls.
    assert!(is_linearizable(&[write(1, 5, 0, 10), read(2, 0, 10, 12)]));
    // Once one read saw the new value, a later one may not see the old value.
    let w = write(1, 5, 0, 100);
    assert!(is_linearizable(&[
        w.clone(),
        read(2, 0, 1, 2),
        read(2, 5, 3, 4)
    ]));
    assert!(!is_linearizable(&[w, read(2, 5, 1, 2), read(2, 0, 3, 4)]));
}

#[test]
fn an_unknown_outcome_may_take_effect_late_or_never() {
    let lost = act(1, "write", Some(7), 0, u64::MAX, Outcome::Unknown);
    assert!(is_linearizable(&[lost.clone(), read(2, 0, 50, 51)]));
    assert!(is_linearizable(&[
        lost.clone(),
        read(2, 0, 50, 51),
        read(2, 7, 60, 61)
    ]));
    assert!(!is_linearizable(&[
        lost.clone(),
        read(2, 7, 50, 51),
        read(2, 0, 60, 61)
    ]));
    // It cannot take effect before it started.
    let late = Call { start: 40, ..lost };
    assert!(!is_linearizable(&[late, read(2, 7, 10, 20)]));
}

#[test]
fn rejections_must_be_justified_and_leave_the_state_alone() {
    let take = |p, s, e, o| act(p, "take", None, s, e, o);
    assert!(is_linearizable(&[take(1, 0, 1, Outcome::Rejected)]));
    assert!(!is_linearizable(&[
        write(1, 1, 0, 1),
        take(2, 2, 3, Outcome::Rejected)
    ]));
    // One unit, two overlapping takers: one wins, one is refused.
    let one = write(1, 1, 0, 1);
    let race = |a, b| [one.clone(), take(2, 2, 9, a), take(3, 3, 8, b)];
    assert!(is_linearizable(&race(Outcome::Accepted, Outcome::Rejected)));
    assert!(!is_linearizable(&race(
        Outcome::Accepted,
        Outcome::Accepted
    )));
    assert!(!is_linearizable(&race(
        Outcome::Rejected,
        Outcome::Rejected
    )));
}

#[test]
fn a_failure_names_the_first_return_nothing_explains() {
    let calls = [
        write(1, 1, 0, 1),
        act(2, "take", None, 2, 9, Outcome::Accepted),
        act(3, "take", None, 3, 8, Outcome::Accepted),
        // Long after the damage was done.
        write(1, 4, 20, 21),
        read(2, 4, 22, 23),
    ];
    let Linearized::No {
        culprit,
        prefix,
        reasons,
    } = run(&calls)
    else {
        panic!("must fail");
    };
    assert_eq!(culprit, 1);
    assert_eq!(prefix, [0, 1, 2]);
    assert_eq!(
        reasons,
        ["in { v: 0 } `require v > 0` is false, but `take` was accepted"]
    );
}

#[test]
fn choose_and_multi_step_actions_are_one_atomic_step() {
    let model = load(
        r#"
spec s {
  machine M {
    state { v: Int where self in 0..=9 }
    init { v: 0 }
    action pick() { step { choose k in [2, 5]  v = k } }
    action bump() {
      var t: Int = 0
      step read { t = v }
      step write { v = t + 1 }
    }
  }
}
"#,
    );
    let mac = &model.machines[0].1;
    let go = |calls: &[Call]| {
        matches!(
            check(mac, &model, calls, 1000).unwrap(),
            Linearized::Yes { .. }
        )
    };
    let ok = |name, s, e| act(1, name, None, s, e, Outcome::Accepted);
    assert!(go(&[ok("pick", 0, 1), read(2, 5, 2, 3)]));
    assert!(!go(&[ok("pick", 0, 1), read(2, 3, 2, 3)]));
    // The lost update that the interleaved model allows is not linearizable.
    let bumps = [
        ok("bump", 0, 9),
        Call {
            process: "2".into(),
            ..ok("bump", 0, 9)
        },
    ];
    assert!(go(&[
        bumps[0].clone(),
        bumps[1].clone(),
        read(3, 2, 10, 11)
    ]));
    assert!(!go(&[
        bumps[0].clone(),
        bumps[1].clone(),
        read(3, 1, 10, 11)
    ]));
}

#[test]
fn a_spent_budget_is_undecided_never_a_pass() {
    let mut calls: Vec<Call> = (0..10).map(|p| write(p, p as i64 % 9, 0, 100)).collect();
    calls.push(read(99, 9, 101, 102));
    let model = load(REGISTER);
    let r = check(&model.machines[0].1, &model, &calls, 20).unwrap();
    assert!(matches!(r, Linearized::Undecided { configs: 20 }), "{r:?}");
    assert!(!is_linearizable(&calls));
}

#[test]
fn long_histories_take_linear_work() {
    let calls: Vec<Call> = (0..3000u64)
        .flat_map(|i| {
            let x = (i % 9) as i64;
            [
                write(1, x, i * 10, i * 10 + 6),
                read(2, x, i * 10 + 7, i * 10 + 9),
            ]
        })
        .collect();
    let model = load(REGISTER);
    let r = check(&model.machines[0].1, &model, &calls, calls.len() + 1).unwrap();
    assert!(matches!(r, Linearized::Yes { .. }));
}

/// The definition, literally: try every subset and every order.
fn brute_force(mac: &MachineDecl, model: &SemanticModel, calls: &[Call]) -> bool {
    fn go(spec: &mut SeqSpec, left: &mut Vec<usize>, state: usize) -> bool {
        let calls = spec.calls;
        if left.iter().all(|&c| !calls[c].returned()) {
            return true;
        }
        for k in 0..left.len() {
            let c = left[k];
            if left
                .iter()
                .any(|&d| calls[d].returned() && calls[d].end < calls[c].start)
            {
                continue;
            }
            left.remove(k);
            for s in spec.after(c, state).unwrap() {
                if go(spec, left, s) {
                    return true;
                }
            }
            left.insert(k, c);
        }
        false
    }
    let mut spec = SeqSpec::new(mac, model, calls).unwrap();
    go(&mut spec, &mut (0..calls.len()).collect(), 0)
}

#[test]
fn agrees_with_brute_force_on_random_histories() {
    let model = load(REGISTER);
    let mac = &model.machines[0].1;
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut rnd = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) % n
    };
    let (mut yes, mut no) = (0, 0);
    for _ in 0..4000 {
        let calls: Vec<Call> = (0..2 + rnd(5))
            .map(|p| {
                let start = rnd(12);
                let end = start + rnd(8);
                let v = rnd(3) as i64;
                match rnd(8) {
                    0..=2 => write(p as u32, v, start, end),
                    3 | 4 => read(p as u32, v, start, end),
                    5 => act(p as u32, "take", None, start, end, Outcome::Accepted),
                    6 => act(p as u32, "take", None, start, end, Outcome::Rejected),
                    _ => act(
                        p as u32,
                        "write",
                        Some(v),
                        start,
                        u64::MAX,
                        Outcome::Unknown,
                    ),
                }
            })
            .collect();
        let want = brute_force(mac, &model, &calls);
        match check(mac, &model, &calls, 1_000_000).unwrap() {
            Linearized::Yes { order } => {
                assert!(want, "{calls:#?}");
                yes += 1;
                let taken: HashSet<usize> = order.iter().map(|(c, _)| *c).collect();
                assert_eq!(taken.len(), order.len());
            }
            Linearized::No {
                culprit, prefix, ..
            } => {
                assert!(!want, "{calls:#?}");
                no += 1;
                // The reported prefix fails by itself, and only once the culprit returned.
                let cut = calls[culprit].end;
                let known = |t: u64, inclusive: bool| -> Vec<Call> {
                    prefix
                        .iter()
                        .map(|&i| calls[i].clone())
                        .map(|c| {
                            let returned = c.end < t || (inclusive && c.end == t);
                            if returned || c.action.is_none() {
                                c
                            } else {
                                Call {
                                    outcome: Outcome::Unknown,
                                    observed: BTreeMap::new(),
                                    ..c
                                }
                            }
                        })
                        .filter(|c| c.action.is_some() || c.end < t || (inclusive && c.end == t))
                        .collect()
                };
                assert!(!brute_force(mac, &model, &known(cut, true)), "{calls:#?}");
                assert!(brute_force(mac, &model, &known(cut, false)), "{calls:#?}");
            }
            Linearized::Undecided { .. } => panic!("over budget"),
        }
    }
    assert!(yes > 500 && no > 500, "unbalanced sample: {yes} / {no}");
}

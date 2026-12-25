//! End-to-end tests for the formal layer: `meta verify`, conformance through
//! `bind`, the derived artifacts, and the architecture and JSON checks.

mod common;

use common::Repo;

fn example(name: &str) -> String {
    example_in("escrow", name)
}

fn example_in(dir: &str, name: &str) -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(dir)
        .join(name);
    std::fs::read_to_string(p).unwrap()
}

/// The escrow showcase, committed into a fresh repository.
fn escrow() -> Repo {
    let r = Repo::new();
    r.write("escrow.meta", &example("escrow.meta"))
        .write("escrow.py", &example("escrow.py"));
    r.commit();
    r
}

#[test]
fn verify_proves_the_escrow_showcase() {
    let r = escrow();
    let out = r.meta(&["verify", "escrow.meta"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    let s = out.stdout();
    assert!(s.contains("decision fee"), "{s}");
    assert!(s.contains("complete and disjoint"), "{s}");
    assert!(
        s.contains(
            "1 invariant, 2 transition rules, 1 liveness property + deadlock freedom proved over the full state space"
        ),
        "{s}"
    );
    assert!(s.contains("law FeeNeverExceedsAmount"), "{s}");
    assert!(s.contains("SPEC VERIFIED"), "{s}");
}

#[test]
fn verify_json_is_a_machine_readable_certificate() {
    let r = escrow();
    let out = r.meta(&["verify", "escrow.meta", "--format", "json"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    let v: serde_json::Value = serde_json::from_str(&out.stdout()).unwrap();
    assert_eq!(v["verified"], true);
    assert_eq!(v["proof"]["machines"][0]["name"], "Escrow");
    assert_eq!(v["proof"]["machines"][0]["exhaustive"], true);
    assert_eq!(v["proof"]["decisions"][0]["name"], "fee");
}

#[test]
fn verify_finds_the_missing_row_of_a_decision_table() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"type Role = Guest | Member | Admin
spec rbac {
  decision allow(role: Role, mfa: Bool) -> Bool {
    | role   | mfa  | -> | allow |
    | Guest  | _    | -> | false |
    | Member | _    | -> | true  |
    | Admin  | true | -> | true  |
  }
}
"#,
    );
    let out = r.meta(&["verify"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    let e = out.stdout();
    assert!(e.contains("error[E0510]"), "{e}");
    assert!(e.contains("role: Admin, mfa: false"), "{e}");
}

#[test]
fn verify_finds_overlapping_rows_that_disagree() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"type Role = Guest | Admin
spec rbac {
  decision allow(role: Role, suspended: Bool) -> Bool {
    | role  | suspended | -> | allow |
    | _     | true      | -> | false |
    | Guest | false     | -> | false |
    | Admin | _         | -> | true  |
  }
}
"#,
    );
    let out = r.meta(&["verify"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    let e = out.stdout();
    assert!(e.contains("error[E0511]"), "{e}");
    assert!(e.contains("role: Admin, suspended: true"), "{e}");
}

#[test]
fn verify_prints_the_shortest_counterexample_for_a_broken_invariant() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"type Light = Red | Green | Yellow
spec traffic {
  machine Crossing {
    state {
      car: Light,
      walk: Bool,
    }

    init {
      car: Red,
      walk: false,
    }

    invariant NoCarsOnWalk {
      not (walk and car == Green)
    }

    action go() {
      require car == Red
      step {
        car = Green
      }
    }

    action stop() {
      require car == Green
      step {
        car = Red
      }
    }

    action press() {
      require not walk
      step {
        walk = true
      }
    }
  }
}
"#,
    );
    let out = r.meta(&["verify"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    let e = out.stdout();
    assert!(e.contains("error[E0534]"), "{e}");
    assert!(e.contains("NoCarsOnWalk"), "{e}");
    assert!(e.contains("2 transition(s)"), "{e}");
}

#[test]
fn verify_catches_a_refinement_overflow_after_several_steps() {
    let r = escrow();
    let spec = example("escrow.meta").replace(
        "      action dispute() {",
        "      action top_up(amount: Int where self in [100, 2_500]) {
        require status == Funded
        step {
          held = held + amount
        }
      }

      action dispute() {",
    );
    r.write("escrow.meta", &spec);
    let out = r.meta(&["verify", "escrow.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    let e = out.stdout();
    assert!(e.contains("error[E0532]"), "{e}");
    assert!(e.contains("held = held + amount"), "{e}");
    assert!(e.contains("5 transition(s)"), "{e}");
    assert!(e.contains("{ held: 10100, status: Funded }"), "{e}");
}

#[test]
fn ensure_sees_the_post_state_and_old_sees_the_pre_state() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"spec counter {
  machine Counter {
    state {
      n: Int where self >= 0 and self <= 3,
    }

    init {
      n: 0,
    }

    action inc() {
      require n < 3
      step {
        n = n + 1
      }
      ensure n == old.n + 1
    }
  }
}
"#,
    );
    let ok = r.meta(&["verify"]);
    assert_eq!(ok.code(), 0, "{}", ok.all());

    let spec = std::fs::read_to_string(r.path().join("gate.meta"))
        .unwrap()
        .replace("ensure n == old.n + 1", "ensure n == old.n + 2");
    r.write("gate.meta", &spec);
    let bad = r.meta(&["verify"]);
    assert_eq!(bad.code(), 2, "{}", bad.all());
    assert!(bad.stdout().contains("error[E0533]"), "{}", bad.all());
}

#[test]
fn law_can_call_a_decision_table_and_finds_the_boundary() {
    let r = escrow();
    let spec = example("escrow.meta").replace("fee(p, a) <= a", "fee(p, a) <= a / 30");
    r.write("escrow.meta", &spec);
    let out = r.meta(&["verify", "escrow.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    let e = out.stdout();
    assert!(e.contains("error[E0506]"), "{e}");
    assert!(e.contains("p = Free, a = 1000"), "{e}");
}

#[test]
fn check_drives_the_implementation_through_bind_json() {
    let r = escrow();
    let out = r.meta(&["check", "escrow.meta"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    let s = out.stdout();
    assert!(s.contains("GATE PASSED"), "{s}");
    assert!(s.contains("FEE-001"), "{s}");
    assert!(s.contains("ESC-001"), "{s}");
}

#[test]
fn conformance_failures_shrink_to_a_minimal_trace() {
    let r = escrow();
    let out = r.meta_env(
        &["check", "escrow.meta", "--format", "agent"],
        &[("ESCROW_BUG", "1")],
    );
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(s.contains("QUALITY GATE FAILED"), "{s}");
    assert!(
        s.contains("accepted `release()` although `require status == Funded` is false"),
        "{s}"
    );
    // init + deposit + dispute + release: nothing else survives shrinking.
    let trace: Vec<&str> = s.lines().filter(|l| l.contains("| ")).collect();
    assert!(
        trace.iter().any(|l| l.contains("1. deposit(amount: 100)")),
        "{s}"
    );
    assert!(trace.iter().any(|l| l.contains("2. dispute()")), "{s}");
    assert!(trace.iter().any(|l| l.contains("3. release()")), "{s}");
    assert!(!trace.iter().any(|l| l.contains("4. ")), "{s}");
}

#[test]
fn decision_conformance_reports_the_wrong_row() {
    let r = escrow();
    let py =
        example("escrow.py").replace("0 if amount < 1_000 else 50", "0 if amount < 999 else 50");
    r.write("escrow.py", &py);
    let out = r.meta(&["check", "escrow.meta"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(
        s.contains("`fee` row 1: (plan: Free, amount: 999) expected `0`, got `50`"),
        "{s}"
    );
}

#[test]
fn compile_emits_tla_smt2_markdown_and_agent_prompt() {
    let r = escrow();
    let tla = r.meta(&["compile", "escrow.meta", "--emit", "tla"]);
    assert_eq!(tla.code(), 0, "{}", tla.all());
    let t = tla.stdout();
    assert!(t.contains("---- MODULE"), "{t}");
    assert!(t.contains("Conservation =="), "{t}");
    assert!(t.contains("ASSUME FeeNeverExceedsAmount"), "{t}");

    let smt = r.meta(&["compile", "escrow.meta", "--emit", "smt2"]);
    assert_eq!(smt.code(), 0, "{}", smt.all());
    assert!(smt.stdout().contains("(check-sat)"), "{}", smt.all());

    let md = r.meta(&["compile", "escrow.meta", "--emit", "markdown"]);
    assert_eq!(md.code(), 0, "{}", md.all());
    let m = md.stdout();
    assert!(m.contains("stateDiagram-v2"), "{m}");
    assert!(m.contains("| `plan` | `amount` |"), "{m}");

    let prompt = r.meta(&["compile", "escrow.meta", "--emit", "agent-prompt"]);
    assert_eq!(prompt.code(), 0, "{}", prompt.all());
    assert!(prompt.stdout().contains("Escrow"), "{}", prompt.all());
}

#[test]
fn exporters_translate_match_and_skip_what_they_cannot_encode() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"type Tier = Free | Pro | Team
fn price(t: Tier, n: Int) -> Int = match t { Free => 0, Pro => 12 * n, Team => 10 * n }
fn bonus(o: Option<Int>) -> Int = unwrap_or(o, 0)
spec s {
  law Monotone { forall t in Tier, a in 1..=5, b in 1..=5: a <= b implies price(t, a) <= price(t, b) }
  law UsesBonus { forall n in 0..=3: bonus(Some(n)) >= 0 }
  law Strings { forall n in 0..=3: len("abc") >= n }
}
"#,
    );
    let smt = r.meta(&["compile", "gate.meta", "--emit", "smt2"]);
    assert_eq!(smt.code(), 0, "{}", smt.all());
    let s = smt.stdout();
    assert!(
        s.contains("(define-fun price") && s.contains("(ite (= match_value Free)"),
        "{s}"
    );
    assert!(s.contains("; `bonus` not translated"), "{s}");
    assert!(
        s.contains("; skipped: uses `bonus`"),
        "a law calling an untranslated fn is skipped:\n{s}"
    );
    assert!(s.contains("; skipped: ") && s.contains("`len`"), "{s}");
    assert!(
        !s.contains("(assert true)"),
        "nothing may be approximated as true:\n{s}"
    );

    let tla = r.meta(&["compile", "gate.meta", "--emit", "tla"]);
    assert_eq!(tla.code(), 0, "{}", tla.all());
    let t = tla.stdout();
    assert!(
        t.contains("price(t, n) == (LET match_value == t IN CASE"),
        "{t}"
    );
    assert!(t.contains("ASSUME Monotone"), "{t}");
    assert!(
        t.contains("\\* law UsesBonus not translated: uses `bonus`"),
        "{t}"
    );
    assert!(!t.contains("ASSUME UsesBonus"), "{t}");
}

#[test]
fn layers_and_cycles_are_enforced() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"spec arch {
  req ARCH "Layers only depend downwards and imports are acyclic" {
    layers ["src/domain/**", "src/app/**", "src/infra/**"]
    files "src/**/*.ts" must have acyclic imports
  }
}
"#,
    )
    .write("src/domain/order.ts", "import { db } from '../infra/db'\n")
    .write("src/app/a.ts", "import { b } from './b'\n")
    .write("src/app/b.ts", "import { a } from './a'\n")
    .write("src/infra/db.ts", "export const db = 1\n");
    r.commit();
    let out = r.meta(&["check"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(s.contains("src/domain/order.ts:1"), "{s}");
    assert!(s.contains("src/app/a.ts"), "{s}");
    assert!(s.contains("cycle"), "{s}");
}

#[test]
fn json_rules_check_structured_files() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"spec pkg {
  req PKG "package.json keeps its contract" {
    json "package.json" {
      ".scripts.test" exists
      ".private" == true
      ".engines.node" contains ">=20"
    }
  }
}
"#,
    )
    .write(
        "package.json",
        r#"{ "private": false, "scripts": { "test": "vitest" }, "engines": { "node": ">=18" } }"#,
    );
    r.commit();
    let out = r.meta(&["check"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(s.contains(".private"), "{s}");
    assert!(s.contains(".engines.node"), "{s}");
    assert!(!s.contains(".scripts.test\" exists"), "{s}");
}

#[test]
fn sarif_output_is_valid_sarif_2_1_0() {
    let r = escrow();
    let out = r.meta_env(
        &["check", "escrow.meta", "--format", "sarif"],
        &[("ESCROW_BUG", "1")],
    );
    assert_eq!(out.code(), 1, "{}", out.all());
    let v: serde_json::Value = serde_json::from_str(&out.stdout()).unwrap();
    assert_eq!(v["version"], "2.1.0");
    assert!(!v["runs"][0]["results"].as_array().unwrap().is_empty());
}

#[test]
fn every_diagnostic_code_is_documented() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let docs = std::fs::read_to_string(root.join("docs/diagnostics.md")).unwrap();
    let code = regex::Regex::new(r#""([EW]\d{4})""#).unwrap();
    let mut missing = std::collections::BTreeSet::new();
    let mut stack = vec![root.join("src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "rs") && !p.ends_with("tests.rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for c in code.captures_iter(&text) {
                    if !docs.contains(&format!("| {} |", &c[1])) {
                        missing.insert(c[1].to_string());
                    }
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "undocumented in docs/diagnostics.md: {missing:?}"
    );
}

#[test]
fn verify_checks_every_interleaving_and_crash_of_the_inventory() {
    let r = Repo::new();
    r.write("shop.meta", &example_in("concurrency", "inventory.meta"));
    let out = r.meta(&["verify", "shop.meta"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    let s = out.stdout();
    assert!(s.contains("(2 threads, crashes)"), "{s}");
    assert!(
        s.contains("1 liveness property, no stuck threads proved over the full state space"),
        "{s}"
    );
    assert!(s.contains("1 reachability goal witnessed"), "{s}");

    // The classic check-then-act race.
    let racy = example_in("concurrency", "inventory.meta")
        .replace(
            "        step reserve {\n          stock = stock - 1\n          held = held + 1\n        }",
            "        step reserve {\n          await stock > 0\n        }",
        )
        .replace(
            "        step commit {\n          held = held - 1",
            "        step commit {\n          stock = stock - 1",
        );
    r.write("shop.meta", &racy);
    let out = r.meta(&["verify", "shop.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    let e = out.stdout();
    assert!(e.contains("error[E0532]"), "{e}");
    assert!(e.contains("2× checkout() at commit"), "{e}");
    assert!(e.contains("{ held: 0, sold: 2, stock: -1 }"), "{e}");
}

#[test]
fn verify_prints_a_lasso_when_a_liveness_property_fails() {
    let r = Repo::new();
    let spec = example_in("concurrency", "inventory.meta")
        .replace("      fair action expire()", "      action expire()");
    r.write("shop.meta", &spec);
    let out = r.meta(&["verify", "shop.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    let e = out.stdout();
    assert!(e.contains("error[E0540]"), "{e}");
    assert!(e.contains("HeldUnitsComeBack"), "{e}");
    assert!(e.contains("checkout() crashes before `charge`"), "{e}");
    assert!(e.contains("stays in state 2 forever"), "{e}");
    assert!(
        e.contains("`expire` could leave the loop but is not `fair`"),
        "{e}"
    );
}

#[test]
fn verify_names_the_blocked_steps_of_a_deadlock() {
    let r = Repo::new();
    let spec = example_in("concurrency", "transfers.meta")
        .replace(
            "          await not contains(locked, A)\n          locked = insert(locked, A)",
            "          await not contains(locked, from)\n          locked = insert(locked, from)",
        )
        .replace(
            "          await not contains(locked, B)\n          locked = insert(locked, B)",
            "          await not contains(locked, other(from))\n          locked = insert(locked, other(from))",
        );
    r.write("bank.meta", &spec);
    let out = r.meta(&["verify", "bank.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    let e = out.stdout();
    assert!(e.contains("error[E0535]"), "{e}");
    assert!(e.contains("2 running threads can never continue"), "{e}");
    assert!(
        e.contains("transfer(from: A) is blocked at `lock_second`"),
        "{e}"
    );
    assert!(
        e.contains("transfer(from: B) is blocked at `lock_second`"),
        "{e}"
    );
}

#[test]
fn conformance_tests_a_multi_step_action_in_its_sequential_view() {
    let r = Repo::new();
    r.write("shop.meta", &example_in("concurrency", "inventory.meta"))
        .write("inventory.py", &example_in("concurrency", "inventory.py"));
    r.commit();
    let out = r.meta(&["check", "shop.meta"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    let out = r.meta_env(&["check", "shop.meta"], &[("INVENTORY_BUG", "1")]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let e = out.stdout();
    assert!(
        e.contains("accepted `checkout()` although `require stock > 0` is false"),
        "{e}"
    );
}

#[test]
fn emit_tla_states_fairness_faults_and_temporal_properties() {
    let r = Repo::new();
    r.write("jobs.meta", &example_in("concurrency", "retries.meta"));
    let out = r.meta(&["compile", "jobs.meta", "--emit", "tla"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    let t = out.stdout();
    assert!(t.contains("/\\ WF_vars(start)"), "{t}");
    assert!(t.contains("/\\ WF_vars(succeed)"), "{t}");
    assert!(t.contains("FaultsStop == <>[][~((crash))]_vars"), "{t}");
    assert!(
        t.contains("Completes == FaultsStop => <>((job = \"Done\"))"),
        "{t}"
    );
    assert!(
        t.contains("AttemptsNeverReset == [][(attempts' >= attempts)]_vars"),
        "{t}"
    );
    assert!(
        t.contains("PROPERTIES Completes StaysDone AttemptsNeverReset"),
        "{t}"
    );

    // Machines with multi-step actions are left out, never approximated.
    r.write("shop.meta", &example_in("concurrency", "inventory.meta"));
    let out = r.meta(&["compile", "shop.meta", "--emit", "tla"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    assert!(
        out.stdout().contains("machine Shop not translated"),
        "{}",
        out.stdout()
    );
}

#[test]
fn emit_dot_draws_the_explored_state_graph() {
    let r = Repo::new();
    r.write("shop.meta", &example_in("concurrency", "inventory.meta"));
    let out = r.meta(&["compile", "shop.meta", "--emit", "dot"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    let d = out.stdout();
    assert!(d.contains("digraph Shop {"), "{d}");
    assert!(d.contains("start -> s0;"), "{d}");
    assert!(d.contains("[label=\"checkout().reserve\"]"), "{d}");
    assert!(d.contains("style=dashed, color=firebrick"), "{d}");
}

#[test]
fn ltl_until_unless_nested_and_possibly_catch_loopholes() {
    let r = Repo::new();
    // Buggy version: upgrading a Basic ticket to Flex allows refunding it,
    // violating `always (tier == Basic implies always not refunded)`.
    r.write(
        "ticket.meta",
        r#"
type Tier = Unbooked | Basic | Flex
spec s {
  machine Ticket {
    state { tier: Tier, booked: Bool, refunded: Bool }
    init { tier: Unbooked, booked: false, refunded: false }
    property BasicNeverRefunded {
      always (tier == Basic implies always not refunded)
    }
    action buy_basic() {
      require not booked
      step { tier = Basic  booked = true }
    }
    action upgrade() {
      require booked and tier == Basic and not refunded
      step { tier = Flex }
    }
    action refund() {
      require booked and tier == Flex and not refunded
      step { refunded = true }
    }
    verify { deadlocks false }
  }
}
"#,
    );
    let out = r.meta(&["verify", "ticket.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    assert!(out.all().contains("E0540"), "{}", out.all());
    assert!(out.all().contains("buy_basic()"), "{}", out.all());
    assert!(out.all().contains("upgrade()"), "{}", out.all());
    assert!(out.all().contains("refund()"), "{}", out.all());

    // `possibly` cannot wrap linear temporal operators (E0528).
    r.write(
        "bad_possibly.meta",
        r#"
spec s {
  machine M {
    state { x: Int where self in 0..=1 }
    init { x: 0 }
    property Bad { possibly always x == 0 }
    action tick() { step { x = 1 - x } }
  }
}
"#,
    );
    let out = r.meta(&["verify", "bad_possibly.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    assert!(out.all().contains("E0528"), "{}", out.all());

    // Passing `until`, `unless`, `possibly`, and `assume`.
    r.write(
        "ok_ltl.meta",
        r#"
spec s {
  machine Trash {
    state { items: Int where self in 0..=2 }
    init { items: 0 }
    property CanEmpty { always possibly items == 0 }
    property BoundedUntilEmpty { (items <= 2) unless (items == 0) }
    property EmptiesWhenDeletesStop assume { fault delete, fair restore } {
      eventually always items == 0
    }
    action delete() {
      require items < 2
      step { items = items + 1 }
    }
    action restore() {
      require items > 0
      step { items = items - 1 }
    }
  }
}
"#,
    );
    let out = r.meta(&["verify", "ok_ltl.meta"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    assert!(
        out.stdout().contains("3 liveness properties"),
        "{}",
        out.stdout()
    );

    // Invalid `assume` action name reports E0527.
    r.write(
        "bad_assume.meta",
        r#"
spec s {
  machine M {
    state { x: Int where self in 0..=1 }
    init { x: 0 }
    property P assume { fair ghost } { eventually x == 1 }
    action go() { step { x = 1 } }
  }
}
"#,
    );
    let out = r.meta(&["verify", "bad_assume.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    assert!(out.all().contains("E0527"), "{}", out.all());
}

#[test]
fn enabled_query_and_choose_branching_work() {
    let r = Repo::new();
    r.write(
        "queue.meta",
        r#"
type Msg = M1 | M2
spec s {
  machine Queue {
    state {
      inbox: Set<Msg>,
      delivered: Set<Msg>,
    }
    init {
      inbox: {M1, M2},
      delivered: {},
    }
    terminal { is_empty(inbox) }
    invariant DeliverAlwaysEnabled {
      (not is_empty(inbox)) implies enabled(deliver)
    }
    reachable AllDelivered {
      len(delivered) == 2
    }
    fair action deliver() {
      require not is_empty(inbox)
      step {
        choose m in inbox
        inbox = remove(inbox, m)
        delivered = insert(delivered, m)
      }
    }
  }
}
"#,
    );
    let out = r.meta(&["verify", "queue.meta"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    assert!(out.stdout().contains("4 states"), "{}", out.stdout());
}

#[test]
fn symmetric_enum_reduces_state_space_and_warns_when_broken() {
    let r = Repo::new();
    let body = r#"
spec s {
  machine Locks {
    state {
      held: Map<Node, Bool>,
    }
    init {
      held: {=>},
    }
    action acquire(n: Node) {
      require not get_or(held, n, false)
      step { held = put(held, n, true) }
    }
    action release(n: Node) {
      require get_or(held, n, false)
      step { held = remove(held, n) }
    }
  }
}
"#;
    // Without symmetry: 2^3 = 8 states.
    r.write("plain.meta", &format!("type Node = N1 | N2 | N3\n{body}"));
    let plain = r.meta(&["verify", "plain.meta"]);
    assert_eq!(plain.code(), 0, "{}", plain.all());
    assert!(plain.stdout().contains("8 states"), "{}", plain.stdout());

    // With symmetry: only 4 canonical states (0, 1, 2, 3 held)!
    r.write(
        "sym.meta",
        &format!("symmetric type Node = N1 | N2 | N3\n{body}"),
    );
    let sym = r.meta(&["verify", "sym.meta"]);
    assert_eq!(sym.code(), 0, "{}", sym.all());
    assert!(sym.stdout().contains("4 states"), "{}", sym.stdout());
    assert!(
        sym.stdout().contains("[symmetry reduced]"),
        "{}",
        sym.stdout()
    );

    // Referencing literal `N1` emits W0545 and falls back to full 8 states.
    r.write(
        "broken_sym.meta",
        r#"
symmetric type Node = N1 | N2 | N3
spec s {
  machine Locks {
    state { held: Set<Node> }
    init { held: {N1} }
    action acquire(n: Node) {
      require not contains(held, n)
      step { held = insert(held, n) }
    }
    action release(n: Node) {
      require contains(held, n)
      step { held = remove(held, n) }
    }
  }
}
"#,
    );
    let broken = r.meta(&["verify", "broken_sym.meta"]);
    assert_eq!(broken.code(), 0, "{}", broken.all());
    assert!(broken.all().contains("W0545"), "{}", broken.all());
    assert!(broken.stdout().contains("8 states"), "{}", broken.stdout());
}

#[test]
fn ephemeral_state_resets_on_node_crash() {
    let r = Repo::new();
    r.write(
        "cache_bug.meta",
        r#"
spec s {
  machine Cache {
    state {
      disk: Int where self in 0..=1,
      ephemeral mem: Int where self in 0..=1,
    }
    init { disk: 0, mem: 0 }
    invariant AlwaysWarm { disk == 1 implies mem == 1 }
    action write() {
      require disk == 0
      step { disk = 1  mem = 1 }
    }
    verify { crashes true }
  }
}
"#,
    );
    let out = r.meta(&["verify", "cache_bug.meta"]);
    assert_eq!(out.code(), 2, "{}", out.all());
    assert!(out.all().contains("E0534"), "{}", out.all());
    assert!(out.all().contains("node crashes"), "{}", out.all());
}

#[test]
fn markov_chain_verifies_and_catches_sla_violation() {
    let r = Repo::new();
    r.write("sla.meta", &example_in("performance", "payment_sla.meta"));
    let ok = r.meta(&["verify", "sla.meta"]);
    assert_eq!(ok.code(), 0, "{}", ok.all());
    assert!(ok.stdout().contains("mean 57.04"), "{}", ok.stdout());
    assert!(
        ok.stdout().contains("6 quantitative bounds proved"),
        "{}",
        ok.stdout()
    );

    // Tightening SLA above actual 99.2% must fail with E0542.
    let tighter = example_in("performance", "payment_sla.meta").replace(
        "expect prob(status == Succeeded) >= 99%",
        "expect prob(status == Succeeded) >= 0.999",
    );
    r.write("sla_fail.meta", &tighter);
    let bad = r.meta(&["verify", "sla_fail.meta"]);
    assert_eq!(bad.code(), 2, "{}", bad.all());
    assert!(bad.all().contains("E0542"), "{}", bad.all());
    assert!(bad.all().contains("0.9920"), "{}", bad.all());
}

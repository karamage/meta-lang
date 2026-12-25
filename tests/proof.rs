//! End-to-end tests for the checks of the checks: `meta mutate`,
//! `meta linearize`, and the limits that only go down.

mod common;

use common::Repo;

fn example(rel: &str) -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("examples")
        .join(rel);
    std::fs::read_to_string(p).unwrap()
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

#[test]
fn mutate_finds_the_claim_that_is_missing() {
    let r = Repo::new();
    let spec = example("escrow/escrow.meta");
    // Without this rule the escrow still verifies, whatever its title promises.
    let rule = "old.status == Disputed implies status in [Disputed, Refunded]";
    assert!(spec.contains(rule));
    r.write("whole.meta", &spec)
        .write("gap.meta", &spec.replace(rule, "held >= 0"));
    assert_eq!(r.meta(&["verify", "gap.meta"]).code(), 0);

    let out = r.meta(&["mutate", "gap.meta", "--target", "Escrow"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(s.contains("SURVIVED Escrow release require"), "{s}");
    assert!(
        s.contains("after deposit(amount: 100), dispute(), release() reaches"),
        "{s}"
    );

    let out = r.meta(&[
        "mutate",
        "whole.meta",
        "--target",
        "Escrow",
        "--format",
        "json",
    ]);
    let v = json(&out.stdout());
    assert_eq!(out.code(), 0, "{}", out.all());
    assert_eq!(v["schema"], "meta-mutation/v1");
    assert_eq!(v["survived"], 0, "{v:#}");

    // The whole file stays below 100% because the fee amounts are data.
    assert_eq!(r.meta(&["mutate", "whole.meta"]).code(), 1);
    let out = r.meta(&["mutate", "whole.meta", "--min-score", "95"]);
    assert_eq!(out.code(), 0, "{}", out.all());
}

#[test]
fn mutate_refuses_what_it_cannot_judge() {
    let r = Repo::new();
    r.write("bad.meta", "spec s {\n  law L { 1 == 2 }\n}\n")
        .write("gate.meta", "spec s {\n  file \"a\" exists\n}\n");
    assert_eq!(r.meta(&["mutate", "bad.meta"]).code(), 2);
    let out = r.meta(&["mutate", "gate.meta"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    assert!(out.stdout().contains("nothing was tested"), "{}", out.all());
    let out = r.meta(&["mutate", "gate.meta", "--target", "Nope"]);
    assert_eq!(out.code(), 2, "{}", out.all());
}

#[test]
fn linearize_accepts_the_locked_shop_and_names_the_oversold_unit() {
    let r = Repo::new();
    r.write("shop.meta", &example("linearizability/shop.meta"))
        .write("shop.py", &example("linearizability/shop.py"))
        .write("oversold.jsonl", &example("linearizability/oversold.jsonl"));

    let out = r.meta(&["linearize", "shop.meta", "oversold.jsonl"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(
        s.contains("no order of the calls explains line 7 (process dan)"),
        "{s}"
    );
    assert!(
        s.contains("`require stock > 0` is false, but `buy` was accepted"),
        "{s}"
    );

    let out = r.meta(&[
        "linearize",
        "shop.meta",
        "oversold.jsonl",
        "--format",
        "json",
    ]);
    let v = json(&out.stdout());
    assert_eq!(v["linearizable"], false);
    assert_eq!(v["culprit"]["line"], 7);

    // Real threads behind a lock.
    let run = std::process::Command::new("python3")
        .args(["shop.py", "--seed", "3"])
        .current_dir(r.path())
        .output()
        .unwrap();
    let history = String::from_utf8(run.stdout).unwrap();
    assert_eq!(history.lines().count(), 200);
    let out = r.meta_stdin(&["linearize", "shop.meta", "-"], Some(&history));
    assert_eq!(out.code(), 0, "{}", out.all());

    // Undecided and unreadable are errors, not verdicts.
    let out = r.meta_stdin(
        &["linearize", "shop.meta", "-", "--max-configs", "1"],
        Some(&history),
    );
    assert_eq!(out.code(), 2, "{}", out.all());
    let out = r.meta_stdin(&["linearize", "shop.meta", "-"], Some(""));
    assert_eq!(out.code(), 2, "{}", out.all());
    assert!(out.stderr().contains("no calls"), "{}", out.all());

    // Agreeing with a spec that is itself wrong means nothing.
    let broken = example("linearizability/shop.meta").replace("stock + sold == 3", "sold == 0");
    r.write("broken.meta", &broken);
    let out = r.meta(&["linearize", "broken.meta", "oversold.jsonl"]);
    assert_eq!(out.code(), 2, "{}", out.all());
}

const DEBT: &str = r#"spec s {
  tier standard
  files "src/**" must contain "TODO" at most 2 times
  files "**/*.md" must have live links
  files "AGENTS.md" must have at most 40 bytes
}
"#;

#[test]
fn debt_can_shrink_but_not_grow_and_docs_cannot_rot() {
    let r = Repo::new();
    r.write("gate.meta", DEBT)
        .write("src/a.txt", "TODO one\n")
        .write("src/b.txt", "TODO two\n")
        .write("AGENTS.md", "See [a](src/a.txt#L1).\n");
    r.commit();
    let check = || r.meta(&["check", "--format", "agent"]);
    assert_eq!(check().code(), 0, "{}", check().all());

    r.write("src/b.txt", "TODO two\nTODO three\n");
    let out = check();
    assert_eq!(out.code(), 1, "{}", out.all());
    assert!(
        out.stdout().contains("3 matches (limit 2): 1 too many"),
        "{}",
        out.all()
    );

    r.write("src/b.txt", "done\n");
    let out = r.meta(&["check", "--format", "json"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    assert!(
        out.stdout()
            .contains("lower the limit to 1 to keep the gain"),
        "{}",
        out.all()
    );

    std::fs::remove_file(r.path().join("src/a.txt")).unwrap();
    let out = check();
    assert_eq!(out.code(), 1, "{}", out.all());
    assert!(
        out.stdout().contains("`src/a.txt` does not exist"),
        "{}",
        out.all()
    );

    r.write("src/a.txt", "x\n")
        .write("AGENTS.md", &"word ".repeat(20));
    let out = check();
    assert_eq!(out.code(), 1, "{}", out.all());
    assert!(
        out.stdout().contains("has 100 bytes (limit 40)"),
        "{}",
        out.all()
    );
}

//! One spec, several implementations: the same generated vectors and traces
//! are run against each, and each is judged against the model on its own,
//! never against another implementation's output.

mod common;

use common::Repo;

fn escrow(name: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples/escrow")
            .join(name),
    )
    .unwrap()
}

/// The spec bound to `impl_file` instead of `escrow.py`: vectors and traces
/// come from the model, so every implementation receives the same ones.
fn spec_for(impl_file: &str) -> String {
    escrow("escrow.meta").replace("python3 escrow.py", &format!("python3 {impl_file}"))
}

/// The reference implementation, a mutant with one changed result, and an
/// independently written implementation with the same mistake.
fn repo() -> Repo {
    let reference = escrow("escrow.py");
    let refund_keeps_funds = reference.replace(
        "self.status, self.held = \"Refunded\", 0",
        "self.status, self.held = \"Refunded\", self.held",
    );
    assert_ne!(reference, refund_keeps_funds);
    // Same bug, different code: refund only flips the status.
    let rewritten = reference.replace(
        "    def refund(self):\n        if self.status not in (\"Funded\", \"Disputed\"):\n            raise Rejected(\"nothing to refund\")\n        self.status, self.held = \"Refunded\", 0\n",
        "    def refund(self):\n        if self.status == \"Funded\" or self.status == \"Disputed\":\n            self.status = \"Refunded\"\n            return\n        raise Rejected(\"nothing to refund\")\n",
    );
    assert_ne!(reference, rewritten);
    let r = Repo::new();
    r.write("escrow.py", &reference)
        .write("mutant.py", &refund_keeps_funds)
        .write("rewritten.py", &rewritten)
        .write(
            "fee_mutant.py",
            &reference.replace("amount < 1_000", "amount <= 1_000"),
        );
    for (spec, imp) in [
        ("reference.meta", "escrow.py"),
        ("mutant.meta", "mutant.py"),
        ("rewritten.meta", "rewritten.py"),
        ("fee_mutant.meta", "fee_mutant.py"),
    ] {
        r.write(spec, &spec_for(imp));
    }
    r.commit();
    r
}

#[test]
fn each_implementation_is_judged_against_the_model() {
    let r = repo();
    let ok = r.meta(&["check", "reference.meta", "--format", "agent"]);
    assert_eq!(ok.code(), 0, "{}", ok.all());

    // The one-line mutant and the rewrite share a bug: both are caught, on
    // the same shrunk trace, without comparing them to each other.
    let mut failing = Vec::new();
    for spec in ["mutant.meta", "rewritten.meta"] {
        let out = r.meta(&["check", spec, "--format", "agent"]);
        assert_eq!(out.code(), 1, "{spec}: {}", out.all());
        let s = out.stdout();
        assert!(s.contains("diverged from the spec"), "{spec}: {s}");
        assert!(s.contains("refund()"), "{spec}: {s}");
        let trace = s
            .split("on trace `")
            .nth(1)
            .and_then(|t| t.split('`').next())
            .unwrap_or_else(|| panic!("{spec}: no trace label in {s}"))
            .to_string();
        failing.push(trace);
    }
    assert_eq!(failing[0], failing[1], "{failing:?}");
}

#[test]
fn a_saved_failure_replays_offline_to_the_same_divergence() {
    let r = repo();
    for spec in ["mutant.meta", "rewritten.meta"] {
        let log = format!("{spec}.log.json");
        let out = r.meta(&["check", spec, "--format", "agent", "--save-failure", &log]);
        assert_eq!(out.code(), 1, "{}", out.all());
        let step = out
            .stdout()
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("- ")
                    .and_then(|l| l.split("step ").nth(1))
            })
            .map(|l| {
                l.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            })
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| panic!("no failing step in {}", out.stdout()));

        let replay = r.meta(&["trace", spec, "--validate-log", &log]);
        assert_eq!(replay.code(), 1, "{}", replay.all());
        let text = replay.stdout();
        assert!(
            text.contains(&format!("diverged from the spec at step {step}")),
            "{spec}: check failed at step {step}, offline replay said:\n{text}"
        );
        assert!(text.contains("refund()"), "{text}");
    }
}

#[test]
fn a_hand_computed_fee_catches_the_boundary_mutant() {
    // fee(Free, 999) = 0 and fee(Free, 1000) = 50, from the table by hand.
    let r = repo();
    let out = r.meta(&["check", "fee_mutant.meta", "--format", "agent"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(
        s.contains("(plan: Free, amount: 1000) expected `50`, got `0`"),
        "{s}"
    );
    assert!(s.contains("1 of 24 decision vectors failed"), "{s}");
}

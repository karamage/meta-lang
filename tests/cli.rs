//! End-to-end tests: real git repositories, the real `meta` binary.

use std::path::{Path, PathBuf};
use std::process::Command;

mod common;

use common::Repo;

const SLUGIFY: &str = r#"#!/bin/sh
[ -z "$1" ] && { echo "error: empty input" >&2; exit 1; }
printf '%s\n' "$1" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9]+/-/g; s/^-+|-+$//g'
"#;

const GATE: &str = r#"spec demo {
  protect "tests/acceptance/**"

  req SLUG-001 "slugify makes URL slugs" {
    trace "tests/**"
    cases "sh slugify.sh {input}" timeout 10s {
      | input         | stdout        | exit    |
      | "Hello World" | "hello-world" | 0       |
      | ""            | _             | nonzero |
    }
    forall s in string(1, 12, "alnum") {
      runs 25
      run "sh slugify.sh {s}" timeout 10s
        expect stdout matches /^[a-z0-9-]+\n$/
    }
  }

  req ARCH-001 "domain is independent of infra" {
    files "src/domain/**" must not import "src/infra/**"
  }

  req HYGIENE-001 "no escape hatches" {
    added lines in "src/**" must not contain ESCAPE_HATCHES
  }
}
"#;

fn demo() -> Repo {
    let r = Repo::new();
    r.write("gate.meta", GATE)
        .write("slugify.sh", SLUGIFY)
        .write("src/domain/order.ts", "export const order = 1\n")
        .write("src/infra/db.ts", "export const db = 1\n")
        .write(
            "tests/acceptance/slug.test.ts",
            "test('SLUG-001: slugs', () => {})\n",
        );
    r.commit();
    r
}

#[test]
fn passing_gate_exits_zero() {
    let r = demo();
    let out = r.meta(&["check"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    assert!(out.stdout().contains("GATE PASSED"), "{}", out.all());
}

#[test]
fn agent_report_explains_every_violation() {
    let r = demo();
    r.write(
        "src/domain/order.ts",
        "// @ts-ignore\nimport { db } from '../infra/db'\nexport const order = 1\n",
    );
    let out = r.meta(&["check", "--format", "agent"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(s.starts_with("QUALITY GATE FAILED: 2 of"), "{s}");
    assert!(
        s.contains("src/domain/order.ts:2: imports \"../infra/db\" (resolves to src/infra/db)"),
        "{s}"
    );
    assert!(
        s.contains("src/domain/order.ts:1:4: added line matches ESCAPE_HATCHES"),
        "{s}"
    );
    assert!(s.contains("fix: "), "{s}");
    assert!(
        s.contains("RULES: Fix the implementation, not the gate."),
        "{s}"
    );
}

#[test]
fn behavioural_checks_catch_regressions_and_shrink() {
    let r = demo();
    // Break the implementation: stop lower-casing.
    r.write(
        "slugify.sh",
        &SLUGIFY.replace("tr '[:upper:]' '[:lower:]' | ", ""),
    );
    let out = r.meta(&["check", "--format", "agent"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(
        s.contains("case input=\"Hello World\": expected stdout to equal \"hello-world\""),
        "{s}"
    );
    assert!(s.contains("counterexample: s="), "{s}");
}

#[test]
fn tampering_with_the_ruler_fails_and_skips_commands() {
    let r = demo();
    r.write("tests/acceptance/slug.test.ts", "// gutted\n");
    let out = r.meta(&["check", "--format", "agent"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let s = out.stdout();
    assert!(
        s.contains("STOP: files that define the quality gate were changed"),
        "{s}"
    );
    assert!(
        s.contains("tests/acceptance/slug.test.ts: protected file was modified"),
        "{s}"
    );
    assert!(
        s.contains("git checkout HEAD -- tests/acceptance/slug.test.ts"),
        "{s}"
    );

    let json = r.meta(&["check", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&json.stdout()).unwrap();
    let skipped = v["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["checks"].as_array().unwrap().iter())
        .filter(|c| {
            c["status"] == "skip" && ["cases", "forall"].contains(&c["kind"].as_str().unwrap())
        })
        .count();
    assert_eq!(skipped, 2);
}

#[test]
fn editing_the_spec_itself_is_tampering() {
    let r = demo();
    r.write("gate.meta", &GATE.replace("runs 25", "runs 1"));
    let out = r.meta(&["check"]);
    assert_eq!(out.code(), 1);
    assert!(
        out.stdout()
            .contains("gate.meta  protected file was modified"),
        "{}",
        out.all()
    );
    // A human iterating on the gate can opt out explicitly.
    let out = r.meta(&["check", "--allow-ruler-changes"]);
    assert_eq!(out.code(), 0, "{}", out.all());
}

#[test]
fn lock_pins_protected_files() {
    let r = demo();
    let out = r.meta(&["lock"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    let lock = std::fs::read_to_string(r.path().join("meta.lock")).unwrap();
    assert!(
        lock.contains("  gate.meta\n") && lock.contains("  tests/acceptance/slug.test.ts\n"),
        "{lock}"
    );
    r.commit();
    assert_eq!(r.meta(&["check"]).code(), 0);
    assert_eq!(r.meta(&["lock", "--check"]).code(), 0);

    // Commit a tampered acceptance test: git sees nothing, the lock does.
    r.write("tests/acceptance/slug.test.ts", "// gutted\n");
    r.commit();
    let out = r.meta(&["check", "--format", "agent"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    assert!(
        out.stdout()
            .contains("tests/acceptance/slug.test.ts changed since it was locked"),
        "{}",
        out.all()
    );
    assert_eq!(r.meta(&["lock", "--check"]).code(), 1);
}

#[test]
fn critical_gates_require_a_lock() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"spec c {
  tier critical
  protect "tests/**"
  req A-1 "exists" {
    trace "tests/**"
    file "README.md" exists
  }
}
"#,
    )
    .write("README.md", "hi\n")
    .write("tests/a.txt", "A-1\n");
    r.commit();
    let out = r.meta(&["check"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    assert!(
        out.stdout().contains("meta.lock is missing"),
        "{}",
        out.all()
    );
    r.meta(&["lock"]);
    r.commit();
    assert_eq!(r.meta(&["check"]).code(), 0);
}

#[test]
fn compile_errors_exit_two_with_diagnostics() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        "spec x {\n  tier critcal\n  file \"a\" exists\n}\n",
    );
    let out = r.meta(&["check"]);
    assert_eq!(out.code(), 2);
    let s = out.stdout();
    assert!(s.contains("error[E0301]: unknown tier `critcal`"), "{s}");
    assert!(s.contains("--> gate.meta:2:8"), "{s}");
    assert!(s.contains("help: did you mean `critical`?"), "{s}");

    let out = r.meta(&["check", "--format", "json"]);
    let v: serde_json::Value = serde_json::from_str(&out.stdout()).unwrap();
    assert_eq!(v["compiled"], false);
    assert_eq!(v["diagnostics"][0]["code"], "E0301");
    assert_eq!(v["diagnostics"][0]["line"], 2);

    let out = r.meta(&["check", "--format", "agent"]);
    assert!(out.stdout().starts_with("SPEC ERROR"), "{}", out.all());
}

#[test]
fn missing_spec_is_a_usage_error() {
    let r = Repo::new();
    let out = r.meta(&["check"]);
    assert_eq!(out.code(), 2);
    assert!(out.stderr().contains("meta init"), "{}", out.all());
}

#[test]
fn only_filters_requirements() {
    let r = demo();
    r.write("src/domain/order.ts", "import { db } from '../infra/db'\n");
    assert_eq!(r.meta(&["check", "--only", "HYGIENE-001"]).code(), 0);
    assert_eq!(r.meta(&["check", "--only", "ARCH-001"]).code(), 1);
}

#[test]
fn github_format_emits_annotations() {
    let r = demo();
    r.write("src/domain/order.ts", "import { db } from '../infra/db'\n");
    let out = r.meta(&["check", "--format", "github"]);
    assert_eq!(out.code(), 1);
    assert!(
        out.stdout().contains("::error file=src/domain/order.ts,line=1,title=ARCH-001 domain is independent of infra%3A"),
        "{}",
        out.all()
    );
}

#[test]
fn compile_emits_derived_artifacts() {
    let r = demo();
    let plan = r.meta(&["compile"]);
    assert_eq!(plan.code(), 0, "{}", plan.all());
    assert!(
        plan.stdout()
            .contains("exec   cases \"sh slugify.sh {input}\" (2 rows)  [timeout 10s]"),
        "{}",
        plan.all()
    );

    let md = r.meta(&["compile", "--emit", "markdown"]);
    assert!(
        md.stdout()
            .contains("### SLUG-001: slugify makes URL slugs"),
        "{}",
        md.all()
    );

    let json = r.meta(&["compile", "--emit", "json"]);
    let v: serde_json::Value = serde_json::from_str(&json.stdout()).unwrap();
    assert_eq!(v["gate"]["name"], "demo");

    let gha = r.meta(&["compile", "--emit", "github-actions"]);
    assert!(
        gha.stdout()
            .contains("meta check gate.meta --format github"),
        "{}",
        gha.all()
    );
}

#[test]
fn fmt_check_and_rewrite() {
    let r = Repo::new();
    r.write("gate.meta", "spec x{file \"a\" exists}");
    assert_eq!(r.meta(&["fmt", "--check"]).code(), 1);
    assert_eq!(r.meta(&["fmt"]).code(), 0);
    assert_eq!(
        std::fs::read_to_string(r.path().join("gate.meta")).unwrap(),
        "spec x {\n  file \"a\" exists\n}\n"
    );
    assert_eq!(r.meta(&["fmt", "--check"]).code(), 0);
}

#[test]
fn init_scaffolds_a_compiling_gate_and_hooks() {
    let r = Repo::new();
    r.write("Cargo.toml", "[package]\nname = \"x\"\n");
    let out = r.meta(&["init", "--claude"]);
    assert_eq!(out.code(), 0, "{}", out.all());
    assert!(
        out.stdout().contains("Rust project detected"),
        "{}",
        out.all()
    );
    assert_eq!(r.meta(&["compile"]).code(), 0);
    let settings = std::fs::read_to_string(r.path().join(".claude/settings.json")).unwrap();
    assert!(settings.contains("meta hook claude-stop"), "{settings}");
    assert!(settings.contains("meta hook claude-guard"), "{settings}");
    // A second init refuses to clobber the spec.
    assert_eq!(r.meta(&["init"]).code(), 2);
}

#[test]
fn claude_guard_blocks_protected_edits() {
    let r = demo();
    let payload = |p: PathBuf| {
        serde_json::json!({
            "hook_event_name": "PreToolUse",
            "tool_name": "Edit",
            "cwd": r.path(),
            "tool_input": { "file_path": p, "old_string": "a", "new_string": "b" }
        })
        .to_string()
    };
    let blocked = r.meta_stdin(
        &["hook", "claude-guard"],
        Some(&payload(r.path().join("tests/acceptance/slug.test.ts"))),
    );
    assert_eq!(blocked.code(), 2, "{}", blocked.all());
    assert!(blocked.stderr().contains("BLOCKED"), "{}", blocked.all());
    let allowed = r.meta_stdin(
        &["hook", "claude-guard"],
        Some(&payload(r.path().join("src/domain/order.ts"))),
    );
    assert_eq!(allowed.code(), 0, "{}", allowed.all());
}

#[test]
fn claude_stop_keeps_the_agent_working_until_green() {
    let r = demo();
    r.write("src/domain/order.ts", "import { db } from '../infra/db'\n");
    let out = r.meta_stdin(
        &["hook", "claude-stop"],
        Some("{\"stop_hook_active\": false}"),
    );
    assert_eq!(out.code(), 2, "{}", out.all());
    assert!(
        out.stderr().contains("QUALITY GATE FAILED"),
        "{}",
        out.all()
    );

    r.write("src/domain/order.ts", "export const order = 1\n");
    let out = r.meta_stdin(&["hook", "claude-stop"], Some("{}"));
    assert_eq!(out.code(), 0, "{}", out.all());
}

#[test]
fn examples_compile_and_are_formatted() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut specs = vec![root.join("gate.meta")];
    for entry in walk(&root.join("examples")) {
        if entry.extension().is_some_and(|e| e == "meta") {
            specs.push(entry);
        }
    }
    assert!(specs.len() > 3, "expected several example specs");
    for spec in specs {
        let out = Command::new(env!("CARGO_BIN_EXE_meta"))
            .args(["compile", spec.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{} does not compile:\n{}",
            spec.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        let out = Command::new(env!("CARGO_BIN_EXE_meta"))
            .args(["fmt", "--check", spec.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(out.status.success(), "{} is not formatted", spec.display());
    }
}

#[test]
fn sim_trace_html_scaffold_and_skills_cli_commands() {
    let r = Repo::new();
    let escrow = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/escrow/escrow.meta"),
    )
    .unwrap();
    r.write("escrow.meta", &escrow);

    // 1. `meta sim`
    let sim = r.meta(&["sim", "escrow.meta", "--runs", "50", "--seed", "7"]);
    assert_eq!(sim.code(), 0, "{}", sim.all());
    assert!(
        sim.stdout().contains("PASS machine `Escrow`"),
        "{}",
        sim.stdout()
    );
    assert!(sim.stdout().contains("coverage:"), "{}", sim.stdout());

    // 2. `meta trace` with `--extend 1`
    let tr = r.meta(&[
        "trace",
        "escrow.meta",
        "--steps",
        "deposit(amount: 100), dispute()",
        "--extend",
        "1",
    ]);
    assert_eq!(tr.code(), 0, "{}", tr.all());
    assert!(tr.stdout().contains("refund()"), "{}", tr.stdout());

    // Blocked trace step exits 1 and lists available transitions.
    let blocked = r.meta(&["trace", "escrow.meta", "--steps", "release()"]);
    assert_eq!(blocked.code(), 1, "{}", blocked.all());
    assert!(blocked.stdout().contains("BLOCKED"), "{}", blocked.stdout());

    // 3. `meta verify` CLI override (`--depth 1` makes search bounded).
    let bounded = r.meta(&["verify", "escrow.meta", "--depth", "1"]);
    assert!(
        bounded.all().contains("depth 1") || bounded.all().contains("E0536"),
        "{}",
        bounded.all()
    );

    // 4. `--emit html` produces self-contained offline explorer.
    let html = r.meta(&["compile", "escrow.meta", "--emit", "html"]);
    assert_eq!(html.code(), 0, "{}", html.all());
    assert!(
        html.stdout().contains("<!DOCTYPE html>"),
        "{}",
        html.stdout()
    );
    assert!(
        html.stdout().contains("meta-lang State Explorer"),
        "{}",
        html.stdout()
    );
    assert!(
        !html.stdout().contains("https://cdn."),
        "should have zero CDN dependencies"
    );

    // 5. `--emit scaffold-py|ts|go|rust` all succeed.
    for (emit, needle) in [
        ("scaffold-py", "class EscrowAdapter:"),
        ("scaffold-ts", "export class EscrowAdapter"),
        ("scaffold-go", "type EscrowAdapter struct"),
        ("scaffold-rust", "pub struct EscrowAdapter"),
    ] {
        let sc = r.meta(&["compile", "escrow.meta", "--emit", emit]);
        assert_eq!(sc.code(), 0, "{emit}: {}", sc.all());
        assert!(sc.stdout().contains(needle), "{emit}:\n{}", sc.stdout());
    }

    // 6. `meta init --skills` installs all 4 standard Agent Skills.
    let sk = r.meta(&["init", "--skills"]);
    assert_eq!(sk.code(), 0, "{}", sk.all());
    for name in ["meta-spec", "meta-verify", "meta-debug", "meta-bind"] {
        assert!(
            r.path()
                .join(format!(".claude/skills/{name}/SKILL.md"))
                .exists(),
            "missing skill {name}"
        );
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

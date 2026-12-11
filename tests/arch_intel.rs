mod common;

use common::Repo;
use meta_lang::serve::{self, ServeConfig};

const SAMPLE_SPEC: &str = r#"
spec app {
  tier standard

  adr PURE_DOMAIN "Keep domain logic pure" {
    statement "Domain code must never import infrastructure or network libraries."
    rationale "Pure domain logic is deterministic, fast to unit test, and independent of IO."
    reject active_record "ActiveRecord couples domain entities to database pools."
    reject global_singleton "Hidden global DB handles break test isolation."
    governs domain, infra
  }

  component domain "Core Domain" {
    doc "Pure business rules."
    owns "src/domain/**"
    forbids infra, http_client per PURE_DOMAIN reason "Domain stays IO-free."
    lock symbol "compute_fee" in "src/domain/fee.rs"
    lock label "fee-guard"
  }

  component infra "Infrastructure" {
    owns "src/infra/**"
    uses domain
  }

  component http_client {
    external
    packages "reqwest"
  }

  req HYGIENE "Keep source small" {
    files "src/**/*.rs" must have at most 500 lines
  }
}
"#;

fn setup_sample_repo() -> Repo {
    let r = Repo::new();
    r.write("gate.meta", SAMPLE_SPEC);
    r.write(
        "src/domain/fee.rs",
        "pub fn compute_fee(amount: i64) -> i64 {\n  // @meta-label fee-guard\n  if amount < 0 { return 0; }\n  amount / 10\n}\n",
    );
    r.write(
        "src/infra/db.rs",
        "use crate::domain::fee::compute_fee;\npub fn save(a: i64) -> i64 { compute_fee(a) }\n",
    );
    r.commit();
    r
}

#[test]
fn component_forbids_external_and_adr_rejected_alternatives() {
    let r = setup_sample_repo();
    assert_eq!(r.meta(&["lock"]).code(), 0);
    r.commit();
    assert_eq!(r.meta(&["check"]).code(), 0);

    // Violate internal component forbid + external package forbid
    r.write(
        "src/domain/fee.rs",
        "use crate::infra::db::save;\nuse reqwest::Client;\npub fn compute_fee(amount: i64) -> i64 {\n  // @meta-label fee-guard\n  if amount < 0 { return 0; }\n  save(amount)\n}\n",
    );
    let out = r.meta(&["check", "--format", "agent"]);
    assert_eq!(out.code(), 1, "{}", out.all());
    let text = out.stdout();
    assert!(text.contains("decision PURE_DOMAIN"), "{text}");
    assert!(text.contains("active_record"), "{text}");
    assert!(
        text.contains(
            "Do not re-propose already-rejected alternatives: active_record, global_singleton"
        ),
        "{text}"
    );
    assert!(text.contains("forbidden target `infra`"), "{text}");
    assert!(text.contains("forbidden target `http_client`"), "{text}");
}

#[test]
fn symbol_signature_and_label_locks_detect_drift_while_ignoring_cosmetics() {
    let r = setup_sample_repo();
    let lk = r.meta(&["lock"]);
    assert_eq!(lk.code(), 0, "{}", lk.all());
    r.commit();
    assert_eq!(r.meta(&["check"]).code(), 0);

    // Cosmetic reformat of signature + comment inside `@meta-label`: MUST PASS
    r.write(
        "src/domain/fee.rs",
        "pub fn compute_fee(\n    amount: i64,\n) -> i64 {\n  // @meta-label fee-guard\n  // explanatory comment\n  if amount < 0 { return 0; }\n  amount / 10\n}\n",
    );
    let ok = r.meta(&["check"]);
    assert_eq!(ok.code(), 0, "{}", ok.all());

    // Mutate locked signature: MUST FAIL
    r.write(
        "src/domain/fee.rs",
        "pub fn compute_fee(amount: i64, tax: i64) -> i64 {\n  // @meta-label fee-guard\n  if amount < 0 { return 0; }\n  (amount + tax) / 10\n}\n",
    );
    let sig_fail = r.meta(&["check"]);
    assert_eq!(sig_fail.code(), 1, "{}", sig_fail.all());
    assert!(
        sig_fail
            .stdout()
            .contains("locked signature `compute_fee` changed")
            || sig_fail.stdout().contains("changed since it was locked"),
        "{}",
        sig_fail.stdout()
    );

    // Restore signature, mutate `@meta-label` logic: MUST FAIL
    r.write(
        "src/domain/fee.rs",
        "pub fn compute_fee(amount: i64) -> i64 {\n  // @meta-label fee-guard\n  if amount <= 999 { return 0; }\n  amount / 10\n}\n",
    );
    let lbl_fail = r.meta(&["check"]);
    assert_eq!(lbl_fail.code(), 1, "{}", lbl_fail.all());
    assert!(
        lbl_fail.stdout().contains("fee-guard"),
        "{}",
        lbl_fail.stdout()
    );
}

#[test]
fn waivers_downgrade_matching_failures_and_surface_unused_waivers() {
    let r = Repo::new();
    r.write(
        "gate.meta",
        r#"
spec waived {
  tier standard
  component a { owns "src/a/**"  forbids b }
  component b { owns "src/b/**" }
  waive "a" in "src/a/legacy.rs" {
    reason "Scheduled migration #12"
    expires "2028-01-01"
  }
}
"#,
    );
    r.write("src/b/mod.rs", "pub fn helper() {}\n");
    r.write("src/a/legacy.rs", "use crate::b::helper;\n");
    r.commit();

    // Violation in waived file passes with warning
    let waived = r.meta(&["check", "--format", "json"]);
    assert_eq!(waived.code(), 0, "{}", waived.all());
    assert!(waived.stdout().contains("Scheduled migration #12"));

    // Fix the violation -> waiver is now flagged as unused!
    r.write("src/a/legacy.rs", "pub fn clean() {}\n");
    let unused = r.meta(&["check", "--format", "agent"]);
    assert_eq!(unused.code(), 0, "{}", unused.all());
    assert!(
        unused.stdout().contains("Unused waivers"),
        "{}",
        unused.stdout()
    );
}

#[test]
fn fmt_is_idempotent_on_adr_component_waive_and_locks() {
    let r = setup_sample_repo();
    let f1 = r.meta(&["fmt", "gate.meta"]);
    assert_eq!(f1.code(), 0, "{}", f1.all());
    let check = r.meta(&["fmt", "--check", "gate.meta"]);
    assert_eq!(check.code(), 0, "{}", check.all());
}

#[test]
fn scan_reconcile_map_contract_inspect_history_work_end_to_end() {
    let r = setup_sample_repo();
    assert_eq!(r.meta(&["lock"]).code(), 0);
    r.commit();

    let sc = r.meta(&["scan", "--json"]);
    assert_eq!(sc.code(), 0, "{}", sc.all());
    let sc_json: serde_json::Value = serde_json::from_str(&sc.stdout()).unwrap();
    assert_eq!(sc_json["source_files"], 2);

    let rec = r.meta(&["reconcile", "--json"]);
    assert_eq!(rec.code(), 0, "{}", rec.all());
    let rec_json: serde_json::Value = serde_json::from_str(&rec.stdout()).unwrap();
    assert_eq!(rec_json["modeled_files"], 2);
    assert_eq!(rec_json["failing_forbids"].as_array().unwrap().len(), 0);

    let mp = r.meta(&["map", "--mermaid"]);
    assert_eq!(mp.code(), 0, "{}", mp.all());
    assert!(mp.stdout().contains("flowchart LR"));
    assert!(mp.stdout().contains("forbids"));

    let ct = r.meta(&["contract", "src/domain/fee.rs"]);
    assert_eq!(ct.code(), 0, "{}", ct.all());
    assert!(ct.stdout().contains("component.domain"));
    assert!(ct.stdout().contains("PURE_DOMAIN"));
    assert!(ct.stdout().contains("active_record"));
    assert!(ct.stdout().contains("[MATCHED] symbol `compute_fee`"));

    // Prospective (not-yet-created) file contract
    let pct = r.meta(&["contract", "src/domain/new_file.rs"]);
    assert_eq!(pct.code(), 0, "{}", pct.all());
    assert!(pct.stdout().contains("prospective"));
    assert!(pct.stdout().contains("component.domain"));

    // Token-budgeted inspect
    let insp = r.meta(&["inspect", "domain", "--max-tokens", "20", "--json"]);
    assert_eq!(insp.code(), 0, "{}", insp.all());
    let insp_json: serde_json::Value = serde_json::from_str(&insp.stdout()).unwrap();
    assert!(!insp_json["omitted"].as_array().unwrap().is_empty());

    let hist = r.meta(&["history", "PURE_DOMAIN"]);
    assert_eq!(hist.code(), 0, "{}", hist.all());
    assert!(hist.stdout().contains("active_record"));
    assert!(hist.stdout().contains("snapshot"));
}

#[test]
fn diff_classifies_breaking_changes_and_renders_pr_comment() {
    let r = setup_sample_repo();
    assert_eq!(r.meta(&["lock"]).code(), 0);
    r.commit();

    // Remove requirement HYGIENE & component forbids -> breaking!
    r.write(
        "gate.meta",
        r#"
spec app {
  tier prototype
  component domain { owns "src/domain/**" }
}
"#,
    );
    let d = r.meta(&[
        "diff",
        "--base",
        "HEAD",
        "--fail-on-breaking",
        "--pr-comment",
    ]);
    assert_eq!(d.code(), 1, "{}", d.all());
    assert!(
        d.stdout().contains("Breaking Changes Detected"),
        "{}",
        d.stdout()
    );
    assert!(d.stdout().contains("HYGIENE"), "{}", d.stdout());
}

#[test]
fn setup_doctor_doc_watch_and_hook_install_work() {
    let r = Repo::new();
    r.write(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    );
    r.write("src/a/mod.rs", "pub fn a() {}\n");
    r.write("src/b/mod.rs", "use crate::a::a;\npub fn b() { a(); }\n");
    r.commit();

    let s = r.meta(&["setup", "--json"]);
    assert_eq!(s.code(), 0, "{}", s.all());
    assert!(r.path().join("gate.meta").exists());
    assert!(r.path().join(".claude/skills/meta-arch/SKILL.md").exists());

    let doc_idx = r.meta(&["doc"]);
    assert_eq!(doc_idx.code(), 0);
    assert!(doc_idx.stdout().contains("onboarding"));
    let doc_one = r.meta(&["doc", "decisions"]);
    assert_eq!(doc_one.code(), 0);
    assert!(doc_one.stdout().contains("rejected_alternatives"));

    let inst = r.meta(&["hook", "install", "all"]);
    assert_eq!(inst.code(), 0, "{}", inst.all());
    assert!(r.path().join(".git/hooks/pre-commit").exists());
    assert!(r.path().join(".claude/settings.json").exists());

    let doc_rep = r.meta(&["doctor", "--json"]);
    assert_eq!(doc_rep.code(), 0, "{}", doc_rep.all());

    let w = r.meta(&["watch", "--max-events", "1", "--ndjson"]);
    assert_eq!(w.code(), 0, "{}", w.all());
    assert!(
        w.stdout().contains("\"event\":\"initial\""),
        "{}",
        w.stdout()
    );

    let uninst = r.meta(&["hook", "uninstall", "all"]);
    assert_eq!(uninst.code(), 0, "{}", uninst.all());
}

#[test]
fn workbench_server_api_security_and_static_export() {
    let r = setup_sample_repo();
    assert_eq!(r.meta(&["lock"]).code(), 0);
    r.commit();

    // 1. Static offline workbench export
    let out_html = r.path().join("wb.html");
    let exp = r.meta(&[
        "compile",
        "gate.meta",
        "--emit",
        "workbench",
        "-o",
        out_html.to_str().unwrap(),
    ]);
    assert_eq!(exp.code(), 0, "{}", exp.all());
    let html = std::fs::read_to_string(&out_html).unwrap();
    assert!(html.contains("META-LANG WORKBENCH"));
    assert!(html.contains("PURE_DOMAIN"));

    // 2. HTTP API routing + security guards (tested hermetically without port binding)
    let cfg = ServeConfig {
        spec: r.path().join("gate.meta"),
        root: Some(r.path().to_path_buf()),
        host: "127.0.0.1".into(),
        port: 5273,
        api_only: false,
    };

    let (code, ct, body) = serve::handle_http_request("GET", "/", Some("127.0.0.1:5273"), &cfg);
    assert_eq!(code, 200);
    assert!(ct.contains("text/html"));
    assert!(body.contains("META-LANG WORKBENCH"));

    let (code, ct, body) =
        serve::handle_http_request("GET", "/api/snapshot", Some("127.0.0.1:5273"), &cfg);
    assert_eq!(code, 200);
    assert!(ct.contains("application/json"));
    assert!(body.contains("PURE_DOMAIN"));

    let (code, _, body) = serve::handle_http_request(
        "GET",
        "/api/contract?file=src/domain/fee.rs",
        Some("localhost:5273"),
        &cfg,
    );
    assert_eq!(code, 200);
    assert!(body.contains("compute_fee"));

    let (code, _, _) =
        serve::handle_http_request("GET", "/api/map", Some("evil.example.com"), &cfg);
    assert_eq!(code, 403);

    let (code, _, _) = serve::handle_http_request("POST", "/api/map", Some("127.0.0.1:5273"), &cfg);
    assert_eq!(code, 405);

    let (code, _, _) = serve::handle_http_request(
        "GET",
        "/api/source?file=../etc/passwd",
        Some("127.0.0.1:5273"),
        &cfg,
    );
    assert_eq!(code, 404);
}

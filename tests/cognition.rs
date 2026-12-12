//! End-to-end tests for the Cognition Index (`meta index`, `must be indexed`)
//! and the MCP server (`meta mcp`).

mod common;

use common::Repo;
use serde_json::Value;

const SPEC: &str = r#"
spec svc {
  tier standard

  component store "Key Store" {
    owns "src/store.rs"
  }

  component api "API" {
    owns "src/api.rs"
    uses store
  }

  req KNOWLEDGE "Every source file is described" {
    files "src/**/*.rs" must be indexed
  }
}
"#;

const STORE: &str = "pub struct Store {\n    path: String,\n}\n\nimpl Store {\n    pub fn open(path: &str) -> Store {\n        Store { path: path.into() }\n    }\n}\n\npub const MAX_KEYS: usize = 64;\n";

const API: &str =
    "use crate::store::Store;\n\npub fn handle(path: &str) -> Store {\n    Store::open(path)\n}\n";

fn repo() -> Repo {
    let r = Repo::new();
    r.write("gate.meta", SPEC)
        .write("src/store.rs", STORE)
        .write("src/api.rs", API);
    r.commit();
    r
}

fn sha(r: &Repo, file: &str) -> String {
    let p = r.meta(&["index", "plan", file, "--json"]);
    assert_eq!(p.code(), 0, "{}", p.all());
    let v: Value = serde_json::from_str(&p.stdout()).unwrap();
    v["items"][0]["source_sha"].as_str().unwrap().to_string()
}

fn write_both(r: &Repo) {
    let s = sha(r, "src/store.rs");
    let w = r.meta(&[
        "index",
        "set",
        "src/store.rs",
        "--sha",
        &s,
        "--tags",
        "PM8",
        "--f",
        "Owns the on-disk key store handle",
        "--a",
        "Store,open,MAX_KEYS",
        "--s",
        "Paths are stored verbatim; never canonicalize them",
    ]);
    assert_eq!(w.code(), 0, "{}", w.all());
    let w = r.meta(&[
        "index",
        "set",
        "src/api.rs",
        "--tags",
        "EN6",
        "--f",
        "Request entry point that opens stores",
        "--r",
        "src/store.rs",
        "--a",
        "handle",
    ]);
    assert_eq!(w.code(), 0, "{}", w.all());
}

#[test]
fn gate_fails_until_every_file_is_indexed_then_passes() {
    let r = repo();
    let c = r.meta(&["check", "--format", "agent"]);
    assert_eq!(c.code(), 1, "{}", c.all());
    assert!(
        c.stdout().contains("`meta.index` does not exist"),
        "{}",
        c.all()
    );

    assert_eq!(r.meta(&["index", "init"]).code(), 0);
    let c = r.meta(&["check", "--format", "agent"]);
    assert_eq!(c.code(), 1);
    assert!(c.stdout().contains("2 missing"), "{}", c.all());

    write_both(&r);
    let st = r.meta(&["index", "status"]);
    assert_eq!(st.code(), 0, "{}", st.all());
    assert!(st.stdout().contains("aligned"), "{}", st.all());
    let c = r.meta(&["check", "--format", "agent"]);
    assert_eq!(c.code(), 0, "{}", c.all());

    // The file is canonical and round-trips through `meta index fmt --check`.
    assert_eq!(r.meta(&["index", "fmt", "--check"]).code(), 0);
    let text = std::fs::read_to_string(r.path().join("meta.index")).unwrap();
    assert!(text.contains("== src/ =="), "{text}");
    assert!(text.contains("store.rs [PM8T] @"), "{text}");
}

#[test]
fn editing_a_file_makes_its_entry_stale_until_rewritten_or_confirmed() {
    let r = repo();
    write_both(&r);
    r.write("src/store.rs", &format!("{STORE}// tuned\n"));

    let c = r.meta(&["check", "--format", "agent"]);
    assert_eq!(c.code(), 1);
    assert!(c.stdout().contains("stale entry"), "{}", c.all());
    assert!(c.stdout().contains("src/store.rs"), "{}", c.all());

    // The plan lists the stale file first, with the evidence to rewrite it.
    let p = r.meta(&["index", "plan", "--json"]);
    let v: Value = serde_json::from_str(&p.stdout()).unwrap();
    assert_eq!(v["items"][0]["path"], "src/store.rs");
    assert_eq!(v["items"][0]["reason"], "stale");
    assert!(v["items"][0]["current"]
        .as_str()
        .unwrap()
        .contains("Owns the on-disk"));

    // A write against an outdated hash is refused (compare-and-swap).
    let w = r.meta(&[
        "index",
        "set",
        "src/store.rs",
        "--sha",
        "000000000000",
        "--tags",
        "PM8",
        "--f",
        "Owns the key store",
    ]);
    assert_eq!(w.code(), 1);
    assert!(
        w.stderr().contains("changed since you read it"),
        "{}",
        w.all()
    );

    assert_eq!(r.meta(&["index", "confirm", "src/store.rs"]).code(), 0);
    assert_eq!(r.meta(&["check"]).code(), 0);
}

#[test]
fn ungrounded_api_and_dangling_relations_are_rejected_atomically() {
    let r = repo();
    let batch = r#"[
      {"path": "src/api.rs", "tags": "EN6", "f": "Request entry point", "a": ["handle"]},
      {"path": "src/store.rs", "tags": "PM8", "f": "Key store", "a": ["Store", "invented_fn"], "r": ["src/missing.rs"]}
    ]"#;
    let w = r.meta_stdin(&["index", "apply", "-"], Some(batch));
    assert_eq!(w.code(), 1, "{}", w.all());
    assert!(w.stderr().contains("A names `invented_fn`"), "{}", w.all());
    assert!(
        w.stderr().contains("R names `src/missing.rs`"),
        "{}",
        w.all()
    );
    // All-or-nothing: the valid api.rs entry was not written either.
    assert!(!r.path().join("meta.index").exists());

    let w = r.meta(&["index", "set", "src/api.rs", "--tags", "QQ6", "--f", "x"]);
    assert_eq!(w.code(), 1);
    assert!(w.stderr().contains("layer tag `Q`"), "{}", w.all());
}

#[test]
fn hand_edited_tampering_is_caught_by_the_gate() {
    let r = repo();
    write_both(&r);
    let path = r.path().join("meta.index");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("A: handle", "A: handle, ghost")).unwrap();
    let c = r.meta(&["check", "--format", "agent"]);
    assert_eq!(c.code(), 1);
    assert!(c.stdout().contains("A names `ghost`"), "{}", c.all());
}

#[test]
fn orphans_impact_contract_search_show_and_map() {
    let r = repo();
    write_both(&r);

    let i = r.meta(&["index", "impact", "src/store.rs", "--json"]);
    let v: Value = serde_json::from_str(&i.stdout()).unwrap();
    assert_eq!(v["dependents"][0]["path"], "src/api.rs");
    assert_eq!(v["component"], "store");
    assert_eq!(v["consumer_components"][0], "api");

    let ct = r.meta(&["contract", "src/store.rs"]);
    assert!(
        ct.stdout().contains("## Cognition entry (fresh"),
        "{}",
        ct.all()
    );
    assert!(
        ct.stdout().contains("Re-check after editing"),
        "{}",
        ct.all()
    );

    let s = r.meta(&["index", "search", "store", "handle"]);
    assert_eq!(s.stdout().lines().count(), 2, "{}", s.all());
    let s = r.meta(&["index", "search", "entry", "handle"]);
    assert!(s.stdout().starts_with("src/api.rs"), "{}", s.all());
    assert_eq!(s.stdout().lines().count(), 1, "{}", s.all());

    let sh = r.meta(&["index", "show", "--json", "--max-tokens", "500"]);
    let v: Value = serde_json::from_str(&sh.stdout()).unwrap();
    assert_eq!(v["cursor"], 0);
    assert!(v["index_sha"].as_str().unwrap().len() == 12);

    let m = r.meta(&["map"]);
    assert!(m.stdout().contains("## Cognition Index"), "{}", m.all());

    std::fs::remove_file(r.path().join("src/api.rs")).unwrap();
    let st = r.meta(&["index", "status"]);
    assert_eq!(st.code(), 1);
    assert!(
        st.stdout().contains("orphan     src/api.rs"),
        "{}",
        st.all()
    );
    assert_eq!(r.meta(&["index", "rm", "src/api.rs"]).code(), 0);
    // store.rs's entry has no R to api.rs, so it stays valid.
    assert_eq!(r.meta(&["index", "status"]).code(), 0);
}

#[test]
fn mcp_server_speaks_json_rpc_and_shares_the_cli_kernel() {
    let r = repo();
    let lines = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"meta_index_update","arguments":{"entries":[{"path":"src/api.rs","tags":"EN6","f":"Request entry point","r":["src/store.rs"],"a":["handle"]},{"path":"src/store.rs","tags":"PM8","f":"Key store","a":["Store","open"]}]}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"meta_check","arguments":{}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"meta_index_overview","arguments":{}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"meta_index_update","arguments":{"entries":[{"path":"src/api.rs","tags":"EN6","f":"x","a":["nope"]}]}}}"#.to_string(),
    ];
    let out = r.meta_stdin(&["mcp"], Some(&(lines.join("\n") + "\n")));
    assert_eq!(out.code(), 0, "{}", out.all());
    let resp: Vec<Value> = out
        .stdout()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        resp.len(),
        6,
        "notifications get no response: {}",
        out.all()
    );
    assert_eq!(resp[0]["result"]["serverInfo"]["name"], "meta-lang");
    assert!(resp[1]["result"]["tools"].as_array().unwrap().len() >= 10);
    let text = |i: usize| {
        resp[i]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(resp[2]["result"]["isError"], false, "{}", text(2));
    assert_eq!(resp[3]["result"]["isError"], false, "{}", text(3));
    assert!(text(3).contains("QUALITY GATE PASSED"), "{}", text(3));
    assert!(text(4).contains("api.rs [EN6T]"), "{}", text(4));
    assert!(text(4).contains("Delivery complete"), "{}", text(4));
    assert_eq!(resp[5]["result"]["isError"], true);
    assert!(text(5).contains("A names `nope`"), "{}", text(5));
}

#[test]
fn mcp_install_writes_portable_project_configs() {
    let r = repo();
    let o = r.meta(&["mcp", "install", "all"]);
    assert_eq!(o.code(), 0, "{}", o.all());
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(r.path().join(".mcp.json")).unwrap())
            .unwrap();
    assert_eq!(v["mcpServers"]["meta-lang"]["command"], "meta");
    assert_eq!(v["mcpServers"]["meta-lang"]["args"][0], "mcp");
    let d = r.meta(&["doctor"]);
    assert!(
        d.stdout().contains("`meta-lang` registered in .mcp.json"),
        "{}",
        d.all()
    );
}

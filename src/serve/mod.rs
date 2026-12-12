//! `meta serve`: zero-dependency pure-Rust local HTTP server & live Workbench
//! UI, plus static offline Workbench HTML exporter (`--emit workbench`).

pub mod workbench;

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde::Serialize;
use serde_json::{json, Value};

use crate::driver::{self, Loaded};
use crate::engine::{self, Options};
use crate::intel::{contract, diff, query, reconcile, scan};
use crate::ir::Gate;
use crate::style::{paint, Tone};

#[derive(Clone)]
pub struct ServeConfig {
    pub spec: PathBuf,
    pub root: Option<PathBuf>,
    pub host: String,
    pub port: u16,
    pub api_only: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct GitInfo {
    pub branch: String,
    pub head: String,
    pub dirty: bool,
}

#[derive(Debug, Serialize)]
pub struct WorkbenchSnapshot {
    pub live: bool,
    pub spec: String,
    pub spec_source: String,
    pub git: GitInfo,
    pub map: query::SystemMap,
    pub adrs: Vec<crate::ir::Adr>,
    pub check: engine::Report,
    pub reconcile: reconcile::ReconcileReport,
    pub scan: scan::ScanReport,
    pub files: Vec<String>,
    pub contracts: std::collections::BTreeMap<String, contract::FileContract>,
    pub machines: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cognition: Option<CognitionSnapshot>,
}

/// The Cognition Index as the Workbench shows it.
#[derive(Debug, Serialize)]
pub struct CognitionSnapshot {
    pub stats: crate::intel::index::Stats,
    pub entries: Vec<CognitionRow>,
    pub missing: Vec<String>,
    pub orphan: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct CognitionRow {
    pub path: String,
    pub tags: String,
    pub layer: String,
    pub domain: String,
    pub importance: u8,
    pub hash: String,
    pub f: String,
    pub r: Vec<String>,
    pub a: Vec<String>,
    pub s: Option<String>,
    /// `fresh`, `stale` or `invalid`.
    pub state: &'static str,
    pub errors: Vec<String>,
}

pub fn cognition_snapshot(gate: &Gate, root: &Path) -> Option<CognitionSnapshot> {
    use crate::intel::index;
    let scope = index::resolve_scope(Some(gate), None);
    if scope.implicit && !root.join(&scope.index).exists() {
        return None;
    }
    let ws = engine::workspace::Workspace::scan(root, "HEAD");
    let (stats, audit, idx) = index::stats(&ws, &scope);
    let stale: std::collections::BTreeSet<&str> =
        audit.stale.iter().map(|s| s.path.as_str()).collect();
    let invalid: std::collections::BTreeMap<&str, &Vec<String>> = audit
        .invalid
        .iter()
        .map(|i| (i.path.as_str(), &i.errors))
        .collect();
    let entries = idx
        .entries
        .values()
        .filter(|e| !audit.orphan.iter().any(|o| o.path == e.path))
        .map(|e| CognitionRow {
            path: e.path.clone(),
            tags: e.tags(),
            layer: idx.dict.layer_name(e.layer).unwrap_or("?").to_string(),
            domain: idx.dict.domain_name(e.domain).unwrap_or("?").to_string(),
            importance: e.importance,
            hash: e.hash.clone(),
            f: e.f.clone(),
            r: e.r.clone(),
            a: e.a.clone(),
            s: e.s.clone(),
            state: if stale.contains(e.path.as_str()) {
                "stale"
            } else if invalid.contains_key(e.path.as_str()) {
                "invalid"
            } else {
                "fresh"
            },
            errors: invalid
                .get(e.path.as_str())
                .map(|v| (*v).clone())
                .unwrap_or_default(),
        })
        .collect();
    Some(CognitionSnapshot {
        stats,
        entries,
        missing: audit.missing.clone(),
        orphan: audit.orphan.iter().map(|o| o.path.clone()).collect(),
    })
}

/// Build a full self-contained Workbench snapshot (used by `/api/snapshot` and
/// `--emit workbench` static offline export).
pub fn build_snapshot(
    loaded: &Loaded,
    gate: &Gate,
    live: bool,
    run_exec: bool,
) -> WorkbenchSnapshot {
    let git = git_info(&loaded.root);
    let map = query::build_map(gate, &loaded.spec_rel, &loaded.root);
    let check = if run_exec {
        engine::run(
            gate,
            &Options {
                root: loaded.root.clone(),
                spec_rel: loaded.spec_rel.clone(),
                base: None,
                only: Vec::new(),
                fail_fast: false,
                allow_ruler_changes: true,
            },
        )
    } else {
        // Fast static-only check for instantaneous Workbench loads (skips heavy `run` commands)
        run_fast_check(gate, loaded)
    };
    let rec = reconcile::run(gate, &loaded.spec_rel, &loaded.root, 120);
    let sc = scan::run(
        &loaded.root,
        &scan::ScanOptions {
            git_window: 120,
            limit: 15,
            section: None,
        },
    );

    let ws = engine::workspace::Workspace::scan(&loaded.root, "HEAD");
    let files: Vec<String> = ws
        .files
        .iter()
        .filter(|f| !f.starts_with(".git/") && !f.starts_with("target/"))
        .take(400)
        .cloned()
        .collect();

    // For static offline exports, precompute contracts for key source files so
    // the Contract tab works completely offline too!
    let mut contracts = std::collections::BTreeMap::new();
    if !live {
        for f in files
            .iter()
            .filter(|f| crate::intel::is_source_file(f))
            .take(40)
        {
            contracts.insert(
                f.clone(),
                contract::build(gate, &loaded.spec_rel, &loaded.root, f),
            );
        }
    }

    let machines = serialize_machines(gate);

    WorkbenchSnapshot {
        live,
        spec: loaded.spec_rel.clone(),
        spec_source: loaded.src.text.clone(),
        git,
        map,
        adrs: gate.adrs.clone(),
        check,
        reconcile: rec,
        scan: sc,
        files,
        contracts,
        machines,
        cognition: cognition_snapshot(gate, &loaded.root),
    }
}

/// Export a single-file, zero-dependency offline Workbench HTML containing
/// the full compiled snapshot (for GitHub Pages demos or CI artifacts).
pub fn export_static_workbench(loaded: &Loaded, gate: &Gate) -> String {
    let snap = build_snapshot(loaded, gate, false, false);
    let json = serde_json::to_string(&snap).expect("snapshot serializes");
    workbench::render_html(Some(&json))
}

fn run_fast_check(gate: &Gate, loaded: &Loaded) -> engine::Report {
    // Run the full engine on static + ruler checks by filtering out slow `run` commands
    // via a lightweight fast path: actually if there are no `run` commands, run normally;
    // otherwise run with `allow_ruler_changes: true` on non-exec requirements or full run if fast.
    let has_slow_run = gate.requirements.iter().any(|r| {
        r.checks
            .iter()
            .any(|c| matches!(c.kind, crate::ir::CheckKind::Run(_)))
    });
    if !has_slow_run {
        return engine::run(
            gate,
            &Options {
                root: loaded.root.clone(),
                spec_rel: loaded.spec_rel.clone(),
                base: None,
                only: Vec::new(),
                fail_fast: false,
                allow_ruler_changes: true,
            },
        );
    }
    let only: Vec<String> = gate
        .requirements
        .iter()
        .filter(|r| {
            !r.checks
                .iter()
                .any(|c| matches!(c.kind, crate::ir::CheckKind::Run(_)))
        })
        .filter_map(|r| r.id.clone())
        .collect();
    engine::run(
        gate,
        &Options {
            root: loaded.root.clone(),
            spec_rel: loaded.spec_rel.clone(),
            base: None,
            only,
            fail_fast: false,
            allow_ruler_changes: true,
        },
    )
}

fn serialize_machines(gate: &Gate) -> Vec<Value> {
    gate.proof
        .machines
        .iter()
        .map(|m| {
            let graph = m.graph.as_ref().map(|g| {
                json!({
                    "init": 0,
                    "truncated": false,
                    "states": g.states.iter().enumerate().map(|(id, label)| json!({
                        "id": id,
                        "label": label,
                        "depth": g.depths.get(id).copied().unwrap_or(0),
                        "terminal": g.terminal.contains(&id),
                        "fields": g.fields.get(id).cloned().unwrap_or_default(),
                    })).collect::<Vec<_>>(),
                    "edges": g.edges.iter().map(|(from, to, label)| json!({
                        "from": from,
                        "to": to,
                        "label": label,
                    })).collect::<Vec<_>>(),
                })
            });
            json!({
                "name": m.name,
                "verdict": m.verdict(),
                "states_explored": m.reachable_states,
                "transitions": m.transitions_explored,
                "exhaustive": m.exhaustive,
                "invariants": m.invariants_proved,
                "liveness": m.liveness_proved,
                "markov": m.markov,
                "graph": graph,
            })
        })
        .collect()
}

pub fn run_server(cfg: ServeConfig, color: bool) -> Result<(), String> {
    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = TcpListener::bind(&addr).map_err(|e| format!("cannot bind {addr}: {e}"))?;
    let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(cfg.port);
    let url = format!("http://{}:{actual_port}", cfg.host);

    // Validate spec compiles once at startup
    let loaded = driver::load(&cfg.spec, cfg.root.as_deref())?;
    let compiled = loaded.compile();
    if compiled.has_errors() {
        return Err(format!(
            "spec `{}` has compile errors; fix them before starting `meta serve`",
            loaded.spec_rel
        ));
    }

    println!(
        "{}  {}  {}",
        paint("meta serve", Tone::Accent, color),
        paint(&url, Tone::Strong, color),
        paint(
            &format!("spec {} (Ctrl-C to stop)", loaded.spec_rel),
            Tone::Dim,
            color
        )
    );
    if cfg.api_only {
        println!("  mode: API-only (GET /api/snapshot, /api/map, /api/check, /api/contract?file=..., /api/reconcile, /api/scan, /api/diff, /api/source?file=...)");
    }

    let shared = Arc::new(cfg);
    for stream in listener.incoming().flatten() {
        let cfg = Arc::clone(&shared);
        std::thread::spawn(move || {
            let _ = handle_connection(stream, &cfg);
        });
    }
    Ok(())
}

/// Exposed for deterministic in-process integration tests (binds port 0).
pub fn bind_ephemeral(cfg: ServeConfig) -> Result<(TcpListener, u16), String> {
    let listener =
        TcpListener::bind(format!("{}:0", cfg.host)).map_err(|e| format!("cannot bind: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    Ok((listener, port))
}

pub fn handle_connection(mut stream: TcpStream, cfg: &ServeConfig) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return write_response(
            &mut stream,
            400,
            "application/json",
            r#"{"error":"bad request"}"#,
        );
    }
    let method = parts[0];
    let target = parts[1];

    // Read headers & enforce DNS-rebinding Host check
    let mut host_header = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("host") {
                host_header = Some(v.trim().to_string());
            }
        }
    }
    let (status, content_type, body) =
        handle_http_request(method, target, host_header.as_deref(), cfg);
    write_response(&mut stream, status, content_type, &body)
}

/// Pure in-process HTTP request handler (used by both `handle_connection` and
/// hermetic integration tests without requiring TCP port binding).
pub fn handle_http_request(
    method: &str,
    target: &str,
    host_header: Option<&str>,
    cfg: &ServeConfig,
) -> (u16, &'static str, String) {
    if let Some(h) = host_header {
        if !is_allowed_host(h, &cfg.host) {
            return (
                403,
                "application/json",
                r#"{"error":"forbidden host header"}"#.into(),
            );
        }
    }
    if method != "GET" && method != "HEAD" {
        return (
            405,
            "application/json",
            r#"{"error":"read-only server; only GET is allowed"}"#.into(),
        );
    }

    let (path, query_str) = target.split_once('?').unwrap_or((target, ""));
    let params = parse_query(query_str);

    if path.starts_with("/api/") {
        let (status, body) = dispatch_api(path, &params, cfg);
        return (status, "application/json; charset=utf-8", body);
    }

    if cfg.api_only {
        return (
            404,
            "application/json",
            r#"{"error":"UI disabled (--api-only)"}"#.into(),
        );
    }

    (
        200,
        "text/html; charset=utf-8",
        workbench::render_html(None),
    )
}

fn dispatch_api(path: &str, params: &[(String, String)], cfg: &ServeConfig) -> (u16, String) {
    let loaded = match driver::load(&cfg.spec, cfg.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return (500, json!({ "error": e }).to_string()),
    };
    let compiled = loaded.compile();
    let Some(gate) = compiled.gate else {
        let msgs: Vec<String> = compiled
            .diagnostics
            .iter()
            .filter(|d| d.is_error())
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect();
        return (
            422,
            json!({ "error": "spec compile failed", "diagnostics": msgs }).to_string(),
        );
    };

    let param = |k: &str| -> Option<&str> {
        params
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    };

    match path {
        "/api/snapshot" => {
            let full = param("full") == Some("true");
            let snap = build_snapshot(&loaded, &gate, true, full);
            (200, serde_json::to_string(&snap).expect("json"))
        }
        "/api/index" => match cognition_snapshot(&gate, &loaded.root) {
            Some(c) => (200, serde_json::to_string(&c).expect("json")),
            None => (
                404,
                json!({ "error": "no Cognition Index (add `files <glob> must be indexed` or run `meta index init`)" }).to_string(),
            ),
        },
        "/api/map" => {
            let map = query::build_map(&gate, &loaded.spec_rel, &loaded.root);
            (200, serde_json::to_string(&map).expect("json"))
        }
        "/api/check" => {
            let full = param("full") == Some("true");
            let rep = if full {
                engine::run(
                    &gate,
                    &Options {
                        root: loaded.root.clone(),
                        spec_rel: loaded.spec_rel.clone(),
                        base: param("base").map(str::to_string),
                        only: Vec::new(),
                        fail_fast: false,
                        allow_ruler_changes: true,
                    },
                )
            } else {
                run_fast_check(&gate, &loaded)
            };
            (200, serde_json::to_string(&rep).expect("json"))
        }
        "/api/reconcile" => {
            let rep = reconcile::run(&gate, &loaded.spec_rel, &loaded.root, 120);
            (200, serde_json::to_string(&rep).expect("json"))
        }
        "/api/scan" => {
            let rep = scan::run(&loaded.root, &scan::ScanOptions::default());
            (200, serde_json::to_string(&rep).expect("json"))
        }
        "/api/contract" => {
            let Some(file) = param("file") else {
                return (
                    400,
                    json!({ "error": "missing ?file= parameter" }).to_string(),
                );
            };
            let c = contract::build(&gate, &loaded.spec_rel, &loaded.root, file);
            let md = contract::render_markdown(&c);
            (200, json!({ "contract": c, "markdown": md }).to_string())
        }
        "/api/inspect" => {
            let Some(id) = param("id") else {
                return (
                    400,
                    json!({ "error": "missing ?id= parameter" }).to_string(),
                );
            };
            let max_tokens = param("max_tokens")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(2500);
            match query::inspect_entity(&gate, id, max_tokens, true, &loaded.root) {
                Some(p) => (200, serde_json::to_string(&p).expect("json")),
                None => (
                    404,
                    json!({ "error": format!("entity `{id}` not found") }).to_string(),
                ),
            }
        }
        "/api/history" => {
            let Some(id) = param("id") else {
                return (
                    400,
                    json!({ "error": "missing ?id= parameter" }).to_string(),
                );
            };
            match query::build_history(&gate, &loaded.spec_rel, &loaded.root, id, 20) {
                Some(h) => (200, serde_json::to_string(&h).expect("json")),
                None => (
                    404,
                    json!({ "error": format!("entity `{id}` not found") }).to_string(),
                ),
            }
        }
        "/api/diff" => {
            let base = param("base").unwrap_or("HEAD");
            match diff::run(&loaded.root, &loaded.spec_rel, base, None) {
                Ok(d) => (200, serde_json::to_string(&d).expect("json")),
                Err(e) => (400, json!({ "error": e }).to_string()),
            }
        }
        "/api/source" => {
            let Some(file) = param("file") else {
                return (
                    400,
                    json!({ "error": "missing ?file= parameter" }).to_string(),
                );
            };
            match read_safe_source(&loaded.root, file) {
                Ok(text) => {
                    let lines: Vec<&str> = text.lines().take(500).collect();
                    (
                        200,
                        json!({
                            "file": file,
                            "total_lines": text.lines().count(),
                            "lines": lines,
                        })
                        .to_string(),
                    )
                }
                Err(e) => (404, json!({ "error": e }).to_string()),
            }
        }
        "/api/git" => (
            200,
            serde_json::to_string(&git_info(&loaded.root)).expect("json"),
        ),
        _ => (
            404,
            json!({ "error": format!("unknown endpoint `{path}`") }).to_string(),
        ),
    }
}

fn read_safe_source(root: &Path, rel: &str) -> Result<String, String> {
    if rel.starts_with('/') || rel.split('/').any(|s| s == "..") {
        return Err("invalid path".into());
    }
    let abs = root.join(rel);
    let canon_root = root.canonicalize().map_err(|e| e.to_string())?;
    let canon_file = abs
        .canonicalize()
        .map_err(|_| format!("file not found: {rel}"))?;
    if !canon_file.starts_with(&canon_root) {
        return Err("path escapes workspace root".into());
    }
    let md = std::fs::metadata(&canon_file).map_err(|e| e.to_string())?;
    if md.len() > 1024 * 1024 {
        return Err("file exceeds 1 MiB viewer limit".into());
    }
    std::fs::read_to_string(&canon_file).map_err(|e| e.to_string())
}

fn is_allowed_host(host: &str, configured: &str) -> bool {
    let bare = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    matches!(bare, "localhost" | "127.0.0.1" | "::1") || bare == configured
}

fn parse_query(q: &str) -> Vec<(String, String)> {
    if q.is_empty() {
        return Vec::new();
    }
    q.split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            Some((url_decode(k), url_decode(v)))
        })
        .collect()
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Ok(hi), Ok(lo)) = (
                u8::from_str_radix(&s[i + 1..i + 2], 16),
                u8::from_str_radix(&s[i + 2..i + 3], 16),
            ) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &str,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        422 => "Unprocessable Entity",
        _ => "Internal Server Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

pub fn git_info(root: &Path) -> GitInfo {
    let run = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    let branch = run(&["rev-parse", "--abbrev-ref", "HEAD"]);
    let head = run(&["rev-parse", "--short", "HEAD"]);
    let dirty = !run(&["status", "--porcelain"]).is_empty();
    GitInfo {
        branch: if branch.is_empty() {
            "detached".into()
        } else {
            branch
        },
        head: if head.is_empty() {
            "unborn".into()
        } else {
            head
        },
        dirty,
    }
}

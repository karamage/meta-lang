//! Extended CLI subcommands for Agentic Engineering & Architecture Intelligence:
//! `scan`, `reconcile`, `map`, `contract`, `inspect`, `history`, `diff`,
//! `setup`, `watch`, `doctor`, `doc`, `serve`, and extended `hook` commands.

use std::io::Read;
use std::path::{Path, PathBuf};

use clap::Args;

use meta_lang::doc;
use meta_lang::driver::{self, DEFAULT_SPEC};
use meta_lang::intel::{contract, diff, query, reconcile, scan};
use meta_lang::ops;
use meta_lang::report::{self, Format};
use meta_lang::serve::{self, ServeConfig};
use meta_lang::style::{paint, Tone};

use crate::{fail, SpecArgs, EXIT_ERROR, EXIT_FAIL, EXIT_PASS};

#[derive(Args)]
pub struct ScanArgs {
    /// Directory to scan (default: current directory).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Show a specific section: units, groups, cycles, one-way, external, hotspots, cochange.
    #[arg(long)]
    pub section: Option<String>,
    /// Maximum rows per section (0 = unlimited).
    #[arg(long, default_value_t = 15)]
    pub limit: usize,
    /// Number of Git commits to inspect for churn & co-change (0 = disable).
    #[arg(long, default_value_t = 300)]
    pub git_window: usize,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct ReconcileArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Number of Git commits for cross-component co-change (0 = disable).
    #[arg(long, default_value_t = 300)]
    pub git_window: usize,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct MapArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Emit Mermaid architecture diagram.
    #[arg(long)]
    pub mermaid: bool,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct ContractArgs {
    /// One or more files to project edit contracts for (or `-` to read paths from stdin).
    #[arg(required = true)]
    pub files: Vec<String>,
    /// Path to the spec.
    #[arg(long, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct InspectArgs {
    /// Entity IDs to inspect (component, adr, req, machine, decision, law).
    #[arg(required = true)]
    pub ids: Vec<String>,
    /// Path to the spec.
    #[arg(long, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Token budget (0 = unlimited).
    #[arg(long, default_value_t = 2500)]
    pub max_tokens: usize,
    /// Include bounded source snippets for locked symbols.
    #[arg(long)]
    pub snippets: bool,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct HistoryArgs {
    /// Entity IDs to inspect history for (component, adr, req).
    #[arg(required = true)]
    pub ids: Vec<String>,
    /// Path to the spec.
    #[arg(long, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Maximum Git commits to display.
    #[arg(long, default_value_t = 20)]
    pub commits: usize,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct DiffArgs {
    /// Base Git revision to compare against (default: HEAD).
    #[arg(long, default_value = "HEAD")]
    pub base: String,
    /// Optional target Git revision (default: working tree).
    pub head: Option<String>,
    /// Path to the spec.
    #[arg(long, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Exit 1 if any breaking contract change is detected.
    #[arg(long)]
    pub fail_on_breaking: bool,
    /// Render as collapsible GitHub PR comment Markdown.
    #[arg(long)]
    pub pr_comment: bool,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct SetupArgs {
    /// Path to the spec to create (default: gate.meta).
    #[arg(default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Repository root (default: current directory).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Overwrite an existing spec or skill files.
    #[arg(long)]
    pub force: bool,
    /// Skip installing Agent Skills.
    #[arg(long)]
    pub no_skills: bool,
    /// Emit JSON summary.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct WatchArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Git ref to diff against.
    #[arg(long)]
    pub base: Option<String>,
    /// Polling interval in milliseconds.
    #[arg(long, default_value_t = 250)]
    pub interval_ms: u64,
    /// Stream NDJSON events instead of human output.
    #[arg(long)]
    pub ndjson: bool,
    /// Stop after N events (useful for scripts and tests).
    #[arg(long, hide = true)]
    pub max_events: Option<usize>,
}

#[derive(Args)]
pub struct DoctorArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct DocArgs {
    /// Topic to read (omit to list all offline topics).
    pub topic: Option<String>,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct ServeArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Bind address (default: 127.0.0.1).
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    /// Port to listen on (default: 5273; 0 = random).
    #[arg(long, default_value_t = 5273)]
    pub port: u16,
    /// Serve read-only JSON API only without the embedded Workbench UI.
    #[arg(long)]
    pub api_only: bool,
}

pub fn cmd_scan(a: ScanArgs, color_out: bool) -> u8 {
    let root = a.root.unwrap_or_else(|| PathBuf::from("."));
    let rep = scan::run(
        &root,
        &scan::ScanOptions {
            git_window: a.git_window,
            limit: a.limit,
            section: a.section.clone(),
        },
    );
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep).expect("json"));
    } else {
        print!(
            "{}",
            scan::render_human(&rep, a.section.as_deref(), color_out)
        );
    }
    EXIT_PASS
}

pub fn cmd_reconcile(a: ReconcileArgs, color_out: bool, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec.spec, a.spec.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let rep = reconcile::run(&gate, &loaded.spec_rel, &loaded.root, a.git_window);
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep).expect("json"));
    } else {
        print!("{}", reconcile::render_human(&rep, color_out));
    }
    EXIT_PASS
}

pub fn cmd_map(a: MapArgs, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec.spec, a.spec.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let m = query::build_map(&gate, &loaded.spec_rel, &loaded.root);
    if a.json {
        println!("{}", serde_json::to_string_pretty(&m).expect("json"));
    } else if a.mermaid {
        print!("{}", query::render_map_mermaid(&m));
    } else {
        print!("{}", query::render_map_markdown(&m));
    }
    EXIT_PASS
}

pub fn cmd_contract(a: ContractArgs, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec, a.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let mut targets = Vec::new();
    for f in &a.files {
        if f == "-" {
            let mut buf = String::new();
            let _ = std::io::stdin().read_to_string(&mut buf);
            for line in buf.lines() {
                let t = line.trim();
                if !t.is_empty() {
                    targets.push(t.to_string());
                }
            }
        } else {
            targets.push(f.clone());
        }
    }
    let contracts: Vec<_> = targets
        .iter()
        .map(|f| contract::build(&gate, &loaded.spec_rel, &loaded.root, f))
        .collect();
    if a.json {
        if contracts.len() == 1 {
            println!(
                "{}",
                serde_json::to_string_pretty(&contracts[0]).expect("json")
            );
        } else {
            println!(
                "{}",
                serde_json::to_string_pretty(&contracts).expect("json")
            );
        }
    } else {
        for (i, c) in contracts.iter().enumerate() {
            if i > 0 {
                println!("\n---\n");
            }
            print!("{}", contract::render_markdown(c));
        }
    }
    EXIT_PASS
}

pub fn cmd_inspect(a: InspectArgs, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec, a.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for id in &a.ids {
        match query::inspect_entity(&gate, id, a.max_tokens, a.snippets, &loaded.root) {
            Some(p) => found.push(p),
            None => missing.push(id.clone()),
        }
    }
    if found.is_empty() {
        return fail(
            &format!("no matching entity found for: {}", missing.join(", ")),
            color_err,
        );
    }
    if a.json {
        if found.len() == 1 {
            println!("{}", serde_json::to_string_pretty(&found[0]).expect("json"));
        } else {
            println!("{}", serde_json::to_string_pretty(&found).expect("json"));
        }
    } else {
        for (i, p) in found.iter().enumerate() {
            if i > 0 {
                println!("\n---\n");
            }
            print!("{}", p.markdown);
        }
    }
    if missing.is_empty() {
        EXIT_PASS
    } else {
        eprintln!(
            "{} not found: {}",
            paint("warning:", Tone::Warn, color_err),
            missing.join(", ")
        );
        EXIT_FAIL
    }
}

pub fn cmd_history(a: HistoryArgs, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec, a.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let mut items = Vec::new();
    let mut missing = Vec::new();
    for id in &a.ids {
        match query::build_history(&gate, &loaded.spec_rel, &loaded.root, id, a.commits) {
            Some(h) => items.push(h),
            None => missing.push(id.clone()),
        }
    }
    if items.is_empty() {
        return fail(
            &format!("no matching entity found for: {}", missing.join(", ")),
            color_err,
        );
    }
    if a.json {
        if items.len() == 1 {
            println!("{}", serde_json::to_string_pretty(&items[0]).expect("json"));
        } else {
            println!("{}", serde_json::to_string_pretty(&items).expect("json"));
        }
    } else {
        for (i, h) in items.iter().enumerate() {
            if i > 0 {
                println!("\n---\n");
            }
            print!("{}", query::render_history_markdown(h));
        }
    }
    if missing.is_empty() {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

pub fn cmd_diff(a: DiffArgs, color_err: bool) -> u8 {
    let loaded = match driver::load(&a.spec, a.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let rep = match diff::run(&loaded.root, &loaded.spec_rel, &a.base, a.head.as_deref()) {
        Ok(r) => r,
        Err(e) => return fail(&e, color_err),
    };
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep).expect("json"));
    } else if a.pr_comment {
        print!("{}", diff::render_pr_comment(&rep));
    } else {
        print!("{}", diff::render_human(&rep));
    }
    if a.fail_on_breaking && rep.breaking_count > 0 {
        EXIT_FAIL
    } else {
        EXIT_PASS
    }
}

pub fn cmd_setup(a: SetupArgs, color_out: bool, color_err: bool) -> u8 {
    let root = a.root.unwrap_or_else(|| PathBuf::from("."));
    match ops::run_setup(
        &root,
        &ops::SetupOptions {
            spec: a.spec,
            force: a.force,
            install_skills: !a.no_skills,
            json: a.json,
        },
        color_out,
    ) {
        Ok(_) => EXIT_PASS,
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_watch(a: WatchArgs, color_out: bool, color_err: bool) -> u8 {
    match ops::run_watch(
        &a.spec.spec,
        a.spec.root.as_deref(),
        a.base,
        a.interval_ms,
        a.ndjson,
        a.max_events,
        color_out,
    ) {
        Ok(()) => EXIT_PASS,
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_doctor(a: DoctorArgs, color_out: bool) -> u8 {
    let rep = ops::run_doctor(&a.spec.spec, a.spec.root.as_deref());
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep).expect("json"));
    } else {
        print!("{}", ops::render_doctor(&rep, color_out));
    }
    if rep.healthy {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

pub fn cmd_doc(a: DocArgs, color_err: bool) -> u8 {
    match a.topic {
        None => {
            if a.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(doc::TOPICS).expect("json")
                );
            } else {
                print!("{}", doc::render_index());
            }
            EXIT_PASS
        }
        Some(slug) => match doc::find(&slug) {
            Some(t) => {
                if a.json {
                    println!("{}", serde_json::to_string_pretty(t).expect("json"));
                } else {
                    println!("{}", t.body);
                }
                EXIT_PASS
            }
            None => fail(
                &format!("unknown doc topic `{slug}`; run `meta doc` to list topics"),
                color_err,
            ),
        },
    }
}

pub fn cmd_serve(a: ServeArgs, color_out: bool, color_err: bool) -> u8 {
    let cfg = ServeConfig {
        spec: a.spec.spec,
        root: a.spec.root,
        host: a.host,
        port: a.port,
        api_only: a.api_only,
    };
    match serve::run_server(cfg, color_out) {
        Ok(()) => EXIT_PASS,
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_claude_session_start(spec: &Path) -> u8 {
    let Ok(loaded) = driver::load(spec, None) else {
        return EXIT_PASS;
    };
    let compiled = loaded.compile();
    let Some(gate) = compiled.gate else {
        return EXIT_PASS;
    };
    let map = query::build_map(&gate, &loaded.spec_rel, &loaded.root);
    let md = query::render_map_markdown(&map);
    let index_block = session_index_block(&gate, &loaded.root);
    let payload = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": format!(
                "{md}{index_block}\nBefore editing any file, run `meta contract <file>` to inspect its forbidden imports, locked symbols, governing ADRs, and Cognition Index entry. After editing, refresh the entries of the files you changed (`meta index plan`, then `meta index set`)."
            )
        }
    });
    println!("{payload}");
    EXIT_PASS
}

/// Deliver the whole Cognition Index at session start (and after compaction)
/// when it fits the budget; otherwise point at the chunked reader.
fn session_index_block(gate: &meta_lang::ir::Gate, root: &Path) -> String {
    const BUDGET_TOKENS: usize = 8_000;
    let scope = meta_lang::intel::index::resolve_scope(Some(gate), None);
    let Ok(text) = std::fs::read_to_string(root.join(&scope.index)) else {
        return String::new();
    };
    let tokens = meta_lang::intel::estimate_tokens(&text);
    if tokens <= BUDGET_TOKENS {
        format!(
            "\n## Cognition Index (`{}`, ~{tokens} tokens, delivered in full)\n```text\n{}```\n",
            scope.index, text
        )
    } else {
        format!(
            "\nThe Cognition Index `{}` (~{tokens} tokens) is too large to inject. Read all of it before working: `meta index show --max-tokens 12000 --cursor 0` and continue with each printed cursor (or MCP `meta_index_overview`).\n",
            scope.index
        )
    }
}

pub fn cmd_hook_install(target: &str, spec: &Path, color_out: bool, color_err: bool) -> u8 {
    let root = spec
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let spec_rel = spec
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(DEFAULT_SPEC);
    match ops::install_hooks(root, target, spec_rel) {
        Ok(actions) => {
            for a in actions {
                println!("{} {a}", paint("ok", Tone::Ok, color_out));
            }
            EXIT_PASS
        }
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_hook_uninstall(target: &str, color_out: bool, color_err: bool) -> u8 {
    match ops::uninstall_hooks(Path::new("."), target) {
        Ok(actions) => {
            if actions.is_empty() {
                println!("no meta-lang hooks found to remove");
            } else {
                for a in actions {
                    println!("{} {a}", paint("ok", Tone::Ok, color_out));
                }
            }
            EXIT_PASS
        }
        Err(e) => fail(&e, color_err),
    }
}

fn load_and_compile(
    spec: &Path,
    root: Option<&Path>,
    color_err: bool,
) -> Result<(driver::Loaded, meta_lang::ir::Gate), u8> {
    let loaded = driver::load(spec, root).map_err(|e| fail(&e, color_err))?;
    let compiled = loaded.compile();
    if compiled.has_errors() {
        eprint!(
            "{}",
            report::render_diagnostics(
                &compiled.diagnostics,
                &loaded.src,
                Format::Human,
                color_err
            )
        );
        return Err(EXIT_ERROR);
    }
    let gate = compiled.gate.ok_or(EXIT_ERROR)?;
    Ok((loaded, gate))
}

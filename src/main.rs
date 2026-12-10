use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

use meta_lang::driver::{self, DEFAULT_SPEC};
use meta_lang::emit::{self, Emit};
use meta_lang::engine::{self, Options};
use meta_lang::hook::{self, Guard};
use meta_lang::report::{self, Format, RenderOptions};
use meta_lang::style::{paint, Tone};
use meta_lang::{fmt, init, lock, lsp};

const EXIT_PASS: u8 = 0;
const EXIT_FAIL: u8 = 1;
const EXIT_ERROR: u8 = 2;

#[derive(Parser)]
#[command(
    name = "meta",
    version,
    about = "Formally verify specifications and compile them into deterministic Quality Gates.",
    long_about = "meta-lang is a formal specification language that verifies your spec first\n\
                  (refinement types, algebraic laws, exhaustive/conflict-free decision tables,\n\
                  bounded model-checked state machines) and compiles it directly into an\n\
                  executable Quality Gate for your codebase, CI, and AI coding agents.",
    after_help = "Exit codes: 0 = verified / gate passed, 1 = gate failed, 2 = spec or usage error.\n\
                  Docs: https://github.com/karamage/meta-lang"
)]
struct Cli {
    /// When to use colors: auto, always or never (auto honors NO_COLOR).
    #[arg(long, global = true, default_value = "auto", value_parser = ["auto", "always", "never"])]
    color: String,

    /// Shorthand for --color never.
    #[arg(long, global = true)]
    no_color: bool,

    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Formally verify types, laws, decision tables, and state machines without running commands.
    Verify(VerifyArgs),
    /// Formally verify the spec, compile it, and execute the full Quality Gate.
    Check(CheckArgs),
    /// Compile the spec and emit derived artifacts (markdown, tla, smt2, agent-prompt, json, plan, github-actions).
    Compile(CompileArgs),
    /// Start the built-in Language Server Protocol (JSON-RPC 2.0) server over stdio.
    Lsp,
    /// Pin the spec and every protected file in meta.lock (human maintainers only).
    Lock(LockArgs),
    /// Format .meta files canonically.
    Fmt(FmtArgs),
    /// Create a starter gate.meta for this project.
    Init(InitArgs),
    /// Agent hook integrations (Claude Code).
    #[command(subcommand)]
    Hook(HookCmd),
}

#[derive(Args)]
struct SpecArgs {
    /// Path to the spec.
    #[arg(default_value = DEFAULT_SPEC)]
    spec: PathBuf,
    /// Directory globs are relative to (default: the spec's directory).
    #[arg(long)]
    root: Option<PathBuf>,
}

#[derive(Args)]
struct VerifyArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// Output format: human, agent, json, github or sarif.
    #[arg(long, short, default_value = "human", value_parser = parse_format)]
    format: Format,
}

#[derive(Args)]
struct CheckArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// Output format: human, agent, json, github or sarif.
    #[arg(long, short, default_value = "human", value_parser = parse_format)]
    format: Format,
    /// Git ref to diff against (overrides the spec's `base`).
    #[arg(long)]
    base: Option<String>,
    /// Only run these requirement ids (the integrity check always runs).
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// Stop at the first failing check.
    #[arg(long)]
    fail_fast: bool,
    /// Show passing checks too.
    #[arg(long, short)]
    verbose: bool,
    /// Downgrade changes to protected files to warnings (for humans editing the gate).
    #[arg(long)]
    allow_ruler_changes: bool,
}

#[derive(Args)]
struct CompileArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// What to emit: plan, json, markdown, tla, smt2, agent-prompt or github-actions.
    #[arg(long, short, default_value = "plan", value_parser = parse_emit)]
    emit: Emit,
    /// Write the output to a file instead of stdout.
    #[arg(long, short)]
    output: Option<PathBuf>,
    /// Format for compiler diagnostics: human, json or sarif.
    #[arg(long, default_value = "human", value_parser = parse_format)]
    message_format: Format,
}

#[derive(Args)]
struct LockArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// Verify meta.lock instead of writing it; exit 1 on drift.
    #[arg(long)]
    check: bool,
}

#[derive(Args)]
struct FmtArgs {
    /// Files to format (default: gate.meta).
    files: Vec<PathBuf>,
    /// Report files that are not formatted instead of rewriting them.
    #[arg(long)]
    check: bool,
}

#[derive(Args)]
struct InitArgs {
    /// Where to write the spec.
    #[arg(default_value = DEFAULT_SPEC)]
    spec: PathBuf,
    /// Also install Claude Code hooks into .claude/settings.json.
    #[arg(long)]
    claude: bool,
    /// Overwrite an existing spec.
    #[arg(long)]
    force: bool,
}

#[derive(Subcommand)]
enum HookCmd {
    /// Stop hook: keep the agent working until the gate passes.
    ClaudeStop {
        #[arg(long, default_value = DEFAULT_SPEC)]
        spec: PathBuf,
        /// Let the agent stop after this many consecutive failed attempts (0 = never).
        #[arg(long, default_value_t = 0)]
        max_blocks: u32,
    },
    /// PreToolUse hook: refuse edits to protected files.
    ClaudeGuard {
        #[arg(long, default_value = DEFAULT_SPEC)]
        spec: PathBuf,
    },
}

fn parse_format(s: &str) -> Result<Format, String> {
    Format::parse(s).ok_or_else(|| format!("expected one of: {}", Format::NAMES.join(", ")))
}

fn parse_emit(s: &str) -> Result<Emit, String> {
    Emit::parse(s).ok_or_else(|| format!("expected one of: {}", Emit::NAMES.join(", ")))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let decide = |tty: bool| match (cli.no_color, cli.color.as_str()) {
        (true, _) | (_, "never") => false,
        (_, "always") => true,
        _ => std::env::var_os("NO_COLOR").is_none() && tty,
    };
    let color_out = decide(std::io::stdout().is_terminal());
    let color_err = decide(std::io::stderr().is_terminal());
    let code = match cli.command {
        Cmd::Verify(a) => cmd_verify(a, color_out, color_err),
        Cmd::Check(a) => cmd_check(a, color_out, color_err),
        Cmd::Compile(a) => cmd_compile(a, color_err),
        Cmd::Lsp => match lsp::serve_stdio() {
            Ok(()) => EXIT_PASS,
            Err(e) => fail(&format!("lsp error: {e}"), color_err),
        },
        Cmd::Lock(a) => cmd_lock(a, color_err),
        Cmd::Fmt(a) => cmd_fmt(a, color_err),
        Cmd::Init(a) => cmd_init(a, color_out),
        Cmd::Hook(HookCmd::ClaudeStop { spec, max_blocks }) => cmd_claude_stop(&spec, max_blocks),
        Cmd::Hook(HookCmd::ClaudeGuard { spec }) => cmd_claude_guard(&spec),
    };
    ExitCode::from(code)
}

fn fail(msg: &str, color: bool) -> u8 {
    eprintln!("{} {msg}", paint("error:", Tone::Error, color));
    EXIT_ERROR
}

fn cmd_verify(a: VerifyArgs, color_out: bool, color_err: bool) -> u8 {
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let compiled = loaded.compile();
    if compiled.has_errors() {
        let text =
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, a.format, color_out);
        print!("{text}");
        return EXIT_ERROR;
    }
    if !compiled.diagnostics.is_empty() && a.format == Format::Human {
        eprint!(
            "{}",
            report::render_diagnostics(
                &compiled.diagnostics,
                &loaded.src,
                Format::Human,
                color_err
            )
        );
    }
    let gate = compiled.gate.expect("verified without errors");
    print!(
        "{}",
        report::render_verify(&gate, &loaded.spec_rel, a.format, color_out)
    );
    EXIT_PASS
}

fn cmd_check(a: CheckArgs, color_out: bool, color_err: bool) -> u8 {
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let compiled = loaded.compile();
    if compiled.has_errors() {
        let text =
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, a.format, color_out);
        print!("{text}");
        return EXIT_ERROR;
    }
    if !compiled.diagnostics.is_empty() && a.format == Format::Human {
        eprint!(
            "{}",
            report::render_diagnostics(
                &compiled.diagnostics,
                &loaded.src,
                Format::Human,
                color_err
            )
        );
    }
    let gate = compiled.gate.expect("compiled without errors");
    let known: Vec<&str> = gate
        .requirements
        .iter()
        .filter_map(|r| r.id.as_deref())
        .collect();
    for id in &a.only {
        if !known.contains(&id.as_str()) {
            let mut msg = format!(
                "--only: no requirement with id `{id}` in {}",
                loaded.spec_rel
            );
            if let Some(s) = meta_lang::diag::suggest(id, known.iter().copied()) {
                msg.push_str(&format!("\nhint: did you mean `{s}`?"));
            }
            return fail(&msg, color_err);
        }
    }
    let opts = Options {
        root: loaded.root.clone(),
        spec_rel: loaded.spec_rel.clone(),
        base: a.base,
        only: a.only,
        fail_fast: a.fail_fast,
        allow_ruler_changes: a.allow_ruler_changes,
    };
    let rep = engine::run(&gate, &opts);
    let text = report::render(
        &rep,
        a.format,
        &RenderOptions {
            color: color_out,
            verbose: a.verbose,
        },
    );
    print!("{text}");
    if a.format == Format::Github {
        if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") {
            let summary = format!(
                "### meta-lang: {} {}\n\n```\n{}```\n",
                rep.gate,
                if rep.passed {
                    "passed ✅"
                } else {
                    "failed ❌"
                },
                report::render(
                    &rep,
                    Format::Agent,
                    &RenderOptions {
                        color: false,
                        verbose: false
                    }
                )
            );
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
            {
                let _ = f.write_all(summary.as_bytes());
            }
        }
    }
    if rep.passed {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

fn cmd_compile(a: CompileArgs, color_err: bool) -> u8 {
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let compiled = loaded.compile();
    let diag_format = match a.message_format {
        Format::Json => Format::Json,
        Format::Sarif => Format::Sarif,
        _ => Format::Human,
    };
    if !compiled.diagnostics.is_empty() {
        eprint!(
            "{}",
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, diag_format, color_err)
        );
    }
    let Some(gate) = compiled.gate else {
        return EXIT_ERROR;
    };
    let out = emit::emit(&gate, &loaded.spec_rel, a.emit);
    match a.output {
        Some(path) => {
            if let Err(e) = std::fs::write(&path, out) {
                return fail(&format!("cannot write {}: {e}", path.display()), color_err);
            }
            eprintln!("{} {}", paint("wrote", Tone::Ok, color_err), path.display());
        }
        None => print!("{out}"),
    }
    EXIT_PASS
}

fn cmd_lock(a: LockArgs, color: bool) -> u8 {
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color),
    };
    let compiled = loaded.compile();
    if compiled.has_errors() {
        eprint!(
            "{}",
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, Format::Human, color)
        );
        return EXIT_ERROR;
    }
    let gate = compiled.gate.expect("compiled");
    let ws = engine::workspace::Workspace::scan(&loaded.root, "HEAD");
    let pinned = lock::pinned_files(&gate, &loaded.spec_rel, &ws.files);
    let entries = match lock::compute(&loaded.root, &pinned) {
        Ok(e) => e,
        Err(e) => return fail(&format!("cannot hash files: {e}"), color),
    };
    let lock_path = loaded.root.join(lock::LOCK_FILE);
    if a.check {
        let Ok(text) = std::fs::read_to_string(&lock_path) else {
            return fail("meta.lock does not exist; run `meta lock`", color);
        };
        let locked = match lock::parse(&text) {
            Ok(l) => l,
            Err(e) => return fail(&format!("meta.lock: {e}"), color),
        };
        let drift = lock::diff(&locked, &entries);
        if drift.is_empty() {
            println!(
                "{} {} files match meta.lock",
                paint("ok", Tone::Ok, color),
                entries.len()
            );
            return EXIT_PASS;
        }
        for d in drift {
            println!("{} {}", paint("drift", Tone::Error, color), d.describe());
        }
        return EXIT_FAIL;
    }
    if let Err(e) = std::fs::write(&lock_path, lock::render(&gate, &entries)) {
        return fail(&format!("cannot write meta.lock: {e}"), color);
    }
    println!(
        "{} meta.lock ({} files)",
        paint("locked", Tone::Ok, color),
        entries.len()
    );
    for path in entries.keys() {
        println!("  {path}");
    }
    println!(
        "{}",
        paint(
            "commit meta.lock together with the spec; agents must not regenerate it",
            Tone::Dim,
            color
        )
    );
    EXIT_PASS
}

fn cmd_fmt(a: FmtArgs, color: bool) -> u8 {
    let files = if a.files.is_empty() {
        vec![PathBuf::from(DEFAULT_SPEC)]
    } else {
        a.files
    };
    let mut status = EXIT_PASS;
    for path in files {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                status = fail(&format!("cannot read {}: {e}", path.display()), color);
                continue;
            }
        };
        match fmt::format(&text) {
            Ok(formatted) if formatted == text => {}
            Ok(formatted) => {
                if a.check {
                    println!(
                        "{} {}",
                        paint("would reformat", Tone::Warn, color),
                        path.display()
                    );
                    if status == EXIT_PASS {
                        status = EXIT_FAIL;
                    }
                } else if let Err(e) = std::fs::write(&path, formatted) {
                    status = fail(&format!("cannot write {}: {e}", path.display()), color);
                } else {
                    println!("{} {}", paint("formatted", Tone::Ok, color), path.display());
                }
            }
            Err(diags) => {
                let src = meta_lang::diag::Source::new(path.display().to_string(), text);
                eprint!(
                    "{}",
                    report::render_diagnostics(&diags, &src, Format::Human, color)
                );
                status = EXIT_ERROR;
            }
        }
    }
    status
}

fn cmd_init(a: InitArgs, color: bool) -> u8 {
    let dir = a
        .spec
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir_abs = dir.canonicalize().unwrap_or(dir.clone());
    let spec_rel = a
        .spec
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| DEFAULT_SPEC.into());
    let project = init::detect(&dir_abs);
    if a.spec.exists() && !a.force {
        if !a.claude {
            return fail(
                &format!(
                    "{} already exists (use --force to overwrite)",
                    a.spec.display()
                ),
                color,
            );
        }
    } else {
        if let Err(e) = std::fs::write(&a.spec, init::template(&dir_abs, project)) {
            return fail(&format!("cannot write {}: {e}", a.spec.display()), color);
        }
        println!(
            "{} {} ({} project detected)",
            paint("created", Tone::Ok, color),
            a.spec.display(),
            project.name()
        );
    }
    if a.claude {
        let settings = dir.join(".claude").join("settings.json");
        match init::install_claude_hooks(&settings, &spec_rel) {
            Ok(true) => println!(
                "{} {} (PreToolUse guard + Stop gate)",
                paint("updated", Tone::Ok, color),
                settings.display()
            ),
            Ok(false) => println!(
                "{} {} already has meta hooks",
                paint("ok", Tone::Ok, color),
                settings.display()
            ),
            Err(e) => return fail(&e, color),
        }
    }
    let spec = a.spec.display();
    println!("\nnext steps:");
    println!("  1. edit {spec}: model your domain types, decisions, state machines, and rules");
    println!(
        "  2. meta verify {spec}                 formally verify the spec itself in milliseconds"
    );
    println!(
        "  3. meta check --allow-ruler-changes   run the compiled quality gate while iterating"
    );
    println!("  4. meta lock && git add {spec} meta.lock && git commit -m \"Add quality gate\"");
    if !a.claude {
        println!("  5. meta init --claude                 wire PreToolUse guard + Stop gate into Claude Code");
    }
    EXIT_PASS
}

fn read_stdin_json() -> serde_json::Value {
    let mut s = String::new();
    let _ = std::io::stdin().read_to_string(&mut s);
    serde_json::from_str(&s).unwrap_or(serde_json::Value::Null)
}

fn cmd_claude_stop(spec: &Path, max_blocks: u32) -> u8 {
    let _payload = read_stdin_json();
    let loaded = match driver::load(spec, None) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("meta: {e}");
            return EXIT_PASS;
        }
    };
    let compiled = loaded.compile();
    if compiled.has_errors() {
        eprint!(
            "{}",
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, Format::Agent, false)
        );
        return 2;
    }
    let gate = compiled.gate.expect("compiled");
    let rep = engine::run(
        &gate,
        &Options {
            root: loaded.root.clone(),
            spec_rel: loaded.spec_rel.clone(),
            base: None,
            only: vec![],
            fail_fast: false,
            allow_ruler_changes: false,
        },
    );
    if rep.passed {
        hook::reset_counter(&loaded.root);
        return EXIT_PASS;
    }
    let n = hook::bump_counter(&loaded.root);
    if max_blocks > 0 && n > max_blocks {
        hook::reset_counter(&loaded.root);
        eprintln!("meta: gate still failing after {max_blocks} attempts; allowing stop so a human can take over");
        return EXIT_PASS;
    }
    eprint!(
        "{}",
        report::render(
            &rep,
            Format::Agent,
            &RenderOptions {
                color: false,
                verbose: false
            }
        )
    );
    2
}

fn cmd_claude_guard(spec: &Path) -> u8 {
    let payload = read_stdin_json();
    let Ok(loaded) = driver::load(spec, None) else {
        return EXIT_PASS;
    };
    let compiled = loaded.compile();
    let Some(gate) = compiled.gate else {
        let guard_spec = |p: &str| p.ends_with(&loaded.spec_rel);
        let (paths, _) = hook::tool_targets(&payload);
        if paths.iter().any(|p| guard_spec(p)) {
            eprintln!(
                "BLOCKED by meta-lang quality gate: `{}` is the gate spec and is protected.",
                loaded.spec_rel
            );
            return 2;
        }
        return EXIT_PASS;
    };
    let guard = Guard {
        gate: &gate,
        spec_rel: &loaded.spec_rel,
    };
    let result = guard.check(&loaded.root, &payload);
    if !result.stderr.is_empty() {
        eprint!("{}", result.stderr);
    }
    result.code as u8
}

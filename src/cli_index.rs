//! `meta index ...`: author, verify, deliver, and query the Cognition Index.

use std::io::Read;
use std::path::PathBuf;

use clap::{Args, Subcommand};

use meta_lang::driver::DEFAULT_SPEC;
use meta_lang::engine::cognition::{ApplyRequest, EntryInput};
use meta_lang::index_ops::{self, Ctx};
use meta_lang::intel::index;
use meta_lang::style::{paint, Tone};

use crate::{fail, EXIT_ERROR, EXIT_FAIL, EXIT_PASS};

#[derive(Args, Clone)]
pub struct IndexCommon {
    /// Spec that declares the index scope with `files <glob> must be indexed`.
    #[arg(long, global = true, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Repository root (default: the spec's directory).
    #[arg(long, global = true)]
    pub root: Option<PathBuf>,
    /// Index file to use when the gate declares several (default: meta.index).
    #[arg(long, global = true)]
    pub index: Option<String>,
}

#[derive(Args)]
pub struct IndexArgs {
    #[command(flatten)]
    pub common: IndexCommon,
    #[command(subcommand)]
    pub cmd: IndexCmd,
}

#[derive(Subcommand)]
pub enum IndexCmd {
    /// Create the index with the starter tag dictionary.
    Init {
        /// Overwrite an existing index (drops every entry).
        #[arg(long)]
        force: bool,
    },
    /// Report fresh, stale, missing, invalid, and orphan entries (exit 1 on drift).
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Print the authoring work queue with evidence (hash, symbols, imports, dependents).
    Plan {
        /// Restrict the queue to these files.
        files: Vec<String>,
        /// Maximum work items (0 = all).
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Write one entry (validated, hash-bound, atomic).
    Set {
        /// File the entry describes.
        file: String,
        /// <Layer><Domain><Importance>, e.g. KG9 (the scale is computed).
        #[arg(long)]
        tags: String,
        /// F: what the file is responsible for.
        #[arg(long = "f")]
        function: String,
        /// R: files to read together with it (comma-separated or repeated).
        #[arg(long = "r", value_delimiter = ',')]
        relations: Vec<String>,
        /// A: identifiers callers depend on (comma-separated or repeated).
        #[arg(long = "a", value_delimiter = ',')]
        api: Vec<String>,
        /// S: non-obvious constraints that must not be broken.
        #[arg(long = "s")]
        subtle: Option<String>,
        /// Source hash you read (from `meta index plan`); refuses the write if the file changed since.
        #[arg(long)]
        sha: Option<String>,
    },
    /// Apply a JSON batch (array of entries, or {upsert, confirm, remove}) all-or-nothing.
    Apply {
        /// Batch file, or `-` for stdin.
        file: String,
    },
    /// Re-bind entries to the current source after re-reading it (validation still runs).
    Confirm {
        #[arg(required = true)]
        files: Vec<String>,
    },
    /// Remove entries.
    Rm {
        #[arg(required = true)]
        files: Vec<String>,
    },
    /// Print the whole index (or selected entries), in token-budgeted chunks.
    Show {
        /// Only these files' entries.
        files: Vec<String>,
        /// Chunk budget in tokens (0 = one chunk).
        #[arg(long, default_value_t = 0)]
        max_tokens: usize,
        /// Chunk to print.
        #[arg(long, default_value_t = 0)]
        cursor: usize,
        #[arg(long)]
        json: bool,
    },
    /// Files that must be re-checked when this one changes (reverse R closure + importers).
    Impact {
        file: String,
        #[arg(long, default_value_t = 3)]
        depth: usize,
        #[arg(long)]
        json: bool,
    },
    /// Search entries (every term must match).
    Search {
        #[arg(required = true)]
        query: Vec<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Coverage, compression, and tag distribution.
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// Rewrite the index canonically (sorted sections and entries).
    Fmt {
        /// Report instead of rewriting; exit 1 if not canonical.
        #[arg(long)]
        check: bool,
    },
}

fn json<T: serde::Serialize>(v: &T) {
    println!("{}", serde_json::to_string_pretty(v).expect("json"));
}

fn report_apply(ctx: &Ctx, req: &ApplyRequest, color_out: bool, color_err: bool) -> u8 {
    match ctx.apply(req) {
        Ok(r) => {
            println!(
                "{} {}",
                paint("ok", Tone::Ok, color_out),
                index_ops::render_apply(&r)
            );
            EXIT_PASS
        }
        Err(errs) => {
            for e in &errs {
                eprintln!("{} {e}", paint("rejected:", Tone::Error, color_err));
            }
            eprintln!("nothing was written");
            EXIT_FAIL
        }
    }
}

pub fn cmd_index(a: IndexArgs, color_out: bool, color_err: bool) -> u8 {
    let c = &a.common;
    let ctx = match index_ops::open(&c.spec, c.root.as_deref(), c.index.as_deref()) {
        Ok(x) => x,
        Err(e) => return fail(&e, color_err),
    };
    match a.cmd {
        IndexCmd::Init { force } => match ctx.init(force) {
            Ok(msg) => {
                println!("{} {msg}", paint("ok", Tone::Ok, color_out));
                EXIT_PASS
            }
            Err(e) => fail(&e, color_err),
        },
        IndexCmd::Status { json: as_json } => {
            let audit = index::audit(&ctx.ws, &ctx.scope);
            if as_json {
                json(&audit);
            } else {
                print!("{}", index_ops::render_status(&audit, &ctx.scope));
            }
            if audit.is_clean() {
                EXIT_PASS
            } else {
                EXIT_FAIL
            }
        }
        IndexCmd::Plan {
            files,
            limit,
            json: as_json,
        } => {
            let p = index::plan(&ctx.ws, ctx.gate.as_ref(), &ctx.scope, &files, limit);
            if as_json {
                json(&p);
            } else {
                print!("{}", index::render_plan_markdown(&p));
            }
            EXIT_PASS
        }
        IndexCmd::Set {
            file,
            tags,
            function,
            relations,
            api,
            subtle,
            sha,
        } => {
            let req = ApplyRequest {
                upserts: vec![EntryInput {
                    path: file,
                    tags,
                    f: function,
                    r: relations,
                    a: api,
                    s: subtle,
                    source_sha: sha,
                }],
                ..ApplyRequest::default()
            };
            report_apply(&ctx, &req, color_out, color_err)
        }
        IndexCmd::Apply { file } => {
            let text = if file == "-" {
                let mut buf = String::new();
                if std::io::stdin().read_to_string(&mut buf).is_err() {
                    return fail("cannot read stdin", color_err);
                }
                buf
            } else {
                match std::fs::read_to_string(&file) {
                    Ok(t) => t,
                    Err(e) => return fail(&format!("cannot read {file}: {e}"), color_err),
                }
            };
            match index_ops::parse_batch(&text) {
                Ok(req) => report_apply(&ctx, &req, color_out, color_err),
                Err(e) => fail(&e, color_err),
            }
        }
        IndexCmd::Confirm { files } => report_apply(
            &ctx,
            &ApplyRequest {
                confirms: files,
                ..ApplyRequest::default()
            },
            color_out,
            color_err,
        ),
        IndexCmd::Rm { files } => report_apply(
            &ctx,
            &ApplyRequest {
                removes: files,
                ..ApplyRequest::default()
            },
            color_out,
            color_err,
        ),
        IndexCmd::Show {
            files,
            max_tokens,
            cursor,
            json: as_json,
        } => {
            let Some(text) = ctx.index_text() else {
                return fail(
                    &format!(
                        "`{}` does not exist; run `meta index init`",
                        ctx.scope.index
                    ),
                    color_err,
                );
            };
            if !files.is_empty() {
                let idx = meta_lang::engine::cognition::parse(&text);
                let mut code = EXIT_PASS;
                let mut found_entries = Vec::new();
                let mut missing = Vec::new();
                for f in &files {
                    let rel = meta_lang::engine::cognition::normalize_rel(&ctx.ws, f);
                    match idx.entries.get(&rel) {
                        Some(e) => {
                            if as_json {
                                found_entries.push(e);
                            } else {
                                println!("{}", e.render_full());
                            }
                        }
                        None => {
                            missing.push(rel.clone());
                            if !as_json {
                                eprintln!(
                                    "{} no entry for `{rel}`",
                                    paint("warning:", Tone::Warn, color_err)
                                );
                            }
                            code = EXIT_FAIL;
                        }
                    }
                }
                if as_json {
                    json(&serde_json::json!({
                        "entries": found_entries,
                        "missing": missing,
                    }));
                }
                return code;
            }
            let budget = if max_tokens == 0 {
                usize::MAX / 8
            } else {
                max_tokens
            };
            let chunks = index::chunks(&ctx.scope.index, &text, budget);
            let Some(chunk) = chunks.get(cursor) else {
                return fail(
                    &format!("cursor {cursor} out of range (0..{})", chunks.len()),
                    color_err,
                );
            };
            if as_json {
                json(chunk);
            } else {
                print!("{}", chunk.text);
                if let Some(next) = chunk.next_cursor {
                    eprintln!(
                        "-- chunk {}/{} of {} @{}; continue with --cursor {next}",
                        chunk.cursor + 1,
                        chunk.chunks,
                        chunk.index,
                        chunk.index_sha
                    );
                }
            }
            EXIT_PASS
        }
        IndexCmd::Impact {
            file,
            depth,
            json: as_json,
        } => {
            let idx = ctx
                .load_index()
                .unwrap_or_else(meta_lang::engine::cognition::Index::starter);
            let i = index::impact(&ctx.ws, ctx.gate.as_ref(), &idx, &file, depth);
            if as_json {
                json(&i);
            } else {
                print!("{}", index::render_impact_markdown(&i));
            }
            EXIT_PASS
        }
        IndexCmd::Search {
            query,
            limit,
            json: as_json,
        } => {
            let Some(idx) = ctx.load_index() else {
                return fail(&format!("`{}` does not exist", ctx.scope.index), color_err);
            };
            let hits = index::search(&idx, &query.join(" "), limit);
            if as_json {
                json(&hits);
            } else if hits.is_empty() {
                println!("no entries match");
            } else {
                for h in &hits {
                    println!("{}", h.entry);
                }
            }
            EXIT_PASS
        }
        IndexCmd::Stats { json: as_json } => {
            let (s, _, _) = index::stats(&ctx.ws, &ctx.scope);
            if as_json {
                json(&s);
            } else {
                println!("{} ({})", s.index, s.scope);
                println!(
                    "  entries {} | in scope {} | fresh {} | stale {} | missing {} | invalid {} | orphan {}",
                    s.entries, s.in_scope, s.fresh, s.stale, s.missing, s.invalid, s.orphan
                );
                println!(
                    "  {} source lines (~{} tokens) in ~{} index tokens: {:.1}x compression",
                    s.covered_lines, s.source_tokens, s.index_tokens, s.compression
                );
                let fmt_map = |m: &std::collections::BTreeMap<String, usize>| {
                    m.iter()
                        .map(|(k, v)| format!("{k}: {v}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                println!("  layers   {}", fmt_map(&s.by_layer));
                println!("  domains  {}", fmt_map(&s.by_domain));
                println!(
                    "  importance {}",
                    s.by_importance
                        .iter()
                        .rev()
                        .map(|(k, v)| format!("{k}: {v}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            EXIT_PASS
        }
        IndexCmd::Fmt { check } => match ctx.fmt(check) {
            Ok(changed) if check && changed => {
                eprintln!(
                    "`{}` is not in canonical form; run `meta index fmt`",
                    ctx.scope.index
                );
                EXIT_FAIL
            }
            Ok(changed) => {
                if !check {
                    println!(
                        "{} `{}` {}",
                        paint("ok", Tone::Ok, color_out),
                        ctx.scope.index,
                        if changed {
                            "rewritten"
                        } else {
                            "already canonical"
                        }
                    );
                }
                EXIT_PASS
            }
            Err(e) => {
                eprintln!("{} {e}", paint("error:", Tone::Error, color_err));
                EXIT_ERROR
            }
        },
    }
}

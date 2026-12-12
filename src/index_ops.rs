//! Shared entry points for `meta index ...` and the MCP index tools: load the
//! (optional) gate, resolve the index scope, and run one operation.

use std::path::{Path, PathBuf};

use crate::driver;
use crate::engine::cognition::{self, ApplyReport, ApplyRequest, EntryInput, Index};
use crate::engine::workspace::Workspace;
use crate::intel::index::{self, Scope};
use crate::ir::Gate;
use crate::report::{self, Format};

pub struct Ctx {
    pub ws: Workspace,
    pub gate: Option<Gate>,
    pub scope: Scope,
    pub spec_rel: Option<String>,
}

/// Open the workspace. A missing spec is fine (default scope); a spec that
/// does not compile is an error, because its scope cannot be trusted.
pub fn open(spec: &Path, root: Option<&Path>, index_override: Option<&str>) -> Result<Ctx, String> {
    if spec.exists() {
        let loaded = driver::load(spec, root)?;
        let compiled = loaded.compile();
        if compiled.has_errors() {
            return Err(report::render_diagnostics(
                &compiled.diagnostics,
                &loaded.src,
                Format::Human,
                false,
            ));
        }
        let gate = compiled.gate.ok_or("spec did not compile")?;
        let ws = Workspace::scan(&loaded.root, "HEAD");
        let scope = index::resolve_scope(Some(&gate), index_override);
        return Ok(Ctx {
            ws,
            scope,
            gate: Some(gate),
            spec_rel: Some(loaded.spec_rel),
        });
    }
    let root: PathBuf = match root {
        Some(r) => r.to_path_buf(),
        None => spec
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    };
    let ws = Workspace::scan(&root, "HEAD");
    Ok(Ctx {
        ws,
        scope: index::resolve_scope(None, index_override),
        gate: None,
        spec_rel: None,
    })
}

impl Ctx {
    pub fn load_index(&self) -> Option<Index> {
        cognition::load(&self.ws, &self.scope.index)
    }

    pub fn index_text(&self) -> Option<String> {
        std::fs::read_to_string(self.ws.abs(&self.scope.index)).ok()
    }

    pub fn apply(&self, req: &ApplyRequest) -> Result<ApplyReport, Vec<String>> {
        cognition::apply(&self.ws, &self.scope.index, req)
    }

    /// Write the starter header if the index does not exist yet.
    pub fn init(&self, force: bool) -> Result<String, String> {
        let path = self.ws.abs(&self.scope.index);
        if path.exists() && !force {
            return Err(format!(
                "`{}` already exists (use --force to reset its header and drop every entry)",
                self.scope.index
            ));
        }
        cognition::write_atomic(&path, cognition::STARTER_HEADER.as_bytes())?;
        Ok(format!(
            "created `{}`; next: `meta index plan` lists the files to describe ({})",
            self.scope.index,
            self.scope.describe()
        ))
    }

    /// Rewrite the index in canonical form; returns whether it changed.
    pub fn fmt(&self, check: bool) -> Result<bool, String> {
        let Some(text) = self.index_text() else {
            return Err(format!("`{}` does not exist", self.scope.index));
        };
        let idx = cognition::parse(&text);
        if !idx.issues.is_empty() {
            return Err(idx
                .issues
                .iter()
                .map(|i| format!("{}:{}: {}", self.scope.index, i.line, i.message))
                .collect::<Vec<_>>()
                .join("\n"));
        }
        let rendered = idx.render();
        let changed = rendered != text;
        if changed && !check {
            cognition::write_atomic(&self.ws.abs(&self.scope.index), rendered.as_bytes())?;
        }
        Ok(changed)
    }
}

/// Parse a batch file: either a JSON array of entries, or an object with
/// `upsert` / `entries`, `confirm` and `remove` arrays.
pub fn parse_batch(json: &str) -> Result<ApplyRequest, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid JSON: {e}"))?;
    let entries = |v: &serde_json::Value| -> Result<Vec<EntryInput>, String> {
        serde_json::from_value(v.clone()).map_err(|e| format!("invalid entry: {e}"))
    };
    let strings = |v: Option<&serde_json::Value>| -> Vec<String> {
        v.and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    match &v {
        serde_json::Value::Array(_) => Ok(ApplyRequest {
            upserts: entries(&v)?,
            ..ApplyRequest::default()
        }),
        serde_json::Value::Object(o) => {
            let up = o.get("upsert").or_else(|| o.get("entries"));
            Ok(ApplyRequest {
                upserts: match up {
                    Some(x) => entries(x)?,
                    None => Vec::new(),
                },
                confirms: strings(o.get("confirm")),
                removes: strings(o.get("remove")),
            })
        }
        _ => Err(
            "expected a JSON array of entries or an object with `upsert`, `confirm`, `remove`"
                .into(),
        ),
    }
}

pub fn render_apply(r: &ApplyReport) -> String {
    let mut parts = Vec::new();
    if !r.written.is_empty() {
        parts.push(format!("wrote {}", r.written.join(", ")));
    }
    if !r.confirmed.is_empty() {
        parts.push(format!("confirmed {}", r.confirmed.join(", ")));
    }
    if !r.removed.is_empty() {
        parts.push(format!("removed {}", r.removed.join(", ")));
    }
    if parts.is_empty() {
        format!("`{}`: nothing to do", r.index_path)
    } else {
        format!("`{}`: {}", r.index_path, parts.join("; "))
    }
}

pub fn render_status(a: &cognition::Audit, scope: &Scope) -> String {
    let c = &a.coverage;
    let mut out = format!(
        "{}: {} fresh of {} in scope ({})\n",
        a.index_path,
        a.fresh.len().min(c.files),
        c.files,
        scope.describe()
    );
    if !a.exists {
        out.push_str("  index does not exist: run `meta index init`\n");
    }
    out.push_str(&format!(
        "  covers {} lines / ~{} source tokens in ~{} index tokens ({:.1}x compression)\n",
        c.lines,
        c.source_tokens,
        c.index_tokens,
        c.compression()
    ));
    for p in &a.parse_issues {
        out.push_str(&format!(
            "  malformed  {}:{}: {}\n",
            a.index_path, p.line, p.message
        ));
    }
    for s in &a.stale {
        out.push_str(&format!(
            "  stale      {} (@{} -> @{})\n",
            s.path, s.recorded, s.current
        ));
    }
    for m in &a.missing {
        out.push_str(&format!("  missing    {m}\n"));
    }
    for i in &a.invalid {
        for e in &i.errors {
            out.push_str(&format!("  invalid    {}: {e}\n", i.path));
        }
    }
    for o in &a.orphan {
        out.push_str(&format!("  orphan     {}\n", o.path));
    }
    if a.is_clean() {
        out.push_str("  aligned: every entry is fresh and grounded\n");
    } else {
        out.push_str("  next: `meta index plan` prints the work queue with evidence\n");
    }
    out
}

//! Shared plumbing for the CLI: locating, loading and compiling a spec.

use std::path::{Path, PathBuf};

use crate::compile::{compile_with_dir, Compiled};
use crate::diag::Source;
use crate::engine::workspace::to_slash;

pub const DEFAULT_SPEC: &str = "gate.meta";

pub struct Loaded {
    pub src: Source,
    /// Directory containing the spec file itself (used to resolve `include`s).
    pub spec_dir: PathBuf,
    /// Directory every glob in the spec is relative to.
    pub root: PathBuf,
    /// The spec's path relative to `root`.
    pub spec_rel: String,
}

pub fn load(spec: &Path, root: Option<&Path>) -> Result<Loaded, String> {
    if !spec.exists() {
        let mut msg = format!("spec file `{}` not found", spec.display());
        if spec == Path::new(DEFAULT_SPEC) {
            msg.push_str("\nhint: run `meta init` to create one, or pass a path: `meta check path/to/gate.meta`");
        }
        return Err(msg);
    }
    let text = std::fs::read_to_string(spec)
        .map_err(|e| format!("cannot read `{}`: {e}", spec.display()))?;
    let abs = spec
        .canonicalize()
        .map_err(|e| format!("cannot resolve `{}`: {e}", spec.display()))?;
    let spec_dir = abs
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let root = match root {
        Some(r) => r
            .canonicalize()
            .map_err(|e| format!("cannot resolve root `{}`: {e}", r.display()))?,
        None => spec_dir.clone(),
    };
    let rel = abs.strip_prefix(&root).map_err(|_| {
        format!(
            "spec `{}` is not inside the root `{}`",
            spec.display(),
            root.display()
        )
    })?;
    let spec_rel = to_slash(rel);
    Ok(Loaded {
        // Diagnostics name the file the way the user typed it, so the
        // `--> path:line:col` location is clickable from their shell.
        src: Source::new(spec.to_string_lossy().replace('\\', "/"), text),
        spec_dir,
        root,
        spec_rel,
    })
}

impl Loaded {
    pub fn compile(&self) -> Compiled {
        compile_with_dir(&self.src, Some(&self.spec_dir))
    }

    pub fn compile_with_overrides(&self, overrides: &crate::verify::VerifyOverrides) -> Compiled {
        crate::compile::compile_with_overrides(&self.src, Some(&self.spec_dir), overrides)
    }

    pub fn compile_with_trace(
        &self,
        overrides: &crate::verify::VerifyOverrides,
        trace_req: Option<&crate::verify::TraceRequest>,
    ) -> crate::compile::CompiledWithTrace {
        crate::compile::compile_with_trace(&self.src, Some(&self.spec_dir), overrides, trace_req)
    }

    pub fn spec_digest_from_includes(
        &self,
        included_files: &std::collections::BTreeMap<String, String>,
    ) -> String {
        crate::verify::compute_spec_digest(&self.spec_rel, &self.src.text, included_files)
    }

    pub fn spec_digest(&self, model: &crate::sema::SemanticModel) -> String {
        crate::verify::compute_spec_digest(&self.spec_rel, &self.src.text, &model.included_files)
    }

    /// Parse and type-check without running exhaustive verification (used by `meta sim` and `meta trace`).
    pub fn analyze(&self) -> Result<crate::sema::SemanticModel, Vec<crate::diag::Diagnostic>> {
        let parsed = crate::syntax::parse(&self.src.text);
        if parsed
            .diagnostics
            .iter()
            .any(crate::diag::Diagnostic::is_error)
        {
            return Err(parsed.diagnostics);
        }
        let analyzed = crate::sema::analyze(&parsed.file, Some(&self.spec_dir));
        let mut diags = parsed.diagnostics;
        diags.extend(analyzed.diagnostics);
        if diags.iter().any(crate::diag::Diagnostic::is_error) {
            return Err(diags);
        }
        Ok(analyzed.model)
    }
}

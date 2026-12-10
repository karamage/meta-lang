//! Shared plumbing for the CLI: locating, loading and compiling a spec.

use std::path::{Path, PathBuf};

use crate::compile::{compile, Compiled};
use crate::diag::Source;
use crate::engine::workspace::to_slash;

pub const DEFAULT_SPEC: &str = "gate.meta";

pub struct Loaded {
    pub src: Source,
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
    let root = match root {
        Some(r) => r
            .canonicalize()
            .map_err(|e| format!("cannot resolve root `{}`: {e}", r.display()))?,
        None => abs
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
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
        src: Source::new(spec_rel.clone(), text),
        root,
        spec_rel,
    })
}

impl Loaded {
    pub fn compile(&self) -> Compiled {
        compile(&self.src)
    }
}

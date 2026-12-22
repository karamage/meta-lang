//! The files a gate looks at, plus lazily computed git state.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use crate::engine::fs::{line_starts, read_text, shorten, to_slash};
use crate::engine::git::{self, GitState};
use crate::engine::imports::Import;
use crate::engine::resolve::Resolver;

pub struct Workspace {
    pub root: PathBuf,
    /// Repository-relative paths with `/` separators, sorted.
    pub files: Vec<String>,
    pub base: String,
    git: OnceLock<Result<GitState, String>>,
    resolver: OnceLock<Resolver>,
}

impl Workspace {
    pub fn scan(root: &Path, base: &str) -> Workspace {
        let mut files = Vec::new();
        let walker = ignore::WalkBuilder::new(root)
            .hidden(false)
            .git_ignore(true)
            .git_global(false)
            .git_exclude(true)
            .require_git(false)
            .parents(false)
            .filter_entry(|e| e.file_name() != ".git")
            .build();
        for entry in walker.flatten() {
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            if let Ok(rel) = entry.path().strip_prefix(root) {
                files.push(to_slash(rel));
            }
        }
        files.sort();
        Workspace {
            root: root.to_path_buf(),
            files,
            base: base.to_string(),
            git: OnceLock::new(),
            resolver: OnceLock::new(),
        }
    }

    pub fn git(&self) -> &Result<GitState, String> {
        self.git
            .get_or_init(|| git::collect(&self.root, &self.base))
    }

    pub fn abs(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// The imports of the file at `rel`, resolved against the workspace.
    pub fn imports(&self, rel: &str, text: &str) -> Vec<Import> {
        self.resolver
            .get_or_init(|| Resolver::new(&self.root, &self.files))
            .imports(rel, text)
    }

    /// Read a file as UTF-8 text. Binary files (NUL in the first 8 KiB) and
    /// unreadable files yield `None`.
    pub fn read_text(&self, rel: &str) -> Option<String> {
        read_text(&self.abs(rel))
    }
}

/// One-based `(line, column)` for a byte offset given precomputed line starts.
pub fn position(text: &str, starts: &[usize], offset: usize) -> (usize, usize) {
    let line = match starts.binary_search(&offset) {
        Ok(i) => i,
        Err(i) => i - 1,
    };
    let col = text[starts[line]..offset].chars().count() + 1;
    (line + 1, col)
}

/// The text of a one-based line, trimmed and shortened for display.
pub fn snippet(text: &str, starts: &[usize], line: usize) -> String {
    let start = starts[line - 1];
    let end = starts.get(line).map(|e| e - 1).unwrap_or(text.len());
    shorten(text[start..end].trim(), 160)
}

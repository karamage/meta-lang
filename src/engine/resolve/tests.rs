use crate::diag::Source;
use crate::engine::workspace::Workspace;
use crate::engine::{CheckReport, Options, Status};

const TSCONFIG: &str = r#"{
  // Comments and trailing commas are legal here.
  "extends": "./tsconfig.base",
  "references": [{ "path": "./tsconfig.app.json" }],
}"#;

/// The same forbidden dependency on `infra`, spelled every supported way.
const VIOLATIONS: &[(&str, &str)] = &[
    ("src/domain/x.rs", "use crate::infra::db;"),
    ("src/domain/x.rs", "pub fn f() { crate::infra::db::q() }"),
    (
        "src/domain/x.rs",
        "pub fn f() { super::super::infra::db::q() }",
    ),
    ("src/domain/x.rs", "use super::super::infra::db;"),
    ("src/domain/x.rs", "fn f() { use crate::{infra::db}; }"),
    (
        "src/domain/x.rs",
        "mod a { fn f() { super::super::super::infra::q() } }",
    ),
    (
        "src/domain/x.rs",
        "const Q: char = '\"'; fn f() { crate::infra::q() }",
    ),
    ("web/domain/x.ts", "import { q } from '../infra/db'"),
    ("web/domain/x.ts", "import { q } from '@/infra/db'"),
    ("web/domain/x.ts", "import { q } from '~db'"),
    ("web/domain/x.ts", "import { q } from 'app/infra/db.js'"),
    ("web/domain/x.ts", "const q = await import(`../infra/db`)"),
    (
        "web/domain/x.ts",
        "const q = import('@/infra/db', { with: {} })",
    ),
    ("py/domain/x.py", "from py.infra import db"),
    ("py/domain/x.py", "from .. import infra"),
    ("py/domain/x.py", "from py import infra"),
    (
        "py/domain/x.py",
        "from py import (\n    domain,\n    infra as i,\n)",
    ),
    (
        "py/domain/x.py",
        "m = importlib.import_module('py.infra.db')",
    ),
    ("services/api/app/domain/x.py", "from app.infra import db"),
    ("crates/a/src/domain/x.rs", "fn f() { crate::infra::q() }"),
];

/// Text that mentions `infra` without depending on it.
const CLEAN: &[(&str, &str)] = &[
    (
        "src/domain/x.rs",
        "// crate::infra::db\nconst S: &str = \"crate::infra::db\";",
    ),
    (
        "src/domain/x.rs",
        "const S: &str = \"\\\"crate::infra::db\";",
    ),
    (
        "src/domain/x.rs",
        "#[cfg(test)]\nmod tests { fn f() { crate::infra::q() } }",
    ),
    (
        "src/domain/x.rs",
        "macro_rules! m { () => { $crate::infra::q() } }",
    ),
    (
        "src/domain/x.rs",
        "pub(in crate::infra) fn f<'a>(x: &'a str) {}",
    ),
    (
        "src/domain/x.rs",
        "mod infra { pub fn q() {} }\nfn f() { self::infra::q() }",
    ),
    ("src/domain/x.rs", "fn f() { super::infra::q() }"),
    (
        "web/domain/x.ts",
        "import React from 'react'\nimport x from '@scope/infra'",
    ),
    ("web/domain/x.ts", "const s = \"import('../infra/db')\""),
    (
        "web/domain/x.ts",
        "class A { import(file: File) { this.import(file) } }",
    ),
    (
        "py/domain/x.py",
        "\"\"\"Example:\n\nfrom py.infra import db\n\"\"\"\nimport json",
    ),
    (
        "py/domain/x.py",
        "from py import domain\nfrom typing import *",
    ),
];

/// Imports whose target is unknown until run time or missing.
const UNRESOLVED: &[(&str, &str)] = &[
    ("web/domain/x.ts", "const m = await import(name)"),
    (
        "web/domain/x.ts",
        "const m = await import(`../${layer}/db`)",
    ),
    ("web/domain/x.ts", "const m = require('../' + layer)"),
    ("web/domain/x.ts", "import x from '@/generated/api'"),
    ("web/domain/x.ts", "import x from '#internal'"),
    ("py/domain/x.py", "m = importlib.import_module(name)"),
    ("py/domain/x.py", "m = __import__(f'py.{layer}')"),
];

fn boundary(path: &str, text: &str) -> CheckReport {
    let dir = tempfile::tempdir().unwrap();
    let write = |p: &str, t: &str| {
        let abs = dir.path().join(p);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(abs, t).unwrap();
    };
    for f in [
        "src/lib.rs",
        "src/infra/mod.rs",
        "src/infra/db.rs",
        "crates/a/src/infra.rs",
        "web/infra/db.ts",
        "py/__init__.py",
        "py/domain/__init__.py",
        "py/infra/__init__.py",
        "py/infra/db.py",
        "services/api/app/__init__.py",
        "services/api/app/infra/db.py",
    ] {
        write(f, "");
    }
    write("tsconfig.json", TSCONFIG);
    write(
        "tsconfig.base.json",
        r#"{"compilerOptions": {"paths": {"@/*": ["./web/*"], "~db": ["${configDir}/web/infra/db"]}}}"#,
    );
    write(
        "tsconfig.app.json",
        r#"{"compilerOptions": {"paths": {"*": ["./types/*"], "app/*": ["web/*"]}}}"#,
    );
    write(path, text);
    let spec = r#"spec t {
  component infra {
    owns "src/infra/**", "crates/a/src/infra.rs", "web/infra/**", "py/infra/**", "services/api/app/infra/**"
  }
  component domain { owns "**/domain/**" forbids infra }
}"#;
    let compiled = crate::compile::compile(&Source::new("gate.meta", spec));
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let report = crate::engine::run(
        &compiled.gate.unwrap(),
        &Options {
            root: dir.path().to_path_buf(),
            spec_rel: "gate.meta".into(),
            base: None,
            only: Vec::new(),
            fail_fast: false,
            allow_ruler_changes: true,
            strict: false,
            only_new: false,
            skip_exec: true,
            save_failure: None,
        },
    );
    report
        .requirements
        .iter()
        .flat_map(|r| &r.checks)
        .find(|c| c.label.contains("must not import"))
        .unwrap()
        .clone()
}

#[test]
fn forbidden_dependency_is_caught_however_it_is_written() {
    for (path, text) in VIOLATIONS {
        let check = boundary(path, text);
        assert_eq!(check.status, Status::Fail, "{path}: {text}");
        assert!(!check.findings[0].message.contains("precedent"), "{text}");
    }
}

#[test]
fn mentions_and_allowed_imports_pass() {
    for (path, text) in CLEAN {
        let check = boundary(path, text);
        assert_eq!(check.status, Status::Pass, "{path}: {text}\n{check:?}");
    }
}

#[test]
fn unresolved_imports_warn() {
    for (path, text) in UNRESOLVED {
        let check = boundary(path, text);
        assert_eq!(check.status, Status::Warn, "{path}: {text}\n{check:?}");
        assert!(check.summary.contains("1 unresolved import not checked"));
        assert_eq!(check.findings[0].line, Some(1));
    }
}

#[test]
fn unresolved_import_is_never_a_precedent() {
    let text = "import a from '#x'\nimport { q } from '../infra/db'";
    let check = boundary("web/domain/x.ts", text);
    assert_eq!(check.status, Status::Fail);
    assert!(!check.findings[0].message.contains("precedent"));
    assert!(check.summary.contains("1 unresolved import not checked"));
}

#[test]
fn long_rust_paths_point_at_the_declaring_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/style.rs"), "").unwrap();
    let ws = Workspace::scan(dir.path(), "HEAD");
    let found = ws.imports("src/a.rs", "fn f() { crate::style::Tone::Dim }");
    assert_eq!(found[0].candidates[0], "src/style.rs");
    assert_eq!(found[0].raw, "crate::style::Tone::Dim");
}

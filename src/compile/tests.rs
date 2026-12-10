use super::*;

fn compile_str(src: &str) -> Compiled {
    compile(&Source::new("gate.meta", src))
}

fn codes(src: &str) -> Vec<&'static str> {
    compile_str(src)
        .diagnostics
        .iter()
        .map(|d| d.code)
        .collect()
}

fn gate(src: &str) -> Gate {
    let c = compile_str(src);
    assert!(!c.has_errors(), "unexpected errors: {:#?}", c.diagnostics);
    c.gate.unwrap()
}

#[test]
fn compiles_a_valid_spec() {
    let g = gate(
        r#"
        let src = "src/**/*.ts"
        spec shop {
          tier standard
          base "origin/main"
          protect "tests/acceptance/**"
          req PAY-1 "no floats" {
            trace "tests/**"
            files src except "**/*.test.ts" must not contain /parseFloat/
            added lines in src must not contain ESCAPE_HATCHES
          }
        }
        "#,
    );
    assert_eq!(g.name, "shop");
    assert_eq!(g.base.as_deref(), Some("origin/main"));
    // RULER + PAY-1
    assert_eq!(g.requirements.len(), 2);
    assert_eq!(g.requirements[0].id.as_deref(), Some("RULER"));
    let pay = &g.requirements[1];
    assert_eq!(pay.checks.len(), 3);
    assert!(matches!(pay.checks[0].kind, CheckKind::Trace { .. }));
    assert_eq!(
        pay.checks[1].label,
        r#"files src except "**/*.test.ts" must not contain /parseFloat/"#
    );
    assert!(g.protect.matches("tests/acceptance/a.test.ts"));
}

#[test]
fn missing_spec() {
    assert_eq!(codes("let x = \"a\""), vec!["E0300"]);
}

#[test]
fn unknown_tier_suggests() {
    let c = compile_str("spec x { tier critcal file \"a\" exists }");
    let d = &c.diagnostics[0];
    assert_eq!(d.code, "E0301");
    assert_eq!(d.help.as_deref(), Some("did you mean `critical`?"));
}

#[test]
fn invalid_regex_is_a_compile_error() {
    assert!(codes(r#"spec x { files "a" must contain /(unclosed/ }"#).contains(&"E0205"));
}

#[test]
fn invalid_glob_is_a_compile_error() {
    assert!(codes(r#"spec x { files "src/[a" must contain /x/ }"#).contains(&"E0202"));
}

#[test]
fn globs_cannot_escape_root() {
    assert!(codes(r#"spec x { files "../etc/*" must contain /x/ }"#).contains(&"E0203"));
}

#[test]
fn undefined_name_suggests() {
    let c = compile_str(r#"spec x { added lines in "src/**" must not contain ESCAPE_HATCH }"#);
    let d = c.diagnostics.iter().find(|d| d.code == "E0102").unwrap();
    assert_eq!(d.help.as_deref(), Some("did you mean `ESCAPE_HATCHES`?"));
}

#[test]
fn type_errors() {
    assert!(codes(r#"spec x { files /re/ must contain "a" }"#).contains(&"E0201"));
    assert!(codes(r#"let l = ["a"] spec x { files "a" must contain l }"#).contains(&"E0201"));
}

#[test]
fn empty_requirement_is_rejected() {
    assert!(codes(r#"spec x { req A "nothing" { doc "hi" } }"#).contains(&"E0306"));
}

#[test]
fn duplicate_ids() {
    assert!(
        codes(r#"spec x { req A { file "a" exists } req A { file "b" exists } }"#)
            .contains(&"E0304")
    );
}

#[test]
fn unused_let_warns() {
    let c = compile_str(r#"let unused = "x" spec x { file "a" exists }"#);
    assert!(!c.has_errors());
    assert_eq!(c.diagnostics[0].code, "W0103");
}

#[test]
fn critical_tier_policies() {
    let c = codes(
        r#"spec x {
          tier critical
          file "loose" exists
          req { file "a" exists }
          req B { run "make test" }
          req C { trace "tests/**" file "x" exists advisory }
        }"#,
    );
    for code in ["E0410", "E0414", "E0415", "E0411", "E0413", "E0412"] {
        assert!(c.contains(&code), "missing {code} in {c:?}");
    }
}

#[test]
fn critical_tier_accepts_a_disciplined_spec() {
    gate(
        r#"spec x {
          tier critical
          protect "tests/**"
          req A "tested" {
            trace "tests/**"
            run "make test" timeout 2m
          }
        }"#,
    );
}

#[test]
fn each_template_validation() {
    assert!(
        codes(r#"spec x { each "a/{n}.up.sql" requires "a/{m}.down.sql" }"#).contains(&"E0309")
    );
    assert!(codes(r#"spec x { each "a/b.sql" requires "a/c.sql" }"#).contains(&"E0309"));
    let g = gate(r#"spec x { each "src/**/{name}.rs" requires "tests/{name}_test.rs" }"#);
    let CheckKind::Each { template, requires } = &g.requirements[1].checks[0].kind else {
        panic!()
    };
    let caps = template.regex.captures("src/a/b/widget.rs").unwrap();
    assert_eq!(&caps["name"], "widget");
    assert_eq!(
        requires[0].expand(&[("name".into(), "widget".into())]),
        "tests/widget_test.rs"
    );
}

#[test]
fn cases_validation() {
    assert!(codes(
        r#"spec x { cases "./a {in}" {
          | in | stdout |
          | "x" |
        } }"#
    )
    .contains(&"E0323"));
    let c = compile_str(
        r#"spec x { cases "./a {inptu}" {
          | input | exit |
          | "x"   | 0    |
        } }"#,
    );
    assert!(c
        .diagnostics
        .iter()
        .any(|d| d.code == "W0312" && d.help.as_deref() == Some("did you mean `{input}`?")));
}

#[test]
fn cases_rows_lower_to_expectations() {
    let g = gate(
        r#"spec x { cases "./slug {input}" {
          | input | stdout  | exit    |
          | "A B" | "a-b"   | 0       |
          | ""    | /^$/    | nonzero |
          | "?"   | _       | _       |
        } }"#,
    );
    let CheckKind::Cases(plan) = &g.requirements[1].checks[0].kind else {
        panic!()
    };
    assert_eq!(plan.rows.len(), 3);
    assert_eq!(
        plan.rows[0].vars,
        vec![("input".to_string(), "A B".to_string())]
    );
    assert_eq!(plan.rows[0].expects.len(), 2);
    assert!(matches!(
        plan.rows[2].expects[0],
        Expectation::Exit {
            code: ExitCode::Any
        }
    ));
}

#[test]
fn generators() {
    assert!(codes(r#"spec x { forall n in int(5, 1) { run "a {n}" } }"#).contains(&"E0334"));
    assert!(codes(r#"spec x { forall n in integer(1, 5) { run "a {n}" } }"#).contains(&"E0334"));
    assert!(
        codes(r#"spec x { forall s in string(0, 5, "emoji") { run "a {s}" } }"#).contains(&"E0334")
    );
    assert!(codes(r#"spec x { forall n in int(0, 1) { runs 5 } }"#).contains(&"E0330"));
    let g =
        gate(r#"spec x { forall n in int(0, 9), b in bool { runs 7 seed 1 run "a {n} {b}" } }"#);
    let CheckKind::Forall(p) = &g.requirements[1].checks[0].kind else {
        panic!()
    };
    assert_eq!((p.runs, p.seed), (7, 1));
}

#[test]
fn builtins_cannot_be_redefined() {
    assert!(codes(r#"let SECRETS = /x/ spec x { file "a" exists }"#).contains(&"E0101"));
}

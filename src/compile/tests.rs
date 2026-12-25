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

#[test]
fn proof_policy_rejects_vacuous_and_sampled_laws() {
    for body in [
        "forall n in Int: n == n",
        "forall n in 2..=1: false",
        "forall n in 1..=2: n == 0 implies false",
    ] {
        let source = format!("spec x {{ law L {{ {body} }} }}");
        let proof = gate(&source).proof;
        assert!(!proof.laws[0].exhaustive || proof.laws[0].vacuous);
        assert!(codes(&source.replace("spec x {", "spec x { proof exhaustive")).contains(&"E0509"));
    }
}

#[test]
fn dependent_quantifiers_have_real_witnesses_and_empty_prefixes_are_local() {
    let source = "spec x { proof exhaustive law L { forall x in 0..=3, y in 1..=x: y <= x } }";
    let law = &gate(source).proof.laws[0];
    assert_eq!(law.instances_checked, 6);
    assert!(law.exhaustive);
    let bad = compile_str(&source.replace("y <= x", "y < x"));
    assert!(bad.gate.is_none());
    assert!(bad
        .diagnostics
        .iter()
        .any(|d| d.code == "E0506" && format!("{d:?}").contains("x = 1, y = 1")));
}

#[test]
fn expression_errors_do_not_become_empty_domains_or_success() {
    for expr in [
        "forall n in [1 / 0]: true",
        "true and (forall x in Int: x == x)",
        "sum([9223372036854775807, 1]) > 0",
        "abs(-9223372036854775807 - 1) > 0",
    ] {
        let source = format!("spec x {{ law L {{ {expr} }} }}");
        assert!(
            codes(&source).contains(&"E0507"),
            "{expr} {:?}",
            codes(&source)
        );
    }
}

#[test]
fn budgets_are_inclusive_and_cannot_certify_a_prefix() {
    let source = "spec x { law L { forall a in 1..=250, b in 1..=200: true } }";
    assert_eq!(gate(source).proof.laws[0].instances_checked, 50_000);
    assert!(codes(&source.replace("250", "251")).contains(&"E0508"));
    let table = "type D = Int where self in 1..=47
spec x {
  decision f(a: D, b: D, c: D) -> Bool {
    | a | b | c | -> | ok |
    | _ | _ | _ | -> | true |
  }
}";
    assert!(codes(table).contains(&"E0508"));
}

#[test]
fn decisions_include_outlying_and_complement_inputs() {
    let source = r#"spec x {
  decision f(a: Int) -> Bool {
    | a | -> | ok |
    | <= 5000 | -> | true |
  }
}"#;
    assert!(codes(source).contains(&"E0510"));
    let strings = source
        .replace("Int", "Str")
        .replace("<= 5000", r#""", "a", "test""#);
    assert!(codes(&strings).contains(&"E0510"), "{:?}", codes(&strings));
}

#[test]
fn computed_decisions_report_their_actual_coverage() {
    let source = "spec x {
  decision f(a: Int) -> Int {
    | a | -> | result |
    | _ | -> | a |
  }
}";
    let proof = gate(source).proof;
    assert!(!proof.decisions[0].exhaustive);
    assert!(proof.decisions[0].verdict().contains("sampled"));
    let strict = source.replace("spec x {", "spec x { proof exhaustive");
    assert!(codes(&strict).contains(&"E0509"));
    let proof = gate(&strict.replace("-> | a |", "-> | 0 |")).proof;
    assert!(proof.decisions[0].exhaustive);
    assert!(!proof.decisions[0].inputs_enumerated);
}

#[test]
fn duplicate_proofs_cannot_steal_another_requirements_certificate() {
    assert!(codes("spec x { law A {true} law A {true} }").contains(&"E0224"));
    assert!(codes("spec x { law L {forall a in Bool, a in Bool: a} }").contains(&"E0221"));
    assert!(codes("spec x { proof exhaustive proof exhaustive }").contains(&"E0302"));
    let spec = include_str!("../../examples/release/gate.meta");
    assert!(codes(&spec.replace("decision required", "decision min")).contains(&"E0224"));
}

#[test]
fn typed_json_is_checked_before_reading_the_artifact() {
    let spec = include_str!("../../examples/release/gate.meta");
    let g = gate(spec);
    assert!(g.proof.requires_exhaustive);
    let json = serde_json::to_value(&g).unwrap();
    let check = &json["requirements"][1]["checks"][2]["kind"];
    assert_eq!(check["type"], "json_contract");
    assert_eq!(check["ensures"][0]["source"], "d.testsPassed");
    for (from, to, code) in [
        ("ensure d.testsPassed", "ensure d.approvals", "E0230"),
        ("ensure d.testsPassed", "ensure d.typo", "E0231"),
        ("each d: Deployment", "each d: UnknownType", "E0244"),
        ("/deployments", "/bad~2escape", "E0344"),
        ("report.json", "../report.json", "E0203"),
        ("| 1         |", "| 0         |", "E0506"),
    ] {
        let got = codes(&spec.replace(from, to));
        assert!(got.contains(&code), "{to}: {got:?}");
    }
}

#[test]
fn choice_domains_do_not_silently_stop_at_sixty_four() {
    let spec = "spec x {
        machine Pick {
            state { n: Int }
            init { n: 0 }
            invariant Small { n < 65 }
            action pick() {
                require n == 0
                step { choose v in 1..=65 n = v }
            }
        }
    }";
    assert!(codes(spec).contains(&"E0534"), "{:?}", codes(spec));
    assert!(codes(&spec.replace("1..=65", "1..=4097")).contains(&"E0508"));
}

#[test]
fn exhaustive_policy_rejects_a_bounded_machine() {
    let source = "spec x {
        proof exhaustive
        machine Count {
            state { n: Int }
            init { n: 0 }
            action inc() { require n < 3 step { n = n + 1 } }
            verify { depth 1 }
        }
    }";
    assert!(codes(source).contains(&"E0509"), "{:?}", codes(source));
    assert!(gate(&source.replace("depth 1", "depth 3")).proof.machines[0].exhaustive);
}

#[test]
fn synthesized_vectors_span_large_products_and_replay_the_correct_row() {
    let g = gate(
        "type N = Int where self in 0..=2047
    spec x {
        proof exhaustive
        decision f(flag: Bool, n: N) -> Int {
            | flag  | n | -> | result |
            | true  | _ | -> | n + 1  |
            | false | _ | -> | n      |
        }
    }",
    );
    let d = &g.proof.decisions[0];
    assert_eq!(d.combinations_proved, 4096);
    assert!(d.inputs_enumerated);
    assert_eq!(d.vectors.len(), 32);
    use crate::sema::Val;
    for (row, vectors) in d.vectors.as_chunks::<16>().0.iter().enumerate() {
        assert_eq!(vectors[0].args[1].1, Val::Int(0));
        assert_eq!(vectors[15].args[1].1, Val::Int(2047));
        for v in vectors {
            assert_eq!(v.row_index, row);
            assert_eq!(v.args[0].1, Val::Bool(row == 0));
            let Val::Int(n) = v.args[1].1 else { panic!() };
            assert_eq!(v.expected, Val::Int(n + i64::from(row == 0)));
        }
    }
}

#[test]
fn a_broken_return_type_blames_the_function_and_names_the_call() {
    let src = "type Bit = Int where self in 0..=1\nfn flip(x: Bit) -> Bit = x + 1\nspec bits {\n  proof exhaustive\n  law AtZero { flip(0) == 1 }\n}\n";
    // The one call the law makes stays in range.
    assert!(codes(src).is_empty(), "{:?}", codes(src));

    let all = src.replace("flip(0) == 1", "forall x in Bit: flip(x) == 1 - x");
    let c = compile_str(&all);
    let d = c
        .diagnostics
        .iter()
        .find(|d| d.code == "E0507")
        .expect("E0507");
    assert!(d.message.contains("`flip` returned 2"), "{}", d.message);
    let fn_at = all.find("fn flip").expect("fn");
    assert_eq!(d.span.start, fn_at, "primary span is the definition");
    let (call, label) = d.secondary.as_ref().expect("call site");
    assert_eq!(&all[call.start..call.end], "flip(x)");
    assert_eq!(label, "called here");
    assert!(d.notes.iter().any(|n| n.contains("x = 1")), "{:?}", d.notes);
}

#[test]
fn a_broken_argument_type_blames_the_caller_and_names_the_definition() {
    let src = "type Bit = Int where self in 0..=1\nfn flip(x: Bit) -> Bit = 1 - x\nspec bits {\n  law Caller { forall x in 0..=2: flip(x) <= 1 }\n}\n";
    let c = compile_str(src);
    let d = c
        .diagnostics
        .iter()
        .find(|d| d.code == "E0507")
        .expect("E0507");
    assert!(
        d.message.contains("argument `x` of `flip` is 2"),
        "{}",
        d.message
    );
    assert_eq!(&src[d.span.start..d.span.end], "flip(x)");
    let (def, label) = d.secondary.as_ref().expect("definition");
    assert_eq!(def.start, src.find("fn flip").expect("fn"));
    assert!(label.contains("requires `x: Bit`"), "{label}");
}

#[test]
fn limits_must_be_positive() {
    let with = |rule: &str| codes(&format!("spec s {{\n  files \"src/**\" must {rule}\n}}\n"));
    assert!(with("contain \"TODO\" at most 3 times").is_empty());
    assert!(with("have at most 3 bytes").is_empty());
    assert!(with("have live links").is_empty());
    assert_eq!(with("contain \"TODO\" at most 0 times"), ["E0308"]);
    assert_eq!(with("have at most 0 bytes"), ["E0308"]);
    assert_eq!(with("have at most -1 lines"), ["E0308"]);
}

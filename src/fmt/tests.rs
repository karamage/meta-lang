use super::*;

#[test]
fn long_match_bodies_get_one_arm_per_line() {
    let input = "type T = Alpha | Beta | Gamma\nfn f(t: T, n: Int) -> Int = match t { Alpha => n * 1000 + 1, Beta => n * 2000 + 2, Gamma => n * 3000 + 3 }\n";
    let out = format(input).expect("formats cleanly");
    assert!(
        out.contains("fn f(t: T, n: Int) -> Int =\n  match t {\n    Alpha => n * 1000 + 1,\n"),
        "{out}"
    );
    assert_eq!(
        format(&out).expect("re-formats"),
        out,
        "formatting must be idempotent"
    );
}

#[test]
fn idempotent_on_formal_constructs() {
    let input = r#"// Top comment
type Status = Pending|Funded|Released
type Cents = Int where self >= 0 and self <= 1000

fn fee(x: Cents) -> Int = if x < 100 then 0 else x / 20

spec demo {
  tier standard

  decision allow(s: Status, x: Cents) -> Bool {
    |s|x|->|Bool|
    |Pending|0..=100|->|true|
    |Pending|101..=1000|->|false|
    |Funded, Released|_|->|false|
  }

  machine Wallet {
    state { status: Status, balance: Cents }
    init { status: Pending, balance: 0 }
    invariant NonNeg { balance >= 0 }
    action fund(a: Cents) {
      require status == Pending and a > 0
      step { status = Funded, balance = a }
      ensure balance == a
    }
  }
}
"#;
    let once = format(input).expect("formats cleanly");
    let twice = format(&once).expect("re-formats cleanly");
    assert_eq!(once, twice, "formatter must be idempotent:\n{once}");
    assert!(
        once.contains("| s                | x          | -> | Bool  |"),
        "{once}"
    );
}

#[test]
fn machines_keep_comments_and_new_syntax() {
    let input = r#"spec s {
  machine M {
    state { n: Int where self in 0..=2 }
    init { n: 0 }
    // progress
    property P { n == 0 leads_to n == 2 }
    reachable Two { n == 2 }
    transition Up { n >= old.n }
    // the worker
    fair action work() {
      var t: Int = 0
      require n < 2
      step read { t = n }
      // write back
      step write { await n == t  n = t + 1 }
    }
    strong fair action noop() { require n == 2  step { n = n } }
    fault action glitch() { require false  step { n = 0 } }
    verify { threads 2  crashes true }
  }
}
"#;
    let out = format(input).expect("formats cleanly");
    for needle in [
        "    // progress\n    property P {\n      n == 0 leads_to n == 2\n    }",
        "    transition Up {",
        "    reachable Two {",
        "    // the worker\n    fair action work() {\n      var t: Int = 0\n      require n < 2\n      step read {",
        "      // write back\n      step write {\n        await n == t\n        n = t + 1\n      }",
        "    strong fair action noop() {",
        "    fault action glitch() {",
        "      threads 2\n      crashes true",
    ] {
        assert!(out.contains(needle), "missing {needle:?} in:\n{out}");
    }
    assert_eq!(
        format(&out).expect("formats cleanly"),
        out,
        "not idempotent"
    );
}

/// The syntax tree of the only property and law, without positions.
fn meaning(src: &str) -> Result<String, String> {
    let out = crate::syntax::parser::parse(src);
    if out.diagnostics.iter().any(|d| d.is_error()) {
        return Err(format!("{:?}", out.diagnostics));
    }
    let mut text = format!("{:?}", out.file);
    while let Some(at) = text.find("Span {") {
        let end = at + text[at..].find('}').expect("closed");
        text.replace_range(at..=end, "_");
    }
    Ok(text)
}

fn keeps_meaning(src: &str) -> Result<(), String> {
    let before = meaning(src).map_err(|e| format!("bad test input {src}\n{e}"))?;
    let out = format(src).map_err(|e| format!("{src}\n{e:?}"))?;
    match meaning(&out) {
        Ok(after) if after == before => {}
        Ok(_) => return Err(format!("meaning changed:\n{src}\n->\n{out}")),
        Err(e) => return Err(format!("no longer parses:\n{src}\n->\n{out}\n{e}")),
    }
    if format(&out).ok().as_deref() != Some(out.as_str()) {
        return Err(format!("not idempotent:\n{out}"));
    }
    Ok(())
}

fn property(formula: &str) -> String {
    format!("spec s {{\n  machine M {{\n    state {{ p: Bool }}\n    init {{ p: true }}\n    property P {{ {formula} }}\n  }}\n}}\n")
}

#[test]
fn parentheses_that_carry_meaning_stay() {
    let failures: Vec<String> = [
        "(eventually p) or q",
        "(always p) and q",
        "(possibly p) implies q",
        "(not eventually p) or q",
        "(p or eventually q) or r",
        "(p or q) and eventually r",
        "(p implies q) or eventually r",
        "(p iff q) leads_to r",
        "p and (q and eventually r)",
        "not (not eventually p)",
        "(forall x in S: x > 0) and eventually q",
        "always ((forall x in S: x > 0) and q)",
        "always ((if p then q else r) or t)",
        "always ((not forall x in S: x > 0) or q)",
        "always (let x = (p in S) in x)",
        "always (let x = (p == 1) in x)",
        "always ((if p then m else n)[k] == 1)",
        "always s == \"\u{3000}\\n\\\"\"",
    ]
    .iter()
    .filter_map(|f| keeps_meaning(&property(f)).err())
    .chain(keeps_meaning("law L { (p implies q) implies r }\n").err())
    .chain(keeps_meaning("law L { let x = (p in S) in x }\n").err())
    .chain(keeps_meaning("law L { let x = (forall i in S: i > 0) in x }\n").err())
    .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn needless_parentheses_go() {
    for (input, want) in [
        ("(eventually p) leads_to (q)", "eventually p leads_to q"),
        ("always (eventually (p))", "always eventually p"),
        ("eventually (p or q)", "eventually p or q"),
        ("p or (eventually q)", "p or eventually q"),
        ("(p and q) or (eventually r)", "p and q or eventually r"),
    ] {
        let out = format(&property(input)).expect("formats");
        assert!(out.contains(&format!("      {want}\n")), "{input}:\n{out}");
    }
}

/// Fully parenthesised random formulas, so that every pairing of operators
/// comes up and the source says exactly which tree it means.
#[test]
fn random_formulas_keep_their_meaning() {
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % n
        }
        fn expr(&mut self, depth: u32) -> String {
            if depth == 0 {
                return ["p", "q", "r", "1", "x.f", "true"][self.below(6) as usize].into();
            }
            let d = depth - 1;
            match self.below(12) {
                0 => format!("(not {})", self.expr(d)),
                1 => format!("(-{})", self.expr(d)),
                2 => format!(
                    "(if {} then {} else {})",
                    self.expr(d),
                    self.expr(d),
                    self.expr(d)
                ),
                3 => format!("(forall i in {}: {})", self.expr(d), self.expr(d)),
                4 => format!("(let v = {} in {})", self.expr(d), self.expr(d)),
                5 => format!("({})[{}]", self.expr(d), self.expr(d)),
                6 => format!("(({}) with {{ f: {} }})", self.expr(d), self.expr(d)),
                7 => format!("(({})..=({}))", self.expr(d), self.expr(d)),
                8 => format!(
                    "(match {} {{ 1 => {}, _ => {} }})",
                    self.expr(d),
                    self.expr(d),
                    self.expr(d)
                ),
                _ => {
                    let ops = [
                        "and", "or", "implies", "iff", "==", "<", "in", "not in", "+", "-", "*",
                    ];
                    let op = ops[self.below(ops.len() as u64) as usize];
                    format!("({} {op} {})", self.expr(d), self.expr(d))
                }
            }
        }
        fn formula(&mut self, depth: u32) -> String {
            if depth == 0 {
                let d = self.below(3) as u32;
                return self.expr(d);
            }
            let d = depth - 1;
            match self.below(10) {
                0 => format!("(always {})", self.formula(d)),
                1 | 2 => format!("(eventually {})", self.formula(d)),
                3 => format!("(not (eventually {}))", self.formula(d)),
                n => {
                    let op =
                        ["and", "or", "implies", "until", "unless", "leads_to"][n as usize - 4];
                    format!("({} {op} {})", self.formula(d), self.formula(d))
                }
            }
        }
    }
    let mut rng = Rng(7);
    let mut failures = Vec::new();
    for _ in 0..1000 {
        let depth = 1 + rng.below(3) as u32;
        let formula = format!("eventually {}", rng.formula(depth));
        failures.extend(keeps_meaning(&property(&formula)).err());
        let formula = format!("{} leads_to {}", rng.formula(depth), rng.formula(1));
        failures.extend(keeps_meaning(&property(&formula)).err());
        let law = format!("law L {{ {} }}\n", rng.expr(depth));
        failures.extend(keeps_meaning(&law).err());
    }
    failures.sort_by_key(String::len);
    let shown = failures[..failures.len().min(5)].join("\n");
    assert!(
        failures.is_empty(),
        "{} failures, e.g.\n{shown}",
        failures.len()
    );
}

#[test]
fn file_rules_keep_their_limits() {
    let input = r#"spec s {
  tier standard

  files "**/*.md" must have live links
  files "AGENTS.md" must have at most 8000 bytes
  files "src/**" except "src/gen/**" must contain /unwrap\(/ at most 12 times
  files "src/**" must have at most 500 lines
}
"#;
    assert_eq!(format(input).expect("formats cleanly"), input);
}

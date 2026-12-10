//! Built-in patterns every spec can reference by name.
//!
//! These encode the classic ways an agent "passes" a gate without doing the
//! work: silencing the checker, skipping tests, leaving debug output behind or
//! committing a secret.

pub struct Builtin {
    pub name: &'static str,
    pub pattern: &'static str,
    pub flags: &'static str,
    pub description: &'static str,
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        name: "ESCAPE_HATCHES",
        pattern: concat!(
            r"@ts-ignore|@ts-expect-error|@ts-nocheck|eslint-disable|biome-ignore|oxlint-disable",
            r"|#\s*type:\s*ignore|#\s*noqa|#\s*pyright:\s*ignore|#\s*pylint:\s*disable|#\s*pragma:\s*no\s*cover",
            r"|//\s*nolint|NOLINT|#!?\[allow\(|@SuppressWarnings|@Suppress\(|swiftlint:disable|rubocop:disable",
            r"|istanbul\s+ignore|c8\s+ignore|v8\s+ignore|\$FlowFixMe|\$FlowIgnore"
        ),
        flags: "",
        description: "comments and attributes that silence type checkers, linters or coverage",
    },
    Builtin {
        name: "TEST_SKIPS",
        pattern: concat!(
            r"\b(?:it|test|describe|context)\.(?:skip|only|todo)\b|\bx(?:it|test|describe)\s*\(|\bf(?:it|describe)\s*\(",
            r"|@pytest\.mark\.(?:skip|xfail)|@unittest\.skip|pytest\.skip\(|#\[ignore\]|\bt\.Skip(?:Now|f)?\(",
            r"|@Disabled\b|@Ignore\b"
        ),
        flags: "",
        description: "skipped, focused or disabled tests",
    },
    Builtin {
        name: "DEBUG_LEFTOVERS",
        pattern: concat!(
            r"\bconsole\.(?:log|debug|trace|dir)\s*\(|\bdebugger\s*;|\bdbg!\s*\(|binding\.pry|\bpdb\.set_trace\s*\(",
            r"|\bbreakpoint\s*\(\s*\)|\bvar_dump\s*\(|\bdd\s*\("
        ),
        flags: "",
        description: "debug statements that should never be committed",
    },
    Builtin {
        name: "SECRETS",
        pattern: concat!(
            r"AKIA[0-9A-Z]{16}|-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----|\bghp_[A-Za-z0-9]{36}\b|\bgithub_pat_[A-Za-z0-9_]{22,}",
            r"|\bxox[baprs]-[A-Za-z0-9-]{10,}|\bsk-ant-[A-Za-z0-9_-]{20,}|\bsk-(?:proj-)?[A-Za-z0-9]{32,}|\bAIza[0-9A-Za-z_-]{35}\b",
            r"|\bglpat-[A-Za-z0-9_-]{20}\b"
        ),
        flags: "",
        description: "well-known credential formats (cloud keys, tokens, private keys)",
    },
    Builtin {
        name: "CONFLICT_MARKERS",
        pattern: r"^(?:<{7}|={7}|>{7})(?: |$)",
        flags: "m",
        description: "unresolved merge conflict markers",
    },
    Builtin {
        name: "TODO_MARKERS",
        pattern: r"\b(?:TODO|FIXME|XXX|HACK)\b",
        flags: "",
        description: "TODO/FIXME-style markers",
    },
];

pub fn lookup(name: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::RegexBuilder;

    fn re(name: &str) -> regex::Regex {
        let b = lookup(name).unwrap();
        RegexBuilder::new(b.pattern)
            .multi_line(b.flags.contains('m'))
            .build()
            .unwrap()
    }

    #[test]
    fn all_builtins_compile() {
        for b in BUILTINS {
            RegexBuilder::new(b.pattern)
                .build()
                .unwrap_or_else(|e| panic!("{}: {e}", b.name));
        }
    }

    #[test]
    fn escape_hatches() {
        let r = re("ESCAPE_HATCHES");
        for hit in [
            "// @ts-ignore",
            "/* eslint-disable no-console */",
            "x = 1  # type: ignore",
            "#[allow(dead_code)]",
            "#![allow(clippy::all)]",
            "foo() // nolint",
            "# noqa: E501",
        ] {
            assert!(r.is_match(hit), "should match: {hit}");
        }
        for miss in ["let allowed = true;", "ignore(x)", "the type is ignored"] {
            assert!(!r.is_match(miss), "should not match: {miss}");
        }
    }

    #[test]
    fn test_skips() {
        let r = re("TEST_SKIPS");
        for hit in [
            "it.skip('x', ...)",
            "describe.only(",
            "xit('a')",
            "#[ignore]",
            "@pytest.mark.skip",
            "t.Skip(\"\")",
        ] {
            assert!(r.is_match(hit), "should match: {hit}");
        }
        for miss in ["it('works')", "skipWhitespace()", "exit(0)"] {
            assert!(!r.is_match(miss), "should not match: {miss}");
        }
    }

    #[test]
    fn secrets_and_conflicts() {
        assert!(re("SECRETS").is_match("key = AKIAIOSFODNN7EXAMPLE"));
        assert!(re("SECRETS").is_match("-----BEGIN RSA PRIVATE KEY-----"));
        assert!(!re("SECRETS").is_match("sk-short"));
        assert!(re("CONFLICT_MARKERS").is_match("a\n<<<<<<< HEAD\nb"));
        assert!(!re("CONFLICT_MARKERS").is_match("// ======= section ======="));
    }
}

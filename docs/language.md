# The meta-lang language reference

A `.meta` file describes **one Quality Gate**: the conditions a change must meet before it may ship. `meta check` compiles the file and runs it. Compilation validates every name, regex, glob, template and policy first, so a gate that compiles cannot silently misbehave because of a typo.

- [Lexical structure](#lexical-structure)
- [Files, specs and tiers](#files-specs-and-tiers)
- [Values and `let`](#values-and-let)
- [Requirements](#requirements)
- [Static checks](#static-checks)
- [Command checks](#command-checks)
- [Modifiers](#modifiers)
- [Gate integrity: `protect` and `meta.lock`](#gate-integrity-protect-and-metalock)
- [Built-in patterns](#built-in-patterns)
- [Execution model](#execution-model)
- [Grammar](#grammar)

## Lexical structure

| Token | Examples | Notes |
|---|---|---|
| Comment | `// note` | To end of line. Preserved by `meta fmt`. |
| Identifier | `spec`, `PAY-001`, `src_files` | Letters, digits, `_` and `-`; must not start with a digit. Keywords are contextual. |
| String | `"src/**/*.ts"`, `"line\n"` | Escapes: `\n \t \r \0 \\ \"`. |
| Multi-line string | `"""` … `"""` | No escapes. Leading newline, trailing blank line and common indentation are removed. |
| Regex | `/parse(Float\|Int)/i` | Rust [`regex`](https://docs.rs/regex) syntax (no look-around or backreferences). Escape a slash as `\/`. Flags: `i` case-insensitive, `m` multi-line, `s` dot matches newline, `x` verbose, `U` lazy. |
| Integer | `42`, `-5`, `1_000` | |
| Duration | `500ms`, `30s`, `5m`, `1h` | Used by `timeout`. |
| Punctuation | `{ } [ ] ( ) , = \|` | |

Whitespace and newlines are insignificant, except inside `cases` tables where each row is one line.

## Files, specs and tiers

A file contains exactly one `spec` block and any number of top-level `let` bindings.

```meta
let sources = "src/**/*.ts"

spec checkout {
  tier critical          // prototype | standard (default) | critical
  base "origin/main"     // diff base for added lines and changed files (default "HEAD")
  protect "tests/acceptance/**", "tsconfig.json"

  // requirements, checks and lets
}
```

The spec name is an identifier or a string. All paths and globs are relative to the directory containing the spec (override with `meta check --root DIR`). Absolute paths and `..` are rejected at compile time.

### Tiers

Tiers change **what the compiler accepts**, so the strictness of a gate matches the cost of getting it wrong.

| Rule | prototype | standard | critical |
|---|:-:|:-:|:-:|
| Every requirement has at least one check | ✓ | ✓ | ✓ |
| At least one `protect` | | | ✓ (E0410) |
| Every requirement has an id | | | ✓ (E0415) |
| Every requirement has a `trace` | | | ✓ (E0411) |
| Every command has an explicit `timeout` | | | ✓ (E0413) |
| `advisory` is forbidden | | | ✓ (E0412) |
| Checks must live inside a `req` | | | ✓ (E0414) |
| A selection that matches no files | warn | warn | **fail** |
| Diff checks outside a git repository | skip | skip | **fail** |
| Missing `meta.lock` | skip | skip | **fail** |

## Values and `let`

Values are strings, regexes or lists of strings. `let` gives them a name. A `let` may refer only to bindings defined above it; checks may use any binding in the file. Names cannot be redefined (built-in names included) and produce a warning (W0103) when unused.

```meta
let rust = "src/**/*.rs"
let generated = ["src/gen/**", "src/**/*.pb.rs"]
let money_floats = /parseFloat|toFixed/
```

Wherever a glob is expected you can write a string, a list, a name, or several of them separated by commas:

```meta
files rust, "build.rs" except generated must not contain money_floats
```

Wherever a pattern is expected you can write a regex or a string. A string matches literally.

### Globs

Globs use [globset](https://docs.rs/globset) syntax with `/` as a real separator: `*` stays within one path segment, `**` crosses segments, `{a,b}` is alternation, `[ab]` is a class. `src/*.ts` matches `src/a.ts` but not `src/x/a.ts`. Files ignored by `.gitignore` are not considered; `.git` never is.

## Requirements

```meta
req PAY-001 "Money is integer cents" {
  doc """
    Floating point rounding caused incident #142.
    """
  trace "tests/**"
  files "src/payments/**" must not contain /parseFloat/
}
```

- The id (`PAY-001`) and title are optional, but `critical` requires the id. Ids must be unique.
- `doc` attaches rationale, which shows up in `meta compile --emit markdown`.
- `trace "glob"` adds a check: at least one file matching the glob must mention the id as a whole word (`PAY-001` does not match `PAY-0010`). It proves a test exists for the requirement.
- A requirement with no checks is a compile error (E0306): a requirement that can never fail cannot gate anything.

Checks can also be written directly in the spec body (outside the critical tier); they are reported under "Spec-level checks".

## Static checks

Static checks read files and git state. They run in parallel and usually finish in milliseconds.

### `file`

```meta
file "README.md" exists
file "debug.log" absent
```

### `files … must contain` / `must not contain`

```meta
files "src/**/*.rs" must contain "// SPDX-License-Identifier"
files "src/payments/**" except "**/*.test.ts" must not contain /parseFloat|toFixed/
```

`must contain` requires a match in **every** selected file. `must not contain` reports **every** match with `file:line:col` and the offending line. Binary files are skipped.

### `files … must have at most N lines`

```meta
files "src/**/*.rs" must have at most 600 lines
```

### `files … must not import`

```meta
files "src/domain/**" must not import "src/infra/**", "axios", "crate::adapters"
```

Imports are extracted per language:

| Language | Extensions | Recognized forms |
|---|---|---|
| JavaScript / TypeScript | `js jsx ts tsx mjs cjs mts cts vue svelte astro` | `import … from "x"`, `import "x"`, `export … from "x"`, `require("x")`, `import("x")` |
| Python | `py pyi` | `import a.b`, `from a.b import c`, relative `from ..x import y` |
| Rust | `rs` | `use a::b::…`, `pub use`, `extern crate` |
| Go | `go` | single imports and `import ( … )` blocks |
| Java / Kotlin / Scala | `java kt kts scala` | `import a.b.C`, `import static …` |

Relative JavaScript imports are resolved against the importing file, so `../infra/db` from `src/domain/order.ts` becomes `src/infra/db` (with and without extension). Python modules become `a/b`, Rust paths `crate/infra/db`, Java packages `com/acme/x`. A target matches a module if the glob matches it **or anything beneath it**: `"src/infra"` forbids `src/infra/db`, and `"crate::infra"` forbids `crate::infra::db`.

### `added lines in … must not contain`

```meta
added lines in "src/**" except "src/vendor/**" must not contain ESCAPE_HATCHES
```

Only lines added by the current change are inspected: the working tree (including staged and untracked files) compared to the merge base of `base` and `HEAD`. This is how you ban new `@ts-ignore`s without failing on the 400 that already exist. Outside a git repository the check is skipped (failed in `critical`).

### `each … requires`

```meta
each "db/migrations/{version}.up.sql" requires "db/migrations/{version}.down.sql"
each "src/**/{name}.rs" requires "tests/{name}_test.rs", "docs/{name}.md"
```

The source template may contain `{captures}` (one path segment each) and glob wildcards. Every file it matches must have every required counterpart. Required templates must be concrete once captures are filled in, and may only use captures from the source template (E0309).

## Command checks

Command checks run in spec order, after static checks, through `sh -c` in the gate root. The environment variable `META_GATE=1` is set.

### `run`

```meta
run "cargo test --quiet" timeout 15m
run "./app --help" in "cli" env LANG = "C" timeout 10s
  expect {
    exit 0
    stdout contains "Usage:"
    stderr is empty
  }
run "./app" stdin "hello" expect exit 0, stdout equals "HELLO"
```

Options, in any order, after the command:

| Option | Meaning |
|---|---|
| `in "dir"` | Working directory, relative to the gate root |
| `timeout 30s` | Hard limit; the whole process tree is killed when exceeded. Default 10 minutes. |
| `env NAME = "value"` | Extra environment variable (repeatable) |
| `stdin "text"` | Text written to standard input |

Expectations, after `expect` (one, several separated by commas, or a `{ }` block):

| Expectation | Meaning |
|---|---|
| `exit 0`, `exit nonzero` | Exit status |
| `stdout contains "s"` / `not contains` | Substring |
| `stdout matches /re/` / `not matches` | Regex search |
| `stdout equals "s"` / `not equals` | Exact match, ignoring trailing newlines |
| `stdout is empty` / `is not empty` | Whitespace-only counts as empty |

The same forms work for `stderr`. **If no `exit` expectation is given, `exit 0` is implied.** ANSI color codes are stripped before matching. On failure the report includes the tail of stdout and stderr.

### `cases`: example tables

```meta
cases "./slugify.sh {input}" timeout 5s {
  | input         | stdout        | exit    |
  | "Hello World" | "hello-world" | 0       |
  | "  a  b "     | /^a-b$/       | 0       |
  | ""            | _             | nonzero |
}
```

Each row runs the command once. Reserved columns are expectations:

| Column | Cell values |
|---|---|
| `exit` | a code, `nonzero`, or `_` (do not check) |
| `stdout`, `stderr` | `"exact"` (trailing newlines ignored), `/regex/`, or `_` |
| `stdin` | text to feed, or `_` |

Every other column is a variable. `{name}` in the command is replaced by the cell value, **shell-quoted**, so `"it's & <ok>"` reaches the program verbatim. Braces preceded by `$` (`${HOME}`) are left alone. `expect` clauses after the table apply to every row. A failure points at the table row: `gate.meta:18: case input="Hello World": expected stdout to equal …`.

### `forall`: property tests

```meta
forall text in string(1, 40, "unicode"), n in int(-100, 100) {
  runs 200        // default 100
  seed 2026       // default: derived from the command
  run "./app {text} {n}" timeout 5s
    expect stdout matches /\A[a-z0-9-]*\n\z/
}
```

Generators:

| Generator | Values |
|---|---|
| `int(lo, hi)` | Integers in `lo..=hi`. The first runs try `lo`, `hi` and `0`. |
| `string(min, max)` | Printable ASCII strings of length `min..=max` (max ≤ 4096) |
| `string(min, max, "charset")` | Charsets: `alpha`, `alnum`, `digit`, `hex`, `ascii`, `unicode` |
| `one_of("a", "b", 3)` | Each value first, then random picks |
| `bool` | `false`, `true` |

Inputs come from a fixed-seed generator, so a property explores the same inputs on every machine and every run. When a run fails, meta-lang **shrinks** the input (integers toward zero or the nearest bound, strings toward shorter and simpler) and reports a minimal counterexample:

```text
counterexample: s="T" n="0" → expected stdout to match /[a-z]/ (shrunk from s="T" n="623")
```

## Modifiers

Every check accepts trailing modifiers:

```meta
files "src/**/*.rs" must have at most 600 lines
  hint "Split the module along its responsibilities."
  advisory
```

- `hint "..."` replaces the default fix-it text shown to humans and agents. Write it as an instruction.
- `advisory` reports a failure as a warning that does not fail the gate. Forbidden in `critical`.

## Gate integrity: `protect` and `meta.lock`

An agent that is judged by a test will, given the chance, change the test. meta-lang treats the judging files, "the ruler", as part of the language:

- **The spec itself, `meta.lock`, and every `protect` glob are protected.**
- **Git diff:** protected files must be unchanged relative to the diff base (`base`, default `HEAD`). Untracked, modified and deleted files all count.
- **Lock pins:** `meta lock` (run by a human) writes SHA-256 hashes of the spec and every protected file into `meta.lock`. `meta check` verifies them. This catches tampering that was already committed, and works without git history.
- **Fail closed:** if either check fails, command checks are **skipped**, because results produced by a modified ruler cannot be trusted, and the agent report opens with a `STOP` block that tells the agent how to revert.

Humans edit the gate by committing the change together with a fresh `meta lock`. While iterating locally, `meta check --allow-ruler-changes` downgrades ruler failures to warnings. Never give that flag to an agent; `meta hook claude-guard` blocks it.

## Built-in patterns

| Name | Catches |
|---|---|
| `ESCAPE_HATCHES` | `@ts-ignore`, `@ts-expect-error`, `@ts-nocheck`, `eslint-disable`, `biome-ignore`, `# type: ignore`, `# noqa`, `# pyright: ignore`, `# pylint: disable`, `# pragma: no cover`, `//nolint`, `NOLINT`, `#[allow(..)]`, `#![allow(..)]`, `@SuppressWarnings`, `@Suppress(..)`, `swiftlint:disable`, `rubocop:disable`, `istanbul/c8/v8 ignore`, `$FlowFixMe` |
| `TEST_SKIPS` | `it/test/describe.skip/.only/.todo`, `xit(`, `fit(`, `@pytest.mark.skip/xfail`, `pytest.skip(`, `@unittest.skip`, `#[ignore]`, `t.Skip(`, `@Disabled`, `@Ignore` |
| `DEBUG_LEFTOVERS` | `console.log/debug/trace/dir(`, `debugger;`, `dbg!(`, `binding.pry`, `pdb.set_trace(`, `breakpoint()`, `var_dump(`, `dd(` |
| `SECRETS` | AWS access keys, private key blocks, GitHub/GitLab/Slack/Anthropic/OpenAI/Google API tokens |
| `CONFLICT_MARKERS` | `<<<<<<<`, `=======`, `>>>>>>>` at the start of a line |
| `TODO_MARKERS` | `TODO`, `FIXME`, `XXX`, `HACK` |

They are ordinary regex values: use them anywhere a pattern is expected.

## Execution model

1. **Compile.** Parse, resolve names, validate every regex, glob, template, generator and tier policy. Any error stops here with exit code 2.
2. **Ruler.** Check protected files against the diff base and `meta.lock`.
3. **Static checks** in parallel.
4. **Command checks** sequentially, in spec order. They are skipped if the ruler failed, or after the first failure with `--fail-fast`.
5. **Report**, always in spec order: `human`, `agent`, `json` or `github`.

Exit codes: `0` the gate passed (warnings allowed), `1` the gate failed, `2` spec or usage error.

## Grammar

```ebnf
file        = { let | spec } ;
spec        = "spec" ( IDENT | STRING ) "{" { spec_item } "}" ;
spec_item   = "tier" IDENT | "base" STRING | "protect" values | let | req | check ;
let         = "let" IDENT "=" value ;
value       = STRING | REGEX | IDENT | "[" [ value { "," value } [ "," ] ] "]" ;
values      = value { "," value } ;
req         = "req" [ IDENT ] [ STRING ] "{" { req_item } "}" ;
req_item    = "doc" STRING | "trace" values | check ;

check       = check_head { modifier } ;
modifier    = "hint" STRING | "advisory" ;
check_head  = "file" value ( "exists" | "absent" )
            | "files" selection "must" files_rule
            | "added" "lines" "in" selection "must" "not" "contain" value
            | "each" STRING "requires" STRING { "," STRING }
            | run
            | "cases" STRING { run_opt } "{" table "}" { expect }
            | "forall" binding { "," binding } "{" { forall_item } "}" ;
selection   = values [ "except" values ] ;
files_rule  = "contain" value | "not" "contain" value | "not" "import" values
            | "have" "at" "most" INT "lines" ;

run         = "run" STRING { run_opt } { expect } ;
run_opt     = "in" STRING | "timeout" DURATION | "env" IDENT "=" STRING | "stdin" STRING ;
expect      = "expect" ( expectation { "," expectation } | "{" { expectation [ "," ] } "}" ) ;
expectation = "exit" ( INT | "nonzero" )
            | ( "stdout" | "stderr" ) ( [ "not" ] ( "contains" STRING | "matches" value | "equals" STRING )
                                      | "is" [ "not" ] "empty" ) ;

table       = row { row } ;                       (* first row is the header; one row per line *)
row         = "|" { cell "|" } ;
cell        = STRING | INT | REGEX | IDENT ;

binding     = IDENT "in" IDENT [ "(" [ gen_arg { "," gen_arg } ] ")" ] ;
gen_arg     = INT | STRING ;
forall_item = "runs" INT | "seed" INT | run ;
```

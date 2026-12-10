# Diagnostics

Every compiler message has a stable code. Errors (`E`) stop compilation, so the gate never runs with a broken spec; warnings (`W`) are reported and compilation continues.

```text
error[E0301]: unknown tier `critcal`
 --> gate.meta:2:8
  |
2 |   tier critcal
  |        ^^^^^^^ expected one of: prototype, standard, critical
  |
  = help: did you mean `critical`?
```

Use `meta compile --message-format json` (or `meta check --format json`) for machine-readable diagnostics with `code`, `severity`, `message`, `file`, `line`, `column`, `label`, `help` and `notes`.

## Lexical (E00xx)

| Code | Meaning |
|---|---|
| E0001 | Unexpected character |
| E0002 | Invalid number or duration (out of range, unknown unit, negative duration) |
| E0003 | Unterminated string or `"""` block |
| E0004 | Unknown escape sequence in a string |
| E0005 | Unterminated regex literal |

## Syntax (E001x–E002x)

| Code | Meaning |
|---|---|
| E0010 | Expected a specific token (`{`, `}`, `=`, …) |
| E0011 | Expected a specific keyword, with a suggestion for near misses |
| E0012 | Expected a name |
| E0013 | Expected a string |
| E0014 | Expected a number |
| E0015 | Only `spec` and `let` are allowed at the top level |
| E0016 | Expected a value (string, regex, name or list) |
| E0017 | Expected a spec name |
| E0018 | Unknown spec item (with "did you mean") |
| E0019 | Unknown requirement item (with "did you mean") |
| E0020 | `expect` used after a check that does not run a command |
| E0021 | `file` must be followed by `exists` or `absent` |
| E0022 | Incomplete `files … must` rule |
| E0023 | `timeout` needs a duration such as `30s` |
| E0024 | An expectation must start with `exit`, `stdout` or `stderr` |
| E0025 | Unknown stream assertion (`contains`, `matches`, `equals`, `is empty`) |
| E0026 | Malformed table row |
| E0027 | Missing or invalid table header |
| E0028 | Invalid item in a `forall` body, or more than one `run` |
| E0029 | Invalid generator argument |

## Names and types (E01xx–E02xx)

| Code | Meaning |
|---|---|
| E0101 | A name is defined twice, or shadows a built-in pattern |
| E0102 | Unknown name (with "did you mean") |
| W0103 | A `let` binding is never used |
| E0201 | Wrong kind of value (e.g. a regex where a glob is expected) |
| E0202 | Invalid or empty glob |
| E0203 | A path or glob escapes the gate root (absolute or `..`) |
| E0204 | Unknown regex flag |
| E0205 | Invalid or empty regex / search string |

## Spec structure (E03xx)

| Code | Meaning |
|---|---|
| E0300 | No `spec` block, or more than one |
| E0301 | Unknown tier |
| E0302 | `tier` or `base` declared twice |
| E0303 | Invalid `base` ref |
| E0304 | Duplicate requirement id |
| E0305 | `trace` in a requirement without an id |
| E0306 | A requirement has no checks |
| E0307 | More than one `hint` on a check |
| E0308 | Non-positive line limit |
| E0309 | Invalid path template in `each` (no capture, unknown capture, wildcard in a required path, …) |
| E0310 | Empty command |
| E0311 | A `run` option is repeated or invalid |
| W0312 | `{placeholder}` that names no column or variable |
| E0313 | Exit code outside 0–255 |
| E0320 | Duplicate table column |
| W0321 | Table column never used in the command |
| E0322 | Table has no rows |
| E0323 | Row and header have different numbers of cells |
| E0324 | Invalid cell for its column |
| E0330 | `forall` without `run` |
| E0331 | Variable bound twice in `forall` |
| W0332 | Generated variable never used in the command |
| E0333 | `runs` outside 1–100000 |
| E0334 | Unknown or invalid generator |

## Tier policies (E04xx)

These only fire in `tier critical`.

| Code | Meaning |
|---|---|
| E0410 | No `protect` declared |
| E0411 | Requirement without `trace` |
| E0412 | `advisory` check |
| E0413 | Command without explicit `timeout` |
| E0414 | Check outside a requirement |
| E0415 | Requirement without an id |

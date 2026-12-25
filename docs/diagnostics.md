# Diagnostics

Every compiler message has a stable code. Errors (`E`) stop compilation, so a gate never runs from a broken or unproved spec. Warnings (`W`) are reported and compilation continues.

```text
error[E0534]: invariant `NoCarsOnWalk` violated in machine `Crossing` after 2 step(s)
  --> gate.meta:15:7
   |
15 |       not (walk and car == Green)
   |       ^^^^^^^^^^^^^^^^^^^^^^^^^^ false in the last state below
   |
   = note: counterexample trace (shortest path, 2 transition(s)):
             state 0 (init):   { car: Red, walk: false }
             step  1:          go()
             state 1:          { car: Green, walk: false }
             step  2:          press()
             state 2 (broken): { car: Green, walk: true }
   = help: strengthen `press`'s `require` guard or fix its `step` transition
```

`meta check --format json`, `meta verify --format json` and `meta compile --message-format json` emit the same diagnostics as JSON with `code`, `severity`, `message`, `file`, `line`, `column`, `label`, `help` and `notes`. `--format sarif` produces SARIF 2.1.0 for code-scanning tools.

## Lexical (E000x)

| Code | Meaning |
|---|---|
| E0001 | Unexpected character |
| E0002 | Invalid number or duration (out of range, unknown unit, negative duration) |
| E0003 | Unterminated string or `"""` block |
| E0004 | Unknown escape sequence in a string |
| E0005 | Unterminated regex literal |

## Syntax (E001x–E004x)

| Code | Meaning |
|---|---|
| E0010 | Expected a specific token or keyword (`{`, `=`, `:`, …) |
| E0012 | Expected a name |
| E0013 | Expected a string |
| E0014 | Expected a number |
| E0015 | Unknown top-level item (only `include`, `let`, `type`, `fn`, `law` and `spec`) |
| E0016 | Expected a value (string, regex, name or list) |
| E0018 | Unknown item in a `spec` block (with "did you mean") |
| E0019 | Unknown item in a `req` block (with "did you mean") |
| E0021 | `file` must be followed by `exists` or `absent` |
| E0022 | Incomplete `files … must` rule |
| E0023 | `timeout` needs a duration such as `30s` |
| E0024 | Malformed expectation (must start with `exit`, `stdout` or `stderr`; unknown stream assertion) |
| E0026 | Malformed `cases` table header or cell |
| E0028 | Invalid item in a `forall` body, more than one `run`, or a bad generator argument |
| E0030 | Unknown decision `policy` (use `disjoint` or `first_match`) |
| E0031 | Decision row has fewer cells than the table has inputs |
| E0032 | Expected a pattern in a decision cell |
| E0033 | Unknown `bind` protocol (use `cli` or `json`) |
| E0034 | Unknown option in a `bind { … }` block (`traces`, `steps`, `seed`) |
| E0035 | Unknown item in a `machine` block |
| E0036 | Unknown item in an `action` block |
| E0037 | Unknown option in a `verify { … }` block |
| E0038 | Expected `true` or `false` |
| E0039 | Expected an expression |
| E0040 | Unknown operator after a JSON selector |
| E0041 | Expected a JSON literal (`true`, `false`, `null`, a number or a string) |
| E0042 | A `property` body is not a temporal formula (`always`, `eventually`, `until`, `unless`, `leads_to`, `possibly`) |
| E0043 | Expected `fair`, `strong fair`, `fault` or `unfair` in a property's `assume { … }` block |
| E0044 | `symmetric` modifier applied to a record or alias type (only enum types can be `symmetric`) |
| E0045 | Invalid Markov `weight`, `cost`, or `expect prob(...)` / `expect cost(...)` syntax |

## Names and values (E01xx, E020x)

| Code | Meaning |
|---|---|
| E0101 | A name is defined twice, or shadows a built-in pattern |
| E0102 | Unknown name (with "did you mean") |
| W0103 | A `let` binding is never used |
| E0201 | Wrong kind of value (e.g. a regex where a glob is expected) |
| E0202 | Invalid or empty glob, or invalid import pattern |
| E0203 | A path or glob escapes the gate root (absolute or `..`) |
| E0204 | Unknown regex flag |
| E0205 | Invalid or empty regex / search string |

## Includes, types and expressions (E021x–E024x)

| Code | Meaning |
|---|---|
| E0210 | `include` path cannot be resolved or leaves the workspace |
| E0211 | Circular `include` |
| E0212 | Included file cannot be read |
| E0213 | Included file has syntax errors |
| E0214 | Included file defines a `spec` (includes share `type`, `fn`, `law` and `let` only) |
| E0220 | Function defined twice, or shadows a built-in function |
| E0221 | Duplicate parameter |
| E0222 | Unknown variable, enum variant or function (with "did you mean") |
| E0223 | Wrong number of arguments |
| E0224 | Duplicate law, decision or machine name, or a decision that shadows a function |
| E0230 | Type mismatch |
| E0231 | Unknown or missing record field, or `with` on a non-record |
| E0232 | Indexing a value that cannot be indexed |
| E0233 | Quantifier over something that is not a type, range, `List` or `Set` |
| E0234 | `match` with no arms |
| E0240 | Type defined twice, or redefines a built-in type |
| E0241 | Enum variant already used by another enum |
| E0242 | Cyclic type alias |
| E0243 | Duplicate record field |
| E0244 | Unknown type, or wrong number of type arguments |

## Spec structure (E03xx)

| Code | Meaning |
|---|---|
| E0300 | No `spec` block, or more than one |
| E0301 | Unknown tier |
| E0302 | Duplicate tier, proof policy or diff base |
| E0303 | Invalid `base` ref |
| E0304 | Duplicate requirement id |
| E0305 | `trace` in a requirement without an id |
| E0306 | A requirement has no checks |
| E0307 | More than one `hint` on a check |
| E0308 | Non-positive limit in `at most N lines`, `bytes` or `times` |
| E0309 | Invalid path template in `each` (no capture, unknown capture, wildcard in a required path, …) |
| E0310 | Empty command |
| E0311 | A `run` option is repeated or invalid |
| W0312 | `{placeholder}` that names no column or variable |
| E0313 | Exit code outside 0–255 |
| E0314 | `json` block without assertions |
| E0315 | `layers` with fewer than two layers |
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
| E0344 | Malformed JSON Pointer in a typed JSON contract |

## Tier policies (E04xx)

These only fire in `tier critical`.

| Code | Meaning |
|---|---|
| E0410 | No `protect` declared |
| E0411 | Requirement without `trace` |
| E0412 | `advisory` check |
| E0413 | Command without explicit `timeout` |
| E0414 | Check, law, decision or machine outside a requirement |
| E0415 | Requirement without an id |

## Verification (E05xx)

These come from `meta verify`, which `meta check` and `meta compile` also run before anything else. Every one carries a concrete witness: an input, a pair of overlapping rows, or a shortest trace from the initial state.

### Decision tables and laws

| Code | Meaning |
|---|---|
| E0501 | Table header does not match the decision's parameters |
| E0502 | Decision table has no rows |
| E0503 | Pattern does not fit the column's type (e.g. a `Bool` pattern in an `Int` column, an unknown variant) |
| E0505 | No valid inhabitant was found in the checked domain |
| E0506 | A `law` is false; the note gives the counterexample |
| E0507 | Evaluating a `law` failed (division by zero, overflow, recursion limit); the note gives the input |
| E0508 | Verification budget exceeded for a law, decision or machine choice. Split the cases or narrow the domains |
| E0509 | Missing certificate, or a bounded, sampled or vacuous result under `proof exhaustive` |
| W0501 | A `law` quantifies over an empty domain |
| W0502 | A `law` of the form `A implies B` holds only because `A` was never true |
| E0510 | Decision table is not exhaustive; the note gives an input no row matches |
| E0511 | Two rows overlap and disagree (policy `disjoint`); the note gives the shared input |
| E0512 | A row can never fire (shadowed by earlier rows, or matches no valid input) |
| E0513 | A row's output violates the declared return type |
| E0514 | Evaluating a row's output failed for some input |

### State machines

| Code | Meaning |
|---|---|
| E0520 | Missing `state` block or duplicate state field |
| E0521 | `init` misses a field, sets one twice, or names an unknown one |
| E0522 | No actions, or an action defined twice |
| E0523 | Action has neither `step` nor `ensure`, assigns an unknown field, or assigns a field twice in one step |
| E0524 | Malformed multi-step action: `ensure` on an action with several steps, `var` locals in a single-step action, a duplicate step label, or a parameter or local that shadows a state field |
| E0525 | Two invariants, properties, `reachable` goals or `transition` rules share a name |
| E0526 | `running(...)`, `at(...)` or `enabled(...)` outside a machine, or naming an unknown action or step label |
| E0527 | Invalid `assume { … }` override on a property: unknown action, duplicate action, or `assume` on a pure safety `always` property |
| E0528 | `possibly` contains a linear temporal operator (`always`, `eventually`, `until`, `unless`, `leads_to`) |
| E0529 | `expect cost(...)` names a cost counter not declared on any action in the machine |
| E0530 | `init` violates a field's type, or evaluating a `require` or `await` failed |
| E0531 | An invariant or `always` property is already false in the initial state |
| E0532 | An action can drive a field outside its type; the label points at the assignment |
| E0533 | An action can violate its `ensure` |
| E0534 | An invariant or `always` property is violated in a reachable state (including the intermediate states of multi-step actions, and after a crash) |
| E0535 | Deadlock: a reachable non-terminal state with no enabled action, or running threads that all wait on an `await` that can never become true |
| E0536 | An action is never enabled within the search bound |
| W0536 | The same, reported as a warning in `tier prototype` |
| E0537 | A relational action needs an explicit step because its successor domain cannot be fully enumerated |
| E0538 | A `transition` rule is false for some step; the note gives the trace ending in that step |
| E0539 | Indeterminate (`unknown`) deadlock, action reachability, `enabled(...)`, or fairness check because action inputs were sampled (incomplete input enumeration) |
| E0540 | A liveness `property` fails: the note gives an infinite fair behaviour as a lasso (a trace, then a loop that repeats forever, or a state the behaviour never leaves) and the help says which action's fairness would rule it out |
| E0541 | A `reachable` goal is impossible: no state in the full state space satisfies it |
| W0541 | A `reachable` goal was not reached within the search bound (or in `tier prototype`) |
| E0542 | A quantitative Markov expectation (`expect prob(...)` or `expect cost(...)`) failed |
| E0543 | A named `scenario` regression test on a state machine failed (`call`, `reject`, or `expect` did not hold) |
| E0544 | A quantitative Markov expectation cannot be decided: the explored graph is incomplete (search bound or sampled inputs), the work budget ran out with the computed interval straddling the bound, or the metric is undefined (cost in a chain that both terminates and runs forever). Distinct from E0542, which means the bound is definitely violated |
| W0544 | A machine declares Markov weights or costs (but no `expect`) and its explored graph is incomplete: no Markov numbers are reported, and the JSON carries `markov_withheld` with the reason |
| W0545 | Symmetry of a `symmetric` enum is broken by a literal variant reference in a machine; symmetry reduction is disabled for that enum |

## Architecture, Decisions & Waivers (E004x, E06xx)

| Code | Meaning |
|---|---|
| E0046 | Expected `symbol` or `label` after `lock` |
| E0047 | Unexpected token or unknown visibility inside a `component` block |
| E0048 | Unexpected token inside a `waive` block |
| E0049 | `waive` block is missing a required `reason "..."` |
| E0050 | Unexpected token inside an `adr` block |
| E0601 | Duplicate `adr` id in the same spec |
| E0602 | Duplicate `component` id in the same spec |
| E0603 | Unknown `adr` id referenced in a `per` clause |
| E0604 | Unknown `component` id referenced in `parent`, `uses`, or `forbids` |
| W0605 | An `adr` `governs` clause names an unknown component or requirement id |
| E0606 | Invalid `owns` on an `external` component, or `packages` on an internal component |
| E0607 | A `component` lists the same target in both `uses` and `forbids` |
| E0608 | Cycle detected in `component` `parent` hierarchy |
| W0609 | An `adr` has status `challenged` and should be reviewed |
| E0610 | Invalid `waive` expiration date (expected calendar-valid `YYYY-MM-DD`) |
| E0611 | Unknown `adr` status (expected `active` or `challenged`) |
| W0612 | Component is marked `internal` without declaring a `parent` |

# The meta-lang language reference

A `.meta` file has two halves that share one type system:

- **Formal models**: types, pure functions, laws, decision tables and state machines. `meta verify` checks them before anything runs and rejects the spec with a concrete counterexample when they are wrong.
- **Gate checks**: what the codebase and its commands must satisfy. `meta check` compiles them into a Quality Gate and runs it. A `bind` clause connects the two halves: it holds a real implementation to a verified decision table or state machine.

Use a typed JSON contract to check a report, a configuration file or a collection of records with the same expressions used in laws. The compiler checks the contract before the engine reads the file.

- [Lexical structure](#lexical-structure)
- [Files, specs and tiers](#files-specs-and-tiers)
- [Types](#types)
- [Expressions](#expressions)
- [Functions and laws](#functions-and-laws)
- [Decision tables](#decision-tables)
- [State machines](#state-machines)
- [Conformance: `bind`](#conformance-bind)
- [What `meta verify` proves](#what-meta-verify-proves)
- [Values and `let`](#values-and-let)
- [Requirements](#requirements)
- [Proof policy](#proof-policy)
- [Typed JSON contracts](#typed-json-contracts)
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
| Identifier | `spec`, `PAY-001`, `src_files` | Letters, digits, `_` and `-`; must not start with a digit. Keywords are contextual. A `-` between identifiers is part of the name (`PAY-001`); write `a - b` with spaces to subtract. |
| String | `"src/**/*.ts"`, `"line\n"` | Escapes: `\n \t \r \0 \\ \"`. |
| Multi-line string | `"""` … `"""` | No escapes. Leading newline, trailing blank line and common indentation are removed. |
| Regex | `/parse(Float\|Int)/i` | Rust [`regex`](https://docs.rs/regex) syntax (no look-around or backreferences). Escape a slash as `\/`. Flags: `i` case-insensitive, `m` multi-line, `s` dot matches newline, `x` verbose, `U` lazy. A `/` after a value is division. |
| Integer | `42`, `-5`, `10_000` | 64-bit signed. `_` separators are kept by `meta fmt`. |
| Duration | `500ms`, `30s`, `5m`, `1h` | Used by `timeout`. |
| Operators | `+ - * / % == != < <= > >= => <=> -> .. ..=` | `and or not implies iff in` are word operators. |
| Punctuation | `{ } [ ] ( ) , : = \| .` | |

Whitespace and newlines are insignificant, except inside tables (`cases` and `decision`), where each row is one line.

## Files, specs and tiers

A file contains exactly one `spec` block, plus any number of top-level `include`, `let`, `type`, `fn` and `law` items.

```meta
include "shared/money.meta"     // types, fns, laws and lets from another file

type Cents = Int where self >= 0

spec checkout {
  tier critical          // prototype | standard (default) | critical
  base "origin/main"     // diff base for added lines and changed files (default "HEAD")
  protect "tests/acceptance/**", "tsconfig.json"

  // types, fns, laws, decisions, machines, requirements, checks and lets
}
```

The spec name is an identifier or a string. All paths and globs are relative to the directory containing the spec (override with `meta check --root DIR`). Absolute paths and `..` are rejected at compile time.

`include "path"` is resolved relative to the including file. Included files may define `type`, `fn`, `law` and `let`, but not a `spec`. Cycles are reported (E0211).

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
| Checks, laws, decisions and machines must live inside a `req` | | | ✓ (E0414) |
| A selection that matches no files | warn | warn | **fail** |
| Diff checks outside a git repository | skip | skip | **fail** |
| Missing `meta.lock` | skip | skip | **fail** |


## Types

```meta
type Plan   = Free | Pro | Team                          // enum
type Cents  = Int where self >= 0 and self <= 10_000     // refinement
type Even   = Int where n: n % 2 == 0                    // named binder
type Account {                                           // record
  plan: Plan,
  seats: Int where self >= 1,
  coupon: Option<Cents>,
}
```

| Type | Values |
|---|---|
| `Int` | 64-bit signed integers. Overflow is an error, never a wrap. |
| `Bool` | `true`, `false` |
| `Str` | Strings; `len` counts characters |
| `List<T>`, `Set<T>`, `Map<K, V>`, `Option<T>` | `[1, 2]`, `{1, 2}`, `{=>}` / `{ k => v }`, `Some(x)` / `None` |
| Enum | `type T = A \| B \| C`, or `symmetric type Node = N1 \| N2 \| N3` for exact `N!` nominal symmetry reduction. Variant names are global and must be unique across enums. |
| Record | `type R { field: T, ... }`, literal `R { field: v }` |
| Refinement | `T where predicate`. `self` (or the binder named before `:`) is the value. |

Refinements are checked everywhere a value flows into the type: parameters, decision outputs, machine state after every step, and data a bound implementation returns. `meta verify` also proves every refinement is inhabited (E0505), so `Int where self > 100 and self < 50` is rejected instead of silently making every check vacuous.

## Expressions

The expression language is pure and total: no side effects, no I/O, and every runtime error (division by zero, overflow, a recursion depth over 64) is reported with the input that caused it.

| Precedence (loose → tight) | Operators |
|---|---|
| 1 | `iff`, `<=>` |
| 2 | `implies`, `=>` (right-associative) |
| 3 | `or`, `\|\|` |
| 4 | `and`, `&&` |
| 5 | `== != < <= > >=`, `in`, `not in` |
| 6 | `+ -` |
| 7 | `* / %` |
| 8 | unary `-`, `not`, `!` |
| 9 | `f(x)`, `r.field`, `xs[i]` |

`/` and `%` are **Euclidean**: `-7 / 2 == -4` and `-7 % 2 == 1`, so `%` is never negative. This is the convention of SMT-LIB and Dafny, which keeps `--emit smt2` exact.

| Form | Example |
|---|---|
| Conditional | `if seats >= 10 then 9 else 10` |
| Local binding | `let base = 10 * seats in base - base / 10` |
| Match | `match plan { Free => 0, Pro => 12, _ => 10 }` (patterns as in decision tables) |
| Quantifiers | `forall x in Cents, p in Plan: f(p, x) <= x`, `exists i in 0..=9: g(i)` |
| Membership | `status in [Funded, Disputed]`, `n in 1..=5`, `x not in xs` |
| Records | `Account { plan: Pro, seats: 3, coupon: None }`, `a with { seats: 4 }`, `a.plan` |

Quantifiers range over a type, a range (`lo..=hi`, `lo..hi`), a `List` or a `Set`.

Built-in functions: `abs(x)`, `min(a, b)`, `max(a, b)`, `clamp(x, lo, hi)`, `len(xs)`, `is_empty(xs)`, `sum(xs)`, `contains(xs, x)`, `starts_with(s, p)`, `ends_with(s, p)`, `is_some(o)`, `is_none(o)`, `unwrap_or(o, default)`, `Some(x)`.

Collections are values, so updates return a new collection: `insert(set, x)`, `remove(set_or_list_or_map, x)` (a list loses its first `x`), `append(list, x)`, `set_at(list, i, x)`, and map operations `map()`, `put(m, k, v)`, `get(m, k)` (`Option<V>`), `get_or(m, k, default)`, `keys(m)`, `values(m)`, `m[k]`. Inside a machine, `running(action)` and `at(action.step)` count running threads (see [Concurrency](#concurrency-multi-step-actions)), and `enabled(action)` checks whether `action` is enabled right now (ignoring search bounds and excluding crashes).

## Functions and laws

```meta
fn price(plan: Plan, seats: Int) -> Int =
  match plan {
    Free => 0,
    Pro => 12 * seats,
    Team => let base = 10 * seats in if seats >= 10 then base - base / 10 else base,
  }

law PriceIsMonotone "More seats never cost less" {
  forall p in Plan, a in 1..=50, b in 1..=50: a <= b implies price(p, a) <= price(p, b)
}
```

A `fn` is a pure function. Its parameter and return types are its contract, checked on every concrete call: an argument outside a parameter's type is the caller's fault, so the error points at the call and names the definition (``argument `x` of `flip` is 2, which violates Bit``); a result outside the return type is the function's fault, so the error points at the definition and marks the call (``flip` returned 2, which violates its return type Bit``). A law over the whole domain (`forall x in Bit: flip(x) == 1 - x`) checks the contract for every input, where a single call (`flip(0) == 1`) only checks that call. For a function defined in an included file the error stays at the call and says so.

A `law` is a closed boolean formula that must hold, usually a `forall`. Laws may call functions and decision tables. `meta verify` evaluates the law over its domains:

- Finite domains (enums, `Bool`, small integer ranges) are enumerated completely, and the result says `proved exhaustively`.
- Large integer domains are partitioned at every constant that appears in the law, the functions it calls and the decision tables it uses (each constant `c` contributes `c - 1`, `c`, `c + 1`), plus the domain's bounds. The result then says `holds on N boundary-partitioned instances`: strong evidence, not a proof. Use `meta compile --emit smt2` to discharge the law for all integers with an SMT solver.

A falsified law is E0506 with the counterexample. A law `A implies B` where `A` was never true is W0502, because it proves nothing.

## Decision tables

```meta
decision fee(plan: Plan, amount: Cents) -> Cents {
  doc "Platform fee in cents."
  | plan | amount         | -> | fee |
  | Free | 0..=999        | -> | 0   |
  | Free | 1_000..=10_000 | -> | 50  |
  | Pro  | _              | -> | 0   |
}
```

The header names the input columns (they must match the parameters, in order) and the output column after `->`. Each row is one line. Output cells are expressions and may use the parameters.

| Pattern | Matches |
|---|---|
| `_` | anything |
| `Free`, `true`, `42`, `"text"` | that value |
| `0..=999`, `0..1000` | an integer range (inclusive / exclusive) |
| `< 10`, `<= 10`, `> 10`, `>= 10`, `!= 0` | an integer comparison |
| `Free, Pro` or `(Free \| Pro)` | any of the alternatives |
| `Some(p)`, `None` | an `Option` |

`policy disjoint` (the default) means rows must not overlap unless they agree, so the order of rows does not matter. `policy first_match` means the first matching row wins and overlaps are allowed.

The compiler checks four properties of each table.

| Property | Error | Witness |
|---|---|---|
| **Complete**: every input matches some row | E0510 | an input no row matches |
| **Consistent**: overlapping rows agree (`disjoint`) | E0511 | the shared input and both outputs |
| **No dead rows**: every row fires for some input | E0512 | the shadowed row |
| **Well-typed output**: every output satisfies the return type | E0513 | the input and the bad output |

The certificate distinguishes `inputs_enumerated` (all concrete inputs were visited) from `exhaustive` (all obligations were covered). For literal integer, Boolean or string outputs, the compiler can also prove a table by partitioning simple integer intervals and strings. It checks values around each integer cut and includes a string outside the listed literals. Arbitrary predicates and computed outputs may only be sampled. The verdict then reports the size of that sample. Conformance vectors are a separate subset of checked inputs.

A decision table is a function: laws, functions and machine guards can call `fee(plan, amount)`.

## State machines

```meta
machine Escrow {
  state {
    status: Status,
    held: Cents,
  }

  init {
    status: Open,
    held: 0,
  }

  terminal {
    status in [Released, Refunded]
  }

  invariant Conservation {
    status in [Funded, Disputed] iff held > 0
  }

  action deposit(amount: Int where self in [100, 2_500]) {
    require status == Open
    step {
      status = Funded
      held = amount
    }
  }

  action release() {
    require status == Funded
    step {
      status = Released
      held = 0
    }
    ensure held == 0 and old.held > 0
  }

  verify {
    depth 12
    max_states 10_000
  }
}
```

| Item | Meaning |
|---|---|
| `state { [ephemeral] f: T, ... }` | The state variables and their (refinement) types. `ephemeral` fields reset to their `init` value on a node crash when `crashes true` is set. |
| `init { f: v, ... }` | The initial state; every field exactly once |
| `terminal { p }` | States where stopping is fine (excluded from deadlock checking; absorbing in Markov analysis) |
| `invariant Name { p }` | Must hold in every reachable state |
| `property Name [assume { ... }] { ... }` | A temporal formula: `always`, `eventually`, `until`, `unless`, `leads_to`, `possibly` (CTL `EF`), and boolean connectives, with optional per-property fairness overrides (`assume { fault a, fair b }`) |
| `transition Name { p }` | Must hold for every step; bare names are the post-state, `old.f` the pre-state. Steps that change no field are exempt. |
| `reachable Name { p }` | Some reachable state satisfies `p`. Guards against a model that is safe only because it cannot do anything. |
| `expect prob(p) >= 0.99` / `expect cost(c[, p95]) <= 200` | Quantitative Markov chain SLA bounds verified over exact absorption/steady-state probabilities and cost percentiles |
| `action a(params) [weight N] [cost c = N] { ... }` | A transition. Parameters may be refined to bound inputs. Prefix `fair`, `strong fair` or `fault` for fairness; add `weight` and `cost` for Markov analysis. |
| `require p` | Guard: the action is enabled only when `p` holds. Bare names are the current state. |
| `step [label] { [choose x in xs] [await p] f = e ... }` | Simultaneous assignment. `choose x in xs` nondeterministically branches over a dynamic collection/range (disabling the step when empty). Several `step`s make the action non-atomic (a thread). |
| `ensure p` | Postcondition. **Bare names are the post-state; `old.f` is the pre-state.** Without `step`, `ensure` alone defines the transition relationally. |
| `step label { await p  f = e ... }` | Several `step`s make the action non-atomic: it runs as a thread (see [Concurrency](#concurrency-multi-step-actions)). |
| `var x: T = e` | A thread-local variable of a multi-step action |
| `verify { ... }` | Search limits: `depth N` (default 10), `max_states N` (5000), `deadlocks true\|false` (default: on when `terminal` is given), `reachability true\|false` (default on), `threads N` (default 2), `crashes true\|false` (default off) |

`meta verify` explores the state space breadth-first from `init`, firing every action with every input from its parameter domain, and checks:

| Property | Error |
|---|---|
| `init` satisfies the field types and every invariant | E0530, E0531 |
| No step drives a field outside its type | E0532 |
| Every `ensure` holds | E0533 |
| Every invariant and `always` property holds in every reachable state | E0534 |
| No reachable non-terminal state is stuck, and no running threads wait on each other forever | E0535 |
| Every action is enabled somewhere | E0536 |
| Every `transition` rule holds on every step | E0538 |
| Every liveness `property` holds on every fair infinite behaviour | E0540 |
| Every `reachable` goal is reached | E0541 |

Because the search is breadth-first, every safety counterexample is a **shortest** trace from `init`. The result states whether it covered the complete state space (`proved over the full state space`) or stopped at a bound (`checked (bounded: depth 10, sampled action inputs)`). Integer parameters with more than 8 values are sampled at their boundaries; refine them (`amount: Int where self in [100, 2_500]`) to make the search exhaustive.

### Liveness and fairness

Invariants say nothing bad ever happens. Liveness properties say something good eventually does: the money is paid out, the job finishes, the lock is released.

```meta
property Settles { status == Funded leads_to status in [Released, Refunded] }
property Completes { eventually job == Done }
property Progress { always eventually queue_len == 0 }
property Stable { eventually always leader_elected }
```

| Form | Holds when every fair infinite behaviour … |
|---|---|
| `eventually p` | reaches a state where `p` holds |
| `always eventually p` | passes through `p`-states again and again, forever |
| `eventually always p` | reaches a point after which `p` holds forever |
| `p leads_to q` | follows every `p`-state with a `q`-state (then or later) |
| `p until q` | reaches a `q`-state, with `p` holding in every state before it (strong until) |
| `p unless q` | keeps `p` holding before the first `q`-state, or forever if `q` never holds (weak until) |
| `possibly p` | (CTL `EF`) from that state, some crash-free path reaches a `p`-state |
| `always p` | keeps `p` in every state (nested: `always (tier == Basic implies always not refunded)`) |

A prefix operator takes the whole state predicate after it: `eventually p or q` means `eventually (p or q)`. Write `(eventually p) or q` for the other reading.

Per-property fairness assumptions let one machine verify properties under different environment assumptions without duplicating the spec:

```meta
property CacheCatchesUp assume { fault commit, fair recover } {
  eventually always (forall n in Node: get_or(cache, n, 0) == get_or(wal, n, 0))
}
```

General temporal formulas are checked via a Vardi–Wolper generalized Büchi automaton product with Emerson–Lei fair SCC refinement (and reverse BFS for `possibly`).

### Symmetry reduction, ephemeral state, and Markov SLA analysis

- **Nominal symmetry (`symmetric type Node = N1 | N2 | N3`)**: every state is canonicalized to the lexicographically smallest member of its symmetry orbit, giving up to an `N!` state-space reduction. If the machine or a helper function references a literal variant (e.g. `N1`), `meta verify` emits `W0545` and falls back to unreduced search so results stay sound.
- **Ephemeral state (`ephemeral cache: Map<Node, Ver>`)**: when `verify { crashes true }` is set, a node crash resets all `ephemeral` fields to their `init` values and drops running threads while preserving durable fields.
- **Markov chains & performance (`weight`, `cost`, `expect`)**: declaring `weight N` or `cost name = N` on actions turns the explored graph into an exact Discrete-Time Markov Chain. `meta verify` computes absorption / steady-state probabilities, expected mean costs, and exact absorption percentiles (`p50`, `p90`, `p95`, `p99`), and verifies quantitative bounds (`expect prob(status == Succeeded) >= 99%`, `expect cost(latency, p95) <= 200`, failing with `E0542`). The rules that keep these verdicts honest:
  - **Only a complete graph is analysed.** When the search stopped at `depth` or `max_states`, or action inputs were sampled, missing transitions would hand their probability and cost to the states that remain. Every `expect` is then indeterminate (`E0544`, exit 2), distinct from a violation (`E0542`); a machine with weights or costs but no `expect` gets `W0544` and no numbers, and its JSON carries `markov_withheld` with the reason. `proof exhaustive` still reports `E0509` for the bounded search.
  - **Termination is a graph property.** The reachable closed (bottom) strongly connected classes decide the chain: all absorbing (terminal or dead states) means it terminates (`chain: absorbing`) and `cost(c)` is the expected total cost; none absorbing means it runs forever (`recurrent`) and `cost(c)` is the long-run cost per step; both (`mixed`) leaves cost metrics undefined (`E0544`) while `prob(...)` is still decided. A percentile needs a terminating chain (`E0542` for a recurrent one).
  - **Every value is an interval.** Probabilities and means come from first-passage solves whose residual is turned into certified bounds; `p99 <= b` is decided as `P(cost <= b) >= 0.99`, where absorbed mass bounds the probability from below and unabsorbed mass that has not yet passed `b` bounds it from above (costs are non-negative, so mass past `b` never returns). Unabsorbed mass is never renormalised away. An `expect` passes only when the whole interval satisfies it and fails only when none of it does; when the work budget runs out first it is indeterminate (`E0544`). Reported percentiles are shown only when the bounds pin them to one value, and the JSON records each decided bound under `markov.evidence` with its method and interval.

### Simulation, typed traces, strict replay, ITF export, and scenarios

- `meta verify --depth N --max-states N --threads N --crashes true|false`: override search bounds from the CLI without editing the spec.
- `meta verify spec.meta --machine Worker --goal RetriedTwice --trace-out worker.trace.json`: save a shortest BFS `reachable` witness (or, without `--goal`, the first safety counterexample) as a lossless typed `meta-trace/v1` file bound to the SHA-256 digest of the spec and its recursive `include`s. Pass `--trace-format itf` for experimental ADR-015 Informal Trace Format export (`#bigint`, `#set`, `#map`, unit/option variants, and `mbt::actionTaken`/`mbt::nondetPicks`).
- `meta sim spec.meta --runs 200 --steps 50 --seed 2026 [--observe Goal --stop-on-hit --trace-out hit.trace.json]`: Monte Carlo simulation for large models, checking the exact same initial-state and per-step safety obligations as `meta verify`, observing `reachable` goals without perturbing the PRNG stream, and reporting action coverage histograms and empirical costs.
- `meta trace spec.meta --steps "deposit(amount: 100), dispute()" --extend 1`: replay a concrete sequence with field diffs (`Δ`) and fan out `N` steps ahead. Explicit calls (`action(k: val)`) are parsed and evaluated directly against parameter types and refinements without relying on exploration samples.
- `meta trace spec.meta --replay worker.trace.json`: strictly re-evaluate a saved `meta-trace/v1` trace from `init`, checking spec digest, types, exact states, choice bindings, and final outcome (exits `0` only on a matched passing/goal trace, `1` on mismatch or a faithfully reproduced violation, `2` on format/digest/evaluation errors).
- `meta trace spec.meta --emit-scenario worker.trace.json`: generate a `scenario` block draft on stdout from a saved trace (without baking violated states as passing expectations).
- **Named `scenario` blocks** inside `machine`: declare executable regression tests directly in the spec using `call action(...)`, `reject action(...)`, and `expect <bool-expr>`. Scenarios run automatically during `meta verify` and `meta check` (failing with `E0543` on mismatch), can be run individually via `meta trace spec.meta --scenario Name`, and never alter exploration inputs or `proof exhaustive` verdicts:

```meta
scenario DisputeFreezesFunds {
  call deposit(amount: 100)
  expect status == Funded and held == 100
  call dispute()
  reject release()
  expect status == Disputed and held == 100
  call refund()
  expect status == Refunded and held == 0
}
```

- `meta check spec.meta --save-failure fail.log.json` and `meta trace spec.meta --validate-log fail.log.json`: save a shrunk `bind json` conformance failure log (`meta-conformance-log/v1`) and validate recorded `meta-machine/v1` request/response logs offline without spawning any external process.
- `meta compile spec.meta --emit html -o explorer.html`: zero-dependency offline interactive HTML State-Space & Trace Explorer.
- `meta compile spec.meta --emit scaffold-py|scaffold-ts|scaffold-go|scaffold-rust`: generate typed `meta-machine/v1` and `meta-decision/v1` conformance adapter scaffolds.
- `meta init --skills`: install standard AI Coding Assistant Agent Skills (`meta-spec`, `meta-verify`, `meta-debug`, `meta-bind`, `meta-arch`, `meta-index`) into `.claude/skills/`.

A behaviour may *stutter*: nothing obliges the system to take an action, so a property that needs progress fails until you say which actions must eventually happen. That is what fairness is for, and it is the same model as TLA+:

| Prefix | Meaning |
|---|---|
| (none) | The scheduler may ignore the action forever. |
| `fair action` | **Weak fairness**: if the action stays enabled, it eventually happens. |
| `strong fair action` | **Strong fairness**: if the action is enabled again and again (even with gaps), it eventually happens. |
| `fault action` | The action may happen, but only finitely often: crashes, dropped messages, timeouts. A behaviour cannot fail forever. |

A violated liveness property is reported as a *lasso*: a trace from `init`, then either a loop that repeats forever or a state the behaviour never leaves. The help line says which action could have broken the loop and why the scheduler did not have to take it:

```text
error[E0540]: liveness property `HeldUnitsComeBack` of machine `Shop` fails: in this behaviour the trigger holds but the response never follows
   = note: counterexample (an infinite behaviour: 2 step(s), then nothing happens forever):
             state 0 (init):    { held: 0, sold: 0, stock: 1 }
             step  1:           checkout().reserve
             state 1:           { held: 1, sold: 0, stock: 0 } ‖ checkout() at charge
             step  2:           checkout() crashes before `charge`
             state 2 (trigger): { held: 1, sold: 0, stock: 0 }
             ...then it stays in state 2 forever: no fair action is enabled there
   = help: `expire` could leave the loop but is not `fair`, so the scheduler may ignore it forever; write `fair action` if the system must eventually take it
```

Liveness is checked on the explored state graph: fair strongly connected components are found with the Emerson–Lei algorithm, and `fault` actions and crashes are never part of a loop. When the search is bounded, only fully explored states take part, so a reported lasso is always a real behaviour; the verdict then says `checked (bounded: …)` instead of `proved`.

### Concurrency: multi-step actions

An action with one `step` is atomic. An action with several steps is not: each step is a separate transition, so other actions, and other running copies of the same action, interleave between them. This is how check-then-act races, lost updates and deadlocks are found.

```meta
machine Counter {
  state {
    count: Int where self in 0..=3,
    done: Int where self in 0..=3,
  }
  init { count: 0, done: 0 }

  invariant NoLostUpdate {
    running(increment) == 0 implies count == done
  }

  action increment() {
    var tmp: Int = 0
    require done < 2
    step read { tmp = count }
    step write {
      count = tmp + 1
      done = done + 1
    }
  }

  verify { threads 2 }
}
```

```text
error[E0534]: invariant `NoLostUpdate` violated in machine `Counter` after 4 step(s)
   = note: counterexample trace (shortest path, 4 transition(s)):
             state 0 (init):   { count: 0, done: 0 }
             step  1:          increment().read
             state 1:          { count: 0, done: 0 } ‖ increment() at write [tmp: 0]
             step  2:          increment().read
             state 2:          { count: 0, done: 0 } ‖ 2× increment() at write [tmp: 0]
             step  3:          increment().write
             state 3:          { count: 1, done: 1 } ‖ increment() at write [tmp: 0]
             step  4:          increment().write
             state 4 (broken): { count: 1, done: 2 }
```

- **Starting.** The action starts when its `require` holds and fewer than `threads` actions are running. Its first step runs immediately.
- **Steps.** Each step is an atomic, simultaneous assignment to state fields and `var` locals. Labels (`step read`) name the steps in traces and in `at(...)`.
- **`await p`.** The step can run only when `p` holds; until then the thread waits. That is how locks and condition variables are modelled: `await not locked` then `locked = true`.
- **Crashes.** With `verify { crashes true }`, a running thread may stop between any two of its steps, leaving the state as its completed steps left it. A crash is a fault: liveness properties assume crashes stop eventually.
- **Thread queries.** `running(a)` counts running threads of action `a`; `at(a.label)` counts those about to run step `label`. Use them where an invariant holds only between operations, or to state mutual exclusion: `at(transfer.move) <= 1`.
- **Deadlock.** If threads are running but none can take a step and no action can start, `meta verify` reports E0535 and names every blocked step and its `await`.
- **Invariants** are checked in every state, including the states between the steps of a running action. `ensure` is not allowed on a multi-step action; use a `transition` rule or an invariant with `running(...)`.

Running threads are part of the state, and identical threads are interchangeable, so two copies of the same action at the same step with the same locals count as one state.

`bind` tests a multi-step action in its **sequential view**: the implementation receives one call per action, and the model runs all of the action's steps back to back to predict the result. Interleavings are verified in the model, where every one of them can be enumerated.

## Conformance: `bind`

A verified model is a precise oracle. `bind` turns it into a conformance test of a real implementation, in any language, run by `meta check`.

```meta
decision fee(plan: Plan, amount: Cents) -> Cents {
  ...
  bind json "python3 escrow.py fee" timeout 10s
}

machine Escrow {
  ...
  bind json "python3 escrow.py machine" {
    traces 20     // seeded random walks (default 16)
    steps 8       // steps per walk (default 6)
    seed 7        // default 2026
  }
}
```

`bind` accepts the same options as `run` (`in`, `timeout`, `env`, `stdin`).

### Decision tables

`meta verify` synthesizes test vectors from the proof: every partition point of every row, which puts vectors on both sides of every boundary (up to 16 per row). `meta check` runs them in parallel.

- `bind json "cmd"`: each vector is sent on stdin as
  `{"protocol": "meta-decision/v1", "decision": "fee", "args": {"plan": "Free", "amount": 999}}`.
  The command prints the result as JSON (`0`, `"Approved"`, `{"field": ...}`), or `{"result": ...}`.
- `bind cli "cmd {plan} {amount}"`: arguments are substituted (shell-quoted) and stdout is compared with the expected value, as JSON or as a bare word (`Approved`, `true`, `50`).

A mismatch names the row: `` `fee` row 1: (plan: Free, amount: 999) expected `0`, got `50` ``.

### State machines

`meta verify` synthesizes traces that cover every action, every explored transition (each with every disabled action probed for rejection at both ends), and seeded random walks. Each trace is one request on stdin (or substituted for `{trace}` with `bind cli`):

```json
{"protocol": "meta-machine/v1", "machine": "Escrow",
 "steps": [{"action": "deposit", "args": {"amount": 100}}, {"action": "release", "args": {}}]}
```

The implementation replays the steps against a fresh instance and answers:

```json
{"init": {"status": "Open", "held": 0},
 "steps": [{"ok": true, "state": {"status": "Funded", "held": 100}},
           {"ok": false, "error": "funds are not releasable", "state": {"status": "Funded", "held": 100}}]}
```

`init` is optional. For each step `meta check` re-evaluates the model:

- `require` true: the implementation must accept (`ok: true`) and return exactly the state `step` predicts, satisfying every field type, `ensure` and invariant.
- `require` false: it must reject (`ok: false`) and leave the state unchanged.

When a trace fails, `meta check` shrinks it before reporting: it cuts the trace at the failing step, deletes steps that are not needed to reproduce the failure, and moves integer arguments toward the smallest values their types allow. Every candidate is replayed against the implementation and judged by the model again, so the reported trace is a real, minimal failure:

```text
step 3: the implementation accepted `release()` although `require status == Funded` is false in { held: 100, status: Disputed }
  │ 0. init -> { held: 0, status: Open }
  │ 1. deposit(amount: 100) -> ok { held: 100, status: Funded }
  │ 2. dispute() -> ok { held: 100, status: Disputed }
  │ 3. release() -> accepted, but `require status == Funded` is false here; expected a rejection
```

### Recorded concurrent runs: `meta linearize`

`bind` replays one call at a time. `meta linearize <spec> <history.jsonl>` judges a run in which calls overlapped: it passes when the calls could have run one at a time, each taking effect somewhere between its start and its end, on the `machine` as specified. All steps of a multi-step action count as one.

The history has one JSON object per line (`-` reads stdin):

```json
{"process": "c1", "action": "withdraw", "args": {"amount": 60}, "start": 10, "end": 25, "ok": true}
{"process": "c2", "start": 12, "end": 14, "ok": true, "state": {"balance": 40}}
{"process": "c3", "action": "withdraw", "args": {"amount": 60}, "start": 11, "ok": null}
```

| Key | Meaning |
|---|---|
| `process` | Who called: one per thread or connection. Its calls may not overlap. |
| `action`, `args` | An action of the machine and its arguments. Without `action` the line is an atomic read of `state`. |
| `start`, `end` | Non-negative integers from one clock, for example `time.monotonic_ns()`. Equal times count as overlapping. |
| `ok` | `true`: accepted. `false`: refused, so the guard must be false and the state unchanged. `null`: unknown (timeout, crash); the call may take effect at any time after `start`, or never. Its process must not call again: give the client a new `process`. |
| `state` | Optional: any state fields the caller saw right after its call took effect. |

Exit codes: `0` linearizable (one valid order is printed), `1` not linearizable, `2` malformed history, a spec that does not verify, or no answer within `--max-configs`. A failure names the first call that no order explains and draws the calls up to its return. Unknown keys, a missing `ok` and overlapping calls of one process are errors, so a logging mistake is never read as a pass. An action that only has an `ensure` cannot be used here, because it does not say which state follows.

A linearizable history shows that this run was fine, not that every run is. Long histories with few concurrent calls are cheap; the cost grows with the number of overlapping calls.

## Proof policy

Add `proof exhaustive` once inside `spec` to make proof coverage a compile-time condition across all requirements and included laws. It works at every tier. The default permits a clearly marked bounded or sampled result.

- A top-level universal law must cover its entire domain. An empty product or a top-level implication whose premise never holds under that quantifier also fails this policy.
- Each decision must be fully enumerated or have exact partition coverage. Each machine must finish its search with complete action inputs within the configured concurrency and failure model.
- A policy failure is E0509, exit 2, before any commands run. JSON certificates include `proof.requires_exhaustive`, per-model `exhaustive`, and per-law `vacuous`. This policy covers the formal model. Implementation tests still exercise the generated vectors and traces, and JSON contracts cover the supplied data.

Quantifier bindings are evaluated left to right. For example, `forall x in 0..=3, y in 1..=x: y <= x` checks six pairs. An empty inner range skips that prefix. Integer ranges of up to 4,096 values are enumerated in quantifiers. Larger ranges in a top-level universal law use boundary samples. Nested quantifiers need an enumerable domain to supply a Boolean. Evaluation stops with an error after 100,000 nested binding visits per evaluation context.

The compiler rejects a search exceeding its budget (E0508). A law allows 50,000 tuples, 100,000 domain expansions and 64 bindings. A decision allows 100,000 combinations and 64 columns. A `choose` step allows 4,096 choice combinations. Reaching the final allowed tuple is valid. Attempting another cannot produce a passing certificate.

## What `meta verify` proves

`meta verify` is a model checker and a decision-table prover, not a theorem prover. It is exact where the domains are finite or the structure allows it, and says so in its output. `meta verify --format json` adds an `evidence` object (its own `version`) beside the unchanged `proof`: the CLI version, the digest of the spec and every file it includes as read for this run, the overrides in effect, and one entry per declared condition with an id (`[REQ/][machine/]kind/name`), a `status` (`proved`, `checked_within_bounds`, `holds_on_sample`, `vacuous`, `reached`, `not_found_within_bounds`, `passed`, `generated_not_run`), the `method` (`bfs`, `enumeration`, `partition`, `sample`, `passage_solve`, `cost_distribution`, `scenario_replay`, `synthesis`), search limits and the reasons a result is bounded, and for machine conditions the assumptions it rests on: threads, crashes, symmetry reduction and, for each temporal property, the fairness actually in effect after `assume` overrides. Warnings carry their code, target id, path and position. The agent format (and so the MCP `meta_verify` tool) lists every result that is not definitive and every warning. Conformance traces and vectors are generated by `verify` but run by `meta check`, so they are reported as `generated_not_run`.

| Construct | Result | Exact when |
|---|---|---|
| Refinement inhabitation | proved | always (a witness is found) or reported |
| Decision table | exact or sampled | every input was enumerated or the compiler established constant patterns and outputs on each partition |
| Law | `proved exhaustively` or `holds on N boundary-partitioned instances` | every quantified domain was enumerated |
| Machine properties: invariants, `transition` rules, deadlocks, races | `proved over the full state space` or `checked (bounded: …)` | the search finished below `depth`/`max_states` with every action input enumerated |
| Liveness `property`s under fairness | the same | the same; a reported lasso is always a real behaviour, even when the search is bounded |

For unbounded proofs, `meta compile --emit smt2` restates laws, decision tables and inductive invariant preservation for every action as SMT-LIB 2 for z3 or cvc5, and `--emit tla` produces a TLA+ module (`TypeOK`, `Init`, `Next`, `Spec` with `WF_vars`/`SF_vars` for fair actions, one operator per invariant and property, `transition` rules as `[][...]_vars`, and every law as an `ASSUME`) for TLC or Apalache. Liveness properties of a machine with `fault` actions are stated for the behaviours in which faults stop (`FaultsStop => ...`). Both exporters are checked against the real tools: TLC explores the same 7 states for `examples/escrow` that `meta verify` does, agrees with its liveness verdicts on 144 combinations of fairness, faults and temporal operators (`scripts/tlc-crosscheck.py`), and z3 proves every obligation `unsat`. Machines with multi-step actions are not exported.

**What an export covers.** Every condition the target format is meant to carry is either translated or skipped with a reason; nothing is approximated. A TLA+ machine is all or nothing: every action is a disjunct of `Next`, so one untranslatable action (a `choose` or `await` in a step, `var` locals, multi-step threads) or `terminal` leaves the whole machine out, and the `\* TLC:` comment lists only the invariants and properties actually emitted. SMT-LIB obligations are per law and per action; function and decision definitions are counted apart from obligations, and division by a value that may be zero is never encoded. `--coverage-out FILE` writes the list (`emitted`, `skipped` with the reason, or `out_of_scope` for conditions the format does not carry, such as Markov `expect`s and scenarios; for SMT, temporal properties too) as JSON, and stderr gets a one-line summary whenever something was skipped. `--require-complete` exits 2 unless every required condition was translated, and a spec with no condition the format expresses never counts as complete. `scripts/smt-check.py` runs an export through z3 and fails on a non-zero exit, a solver error, an answer count that differs from the emitted obligations (empty output included) or any answer other than `unsat`.

`meta compile --emit dot` draws the explored state graph of every machine (up to 400 states) for Graphviz, with crashes as dashed red edges. Constructs the exporters do not cover are left out with a comment, never approximated.

### What the claims do not cover: `meta mutate`

`meta verify` proves the claims you wrote. `meta mutate <spec>` asks whether you wrote enough of them. It makes one small change at a time to the behaviour and verifies each result:

| Changed | How |
|---|---|
| Guards, `await`s and conditions | drop, negate, shift a comparison, swap an enum value, drop one part of an `and`/`or` |
| `init` and steps | drop an assignment, change a constant, an operator or an enum value, reorder steps |
| `decision` rows and `fn` bodies | change constants, operators and enum values |
| `fair` / `strong fair` | weaken by one level |

Claims (`invariant`, `transition`, `property`, `reachable`, `ensure`, `law`, `scenario`, `expect`) are never changed. Each mutant ends as one of:

| Result | Meaning |
|---|---|
| caught | `meta verify` rejects it. |
| `SURVIVED` | It behaves differently and still verifies. The shortest run that shows the difference is printed. |
| equivalent | Its complete state graph, or its value on the whole domain, is the same. Not counted. |
| `UNDECIDED` | The search was bounded, so it is neither. Counts against the score. |
| `UNNEEDED` | A fairness assumption no property relies on. Not counted. |

A claim that catches none of the bugs, even when it is the only claim, is listed as `idle`. That can mean it is redundant, or that another check such as a type refinement always stops the mutants first.

The command exits `0` when the score reaches `--min-score` (default 100), `1` when it does not or when there was nothing to test, and `2` when the spec itself does not verify. `--target` limits it to one model, `--max-mutants` checks an evenly spread sample, `--format json` prints `meta-mutation/v1`. Constants that are business data, such as the exact fee in a table, survive unless a `law` pins them; use `--min-score` instead of repeating the table.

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
- Laws, decision tables and machines may live inside a requirement. Their proofs are reported under it, and so are their `bind` conformance results.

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

### `files … must contain … at most N times`

```meta
files "src/**/*.ts" except "**/*.test.ts" must contain /as any/ at most 41 times
```

A ratchet for debt you cannot remove today. Matches are counted over **all** selected files together, so a use may move between files, but the total may not grow. Above the limit, every match is listed. Below it the check passes and tells you the number to lower the limit to. `N` must be positive; to allow none, write `must not contain`.

The limit lives in the spec, which is protected, so an agent cannot raise it to make room for its own change. `meta diff` reports a raised limit as breaking and a lowered one as non-breaking, here and for the size limits below.

### `files … must have at most N lines` / `bytes`

```meta
files "src/**/*.rs" must have at most 600 lines
files "AGENTS.md", "CLAUDE.md" must have at most 8000 bytes
```

Each file is measured on its own.

### `files … must have live links`

```meta
files "**/*.md" must have live links
```

Every relative link in the selected files must lead somewhere:

- `[text](path)`, `![alt](path)`, `[ref]: path`, and `href`/`src` of `<a>`, `<img>`, `<source>` and `<video>`. Links in fenced code, code spans and HTML comments are ignored.
- The file or directory must exist, spelled with the same upper and lower case (a wrong case works on macOS and breaks on Linux). A path starting with `/` counts from the repository root.
- `#heading` must be a heading of the target Markdown file, using GitHub's anchor rules, or an explicit `id`/`name`. `#L10` and `#L10-L20` must be lines the file has.
- Web links, and links that leave the repository such as `../../issues`, are not checked: the result must not depend on somebody's server.

### `files … must not import`

```meta
files "src/domain/**" must not import "src/infra/**", "axios", "crate::adapters"
```

Imports are extracted per language:

| Language | Extensions | Recognized forms |
|---|---|---|
| JavaScript / TypeScript | `js jsx ts tsx mjs cjs mts cts vue svelte astro` | `import … from "x"`, `import "x"`, `export … from "x"`, `require("x")`, `import("x")`, and `` import(`x`) `` without interpolation |
| Python | `py pyi` | `import a.b`, `from a.b import c`, relative `from ..x import y`, `from pkg import submodule`, `importlib.import_module("a.b")`, `__import__("a")` |
| Rust | `rs` | `use a::b::…`, `pub use`, `extern crate`, and paths written in place: `crate::a::f()`, `super::a::f()`, `self::a::f()` |
| Go | `go` | single imports and `import ( … )` blocks |
| Java / Kotlin / Scala | `java kt kts scala` | `import a.b.C`, `import static …` |

Relative JavaScript imports are resolved against the importing file, so `../infra/db` from `src/domain/order.ts` becomes `src/infra/db` (with and without extension). Python modules become `a/b`, Rust paths `crate/infra/db`, Java packages `com/acme/x`. A target matches a module if the glob matches it **or anything beneath it**: `"src/infra"` forbids `src/infra/db`, and `"crate::infra"` forbids `crate::infra::db`.

Before matching, imports are resolved against the workspace:

- **Rust:** `super` and `self` become the module they name, and `crate` is the `src` directory of the crate the file belongs to. Names brought in without `crate`, `self` or `super` (`mod a; a::f()`, or a package's own library name) are not followed.
- **TypeScript:** `paths` and `baseUrl` of the nearest `tsconfig.json` or `jsconfig.json` apply, including relative `extends` and `references` to config files. A base config from an npm package is not read.
- **Python:** `from pkg import name` counts as `pkg.name` when that is a module. Absolute imports are found from the repository root, `src`, or a parent directory of the importing file that is not a package.

An import whose target cannot be determined is **unresolved**: a computed name such as `import(name)` or `import_module(name)`, an alias whose target does not exist (generated code, for example), or an `@/`, `~` or `#` import that no configuration explains. Checks of layers, cycles, `forbids`, `internal` and `must not import` list unresolved imports and report a warning instead of a pass. `meta check --strict` turns that warning into a failure.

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

### Architecture and structured files: `layers`, `acyclic imports`, `json`

Beyond `must not import`, three checks cover whole-architecture rules and structured files:

```meta
layers ["src/domain/**", "src/app/**", "src/infra/**"]   // each layer may import only the ones before it
files "src/**/*.ts" must have acyclic imports            // reports the shortest import cycle

json "package.json" {
  ".scripts.test" exists
  ".private" == true
  "/engines/node" contains ">=20"
  ".version" matches /^\d+\.\d+\.\d+$/
}
```

`layers` lists layers from the bottom up; an import from a layer into any later layer is a violation, reported at the importing line. Cycles are found with Tarjan's strongly connected components and reported as the shortest cycle.

### Typed JSON contracts

The [release example](../examples/release/gate.meta) applies a decision to each record and checks coverage across the whole list.

```meta
json "report.json" at "/deployments" each d: Deployment {
  ensure d.testsPassed
  ensure d.approvals >= required(d.stage, d.hotfix)
}

json "report.json" at "/deployments" as rows: List<Deployment> {
  ensure forall s in Stage: exists d in rows: d.stage == s
}
```

- Omit `at` to select the document root. Otherwise use a JSON Pointer, with `~0` for a literal tilde and `~1` for a slash in a key. A missing target fails.
- `as` checks one value. `each` requires a non-empty array and evaluates every element in order. Use `as rows: List<T>` when an empty list is meaningful. An empty body checks just the declared type.
- Every declared record field must exist. Extra fields are ignored. Enums use variant strings, `Int` requires a signed 64-bit integer, and `Option<T>` accepts JSON null or a valid T. Lists and sets use arrays. Maps take objects or arrays of key/value pairs. Duplicate object keys fail, even in nested data.
- Every `ensure` must type-check as `Bool`. Expressions may call declared functions and decisions. `meta verify` checks the specification without reading the report. `meta check` loads each path once during the static phase, before `run` commands. Generate the report before invoking the gate.
- For a failed condition, the finding gives the spec line and the data location, such as `report.json#/deployments/1`. A decoding failure identifies the offending field. Standard `hint`, `advisory` and `per` modifiers apply.

### Cognition Index: `must be indexed`

```meta
files "src/**/*.rs" except "src/generated/**" must be indexed
files "web/**/*.ts" must be indexed in "web/meta.index"
```

Every selected text file must have a fresh, valid entry in the Cognition Index (default `meta.index` at the gate root). An entry is one line per file:

```text
== src/engine/ ==
mod.rs [AQ9L] @a7e7debd9cd5 F: <function> | R: <paths> | A: <identifiers> | S: <constraints or ->
```

The check fails on **stale** entries (the source's SHA-256 changed since the entry was written), **missing** entries, **invalid** entries (a tag outside the dictionary in the index header, an `R` path that does not exist, an `A` identifier the file neither declares nor uses in code, an `S` longer than the budget for its importance) and **orphan** entries (the file was deleted). The index file itself is never in scope. A vacuous selection warns, except at tier `critical` where it fails. Entries are written with `meta index set` / `meta index apply` or the MCP tool `meta_index_update`; see `meta doc index`.

JSON selectors are JSON Pointers (`/a/0/b`) or dot paths (`.a.b[0]`). Operators: `exists`, `absent`, `== v`, `!= v`, `< n`, `<= n`, `> n`, `>= n`, `contains "s"`, `matches /re/`, `has_key "k"`, `not has_key "k"`.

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

1. **Compile.** Parse, expand `include`s, resolve names, type-check every expression, validate every regex, glob, template, generator and tier policy.
2. **Verify.** Prove refinements inhabited, laws, decision tables and state machines, and synthesize conformance vectors and traces. Any error in steps 1–2 stops here with exit code 2 and a counterexample. `meta verify` stops after this step.
3. **Ruler.** Check protected files against the diff base and `meta.lock`.
4. **Static checks** in parallel.
5. **Command checks** (`run`, `cases`, `forall`, `bind`) in spec order; vectors and traces inside one `bind` run in parallel. They are skipped if the ruler failed, or after the first failure with `--fail-fast`.
6. **Report**, always in spec order: `human`, `agent`, `json`, `github` or `sarif`.

Exit codes: `0` the gate passed (warnings allowed), `1` the gate failed, `2` spec or usage error. The repository's own `gate.meta` holds the `meta` binary to exactly this contract with a decision table and `bind cli`.

## Grammar

```ebnf
file        = { top_item } ;
top_item    = "include" STRING | let | type | fn | law | spec ;
spec        = "spec" ( IDENT | STRING ) "{" { spec_item } "}" ;
spec_item   = "tier" IDENT | "proof" "exhaustive" | "base" STRING | "protect" values
            | let | type | fn | law | decision | machine | req | check ;
let         = "let" IDENT "=" value ;
value       = STRING | REGEX | IDENT | "[" [ value { "," value } [ "," ] ] "]" ;
values      = value { "," value } ;
req         = "req" [ IDENT ] [ STRING ] "{" { req_item } "}" ;
req_item    = "doc" STRING | "trace" values | law | decision | machine | check ;

(* formal models *)
type        = "type" IDENT ( "=" [ "|" ] IDENT "|" IDENT { "|" IDENT }      (* enum *)
                           | "=" type_expr                                   (* alias / refinement *)
                           | "{" { IDENT ":" type_expr [ "," ] } "}" ) ;      (* record *)
type_expr   = IDENT [ "<" type_expr { "," type_expr } ">" ] [ "where" [ IDENT ":" ] expr ] ;
fn          = "fn" IDENT params "->" type_expr "=" expr ;
params      = "(" [ IDENT ":" type_expr { "," IDENT ":" type_expr } ] ")" ;
law         = "law" IDENT [ STRING ] "{" [ "doc" STRING ] expr "}" ;
decision    = "decision" IDENT params "->" type_expr "{"
                { "doc" STRING | "policy" ( "disjoint" | "first_match" ) }
                header_row { decision_row } [ bind ] "}" { modifier } ;
header_row  = "|" IDENT { "|" IDENT } "|" [ "->" "|" ] IDENT "|" ;
decision_row= "|" cell_pat { "|" cell_pat } "|" [ "->" "|" ] expr "|" ;
cell_pat    = pat { "," pat } ;
pat         = "_" | INT [ ( ".." | "..=" ) INT ] | ( "<" | "<=" | ">" | ">=" | "!=" ) INT
            | STRING | "true" | "false" | IDENT | "Some" "(" pat ")" | "(" pat { ( "|" | "," ) pat } ")" ;
machine     = "machine" IDENT "{" { machine_item } "}" { modifier } ;
machine_item= "doc" STRING
            | "state" "{" { IDENT ":" type_expr [ "," ] } "}"
            | "init" "{" { IDENT ":" expr [ "," ] } "}"
            | "terminal" "{" expr "}"
            | ( "invariant" | "reachable" | "transition" ) IDENT [ STRING ] "{" expr "}"
            | "property" IDENT [ STRING ] "{" temporal "}"
            | [ "fair" | "strong" "fair" | "fault" ] "action" IDENT params "{" { action_item } "}"
            | "verify" "{" { ( "depth" | "max_states" | "threads" ) INT
                           | ( "deadlocks" | "reachability" | "crashes" ) BOOL } "}"
            | bind ;
temporal    = "always" expr | "eventually" expr | "always" "eventually" expr
            | "eventually" "always" expr | expr "leads_to" expr ;
action_item = "var" IDENT ":" type "=" expr
            | "require" expr
            | "step" [ IDENT ] "{" [ "await" expr ] { IDENT "=" expr } "}"
            | "ensure" expr ;
bind        = "bind" ( "cli" | "json" ) STRING { run_opt } [ "{" { ( "traces" | "steps" | "seed" ) INT } "}" ] ;

expr        = "if" expr "then" expr "else" expr
            | "let" IDENT "=" expr "in" expr
            | ( "forall" | "exists" ) IDENT "in" domain { "," IDENT "in" domain } ":" expr
            | "match" expr "{" { pat "=>" expr [ "," ] } "}"
            | binary ;                                 (* precedence table above *)
binary      = unary { BINOP unary } ;
unary       = ( "-" | "not" | "!" ) unary | postfix ;
postfix     = primary { "." IDENT | "[" expr "]" | "with" "{" fields "}" } ;
primary     = INT | STRING | "true" | "false" | IDENT [ "(" [ expr { "," expr } ] ")" ]
            | IDENT "{" fields "}" | "{" fields "}" | "{" [ expr { "," expr } ] "}"
            | "[" [ expr { "," expr } ] "]" | "(" expr ")" | expr ( ".." | "..=" ) expr ;
fields      = IDENT ":" expr { "," IDENT ":" expr } [ "," ] ;

(* gate checks *)
check       = check_head { modifier } ;
modifier    = "hint" STRING | "advisory" ;
check_head  = "file" value ( "exists" | "absent" )
            | "files" selection "must" files_rule
            | "added" "lines" "in" selection "must" "not" "contain" value
            | "each" STRING "requires" STRING { "," STRING }
            | "layers" ( "[" values "]" | values )
            | "json" value "{" { STRING json_op [ "," ] } "}"
            | "json" value [ "at" STRING ] ( "as" | "each" ) IDENT ":" type_expr "{" { "ensure" expr } "}"
            | run
            | "cases" STRING { run_opt } "{" table "}" { expect }
            | "forall" binding { "," binding } "{" { forall_item } "}" ;
selection   = values [ "except" values ] ;
files_rule  = "contain" value | "not" "contain" value | "not" "import" values
            | "contain" value "at" "most" INT "times"
            | "have" "acyclic" "imports" | "have" "at" "most" INT ( "lines" | "bytes" )
            | "have" "live" "links" | "be" "indexed" [ "in" STRING ] ;
json_op     = "exists" | "absent" | ( "==" | "!=" ) JSON | ( "<" | "<=" | ">" | ">=" ) INT
            | "contains" STRING | "matches" value | [ "not" ] "has_key" STRING ;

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

(* architecture, decisions, locks & waivers *)
adr         = "adr" IDENT STRING "{" { adr_item } "}" ;
adr_item    = "statement" STRING | "rationale" STRING
            | "reject" IDENT STRING | "governs" id_list
            | "status" ( "active" | "challenged" ) ;
component   = "component" IDENT [ STRING ] "{" { comp_item } "}" ;
comp_item   = ( "doc" | "statement" ) STRING | "parent" IDENT | "external"
            | "owns" values | "packages" values | "uses" id_list
            | "forbids" id_list [ "per" id_list ] [ "reason" STRING ]
            | "lock" "symbol" STRING [ "in" value ]
            | "lock" "label" STRING
            | "verified_by" values ;
waive       = "waive" STRING [ "in" value ] "{" "reason" STRING [ ( "expires" | "until" ) STRING ] "}" ;
```

## Architecture, Decisions (`adr`), Components & Locks

### Architectural Decision Records (`adr`)

Record why a boundary or requirement exists and which alternatives were already rejected:

```meta
adr THREADED_IO "Threaded I/O without parallel command execution" {
  statement "Use optional I/O threads only behind main-loop barriers."
  rationale "Keeps command execution lock-free while scaling socket syscalls."
  reject per_thread_event_loops "Cross-thread command handoff requires client-list locks."
  governs event_loop, networking, BARRIER
}
```

Attach ADRs via `governs`, `forbids ... per <ADR>`, `req ID "..." per <ADR>`, or check modifier `per <ADR>`. Failing checks surface the `statement`, `rationale`, and every `reject` entry — and instruct coding agents never to re-propose already-rejected alternatives.

### Components (`component`), Symbol Locks & `@meta-label`

```meta
component event_loop "AE Event Loop" {
  doc "Portable epoll/kqueue/select reactor."
  owns "src/ae*"
  forbids networking per THREADED_IO reason "Reactor stays below networking."
  lock symbol "aeProcessEvents" in "src/ae.c"
  lock label "reactor-dispatch"
  verified_by "tests/reactor.rs"
}
```

- `parent <comp>` inherits ancestor `forbids` and expands subtree ownership automatically.
- `external` + `packages "pkg", ...` models external libraries/crates/headers so `forbids` blocks external imports too.
- `lock symbol "<name>" [in "<file>"]` pins formatter-normalized declarations (Rust, TS/JS, Python, Go, C/C++) in `meta.lock`.
- `lock label "<tag>"` pins comment-stripped code tokens inside `// @meta-label <tag>` or `# @meta-label <tag>` blocks.
- `verified_by` pins bound test files automatically into `protect` and `meta.lock`.
- `waive "<target>" [in "<glob>"] { reason "..."; expires "YYYY-MM-DD" }` temporarily downgrades a failing check to a warning while surfacing unused waivers.

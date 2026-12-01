# ADR 0001: Workspace boundaries, deterministic collections, and the error-handling split

* Status: Accepted
* Date: 2026-12-01

## Context

The verifier is developed largely by coding agents. Over long sessions, agents drift in
predictable ways:

* They blur layer boundaries: importing `sqlparser` AST nodes into the solver, peeking at raw
  SQL strings while encoding constraints, or putting business logic in `main.rs`.
* They reach for `HashMap`/`HashSet`. Their iteration order is randomized per process, so
  generated Z3 constraints, SMT-LIB2 snapshots, and even the counterexamples Z3 returns can
  change between runs. A formal verifier whose output flakes cannot be trusted or reviewed.
* They mix error-handling styles (`anyhow` in one module, `String` errors in another,
  panics in a third), which makes failures impossible to match on exhaustively.

Prompt-level instructions erode; compiler and policy errors do not.

## Decision

We will split the workspace into four crates with a strict dependency DAG:

| Crate      | Internal deps            | Owns                                                        |
| ---------- | ------------------------ | ----------------------------------------------------------- |
| `ir`       | none                     | Pure domain types: schemas, axioms, relational IR, laws     |
| `frontend` | `ir`                     | SQL parsing, TOML loading, lowering into `ir`               |
| `solver`   | `ir`                     | `ir` to Z3 encoding, bounded checking, counterexamples      |
| `cli`      | `ir`, `frontend`, `solver` | Argument parsing and terminal rendering only                |

`frontend` and `solver` never depend on each other: the only contract between parsing and
solving is the `ir` crate, which stays small enough to audit by hand.

We will use `BTreeMap`/`BTreeSet` exclusively. `std::collections::HashMap` and `HashSet` are
banned through `clippy.toml` `disallowed-types`.

We will use `thiserror` enums in every library crate and `miette` only at the `cli`
presentation boundary (and for source-span diagnostics produced by `frontend`). `anyhow` is
banned from the dependency graph.

## Consequences

* Boundaries are enforced mechanically, not by review:
  * Cargo prevents a crate from importing anything it does not declare.
  * `deny.toml` `[bans]` uses `wrappers` so that `z3` may only be a direct dependency of
    `solver`, `sqlparser`/`toml` only of `frontend`, `clap`/`comfy-table` only of `cli`,
    and `frontend`/`solver` only of `cli`. `anyhow` is denied outright.
  * `just policy` fails if the SQL oracle (`rusqlite`/`duckdb`) appears in the `cli` runtime
    dependency graph.
* Every dependency, internal or external, is declared once in `[workspace.dependencies]` (the
  approved menu) and adopted per crate with `dep.workspace = true` only when first used, so
  `cargo machete` keeps every crate free of unused dependencies. The table above lists the
  internal edges a crate *may* add, not edges that must exist today.
* `cargo deny` runs with `--deny warnings`, so stale license exceptions or skips fail the build
  the same way a stale `#[expect]` does. Only `unused-wrapper` is allowed: a wrapper rule for a
  crate that no member has adopted yet is expected while the workspace is growing.
* Lint suppression goes through `#[expect(lint, reason = "...")]` only. `allow_attributes` is
  `forbid` so an `#[allow]` cannot switch the check itself off, and `just policy` greps for
  inner `#![allow]`, which clippy does not inspect.
* `ir` is human-owned (see `CODEOWNERS`); changing a public IR type requires approval.
* Deterministic collections cost a small constant factor over hashing. That is irrelevant at
  the sizes a bounded verifier handles and buys reproducible snapshots and Z3 runs.
* Callers can exhaustively match every library error; `wildcard_enum_match_arm` is denied so
  new IR or error variants surface as compile errors at every use site.

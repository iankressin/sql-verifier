# ADR 0003: DuckDB as the differential SQL oracle

* Status: Accepted (supersedes the SQL oracle section of ADR 0002; Z3 section remains active;
  the `bundled` pin is amended by ADR 0010)
* Date: 2026-12-01

## Context

ADR 0002 chose bundled SQLite (`rusqlite`) as the differential-testing oracle to avoid a cold
C++ build, noting that we should revisit the choice if oracle fidelity to Postgres typing became
the bottleneck. Comparing oracle results directly against `ir` and Z3 exposes two mismatches in
SQLite:

* SQLite has no native `BOOLEAN` type and encodes booleans as `0`/`1` integers, conflating
  predicates with integer values.
* SQLite caps integers at signed 64-bit (`i64`), whereas `ir::CellValue::Int` is `i128` and
  `SUM` over large 64-bit values can exceed `i64::MAX`.

DuckDB provides Postgres-like strict typing (`HUGEINT`, `BOOLEAN`, `VARCHAR`), exact 3-valued
`NULL` semantics, and 128-bit `HUGEINT`/`DECIMAL(38, 0)` sums, matching the IR without lossy
workarounds.

## Decision

We will use DuckDB as the differential SQL oracle. The Z3 section of ADR 0002 remains active
unchanged.

* We will pin `duckdb = { version = "1.20001.0", features = ["bundled"] }` in
  `[workspace.dependencies]` and add it only to `crates/solver`'s `[dev-dependencies]`.
* The oracle harness will emit table DDL without constraints so schema nullability and axioms
  are checked explicitly in Rust rather than delegated to engine-specific constraint behavior.
* We will update `deny.toml` `[bans]` to:
  * allow `duckdb` with `wrappers = ["solver"]`,
  * ban `rusqlite` outright, and
  * allow `comfy-table` with `wrappers = ["cli", "arrow-cast"]` (`arrow-cast` is a transitive
    dev-dependency of `duckdb` via `arrow`).
* We will keep `just oracle-isolation` (invoked by `just policy`) guarding `cli` so `duckdb`,
  `libduckdb-sys`, `rusqlite`, and `libsqlite3-sys` cannot enter `cli`'s runtime or build
  dependency graph.

## Consequences

* Differential tests gain stronger SQL semantic fidelity (`HUGEINT`, `BOOLEAN`, `VARCHAR`,
  exact 3-valued `NULL` handling, and 128-bit `HUGEINT`/`DECIMAL(38, 0)` sums) without
  SQLite-specific coercions or 64-bit overflow traps.
* Cold builds compiling `libduckdb-sys` from C++ source are slower than SQLite's C
  amalgamation. This is mitigated by Cargo target caching in local builds and CI so the C++
  compilation is only paid when `duckdb` or the toolchain changes.
* This decision is enforced mechanically by:
  * `deny.toml` (`cargo deny check`), which restricts `duckdb` to `solver`, bans `rusqlite`, and
    scopes `comfy-table` to `cli` and `arrow-cast`;
  * `just oracle-isolation`, which fails `just policy` if any oracle crate reaches `cli`; and
  * `crates/solver/tests/oracle_self_test.rs`, which exercises the DuckDB oracle's typing,
    3-valued `NULL` semantics, and 128-bit integer and `SUM` behavior.

# ADR 0005: Exact numeric type (`numeric`)

* Status: Proposed
* Date: 2026-12-07

## Context

Money and quantity columns are `numeric(p,s)` in PostgreSQL. sqlws has no exact decimal type, so
the sqlws-schema skill writes them as opaque `text`. On those columns `amount > 0`,
`amount + fee`, `SUM(amount)` and `preserves_sum` all exit 2, and decimal constants such as `1.5`
are rejected everywhere.

The opaque fallback is also wrong for literals. Every distinct string is a distinct value, so
`amount = '1.0'` and `amount = '1.00'` can never hold for the same row, although PostgreSQL
treats them as equal. The skill maps `numeric(p,0)` to `int`, which leaves out `NaN`, a value
PostgreSQL stores in every numeric column.

PostgreSQL 16 behaviour this ADR relies on, checked against `postgres:16`:

* `numeric` values are exact decimals. Equality and ordering compare values: `1.0 = 1.00`.
* A `numeric` also holds `NaN`, `Infinity` and `-Infinity`. `NaN = NaN` is true and `NaN` sorts
  above `Infinity`. `Infinity + -Infinity` is `NaN`, and `NaN` absorbs `+`, `-` and `SUM`.
* `numeric(p,s)` takes a precision from 1 to 1000 and a scale from -1000 to 1000. The scale may
  exceed the precision or be negative: `'0.0012'::numeric(3,5)` is `0.00120` and
  `'12000'::numeric(2,-3)` is `12000`. A value is rounded half away from zero to `s` fractional
  digits and must then be below 10^(p-s) in absolute value. `NaN` is allowed; `Infinity` and
  `-Infinity` are rejected.
* Unconstrained `numeric` holds up to 131072 digits before the decimal point and 16383 after.

## Decision

### Type and values

We will add `SqlType::Numeric`, spelled `numeric`, `numeric(p)` or `numeric(p,s)` in
`schema.toml` and displayed `NUMERIC`. Precision and scale belong to the column, as PostgreSQL's
typmod does: `ColumnDef` gains an optional `NumericTypmod { precision, scale }`, valid only on a
numeric column. Type checks compare `SqlType` alone, so `numeric(10,2)` and `numeric(12,4)`
columns compare, join and reference each other. Foreign keys between `int` and `numeric` remain
rejected (and omitted by the schema skill): PostgreSQL accepts `int` referencing `numeric`, so
leaving that axiom out only widens the set of databases a proof covers.

Values are `ir::Numeric`, one of `-Infinity`, a finite `Decimal`, `Infinity` or `NaN`, ordered in
that sequence as PostgreSQL orders them. `Decimal` is an exact decimal of any size, kept in
canonical form (no leading zeros, no trailing fractional zeros). `crates/ir` owns it without a
big-number dependency, because the operations in scope are parsing, formatting, comparison,
negation and rounding to a scale. Display scale is not modelled: `12.50` and `12.5` are one value.

### Literal syntax and casts

* Numeric constants `1.5`, `.5`, `5.`, `1e3`, `1.5E-3` and `1_000.5` are `numeric`. An integer
  constant outside the `bigint` range is `numeric`, as in PostgreSQL. Underscores in integer
  constants (`1_000`), rejected today, are accepted.
* String input through `'…'::numeric[(p[,s])]`, `CAST('…' AS numeric)` and `NUMERIC '…'`, with
  `DECIMAL` and `DEC` as aliases, follows PostgreSQL 16's `numeric_in`: surrounding whitespace, a
  sign, underscores between digits, an exponent, `0x`/`0o`/`0b` prefixes, `NaN`, and `Infinity`
  or `inf` with an optional sign, case-insensitive. Errors repeat PostgreSQL's messages
  (`invalid input syntax for type numeric`, `value overflows numeric format`,
  `numeric field overflow`) and exit 2.
* An untyped string literal combined with a numeric operand in a comparison or in `+`/`-` is read
  as `numeric`, as in PostgreSQL (`1.5 + '2.5'` is `4.0`).
* A typmod rounds the literal half away from zero, then checks the precision.
* Literal casts: `int` to `numeric` is exact; `numeric` to `smallint`, `int` or `bigint` rounds
  half away from zero and fails on `NaN`, `Infinity` and values out of range, as PostgreSQL does.
  `NULL::numeric[(p[,s])]` is a typed `NULL`. Casts to or from `bool` and the temporal types do
  not exist in PostgreSQL and exit 2.

### Typing

* `numeric` is orderable: `=`, `<>`, `<`, `<=`, `>`, `>=` and `BETWEEN` apply.
* `+`, `-` and unary `-` on `numeric` yield `numeric`. An `int` operand combined with a `numeric`
  operand is promoted to `numeric`, PostgreSQL's implicit cast; the IR typechecker accepts the
  mixed pair and the solver converts the `int` side.
* `SUM(numeric)` is `numeric`, `NULL` over zero non-`NULL` rows. `COUNT` is unchanged.
* `preserves_sum` accepts `int` or `numeric` on either side.
* `unique`, `GROUP BY`, `DISTINCT` and join keys use PostgreSQL's numeric equality, under which
  `NaN = NaN` and `1.0 = 1.00`.

### Solver encoding

A numeric value is a pair (`kind`, `finite`). `kind` is a Z3 `Int` in `0..=3` for `-Infinity`,
finite, `Infinity` and `NaN`; `finite` is a Z3 `Real`, fixed to `0` unless the value is finite.
Equality is equality of both parts. Ordering compares `kind` first and `finite` second, which is
PostgreSQL's order. `+` follows PostgreSQL's table: `NaN` if either side is `NaN` or the sides are
opposite infinities, an infinity if either side is one, otherwise the sum of the finite parts.
`-` adds the negation, which swaps the infinities. `SUM` folds `+` over the non-`NULL` rows.

Input cells:

* `numeric(p,s)`: `finite` is `u * 10^-s` for a Z3 `Int` `u` with `|u| < 10^p` (encoded linearly
  as `finite * 10^s = to_real(u)` when `s >= 0` and `finite = to_real(u) * 10^(-s)` when `s < 0`),
  and `kind` is finite or `NaN`. This is exactly the set of values PostgreSQL stores.
* `numeric`: `finite` is an unconstrained `Real` and `kind` ranges over `0..=3` (with `finite = 0`
  unless `kind` is finite). The reals contain every decimal, so a proof covers every database. A
  model can still give a cell a value with no finite decimal expansion, such as `1/3` when
  equalities force it, or a value exceeding 131072 integer digits. In that case the solver solves
  again with every unconstrained `numeric` input cell restricted to multiples of 10^-16383
  (PostgreSQL's largest scale), and if a value still exceeds PostgreSQL's digit limit, solves once
  more with input and output numeric values bounded below 10^131072, so verdicts stay exact.
  Runtime arithmetic overflow on intermediate expressions is not modelled (matching `int`).

The encoding of `int` columns is unchanged, so a query without numeric operands produces
byte-identical SMT2.

### Output

Counterexample cells are `CellValue::Numeric` and print in canonical form: `12.5`, `-0.001`,
`NaN`, `Infinity`, `-Infinity`. JSON carries the text, `{"Numeric": "12.5"}`, so no precision is
lost. PostgreSQL would print a `numeric(10,2)` value as `12.50`; the value is the same.

### DuckDB oracle

DuckDB's `DECIMAL` has no `NaN` or infinities, allows at most 38 digits, and reads a bare
`NUMERIC` as `DECIMAL(18,3)`, rounding silently. The oracle maps `numeric(p,s)` to
`DECIMAL(38, max(s, 0))` when `s <= 38` and `min(p, 18) - s <= 38`, and unconstrained `numeric` to
`DECIMAL(38, 6)` so `SUM`, `+` and `-` do not overflow 38 digits during replay. Oracle and fuzz runs
go through `verify_in_domain` with an `InputDomain` that keeps numeric cells finite and bounded to
18 digits; `verify` keeps PostgreSQL's full domain. `NaN` and infinity semantics are covered by
solver tests whose expectations were recorded from PostgreSQL 16.

### sqlws-schema skill

The skill writes `numeric(p,s)` as `type = "numeric(p,s)"` and unconstrained `numeric` as
`type = "numeric"`. `numeric(p,0)` becomes `type = "numeric(p,0)"` instead of `int`, so `NaN` is
covered. Domains over `numeric` follow their base type.

### Out of scope

`*`, `/`, `%`, `AVG`, `round`, `trunc`, `abs` and other numeric functions; `real`,
`double precision` and `money`; display scale; casts of columns to other types; numeric ranges
(`numrange`), left for a follow-up.

### Alternatives considered

* Scaled `Int` for every numeric value. It keeps the solver in linear integer arithmetic, but
  unconstrained `numeric` would need an assumed scale limit, a second bound beside the row bound
  that a proof would silently depend on.
* Precision and scale inside `SqlType` (`Numeric(Option<NumericTypmod>)`). Every type comparison
  would then have to ignore the typmod, and a missed site would reject `numeric(10,2) = 1.5`.
* A big-number crate in `crates/ir`. Not needed for the operations in scope; revisit with `*` and
  `/`.

## Consequences

* Laws over money and quantity columns become verifiable, including `preserves_sum` on amounts.
* PostgreSQL's numeric input grammar is reimplemented in `crates/frontend` and pinned by a table
  of inputs whose expected values were recorded from PostgreSQL 16.
* The solver uses `Real` only for queries that touch numeric operands. The existing SMT2
  snapshots stay byte-identical; a new snapshot pins the numeric encoding.
* A model with a non-decimal or oversized value triggers up to two refinement re-solves (scale,
  then scale and magnitude). All passes run under the nextest timeouts like any other test.
* Schemas regenerated by the skill turn `numeric(p,0)` columns from `int` into `numeric(p,0)`.

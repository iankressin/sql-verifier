# ADR 0004: Temporal types (`date`, `timestamp`, `timestamptz`)

* Status: Proposed
* Date: 2026-12-05

## Context

Analytics queries filter on time far more than on anything else, for example:

```sql
SELECT token, open_time, close_time, open, high, low, close
FROM int_binance_token_prices
WHERE token = 'BTC'
  AND open_time <@ tstzrange('2026-11-01+00', '2026-11-08+00')
```

sqlws only knows `int`, `bool` and `text`. Timestamp columns are written as opaque `text`, so
ordering comparisons, typed literals, casts, `BETWEEN` and range containment all exit 2.

## Decision

### Types and value domain

We will add three column types, spelled `date`, `timestamp` and `timestamptz` in `schema.toml`
(`SqlType::{Date, Timestamp, TimestampTz}`; displayed `DATE`, `TIMESTAMP`, `TIMESTAMPTZ`).
Values use PostgreSQL's on-disk representation so every edge case is exact:

| Type | IR value | Unit, epoch | Finite range (inclusive) | `-infinity` / `infinity` |
| :--- | :--- | :--- | :--- | :--- |
| `date` | `ir::Date(i32)` | days since 2000-01-01 | `-2451545` (4714-11-24 BC) ..= `2145031948` (5874897-12-31) | `i32::MIN` / `i32::MAX` |
| `timestamp` | `ir::Timestamp(i64)` | microseconds since 2000-01-01 00:00:00 (wall clock) | `-211813488000000000` (4714-11-24 BC) ..= `9223371331199999999` (294276-12-31 23:59:59.999999) | `i64::MIN` / `i64::MAX` |
| `timestamptz` | `ir::Timestamp(i64)` | microseconds since 2000-01-01 00:00:00 UTC (instant) | same as `timestamp` | `i64::MIN` / `i64::MAX` |

Calendar math is proleptic Gregorian with astronomical years (year 0 = 1 BC), as in PostgreSQL.
Column precision (`timestamp(3)`) is not modelled: columns range over microseconds, which only
widens the set of databases a proof covers.

### Session settings

PostgreSQL interprets some literals through session settings. `schema.toml` gains an optional
table:

```toml
[session]
time_zone = "UTC"   # default "UTC"; also "+05:30" style ISO-8601 offsets (east of UTC positive)
date_order = "MDY"  # default "MDY"; also "DMY", "YMD" (DateStyle field order for 01/02/03)
```

`time_zone` also accepts a bare number of hours east, an IANA zone name such as
`America/Sao_Paulo`, or a POSIX zone spec with PostgreSQL's west-positive sign. Zone names resolve
through the IANA database bundled with `jiff` (`tzdb-bundle-always`, release 2026f; the host's
zoneinfo is never read), so verdicts do not depend on the machine. Unknown names fail when the
schema loads. A wall-clock time skipped or repeated by a transition denotes the later of its two
instants, as PostgreSQL resolves it; past the last transition a zone's rules repeat every 400
years. When PostgreSQL would convert a `date` or `timestamp` column through a named zone, the
frontend lowers the comparison to the exact union of wall-clock intervals whose instant satisfies
it, since that conversion is not monotonic across a spring-forward gap.

### Literal syntax

Every PostgreSQL date/time input form for the three types is accepted (PostgreSQL docs, tables
8.10, 8.11, 8.12, 8.13), with the same results PostgreSQL 16 gives under the configured session:
ISO 8601 (`2026-11-01`, `2026-11-01T10:00:00.5Z`, `20261101`, `20261101T100000`), date with a
zone and no time (`2026-11-01+00`), month names (`November 1, 2026`, `1-Nov-2026`, `2026-Nov-01`),
`DateStyle`-dependent numeric dates (`11/01/2026`), day of year (`2026.305`), Julian dates
(`J2461346`), `AM`/`PM`, weekday names, `BC`/`AD`, `24:00:00`, second `60`, numeric offsets
(`-8`, `-800`, `-08:00`, `+05:30:15`), `Z`/`zulu`/`UTC`/`GMT`, fixed-offset abbreviations from
PostgreSQL's `Default` abbreviation set (`EST`, `PDT`, `CET`, ...), `epoch`, `infinity`,
`-infinity`. Clock-dependent inputs (`now`, `today`, `tomorrow`, `yesterday`) are rejected.

Accepted spellings in SQL:

* typed literals: `DATE '…'`, `TIMESTAMP '…'`, `TIMESTAMP(p) '…'`, `TIMESTAMPTZ '…'`,
  `TIMESTAMP WITH[OUT] TIME ZONE '…'`;
* casts of literals: `'…'::type`, `CAST('…' AS type)`, including casts between temporal types
  and `NULL::type`; a precision `p` rounds like PostgreSQL's `AdjustTimestampForTypmod`;
* a cast of a column to its own type is a no-op; other column casts stay unsupported.

### Typing and coercion

* `=`, `<>`, `<`, `<=`, `>`, `>=` require both operands to have the same type; ordering is now
  allowed for `int`, `date`, `timestamp`, `timestamptz` (still rejected for `text`, `bool`).
* An untyped string literal compared with a temporal operand takes that operand's type, as
  PostgreSQL resolves `unknown` literals.
* A temporal literal compared with a column of another temporal type follows PostgreSQL's
  implicit casts (`date` → `timestamp` → `timestamptz`, through the session zone). The frontend
  folds the conversion into the literal, or rewrites the comparison exactly when PostgreSQL would
  convert the column (for example `date_col < TIMESTAMP '2026-11-01 12:00'` becomes
  `date_col <= DATE '2026-11-01'`).
* Two columns of different temporal types remain a type error.
* `NULL::type` and `CAST(NULL AS type)` lower to a typed NULL (`ir::Literal::TypedNull`) for every
  modelled type, so a projected `NULL::date` column is `date` and a typed NULL drives the same
  literal coercion a column of its type would. Casts of a typed NULL follow PostgreSQL's explicit
  cast rules.

### Ranges and `BETWEEN`

`x [NOT] BETWEEN a AND b` lowers to `x >= a AND x <= b` (negated: `NOT (...)`).

`elem <@ range` and `range @> elem` are accepted when `range` is a constant: a constructor
`daterange`/`tsrange`/`tstzrange(lo, hi [, '[)' | '[]' | '(]' | '()'])` or a range literal
(`'[2026-11-01,2026-11-08)'::tstzrange`, `'empty'::daterange`). They lower to comparisons:

```text
open_time <@ tstzrange('2026-11-01+00', '2026-11-08+00')
  →  (open_time >= TIMESTAMPTZ '2026-11-01 00:00:00+00') AND (open_time < TIMESTAMPTZ '2026-11-08 00:00:00+00')
```

A `NULL` or omitted bound is unbounded on that side. Both bounds unbounded lowers to
`elem >= '-infinity'` (TRUE for every non-NULL element, NULL for NULL). An empty range lowers to
`elem < '-infinity'` (FALSE for every non-NULL element, NULL for NULL). A lower bound
greater than the upper bound is a frontend error, as PostgreSQL raises one. Bounds that are column
references are rejected: PostgreSQL would raise a runtime error the verifier cannot model.

### Solver encoding and output

Temporal values are Z3 `Int`s (`SymVal::{Date, Timestamp, TimestampTz}`). Each input cell is
constrained to its finite range or one of its two infinities, so counterexamples are always
values PostgreSQL can store. Counterexample cells are `CellValue::{Date, Timestamp, TimestampTz}`
and render in PostgreSQL ISO output style, `timestamptz` in UTC: `2026-11-01`,
`2026-11-01 00:00:00`, `2026-11-01 00:00:00.5+00`, `0001-01-01 BC`, `infinity`.

The DuckDB oracle maps the types to `DATE`, `TIMESTAMP`, `TIMESTAMPTZ`, converting from the
2000-01-01 epoch to DuckDB's 1970-01-01 epoch.
DuckDB's largest finite timestamp (294247-01-10 04:00:54.775806) is below PostgreSQL's, so oracle
and fuzz runs verify through `sqlws_solver::verify_in_domain` with the finite timestamp range
narrowed to DuckDB's; `verify` keeps PostgreSQL's full domain, so proofs are unaffected.

### Out of scope

Intervals and date arithmetic, `now()`/`CURRENT_*`, casts of columns to other types,
`date_trunc`/`extract`, `time`/`timetz`, range-typed columns and range-to-range operators, and
POSIX zone specs with explicit transition rules.

## Consequences

* Laws over timestamp filters become provable; the user query above verifies once the table name
  is unqualified.
* PostgreSQL's date/time input grammar is reimplemented in `crates/frontend` and pinned by a
  table of inputs whose expected values were taken from PostgreSQL 16.
* Session-dependent literals are resolved statically against `[session]`, so a proof is valid for
  that session configuration only; the default is UTC with `MDY`.
* `crates/ir` owns the value types, calendar conversion and output formatting; the solver only
  sees integers with range constraints.

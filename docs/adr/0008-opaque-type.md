# ADR 0008: Opaque column type (`opaque`)

* Status: Proposed
* Date: 2026-12-07

## Context

`sqlws` models `int`, `bool`, `text`, `date`, `timestamp`, `timestamptz` and `numeric`. Every
other PostgreSQL type (`uuid`, `jsonb`, `inet`, `interval`, `time`, `char(n)`, `citext`, arrays,
user enums, ...) has been mapped by the `sqlws-schema` skill to `type = "text"` with a trailing
comment.

Mapping unmodelled types to `text` is sound for column-to-column equality, `IS NULL`, `GROUP BY`,
`DISTINCT`, `COUNT`, `unique` and foreign keys, because the solver only tests identity on `text`.
It is **unsound** for string literals. `crates/solver/src/text_domain.rs` assigns every distinct
string literal a distinct integer ID, assuming text equality is exact spelling equality. Many
PostgreSQL types canonicalize distinct spellings to the same value:

* `uuid`: `'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'` = `'A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11'`
* `jsonb`: key order and whitespace
* `inet`: `'10.0.0.1'` = `'10.0.0.1/32'`
* `char(n)`: trailing spaces
* `citext`: letter case
* `interval`: `'1 day'` = `'24 hours'`

With a `uuid` column declared as `text`, the query:

```sql
-- @law not_null(v)
SELECT v FROM t
WHERE id = 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'
  AND id = 'A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11'
```

falsely reports `PASS`, because Z3 concludes the two literals can never be equal, while PostgreSQL
returns the row with `v = NULL`.

## Decision

### Type and values

We will add `SqlType::Opaque`, spelled `opaque` in `schema.toml` and displayed `OPAQUE`.

* `Opaque` is non-orderable (`is_orderable() == false`).
* There is no non-null `Literal` variant for `Opaque` (`Literal::TypedNull(SqlType::Opaque)`
  exists only via `TypedNull`).
* `CellValue::Opaque(String)` holds synthetic opaque tokens (`"v0"`, `"v1"`, ...) rendered without
  string quotes in text tables and tagged `{"Opaque": "v0"}` in JSON.
* `Opaque` is accepted in `=`, `<>`, `IS [NOT] NULL`, `GROUP BY`, `DISTINCT`, `COUNT`, `unique`,
  `not_null` and same-type `ForeignKey` axioms.
* `Opaque` is rejected in ordering comparisons (`<`, `<=`, `>`, `>=`), arithmetic (`+`, `-`, unary
  `-`), `SUM`, `preserves_sum`, boolean predicates, numeric typmods, and comparisons against any
  other `SqlType` (including `Text`).

### Frontend

* `schema.toml` accepts `type = "opaque"`.
* Comparing an `Opaque` operand with an untyped string literal (`=` / `<>`, or `BETWEEN`) is
  rejected with exit code `2` and a diagnostic explaining that literal equivalence depends on the
  unmodelled PostgreSQL type.
* `opaque` is not a PostgreSQL SQL cast type; casts from an `Opaque` column or `TypedNull` to
  other types are rejected (no-op cast does not apply because SQL cannot name `opaque`).

### Solver and oracle

* The solver encodes `SqlType::Opaque` as an unconstrained Z3 `Int` ID (`SymVal::Opaque(SymInt)`),
  identical to `Text` without a `TextDomain`. Model extraction assigns fresh deterministic labels
  `"v0"`, `"v1"`, ...
* The DuckDB oracle maps `Opaque` columns to `VARCHAR`, decoding outputs back to
  `CellValue::Opaque` using the expected output schema type.

### `sqlws-schema` skill

* `introspect.sql` emits `type = "opaque"` (keeping the `# <pg type>` comment) for every
  unmodelled PostgreSQL type — and for `text`/`varchar` columns using a nondeterministic collation
  (`pg_collation.collisdeterministic = false`) — instead of `type = "text"`. Deterministic `text`
  and `varchar` columns remain `type = "text"`.
* Foreign keys between two `opaque` columns of different PostgreSQL base types or collations (for
  example `cidr` referencing `inet`) are prevented by checking PostgreSQL base type and collation
  equality in `introspect.sql` so unrelated opaque columns cannot accidentally form a key.

## Consequences

* The literal-canonicalization soundness bug is closed across all unmodelled PostgreSQL types
  without implementing parsers for each one: queries that compare an opaque column against a
  string literal exit `2` instead of producing an unsound proof.
* Column-to-column equality, joins, `unique`, `GROUP BY`, `DISTINCT` and `COUNT` over `uuid`,
  `jsonb`, arrays, enums, etc. continue to verify identically.
* Queries that previously filtered a `uuid` or `enum` column against a string literal under an
  introspected `schema.toml` now exit `2` until first-class support for that type is added.

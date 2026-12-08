# ADR 0006: Multi-part table names (`schema.table`)

* Status: Proposed
* Date: 2026-12-07

## Context

Production PostgreSQL queries routinely qualify tables with their schema name, including the
analytics query that motivated ADR 0004:

```sql
SELECT token, open_time, close_time, open, high, low, close
FROM analytics.int_binance_token_prices
WHERE token = 'BTC'
  AND open_time <@ tstzrange('2026-11-01+00', '2026-11-08+00')
```

sqlws represents every table name as a single unqualified string (`TableName(String)`). As a
result:

* `FROM schema.table`, `schema.table.column`, `schema.table.*` and
  `-- @law preserves_sum(schema.table.col -> out)` all exit 2.
* Two tables that share a bare name in different schemas (such as `public.orders` and
  `billing.orders`) cannot coexist in `schema.toml`.
* The `sqlws-schema` skill either drops shadowed tables when multiple schemas are introspected
  (breaking cross-schema foreign keys such as `billing.invoices.order_id -> public.orders.order_id`)
  or refuses to run when the same table name is requested from two schemas.

PostgreSQL 16 behaviour this ADR relies on, checked against `postgres:16`:

* Every base table belongs to a schema (`pg_namespace`); tables created without an explicit schema
  go into the first schema on `search_path` (`public` by default).
* An unqualified `FROM t` matches a visible CTE first; otherwise it searches `search_path` in order
  (skipping schemas that do not exist) and takes the first match. An empty `search_path` (`''`) is
  valid and forces every base table reference to be schema-qualified.
* A schema-qualified `FROM s.t` bypasses both CTEs and `search_path`. Even if a CTE named `t` is in
  scope, `FROM s.t` reads the base table in schema `s`.
* An unaliased base table in `FROM` — whether written `FROM s.t` or resolved to `s.t` through
  `search_path` — exposes both `s.t` and bare `t` to column references and wildcards (`s.t.col`,
  `t.col`, `s.t.*`, `t.*`, and mixed qualifiers across `GROUP BY` and `SELECT`).
* An explicit table alias (`FROM s.t AS o`, or even `FROM s.t AS t`) or a CTE exposes only its bare
  alias with no schema: `s.o.col`, `s.t.col`, and `s.t.*` are rejected.
* Two `FROM` items in the same `SELECT` conflict (`table name "..." specified more than once`) when
  they share a bare name and either lacks a schema (an alias or CTE) or both belong to the same
  schema (`FROM s1.t JOIN s1.t`, `FROM t JOIN public.t`, `FROM s1.t AS t JOIN s2.t`, or
  `WITH t AS (...) SELECT ... FROM t JOIN public.t`).
* Two unaliased base tables with the same bare name in different schemas (`FROM s1.orders JOIN
  s2.orders`, or `FROM orders JOIN s1.orders` when `orders` resolves to `public.orders`) do not
  conflict. Within that query, `s1.orders.col`, `s2.orders.col`, `s1.orders.*` and unambiguous
  unqualified `col` succeed, whereas bare `orders.col` and `orders.*` fail with
  `table reference "orders" is ambiguous` even when `col` exists in only one of the two tables (and
  even in `SELECT` after `GROUP BY s1.orders.col`).
* A 3-part name `catalog.schema.table` checks `catalog` against `current_database()` and rejects
  any other name with `cross-database references are not implemented`.

## Decision

### Schema representation and `schema.toml`

We will model every catalog table as belonging to a schema, defaulting to `"public"` when omitted.
In `schema.toml`, schema names are separate structured fields rather than dotted strings inside
`name` or `table`:

```toml
[session]
time_zone = "UTC"
date_order = "MDY"
search_path = ["analytics", "public"]   # default ["public"]

[[tables]]
schema = "analytics"                    # optional; default "public"
name = "int_binance_token_prices"
columns = [
  { name = "token", type = "text", nullable = false },
  { name = "open_time", type = "timestamptz", nullable = false },
]

[[axioms]]
kind = "unique"
schema = "analytics"                    # optional; default "public"
table = "int_binance_token_prices"
columns = ["token", "open_time"]

[[axioms]]
kind = "foreign_key"
child_schema = "billing"                # optional; default "public"
child_table = "invoices"
child_column = "order_id"
parent_schema = "public"                # optional; default "public"
parent_table = "orders"
parent_column = "order_id"
```

Rules for `schema.toml`:

* `schema` on `[[tables]]`, `schema` on `unique` and `not_null` axioms, and `child_schema` /
  `parent_schema` on `foreign_key` axioms are optional and default to `"public"`. Changing
  `[session].search_path` affects query and directive resolution only, never which schema a table
  or axiom belongs to.
* Schema, table and column names are raw PostgreSQL catalog identifiers kept in exact case (no
  folding, no SQL quote parsing). A table literally named `a.b` in `public` (`schema = "public"`,
  `name = "a.b"`) is distinct from `b` in schema `a` (`schema = "a"`, `name = "b"`).
* Empty schema or table names and NUL bytes (`\0`) are rejected when loading `schema.toml`, as
  PostgreSQL rejects zero-length and NUL-containing identifiers.
* Two `[[tables]]` entries with the same `(schema, name)` — including one with `schema` omitted and
  one with `schema = "public"` — fail with `DuplicateTableName`.
* `[session].search_path` is an optional list of concrete schema names, defaulting to `["public"]`.
  An empty list (`[]`), duplicate entries and names not present in `Catalog` are accepted (absent
  schemas are skipped during lookup, as in PostgreSQL). Empty entries, NUL bytes and `"$user"` are
  rejected, because `$user` depends on the connected database role and cannot be resolved
  statically.

### IR domain types and validation

We will separate base table identity, unqualified relation/alias names and `FROM`-clause qualifiers
in `crates/ir`:

* `SchemaName(String)` — a schema identifier (`SchemaName::public()` for `"public"`).
* `RelationName(String)` — a single unqualified table, alias or CTE identifier.
* `TableName { schema: SchemaName, name: RelationName }` — a fully qualified base table identity
  used in `Catalog`, `Axiom`, `Law::PreservesSum`, `Counterexample` and
  `RelationalExpression::Scan.table`.
* `RelationalExpression::Scan { table: TableName, alias: Option<RelationName> }` and
  `RelationalExpression::Rename { input, alias: RelationName }` make schema-qualified aliases and
  CTEs unrepresentable.
* `TableQualifier { schema: Option<SchemaName>, name: RelationName }` — used for both
  `OutputColumn.qualifier` and `ColumnRef.table`:
  * An unaliased `Scan` exposes `TableQualifier::from_table(&table)` (`schema: Some(table.schema)`).
  * An aliased `Scan` or a `Rename` (CTE) exposes `TableQualifier::unqualified(alias)`
    (`schema: None`).
  * A column reference `t.col` carries `TableQualifier::unqualified(t)`; `s.t.col` carries
    `TableQualifier::qualified(s, t)`.

Scope matching and conflict checks mirror PostgreSQL 16 directly on `TableQualifier`:

* `ref_q.matches_scope(scope_q)` holds iff `ref_q.name == scope_q.name` and either
  `ref_q.schema.is_none()` or `ref_q.schema == scope_q.schema`.
* `a.conflicts_with(b)` holds iff `a.name == b.name` and (`a.schema.is_none()` or
  `b.schema.is_none()` or `a.schema == b.schema`).

`validate_join` uses `conflicts_with` to check scope collisions. `OutputSchema::resolve` checks
table-qualifier ambiguity before column lookup: when `col_ref.table` is `Some(q)`, it collects
distinct column qualifiers in the schema that match `q`; if more than one distinct scope matches,
it returns `IrError::AmbiguousTable(q.name)` before inspecting column names. `IrError` updates to:

* `UnknownTable(TableQualifier)` — displays ``unknown table `{0}` `` (e.g. `ghost` or
  `analytics.ghost`).
* `DuplicateTableScope(TableQualifier)` — displays ``duplicate table scope `{0}` ``.
* `AmbiguousTable(RelationName)` — displays ``ambiguous table reference `{0}` ``.

`TableName` and `TableQualifier` format and serialize as canonical SQL-quoted strings: each
identifier part matching `[a-z_][a-z0-9_]*` prints unquoted, and any other identifier is
double-quoted with internal `"` doubled (`public.orders`, `analytics.int_binance_token_prices`,
`public."Orders"`, `"a.b".c`). `TableName` serializes and deserializes through this canonical
string representation, which is injective and round-trip safe for JSON object keys in
`Counterexample.inputs` and `Catalog.tables`.

### SQL lowering and `@law` directives

`SessionSettings` in `crates/frontend` gains `search_path: Vec<SchemaName>` (defaulting to
`["public"]`). `crates/ir` and `crates/solver` remain session-free: every unqualified table name is
resolved statically during frontend lowering and query preparation.

* **`FROM` / `JOIN`:**
  * 1-part `FROM t`: checks in-scope CTEs first; if absent, searches `session.search_path` in order
    and binds the first `TableName(schema, t)` present in `Catalog`. A miss fails with
    `IrError::UnknownTable(t)` at the table name's span. An unaliased base table exposes its
    resolved `(schema, t)` qualifier, so `SELECT public.orders.id FROM orders` works.
  * 2-part `FROM s.t`: skips CTEs and `search_path` and looks up `TableName(s, t)` directly in
    `Catalog`. A miss fails with `IrError::UnknownTable(s.t)` at the table name's span.
  * 3-part `FROM d.s.t`: exits 2 (`catalog-qualified table name`). 4+ parts exit 2
    (`table name with more than two parts`).
  * Identifier folding applies independently to each part: unquoted parts fold to ASCII lowercase
    and double-quoted parts preserve exact case (`"MySchema"."Orders"`).
* **Column references:** 1-part (`col`), 2-part (`t.col`) and 3-part (`s.t.col`) references are
  accepted in `SELECT`, `WHERE`, `JOIN ON`, `GROUP BY` and aggregate arguments. 4+ parts exit 2
  (`multi-part identifier with more than three parts`). Unaliased `SELECT s.t.col` keeps the bare
  column name `col` as its output alias.
* **Qualified wildcards:** `t.*` and `s.t.*` match `FROM` scopes via `TableQualifier::matches_scope`
  (0 matches -> `UnknownTable`; >1 matches -> `AmbiguousTable`). 3+ parts exit 2
  (`catalog-qualified wildcard` / `wildcard qualifier with more than two parts`).
* **`-- @law preserves_sum`:** accepts both `table.col -> out` and `schema.table.col -> out`, with
  double-quoted identifiers supported on every part (so `public."a.b".amount` is 3 parts and
  `"a.b".amount` is 2 parts). 4+ parts exit 2. `parse_sql_directives` returns syntactic
  `ParsedLaw` values carrying `TableQualifier` for `preserves_sum`, and `prepare_query` resolves
  unqualified names through `[session].search_path` against `Catalog` (never CTEs or aliases) into
  `ir::Law` with the directive's span on errors.

### Solver encoding and output

* `alloc_input_tables` enumerates `(table_idx, (table_name, schema))` in deterministic `BTreeMap`
  order and `(col_idx, col)` in column order, naming Z3 constants:
  * `t{table_idx}_{table_name}__r{row_idx}__present`
  * `t{table_idx}_{table_name}__r{row_idx}__c{col_idx}_{col_name}__null`
  * `t{table_idx}_{table_name}__r{row_idx}__c{col_idx}_{col_name}__val` (and any type-specific
    suffixes such as numeric's `kind` / `finite`)
  Because `table_idx`, `row_idx` and `col_idx` separate every table, row and column independently
  of identifier text, distinct tables or columns can never collide in Z3 even when schema, table or
  column names contain `.`, `"`, or `__`.
* `SymColMeta.qualifier` becomes `Option<TableQualifier>`, and `resolve_in_schema` mirrors
  `OutputSchema::resolve`.
* CLI text output prints `Input table: <TableName>` (`Input table: public.orders`,
  `Input table: analytics.int_binance_token_prices`) and resolved `preserves_sum(...)` laws. JSON
  output uses the same canonical string for `inputs` map keys and `PreservesSum.input_table`.

### DuckDB oracle

`DuckDbSession` creates every schema referenced by `Catalog` with `CREATE SCHEMA IF NOT EXISTS`,
qualifies table DDL and DML as `"schema"."table"`, and configures DuckDB's `search_path` to match
the query's session (default `'public'`). `sql_render` in the solver fuzzer renders scans as
`"schema"."table"` and column references with 2-part or 3-part qualifiers according to
`TableQualifier`.

DuckDB compares catalog identifiers case-insensitively even when quoted, so two tables or schemas
that differ only in ASCII case (such as `s1.orders` and `s1."Orders"`) cannot coexist in one DuckDB
catalog. Case-sensitive resolution and cross-case coexistence are covered by frontend and solver
unit tests whose expectations were verified against PostgreSQL 16.

### `sqlws-schema` skill

`introspect.sql` will:

* emit `search_path = [...]` inside `[session]` from `current_schemas(false)` (or `-v schemas`);
* write `schema = "..."` on every `[[tables]]` entry and `schema` / `child_schema` /
  `parent_schema` on every `[[axioms]]` entry;
* remove the multi-schema same-name refusal and shadowing filter so tables sharing a bare name in
  different schemas (such as `billing.orders` and `public.orders`) coexist in one `schema.toml`,
  preserving cross-schema foreign keys (`billing.invoices.order_id -> public.orders.order_id`);
* prefix table notes with `schema.table` so notes remain unambiguous across schemas.

### Out of scope

* 3-part catalog-qualified names (`database.schema.table`, `database.schema.table.col`,
  `database.schema.table.*`). `sqlws-schema` explicitly forbids writing the database name into
  `schema.toml`, and PostgreSQL forbids cross-database queries. An optional `[session].database`
  setting can be added later without changing the IR if compiled SQL tools need 3-part names.
* Qualified function, type or operator names (`pg_catalog.sum`, `pg_catalog.date`).
* System catalogs (`pg_catalog.*`), temporary tables (`pg_temp.*`) and `$user` role expansion in
  `search_path`.
* `SET search_path` statements inside `.sql` files (sqlws accepts a single `SELECT` statement).

### Alternatives considered

* **Schemaless tables (`schema: Option<SchemaName>` in `Catalog` where omitted `schema` stays
  `None`).** Diverges from PostgreSQL on existing `schema.toml` files: `FROM public.orders` and
  `SELECT public.orders.id FROM orders` would fail, `FROM orders JOIN billing.orders` would falsely
  report a duplicate table scope, omitting `schema` alongside `schema = "public"` would create two
  distinct tables, and `search_path` precedence for `None` would be undefined.
* **Hiding `public.` in `Display` and JSON.** Misleading whenever `search_path` places another
  schema ahead of `public` (under `search_path = ["billing", "public"]`, unqualified `orders` means
  `billing.orders`, not `public.orders`) and inconsistent when `billing.orders` and `public.orders`
  appear side by side in one counterexample.
* **Dotted strings in `schema.toml` (`name = "analytics.orders"`).** Collides with PostgreSQL
  tables whose literal name contains a dot (`"a.b"`) and breaks `schema.toml`'s rule that
  identifiers are raw catalog names rather than SQL-quoted syntax.
* **Silently ignoring the leading catalog part of 3-part `db.schema.table` names.** Unsound against
  PostgreSQL, which rejects wrong database names with `cross-database references are not
  implemented`.

## Consequences

* Schema-qualified queries (including ADR 0004's motivating `analytics.int_binance_token_prices`
  query verbatim), cross-schema joins on colliding table names and cross-schema foreign keys verify
  without rewriting SQL.
* Existing `schema.toml` files remain valid with zero edits: omitted `schema` defaults to
  `"public"` and omitted `search_path` defaults to `["public"]`.
* Output for existing single-schema queries becomes explicitly schema-qualified (`Scan
  public.orders`, `Input table: public.orders`, JSON key `"public.orders"`,
  `t0_public.orders__...`). Existing insta snapshots across `frontend`, `solver` and `cli` will
  update once and require human review (`INSTA_UPDATE=no`).
* Indexed Z3 symbol names (`t{i}_...__c{j}_...`) eliminate symbol collisions across arbitrary
  schema, table and column names, closing a latent `__r`/`__c_` soundness hazard.
* Unqualified table resolution depends statically on `[session].search_path`, so a proof holds for
  that session configuration only (matching `[session].time_zone` and `date_order` in ADR 0004).
* Enforcement:
  * `crates/ir` unit tests pin `TableQualifier::{matches_scope, conflicts_with}`, canonical quoting
    and serde round-trip injectivity, and `OutputSchema::resolve` table-ambiguity precedence.
  * `crates/frontend` unit tests and snapshots pin every PostgreSQL 16 name-resolution rule above
    (CTEs vs schemas, `search_path` precedence and empty `search_path`, 2-part and 3-part column
    refs, qualified wildcards, `preserves_sum`, quoting, and rejection of 3-part table names and
    `"$user"`).
  * `crates/solver` tests, DuckDB oracle replay and fuzzer cover multi-schema catalogs,
    cross-schema foreign keys and Z3 symbol uniqueness under pathological names.
  * `skills/sqlws-schema/tests/run.sh` verifies multi-schema introspection, cross-schema foreign
    keys and `sqlws check` verdicts against live PostgreSQL containers.
  * `just check` enforces formatting, clippy, rustdoc, tests, `deny.toml` and snapshot hygiene.

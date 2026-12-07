# ADR 0007: `JOIN USING`

* Status: Proposed
* Date: 2026-12-07

## Context

Equi-joins on shared key columns are routinely written with `USING` in PostgreSQL:

```sql
SELECT *
FROM orders o
LEFT JOIN payments p USING (order_id)
```

Today `crates/frontend` rejects `JoinConstraint::Using` and `JoinConstraint::UsingAlias` with exit
code 2 (`unsupported SQL construct: JOIN USING`). Rewriting the query with `ON o.order_id =
p.order_id` is not a drop-in workaround when the query uses `SELECT *` or unqualified `order_id`:
`ON` keeps both `o.order_id` and `p.order_id` in scope, so unqualified `order_id` fails with
`AmbiguousColumn` and `SELECT *` fails with `DuplicateColumnName`.

PostgreSQL 16 behaviour this ADR relies on, checked against `postgres:16`:

* `L INNER JOIN R USING (c_1, ..., c_k)` and `L LEFT [OUTER] JOIN R USING (c_1, ..., c_k)` join on
  `l.c_1 = r.c_1 AND ... AND l.c_k = r.c_k` under SQL 3-valued logic (`NULL = NULL` is `UNKNOWN`,
  so `NULL` keys never match; `LEFT JOIN` emits unmatched left rows with `NULL`-padded right
  columns).
* When both sides have the exact same PostgreSQL column type (same type OID and width), or when
  `l.c` is already wider than `r.c` (such as `bigint` joined to `integer`), PostgreSQL represents
  each merged output column of an `INNER` or `LEFT` `JOIN USING` directly as the left input's
  column (`l.c`), rather than `COALESCE(l.c, r.c)`. For `INNER`, every surviving row satisfies
  `l.c = r.c`; for `LEFT`, the left input is never `NULL`-padded, and when `l.c` is `NULL`, no
  right row matches so `r.c` is `NULL` as well. When `l.c` is narrower than `r.c` (such as
  `integer` joined to `bigint`), PostgreSQL binds the merged column to `r.c` for an `INNER JOIN`
  and promotes it to a cast expression `(l.c)::bigint` for a `LEFT JOIN`. Only `RIGHT` and `FULL`
  joins require the right column or `COALESCE` when `l.c` does not need widening.
* Output column visibility and `SELECT *` column order are defined recursively on the `FROM` join
  tree: `L JOIN R USING (c_1, ..., c_k)` emits `c_1, ..., c_k` first in the order listed in
  `USING`, then `L`'s remaining visible columns in `L`'s order, then `R`'s remaining visible
  columns in `R`'s order. Chaining `(a JOIN d USING (x)) JOIN c USING (y, z)` therefore outputs
  `y, z, x, ...`.
* Unqualified references to `c` resolve to the merged column (`l.c` when both sides have equal
  width or `l.c` is already wider than `r.c`, `r.c` on a mixed-width `INNER JOIN` where `l.c`
  widens to `r.c`, or the widened cast on a mixed-width `LEFT JOIN` where `l.c` widens to `r.c`)
  across `SELECT`, `WHERE`, `GROUP BY`, aggregate arguments, casts, ranges, `BETWEEN`, and
  subsequent `ON` clauses, unless a later `ON` join introduces another column named `c` (making
  unqualified `c` ambiguous again).
* Qualified references (`l.c`, `r.c`, `l.*`, `r.*`) stay bound to their original tables or CTEs in
  original schema order. On a `LEFT JOIN`, `r.c` is `NULL` on unmatched rows while unqualified `c`
  and `l.c` retain the left value, preserving anti-join filters such as `WHERE p.order_id IS NULL`.
* `USING (c_1, ..., c_k) AS j` (PostgreSQL 14+) binds a qualified namespace `j` exposing only that
  join's merged `USING` columns in `USING` order (`j.c`, `j.*`), without adding duplicate columns
  to `SELECT *` or unqualified lookup. `j` shares the `FROM` table-scope namespace and cannot
  collide with any table, CTE, table alias, or other `USING` alias; referencing a non-`USING`
  column through `j` (`j.a_only`) is an unknown-column error.
* In `GROUP BY` on `INNER` or `LEFT` `USING` where `l.c` does not need widening (equal-width keys
  or `l.c` wider than `r.c`), the merged column `c` (and `j.c`) is interchangeable with `l.c`
  (`SELECT l.c, COUNT(*) ... GROUP BY c` and `SELECT c, COUNT(*) ... GROUP BY l.c` both succeed),
  while `r.c` is distinct and rejected as ungrouped when only `c` is grouped. When `l.c` widens to
  `r.c` (for example `integer` joined to `bigint`), PostgreSQL treats `c` as interchangeable with
  `r.c` on `INNER JOIN` (rejecting bare `l.c`) and wraps `l.c` in a cast on `LEFT JOIN` (rejecting
  both bare `l.c` and bare `r.c` when only `c` is grouped).
* Validation: each `USING` entry must be a bare column identifier (not qualified), no column name
  may repeat in one `USING` clause, each column must exist on both sides, and each column must
  appear at most once in the left (or right) input's visible columns. Consequently,
  `a JOIN b ON a.x = b.x JOIN c USING (x)` is rejected as ambiguous in the left table, whereas
  `a JOIN b USING (x) JOIN c USING (x)` succeeds because the first join merged `x`.

## Decision

### Scope and supported syntax

We will support `USING (c_1, ..., c_k)` and `USING (c_1, ..., c_k) AS join_alias`
(`JoinConstraint::Using` and `JoinConstraint::UsingAlias`) on `INNER JOIN` (including bare `JOIN`)
and `LEFT [OUTER] JOIN`, including chained `USING` and `ON` joins, self-joins with aliases, and
joins involving CTEs.

Identifiers in `USING (...)` and `AS join_alias` follow PostgreSQL identifier normalization already
implemented in `crates/frontend` (unquoted identifiers fold to ASCII lowercase; quoted identifiers
preserve case).

`RIGHT`, `FULL`, and `CROSS` joins remain rejected before constraint handling (PostgreSQL also
rejects `CROSS JOIN ... USING` as a syntax error). `NATURAL JOIN` remains rejected.

### Frontend-only lowering

We will lower `JOIN USING` entirely in `crates/frontend` to the existing
`RelationalExpression::Join { kind, left, right, on }` node and qualified `ColumnRef`s:

* The `on` predicate is the left-associated `BinaryOp::And` conjunction of
  `left_target_i = right_target_i` (`BinaryOp::Eq`) in `USING` list order (a single-column `USING`
  emits one `BinaryOp::Eq` directly).
* Each merged column resolves to the left input's qualified `ColumnRef` (`left_target_i`). Because
  only `INNER` and `LEFT` joins exist and both sides must share the same `SqlType`, this identity
  is exact for every modelled type, including `NULL`s under 3-valued logic (and remains exact for
  future types such as `numeric` where `NaN = NaN` is true and `NaN` is non-`NULL`).

Neither `crates/ir` nor `crates/solver` changes. No `COALESCE`, `CASE`, or column-cast IR
expression is added, and no SMT2 encoding changes.

### Scope tracking, column resolution, and wildcards

We will replace `Vec<TableScope>` in `crates/frontend/src/lower/from.rs` with a `FromScope`
constructed incrementally along the `FROM` join chain. Each leaf catalog table is validated with
`validate_plan` when lowered (while CTE references reuse their already-validated `output_schema`)
so missing tables report `IrError::UnknownTable` at the table identifier's span before `USING`
checks run.

`FromScope` maintains two structures (using deterministic `Vec` and `BTreeMap` only):

* `visible: Vec<BoundColumn>` — the ordered list of columns visible to unqualified lookup and
  `SELECT *`, where each entry stores `(name: ColumnName, target: ColumnRef, ty: SqlType, merged:
  bool)`:
  * Base table or CTE (`Scan` / `Rename`): columns in schema order, `target = scope_name.col`,
    `merged = false`.
  * `L JOIN R ON pred`: `L.visible ++ R.visible`.
  * `L JOIN R USING (c_1, ..., c_k)`: merged entries `(c_i, L_target_i, ty_i, merged = true)` in
    `USING` order, followed by `L.visible` excluding `{c_1, ..., c_k}`, followed by `R.visible`
    excluding `{c_1, ..., c_k}`.
* `qualified: BTreeMap<TableName, QualifiedScope>` — every table/CTE scope name
  (`ScopeOrigin::Table`, columns in schema order) and every `USING (...) AS j` alias
  (`ScopeOrigin::UsingAlias`, columns restricted to that join's merged `USING` columns in `USING`
  order). Any collision across base tables, CTEs, table aliases, and `USING` aliases fails with
  `IrError::DuplicateTableScope` at the colliding identifier's span.

`FromScope::resolve_ref` rewrites only references that depend on `USING`:

* Unqualified `c`: if `visible` contains exactly one entry named `c` and `merged == true`, rewrite
  to `entry.target`; otherwise return `c` unchanged. Non-`USING` queries keep their exact current
  IR and snapshots, and ambiguous or unknown columns continue to produce `IrError::AmbiguousColumn`
  or `IrError::UnknownColumn`.
* Qualified `t.c`: if `t` is in `qualified` with `ScopeOrigin::UsingAlias` and contains `c`,
  rewrite to `entry.target`; if `t` is a `USING` alias that does not contain `c`, return
  `IrError::UnknownColumn(t.c)` immediately at the reference's span; otherwise return `t.c`
  unchanged (so `a.c` and `b.c` stay distinct).

Rewriting applies uniformly at every column-reference entry point in `crates/frontend`:

* `lower_expr` (`SELECT`, `WHERE`, subsequent `ON`, `BETWEEN`, binary/unary operators, and range
  containment operands);
* `cast_column` before `OutputSchema::resolve` (so `c::type` inspects the merged column's `SqlType`
  rather than failing `OutputSchema::resolve` on an ambiguous bare name and silently treating an
  invalid cast as a no-op, while preserving the user-written name in diagnostics);
* `group_by_column` (`GROUP BY` keys);
* `argument_column` (`COUNT(c)` and `SUM(c)`).

For `L JOIN R ON pred`, `pred` is lowered against the combined `FromScope` (`L.visible ++
R.visible`, `L.qualified ∪ R.qualified`), so an unqualified column merged in `L` resolves in `pred`
unless `R` also contains a column with that name, while `j.c` from an earlier `USING (...) AS j`
remains unambiguous.

Wildcard expansion reads `FromScope` directly:

* `*` expands `from_scope.visible` in order, emitting `ProjectionItem { expr: Column(col.target),
  alias: col.name }`. Unmerged duplicate column names across joined tables still fail
  `validate_plan` with `IrError::DuplicateColumnName`, matching `JOIN ON`.
* `t.*` looks up `t` in `from_scope.qualified` (`IrError::UnknownTable` if absent) and expands its
  columns in order, preserving full schema order for `a.*`/`b.*` and `USING` order for `j.*`.

Because `c` and `j.c` rewrite to `l.c`, `GROUP BY` accepts interchangeable `c`, `l.c`, and `j.c`
while rejecting `r.c` as ungrouped. This matches PostgreSQL 16 whenever both sides share the same
PostgreSQL type and width (and when `l.c` is already at least as wide as `r.c`). Because
`SqlType::Int` does not distinguish `smallint`, `integer`, and `bigint` widths, mixed-width joins
where `l.c` is narrower than `r.c` (such as `integer` joined to `bigint`) diverge on `GROUP BY`:
for `INNER JOIN`, PostgreSQL binds `c` to `r.c` (accepting `SELECT r.c ... GROUP BY c` and
rejecting `SELECT l.c ... GROUP BY c`), whereas sqlws rejects `r.c` as ungrouped and accepts
`l.c`; for `LEFT JOIN`, PostgreSQL promotes `c` to `(l.c)::bigint` (rejecting `SELECT l.c ...
GROUP BY c` as ungrouped), whereas sqlws accepts `l.c`. In both cases the value of `l.c` equals
the merged column on every surviving row, so verified laws remain sound even where `GROUP BY`
acceptance differs. Repeating both `c` and `l.c` in the same `GROUP BY` clause fails with
`IrError::DuplicateColumnName`, matching sqlws's existing rejection of duplicate group keys such as
`GROUP BY l.c, l.c`.

### Validation errors and type checking

`sqlparser` parses `USING (...)` as `Vec<ObjectName>`, so multi-part names (`USING (a.x)`) are
rejected via `single_ident` with `FrontendError::UnsupportedConstruct` (`"qualified column name in
JOIN USING"`). Empty `USING ()` fails SQL parsing (`FrontendError::SqlParse`); lowering also guards
against an empty column list defensively.

We will add `JoinSide { Left, Right }` and `JoinUsingError` in `crates/frontend` (re-exported from
`sqlws_frontend` and wrapped in `FrontendError::InvalidJoinUsing { source, span }`), reporting
PostgreSQL-aligned messages with the span of the offending column identifier:

* `DuplicateColumn(ColumnName)` — ``column name `{0}` appears more than once in USING clause``
* `MissingColumn { column, side }` —
  ``column `{column}` specified in USING clause does not exist in {side} table``
* `AmbiguousColumn { column, side }` —
  ``common column name `{column}` appears more than once in {side} table``

Both sides of each `USING` column must have the same `SqlType`. Any mismatch (including `int` vs
`text`, different temporal types such as `date` vs `timestamp` per ADR 0004, and any future
implicit-promotion pair such as `int` vs `numeric`) is rejected at the column's span with
`FrontendError::Ir { source: IrError::TypeMismatch { expected: left_ty, actual: right_ty, context:
TypeContext::EqualityComparison }, span }`. Checking `left_ty == right_ty` in `USING` lowering
keeps the check sound even if `validate_plan` later accepts implicit promotion in `=`, preventing
the merged column from silently taking `left_ty` where PostgreSQL widens it via an implicit cast.

### DuckDB oracle, CLI, and documentation

* `crates/solver` and its DuckDB oracle need no changes: `JOIN USING` lowers to the exact
  `RelationalExpression::Join` and qualified `ColumnRef` representation already encoded by the
  solver and replayed by the oracle.
* `crates/cli` renders `FrontendError::InvalidJoinUsing` automatically via its `#[error]` message
  and `span()`.
* `README.md` moves `JOIN USING` (including `USING (...) AS alias` on `INNER` and `LEFT [OUTER]`
  joins) from the rejected column to the supported SQL subset table, while keeping
  `RIGHT`/`FULL`/`CROSS` joins and `NATURAL JOIN` documented as rejected.

### Out of scope

* `RIGHT [OUTER] JOIN ... USING` and `FULL [OUTER] JOIN ... USING`: `JoinKind` only has `Inner`
  and `Left`, and `FULL JOIN USING` requires `COALESCE(l.c, r.c)` in IR and Z3.
* `NATURAL JOIN`: implicitly binds every shared column name (silently changing semantics when a
  schema adds a column) and degenerates to a `CROSS JOIN` when tables share no columns; left for a
  separate decision if ever wanted.
* Cross-type `JOIN USING` requiring an implicit column cast (different temporal types, or future
  `int` with `numeric`): depends on column-level casts in IR, out of scope in ADR 0004.
* Parenthesized join trees in `FROM` (`a JOIN (b JOIN c USING (x)) USING (y)`): non-table `FROM`
  items remain unsupported.

### Alternatives considered

* Adding a `USING` representation or merged-column expression to `crates/ir`. Unnecessary for
  `INNER` and `LEFT` joins because the merged column is identical to `l.c`, and it would require
  changes across `crates/ir`, `crates/solver`, and `fuzz/sql_render.rs` for no extra expressive
  power. Revisit only when `FULL JOIN` and `COALESCE` are added.
* Rewriting every unqualified column reference to a qualified `ColumnRef` across all queries. That
  would churn every existing frontend plan snapshot for single-table and `ON`-join queries without
  changing semantics. Limiting rewrites to merged `USING` columns and `USING` aliases preserves all
  existing snapshots byte-identically.
* Rejecting `USING (...) AS alias` (`JoinConstraint::UsingAlias`) as unsupported. `sqlparser`
  already parses it, PostgreSQL 14+ supports it, and `FromScope.qualified` supports it cleanly
  without touching `crates/ir` or `crates/solver`.
* Allowing asymmetric cross-type `USING` when the left column already has the wider type.
  Operand-order asymmetry is surprising and does not match PostgreSQL's merged-column cast rules;
  requiring equal `SqlType`s is symmetric, sound, and matches ADR 0004's no-column-cast boundary.

## Consequences

* Laws over `INNER JOIN ... USING (...)`, `LEFT [OUTER] JOIN ... USING (...)`, chained `USING`/`ON`
  joins, self-joins, CTEs, `USING (...) AS alias`, and `SELECT *` over `USING` joins become
  verifiable without touching human-owned `crates/ir` or `crates/solver`.
* `crates/frontend` validates base-table leaves eagerly inside `lower_from` (while reusing
  already-validated CTE output schemas), reporting `IrError::UnknownTable` at the table
  identifier's span before `USING` resolution runs.
* All existing solver SMT2 snapshots and all existing non-`USING` frontend snapshots stay
  byte-identical; only the test asserting `JOIN USING` is rejected is updated.
* Mechanical enforcement:
  * `crates/frontend` unit and integration tests pin lowered IR plans, `SELECT *`/`t.*`/`j.*`
    column ordering, chained `USING` and `ON` resolution, `GROUP BY`, `WHERE`, temporal coercion,
    column casts, ranges, quoted identifiers, and every `JoinUsingError` / `TypeMismatch` /
    `UnsupportedConstruct` / `DuplicateTableScope` / `AmbiguousColumn` / `UnknownColumn` error and
    span against PostgreSQL 16 behaviour.
  * `crates/cli` end-to-end integration tests verify `JOIN USING` queries through the full
    `frontend -> ir -> solver -> cli` pipeline, covering passing laws, `LEFT JOIN USING` fanout
    counterexamples with `NULL` keys and duplicate rows, and exit-2 error rendering for
    `InvalidJoinUsing`.
  * Workspace `clippy::wildcard_enum_match_arm = "deny"` enforces that `FrontendError::span()`
    handles `InvalidJoinUsing` explicitly.
  * `just check` (`fmt-check`, `lint`, `docs`, `test` with `INSTA_UPDATE=no`, `policy`) enforces
    formatting, deterministic collections, panic-free code, crate boundaries, and snapshot
    discipline in CI.

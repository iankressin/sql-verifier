(() => {
  const REPO_URL = "https://github.com/iankressin/sqlws";

  const FANOUT_OUTPUT = `==> order_revenue.sql (bound: 3)
FAIL  preserves_sum(public.orders.amount -> total_amount)  [counterexample found: 4 input rows]
  Violation: SUM(total_amount) = -2, SUM(public.orders.amount) = -1
  Input table: public.orders (2 rows)
  ┌──────────┬────────┐
  │ order_id ┆ amount │
  ╞══════════╪════════╡
  │ -1       ┆ -1     │
  ├╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌┤
  │ 0        ┆ 0      │
  └──────────┴────────┘
  Input table: public.payments (2 rows)
  ┌────────────┬──────────┐
  │ payment_id ┆ order_id │
  ╞════════════╪══════════╡
  │ 1          ┆ -1       │
  ├╌╌╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌┤
  │ 0          ┆ -1       │
  └────────────┴──────────┘
  Query output (3 rows)
  ┌──────────┬──────────────┐
  │ order_id ┆ total_amount │
  ╞══════════╪══════════════╡
  │ -1       ┆ -1           │
  ├╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
  │ -1       ┆ -1           │
  ├╌╌╌╌╌╌╌╌╌╌┼╌╌╌╌╌╌╌╌╌╌╌╌╌╌┤
  │ 0        ┆ 0            │
  └──────────┴──────────────┘`;

  const EMPTY_SUM_OUTPUT = `==> empty_sum.sql (bound: 3)
FAIL  not_null(total_amount)  [counterexample found: 0 input rows]
  Violation: total_amount is NULL
  Input table: public.orders (0 rows)
  Input table: public.payments (0 rows)
  Query output (1 row)
  ┌──────────────┐
  │ total_amount │
  ╞══════════════╡
  │ <NULL>       │
  └──────────────┘`;

  const PASS_OUTPUT = `==> order_revenue.sql (bound: 3)
PASS  unique(order_id)  [proven up to 3 rows/table]
PASS  preserves_sum(public.orders.amount -> total_amount)  [proven up to 3 rows/table]`;

  window.SQLWS_EXAMPLES = {
    REPO_URL,
    INSTALL: "cargo install sqlws",
    COMMAND: "sqlws check --schema schema.toml order_revenue.sql",
    TAGLINE_FACTS: [
      "sqlws reads a SQL query and a short rule about its result, called a law.",
      "It checks the law against every small database your schema allows.",
      "If the law can break, it prints the exact tables that break it.",
      "If it cannot break, it says so: proven up to N rows per table.",
      "No database server. No test data to write.",
    ],
    LAWS: [
      { name: "unique", example: "unique(order_id)", plain: "No two output rows share these columns." },
      { name: "not_null", example: "not_null(total_amount)", plain: "This output column is never NULL." },
      { name: "preserves_sum", example: "preserves_sum(orders.amount -> total_amount)", plain: "The query keeps the total of a column. Nothing is lost or counted twice." },
      { name: "preserves_count", example: "preserves_count(orders)", plain: "The output has exactly one row per input row." },
      { name: "at_most_once", example: "at_most_once(orders)", plain: "The output has no more rows than the input table." },
      { name: "at_least_once", example: "at_least_once(orders)", plain: "The output has no fewer rows than the input table." },
      { name: "no_overlap", example: "no_overlap(start, end)", plain: "No two time ranges in the output overlap." },
    ],
    EXIT_CODES: [
      { code: 0, meaning: "Every law was proven up to the bound." },
      { code: 1, meaning: "At least one law broke. A counterexample is printed." },
      { code: 2, meaning: "Bad schema or directive, unsupported SQL, or an IO or solver error." },
    ],
    EXAMPLES: [
      {
        id: "fanout",
        title: "A LEFT JOIN that counts money twice",
        sql: `-- @law preserves_sum(orders.amount -> total_amount)
SELECT o.order_id, o.amount AS total_amount
FROM orders o
LEFT JOIN payments p ON o.order_id = p.order_id`,
        command: "sqlws check --schema schema.toml order_revenue.sql",
        output: FANOUT_OUTPUT,
        explain: "Two payments for order -1 duplicate the order row. The total goes from -1 to -2.",
      },
      {
        id: "empty-sum",
        title: "SUM over an empty table is NULL",
        sql: `-- @law not_null(total_amount)
SELECT SUM(o.amount) AS total_amount
FROM orders o`,
        command: "sqlws check --schema schema.toml empty_sum.sql",
        output: EMPTY_SUM_OUTPUT,
        explain: "amount is NOT NULL, but SUM over zero rows is still NULL.",
      },
      {
        id: "fixed",
        title: "Tell sqlws what your database enforces",
        sql: `-- @law unique(order_id)
-- @law preserves_sum(orders.amount -> total_amount)
SELECT o.order_id, o.amount AS total_amount
FROM orders o
LEFT JOIN payments p ON o.order_id = p.order_id`,
        schemaAddition: `[[axioms]]
kind = "unique"
table = "payments"
columns = ["order_id"]`,
        command: "sqlws check --schema schema.toml order_revenue.sql",
        output: PASS_OUTPUT,
        explain: "If the database really allows one payment per order, add that as an axiom. Both laws pass. If it does not, the counterexample was a real bug: fix the join instead.",
      },
    ],
    PIPELINE: [
      { name: "schema.toml", plain: "Your tables, column types and the rules your database enforces (axioms)." },
      { name: "query.sql", plain: "Your SELECT, with -- @law lines on top." },
      { name: "Frontend", plain: "Parses the SQL and the schema into a typed plan." },
      { name: "Z3 solver", plain: "Searches for a database with 1, then 2, up to N rows per table that breaks the law." },
      { name: "PASS or FAIL", plain: "Exit 0 with a proof up to N rows, or exit 1 with counterexample tables." },
    ],
    EDGE_CASES: [
      "Empty tables",
      "NULLs and three-valued logic",
      "Duplicate rows (bag semantics)",
      "Negative numbers",
      "numeric NaN and Infinity",
      "infinity dates and timestamps",
      "LEFT JOIN NULL padding",
    ],
  };
})();

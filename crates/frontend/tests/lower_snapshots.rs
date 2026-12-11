#![cfg(test)]

use sqlws_frontend::{
    FrontendError, LoweredQuery, PreparedQuery, QueryDirectives, SchemaSpec, SpannedLaw, TextSpan,
    parse_and_lower_sql, parse_schema_toml, parse_sql_directives, prepare_query,
};
use sqlws_ir::{
    AggOp, AggregateExpression, ColumnName, ColumnRef, IrError, JoinKind, OutputColumn,
    ProjectionItem, RelationName, RelationalExpression, ScalarExpression, SqlType, TableName,
    TableQualifier, VerificationBound,
};

const SAMPLE_SCHEMA_TOML: &str = r#"
max_bound = 3

[[tables]]
name = "orders"
columns = [
  { name = "order_id", type = "int", nullable = false },
  { name = "customer_id", type = "int", nullable = true },
  { name = "amount", type = "int", nullable = false },
  { name = "note", type = "text", nullable = true },
]

[[tables]]
name = "payments"
columns = [
  { name = "payment_id", type = "int", nullable = false },
  { name = "order_id", type = "int", nullable = false },
  { name = "amount", type = "int", nullable = false },
]

[[tables]]
name = "customers"
columns = [
  { name = "customer_id", type = "int", nullable = false },
  { name = "name", type = "text", nullable = false },
  { name = "active", type = "bool", nullable = false },
]

[[axioms]]
kind = "unique"
table = "orders"
columns = ["order_id"]

[[axioms]]
kind = "unique"
table = "payments"
columns = ["payment_id"]

[[axioms]]
kind = "unique"
table = "customers"
columns = ["customer_id"]

[[axioms]]
kind = "not_null"
table = "orders"
column = "amount"

[[axioms]]
kind = "foreign_key"
child_table = "payments"
child_column = "order_id"
parent_table = "orders"
parent_column = "order_id"

[[axioms]]
kind = "foreign_key"
child_table = "orders"
child_column = "customer_id"
parent_table = "customers"
parent_column = "customer_id"
"#;

fn sample_schema() -> SchemaSpec {
    parse_schema_toml(SAMPLE_SCHEMA_TOML).expect("sample schema should parse")
}

fn lower_ok(sql: &str) -> LoweredQuery {
    let schema = sample_schema();
    parse_and_lower_sql(sql, schema.catalog(), schema.session())
        .expect("query should parse and lower")
}

fn lower_err(sql: &str) -> FrontendError {
    let schema = sample_schema();
    parse_and_lower_sql(sql, schema.catalog(), schema.session())
        .expect_err("query should fail lowering")
}

fn schema_summary(columns: &[OutputColumn]) -> Vec<(&str, SqlType, bool)> {
    columns.iter().map(|col| (col.name.as_str(), col.ty, col.nullable)).collect()
}

fn assert_span_in_bounds(sql: &str, span: TextSpan) {
    let end = span.offset + span.len;
    assert!(end <= sql.len(), "span {span:?} exceeds sql len {}", sql.len());
    assert!(sql.is_char_boundary(span.offset), "span offset {span:?} not on char boundary");
    assert!(sql.is_char_boundary(end), "span end {span:?} not on char boundary");
}

fn assert_spanned_laws_in_bounds(sql: &str, laws: &[SpannedLaw]) {
    for entry in laws {
        assert!(entry.span.len > 0, "expected non-empty law directive span");
        assert_span_in_bounds(sql, entry.span);
    }
}

fn assert_unsupported_with_span(sql: &str) -> TextSpan {
    let err = lower_err(sql);
    let FrontendError::UnsupportedConstruct { span, .. } = err else {
        panic!("expected UnsupportedConstruct for `{sql}`, got {err:?}");
    };
    let text_span = span.expect("expected non-empty span for unsupported construct");
    assert!(text_span.len > 0, "expected non-zero span length for `{sql}`");
    assert_span_in_bounds(sql, text_span);
    text_span
}

fn lower_ir_err(sql: &str) -> (IrError, TextSpan) {
    let err = lower_err(sql);
    let FrontendError::Ir { source, span } = err else {
        panic!("expected Ir for `{sql}`, got {err:?}");
    };
    let text_span = span.expect("expected span on IR error");
    assert_span_in_bounds(sql, text_span);
    (source, text_span)
}

fn span_text(sql: &str, span: TextSpan) -> &str {
    &sql[span.offset..span.offset + span.len]
}

fn assert_missing_alias_with_span(sql: &str) {
    let err = lower_err(sql);
    let FrontendError::MissingAlias { span, .. } = err else {
        panic!("expected MissingAlias for `{sql}`, got {err:?}");
    };
    let text_span = span.expect("expected non-empty span for missing alias");
    assert!(text_span.len > 0, "expected non-zero span length for `{sql}`");
    assert_span_in_bounds(sql, text_span);
}

#[test]
fn snapshot_simple_select_where_with_aliases() {
    let lowered = lower_ok(
        "SELECT order_id AS id, amount AS order_amount, note AS order_note \
         FROM orders \
         WHERE amount > 100 AND note IS NOT NULL",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        vec![
            ("id", SqlType::Int, false),
            ("order_amount", SqlType::Int, false),
            ("order_note", SqlType::Text, true),
        ]
    );
}

#[test]
fn snapshot_select_star_single_table() {
    let lowered = lower_ok("SELECT * FROM orders");
    insta::assert_snapshot!(format!("{}", lowered.plan));
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        vec![
            ("order_id", SqlType::Int, false),
            ("customer_id", SqlType::Int, true),
            ("amount", SqlType::Int, false),
            ("note", SqlType::Text, true),
        ]
    );
}

#[test]
fn snapshot_qualified_wildcard_with_left_join() {
    let lowered = lower_ok(
        "SELECT o.*, p.amount AS payment_amount \
         FROM orders o \
         LEFT JOIN payments p ON o.order_id = p.order_id",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        vec![
            ("order_id", SqlType::Int, false),
            ("customer_id", SqlType::Int, true),
            ("amount", SqlType::Int, false),
            ("note", SqlType::Text, true),
            ("payment_amount", SqlType::Int, true),
        ]
    );
}

#[test]
fn snapshot_left_join_with_aliases_and_on_predicate() {
    let lowered = lower_ok(
        "SELECT o.order_id, o.amount, p.payment_id, p.amount AS paid_amount \
         FROM orders AS o \
         LEFT JOIN payments AS p ON o.order_id = p.order_id AND p.amount > 0",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
}

#[test]
fn snapshot_chained_three_table_join() {
    let lowered = lower_ok(
        "SELECT c.name AS customer_name, o.order_id, o.amount, p.payment_id \
         FROM orders o \
         INNER JOIN customers c ON o.customer_id = c.customer_id \
         LEFT JOIN payments p ON o.order_id = p.order_id",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
}

#[test]
fn snapshot_self_join() {
    let lowered = lower_ok(
        "SELECT o1.order_id AS primary_order_id, o2.order_id AS related_order_id, \
         o2.amount AS related_amount \
         FROM orders o1 \
         LEFT JOIN orders o2 ON o1.customer_id = o2.customer_id AND o1.order_id <> o2.order_id",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
}

#[test]
fn snapshot_where_boolean_arithmetic_and_i64_min() {
    let lowered = lower_ok(
        "SELECT order_id, amount \
         FROM orders \
         WHERE (note IS NULL OR (note IS NOT NULL AND NOT (amount <> 0))) \
         AND (amount + 10 - 5) > -9223372036854775808",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
}

#[test]
fn snapshot_group_by_with_sum_and_counts() {
    let lowered = lower_ok(
        "SELECT o.order_id, SUM(p.amount) AS total, COUNT(*) AS cnt, \
         COUNT(p.payment_id) AS non_null_cnt \
         FROM orders o \
         LEFT JOIN payments p ON o.order_id = p.order_id \
         GROUP BY o.order_id",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        vec![
            ("order_id", SqlType::Int, false),
            ("total", SqlType::Int, true),
            ("cnt", SqlType::Int, false),
            ("non_null_cnt", SqlType::Int, false),
        ]
    );
}

#[test]
fn snapshot_ungrouped_global_aggregate() {
    let lowered = lower_ok("SELECT SUM(amount) AS total, COUNT(*) AS cnt FROM orders");
    insta::assert_snapshot!(format!("{}", lowered.plan));
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        vec![("total", SqlType::Int, true), ("cnt", SqlType::Int, false)]
    );
}

#[test]
fn snapshot_compound_aggregate_expression() {
    let lowered = lower_ok(
        "SELECT o.order_id, SUM(p.amount) + 1 AS adjusted \
         FROM orders o \
         LEFT JOIN payments p ON o.order_id = p.order_id \
         GROUP BY o.order_id",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
}

#[test]
fn snapshot_select_distinct_with_where_and_left_join() {
    let lowered = lower_ok(
        "SELECT DISTINCT o.customer_id, p.order_id \
         FROM orders o \
         LEFT JOIN payments p ON o.order_id = p.order_id \
         WHERE o.amount >= 50",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
}

#[test]
fn snapshot_literals_negation_and_bool_predicate() {
    let lowered = lower_ok(
        "SELECT o.order_id, -o.amount AS negated_amount, NULL AS empty_tag \
         FROM orders o \
         INNER JOIN customers c ON o.customer_id = c.customer_id \
         WHERE c.active AND c.name = 'vip'",
    );
    insta::assert_snapshot!(format!("{}", lowered.plan));
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        vec![
            ("order_id", SqlType::Int, false),
            ("negated_amount", SqlType::Int, false),
            ("empty_tag", SqlType::Text, true),
        ]
    );
}

#[test]
fn snapshot_prepare_query_end_to_end_with_directives() {
    let schema = sample_schema();
    let sql = concat!(
        "-- @bound 4\n",
        "-- @law unique(order_id)\n",
        "-- @law not_null(order_id)\n",
        "-- @law preserves_sum(orders.amount -> total_amount)\n",
        "SELECT o.order_id, o.amount AS total_amount, COUNT(p.payment_id) AS payment_count\n",
        "FROM orders o\n",
        "LEFT JOIN payments p ON o.order_id = p.order_id\n",
        "GROUP BY o.order_id, o.amount",
    );

    let directives: QueryDirectives = parse_sql_directives(sql).expect("directives should parse");
    assert_eq!(directives.bound_override.map(|(bound, _)| bound.get()), Some(4));
    assert_eq!(directives.laws.len(), 3);
    assert_spanned_laws_in_bounds(sql, &directives.laws);

    let prepared: PreparedQuery = prepare_query(sql, &schema, None).expect("query should prepare");
    insta::assert_snapshot!(format!("{}", prepared.plan));
    assert_eq!(prepared.spec.max_bound.get(), 4);
    assert_eq!(&prepared.spec.catalog, schema.catalog());
    assert_eq!(prepared.spec.axioms.as_slice(), schema.axioms());
    let labels: Vec<&str> =
        prepared.spec.laws.iter().map(|claim| claim.label.text.as_str()).collect();
    assert_eq!(
        labels,
        [
            "unique(order_id)",
            "not_null(order_id)",
            "preserves_sum(public.orders.amount -> total_amount)",
        ]
    );
    assert_eq!(
        schema_summary(&prepared.output_schema.columns),
        vec![
            ("order_id", SqlType::Int, false),
            ("total_amount", SqlType::Int, false),
            ("payment_count", SqlType::Int, false),
        ]
    );

    let cli_bound = VerificationBound::new(6).expect("non-zero bound");
    let overridden =
        prepare_query(sql, &schema, Some(cli_bound)).expect("cli override should prepare");
    assert_eq!(overridden.spec.max_bound.get(), 6);
}

#[test]
fn parenthesized_aliased_aggregate_uses_explicit_item_alias() {
    let lowered = lower_ok("SELECT (SUM(amount)) AS total FROM orders");
    assert_eq!(
        format!("{}", lowered.plan),
        "Project [total AS total]\n  Aggregate [aggs: SUM(amount) AS total]\n    Scan public.orders"
    );
    assert_eq!(schema_summary(&lowered.output_schema.columns), vec![("total", SqlType::Int, true)]);
}

const CTE_PLAN_CASES: [(&str, &str); 12] = [
    (
        "snapshot_cte_single",
        "WITH big AS (SELECT order_id, amount FROM orders WHERE amount > 100) \
         SELECT order_id, amount FROM big WHERE amount < 500",
    ),
    (
        "snapshot_cte_chained_second_reads_first",
        "WITH big AS (SELECT order_id, customer_id, amount FROM orders WHERE amount > 100), \
         big_known AS (SELECT order_id, customer_id FROM big WHERE customer_id IS NOT NULL) \
         SELECT order_id, customer_id FROM big_known",
    ),
    (
        "snapshot_left_join_onto_cte_with_null_literal_and_nullable_columns",
        "WITH open_orders AS (SELECT order_id, customer_id, note, NULL AS memo FROM orders) \
         SELECT c.name, oo.order_id, oo.note, oo.memo \
         FROM customers c LEFT JOIN open_orders oo ON c.customer_id = oo.customer_id",
    ),
    (
        "snapshot_cte_self_join_with_two_aliases",
        "WITH big AS (SELECT order_id, customer_id FROM orders WHERE amount > 100) \
         SELECT a.order_id AS first_id, b.order_id AS second_id \
         FROM big a INNER JOIN big b \
         ON a.customer_id = b.customer_id AND a.order_id <> b.order_id",
    ),
    (
        "snapshot_cte_with_group_by_aggregate_body",
        "WITH totals AS (SELECT order_id, SUM(amount) AS total, COUNT(*) AS cnt \
         FROM payments GROUP BY order_id) \
         SELECT o.order_id, t.total, t.cnt \
         FROM orders o LEFT JOIN totals t ON o.order_id = t.order_id",
    ),
    (
        "snapshot_cte_with_distinct_body",
        "WITH buyers AS (SELECT DISTINCT customer_id FROM orders) \
         SELECT c.name FROM customers c INNER JOIN buyers b ON c.customer_id = b.customer_id",
    ),
    (
        "snapshot_cte_star_wildcard",
        "WITH paid AS (SELECT order_id, amount AS paid_amount FROM payments) \
         SELECT * FROM paid",
    ),
    (
        "snapshot_cte_qualified_wildcard_with_left_join",
        "WITH paid AS (SELECT order_id, amount AS paid_amount FROM payments) \
         SELECT o.note, p.* FROM orders o LEFT JOIN paid p ON o.order_id = p.order_id",
    ),
    (
        "snapshot_cte_shadows_catalog_table",
        "WITH orders AS (SELECT payment_id, amount FROM payments) SELECT * FROM orders",
    ),
    (
        "snapshot_cte_body_naming_itself_reads_the_catalog_table",
        "WITH orders AS (SELECT order_id FROM orders WHERE amount > 0) \
         SELECT order_id FROM orders",
    ),
    (
        "snapshot_nested_with_inside_cte_body_sees_outer_cte",
        "WITH big AS (SELECT order_id FROM orders WHERE amount > 100), \
         summary AS (\
           WITH big_paid AS (SELECT b.order_id, p.payment_id FROM big b \
             INNER JOIN payments p ON b.order_id = p.order_id) \
           SELECT order_id, COUNT(payment_id) AS paid_cnt FROM big_paid GROUP BY order_id) \
         SELECT order_id, paid_cnt FROM summary",
    ),
    (
        "snapshot_nested_with_may_shadow_an_outer_cte",
        "WITH r AS (SELECT order_id FROM orders), \
         s AS (WITH r AS (SELECT payment_id FROM payments) SELECT payment_id FROM r) \
         SELECT payment_id FROM s",
    ),
];

#[test]
fn snapshot_cte_plans_and_output_schemas() {
    for (name, sql) in CTE_PLAN_CASES {
        let lowered = lower_ok(sql);
        let schema = schema_summary(&lowered.output_schema.columns);
        insta::assert_snapshot!(name, format!("{sql}\n\n{}\n\n{schema:?}", lowered.plan));
    }
}

#[test]
fn cte_materialized_hints_do_not_change_the_plan() {
    let sql_with_hint = |hint: &str| {
        format!(
            "WITH big AS {hint} (SELECT order_id FROM orders WHERE amount > 100) \
             SELECT order_id FROM big"
        )
    };
    let plain = lower_ok(&sql_with_hint(""));
    assert_eq!(lower_ok(&sql_with_hint("MATERIALIZED")), plain);
    assert_eq!(lower_ok(&sql_with_hint("NOT MATERIALIZED")), plain);
}

#[test]
fn snapshot_cte_joined_to_base_table_sharing_column_name() {
    let schema = parse_schema_toml(SHARED_ID_SCHEMA_TOML).expect("shared-id schema should parse");
    let sql = "WITH r AS (SELECT id, customer_id FROM orders WHERE amount > 0) \
               SELECT r.id AS cte_id, o.id AS base_id, o.amount \
               FROM r INNER JOIN orders o ON r.id = o.id";
    let lowered =
        parse_and_lower_sql(sql, schema.catalog(), schema.session()).expect("query should lower");
    insta::assert_snapshot!(format!("{}", lowered.plan));
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        vec![
            ("cte_id", SqlType::Int, false),
            ("base_id", SqlType::Int, false),
            ("amount", SqlType::Int, false),
        ]
    );

    let ambiguous =
        "WITH r AS (SELECT id FROM orders) SELECT id FROM r INNER JOIN orders o ON r.id = o.id";
    let err = parse_and_lower_sql(ambiguous, schema.catalog(), schema.session())
        .expect_err("bare id is ambiguous");
    let FrontendError::Ir { source, .. } = err else {
        panic!("expected Ir, got {err:?}");
    };
    assert_eq!(source, IrError::AmbiguousColumn(ColumnName::new("id")));
}

#[test]
fn snapshot_prepare_query_with_laws_over_cte_output_columns() {
    let sql = concat!(
        "-- @law unique(order_id)\n",
        "-- @law not_null(order_id)\n",
        "-- @law preserves_sum(payments.amount -> total)\n",
        "WITH totals AS (\n",
        "  SELECT order_id, SUM(amount) AS total FROM payments GROUP BY order_id\n",
        ")\n",
        "SELECT t.order_id, t.total FROM totals t",
    );
    let prepared = prepare_query(sql, &sample_schema(), None).expect("query should prepare");
    insta::assert_snapshot!(format!("{}", prepared.plan));
    assert_eq!(prepared.spec.laws.len(), 3);
    assert_eq!(
        schema_summary(&prepared.output_schema.columns),
        vec![("order_id", SqlType::Int, false), ("total", SqlType::Int, true)]
    );
}

#[test]
fn rejects_recursive_and_column_list_ctes_at_their_declaration() {
    let recursive = "WITH RECURSIVE r AS (SELECT order_id FROM orders) SELECT order_id FROM r";
    let span = assert_unsupported_with_span(recursive);
    assert!(span_text(recursive, span).starts_with("WITH RECURSIVE"));

    let column_list = "WITH r(id) AS (SELECT order_id FROM orders) SELECT id FROM r";
    let span = assert_unsupported_with_span(column_list);
    assert!(span_text(column_list, span).starts_with("r(id"));
}

#[test]
fn rejects_out_of_scope_and_duplicate_cte_names() {
    let duplicate = "WITH r AS (SELECT order_id FROM orders), r AS (SELECT order_id FROM ghost) \
                     SELECT order_id FROM r";
    let (source, span) = lower_ir_err(duplicate);
    assert_eq!(
        source,
        IrError::DuplicateTableScope(TableQualifier::unqualified(RelationName::new("r")))
    );
    assert_eq!(Some(span.offset), duplicate.find("r AS (SELECT order_id FROM ghost"));

    let unknown_tables = [
        ("ghost", "WITH ghost AS (SELECT order_id FROM ghost) SELECT order_id FROM ghost"),
        (
            "b",
            "WITH a AS (SELECT order_id FROM b), b AS (SELECT order_id FROM orders) \
             SELECT order_id FROM a",
        ),
        (
            "inner_cte",
            "WITH s AS (WITH inner_cte AS (SELECT order_id FROM orders) \
             SELECT order_id FROM inner_cte) SELECT order_id FROM inner_cte",
        ),
    ];
    for (table, sql) in unknown_tables {
        let (source, span) = lower_ir_err(sql);
        assert_eq!(
            source,
            IrError::UnknownTable(TableQualifier::unqualified(RelationName::new(table))),
            "{sql}"
        );
        assert_eq!(span_text(sql, span), table, "{sql}");
    }
}

#[test]
fn rejects_unsupported_clause_inside_cte_body_with_span() {
    let cases = [
        "WITH r AS (SELECT order_id FROM orders ORDER BY order_id LIMIT 1) SELECT order_id FROM r",
        "WITH r AS (SELECT customer_id, COUNT(*) AS cnt FROM orders GROUP BY customer_id \
         HAVING COUNT(*) > 1) SELECT customer_id FROM r",
        "WITH r AS (SELECT order_id FROM orders UNION SELECT order_id FROM payments) \
         SELECT order_id FROM r",
        "WITH r AS (SELECT o.order_id FROM orders o CROSS JOIN payments p) SELECT order_id FROM r",
    ];
    for sql in cases {
        let span = assert_unsupported_with_span(sql);
        let body_start = sql.find('(').expect("CTE body opens a parenthesis");
        let body_end = sql.find(") SELECT").expect("CTE body closes before outer SELECT");
        assert!(
            span.offset > body_start && span.offset + span.len <= body_end,
            "span {span:?} outside CTE body for `{sql}`"
        );
    }
}

#[test]
fn rejects_having_clause() {
    assert_unsupported_with_span(
        "SELECT customer_id, COUNT(*) AS cnt FROM orders GROUP BY customer_id HAVING COUNT(*) > 1",
    );
}

#[test]
fn order_by_without_row_limit_keeps_the_unordered_plan() {
    let unordered = lower_ok("SELECT order_id, amount FROM orders WHERE amount > 0");
    for sql in [
        "SELECT order_id, amount FROM orders WHERE amount > 0 ORDER BY order_id",
        "SELECT order_id, amount FROM orders WHERE amount > 0 ORDER BY amount DESC, 1",
        "SELECT order_id, amount FROM orders WHERE amount > 0 ORDER BY note NULLS FIRST",
    ] {
        assert_eq!(lower_ok(sql), unordered, "{sql}");
    }
    let grouped = "SELECT customer_id, SUM(amount) AS total FROM orders GROUP BY customer_id";
    assert_eq!(lower_ok(&format!("{grouped} ORDER BY total")), lower_ok(grouped));
}

#[test]
fn rejects_order_by_with_a_row_limit() {
    for sql in [
        "SELECT order_id FROM orders ORDER BY order_id LIMIT 1",
        "SELECT order_id FROM orders ORDER BY order_id OFFSET 1",
        "SELECT order_id FROM orders ORDER BY order_id FETCH FIRST 1 ROWS ONLY",
    ] {
        assert_unsupported_with_span(sql);
    }
}

#[test]
fn rejects_limit_clause() {
    assert_unsupported_with_span("SELECT order_id FROM orders LIMIT 5");
}

#[test]
fn rejects_unsupported_join_kinds() {
    assert_unsupported_with_span(
        "SELECT o.order_id, p.payment_id FROM orders o RIGHT JOIN payments p ON o.order_id = p.order_id",
    );
    assert_unsupported_with_span(
        "SELECT o.order_id, p.payment_id FROM orders o FULL OUTER JOIN payments p ON o.order_id = p.order_id",
    );
    assert_unsupported_with_span(
        "SELECT o.order_id, p.payment_id FROM orders o CROSS JOIN payments p",
    );
}

#[test]
fn rejects_natural_join() {
    assert_unsupported_with_span(
        "SELECT o.order_id, p.payment_id FROM orders o NATURAL JOIN payments p",
    );
}

#[test]
fn comma_separated_from_items_lower_to_inner_joins_on_true() {
    let cases = [
        (
            "SELECT o.order_id, p.payment_id FROM orders o, payments p \
             WHERE o.order_id = p.order_id",
            "SELECT o.order_id, p.payment_id FROM orders o JOIN payments p ON TRUE \
             WHERE o.order_id = p.order_id",
        ),
        (
            "SELECT o.order_id, c.name FROM orders o, payments p, customers c",
            "SELECT o.order_id, c.name FROM orders o JOIN payments p ON TRUE \
             JOIN customers c ON TRUE",
        ),
        (
            "SELECT order_id, name FROM orders, customers",
            "SELECT order_id, name FROM orders JOIN customers ON TRUE",
        ),
    ];
    for (comma, joined) in cases {
        assert_eq!(lower_ok(comma), lower_ok(joined), "{comma}");
    }
}

#[test]
fn comma_separated_item_keeps_its_own_join_chain() {
    let lowered = lower_ok(
        "SELECT c.name, o.order_id, p.payment_id FROM customers c, orders o \
         LEFT JOIN payments p ON p.order_id = o.order_id",
    );
    let RelationalExpression::Project { input, .. } = &lowered.plan else {
        panic!("expected a projection, got {:?}", lowered.plan);
    };
    let RelationalExpression::Join { kind: JoinKind::Inner, right, .. } = input.as_ref() else {
        panic!("expected the comma to become an inner join, got {input:?}");
    };
    assert!(
        matches!(right.as_ref(), RelationalExpression::Join { kind: JoinKind::Left, .. }),
        "expected the second item's LEFT JOIN to stay inside it, got {right:?}"
    );
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        [
            ("name", SqlType::Text, false),
            ("order_id", SqlType::Int, false),
            ("payment_id", SqlType::Int, true)
        ]
    );
}

#[test]
fn comma_separated_items_cannot_reuse_a_scope_or_see_each_other_in_on() {
    for (sql, scope) in [
        ("SELECT o.order_id FROM orders o, payments o", "o"),
        ("SELECT order_id FROM orders, orders", "orders"),
    ] {
        let (source, span) = lower_ir_err(sql);
        let IrError::DuplicateTableScope(name) = source else {
            panic!("expected DuplicateTableScope for `{sql}`, got {source:?}");
        };
        assert_eq!(name.name().as_str(), scope, "{sql}");
        assert!(span.offset > sql.find(',').expect("comma"), "span {span:?} for `{sql}`");
    }
    let sql = "SELECT o.order_id FROM orders o, payments p \
               JOIN customers c ON c.customer_id = o.customer_id";
    let (source, _) = lower_ir_err(sql);
    let IrError::UnknownColumn(column) = source else {
        panic!("expected UnknownColumn, got {source:?}");
    };
    assert_eq!(column.to_string(), "o.customer_id");
}

#[test]
fn rejects_window_function_over() {
    let cases = [
        "SELECT order_id, SUM(amount) OVER () AS running_total FROM orders",
        "SELECT *, SUM(amount) OVER () AS running_total FROM orders",
        "SELECT SUM(amount) OVER () FROM orders",
    ];
    for sql in cases {
        let err = lower_err(sql);
        let FrontendError::UnsupportedConstruct { construct, span } = err else {
            panic!("expected UnsupportedConstruct for `{sql}`, got {err:?}");
        };
        assert!(construct.contains("window function"), "unexpected construct `{construct}`");
        let text_span = span.expect("expected non-empty span for window function");
        assert_span_in_bounds(sql, text_span);
        assert!(
            sql[text_span.offset..text_span.offset + text_span.len].starts_with("SUM(amount"),
            "expected span to point at window function, got `{}`",
            &sql[text_span.offset..text_span.offset + text_span.len]
        );
    }
}

#[test]
fn rejects_unsupported_functions_uniformly_in_select_and_row_clauses() {
    let select_cases = [
        "SELECT order_id, LOWER(note) AS lower_note FROM orders",
        "SELECT order_id, LOWER(note) AS lower_note FROM orders GROUP BY order_id",
    ];
    for sql in select_cases {
        let err = lower_err(sql);
        let FrontendError::UnsupportedConstruct { construct, span } = err else {
            panic!("expected UnsupportedConstruct for `{sql}`, got {err:?}");
        };
        assert_eq!(construct, "function `LOWER` (only COUNT and SUM are supported)");
        let text_span = span.expect("expected non-empty span for unsupported function");
        assert_span_in_bounds(sql, text_span);
        assert!(
            sql[text_span.offset..text_span.offset + text_span.len].starts_with("LOWER(note"),
            "expected span to point at LOWER(note), got `{}`",
            &sql[text_span.offset..text_span.offset + text_span.len]
        );
    }

    let row_cases = [
        "SELECT order_id FROM orders WHERE LOWER(note) = 'x'",
        "SELECT o.order_id FROM orders o LEFT JOIN payments p ON COUNT(*) > 0",
    ];
    for sql in row_cases {
        let err = lower_err(sql);
        let FrontendError::UnsupportedConstruct { construct, span } = err else {
            panic!("expected UnsupportedConstruct for `{sql}`, got {err:?}");
        };
        assert!(construct.contains("outside SELECT"), "unexpected construct `{construct}`");
        let text_span = span.expect("expected non-empty span for function outside SELECT");
        assert_span_in_bounds(sql, text_span);
    }
}

#[test]
fn rejects_distinct_aggregates_and_filter_clause() {
    assert_unsupported_with_span("SELECT SUM(DISTINCT amount) AS total FROM orders");
    assert_unsupported_with_span("SELECT SUM(DISTINCT amount) FROM orders");
    assert_unsupported_with_span("SELECT COUNT(DISTINCT customer_id) AS cnt FROM orders");
    assert_unsupported_with_span("SELECT COUNT(DISTINCT customer_id) FROM orders");
    assert_unsupported_with_span("SELECT COUNT(ALL customer_id) AS cnt FROM orders");
    assert_unsupported_with_span(
        "SELECT COUNT(*) FILTER (WHERE amount > 0) AS positive_cnt FROM orders",
    );
}

#[test]
fn rejects_nested_and_compound_aggregate_arguments() {
    assert_unsupported_with_span("SELECT SUM(COUNT(amount)) AS nested FROM orders");
    assert_unsupported_with_span("SELECT SUM(amount + 1) AS compound FROM orders");
    assert_unsupported_with_span("SELECT COUNT(amount + 1) AS compound FROM orders");
}

#[test]
fn rejects_union_query() {
    assert_unsupported_with_span("SELECT order_id FROM orders UNION SELECT order_id FROM payments");
}

#[test]
fn subquery_in_from_lowers_like_a_cte_of_the_same_name() {
    let cases = [
        (
            "SELECT sub.order_id FROM (SELECT order_id FROM orders WHERE amount > 0) sub",
            "WITH sub AS (SELECT order_id FROM orders WHERE amount > 0) \
             SELECT sub.order_id FROM sub",
        ),
        (
            "SELECT t.customer_id, t.total FROM (SELECT customer_id, SUM(amount) AS total \
             FROM orders GROUP BY customer_id) AS t WHERE t.total > 10",
            "WITH t AS (SELECT customer_id, SUM(amount) AS total FROM orders \
             GROUP BY customer_id) SELECT t.customer_id, t.total FROM t WHERE t.total > 10",
        ),
        (
            "WITH paid AS (SELECT DISTINCT order_id FROM payments) \
             SELECT s.order_id FROM (SELECT paid.order_id FROM paid) s",
            "WITH paid AS (SELECT DISTINCT order_id FROM payments), \
             s AS (SELECT paid.order_id FROM paid) SELECT s.order_id FROM s",
        ),
    ];
    for (derived, cte) in cases {
        let lowered = lower_ok(derived);
        assert_eq!(lowered, lower_ok(cte), "{derived}");
    }
}

#[test]
fn subquery_in_from_joins_and_shadows_like_any_from_item() {
    let lowered = lower_ok(
        "SELECT o.order_id, s.paid FROM orders o \
         LEFT JOIN (SELECT order_id, COUNT(*) AS paid FROM payments GROUP BY order_id) s \
         ON s.order_id = o.order_id",
    );
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        [("order_id", SqlType::Int, false), ("paid", SqlType::Int, true)]
    );
    let sql = "SELECT orders.order_id FROM (SELECT order_id FROM payments) orders";
    assert_eq!(
        lower_ok(sql),
        lower_ok(
            "WITH orders AS (SELECT order_id FROM payments) SELECT orders.order_id FROM orders"
        )
    );
}

#[test]
fn rejects_subquery_in_from_without_alias_lateral_or_sibling_reference() {
    for (sql, construct) in [
        ("SELECT order_id FROM (SELECT order_id FROM orders)", "subquery in FROM without an alias"),
        (
            "SELECT o.order_id FROM orders o JOIN LATERAL \
             (SELECT p.payment_id FROM payments p WHERE p.order_id = o.order_id) s ON TRUE",
            "LATERAL subquery",
        ),
    ] {
        let err = lower_err(sql);
        let FrontendError::UnsupportedConstruct { construct: actual, span } = err else {
            panic!("expected UnsupportedConstruct for `{sql}`, got {err:?}");
        };
        assert_eq!(actual, construct, "{sql}");
        assert_span_in_bounds(sql, span.expect("span"));
    }
    let sql = "SELECT o.order_id FROM orders o, (SELECT o.amount FROM payments p) s";
    let (source, _) = lower_ir_err(sql);
    let IrError::UnknownColumn(column) = source else {
        panic!("expected UnknownColumn, got {source:?}");
    };
    assert_eq!(column.to_string(), "o.amount");
    let sql = "SELECT s.order_id FROM orders s, (SELECT order_id FROM payments) s";
    let (source, _) = lower_ir_err(sql);
    assert!(matches!(source, IrError::DuplicateTableScope(_)), "got {source:?}");
}

#[test]
fn in_list_lowers_to_an_or_of_equalities() {
    let cases = [
        (
            "SELECT order_id FROM orders WHERE order_id IN (1, 2, 3)",
            "SELECT order_id FROM orders WHERE order_id = 1 OR order_id = 2 OR order_id = 3",
        ),
        (
            "SELECT order_id FROM orders WHERE customer_id NOT IN (1, NULL)",
            "SELECT order_id FROM orders WHERE NOT (customer_id = 1 OR customer_id = NULL)",
        ),
        (
            "SELECT order_id FROM orders WHERE note IN ('a')",
            "SELECT order_id FROM orders WHERE note = 'a'",
        ),
        (
            "SELECT o.order_id FROM orders o JOIN payments p ON p.order_id IN (o.order_id, 0)",
            "SELECT o.order_id FROM orders o JOIN payments p \
             ON p.order_id = o.order_id OR p.order_id = 0",
        ),
    ];
    for (in_list, expanded) in cases {
        assert_eq!(lower_ok(in_list), lower_ok(expanded), "{in_list}");
    }
}

#[test]
fn rejects_in_list_item_of_another_type() {
    let sql = "SELECT order_id FROM orders WHERE order_id IN (1, TRUE)";
    let (source, _) = lower_ir_err(sql);
    assert!(matches!(source, IrError::TypeMismatch { .. }), "got {source:?}");
}

#[test]
fn rejects_subqueries_in_where() {
    assert_unsupported_with_span(
        "SELECT order_id FROM orders WHERE amount > (SELECT SUM(amount) AS total FROM payments)",
    );
    assert_unsupported_with_span(
        "SELECT order_id FROM orders WHERE order_id IN (SELECT order_id FROM payments)",
    );
}

#[test]
fn rejects_missing_alias_for_aggregate_and_expression() {
    assert_missing_alias_with_span("SELECT SUM(amount) FROM orders");
    assert_missing_alias_with_span("SELECT amount + 1 FROM orders");
}

#[test]
fn rejects_ambiguous_unqualified_column() {
    let sql = "SELECT order_id FROM orders o LEFT JOIN payments p ON o.order_id = p.order_id";
    let err = lower_err(sql);
    let FrontendError::Ir { source, span } = err else {
        panic!("expected Ir, got {err:?}");
    };
    assert_eq!(source, IrError::AmbiguousColumn(ColumnName::new("order_id")));
    if let Some(text_span) = span {
        assert_span_in_bounds(sql, text_span);
    }
}

#[test]
fn rejects_multiple_statements() {
    let sql = "SELECT order_id FROM orders; SELECT payment_id FROM payments";
    let err = lower_err(sql);
    let FrontendError::MultipleStatements { count, span } = err else {
        panic!("expected MultipleStatements, got {err:?}");
    };
    assert_eq!(count, 2);
    let text_span = span.expect("expected non-empty span for extra statement");
    assert!(text_span.len > 0);
    assert_span_in_bounds(sql, text_span);
}

#[test]
fn rejects_empty_query() {
    for sql in ["", "   \n\t  ", "-- comment only\n"] {
        let err = lower_err(sql);
        assert_eq!(err, FrontendError::EmptyQuery);
    }
}

#[test]
fn rejects_non_select_delete_statement() {
    assert_unsupported_with_span("DELETE FROM orders WHERE order_id = 1");
}

#[test]
fn rejects_ungrouped_column_in_aggregate_select() {
    assert_unsupported_with_span(
        "SELECT customer_id, SUM(amount) AS total FROM orders GROUP BY order_id",
    );
    assert_unsupported_with_span("SELECT order_id, COUNT(*) AS cnt FROM orders");
}

#[test]
fn lowers_decimal_literals_as_numeric() {
    let compared = lower_ok("SELECT order_id FROM orders WHERE amount > 1.5");
    assert_eq!(
        format!("{}", compared.plan),
        "Project [order_id AS order_id]\n  Filter [amount > NUMERIC '1.5']\n    Scan public.orders"
    );

    let projected = lower_ok("SELECT 1.5 AS ratio FROM orders");
    assert_eq!(
        format!("{}", projected.plan),
        "Project [NUMERIC '1.5' AS ratio]\n  Scan public.orders"
    );
    assert_eq!(
        schema_summary(&projected.output_schema.columns),
        vec![("ratio", SqlType::Numeric, false)]
    );

    let scientific = lower_ok("SELECT 1e5 AS sci FROM orders");
    assert_eq!(
        format!("{}", scientific.plan),
        "Project [NUMERIC '100000' AS sci]\n  Scan public.orders"
    );
}

#[test]
fn rejects_long_suffix_and_non_decimal_literals() {
    assert_unsupported_with_span("SELECT 1L AS long_lit FROM orders");

    let hex_sql = "SELECT 0x1E AS hex_val FROM orders";
    let FrontendError::UnsupportedConstruct { construct, .. } = lower_err(hex_sql) else {
        panic!("expected UnsupportedConstruct for hex literal");
    };
    assert!(construct.contains("non-decimal"), "unexpected construct `{construct}`");
}

#[test]
fn lowers_identifier_casing_group_by_without_aggs_and_alias_collision() {
    let folded = lower_ok("SELECT ORDER_ID, AMOUNT FROM ORDERS WHERE AMOUNT != 0");
    assert_eq!(
        schema_summary(&folded.output_schema.columns),
        vec![("order_id", SqlType::Int, false), ("amount", SqlType::Int, false)]
    );

    let grouped_only = lower_ok("SELECT customer_id FROM orders GROUP BY customer_id");
    assert_eq!(
        format!("{}", grouped_only.plan),
        "Project [customer_id AS customer_id]\n  Aggregate [group_by: customer_id]\n    Scan public.orders"
    );

    let colliding = lower_ok(
        "SELECT o.order_id AS oid, SUM(p.amount) AS order_id \
         FROM orders o LEFT JOIN payments p ON o.order_id = p.order_id \
         GROUP BY o.order_id",
    );
    assert_eq!(
        format!("{}", colliding.plan),
        "Project [o.order_id AS oid, __agg_0 AS order_id]\n  \
         Aggregate [group_by: o.order_id; aggs: SUM(p.amount) AS __agg_0]\n    \
         Join [LEFT ON o.order_id = p.order_id]\n      Scan public.orders AS o\n      Scan public.payments AS p"
    );

    let cased_schema = parse_schema_toml(
        "[[tables]]\nname = \"Orders\"\ncolumns = [{ name = \"OrderId\", type = \"int\", nullable = false }]\n",
    )
    .expect("cased schema should parse");
    let quoted = parse_and_lower_sql(
        r#"SELECT "OrderId" FROM "Orders""#,
        cased_schema.catalog(),
        cased_schema.session(),
    )
    .expect("quoted identifiers should preserve exact case");
    assert_eq!(
        schema_summary(&quoted.output_schema.columns),
        vec![("OrderId", SqlType::Int, false)]
    );

    let qualified = lower_ok("SELECT public.orders.order_id FROM public.orders");
    assert_eq!(
        schema_summary(&qualified.output_schema.columns),
        vec![("order_id", SqlType::Int, false)]
    );

    let four_part = "SELECT a.b.c.d FROM orders";
    assert_eq!(span_text(four_part, assert_unsupported_with_span(four_part)), "a.b.c.d");

    let catalog_qualified = "SELECT order_id FROM db.public.orders";
    assert_eq!(
        span_text(catalog_qualified, assert_unsupported_with_span(catalog_qualified)),
        "db.public.orders"
    );
}

#[test]
fn rejects_unaliased_self_join_duplicate_table_scope() {
    let sql = "SELECT order_id FROM orders LEFT JOIN orders ON orders.order_id = orders.order_id";
    let err = lower_err(sql);
    let FrontendError::Ir { source, span } = err else {
        panic!("expected Ir, got {err:?}");
    };
    assert_eq!(source, IrError::DuplicateTableScope(TableName::public("orders").qualifier()));
    let text_span = span.expect("expected span on duplicate table scope");
    assert_span_in_bounds(sql, text_span);
}

#[test]
fn lowers_integer_literals_beyond_bigint_as_numeric() {
    let cases = [
        ("SELECT order_id FROM orders WHERE amount > 9223372036854775808", "9223372036854775808"),
        ("SELECT order_id FROM orders WHERE amount > -9223372036854775809", "-9223372036854775809"),
    ];
    for (sql, value) in cases {
        let lowered = lower_ok(sql);
        assert_eq!(
            format!("{}", lowered.plan),
            format!(
                "Project [order_id AS order_id]\n  Filter [amount > NUMERIC '{value}']\n    \
                 Scan public.orders"
            ),
            "`{sql}`"
        );
    }
}

#[test]
fn rejects_wildcard_in_aggregate_query() {
    assert_unsupported_with_span("SELECT *, COUNT(*) AS cnt FROM orders");
    assert_unsupported_with_span(
        "SELECT o.*, SUM(p.amount) AS total FROM orders o \
         LEFT JOIN payments p ON o.order_id = p.order_id GROUP BY o.order_id",
    );

    let ghost_sql = "SELECT ghost.*, COUNT(*) AS cnt FROM orders";
    let FrontendError::UnsupportedConstruct { construct, span } = lower_err(ghost_sql) else {
        panic!("expected UnsupportedConstruct for `{ghost_sql}`");
    };
    assert_eq!(construct, "wildcard in aggregate query");
    let text_span = span.expect("expected span on wildcard in aggregate query");
    assert_eq!(&ghost_sql[text_span.offset..text_span.offset + text_span.len], "ghost.*");
}

#[test]
fn rejects_unknown_table_in_qualified_wildcard() {
    let sql = "SELECT ghost.* FROM orders";
    let err = lower_err(sql);
    let FrontendError::Ir { source, span } = err else {
        panic!("expected Ir, got {err:?}");
    };
    assert_eq!(
        source,
        IrError::UnknownTable(TableQualifier::unqualified(RelationName::new("ghost")))
    );
    let text_span = span.expect("expected non-empty span for unknown table wildcard");
    assert!(text_span.len > 0);
    assert_span_in_bounds(sql, text_span);
}
const SHARED_ID_SCHEMA_TOML: &str = r#"
[[tables]]
name = "orders"
columns = [
  { name = "id", type = "int", nullable = false },
  { name = "customer_id", type = "int", nullable = true },
  { name = "amount", type = "int", nullable = false },
]

[[tables]]
name = "customers"
columns = [
  { name = "id", type = "int", nullable = false },
]
"#;

#[test]
fn lowers_group_by_qualified_columns_sharing_bare_name_with_distinct_aliases() {
    let schema = parse_schema_toml(SHARED_ID_SCHEMA_TOML).expect("shared-id schema should parse");
    let sql = "SELECT o.id AS order_id, c.id AS customer_id, \
               COUNT(*) AS row_count, SUM(o.amount) AS total_amount \
               FROM orders o \
               LEFT JOIN customers c ON o.customer_id = c.id \
               GROUP BY o.id, c.id";
    let lowered = parse_and_lower_sql(sql, schema.catalog(), schema.session())
        .expect("query should parse and lower");

    let qref = |t: &str, c: &str| ColumnRef::qualified(RelationName::new(t), ColumnName::new(c));
    let uref = |c: &str| ColumnRef::unqualified(ColumnName::new(c));
    let item = |col_ref: ColumnRef, alias: &str| ProjectionItem {
        expr: ScalarExpression::Column(col_ref),
        alias: ColumnName::new(alias),
    };

    let RelationalExpression::Project { input, items } = &lowered.plan else {
        panic!("expected Project root, got {:?}", lowered.plan);
    };
    let RelationalExpression::Aggregate { input: agg_input, group_by, aggregates } = input.as_ref()
    else {
        panic!("expected Aggregate under Project, got {input:?}");
    };
    assert!(matches!(agg_input.as_ref(), RelationalExpression::Join { kind: JoinKind::Left, .. }));
    assert_eq!(group_by, &[qref("o", "id"), qref("c", "id")]);
    assert_eq!(
        aggregates,
        &[
            AggregateExpression { op: AggOp::CountStar, alias: ColumnName::new("row_count") },
            AggregateExpression {
                op: AggOp::Sum(qref("o", "amount")),
                alias: ColumnName::new("total_amount"),
            },
        ]
    );
    assert_eq!(
        items,
        &[
            item(qref("o", "id"), "order_id"),
            item(qref("c", "id"), "customer_id"),
            item(uref("row_count"), "row_count"),
            item(uref("total_amount"), "total_amount"),
        ]
    );
    assert_eq!(
        schema_summary(&lowered.output_schema.columns),
        vec![
            ("order_id", SqlType::Int, false),
            ("customer_id", SqlType::Int, true),
            ("row_count", SqlType::Int, false),
            ("total_amount", SqlType::Int, true),
        ]
    );
}

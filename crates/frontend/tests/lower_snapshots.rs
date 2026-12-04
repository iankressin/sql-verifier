use sqlparser::tokenizer::{Location, Span};
use sqlws_frontend::span::from_sqlparser_span;
use sqlws_frontend::{
    ErrorSource, FrontendError, LoweredQuery, PreparedQuery, QueryDirectives, SchemaSpec,
    SpannedLaw, TextSpan, parse_and_lower_sql, parse_schema_toml, parse_sql_directives,
    prepare_query,
};
use sqlws_ir::{
    AggOp, AggregateExpression, ColumnName, ColumnRef, IrError, JoinKind, Law, OutputColumn,
    ProjectionItem, RelationalExpression, ScalarExpression, SqlType, TableName,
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

#[cfg(test)]
fn sample_schema() -> SchemaSpec {
    parse_schema_toml(SAMPLE_SCHEMA_TOML).expect("sample schema should parse")
}

#[cfg(test)]
fn lower_ok(sql: &str) -> LoweredQuery {
    let schema = sample_schema();
    parse_and_lower_sql(sql, &schema.catalog).expect("query should parse and lower")
}

#[cfg(test)]
fn lower_err(sql: &str) -> FrontendError {
    let schema = sample_schema();
    parse_and_lower_sql(sql, &schema.catalog).expect_err("query should fail lowering")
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

#[cfg(test)]
fn assert_unsupported_with_span(sql: &str) {
    let err = lower_err(sql);
    assert_eq!(err.error_source(), ErrorSource::Query);
    let FrontendError::UnsupportedConstruct { span, .. } = err else {
        panic!("expected UnsupportedConstruct for `{sql}`, got {err:?}");
    };
    let text_span = span.expect("expected non-empty span for unsupported construct");
    assert!(text_span.len > 0, "expected non-zero span length for `{sql}`");
    assert_span_in_bounds(sql, text_span);
}

#[cfg(test)]
fn assert_missing_alias_with_span(sql: &str) {
    let err = lower_err(sql);
    assert_eq!(err.error_source(), ErrorSource::Query);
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
    assert_eq!(directives.bound_override.map(|(bound, _)| bound), Some(4));
    assert_eq!(directives.laws.len(), 3);
    assert_spanned_laws_in_bounds(sql, &directives.laws);

    let prepared: PreparedQuery = prepare_query(sql, &schema, None).expect("query should prepare");
    insta::assert_snapshot!(format!("{}", prepared.plan));
    assert_eq!(prepared.spec.max_bound.get(), 4);
    assert_eq!(prepared.spec.catalog, schema.catalog);
    assert_eq!(prepared.spec.axioms, schema.axioms);
    assert_eq!(
        prepared.spec.laws,
        vec![
            Law::Unique { columns: vec![ColumnName::new("order_id")], nulls_distinct: false },
            Law::NotNull { column: ColumnName::new("order_id") },
            Law::PreservesSum {
                input_table: TableName::new("orders"),
                input_column: ColumnName::new("amount"),
                output_column: ColumnName::new("total_amount"),
            },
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

    let overridden = prepare_query(sql, &schema, Some(6)).expect("cli override should prepare");
    assert_eq!(overridden.spec.max_bound.get(), 6);
}

#[test]
fn rejects_cte_with_clause() {
    assert_unsupported_with_span(
        "WITH recent AS (SELECT order_id FROM orders) SELECT order_id FROM recent",
    );
}

#[test]
fn rejects_having_clause() {
    assert_unsupported_with_span(
        "SELECT customer_id, COUNT(*) AS cnt FROM orders GROUP BY customer_id HAVING COUNT(*) > 1",
    );
}

#[test]
fn rejects_order_by_clause() {
    assert_unsupported_with_span("SELECT order_id FROM orders ORDER BY order_id");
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
fn rejects_join_using_natural_and_implicit_comma_join() {
    assert_unsupported_with_span(
        "SELECT o.order_id, p.payment_id FROM orders o INNER JOIN payments p USING (order_id)",
    );
    assert_unsupported_with_span(
        "SELECT o.order_id, p.payment_id FROM orders o NATURAL JOIN payments p",
    );
    assert_unsupported_with_span("SELECT o.order_id, p.payment_id FROM orders o, payments p");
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
fn rejects_unsupported_scalar_function_with_function_span() {
    let sql = "SELECT order_id, LOWER(note) AS lower_note FROM orders";
    let err = lower_err(sql);
    let FrontendError::UnsupportedConstruct { construct, span } = err else {
        panic!("expected UnsupportedConstruct for `{sql}`, got {err:?}");
    };
    assert!(construct.contains("LOWER"), "unexpected construct `{construct}`");
    let text_span = span.expect("expected non-empty span for unsupported function");
    assert_span_in_bounds(sql, text_span);
    assert!(
        sql[text_span.offset..text_span.offset + text_span.len].starts_with("LOWER(note"),
        "expected span to point at LOWER(note), got `{}`",
        &sql[text_span.offset..text_span.offset + text_span.len]
    );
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
fn rejects_subqueries_in_from_and_where() {
    assert_unsupported_with_span("SELECT sub.order_id FROM (SELECT order_id FROM orders) sub");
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
    assert_eq!(err.error_source(), ErrorSource::Query);
    let FrontendError::SpannedIr { source, span } = err else {
        panic!("expected SpannedIr, got {err:?}");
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
    assert_eq!(err.error_source(), ErrorSource::Query);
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
        assert_eq!(err.error_source(), ErrorSource::Query);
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
fn rejects_float_and_non_decimal_literals() {
    assert_unsupported_with_span("SELECT order_id FROM orders WHERE amount > 1.5");
    assert_unsupported_with_span("SELECT 1.5 AS ratio FROM orders");
    assert_unsupported_with_span("SELECT 1e5 AS sci FROM orders");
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
        "Project [customer_id AS customer_id]\n  Aggregate [group_by: customer_id]\n    Scan orders"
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
         Join [LEFT ON o.order_id = p.order_id]\n      Scan orders AS o\n      Scan payments AS p"
    );

    let cased_schema = parse_schema_toml(
        "[[tables]]\nname = \"Orders\"\ncolumns = [{ name = \"OrderId\", type = \"int\", nullable = false }]\n",
    )
    .expect("cased schema should parse");
    let quoted = parse_and_lower_sql(r#"SELECT "OrderId" FROM "Orders""#, &cased_schema.catalog)
        .expect("quoted identifiers should preserve exact case");
    assert_eq!(
        schema_summary(&quoted.output_schema.columns),
        vec![("OrderId", SqlType::Int, false)]
    );

    assert_unsupported_with_span("SELECT a.b.c FROM orders");
    assert_unsupported_with_span("SELECT order_id FROM public.orders");
}

#[test]
fn rejects_unaliased_self_join_duplicate_table_scope() {
    let sql = "SELECT order_id FROM orders LEFT JOIN orders ON orders.order_id = orders.order_id";
    let err = lower_err(sql);
    let FrontendError::SpannedIr { source, span } = err else {
        panic!("expected SpannedIr, got {err:?}");
    };
    assert_eq!(source, IrError::DuplicateTableScope(TableName::new("orders")));
    let text_span = span.expect("expected span on duplicate table scope");
    assert_span_in_bounds(sql, text_span);
}

#[test]
fn rejects_integer_literal_overflow() {
    let cases = [
        ("SELECT order_id FROM orders WHERE amount > 9223372036854775808", "9223372036854775808"),
        ("SELECT order_id FROM orders WHERE amount > -9223372036854775809", "9223372036854775809"),
    ];
    for (sql, digits) in cases {
        let err = lower_err(sql);
        assert_eq!(err.error_source(), ErrorSource::Query);
        let FrontendError::InvalidIntegerLiteral { raw, span } = err else {
            panic!("expected InvalidIntegerLiteral for `{sql}`, got {err:?}");
        };
        assert!(raw.contains(digits), "expected `{digits}` in raw `{raw}`");
        let text_span = span.expect("expected non-empty span for integer overflow");
        assert!(text_span.len > 0);
        assert_span_in_bounds(sql, text_span);
    }
}

#[test]
fn rejects_wildcard_in_aggregate_query() {
    assert_unsupported_with_span("SELECT *, COUNT(*) AS cnt FROM orders");
    assert_unsupported_with_span(
        "SELECT o.*, SUM(p.amount) AS total FROM orders o \
         LEFT JOIN payments p ON o.order_id = p.order_id GROUP BY o.order_id",
    );
}

#[test]
fn rejects_unknown_table_in_qualified_wildcard() {
    let sql = "SELECT ghost.* FROM orders";
    let err = lower_err(sql);
    assert_eq!(err.error_source(), ErrorSource::Query);
    let FrontendError::SpannedIr { source, span } = err else {
        panic!("expected SpannedIr, got {err:?}");
    };
    assert_eq!(source, IrError::UnknownTable(TableName::new("ghost")));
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
    let lowered = parse_and_lower_sql(sql, &schema.catalog).expect("query should parse and lower");

    let qref = |t: &str, c: &str| ColumnRef::qualified(TableName::new(t), ColumnName::new(c));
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

#[test]
fn from_sqlparser_span_handles_multiline_and_multibyte_utf8() {
    let sql = "SELECT note\nFROM orders\nWHERE note = 'café' AND amount > 0";

    let cafe_span = from_sqlparser_span(sql, Span::new(Location::new(3, 14), Location::new(3, 20)))
        .expect("utf8 literal span should resolve");
    assert_eq!(cafe_span, TextSpan { offset: 37, len: 7 });
    assert_eq!(&sql[cafe_span.offset..cafe_span.offset + cafe_span.len], "'café'");

    let amount_span =
        from_sqlparser_span(sql, Span::new(Location::new(3, 25), Location::new(3, 31)))
            .expect("identifier after multibyte char should resolve");
    assert_eq!(amount_span, TextSpan { offset: 49, len: 6 });
    assert_eq!(&sql[amount_span.offset..amount_span.offset + amount_span.len], "amount");

    let eof_span = from_sqlparser_span(sql, Span::new(Location::new(3, 34), Location::new(3, 35)))
        .expect("token at eof without trailing newline should resolve");
    assert_eq!(eof_span, TextSpan { offset: 58, len: 1 });
    assert_eq!(&sql[eof_span.offset..eof_span.offset + eof_span.len], "0");

    assert_eq!(from_sqlparser_span(sql, Span::empty()), None);
}

#[test]
fn from_sqlparser_span_handles_crlf_and_multiline_spans() {
    let sql = "SELECT order_id\r\nFROM orders\r\nWHERE note = 'café'\r\n";

    let orders_span =
        from_sqlparser_span(sql, Span::new(Location::new(2, 6), Location::new(2, 12)))
            .expect("crlf line 2 span should resolve");
    assert_eq!(orders_span, TextSpan { offset: 22, len: 6 });
    assert_eq!(&sql[orders_span.offset..orders_span.offset + orders_span.len], "orders");

    let cafe_span = from_sqlparser_span(sql, Span::new(Location::new(3, 14), Location::new(3, 20)))
        .expect("crlf line 3 utf8 span should resolve");
    assert_eq!(cafe_span, TextSpan { offset: 43, len: 7 });
    assert_eq!(&sql[cafe_span.offset..cafe_span.offset + cafe_span.len], "'café'");

    let multiline_span =
        from_sqlparser_span(sql, Span::new(Location::new(2, 6), Location::new(3, 20)))
            .expect("multiline crlf span should resolve");
    assert_eq!(multiline_span, TextSpan { offset: 22, len: 28 });
    assert_eq!(
        &sql[multiline_span.offset..multiline_span.offset + multiline_span.len],
        "orders\r\nWHERE note = 'café'"
    );
}

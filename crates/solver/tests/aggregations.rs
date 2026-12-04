//! Integration tests for `DISTINCT`, `GROUP BY`, aggregates (`SUM`, `COUNT`), and `PreservesSum`
//! validated against the `DuckDB` oracle.

pub mod oracle;

use std::collections::BTreeMap;

use oracle::{assert_bag_eq, execute_in_duckdb, verify_counterexample};
use sqlws_ir::{
    AggOp, AggregateExpression, Axiom, BinaryOp, Catalog, CellValue, ColumnDef, ColumnName,
    ColumnRef, Counterexample, JoinKind, Law, LawResult, Literal, ProjectionItem,
    RelationalExpression, Row, ScalarExpression, SqlType, TableInstance, TableName, TableSchema,
    VerificationBound, VerificationOutcome, VerificationSpec,
};
use sqlws_solver::{dump_smt2, verify};

const LEFT_JOIN_ORDERS_AMOUNT_SQL: &str = concat!(
    "SELECT o.order_id AS order_id, o.amount AS total_amount ",
    "FROM orders o ",
    "LEFT JOIN payments p ON o.order_id = p.order_id",
);

const INNER_JOIN_ORDERS_CUSTOMERS_AMOUNT_SQL: &str = concat!(
    "SELECT o.order_id AS order_id, o.amount AS total_amount ",
    "FROM orders o ",
    "INNER JOIN customers c ON o.customer_id = c.customer_id",
);

const DISTINCT_AMOUNT_SQL: &str = "SELECT DISTINCT amount AS total_amount FROM orders";

const UNGROUPED_SUM_COUNT_SQL: &str = "SELECT SUM(amount) AS total, COUNT(*) AS cnt FROM orders";

const UNGROUPED_COUNT_DIVERGENCE_SQL: &str = concat!(
    "SELECT NULL AS diff_marker, agg.all_rows AS all_rows, agg.non_null_rows AS non_null_rows ",
    "FROM (SELECT COUNT(*) AS all_rows, COUNT(note) AS non_null_rows FROM orders) AS agg ",
    "WHERE agg.all_rows - agg.non_null_rows > 0",
);

const GROUPED_COUNT_DIVERGENCE_SQL: &str = concat!(
    "SELECT customer_id, COUNT(*) AS all_rows, COUNT(note) AS non_null_rows, NULL AS diff_marker ",
    "FROM orders ",
    "GROUP BY customer_id ",
    "HAVING COUNT(*) > COUNT(note)",
);

const GROUP_BY_NULLABLE_KEY_SUM_SQL: &str =
    "SELECT customer_id, SUM(amount) AS total FROM orders GROUP BY customer_id";

const CHAINED_LEFT_JOIN_GROUP_BY_SUM_SQL: &str = concat!(
    "SELECT o.order_id AS order_id, SUM(o.amount) AS total_amount ",
    "FROM orders o ",
    "LEFT JOIN payments p ON o.order_id = p.order_id ",
    "GROUP BY o.order_id",
);

const GROUP_BY_QUALIFIED_SHARED_BARE_NAME_SQL: &str = concat!(
    "SELECT o.id AS order_id, c.id AS customer_id, ",
    "COUNT(*) AS row_count, SUM(o.amount) AS total_amount ",
    "FROM orders o ",
    "LEFT JOIN customers c ON o.customer_id = c.id ",
    "GROUP BY o.id, c.id",
);

fn not_null_col(name: &str, ty: SqlType) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable: false }
}

fn null_col(name: &str, ty: SqlType) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable: true }
}

#[cfg(test)]
fn bound(value: usize) -> VerificationBound {
    VerificationBound::new(value).expect("test bound must be non-zero")
}

fn table_schema(name: &str, columns: Vec<ColumnDef>) -> (TableName, TableSchema) {
    (TableName::new(name), TableSchema { columns })
}

fn catalog(tables: Vec<(TableName, TableSchema)>) -> Catalog {
    Catalog { tables: tables.into_iter().collect() }
}

#[cfg(test)]
fn cell<'a>(table: &'a TableInstance, row_idx: usize, column: &str) -> &'a CellValue {
    let col_idx = table
        .column_index(&ColumnName::new(column))
        .unwrap_or_else(|| panic!("missing column `{column}`"));
    &table.rows[row_idx].cells[col_idx]
}

fn scan(table: &str, alias: Option<&str>) -> RelationalExpression {
    RelationalExpression::Scan { table: TableName::new(table), alias: alias.map(TableName::new) }
}

fn qref(table: &str, column: &str) -> ColumnRef {
    ColumnRef::qualified(TableName::new(table), ColumnName::new(column))
}

fn uref(column: &str) -> ColumnRef {
    ColumnRef::unqualified(ColumnName::new(column))
}

fn qcol(table: &str, column: &str) -> ScalarExpression {
    ScalarExpression::Column(qref(table, column))
}

fn ucol(column: &str) -> ScalarExpression {
    ScalarExpression::Column(uref(column))
}

fn bin(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
}

fn proj_item(expr: ScalarExpression, alias: &str) -> ProjectionItem {
    ProjectionItem { expr, alias: ColumnName::new(alias) }
}

fn agg_item(op: AggOp, alias: &str) -> AggregateExpression {
    AggregateExpression { op, alias: ColumnName::new(alias) }
}

fn unique_axiom(table: &str, columns: &[&str], nulls_distinct: bool) -> Axiom {
    Axiom::Unique {
        table: TableName::new(table),
        columns: columns.iter().copied().map(ColumnName::new).collect(),
        nulls_distinct,
    }
}

fn not_null_axiom(table: &str, column: &str) -> Axiom {
    Axiom::NotNull { table: TableName::new(table), column: ColumnName::new(column) }
}

fn unique_law(columns: &[&str], nulls_distinct: bool) -> Law {
    Law::Unique { columns: columns.iter().copied().map(ColumnName::new).collect(), nulls_distinct }
}

fn not_null_law(column: &str) -> Law {
    Law::NotNull { column: ColumnName::new(column) }
}

fn preserves_sum_law(input_table: &str, input_column: &str, output_column: &str) -> Law {
    Law::PreservesSum {
        input_table: TableName::new(input_table),
        input_column: ColumnName::new(input_column),
        output_column: ColumnName::new(output_column),
    }
}

#[cfg(test)]
fn unwrap_single_violated(results: Vec<LawResult>, expected_law: &Law) -> Counterexample {
    assert_eq!(results.len(), 1);
    let result = results.into_iter().next().expect("single law result must exist");
    assert_eq!(&result.law, expected_law);
    match result.outcome {
        VerificationOutcome::Violated(cx) => cx,
        VerificationOutcome::ProvenUpToBound { bound } => {
            panic!("expected Violated, got ProvenUpToBound {{ bound: {bound} }}")
        }
    }
}

#[cfg(test)]
fn assert_single_proven(results: Vec<LawResult>, expected_law: &Law, expected_bound: usize) {
    assert_eq!(results.len(), 1);
    let result = results.into_iter().next().expect("single law result must exist");
    assert_eq!(&result.law, expected_law);
    match result.outcome {
        VerificationOutcome::ProvenUpToBound { bound: actual } => {
            assert_eq!(actual, bound(expected_bound));
        }
        VerificationOutcome::Violated(cx) => {
            panic!("expected ProvenUpToBound {{ bound: {expected_bound} }}, got Violated({cx:?})")
        }
    }
}

fn orders_payments_amount_catalog() -> Catalog {
    catalog(vec![
        table_schema(
            "orders",
            vec![not_null_col("order_id", SqlType::Int), not_null_col("amount", SqlType::Int)],
        ),
        table_schema(
            "payments",
            vec![not_null_col("payment_id", SqlType::Int), not_null_col("order_id", SqlType::Int)],
        ),
    ])
}

fn left_join_orders_payments_amount_plan() -> RelationalExpression {
    let joined = RelationalExpression::Join {
        kind: JoinKind::Left,
        left: Box::new(scan("orders", Some("o"))),
        right: Box::new(scan("payments", Some("p"))),
        on: bin(BinaryOp::Eq, qcol("o", "order_id"), qcol("p", "order_id")),
    };
    RelationalExpression::Project {
        input: Box::new(joined),
        items: vec![
            proj_item(qcol("o", "order_id"), "order_id"),
            proj_item(qcol("o", "amount"), "total_amount"),
        ],
    }
}

fn orders_customers_amount_catalog(customer_id_nullable: bool) -> Catalog {
    let customer_id_col = if customer_id_nullable {
        null_col("customer_id", SqlType::Int)
    } else {
        not_null_col("customer_id", SqlType::Int)
    };
    catalog(vec![
        table_schema(
            "orders",
            vec![
                not_null_col("order_id", SqlType::Int),
                customer_id_col,
                not_null_col("amount", SqlType::Int),
            ],
        ),
        table_schema("customers", vec![not_null_col("customer_id", SqlType::Int)]),
    ])
}

fn inner_join_orders_customers_amount_plan() -> RelationalExpression {
    let joined = RelationalExpression::Join {
        kind: JoinKind::Inner,
        left: Box::new(scan("orders", Some("o"))),
        right: Box::new(scan("customers", Some("c"))),
        on: bin(BinaryOp::Eq, qcol("o", "customer_id"), qcol("c", "customer_id")),
    };
    RelationalExpression::Project {
        input: Box::new(joined),
        items: vec![
            proj_item(qcol("o", "order_id"), "order_id"),
            proj_item(qcol("o", "amount"), "total_amount"),
        ],
    }
}

fn orders_amount_catalog() -> Catalog {
    catalog(vec![table_schema(
        "orders",
        vec![not_null_col("order_id", SqlType::Int), not_null_col("amount", SqlType::Int)],
    )])
}

fn orders_nullable_note_catalog() -> Catalog {
    catalog(vec![table_schema(
        "orders",
        vec![
            not_null_col("order_id", SqlType::Int),
            null_col("customer_id", SqlType::Int),
            null_col("note", SqlType::Text),
        ],
    )])
}

fn orders_nullable_key_and_amount_catalog() -> Catalog {
    catalog(vec![table_schema(
        "orders",
        vec![
            not_null_col("order_id", SqlType::Int),
            null_col("customer_id", SqlType::Int),
            null_col("amount", SqlType::Int),
        ],
    )])
}

fn group_by_nullable_key_sum_plan() -> RelationalExpression {
    RelationalExpression::Aggregate {
        input: Box::new(scan("orders", None)),
        group_by: vec![uref("customer_id")],
        aggregates: vec![agg_item(AggOp::Sum(uref("amount")), "total")],
    }
}

fn ungrouped_count_aggregate_plan() -> RelationalExpression {
    RelationalExpression::Aggregate {
        input: Box::new(scan("orders", None)),
        group_by: Vec::new(),
        aggregates: vec![
            agg_item(AggOp::CountStar, "all_rows"),
            agg_item(AggOp::CountColumn(uref("note")), "non_null_rows"),
        ],
    }
}

fn ungrouped_count_divergence_plan() -> RelationalExpression {
    let diff = bin(BinaryOp::Sub, ucol("all_rows"), ucol("non_null_rows"));
    let filtered = RelationalExpression::Filter {
        input: Box::new(ungrouped_count_aggregate_plan()),
        predicate: bin(BinaryOp::Gt, diff, ScalarExpression::Literal(Literal::Int(0))),
    };
    RelationalExpression::Project {
        input: Box::new(filtered),
        items: vec![
            proj_item(ScalarExpression::Literal(Literal::Null), "diff_marker"),
            proj_item(ucol("all_rows"), "all_rows"),
            proj_item(ucol("non_null_rows"), "non_null_rows"),
        ],
    }
}

fn grouped_count_divergence_plan() -> RelationalExpression {
    let grouped = RelationalExpression::Aggregate {
        input: Box::new(scan("orders", None)),
        group_by: vec![uref("customer_id")],
        aggregates: vec![
            agg_item(AggOp::CountStar, "all_rows"),
            agg_item(AggOp::CountColumn(uref("note")), "non_null_rows"),
        ],
    };
    let filtered = RelationalExpression::Filter {
        input: Box::new(grouped),
        predicate: bin(BinaryOp::Gt, ucol("all_rows"), ucol("non_null_rows")),
    };
    RelationalExpression::Project {
        input: Box::new(filtered),
        items: vec![
            proj_item(ucol("customer_id"), "customer_id"),
            proj_item(ucol("all_rows"), "all_rows"),
            proj_item(ucol("non_null_rows"), "non_null_rows"),
            proj_item(ScalarExpression::Literal(Literal::Null), "diff_marker"),
        ],
    }
}

#[cfg(test)]
fn assert_nonzero_int(cell: &CellValue) {
    match cell {
        CellValue::Int(value) => assert_ne!(*value, 0),
        CellValue::Null | CellValue::Bool(_) | CellValue::Text(_) => {
            panic!("expected non-zero Int cell, got {cell:?}")
        }
    }
}

#[cfg(test)]
fn assert_ungrouped_count_divergence(orders_cat: &Catalog) {
    let plan = ungrouped_count_divergence_plan();
    let law = not_null_law("diff_marker");
    let nullable_spec = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound(3),
    };
    let cx = unwrap_single_violated(
        verify(&plan, &nullable_spec).expect("verification must succeed"),
        &law,
    );
    let orders = &cx.inputs[&TableName::new("orders")];
    assert_eq!(orders.rows.len(), 1);
    assert_eq!(cell(orders, 0, "note"), &CellValue::Null);
    assert_eq!(cx.output.rows.len(), 1);
    assert_eq!(cell(&cx.output, 0, "all_rows"), &CellValue::Int(1));
    assert_eq!(cell(&cx.output, 0, "non_null_rows"), &CellValue::Int(0));
    verify_counterexample(UNGROUPED_COUNT_DIVERGENCE_SQL, &nullable_spec, &law, &cx)
        .expect("DuckDB oracle must validate ungrouped COUNT divergence counterexample");

    let constrained_spec = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: vec![not_null_axiom("orders", "note")],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &constrained_spec).expect("verification must succeed"),
        &law,
        3,
    );
}

#[cfg(test)]
fn assert_grouped_count_divergence(orders_cat: &Catalog) {
    let plan = grouped_count_divergence_plan();
    let law = not_null_law("diff_marker");
    let nullable_spec = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound(3),
    };
    let cx = unwrap_single_violated(
        verify(&plan, &nullable_spec).expect("verification must succeed"),
        &law,
    );
    assert_eq!(cx.inputs[&TableName::new("orders")].rows.len(), 1);
    assert_eq!(cx.output.rows.len(), 1);
    assert_eq!(cell(&cx.output, 0, "all_rows"), &CellValue::Int(1));
    assert_eq!(cell(&cx.output, 0, "non_null_rows"), &CellValue::Int(0));
    verify_counterexample(GROUPED_COUNT_DIVERGENCE_SQL, &nullable_spec, &law, &cx)
        .expect("DuckDB oracle must validate grouped COUNT divergence counterexample");

    let constrained_spec = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: vec![not_null_axiom("orders", "note")],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &constrained_spec).expect("verification must succeed"),
        &law,
        3,
    );
}

#[test]
fn left_join_fan_out_breaks_preserves_sum() {
    let plan = left_join_orders_payments_amount_plan();
    let law = preserves_sum_law("orders", "amount", "total_amount");
    let spec = VerificationSpec {
        catalog: orders_payments_amount_catalog(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    let cx = unwrap_single_violated(results, &law);
    let orders_rows = &cx.inputs[&TableName::new("orders")].rows;
    let payments_rows = &cx.inputs[&TableName::new("payments")].rows;
    assert!((1..=2).contains(&orders_rows.len()));
    assert_eq!(payments_rows.len(), 2);
    verify_counterexample(LEFT_JOIN_ORDERS_AMOUNT_SQL, &spec, &law, &cx)
        .expect("DuckDB oracle must validate LEFT JOIN fan-out PreservesSum counterexample");
}

#[test]
fn left_join_with_right_unique_proves_preserves_sum() {
    let plan = left_join_orders_payments_amount_plan();
    let law = preserves_sum_law("orders", "amount", "total_amount");
    let spec = VerificationSpec {
        catalog: orders_payments_amount_catalog(),
        axioms: vec![
            unique_axiom("orders", &["order_id"], false),
            unique_axiom("payments", &["order_id"], false),
        ],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    assert_single_proven(results, &law, 3);
}

#[test]
fn inner_join_without_foreign_key_breaks_preserves_sum() {
    let plan = inner_join_orders_customers_amount_plan();
    let law = preserves_sum_law("orders", "amount", "total_amount");
    let spec = VerificationSpec {
        catalog: orders_customers_amount_catalog(false),
        axioms: vec![unique_axiom("customers", &["customer_id"], false)],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    let cx = unwrap_single_violated(results, &law);
    let orders = &cx.inputs[&TableName::new("orders")];
    assert_eq!(orders.rows.len(), 1);
    assert!(cx.output.rows.is_empty());
    assert_nonzero_int(cell(orders, 0, "amount"));
    verify_counterexample(INNER_JOIN_ORDERS_CUSTOMERS_AMOUNT_SQL, &spec, &law, &cx)
        .expect("DuckDB oracle must validate INNER JOIN missing FK PreservesSum counterexample");
}

#[test]
fn inner_join_with_foreign_key_not_null_and_unique_proves_preserves_sum() {
    let plan = inner_join_orders_customers_amount_plan();
    let law = preserves_sum_law("orders", "amount", "total_amount");
    let fk = Axiom::ForeignKey {
        child_table: TableName::new("orders"),
        child_column: ColumnName::new("customer_id"),
        parent_table: TableName::new("customers"),
        parent_column: ColumnName::new("customer_id"),
    };
    let spec = VerificationSpec {
        catalog: orders_customers_amount_catalog(true),
        axioms: vec![
            fk,
            not_null_axiom("orders", "customer_id"),
            unique_axiom("customers", &["customer_id"], false),
        ],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    assert_single_proven(results, &law, 3);
}

#[test]
fn distinct_breaks_preserves_sum() {
    let plan = RelationalExpression::Distinct {
        input: Box::new(RelationalExpression::Project {
            input: Box::new(scan("orders", None)),
            items: vec![proj_item(ucol("amount"), "total_amount")],
        }),
    };
    let law = preserves_sum_law("orders", "amount", "total_amount");
    let spec = VerificationSpec {
        catalog: orders_amount_catalog(),
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    let cx = unwrap_single_violated(results, &law);
    assert_eq!(cx.inputs[&TableName::new("orders")].rows.len(), 2);
    assert_eq!(cx.output.rows.len(), 1);
    verify_counterexample(DISTINCT_AMOUNT_SQL, &spec, &law, &cx)
        .expect("DuckDB oracle must validate DISTINCT PreservesSum counterexample");
}

#[test]
fn distinct_proves_unique_including_nulls() {
    let orders_cat = catalog(vec![table_schema(
        "orders",
        vec![not_null_col("order_id", SqlType::Int), null_col("customer_id", SqlType::Int)],
    )]);
    let plan = RelationalExpression::Distinct {
        input: Box::new(RelationalExpression::Project {
            input: Box::new(scan("orders", None)),
            items: vec![proj_item(ucol("customer_id"), "customer_id")],
        }),
    };
    let law = unique_law(&["customer_id"], false);
    let spec = VerificationSpec {
        catalog: orders_cat,
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    assert_single_proven(results, &law, 3);
}

#[test]
fn ungrouped_sum_on_empty_table_fails_not_null_while_preserving_sum() {
    let orders_cat = orders_amount_catalog();
    let plan = RelationalExpression::Aggregate {
        input: Box::new(scan("orders", None)),
        group_by: Vec::new(),
        aggregates: vec![
            agg_item(AggOp::Sum(uref("amount")), "total"),
            agg_item(AggOp::CountStar, "cnt"),
        ],
    };

    let not_null_total = not_null_law("total");
    let spec_total = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![not_null_total.clone()],
        max_bound: bound(3),
    };
    let cx = unwrap_single_violated(
        verify(&plan, &spec_total).expect("verification must succeed"),
        &not_null_total,
    );
    assert!(cx.inputs[&TableName::new("orders")].rows.is_empty());
    assert_eq!(cx.output.rows.len(), 1);
    assert_eq!(cell(&cx.output, 0, "total"), &CellValue::Null);
    assert_eq!(cell(&cx.output, 0, "cnt"), &CellValue::Int(0));
    verify_counterexample(UNGROUPED_SUM_COUNT_SQL, &spec_total, &not_null_total, &cx)
        .expect("DuckDB oracle must validate empty-table SUM NULL counterexample");

    let not_null_cnt = not_null_law("cnt");
    let spec_cnt = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![not_null_cnt.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &spec_cnt).expect("verification must succeed"),
        &not_null_cnt,
        3,
    );

    let preserves = preserves_sum_law("orders", "amount", "total");
    let spec_sum = VerificationSpec {
        catalog: orders_cat,
        axioms: Vec::new(),
        laws: vec![preserves.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &spec_sum).expect("verification must succeed"),
        &preserves,
        3,
    );
}

#[test]
fn count_star_versus_count_nullable_column() {
    let orders_cat = orders_nullable_note_catalog();
    let raw_plan = ungrouped_count_aggregate_plan();
    let not_null_all = not_null_law("all_rows");
    let not_null_col_count = not_null_law("non_null_rows");

    let spec_all = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![not_null_all.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&raw_plan, &spec_all).expect("verification must succeed"),
        &not_null_all,
        3,
    );

    let spec_col = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![not_null_col_count.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&raw_plan, &spec_col).expect("verification must succeed"),
        &not_null_col_count,
        3,
    );

    assert_ungrouped_count_divergence(&orders_cat);
    assert_grouped_count_divergence(&orders_cat);
}

#[test]
fn group_by_nullable_key_preserves_null_group_and_sum() {
    let orders_cat = orders_nullable_key_and_amount_catalog();
    let plan = group_by_nullable_key_sum_plan();

    let unique_key = unique_law(&["customer_id"], false);
    let spec_unique = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![unique_key.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &spec_unique).expect("verification must succeed"),
        &unique_key,
        3,
    );

    let preserves = preserves_sum_law("orders", "amount", "total");
    let spec_sum = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![preserves.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &spec_sum).expect("verification must succeed"),
        &preserves,
        3,
    );

    let not_null_total = not_null_law("total");
    let spec_not_null = VerificationSpec {
        catalog: orders_cat,
        axioms: Vec::new(),
        laws: vec![not_null_total.clone()],
        max_bound: bound(3),
    };
    let cx = unwrap_single_violated(
        verify(&plan, &spec_not_null).expect("verification must succeed"),
        &not_null_total,
    );
    verify_counterexample(GROUP_BY_NULLABLE_KEY_SUM_SQL, &spec_not_null, &not_null_total, &cx)
        .expect("DuckDB oracle must validate grouped nullable SUM counterexample");
}

#[test]
fn chained_left_join_group_by_sum_catches_double_counting() {
    let joined = RelationalExpression::Join {
        kind: JoinKind::Left,
        left: Box::new(scan("orders", Some("o"))),
        right: Box::new(scan("payments", Some("p"))),
        on: bin(BinaryOp::Eq, qcol("o", "order_id"), qcol("p", "order_id")),
    };
    let plan = RelationalExpression::Aggregate {
        input: Box::new(joined),
        group_by: vec![qref("o", "order_id")],
        aggregates: vec![agg_item(AggOp::Sum(qref("o", "amount")), "total_amount")],
    };
    let law = preserves_sum_law("orders", "amount", "total_amount");
    let spec = VerificationSpec {
        catalog: orders_payments_amount_catalog(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    let cx = unwrap_single_violated(results, &law);
    assert_eq!(cx.inputs[&TableName::new("payments")].rows.len(), 2);
    verify_counterexample(CHAINED_LEFT_JOIN_GROUP_BY_SUM_SQL, &spec, &law, &cx)
        .expect("DuckDB oracle must validate chained LEFT JOIN + GROUP BY SUM counterexample");
}

fn shared_id_orders_customers_catalog() -> Catalog {
    catalog(vec![
        table_schema(
            "orders",
            vec![
                not_null_col("id", SqlType::Int),
                null_col("customer_id", SqlType::Int),
                not_null_col("amount", SqlType::Int),
            ],
        ),
        table_schema("customers", vec![not_null_col("id", SqlType::Int)]),
    ])
}

fn group_by_qualified_shared_bare_name_plan() -> RelationalExpression {
    let joined = RelationalExpression::Join {
        kind: JoinKind::Left,
        left: Box::new(scan("orders", Some("o"))),
        right: Box::new(scan("customers", Some("c"))),
        on: bin(BinaryOp::Eq, qcol("o", "customer_id"), qcol("c", "id")),
    };
    let aggregated = RelationalExpression::Aggregate {
        input: Box::new(joined),
        group_by: vec![qref("o", "id"), qref("c", "id")],
        aggregates: vec![
            agg_item(AggOp::CountStar, "row_count"),
            agg_item(AggOp::Sum(qref("o", "amount")), "total_amount"),
        ],
    };
    RelationalExpression::Project {
        input: Box::new(aggregated),
        items: vec![
            proj_item(qcol("o", "id"), "order_id"),
            proj_item(qcol("c", "id"), "customer_id"),
            proj_item(ucol("row_count"), "row_count"),
            proj_item(ucol("total_amount"), "total_amount"),
        ],
    }
}

fn table_instance(columns: &[&str], rows: Vec<Vec<CellValue>>) -> TableInstance {
    TableInstance {
        columns: columns.iter().copied().map(ColumnName::new).collect(),
        rows: rows.into_iter().map(|cells| Row { cells }).collect(),
    }
}

#[test]
fn group_by_qualified_shared_bare_name_proves_laws_and_validates_null_key_counterexample() {
    let cat = shared_id_orders_customers_catalog();
    let plan = group_by_qualified_shared_bare_name_plan();
    let axioms = vec![unique_axiom("customers", &["id"], false)];

    let unique_keys = unique_law(&["order_id", "customer_id"], false);
    let unique_spec = VerificationSpec {
        catalog: cat.clone(),
        axioms: axioms.clone(),
        laws: vec![unique_keys.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &unique_spec).expect("verification must succeed"),
        &unique_keys,
        3,
    );

    let preserves_sum = preserves_sum_law("orders", "amount", "total_amount");
    let sum_spec = VerificationSpec {
        catalog: cat.clone(),
        axioms: axioms.clone(),
        laws: vec![preserves_sum.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &sum_spec).expect("verification must succeed"),
        &preserves_sum,
        3,
    );

    let not_null_customer = not_null_law("customer_id");
    let not_null_spec = VerificationSpec {
        catalog: cat,
        axioms,
        laws: vec![not_null_customer.clone()],
        max_bound: bound(3),
    };
    let cx = unwrap_single_violated(
        verify(&plan, &not_null_spec).expect("verification must succeed"),
        &not_null_customer,
    );
    let customer_col = cx
        .output
        .column_index(&ColumnName::new("customer_id"))
        .expect("output must contain customer_id");
    assert!(cx.output.rows.iter().any(|row| row.cells.get(customer_col) == Some(&CellValue::Null)));
    verify_counterexample(
        GROUP_BY_QUALIFIED_SHARED_BARE_NAME_SQL,
        &not_null_spec,
        &not_null_customer,
        &cx,
    )
    .expect("DuckDB oracle must validate qualified GROUP BY NULL-key counterexample");
}

#[test]
fn group_by_qualified_shared_bare_name_duckdb_handles_empty_duplicates_and_null_keys() {
    let cat = shared_id_orders_customers_catalog();
    let output_cols = &["order_id", "customer_id", "row_count", "total_amount"];

    let empty_inputs = BTreeMap::from([
        (TableName::new("orders"), table_instance(&["id", "customer_id", "amount"], Vec::new())),
        (TableName::new("customers"), table_instance(&["id"], Vec::new())),
    ]);
    let empty_actual =
        execute_in_duckdb(GROUP_BY_QUALIFIED_SHARED_BARE_NAME_SQL, &cat, &empty_inputs)
            .expect("DuckDB must execute empty-input query");
    assert_bag_eq(&table_instance(output_cols, Vec::new()), &empty_actual)
        .expect("empty input must produce empty grouped output");

    let populated_inputs = BTreeMap::from([
        (
            TableName::new("orders"),
            table_instance(
                &["id", "customer_id", "amount"],
                vec![
                    vec![CellValue::Int(1), CellValue::Int(10), CellValue::Int(25)],
                    vec![CellValue::Int(1), CellValue::Int(10), CellValue::Int(25)],
                    vec![CellValue::Int(2), CellValue::Null, CellValue::Int(7)],
                    vec![CellValue::Int(2), CellValue::Int(99), CellValue::Int(3)],
                ],
            ),
        ),
        (TableName::new("customers"), table_instance(&["id"], vec![vec![CellValue::Int(10)]])),
    ]);
    let expected = table_instance(
        output_cols,
        vec![
            vec![CellValue::Int(1), CellValue::Int(10), CellValue::Int(2), CellValue::Int(50)],
            vec![CellValue::Int(2), CellValue::Null, CellValue::Int(2), CellValue::Int(10)],
        ],
    );
    let actual =
        execute_in_duckdb(GROUP_BY_QUALIFIED_SHARED_BARE_NAME_SQL, &cat, &populated_inputs)
            .expect("DuckDB must execute grouped shared-bare-name query");
    assert_bag_eq(&expected, &actual)
        .expect("duplicate matched and unmatched NULL-key rows must collapse into single groups");
}

#[test]
fn dump_smt2_grouped_sum_preserves_sum_is_deterministic_and_matches_snapshot() {
    let plan = group_by_nullable_key_sum_plan();
    let law = preserves_sum_law("orders", "amount", "total");
    let spec = VerificationSpec {
        catalog: orders_nullable_key_and_amount_catalog(),
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound(2),
    };

    let first = dump_smt2(&plan, &spec, &law, bound(2)).expect("dump_smt2 must succeed");
    let second = dump_smt2(&plan, &spec, &law, bound(2)).expect("second dump_smt2 must succeed");
    assert_eq!(first, second);
    insta::assert_snapshot!("grouped_sum_preserves_sum_bound2", first);
}

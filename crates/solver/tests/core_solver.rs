//! End-to-end integration tests for the bounded relational Z3 solver validated against `DuckDB`.

pub mod oracle;

use oracle::verify_counterexample;
use sqlws_ir::{
    AggOp, AggregateExpression, Axiom, BinaryOp, Catalog, CellValue, ColumnDef, ColumnName,
    ColumnRef, Counterexample, IrError, JoinKind, Law, Literal, ProjectionItem,
    RelationalExpression, ScalarExpression, SqlType, TableInstance, TableName, TableSchema,
    UnaryOp, VerificationBound, VerificationOutcome, VerificationSpec,
};
use sqlws_solver::{SolverError, dump_smt2, verify};

const LEFT_JOIN_ORDERS_PAYMENTS_SQL: &str = concat!(
    "SELECT o.order_id AS order_id, p.payment_id AS payment_id ",
    "FROM orders o ",
    "LEFT JOIN payments p ON o.order_id = p.order_id",
);

const INNER_JOIN_ORDERS_PAYMENTS_SQL: &str = concat!(
    "SELECT o.order_id AS order_id, p.payment_id AS payment_id ",
    "FROM orders o ",
    "INNER JOIN payments p ON o.order_id = p.order_id",
);

const LEFT_JOIN_ORDERS_CUSTOMERS_SQL: &str = concat!(
    "SELECT o.order_id AS order_id, c.name AS name ",
    "FROM orders o ",
    "LEFT JOIN customers c ON o.customer_id = c.customer_id",
);

const SELF_JOIN_ORDERS_SQL: &str = concat!(
    "SELECT o1.order_id AS order_id, o2.order_id AS parent_order_id ",
    "FROM orders o1 ",
    "LEFT JOIN orders o2 ON o1.parent_id = o2.order_id",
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

fn qcol(table: &str, column: &str) -> ScalarExpression {
    ScalarExpression::Column(ColumnRef::qualified(TableName::new(table), ColumnName::new(column)))
}

fn ucol(column: &str) -> ScalarExpression {
    ScalarExpression::Column(ColumnRef::unqualified(ColumnName::new(column)))
}

fn bin(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
}

fn proj_item(expr: ScalarExpression, alias: &str) -> ProjectionItem {
    ProjectionItem { expr, alias: ColumnName::new(alias) }
}

fn unique_axiom(table: &str, columns: &[&str], nulls_distinct: bool) -> Axiom {
    Axiom::Unique {
        table: TableName::new(table),
        columns: columns.iter().copied().map(ColumnName::new).collect(),
        nulls_distinct,
    }
}

fn unique_law(columns: &[&str], nulls_distinct: bool) -> Law {
    Law::Unique { columns: columns.iter().copied().map(ColumnName::new).collect(), nulls_distinct }
}

fn not_null_law(column: &str) -> Law {
    Law::NotNull { column: ColumnName::new(column) }
}

fn orders_payments_catalog() -> Catalog {
    catalog(vec![
        table_schema("orders", vec![not_null_col("order_id", SqlType::Int)]),
        table_schema(
            "payments",
            vec![not_null_col("payment_id", SqlType::Int), not_null_col("order_id", SqlType::Int)],
        ),
    ])
}

fn orders_payments_join_plan(kind: JoinKind) -> RelationalExpression {
    let joined = RelationalExpression::Join {
        kind,
        left: Box::new(scan("orders", Some("o"))),
        right: Box::new(scan("payments", Some("p"))),
        on: bin(BinaryOp::Eq, qcol("o", "order_id"), qcol("p", "order_id")),
    };
    RelationalExpression::Project {
        input: Box::new(joined),
        items: vec![
            proj_item(qcol("o", "order_id"), "order_id"),
            proj_item(qcol("p", "payment_id"), "payment_id"),
        ],
    }
}

fn orders_customers_catalog(customer_id_nullable: bool) -> Catalog {
    let customer_id_col = if customer_id_nullable {
        null_col("customer_id", SqlType::Int)
    } else {
        not_null_col("customer_id", SqlType::Int)
    };
    catalog(vec![
        table_schema("orders", vec![not_null_col("order_id", SqlType::Int), customer_id_col]),
        table_schema(
            "customers",
            vec![not_null_col("customer_id", SqlType::Int), not_null_col("name", SqlType::Text)],
        ),
    ])
}

fn orders_customers_left_join_plan() -> RelationalExpression {
    let joined = RelationalExpression::Join {
        kind: JoinKind::Left,
        left: Box::new(scan("orders", Some("o"))),
        right: Box::new(scan("customers", Some("c"))),
        on: bin(BinaryOp::Eq, qcol("o", "customer_id"), qcol("c", "customer_id")),
    };
    RelationalExpression::Project {
        input: Box::new(joined),
        items: vec![
            proj_item(qcol("o", "order_id"), "order_id"),
            proj_item(qcol("c", "name"), "name"),
        ],
    }
}

#[cfg(test)]
fn unwrap_single_violated(results: Vec<sqlws_ir::LawResult>, expected_law: &Law) -> Counterexample {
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
fn assert_single_proven(
    results: Vec<sqlws_ir::LawResult>,
    expected_law: &Law,
    expected_bound: usize,
) {
    assert_eq!(results.len(), 1);
    let result = results.into_iter().next().expect("single law result must exist");
    assert_eq!(&result.law, expected_law);
    assert_eq!(
        result.outcome,
        VerificationOutcome::ProvenUpToBound { bound: bound(expected_bound) }
    );
}

#[test]
fn left_join_fan_out_breaks_unique_order_id() {
    let plan = orders_payments_join_plan(JoinKind::Left);
    let law = unique_law(&["order_id"], false);
    let spec = VerificationSpec {
        catalog: orders_payments_catalog(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    let cx = unwrap_single_violated(results, &law);
    let orders = &cx.inputs[&TableName::new("orders")];
    let payments = &cx.inputs[&TableName::new("payments")];
    assert!(!orders.rows.is_empty() && orders.rows.len() <= 2);
    assert_eq!(payments.rows.len(), 2);
    let shared_order_id = cell(payments, 0, "order_id");
    assert_eq!(shared_order_id, cell(payments, 1, "order_id"));
    assert!((0..orders.rows.len()).any(|idx| cell(orders, idx, "order_id") == shared_order_id));
    verify_counterexample(LEFT_JOIN_ORDERS_PAYMENTS_SQL, &spec, &law, &cx)
        .expect("DuckDB oracle must validate fan-out counterexample");
}

#[test]
fn left_join_with_right_unique_axiom_proves_unique_order_id() {
    let plan = orders_payments_join_plan(JoinKind::Left);
    let law = unique_law(&["order_id"], false);
    let spec = VerificationSpec {
        catalog: orders_payments_catalog(),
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
fn left_join_unmatched_right_column_breaks_not_null() {
    let plan = orders_payments_join_plan(JoinKind::Left);
    let law = not_null_law("payment_id");
    let spec = VerificationSpec {
        catalog: orders_payments_catalog(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    let cx = unwrap_single_violated(results, &law);
    assert_eq!(cx.inputs[&TableName::new("orders")].rows.len(), 1);
    assert!(cx.inputs[&TableName::new("payments")].rows.is_empty());
    assert_eq!(cx.output.rows.len(), 1);
    assert_eq!(cell(&cx.output, 0, "payment_id"), &CellValue::Null);
    verify_counterexample(LEFT_JOIN_ORDERS_PAYMENTS_SQL, &spec, &law, &cx)
        .expect("DuckDB oracle must validate unmatched LEFT JOIN counterexample");
}

#[test]
fn foreign_key_and_not_null_prove_left_join_right_column_not_null() {
    let plan = orders_customers_left_join_plan();
    let law = not_null_law("name");
    let fk = Axiom::ForeignKey {
        child_table: TableName::new("orders"),
        child_column: ColumnName::new("customer_id"),
        parent_table: TableName::new("customers"),
        parent_column: ColumnName::new("customer_id"),
    };
    let spec = VerificationSpec {
        catalog: orders_customers_catalog(false),
        axioms: vec![fk],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let results = verify(&plan, &spec).expect("verification must succeed");
    assert_single_proven(results, &law, 3);
}

#[test]
fn foreign_key_allows_null_child_unless_not_null_axiom_present() {
    let plan = orders_customers_left_join_plan();
    let law = not_null_law("name");
    let fk = Axiom::ForeignKey {
        child_table: TableName::new("orders"),
        child_column: ColumnName::new("customer_id"),
        parent_table: TableName::new("customers"),
        parent_column: ColumnName::new("customer_id"),
    };
    let nullable_spec = VerificationSpec {
        catalog: orders_customers_catalog(true),
        axioms: vec![fk.clone()],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let violated = verify(&plan, &nullable_spec).expect("verification must succeed");
    let cx = unwrap_single_violated(violated, &law);
    verify_counterexample(LEFT_JOIN_ORDERS_CUSTOMERS_SQL, &nullable_spec, &law, &cx)
        .expect("DuckDB oracle must validate NULL FK child counterexample");

    let constrained_spec = VerificationSpec {
        catalog: orders_customers_catalog(true),
        axioms: vec![
            fk,
            Axiom::NotNull {
                table: TableName::new("orders"),
                column: ColumnName::new("customer_id"),
            },
        ],
        laws: vec![law.clone()],
        max_bound: bound(3),
    };
    let proven = verify(&plan, &constrained_spec).expect("verification must succeed");
    assert_single_proven(proven, &law, 3);
}

fn status_orders_catalog() -> Catalog {
    catalog(vec![table_schema(
        "orders",
        vec![not_null_col("id", SqlType::Int), null_col("status", SqlType::Text)],
    )])
}

fn status_filter_plan(op: BinaryOp) -> RelationalExpression {
    RelationalExpression::Project {
        input: Box::new(RelationalExpression::Filter {
            input: Box::new(scan("orders", None)),
            predicate: bin(
                op,
                ucol("status"),
                ScalarExpression::Literal(Literal::Text(String::from("cancelled"))),
            ),
        }),
        items: vec![proj_item(ucol("id"), "id"), proj_item(ucol("status"), "status")],
    }
}

#[test]
fn where_neq_text_literal_filters_nulls_and_uses_text_domain() {
    let orders_cat = status_orders_catalog();
    let neq_plan = status_filter_plan(BinaryOp::Neq);

    let not_null_status = not_null_law("status");
    let spec_not_null = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![not_null_status.clone()],
        max_bound: bound(3),
    };
    let proven = verify(&neq_plan, &spec_not_null).expect("verification must succeed");
    assert_single_proven(proven, &not_null_status, 3);

    let unique_id = unique_law(&["id"], false);
    let spec_unique = VerificationSpec {
        catalog: orders_cat,
        axioms: Vec::new(),
        laws: vec![unique_id.clone()],
        max_bound: bound(3),
    };
    let violated = verify(&neq_plan, &spec_unique).expect("verification must succeed");
    let cx = unwrap_single_violated(violated, &unique_id);
    for row_idx in 0..cx.output.rows.len() {
        let status = cell(&cx.output, row_idx, "status");
        assert_ne!(status, &CellValue::Null);
        assert_ne!(status, &CellValue::Text(String::from("cancelled")));
    }
    verify_counterexample(
        "SELECT id, status FROM orders WHERE status != 'cancelled'",
        &spec_unique,
        &unique_id,
        &cx,
    )
    .expect("DuckDB oracle must validate WHERE status != 'cancelled' counterexample");
}

#[test]
fn where_eq_text_literal_emits_exact_domain_literal() {
    let eq_plan = status_filter_plan(BinaryOp::Eq);
    let unique_id = unique_law(&["id"], false);
    let eq_spec = VerificationSpec {
        catalog: status_orders_catalog(),
        axioms: Vec::new(),
        laws: vec![unique_id.clone()],
        max_bound: bound(3),
    };
    let eq_violated = verify(&eq_plan, &eq_spec).expect("verification must succeed");
    let eq_cx = unwrap_single_violated(eq_violated, &unique_id);
    for row_idx in 0..eq_cx.output.rows.len() {
        assert_eq!(
            cell(&eq_cx.output, row_idx, "status"),
            &CellValue::Text(String::from("cancelled"))
        );
    }
    verify_counterexample(
        "SELECT id, status FROM orders WHERE status = 'cancelled'",
        &eq_spec,
        &unique_id,
        &eq_cx,
    )
    .expect("DuckDB oracle must validate WHERE status = 'cancelled' counterexample");
}

#[test]
fn where_amount_equals_null_versus_is_null() {
    let orders_cat = catalog(vec![table_schema(
        "orders",
        vec![null_col("id", SqlType::Int), null_col("amount", SqlType::Int)],
    )]);
    let eq_null_plan = RelationalExpression::Project {
        input: Box::new(RelationalExpression::Filter {
            input: Box::new(scan("orders", None)),
            predicate: bin(BinaryOp::Eq, ucol("amount"), ScalarExpression::Literal(Literal::Null)),
        }),
        items: vec![proj_item(ucol("id"), "id")],
    };
    let law = not_null_law("id");
    let spec = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound(3),
    };
    let proven = verify(&eq_null_plan, &spec).expect("verification must succeed");
    assert_single_proven(proven, &law, 3);

    let is_null_plan = RelationalExpression::Project {
        input: Box::new(RelationalExpression::Filter {
            input: Box::new(scan("orders", None)),
            predicate: ScalarExpression::Unary {
                op: UnaryOp::IsNull,
                expr: Box::new(ucol("amount")),
            },
        }),
        items: vec![proj_item(ucol("id"), "id")],
    };
    let spec_is_null = VerificationSpec {
        catalog: orders_cat,
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound(3),
    };
    let violated = verify(&is_null_plan, &spec_is_null).expect("verification must succeed");
    let cx = unwrap_single_violated(violated, &law);
    verify_counterexample("SELECT id FROM orders WHERE amount IS NULL", &spec_is_null, &law, &cx)
        .expect("DuckDB oracle must validate WHERE amount IS NULL counterexample");
}

#[test]
fn composite_unique_nulls_distinct_false_vs_true() {
    let pairs_cat = catalog(vec![table_schema(
        "pairs",
        vec![null_col("a", SqlType::Int), not_null_col("b", SqlType::Int)],
    )]);
    let plan = RelationalExpression::Project {
        input: Box::new(scan("pairs", None)),
        items: vec![proj_item(ucol("a"), "a"), proj_item(ucol("b"), "b")],
    };
    let distinct_axiom = unique_axiom("pairs", &["a", "b"], true);

    let law_not_distinct = unique_law(&["a", "b"], false);
    let spec_not_distinct = VerificationSpec {
        catalog: pairs_cat.clone(),
        axioms: vec![distinct_axiom.clone()],
        laws: vec![law_not_distinct.clone()],
        max_bound: bound(3),
    };
    let violated = verify(&plan, &spec_not_distinct).expect("verification must succeed");
    let cx = unwrap_single_violated(violated, &law_not_distinct);
    assert_eq!(cx.output.rows.len(), 2);
    assert_eq!(cell(&cx.output, 0, "a"), &CellValue::Null);
    assert_eq!(cell(&cx.output, 1, "a"), &CellValue::Null);
    assert_eq!(cell(&cx.output, 0, "b"), cell(&cx.output, 1, "b"));
    verify_counterexample("SELECT a, b FROM pairs", &spec_not_distinct, &law_not_distinct, &cx)
        .expect("DuckDB oracle must validate composite NULL collision counterexample");

    let law_distinct = unique_law(&["a", "b"], true);
    let spec_distinct = VerificationSpec {
        catalog: pairs_cat,
        axioms: vec![distinct_axiom],
        laws: vec![law_distinct.clone()],
        max_bound: bound(3),
    };
    let proven = verify(&plan, &spec_distinct).expect("verification must succeed");
    assert_single_proven(proven, &law_distinct, 3);
}

#[test]
fn self_join_resolves_qualified_columns_without_collision() {
    let orders_cat = catalog(vec![table_schema(
        "orders",
        vec![not_null_col("order_id", SqlType::Int), null_col("parent_id", SqlType::Int)],
    )]);
    let plan = RelationalExpression::Project {
        input: Box::new(RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(scan("orders", Some("o1"))),
            right: Box::new(scan("orders", Some("o2"))),
            on: bin(BinaryOp::Eq, qcol("o1", "parent_id"), qcol("o2", "order_id")),
        }),
        items: vec![
            proj_item(qcol("o1", "order_id"), "order_id"),
            proj_item(qcol("o2", "order_id"), "parent_order_id"),
        ],
    };
    let law_not_null = not_null_law("parent_order_id");
    let spec = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![law_not_null.clone()],
        max_bound: bound(3),
    };

    let violated = verify(&plan, &spec).expect("verification must succeed");
    let cx = unwrap_single_violated(violated, &law_not_null);
    assert_eq!(cx.inputs[&TableName::new("orders")].rows.len(), 1);
    verify_counterexample(SELF_JOIN_ORDERS_SQL, &spec, &law_not_null, &cx)
        .expect("DuckDB oracle must validate self-join NotNull counterexample");

    let law_unique = unique_law(&["order_id"], false);
    let spec_no_unique = VerificationSpec {
        catalog: orders_cat,
        axioms: Vec::new(),
        laws: vec![law_unique.clone()],
        max_bound: bound(3),
    };
    let dup_violated = verify(&plan, &spec_no_unique).expect("verification must succeed");
    let dup_cx = unwrap_single_violated(dup_violated, &law_unique);
    verify_counterexample(SELF_JOIN_ORDERS_SQL, &spec_no_unique, &law_unique, &dup_cx)
        .expect("DuckDB oracle must validate self-join Unique counterexample");
}

#[test]
fn distinct_and_aggregate_verify_unique_id() {
    let orders_cat = catalog(vec![table_schema(
        "orders",
        vec![not_null_col("id", SqlType::Int), not_null_col("amount", SqlType::Int)],
    )]);
    let base_project = RelationalExpression::Project {
        input: Box::new(scan("orders", None)),
        items: vec![proj_item(ucol("id"), "id"), proj_item(ucol("amount"), "amount")],
    };
    let unique_id = unique_law(&["id"], false);

    let distinct_plan = RelationalExpression::Distinct { input: Box::new(base_project) };
    let distinct_spec = VerificationSpec {
        catalog: orders_cat.clone(),
        axioms: Vec::new(),
        laws: vec![unique_id.clone()],
        max_bound: bound(2),
    };
    let distinct_cx = unwrap_single_violated(
        verify(&distinct_plan, &distinct_spec).expect("Distinct verification must succeed"),
        &unique_id,
    );
    verify_counterexample(
        "SELECT DISTINCT id, amount FROM orders",
        &distinct_spec,
        &unique_id,
        &distinct_cx,
    )
    .expect("DuckDB oracle must validate DISTINCT counterexample");

    let agg_plan = RelationalExpression::Aggregate {
        input: Box::new(scan("orders", None)),
        group_by: vec![ColumnRef::unqualified(ColumnName::new("id"))],
        aggregates: vec![AggregateExpression {
            op: AggOp::Sum(ColumnRef::unqualified(ColumnName::new("amount"))),
            alias: ColumnName::new("total"),
        }],
    };
    let agg_spec = VerificationSpec {
        catalog: orders_cat,
        axioms: Vec::new(),
        laws: vec![unique_id.clone()],
        max_bound: bound(2),
    };
    assert_single_proven(
        verify(&agg_plan, &agg_spec).expect("Aggregate verification must succeed"),
        &unique_id,
        2,
    );
}

#[test]
fn preserves_sum_and_not_null_prove_together_on_projection() {
    let orders_cat = catalog(vec![table_schema(
        "orders",
        vec![not_null_col("id", SqlType::Int), not_null_col("amount", SqlType::Int)],
    )]);
    let base_project = RelationalExpression::Project {
        input: Box::new(scan("orders", None)),
        items: vec![proj_item(ucol("id"), "id"), proj_item(ucol("amount"), "amount")],
    };
    let preserves_sum = Law::PreservesSum {
        input_table: TableName::new("orders"),
        input_column: ColumnName::new("amount"),
        output_column: ColumnName::new("amount"),
    };
    let mixed_spec = VerificationSpec {
        catalog: orders_cat,
        axioms: Vec::new(),
        laws: vec![not_null_law("id"), preserves_sum.clone()],
        max_bound: bound(2),
    };
    let mixed = verify(&base_project, &mixed_spec).expect("mixed laws must succeed");
    assert_eq!(mixed.len(), 2);
    assert_eq!(mixed[0].outcome, VerificationOutcome::ProvenUpToBound { bound: bound(2) });
    assert_eq!(mixed[1].law, preserves_sum);
    assert_eq!(mixed[1].outcome, VerificationOutcome::ProvenUpToBound { bound: bound(2) });
}

#[test]
fn inner_join_preserves_not_null_and_fans_out_without_right_unique() {
    let plan = orders_payments_join_plan(JoinKind::Inner);
    let not_null_payment = not_null_law("payment_id");
    let spec_not_null = VerificationSpec {
        catalog: orders_payments_catalog(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![not_null_payment.clone()],
        max_bound: bound(3),
    };
    assert_single_proven(
        verify(&plan, &spec_not_null).expect("verification must succeed"),
        &not_null_payment,
        3,
    );

    let unique_order = unique_law(&["order_id"], false);
    let spec_unique = VerificationSpec {
        catalog: orders_payments_catalog(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![unique_order.clone()],
        max_bound: bound(3),
    };
    let violated = verify(&plan, &spec_unique).expect("verification must succeed");
    let cx = unwrap_single_violated(violated, &unique_order);
    verify_counterexample(INNER_JOIN_ORDERS_PAYMENTS_SQL, &spec_unique, &unique_order, &cx)
        .expect("DuckDB oracle must validate INNER JOIN fan-out counterexample");
}

#[test]
fn bag_semantics_duplicate_rows_with_bool_and_text_break_unique() {
    let items_cat = catalog(vec![table_schema(
        "items",
        vec![
            not_null_col("id", SqlType::Int),
            not_null_col("active", SqlType::Bool),
            not_null_col("tag", SqlType::Text),
        ],
    )]);
    let plan = RelationalExpression::Project {
        input: Box::new(scan("items", None)),
        items: vec![
            proj_item(ucol("id"), "id"),
            proj_item(ucol("active"), "active"),
            proj_item(ucol("tag"), "tag"),
        ],
    };
    let law = unique_law(&["id", "active", "tag"], false);
    let spec = VerificationSpec {
        catalog: items_cat,
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound(3),
    };

    let violated = verify(&plan, &spec).expect("verification must succeed");
    let cx = unwrap_single_violated(violated, &law);
    assert_eq!(cx.output.rows.len(), 2);
    assert_eq!(cx.output.rows[0], cx.output.rows[1]);
    verify_counterexample("SELECT id, active, tag FROM items", &spec, &law, &cx)
        .expect("DuckDB oracle must validate duplicate-row bag semantics counterexample");
}

#[test]
fn dump_smt2_rejects_invalid_ir_inputs_and_zero_bound_is_unrepresentable() {
    assert_eq!(VerificationBound::new(0), None);

    let plan = orders_payments_join_plan(JoinKind::Left);
    let valid_law = unique_law(&["order_id"], false);
    let valid_spec = VerificationSpec {
        catalog: orders_payments_catalog(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![valid_law.clone()],
        max_bound: bound(2),
    };

    let missing_law = not_null_law("missing_col");
    assert_eq!(
        dump_smt2(&plan, &valid_spec, &missing_law, bound(2)),
        Err(SolverError::Ir(IrError::UnknownColumn(ColumnRef::unqualified(ColumnName::new(
            "missing_col"
        ))))),
    );

    let bad_plan = scan("nonexistent", None);
    assert_eq!(
        dump_smt2(&bad_plan, &valid_spec, &valid_law, bound(2)),
        Err(SolverError::Ir(IrError::UnknownTable(TableName::new("nonexistent")))),
    );

    let mut dup_catalog = orders_payments_catalog();
    dup_catalog.tables.insert(
        TableName::new("extra"),
        TableSchema {
            columns: vec![not_null_col("x", SqlType::Int), not_null_col("x", SqlType::Int)],
        },
    );
    let dup_col_spec = VerificationSpec {
        catalog: dup_catalog,
        axioms: Vec::new(),
        laws: Vec::new(),
        max_bound: bound(2),
    };
    assert_eq!(
        dump_smt2(&plan, &dup_col_spec, &valid_law, bound(2)),
        Err(SolverError::Ir(IrError::DuplicateColumnName(ColumnName::new("x")))),
    );

    let bad_axiom_spec = VerificationSpec {
        catalog: orders_payments_catalog(),
        axioms: vec![Axiom::NotNull {
            table: TableName::new("orders"),
            column: ColumnName::new("ghost"),
        }],
        laws: Vec::new(),
        max_bound: bound(2),
    };
    assert_eq!(
        dump_smt2(&plan, &bad_axiom_spec, &valid_law, bound(2)),
        Err(SolverError::Ir(IrError::UnknownColumn(ColumnRef::qualified(
            TableName::new("orders"),
            ColumnName::new("ghost"),
        )))),
    );
}

#[test]
fn dump_smt2_left_join_unique_is_deterministic_and_matches_snapshot() {
    let plan = orders_payments_join_plan(JoinKind::Left);
    let law = unique_law(&["order_id"], false);
    let spec = VerificationSpec {
        catalog: orders_payments_catalog(),
        axioms: vec![unique_axiom("orders", &["order_id"], false)],
        laws: vec![law.clone()],
        max_bound: bound(2),
    };

    let first = dump_smt2(&plan, &spec, &law, bound(2)).expect("dump_smt2 must succeed");
    let second = dump_smt2(&plan, &spec, &law, bound(2)).expect("second dump_smt2 must succeed");
    assert_eq!(first, second);
    insta::assert_snapshot!("left_join_unique_bound2", first);
}

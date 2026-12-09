mod bag;
mod db;
mod eval;
mod numeric;
mod temporal;
mod verify;

use std::collections::BTreeMap;

use sqlws_ir::{
    BinaryOp, Catalog, CellValue, JoinKind, ProjectionItem, RelationalExpression, SqlType,
    TableInstance, TableName,
};
use sqlws_laws::Call;

use crate::oracle::OracleError;
use crate::support::case::CallSpec;
use crate::support::dsl::{
    bin, catalog, fk_axiom, inputs, not_null_col, null_col, preserves_sum_law, proj_item, qcol,
    row, scan, spec, table_rows, table_schema, ucol, unique_axiom,
};

const LEFT_JOIN_SQL: &str = concat!(
    "SELECT o.id AS order_id, p.id AS payment_id ",
    "FROM orders o ",
    "LEFT JOIN payments p ON p.order_id = o.id",
);

fn oracle_spec(catalog: Catalog, axioms: Vec<Call>, laws: Vec<Call>) -> CallSpec {
    spec(catalog, axioms, laws, 4)
}

fn select(table: &str, columns: &[&str]) -> RelationalExpression {
    RelationalExpression::Project {
        input: Box::new(scan(table, None)),
        items: columns.iter().map(|column| proj_item(ucol(column), column)).collect(),
    }
}

fn orders_left_join_payments(items: Vec<ProjectionItem>) -> RelationalExpression {
    let joined = RelationalExpression::Join {
        kind: JoinKind::Left,
        left: Box::new(scan("orders", Some("o"))),
        right: Box::new(scan("payments", Some("p"))),
        on: bin(BinaryOp::Eq, qcol("p", "order_id"), qcol("o", "id")),
    };
    RelationalExpression::Project { input: Box::new(joined), items }
}

fn left_join_plan() -> RelationalExpression {
    orders_left_join_payments(vec![
        proj_item(qcol("o", "id"), "order_id"),
        proj_item(qcol("p", "id"), "payment_id"),
    ])
}

fn orders_only_catalog() -> Catalog {
    catalog(vec![table_schema(
        "orders",
        vec![not_null_col("id", SqlType::Int), not_null_col("amount", SqlType::Int)],
    )])
}

fn orders_payments_catalog() -> Catalog {
    catalog(vec![
        table_schema(
            "orders",
            vec![not_null_col("id", SqlType::Int), not_null_col("amount", SqlType::Int)],
        ),
        table_schema(
            "payments",
            vec![not_null_col("id", SqlType::Int), not_null_col("order_id", SqlType::Int)],
        ),
    ])
}

fn nullable_fk_catalog() -> Catalog {
    catalog(vec![
        table_schema("orders", vec![not_null_col("id", SqlType::Int)]),
        table_schema(
            "payments",
            vec![not_null_col("id", SqlType::Int), null_col("order_id", SqlType::Int)],
        ),
    ])
}

fn payments_fk_axiom() -> Call {
    fk_axiom("payments", "order_id", "orders", "id")
}

fn orders_payments_axioms() -> Vec<Call> {
    vec![
        unique_axiom("orders", &["id"], false),
        unique_axiom("payments", &["id"], false),
        payments_fk_axiom(),
    ]
}

fn fan_out_inputs() -> BTreeMap<TableName, TableInstance> {
    inputs([
        (
            "orders",
            table_rows(&["id", "amount"], vec![row([CellValue::Int(1), CellValue::Int(100)])]),
        ),
        (
            "payments",
            table_rows(
                &["id", "order_id"],
                vec![
                    row([CellValue::Int(10), CellValue::Int(1)]),
                    row([CellValue::Int(20), CellValue::Int(1)]),
                ],
            ),
        ),
    ])
}

fn orders_preserves_sum_law() -> Call {
    preserves_sum_law("orders", "amount", "total")
}

fn assert_axiom_violated(result: &Result<(), OracleError>, expected: &Call) {
    assert!(
        matches!(result, Err(OracleError::AxiomViolated { axiom }) if axiom.as_ref() == expected),
        "expected AxiomViolated({expected:?}), got {result:?}",
    );
}

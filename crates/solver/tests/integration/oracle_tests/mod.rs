mod bag;
mod db;
mod eval;
mod numeric;
mod temporal;
mod verify;

use std::collections::BTreeMap;

use sqlws_ir::{
    Axiom, Catalog, CellValue, Law, SqlType, TableInstance, TableName, VerificationSpec,
};

use crate::oracle::OracleError;
use crate::support::dsl::{
    catalog, fk_axiom, inputs, not_null_col, null_col, preserves_sum_law, row, spec, table_rows,
    table_schema, unique_axiom,
};

const LEFT_JOIN_SQL: &str = concat!(
    "SELECT o.id AS order_id, p.id AS payment_id ",
    "FROM orders o ",
    "LEFT JOIN payments p ON p.order_id = o.id",
);

fn oracle_spec(catalog: Catalog, axioms: Vec<Axiom>, laws: Vec<Law>) -> VerificationSpec {
    spec(catalog, axioms, laws, 4)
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

fn payments_fk_axiom() -> Axiom {
    fk_axiom("payments", "order_id", "orders", "id")
}

fn orders_payments_axioms() -> Vec<Axiom> {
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

fn orders_preserves_sum_law() -> Law {
    preserves_sum_law("orders", "amount", "total")
}

fn assert_axiom_violated(result: &Result<(), OracleError>, expected: &Axiom) {
    assert!(
        matches!(result, Err(OracleError::AxiomViolated { axiom, .. }) if axiom.as_ref() == expected),
        "expected AxiomViolated({expected:?}), got {result:?}",
    );
}

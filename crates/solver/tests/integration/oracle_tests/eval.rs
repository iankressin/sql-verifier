use sqlws_ir::{CellValue, ColumnName, Counterexample, SqlType, TableName};

use super::{
    assert_axiom_violated, nullable_fk_catalog, oracle_spec, orders_only_catalog,
    payments_fk_axiom, select,
};
use crate::oracle::{
    OracleError, check_schema_and_axioms, execute_in_duckdb, verify_counterexample,
};
use crate::support::dsl::{
    catalog, inputs, not_null_axiom, not_null_law, null_col, row, table_rows, table_schema,
    unique_axiom, unique_law,
};

#[test]
fn input_unique_axiom_violation_is_rejected() {
    let unique_id = unique_axiom("orders", &["id"], false);
    let law = unique_law(&["id"], false);
    let verification_spec =
        oracle_spec(orders_only_catalog(), vec![unique_id.clone()], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table_rows(
            &["id", "amount"],
            vec![
                row([CellValue::Int(1), CellValue::Int(10)]),
                row([CellValue::Int(1), CellValue::Int(20)]),
            ],
        ),
    )]);

    assert_axiom_violated(&check_schema_and_axioms(&verification_spec, &input_tables), &unique_id);

    let cx = Counterexample {
        inputs: input_tables,
        output: table_rows(&["id"], vec![row([CellValue::Int(1)]), row([CellValue::Int(1)])]),
    };
    assert_axiom_violated(
        &verify_counterexample(
            "SELECT id FROM orders",
            &select("orders", &["id"]),
            &verification_spec,
            &law,
            &cx,
        ),
        &unique_id,
    );
}

#[test]
fn schema_not_null_violation_is_rejected() {
    let law = not_null_law("amount");
    let verification_spec = oracle_spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table_rows(
            &["id", "amount"],
            vec![
                row([CellValue::Int(1), CellValue::Int(10)]),
                row([CellValue::Int(2), CellValue::Null]),
            ],
        ),
    )]);
    let expected_error = OracleError::SchemaNotNullViolated {
        table: TableName::public("orders"),
        column: ColumnName::new("amount"),
        row_index: 1,
    };

    assert_eq!(
        check_schema_and_axioms(&verification_spec, &input_tables),
        Err(expected_error.clone()),
    );

    let cx = Counterexample {
        inputs: input_tables,
        output: table_rows(&["amount"], vec![row([CellValue::Int(10)]), row([CellValue::Null])]),
    };
    assert_eq!(
        verify_counterexample(
            "SELECT amount FROM orders",
            &select("orders", &["amount"]),
            &verification_spec,
            &law,
            &cx,
        ),
        Err(expected_error),
    );
}

#[test]
fn foreign_key_allows_null_child() {
    let law = not_null_law("order_id");
    let verification_spec =
        oracle_spec(nullable_fk_catalog(), vec![payments_fk_axiom()], vec![law.clone()]);
    // SQL foreign keys are satisfied when the child column is NULL.
    let input_tables = inputs([
        ("orders", table_rows(&["id"], vec![row([CellValue::Int(1)])])),
        (
            "payments",
            table_rows(&["id", "order_id"], vec![row([CellValue::Int(10), CellValue::Null])]),
        ),
    ]);
    assert_eq!(check_schema_and_axioms(&verification_spec, &input_tables), Ok(()));

    let cx = Counterexample {
        inputs: input_tables,
        output: table_rows(&["order_id"], vec![row([CellValue::Null])]),
    };
    assert_eq!(
        verify_counterexample(
            "SELECT order_id FROM payments",
            &select("payments", &["order_id"]),
            &verification_spec,
            &law,
            &cx,
        ),
        Ok(()),
    );
}

#[test]
fn foreign_key_rejects_dangling_non_null_child() {
    let fk_axiom = payments_fk_axiom();
    let law = not_null_law("order_id");
    let verification_spec =
        oracle_spec(nullable_fk_catalog(), vec![fk_axiom.clone()], vec![law.clone()]);
    let input_tables = inputs([
        ("orders", table_rows(&["id"], vec![row([CellValue::Int(1)])])),
        (
            "payments",
            table_rows(&["id", "order_id"], vec![row([CellValue::Int(10), CellValue::Int(99)])]),
        ),
    ]);
    assert_axiom_violated(&check_schema_and_axioms(&verification_spec, &input_tables), &fk_axiom);

    let cx = Counterexample {
        inputs: input_tables,
        output: table_rows(&["order_id"], vec![row([CellValue::Int(99)])]),
    };
    assert_axiom_violated(
        &verify_counterexample(
            "SELECT order_id FROM payments",
            &select("payments", &["order_id"]),
            &verification_spec,
            &law,
            &cx,
        ),
        &fk_axiom,
    );
}

#[test]
fn unknown_input_table_is_rejected() {
    let law = not_null_law("id");
    let verification_spec = oracle_spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([
        (
            "orders",
            table_rows(&["id", "amount"], vec![row([CellValue::Int(1), CellValue::Int(10)])]),
        ),
        ("ghost", table_rows(&["id"], vec![row([CellValue::Int(1)])])),
    ]);
    let expected_error = OracleError::UnknownInputTable(TableName::public("ghost"));

    assert_eq!(
        check_schema_and_axioms(&verification_spec, &input_tables),
        Err(expected_error.clone()),
    );

    let cx = Counterexample {
        inputs: input_tables,
        output: table_rows(&["id"], vec![row([CellValue::Int(1)])]),
    };
    assert_eq!(
        verify_counterexample(
            "SELECT id FROM orders",
            &select("orders", &["id"]),
            &verification_spec,
            &law,
            &cx,
        ),
        Err(expected_error),
    );
}

#[test]
fn cell_type_mismatch_is_rejected() {
    let law = not_null_law("amount");
    let verification_spec = oracle_spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table_rows(
            &["id", "amount"],
            vec![row([CellValue::Int(1), CellValue::Text("abc".to_owned())])],
        ),
    )]);
    let expected_error = OracleError::CellTypeMismatch {
        table: TableName::public("orders"),
        column: ColumnName::new("amount"),
        expected: SqlType::Int,
        actual: CellValue::Text("abc".to_owned()),
    };

    assert_eq!(
        check_schema_and_axioms(&verification_spec, &input_tables),
        Err(expected_error.clone()),
    );

    let cx = Counterexample {
        inputs: input_tables,
        output: table_rows(&["amount"], vec![row([CellValue::Text("abc".to_owned())])]),
    };
    assert_eq!(
        verify_counterexample(
            "SELECT amount FROM orders",
            &select("orders", &["amount"]),
            &verification_spec,
            &law,
            &cx,
        ),
        Err(expected_error),
    );
}

#[test]
fn not_null_axiom_enforces_non_null_on_nullable_column() {
    let items_catalog = catalog(vec![table_schema("items", vec![null_col("k", SqlType::Int)])]);
    let axiom = not_null_axiom("items", "k");
    let verification_spec = oracle_spec(items_catalog, vec![axiom.clone()], vec![]);

    let valid_inputs = inputs([("items", table_rows(&["k"], vec![row([CellValue::Int(7)])]))]);
    assert_eq!(check_schema_and_axioms(&verification_spec, &valid_inputs), Ok(()));

    let invalid_inputs = inputs([("items", table_rows(&["k"], vec![row([CellValue::Null])]))]);
    assert_axiom_violated(&check_schema_and_axioms(&verification_spec, &invalid_inputs), &axiom);
}

#[test]
fn column_mismatch_and_row_shape_mismatch_are_rejected() {
    let orders_catalog = orders_only_catalog();
    let verification_spec = oracle_spec(orders_catalog.clone(), vec![], vec![]);

    let reordered_cols = inputs([("orders", table_rows(&["amount", "id"], vec![]))]);
    let expected_col_err = OracleError::ColumnMismatch {
        table: TableName::public("orders"),
        expected: vec![ColumnName::new("id"), ColumnName::new("amount")],
        actual: vec![ColumnName::new("amount"), ColumnName::new("id")],
    };
    assert_eq!(
        check_schema_and_axioms(&verification_spec, &reordered_cols),
        Err(expected_col_err.clone()),
    );
    assert_eq!(
        execute_in_duckdb("SELECT id FROM orders", &orders_catalog, &reordered_cols),
        Err(expected_col_err),
    );

    let bad_row_inputs =
        inputs([("orders", table_rows(&["id", "amount"], vec![row([CellValue::Int(1)])]))]);
    let expected_row_err =
        OracleError::RowShapeMismatch { table: TableName::public("orders"), row_index: 0 };
    assert_eq!(
        check_schema_and_axioms(&verification_spec, &bad_row_inputs),
        Err(expected_row_err.clone()),
    );
    assert_eq!(
        execute_in_duckdb("SELECT id FROM orders", &orders_catalog, &bad_row_inputs),
        Err(expected_row_err.clone()),
    );

    let wide_row_inputs = inputs([(
        "orders",
        table_rows(
            &["id", "amount"],
            vec![row([CellValue::Int(1), CellValue::Int(2), CellValue::Int(3)])],
        ),
    )]);
    assert_eq!(
        check_schema_and_axioms(&verification_spec, &wide_row_inputs),
        Err(expected_row_err.clone()),
    );
    assert_eq!(
        execute_in_duckdb("SELECT id FROM orders", &orders_catalog, &wide_row_inputs),
        Err(expected_row_err),
    );
}

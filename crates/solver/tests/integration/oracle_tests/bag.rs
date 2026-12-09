use sqlws_ir::{CellValue, ColumnName, Counterexample};

use super::{
    fan_out_inputs, left_join_plan, oracle_spec, orders_only_catalog, orders_payments_axioms,
    orders_payments_catalog, select,
};
use crate::oracle::{OracleError, assert_bag_eq, execute_in_duckdb, verify_counterexample};
use crate::support::dsl::{inputs, row, table_rows, unique_law};

#[test]
fn output_bag_mismatch_rejects_missing_duplicate_row() {
    let sql = "SELECT amount FROM orders";
    let law = unique_law(&["amount"], false);
    let verification_spec = oracle_spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table_rows(
            &["id", "amount"],
            vec![
                row([CellValue::Int(1), CellValue::Int(50)]),
                row([CellValue::Int(2), CellValue::Int(50)]),
            ],
        ),
    )]);
    let claimed = table_rows(&["amount"], vec![row([CellValue::Int(50)])]);
    // SQL tables use bag (multiset) semantics: duplicate rows are preserved without DISTINCT.
    let actual =
        table_rows(&["amount"], vec![row([CellValue::Int(50)]), row([CellValue::Int(50)])]);

    assert_eq!(
        assert_bag_eq(&claimed, &actual),
        Err(OracleError::OutputBagMismatch { expected: claimed.clone(), actual }),
    );

    let cx = Counterexample { inputs: input_tables, output: claimed };
    let plan = select("orders", &["amount"]);
    let result = verify_counterexample(sql, &plan, &verification_spec, &law, &cx);
    assert!(
        matches!(result, Err(OracleError::OutputBagMismatch { .. })),
        "expected OutputBagMismatch, got {result:?}",
    );
}

#[test]
fn output_row_order_is_ignored_in_bag_eq_and_verification() {
    let sql = concat!(
        "SELECT o.id AS order_id, p.id AS payment_id ",
        "FROM orders o ",
        "LEFT JOIN payments p ON p.order_id = o.id ",
        "ORDER BY p.id ASC",
    );
    let law = unique_law(&["order_id"], false);
    let verification_spec =
        oracle_spec(orders_payments_catalog(), orders_payments_axioms(), vec![law.clone()]);
    let input_tables = fan_out_inputs();
    let first_row = row([CellValue::Int(1), CellValue::Int(10)]);
    let second_row = row([CellValue::Int(1), CellValue::Int(20)]);
    let forward =
        table_rows(&["order_id", "payment_id"], vec![first_row.clone(), second_row.clone()]);
    let reversed = table_rows(&["order_id", "payment_id"], vec![second_row, first_row]);

    assert_eq!(
        execute_in_duckdb(sql, &verification_spec.catalog, &input_tables),
        Ok(forward.clone()),
    );
    assert_eq!(assert_bag_eq(&reversed, &forward), Ok(()));

    let cx = Counterexample { inputs: input_tables, output: reversed };
    assert_eq!(
        verify_counterexample(sql, &left_join_plan(), &verification_spec, &law, &cx),
        Ok(())
    );
}

#[test]
fn output_columns_mismatch_is_rejected() {
    let expected_table = table_rows(&["order_id"], vec![row([CellValue::Int(1)])]);
    let actual_table = table_rows(&["id"], vec![row([CellValue::Int(1)])]);
    assert_eq!(
        assert_bag_eq(&expected_table, &actual_table),
        Err(OracleError::OutputColumnsMismatch {
            expected: vec![ColumnName::new("order_id")],
            actual: vec![ColumnName::new("id")],
        }),
    );

    let law = unique_law(&["id"], false);
    let verification_spec = oracle_spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table_rows(&["id", "amount"], vec![row([CellValue::Int(1), CellValue::Int(10)])]),
    )]);
    let cx = Counterexample { inputs: input_tables, output: expected_table };
    let plan = select("orders", &["id"]);
    let result =
        verify_counterexample("SELECT id FROM orders", &plan, &verification_spec, &law, &cx);
    assert!(
        matches!(result, Err(OracleError::OutputColumnsMismatch { .. })),
        "expected OutputColumnsMismatch, got {result:?}",
    );
}

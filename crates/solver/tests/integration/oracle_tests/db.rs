use std::collections::BTreeMap;

use sqlws_ir::{Catalog, CellValue, ColumnName, Counterexample, SqlType, TableInstance, TableName};

use super::{
    LEFT_JOIN_SQL, oracle_spec, orders_only_catalog, orders_payments_catalog,
    orders_preserves_sum_law,
};
use crate::oracle::{
    DuckDbSession, OracleError, assert_bag_eq, evaluate_law, execute_in_duckdb,
    verify_counterexample,
};
use crate::support::dsl::{
    catalog, inputs, not_null_col, null_col, row, table_rows, table_schema, unique_law,
};

fn assert_batch_matches_oracle(
    session: &mut DuckDbSession,
    sql: &str,
    cat: &Catalog,
    datasets: &[BTreeMap<TableName, TableInstance>],
) {
    let actuals = session.execute_batch(sql, cat, datasets).expect("session batch must succeed");
    assert_eq!(actuals.len(), datasets.len());
    for (dataset, actual) in datasets.iter().zip(actuals.iter()) {
        let expected = execute_in_duckdb(sql, cat, dataset).expect("oracle must succeed");
        assert_eq!(assert_bag_eq(&expected, actual), Ok(()));
    }
}

#[test]
fn large_i128_hugeint_sum_round_trips_without_truncation() {
    let orders_catalog = orders_only_catalog();
    let first_amount = i128::from(i64::MAX / 2) + 10;
    let second_amount = i128::from(i64::MAX / 2) + 20;
    let expected_sum = first_amount + second_amount;
    assert!(expected_sum > i128::from(i64::MAX));

    let input_tables = inputs([(
        "orders",
        table_rows(
            &["id", "amount"],
            vec![
                row([CellValue::Int(1), CellValue::Int(first_amount)]),
                row([CellValue::Int(2), CellValue::Int(second_amount)]),
            ],
        ),
    )]);
    let sql = "SELECT SUM(amount) AS total FROM orders";
    let expected_output = table_rows(&["total"], vec![row([CellValue::Int(expected_sum)])]);
    let actual_output = execute_in_duckdb(sql, &orders_catalog, &input_tables);

    assert_eq!(actual_output, Ok(expected_output.clone()));
    assert_eq!(
        evaluate_law(&input_tables, &expected_output, &orders_preserves_sum_law()),
        Ok(true)
    );
}

#[test]
fn quoted_identifiers_with_embedded_quotes_and_spaces_round_trip() {
    let table_name = r#"order "items" table"#;
    let id_col = r#"item "id""#;
    let price_col = "unit price";
    let active_col = r#"is "active""#;
    let note_col = "note text";

    let quoted_catalog = catalog(vec![table_schema(
        table_name,
        vec![
            not_null_col(id_col, SqlType::Int),
            not_null_col(price_col, SqlType::Int),
            not_null_col(active_col, SqlType::Bool),
            null_col(note_col, SqlType::Text),
        ],
    )]);
    let rows = table_rows(
        &[id_col, price_col, active_col, note_col],
        vec![
            row([
                CellValue::Int(1),
                CellValue::Int(50),
                CellValue::Bool(true),
                CellValue::Text("paid".to_owned()),
            ]),
            row([CellValue::Int(1), CellValue::Int(75), CellValue::Bool(false), CellValue::Null]),
        ],
    );
    let input_tables = inputs([(table_name, rows.clone())]);
    let sql = concat!(
        r#"SELECT "item ""id""", "unit price", "is ""active""", "note text" "#,
        r#"FROM "order ""items"" table" "#,
        r#"ORDER BY "unit price" ASC"#,
    );

    assert_eq!(execute_in_duckdb(sql, &quoted_catalog, &input_tables), Ok(rows.clone()));

    let law = unique_law(&[id_col], false);
    let verification_spec = oracle_spec(quoted_catalog, vec![], vec![law.clone()]);
    let cx = Counterexample { inputs: input_tables, output: rows };
    assert_eq!(verify_counterexample(sql, &verification_spec, &law, &cx), Ok(()));
}

#[test]
fn execute_in_duckdb_rejects_type_coercion_duplicate_columns_and_unsupported_values() {
    let orders_catalog = orders_only_catalog();
    let coerced_inputs = inputs([(
        "orders",
        table_rows(
            &["id", "amount"],
            vec![row([CellValue::Int(1), CellValue::Text("123".to_owned())])],
        ),
    )]);
    assert_eq!(
        execute_in_duckdb("SELECT amount FROM orders", &orders_catalog, &coerced_inputs),
        Err(OracleError::CellTypeMismatch {
            table: TableName::public("orders"),
            column: ColumnName::new("amount"),
            expected: SqlType::Int,
            actual: CellValue::Text("123".to_owned()),
        }),
    );

    let empty = BTreeMap::new();
    let dup_result = execute_in_duckdb("SELECT 1 AS a, 2 AS a", &orders_catalog, &empty);
    assert!(
        matches!(dup_result, Err(OracleError::DuckDb(_))),
        "expected DuckDb error for duplicate output columns, got {dup_result:?}",
    );

    let syntax_result = execute_in_duckdb("SELECT FROM", &orders_catalog, &empty);
    assert!(
        matches!(syntax_result, Err(OracleError::DuckDb(_))),
        "expected DuckDb error for invalid SQL, got {syntax_result:?}",
    );

    let double_result =
        execute_in_duckdb("SELECT CAST(1.5 AS DOUBLE) AS price", &orders_catalog, &empty);
    assert!(
        matches!(double_result, Err(OracleError::UnsupportedDuckDbValue(_))),
        "expected UnsupportedDuckDbValue for a DOUBLE, got {double_result:?}",
    );
}

#[test]
fn duckdb_session_matches_oracle_across_batches_errors_and_catalog_changes() {
    let mut session = DuckDbSession::open().expect("session must open");
    let cat = orders_payments_catalog();
    let o1 = row([CellValue::Int(1), CellValue::Int(10)]);
    let o2 = row([CellValue::Int(2), CellValue::Int(20)]);
    let p1 = row([CellValue::Int(10), CellValue::Int(1)]);
    let p2 = row([CellValue::Int(20), CellValue::Int(2)]);

    let empty = inputs([
        ("orders", table_rows(&["id", "amount"], vec![])),
        ("payments", table_rows(&["id", "order_id"], vec![])),
    ]);
    let high = inputs([
        ("orders", table_rows(&["id", "amount"], vec![o2])),
        ("payments", table_rows(&["id", "order_id"], vec![p2])),
    ]);
    let low_no_pay = inputs([
        ("orders", table_rows(&["id", "amount"], vec![o1.clone()])),
        ("payments", table_rows(&["id", "order_id"], vec![])),
    ]);
    let low_with_pay = inputs([
        ("orders", table_rows(&["id", "amount"], vec![o1.clone()])),
        ("payments", table_rows(&["id", "order_id"], vec![p1])),
    ]);

    assert_batch_matches_oracle(
        &mut session,
        LEFT_JOIN_SQL,
        &cat,
        &[empty.clone(), high, low_no_pay.clone(), low_with_pay],
    );
    assert_batch_matches_oracle(&mut session, LEFT_JOIN_SQL, &cat, &[empty.clone(), low_no_pay]);

    let bad = inputs([(
        "orders",
        table_rows(
            &["id", "amount"],
            vec![o1.clone(), row([CellValue::Int(3), CellValue::Text(String::from("bad"))])],
        ),
    )]);
    assert!(matches!(
        session.execute_batch(LEFT_JOIN_SQL, &cat, &[bad]),
        Err(OracleError::CellTypeMismatch { .. })
    ));
    assert_batch_matches_oracle(&mut session, LEFT_JOIN_SQL, &cat, &[empty]);

    let smaller = orders_only_catalog();
    let only_empty = inputs([("orders", table_rows(&["id", "amount"], vec![]))]);
    let only_one = inputs([("orders", table_rows(&["id", "amount"], vec![o1]))]);
    assert_batch_matches_oracle(
        &mut session,
        "SELECT id, amount FROM orders",
        &smaller,
        &[only_one, only_empty],
    );
}

#[test]
fn duckdb_session_failed_second_row_preserves_previously_loaded_rows() {
    let mut session = DuckDbSession::open().expect("session must open");
    let cat = orders_payments_catalog();
    let sql = "SELECT id, amount FROM orders ORDER BY id ASC";
    let payments_sql = "SELECT id, order_id FROM payments ORDER BY id ASC";

    let initial_orders = table_rows(
        &["id", "amount"],
        vec![
            row([CellValue::Int(1), CellValue::Int(10)]),
            row([CellValue::Int(2), CellValue::Int(20)]),
        ],
    );
    let initial_payments =
        table_rows(&["id", "order_id"], vec![row([CellValue::Int(100), CellValue::Int(1)])]);
    let initial =
        inputs([("orders", initial_orders.clone()), ("payments", initial_payments.clone())]);
    assert_eq!(session.execute_one(sql, &cat, &initial), Ok(initial_orders.clone()));

    let invalid_second_table_row = inputs([
        (
            "orders",
            table_rows(&["id", "amount"], vec![row([CellValue::Int(9), CellValue::Int(90)])]),
        ),
        (
            "payments",
            table_rows(
                &["id", "order_id"],
                vec![
                    row([CellValue::Int(200), CellValue::Int(9)]),
                    row([CellValue::Int(201), CellValue::Text(String::from("bad_fk"))]),
                ],
            ),
        ),
    ]);
    assert_eq!(
        session.execute_one(sql, &cat, &invalid_second_table_row),
        Err(OracleError::CellTypeMismatch {
            table: TableName::public("payments"),
            column: ColumnName::new("order_id"),
            expected: SqlType::Int,
            actual: CellValue::Text(String::from("bad_fk")),
        }),
    );

    assert_eq!(session.query_current(sql), Ok(initial_orders));
    assert_eq!(session.query_current(payments_sql), Ok(initial_payments));

    let recovered_orders =
        table_rows(&["id", "amount"], vec![row([CellValue::Int(3), CellValue::Int(30)])]);
    let recovered_payments = table_rows(&["id", "order_id"], vec![]);
    let recovered =
        inputs([("orders", recovered_orders.clone()), ("payments", recovered_payments.clone())]);
    assert_eq!(session.execute_one(sql, &cat, &recovered), Ok(recovered_orders));
    assert_eq!(session.query_current(payments_sql), Ok(recovered_payments));
}

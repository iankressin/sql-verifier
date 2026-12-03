//! Self-tests for the `DuckDB` counterexample verification oracle.

pub mod oracle;

use std::collections::BTreeMap;

use oracle::{
    DuckDbSession, OracleError, assert_bag_eq, check_schema_and_axioms, evaluate_law,
    execute_in_duckdb, verify_counterexample,
};
use sqlws_ir::{
    Axiom, Catalog, CellValue, ColumnDef, ColumnName, Counterexample, Law, Row, SqlType,
    TableInstance, TableName, TableSchema, VerificationSpec,
};

const LEFT_JOIN_SQL: &str = concat!(
    "SELECT o.id AS order_id, p.id AS payment_id ",
    "FROM orders o ",
    "LEFT JOIN payments p ON p.order_id = o.id",
);

fn not_null_col(name: &str, ty: SqlType) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable: false }
}

fn null_col(name: &str, ty: SqlType) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable: true }
}

fn table_schema(name: &str, columns: Vec<ColumnDef>) -> TableSchema {
    TableSchema { name: TableName::new(name), columns }
}

fn catalog(tables: Vec<TableSchema>) -> Catalog {
    Catalog { tables: tables.into_iter().map(|schema| (schema.name.clone(), schema)).collect() }
}

fn row<const N: usize>(entries: [(&str, CellValue); N]) -> Row {
    Row { cells: entries.into_iter().map(|(name, value)| (ColumnName::new(name), value)).collect() }
}

fn table(columns: &[&str], rows: Vec<Row>) -> TableInstance {
    TableInstance { columns: columns.iter().copied().map(ColumnName::new).collect(), rows }
}

fn inputs<const N: usize>(
    entries: [(&str, TableInstance); N],
) -> BTreeMap<TableName, TableInstance> {
    entries.into_iter().map(|(name, instance)| (TableName::new(name), instance)).collect()
}

fn spec(catalog: Catalog, axioms: Vec<Axiom>, laws: Vec<Law>) -> VerificationSpec {
    VerificationSpec { catalog, axioms, laws, max_bound: 4 }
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
    Axiom::ForeignKey {
        child_table: TableName::new("payments"),
        child_column: ColumnName::new("order_id"),
        parent_table: TableName::new("orders"),
        parent_column: ColumnName::new("id"),
    }
}

fn orders_payments_axioms() -> Vec<Axiom> {
    vec![
        Axiom::Unique {
            table: TableName::new("orders"),
            columns: vec![ColumnName::new("id")],
            nulls_distinct: false,
        },
        Axiom::Unique {
            table: TableName::new("payments"),
            columns: vec![ColumnName::new("id")],
            nulls_distinct: false,
        },
        payments_fk_axiom(),
    ]
}

fn fan_out_inputs() -> BTreeMap<TableName, TableInstance> {
    inputs([
        (
            "orders",
            table(
                &["id", "amount"],
                vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Int(100))])],
            ),
        ),
        (
            "payments",
            table(
                &["id", "order_id"],
                vec![
                    row([("id", CellValue::Int(10)), ("order_id", CellValue::Int(1))]),
                    row([("id", CellValue::Int(20)), ("order_id", CellValue::Int(1))]),
                ],
            ),
        ),
    ])
}

fn preserves_sum_law() -> Law {
    Law::PreservesSum {
        input_table: TableName::new("orders"),
        input_column: ColumnName::new("amount"),
        output_column: ColumnName::new("total"),
    }
}

fn assert_axiom_violated(result: &Result<(), OracleError>, expected: &Axiom) {
    assert!(
        matches!(result, Err(OracleError::AxiomViolated { axiom, .. }) if axiom == expected),
        "expected AxiomViolated({expected:?}), got {result:?}",
    );
}

#[test]
fn valid_unique_counterexample_from_left_join_fan_out_passes() {
    let law = Law::Unique { columns: vec![ColumnName::new("order_id")], nulls_distinct: false };
    let verification_spec =
        spec(orders_payments_catalog(), orders_payments_axioms(), vec![law.clone()]);
    let output = table(
        &["order_id", "payment_id"],
        vec![
            row([("order_id", CellValue::Int(1)), ("payment_id", CellValue::Int(10))]),
            row([("order_id", CellValue::Int(1)), ("payment_id", CellValue::Int(20))]),
        ],
    );
    let cx = Counterexample { inputs: fan_out_inputs(), output };

    assert_eq!(verify_counterexample(LEFT_JOIN_SQL, &verification_spec, &law, &cx), Ok(()));
}

#[test]
fn false_unique_counterexample_is_rejected() {
    let law = Law::Unique { columns: vec![ColumnName::new("order_id")], nulls_distinct: false };
    let verification_spec =
        spec(orders_payments_catalog(), orders_payments_axioms(), vec![law.clone()]);
    let input_tables = inputs([
        (
            "orders",
            table(
                &["id", "amount"],
                vec![
                    row([("id", CellValue::Int(1)), ("amount", CellValue::Int(100))]),
                    row([("id", CellValue::Int(2)), ("amount", CellValue::Int(200))]),
                ],
            ),
        ),
        (
            "payments",
            table(
                &["id", "order_id"],
                vec![row([("id", CellValue::Int(10)), ("order_id", CellValue::Int(1))])],
            ),
        ),
    ]);
    let output = table(
        &["order_id", "payment_id"],
        vec![
            row([("order_id", CellValue::Int(1)), ("payment_id", CellValue::Int(10))]),
            row([("order_id", CellValue::Int(2)), ("payment_id", CellValue::Null)]),
        ],
    );
    let cx = Counterexample { inputs: input_tables, output };

    assert_eq!(
        verify_counterexample(LEFT_JOIN_SQL, &verification_spec, &law, &cx),
        Err(OracleError::LawNotViolated { law }),
    );
}

#[test]
fn unique_single_null_key_respects_nulls_distinct_flag() {
    let items_catalog = catalog(vec![table_schema("items", vec![null_col("k", SqlType::Int)])]);
    let rows = table(&["k"], vec![row([("k", CellValue::Null)]), row([("k", CellValue::Null)])]);
    let cx = Counterexample { inputs: inputs([("items", rows.clone())]), output: rows };
    let sql = "SELECT k FROM items";

    // SQL UNIQUE NULLS NOT DISTINCT treats two NULL keys as duplicates; NULLS DISTINCT does not.
    let nulls_equal_law =
        Law::Unique { columns: vec![ColumnName::new("k")], nulls_distinct: false };
    let nulls_equal_spec = spec(items_catalog.clone(), vec![], vec![nulls_equal_law.clone()]);
    assert_eq!(verify_counterexample(sql, &nulls_equal_spec, &nulls_equal_law, &cx), Ok(()));

    let nulls_distinct_law =
        Law::Unique { columns: vec![ColumnName::new("k")], nulls_distinct: true };
    let nulls_distinct_spec = spec(items_catalog, vec![], vec![nulls_distinct_law.clone()]);
    assert_eq!(
        verify_counterexample(sql, &nulls_distinct_spec, &nulls_distinct_law, &cx),
        Err(OracleError::LawNotViolated { law: nulls_distinct_law }),
    );
}

#[test]
fn unique_composite_null_key_respects_nulls_distinct_flag() {
    let pairs_catalog = catalog(vec![table_schema(
        "pairs",
        vec![null_col("a", SqlType::Int), not_null_col("b", SqlType::Int)],
    )]);
    let rows = table(
        &["a", "b"],
        vec![
            row([("a", CellValue::Null), ("b", CellValue::Int(1))]),
            row([("a", CellValue::Null), ("b", CellValue::Int(1))]),
        ],
    );
    let cx = Counterexample { inputs: inputs([("pairs", rows.clone())]), output: rows };
    let sql = "SELECT a, b FROM pairs";
    let key_columns = vec![ColumnName::new("a"), ColumnName::new("b")];

    // Under SQL NULLS DISTINCT, any NULL in a composite key makes that tuple distinct.
    let nulls_equal_law = Law::Unique { columns: key_columns.clone(), nulls_distinct: false };
    let nulls_equal_spec = spec(pairs_catalog.clone(), vec![], vec![nulls_equal_law.clone()]);
    assert_eq!(verify_counterexample(sql, &nulls_equal_spec, &nulls_equal_law, &cx), Ok(()));

    let nulls_distinct_law = Law::Unique { columns: key_columns, nulls_distinct: true };
    let nulls_distinct_spec = spec(pairs_catalog, vec![], vec![nulls_distinct_law.clone()]);
    assert_eq!(
        verify_counterexample(sql, &nulls_distinct_spec, &nulls_distinct_law, &cx),
        Err(OracleError::LawNotViolated { law: nulls_distinct_law }),
    );
}

#[test]
fn input_unique_axiom_violation_is_rejected() {
    let unique_axiom = Axiom::Unique {
        table: TableName::new("orders"),
        columns: vec![ColumnName::new("id")],
        nulls_distinct: false,
    };
    let law = Law::Unique { columns: vec![ColumnName::new("id")], nulls_distinct: false };
    let verification_spec =
        spec(orders_only_catalog(), vec![unique_axiom.clone()], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![
                row([("id", CellValue::Int(1)), ("amount", CellValue::Int(10))]),
                row([("id", CellValue::Int(1)), ("amount", CellValue::Int(20))]),
            ],
        ),
    )]);

    assert_axiom_violated(
        &check_schema_and_axioms(&verification_spec, &input_tables),
        &unique_axiom,
    );

    let cx = Counterexample {
        inputs: input_tables,
        output: table(
            &["id"],
            vec![row([("id", CellValue::Int(1))]), row([("id", CellValue::Int(1))])],
        ),
    };
    assert_axiom_violated(
        &verify_counterexample("SELECT id FROM orders", &verification_spec, &law, &cx),
        &unique_axiom,
    );
}

#[test]
fn schema_not_null_violation_is_rejected() {
    let law = Law::NotNull { column: ColumnName::new("amount") };
    let verification_spec = spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![
                row([("id", CellValue::Int(1)), ("amount", CellValue::Int(10))]),
                row([("id", CellValue::Int(2)), ("amount", CellValue::Null)]),
            ],
        ),
    )]);
    let expected_error = OracleError::SchemaNotNullViolated {
        table: TableName::new("orders"),
        column: ColumnName::new("amount"),
        row_index: 1,
    };

    assert_eq!(
        check_schema_and_axioms(&verification_spec, &input_tables),
        Err(expected_error.clone()),
    );

    let cx = Counterexample {
        inputs: input_tables,
        output: table(
            &["amount"],
            vec![row([("amount", CellValue::Int(10))]), row([("amount", CellValue::Null)])],
        ),
    };
    assert_eq!(
        verify_counterexample("SELECT amount FROM orders", &verification_spec, &law, &cx),
        Err(expected_error),
    );
}

#[test]
fn foreign_key_allows_null_child() {
    let law = Law::NotNull { column: ColumnName::new("order_id") };
    let verification_spec =
        spec(nullable_fk_catalog(), vec![payments_fk_axiom()], vec![law.clone()]);
    // SQL foreign keys are satisfied when the child column is NULL.
    let input_tables = inputs([
        ("orders", table(&["id"], vec![row([("id", CellValue::Int(1))])])),
        (
            "payments",
            table(
                &["id", "order_id"],
                vec![row([("id", CellValue::Int(10)), ("order_id", CellValue::Null)])],
            ),
        ),
    ]);
    assert_eq!(check_schema_and_axioms(&verification_spec, &input_tables), Ok(()));

    let cx = Counterexample {
        inputs: input_tables,
        output: table(&["order_id"], vec![row([("order_id", CellValue::Null)])]),
    };
    assert_eq!(
        verify_counterexample("SELECT order_id FROM payments", &verification_spec, &law, &cx),
        Ok(()),
    );
}

#[test]
fn foreign_key_rejects_dangling_non_null_child() {
    let fk_axiom = payments_fk_axiom();
    let law = Law::NotNull { column: ColumnName::new("order_id") };
    let verification_spec = spec(nullable_fk_catalog(), vec![fk_axiom.clone()], vec![law.clone()]);
    let input_tables = inputs([
        ("orders", table(&["id"], vec![row([("id", CellValue::Int(1))])])),
        (
            "payments",
            table(
                &["id", "order_id"],
                vec![row([("id", CellValue::Int(10)), ("order_id", CellValue::Int(99))])],
            ),
        ),
    ]);
    assert_axiom_violated(&check_schema_and_axioms(&verification_spec, &input_tables), &fk_axiom);

    let cx = Counterexample {
        inputs: input_tables,
        output: table(&["order_id"], vec![row([("order_id", CellValue::Int(99))])]),
    };
    assert_axiom_violated(
        &verify_counterexample("SELECT order_id FROM payments", &verification_spec, &law, &cx),
        &fk_axiom,
    );
}

#[test]
fn output_bag_mismatch_rejects_missing_duplicate_row() {
    let sql = "SELECT amount FROM orders";
    let law = Law::Unique { columns: vec![ColumnName::new("amount")], nulls_distinct: false };
    let verification_spec = spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![
                row([("id", CellValue::Int(1)), ("amount", CellValue::Int(50))]),
                row([("id", CellValue::Int(2)), ("amount", CellValue::Int(50))]),
            ],
        ),
    )]);
    let claimed = table(&["amount"], vec![row([("amount", CellValue::Int(50))])]);
    // SQL tables use bag (multiset) semantics: duplicate rows are preserved without DISTINCT.
    let actual = table(
        &["amount"],
        vec![row([("amount", CellValue::Int(50))]), row([("amount", CellValue::Int(50))])],
    );

    assert_eq!(
        assert_bag_eq(&claimed, &actual),
        Err(OracleError::OutputBagMismatch { expected: claimed.clone(), actual }),
    );

    let cx = Counterexample { inputs: input_tables, output: claimed };
    let result = verify_counterexample(sql, &verification_spec, &law, &cx);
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
    let law = Law::Unique { columns: vec![ColumnName::new("order_id")], nulls_distinct: false };
    let verification_spec =
        spec(orders_payments_catalog(), orders_payments_axioms(), vec![law.clone()]);
    let input_tables = fan_out_inputs();
    let first_row = row([("order_id", CellValue::Int(1)), ("payment_id", CellValue::Int(10))]);
    let second_row = row([("order_id", CellValue::Int(1)), ("payment_id", CellValue::Int(20))]);
    let forward = table(&["order_id", "payment_id"], vec![first_row.clone(), second_row.clone()]);
    let reversed = table(&["order_id", "payment_id"], vec![second_row, first_row]);

    assert_eq!(
        execute_in_duckdb(sql, &verification_spec.catalog, &input_tables),
        Ok(forward.clone()),
    );
    assert_eq!(assert_bag_eq(&reversed, &forward), Ok(()));

    let cx = Counterexample { inputs: input_tables, output: reversed };
    assert_eq!(verify_counterexample(sql, &verification_spec, &law, &cx), Ok(()));
}

#[test]
fn preserves_sum_catches_left_join_fan_out() {
    let sql = concat!(
        "SELECT o.id AS order_id, o.amount AS total ",
        "FROM orders o ",
        "LEFT JOIN payments p ON p.order_id = o.id",
    );
    let law = preserves_sum_law();
    let verification_spec =
        spec(orders_payments_catalog(), orders_payments_axioms(), vec![law.clone()]);
    let output = table(
        &["order_id", "total"],
        vec![
            row([("order_id", CellValue::Int(1)), ("total", CellValue::Int(100))]),
            row([("order_id", CellValue::Int(1)), ("total", CellValue::Int(100))]),
        ],
    );
    let cx = Counterexample { inputs: fan_out_inputs(), output };

    assert_eq!(verify_counterexample(sql, &verification_spec, &law, &cx), Ok(()));
}

#[test]
fn preserves_sum_and_not_null_on_empty_orders_table() {
    let empty_catalog = orders_only_catalog();
    let input_tables = inputs([("orders", table(&["id", "amount"], vec![]))]);
    let sum_law = preserves_sum_law();

    let scan_sql = "SELECT amount AS total FROM orders";
    let empty_output = table(&["total"], vec![]);
    let scan_actual = execute_in_duckdb(scan_sql, &empty_catalog, &input_tables);
    assert_eq!(scan_actual, Ok(empty_output.clone()));
    assert_eq!(evaluate_law(&input_tables, &empty_output, &sum_law), Ok(true));

    // SQL SUM over zero non-NULL rows returns NULL, whereas COUNT returns 0.
    let sum_sql = "SELECT SUM(amount) AS total FROM orders";
    let null_output = table(&["total"], vec![row([("total", CellValue::Null)])]);
    let sum_actual = execute_in_duckdb(sum_sql, &empty_catalog, &input_tables);
    assert_eq!(sum_actual, Ok(null_output.clone()));
    assert_eq!(evaluate_law(&input_tables, &null_output, &sum_law), Ok(true));

    let not_null_law = Law::NotNull { column: ColumnName::new("total") };
    let not_null_spec = spec(empty_catalog, vec![], vec![not_null_law.clone()]);
    let cx = Counterexample { inputs: input_tables, output: null_output };
    assert_eq!(verify_counterexample(sum_sql, &not_null_spec, &not_null_law, &cx), Ok(()));
}

#[test]
fn left_join_unmatched_right_column_violates_not_null() {
    let law = Law::NotNull { column: ColumnName::new("payment_id") };
    let verification_spec =
        spec(orders_payments_catalog(), orders_payments_axioms(), vec![law.clone()]);
    let input_tables = inputs([
        (
            "orders",
            table(
                &["id", "amount"],
                vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Int(100))])],
            ),
        ),
        ("payments", table(&["id", "order_id"], vec![])),
    ]);
    // LEFT JOIN emits one row with NULL-padded right columns when no right-hand row satisfies ON.
    let output = table(
        &["order_id", "payment_id"],
        vec![row([("order_id", CellValue::Int(1)), ("payment_id", CellValue::Null)])],
    );
    let cx = Counterexample { inputs: input_tables, output };

    assert_eq!(verify_counterexample(LEFT_JOIN_SQL, &verification_spec, &law, &cx), Ok(()));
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
        table(
            &["id", "amount"],
            vec![
                row([("id", CellValue::Int(1)), ("amount", CellValue::Int(first_amount))]),
                row([("id", CellValue::Int(2)), ("amount", CellValue::Int(second_amount))]),
            ],
        ),
    )]);
    let sql = "SELECT SUM(amount) AS total FROM orders";
    let expected_output = table(&["total"], vec![row([("total", CellValue::Int(expected_sum))])]);
    let actual_output = execute_in_duckdb(sql, &orders_catalog, &input_tables);

    assert_eq!(actual_output, Ok(expected_output.clone()));
    assert_eq!(evaluate_law(&input_tables, &expected_output, &preserves_sum_law()), Ok(true));
}

#[test]
fn output_columns_mismatch_is_rejected() {
    let expected_table = table(&["order_id"], vec![row([("order_id", CellValue::Int(1))])]);
    let actual_table = table(&["id"], vec![row([("id", CellValue::Int(1))])]);
    assert_eq!(
        assert_bag_eq(&expected_table, &actual_table),
        Err(OracleError::OutputColumnsMismatch {
            expected: vec![ColumnName::new("order_id")],
            actual: vec![ColumnName::new("id")],
        }),
    );

    let law = Law::Unique { columns: vec![ColumnName::new("id")], nulls_distinct: false };
    let verification_spec = spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Int(10))])],
        ),
    )]);
    let cx = Counterexample { inputs: input_tables, output: expected_table };
    let result = verify_counterexample("SELECT id FROM orders", &verification_spec, &law, &cx);
    assert!(
        matches!(result, Err(OracleError::OutputColumnsMismatch { .. })),
        "expected OutputColumnsMismatch, got {result:?}",
    );
}

#[test]
fn unknown_input_table_is_rejected() {
    let law = Law::NotNull { column: ColumnName::new("id") };
    let verification_spec = spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([
        (
            "orders",
            table(
                &["id", "amount"],
                vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Int(10))])],
            ),
        ),
        ("ghost", table(&["id"], vec![row([("id", CellValue::Int(1))])])),
    ]);
    let expected_error = OracleError::UnknownInputTable(TableName::new("ghost"));

    assert_eq!(
        check_schema_and_axioms(&verification_spec, &input_tables),
        Err(expected_error.clone()),
    );

    let cx = Counterexample {
        inputs: input_tables,
        output: table(&["id"], vec![row([("id", CellValue::Int(1))])]),
    };
    assert_eq!(
        verify_counterexample("SELECT id FROM orders", &verification_spec, &law, &cx),
        Err(expected_error),
    );
}

#[test]
fn cell_type_mismatch_is_rejected() {
    let law = Law::NotNull { column: ColumnName::new("amount") };
    let verification_spec = spec(orders_only_catalog(), vec![], vec![law.clone()]);
    let input_tables = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Text("abc".to_owned()))])],
        ),
    )]);
    let expected_error = OracleError::CellTypeMismatch {
        table: TableName::new("orders"),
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
        output: table(&["amount"], vec![row([("amount", CellValue::Text("abc".to_owned()))])]),
    };
    assert_eq!(
        verify_counterexample("SELECT amount FROM orders", &verification_spec, &law, &cx),
        Err(expected_error),
    );
}

#[test]
fn non_integer_value_in_sum_is_rejected() {
    let sum_law = preserves_sum_law();

    let valid_inputs = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Int(10))])],
        ),
    )]);
    let text_output = table(&["total"], vec![row([("total", CellValue::Text("ten".to_owned()))])]);
    assert_eq!(
        evaluate_law(&valid_inputs, &text_output, &sum_law),
        Err(OracleError::NonIntegerValueInSum {
            column: ColumnName::new("total"),
            value: CellValue::Text("ten".to_owned()),
        }),
    );

    let bool_inputs = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Bool(true))])],
        ),
    )]);
    let int_output = table(&["total"], vec![row([("total", CellValue::Int(1))])]);
    assert_eq!(
        evaluate_law(&bool_inputs, &int_output, &sum_law),
        Err(OracleError::NonIntegerValueInSum {
            column: ColumnName::new("amount"),
            value: CellValue::Bool(true),
        }),
    );
}

#[test]
fn integer_overflow_in_preserves_sum_is_rejected() {
    let sum_law = preserves_sum_law();

    let overflow_inputs = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![
                row([("id", CellValue::Int(1)), ("amount", CellValue::Int(i128::MAX))]),
                row([("id", CellValue::Int(2)), ("amount", CellValue::Int(1))]),
            ],
        ),
    )]);
    let zero_output = table(&["total"], vec![row([("total", CellValue::Int(0))])]);
    assert_eq!(
        evaluate_law(&overflow_inputs, &zero_output, &sum_law),
        Err(OracleError::IntegerOverflow),
    );

    let zero_inputs = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Int(0))])],
        ),
    )]);
    let underflow_output = table(
        &["total"],
        vec![row([("total", CellValue::Int(i128::MIN))]), row([("total", CellValue::Int(-1))])],
    );
    assert_eq!(
        evaluate_law(&zero_inputs, &underflow_output, &sum_law),
        Err(OracleError::IntegerOverflow),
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
    let rows = table(
        &[id_col, price_col, active_col, note_col],
        vec![
            row([
                (id_col, CellValue::Int(1)),
                (price_col, CellValue::Int(50)),
                (active_col, CellValue::Bool(true)),
                (note_col, CellValue::Text("paid".to_owned())),
            ]),
            row([
                (id_col, CellValue::Int(1)),
                (price_col, CellValue::Int(75)),
                (active_col, CellValue::Bool(false)),
                (note_col, CellValue::Null),
            ]),
        ],
    );
    let input_tables = inputs([(table_name, rows.clone())]);
    let sql = concat!(
        r#"SELECT "item ""id""", "unit price", "is ""active""", "note text" "#,
        r#"FROM "order ""items"" table" "#,
        r#"ORDER BY "unit price" ASC"#,
    );

    assert_eq!(execute_in_duckdb(sql, &quoted_catalog, &input_tables), Ok(rows.clone()));

    let law = Law::Unique { columns: vec![ColumnName::new(id_col)], nulls_distinct: false };
    let verification_spec = spec(quoted_catalog, vec![], vec![law.clone()]);
    let cx = Counterexample { inputs: input_tables, output: rows };
    assert_eq!(verify_counterexample(sql, &verification_spec, &law, &cx), Ok(()));
}

#[test]
fn not_null_axiom_enforces_non_null_on_nullable_column() {
    let items_catalog = catalog(vec![table_schema("items", vec![null_col("k", SqlType::Int)])]);
    let axiom = Axiom::NotNull { table: TableName::new("items"), column: ColumnName::new("k") };
    let verification_spec = spec(items_catalog, vec![axiom.clone()], vec![]);

    let valid_inputs = inputs([("items", table(&["k"], vec![row([("k", CellValue::Int(7))])]))]);
    assert_eq!(check_schema_and_axioms(&verification_spec, &valid_inputs), Ok(()));

    let invalid_inputs = inputs([("items", table(&["k"], vec![row([("k", CellValue::Null)])]))]);
    assert_axiom_violated(&check_schema_and_axioms(&verification_spec, &invalid_inputs), &axiom);
}

#[test]
fn column_mismatch_and_row_shape_mismatch_are_rejected() {
    let orders_catalog = orders_only_catalog();
    let verification_spec = spec(orders_catalog.clone(), vec![], vec![]);

    let reordered_cols = inputs([("orders", table(&["amount", "id"], vec![]))]);
    let expected_col_err = OracleError::ColumnMismatch {
        table: TableName::new("orders"),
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
        inputs([("orders", table(&["id", "amount"], vec![row([("id", CellValue::Int(1))])]))]);
    let expected_row_err =
        OracleError::RowShapeMismatch { table: TableName::new("orders"), row_index: 0 };
    assert_eq!(
        check_schema_and_axioms(&verification_spec, &bad_row_inputs),
        Err(expected_row_err.clone()),
    );
    assert_eq!(
        execute_in_duckdb("SELECT id FROM orders", &orders_catalog, &bad_row_inputs),
        Err(expected_row_err),
    );
}

#[test]
fn execute_in_duckdb_rejects_type_coercion_duplicate_columns_and_unsupported_values() {
    let orders_catalog = orders_only_catalog();
    let coerced_inputs = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Text("123".to_owned()))])],
        ),
    )]);
    assert_eq!(
        execute_in_duckdb("SELECT amount FROM orders", &orders_catalog, &coerced_inputs),
        Err(OracleError::CellTypeMismatch {
            table: TableName::new("orders"),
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

    let decimal_result = execute_in_duckdb("SELECT 1.5 AS price", &orders_catalog, &empty);
    assert!(
        matches!(decimal_result, Err(OracleError::UnsupportedDuckDbValue(_))),
        "expected UnsupportedDuckDbValue for fractional decimal, got {decimal_result:?}",
    );
}

#[test]
fn missing_law_column_and_missing_input_table_errors_are_reported() {
    let input_tables = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Int(10))])],
        ),
    )]);
    let output = table(&["total"], vec![row([("total", CellValue::Int(10))])]);

    let missing_not_null = Law::NotNull { column: ColumnName::new("nope") };
    assert_eq!(
        evaluate_law(&input_tables, &output, &missing_not_null),
        Err(OracleError::MissingLawColumn { column: ColumnName::new("nope") }),
    );

    let missing_unique =
        Law::Unique { columns: vec![ColumnName::new("nope")], nulls_distinct: false };
    assert_eq!(
        evaluate_law(&input_tables, &output, &missing_unique),
        Err(OracleError::MissingLawColumn { column: ColumnName::new("nope") }),
    );

    let sum_law = preserves_sum_law();
    assert_eq!(
        evaluate_law(&BTreeMap::new(), &output, &sum_law),
        Err(OracleError::MissingInputTableForLaw { table: TableName::new("orders") }),
    );
}

#[test]
fn omitted_catalog_tables_empty_outputs_and_bag_multiplicities_work() {
    let sum_law = preserves_sum_law();
    let not_null_law = Law::NotNull { column: ColumnName::new("total") };
    let unique_law = Law::Unique { columns: vec![ColumnName::new("total")], nulls_distinct: false };

    let omitted_spec = spec(orders_only_catalog(), vec![], vec![not_null_law.clone()]);
    let omitted_cx = Counterexample {
        inputs: BTreeMap::new(),
        output: table(&["total"], vec![row([("total", CellValue::Null)])]),
    };
    assert_eq!(
        verify_counterexample(
            "SELECT SUM(amount) AS total FROM orders",
            &omitted_spec,
            &not_null_law,
            &omitted_cx,
        ),
        Ok(()),
    );
    assert_eq!(
        verify_counterexample(
            "SELECT SUM(amount) AS total FROM orders",
            &omitted_spec,
            &sum_law,
            &omitted_cx,
        ),
        Err(OracleError::LawNotViolated { law: sum_law.clone() }),
    );

    let empty_output = table(&["total"], vec![]);
    let all_null_orders = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![row([("id", CellValue::Int(1)), ("amount", CellValue::Null)])],
        ),
    )]);
    assert_eq!(evaluate_law(&all_null_orders, &empty_output, &not_null_law), Ok(true));
    assert_eq!(evaluate_law(&all_null_orders, &empty_output, &unique_law), Ok(true));
    assert_eq!(evaluate_law(&all_null_orders, &empty_output, &sum_law), Ok(true));

    let row_one = row([("k", CellValue::Int(1))]);
    let row_two = row([("k", CellValue::Int(2))]);
    let expected_bag = table(&["k"], vec![row_one.clone(), row_one.clone(), row_two.clone()]);
    let actual_bag = table(&["k"], vec![row_one, row_two.clone(), row_two]);
    assert_eq!(
        assert_bag_eq(&expected_bag, &actual_bag),
        Err(OracleError::OutputBagMismatch { expected: expected_bag, actual: actual_bag }),
    );
}

#[cfg(test)]
fn assert_batch_matches_oracle(
    session: &DuckDbSession,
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
fn duckdb_session_matches_oracle_across_batches_errors_and_catalog_changes() {
    let session = DuckDbSession::open().expect("session must open");
    let cat = orders_payments_catalog();
    let o1 = row([("id", CellValue::Int(1)), ("amount", CellValue::Int(10))]);
    let o2 = row([("id", CellValue::Int(2)), ("amount", CellValue::Int(20))]);
    let p1 = row([("id", CellValue::Int(10)), ("order_id", CellValue::Int(1))]);
    let p2 = row([("id", CellValue::Int(20)), ("order_id", CellValue::Int(2))]);

    let empty = inputs([
        ("orders", table(&["id", "amount"], vec![])),
        ("payments", table(&["id", "order_id"], vec![])),
    ]);
    let high = inputs([
        ("orders", table(&["id", "amount"], vec![o2])),
        ("payments", table(&["id", "order_id"], vec![p2])),
    ]);
    let low_no_pay = inputs([
        ("orders", table(&["id", "amount"], vec![o1.clone()])),
        ("payments", table(&["id", "order_id"], vec![])),
    ]);
    let low_with_pay = inputs([
        ("orders", table(&["id", "amount"], vec![o1.clone()])),
        ("payments", table(&["id", "order_id"], vec![p1])),
    ]);

    assert_batch_matches_oracle(
        &session,
        LEFT_JOIN_SQL,
        &cat,
        &[empty.clone(), high, low_no_pay.clone(), low_with_pay],
    );
    assert_batch_matches_oracle(&session, LEFT_JOIN_SQL, &cat, &[empty.clone(), low_no_pay]);

    let bad = inputs([(
        "orders",
        table(
            &["id", "amount"],
            vec![
                o1.clone(),
                row([("id", CellValue::Int(3)), ("amount", CellValue::Text(String::from("bad")))]),
            ],
        ),
    )]);
    assert!(matches!(
        session.execute_batch(LEFT_JOIN_SQL, &cat, &[bad]),
        Err(OracleError::CellTypeMismatch { .. })
    ));
    assert_batch_matches_oracle(&session, LEFT_JOIN_SQL, &cat, &[empty]);

    let smaller = orders_only_catalog();
    let only_empty = inputs([("orders", table(&["id", "amount"], vec![]))]);
    let only_one = inputs([("orders", table(&["id", "amount"], vec![o1]))]);
    assert_batch_matches_oracle(
        &session,
        "SELECT id, amount FROM orders",
        &smaller,
        &[only_one, only_empty],
    );
}

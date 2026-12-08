use std::collections::BTreeMap;

use sqlws_ir::{
    Catalog, CellValue, ColumnName, Counterexample, Numeric, SqlType, TableInstance, TableName,
};

use super::oracle_spec;
use crate::oracle::{
    DuckDbSession, OracleError, OutputTypeHints, check_schema_and_axioms, evaluate_law,
    execute_in_duckdb, verify_counterexample,
};
use crate::support::dsl::{
    catalog, inputs, not_null_col, null_col, numeric_cell, numeric_col, numeric_typmod_col,
    preserves_sum_law, row, table_rows, table_schema, unique_law,
};

fn typeof_text(session: &mut DuckDbSession, expression: &str) -> String {
    let sql = format!("SELECT typeof({expression}) AS ty");
    let result = session.query_current(&sql).unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    match result.rows.as_slice() {
        [only] => match only.cells.as_slice() {
            [CellValue::Text(ty)] => ty.clone(),
            other => panic!("{sql}: unexpected cells {other:?}"),
        },
        other => panic!("{sql}: unexpected rows {other:?}"),
    }
}

#[test]
fn duckdb_keeps_mixed_scale_decimal_and_hugeint_arithmetic_in_exact_decimals() {
    let mut session = DuckDbSession::open().expect("DuckDB session must initialize");
    let cases = [
        ("CAST(1 AS DECIMAL(38, 6)) + CAST(1 AS DECIMAL(38, 1))", "DECIMAL(38,6)"),
        ("CAST(1 AS DECIMAL(38, 6)) - CAST(1 AS DECIMAL(38, 12))", "DECIMAL(38,12)"),
        ("CAST(1 AS HUGEINT) + CAST(1 AS DECIMAL(38, 6))", "DECIMAL(38,6)"),
        ("CAST(1 AS HUGEINT) - CAST(1 AS DECIMAL(38, 0))", "DECIMAL(38,0)"),
        ("- CAST(1 AS DECIMAL(38, 2))", "DECIMAL(38,2)"),
        ("CAST(1 AS HUGEINT) < CAST(1 AS DECIMAL(38, 6))", "BOOLEAN"),
        ("sum(CAST(1 AS DECIMAL(38, 3)))", "DECIMAL(38,3)"),
        ("sum(CAST(1 AS DECIMAL(38, 0)))", "DECIMAL(38,0)"),
        ("sum(CAST(1 AS HUGEINT))", "HUGEINT"),
    ];
    for (expression, expected) in cases {
        assert_eq!(typeof_text(&mut session, expression), expected, "typeof({expression})");
    }
    let exact = session
        .query_current(concat!(
            "SELECT CAST('999999999999.999999' AS DECIMAL(38, 6)) ",
            "+ CAST('0.000000000001' AS DECIMAL(38, 12)) + CAST(5 AS HUGEINT) AS total",
        ))
        .expect("exact decimal arithmetic must succeed");
    let expected = table_rows(&["total"], vec![row([numeric_cell("1000000000004.999999000001")])]);
    assert_eq!(exact, expected);
}

fn scales_catalog() -> Catalog {
    catalog(vec![table_schema(
        "t",
        vec![
            numeric_typmod_col("one", true, 5, 1),
            numeric_typmod_col("two", true, 10, 2),
            numeric_typmod_col("whole", true, 5, 0),
            numeric_col("free", true),
        ],
    )])
}

fn scales_inputs(rows: Vec<sqlws_ir::Row>) -> BTreeMap<TableName, TableInstance> {
    inputs([("t", table_rows(&["one", "two", "whole", "free"], rows))])
}

#[test]
fn numeric_columns_use_full_width_decimals_and_round_trip_canonically() {
    let rows = vec![
        row([numeric_cell("1"), numeric_cell("1"), numeric_cell("-7"), numeric_cell("-0.000001")]),
        row([
            numeric_cell("-0.5"),
            numeric_cell("-12345678.99"),
            numeric_cell("99999"),
            numeric_cell("999999999999.999999"),
        ]),
        row([CellValue::Null, CellValue::Null, CellValue::Null, CellValue::Null]),
    ];
    let cat = scales_catalog();
    let sql = concat!(
        "SELECT one, two, whole, free, one = two AS same, typeof(one) AS t1, ",
        "typeof(two) AS t2, typeof(whole) AS t0, typeof(free) AS tf FROM t",
    );
    let actual = execute_in_duckdb(sql, &cat, &scales_inputs(rows.clone()))
        .expect("numeric round trip must succeed");
    let types = || {
        ["DECIMAL(38,1)", "DECIMAL(38,2)", "DECIMAL(38,0)", "DECIMAL(38,6)"]
            .map(|ty| CellValue::Text(ty.to_owned()))
    };
    let expected_rows: Vec<sqlws_ir::Row> = rows
        .iter()
        .zip([CellValue::Bool(true), CellValue::Bool(false), CellValue::Null])
        .map(|(input, same)| {
            let mut cells = input.cells.clone();
            cells.push(same);
            cells.extend(types());
            sqlws_ir::Row { cells }
        })
        .collect();
    let expected =
        table_rows(&["one", "two", "whole", "free", "same", "t1", "t2", "t0", "tf"], expected_rows);
    assert_eq!(actual, expected);
}

#[test]
fn scale_zero_decimals_decode_as_int_only_where_int_is_expected() {
    let cat = scales_catalog();
    let one_row = scales_inputs(vec![row([
        CellValue::Null,
        CellValue::Null,
        numeric_cell("42"),
        CellValue::Null,
    ])]);
    let mut session = DuckDbSession::open().expect("DuckDB session must initialize");
    let sql = "SELECT whole FROM t";
    let numeric = session.execute_one(sql, &cat, &one_row).expect("unhinted query");
    assert_eq!(numeric, table_rows(&["whole"], vec![row([numeric_cell("42")])]));
    let int_hint =
        OutputTypeHints::from_instance(&table_rows(&["whole"], vec![row([CellValue::Int(42)])]));
    let int = session.execute_one_with_hints(sql, &cat, &one_row, &int_hint).expect("int hint");
    assert_eq!(int, table_rows(&["whole"], vec![row([CellValue::Int(42)])]));
}

#[test]
fn non_finite_and_over_scaled_numerics_have_no_duckdb_representation() {
    let cat = scales_catalog();
    let cases = [
        (Numeric::NaN, "free"),
        (Numeric::Infinity, "free"),
        (Numeric::NegInfinity, "free"),
        (Numeric::Finite(sqlws_ir::Decimal::from_plain_str("0.0000001").expect("decimal")), "free"),
    ];
    for (value, column) in cases {
        let cell = CellValue::Numeric(value);
        let mut cells = vec![CellValue::Null; 4];
        let index = ["one", "two", "whole", "free"].iter().position(|name| *name == column);
        if let Some(slot) = index.and_then(|index| cells.get_mut(index)) {
            *slot = cell.clone();
        }
        let dataset = scales_inputs(vec![sqlws_ir::Row { cells }]);
        let result = execute_in_duckdb("SELECT * FROM t", &cat, &dataset);
        assert_eq!(result, Err(OracleError::UnrepresentableInDuckDb { value: cell }));
    }
}

#[test]
fn cells_outside_their_numeric_typmod_are_rejected() {
    let cat = scales_catalog();
    let spec = oracle_spec(cat, Vec::new(), Vec::new());
    for (column_index, text) in [(1, "1.234"), (1, "100000000"), (0, "0.05"), (2, "100000")] {
        let mut cells = vec![CellValue::Null; 4];
        if let Some(slot) = cells.get_mut(column_index) {
            *slot = numeric_cell(text);
        }
        let dataset = scales_inputs(vec![sqlws_ir::Row { cells }]);
        let result = check_schema_and_axioms(&spec, &dataset);
        assert!(
            matches!(result, Err(OracleError::NumericTypmodViolated { row_index: 0, .. })),
            "{text} in column #{column_index}: {result:?}"
        );
    }
    let stored = scales_inputs(vec![row([
        numeric_cell("-9999.9"),
        numeric_cell("99999999.99"),
        numeric_cell("-99999"),
        numeric_cell("0.000001"),
    ])]);
    assert_eq!(check_schema_and_axioms(&spec, &stored), Ok(()));
}

fn amounts_catalog() -> Catalog {
    catalog(vec![table_schema(
        "orders",
        vec![
            not_null_col("id", SqlType::Int),
            null_col("qty", SqlType::Int),
            numeric_typmod_col("amount", true, 12, 2),
        ],
    )])
}

fn amounts(rows: Vec<sqlws_ir::Row>) -> BTreeMap<TableName, TableInstance> {
    inputs([("orders", table_rows(&["id", "qty", "amount"], rows))])
}

#[test]
fn duckdb_sum_over_numeric_ignores_nulls_and_is_null_without_values() {
    let cat = amounts_catalog();
    let sql = "SELECT SUM(amount) AS total, SUM(qty) AS qty_total FROM orders";
    let with_nulls = amounts(vec![
        row([CellValue::Int(1), CellValue::Int(2), numeric_cell("10.25")]),
        row([CellValue::Int(2), CellValue::Null, numeric_cell("10.25")]),
        row([CellValue::Int(3), CellValue::Int(-5), CellValue::Null]),
        row([CellValue::Int(4), CellValue::Null, numeric_cell("-0.5")]),
    ]);
    let summed = execute_in_duckdb(sql, &cat, &with_nulls).expect("numeric SUM must succeed");
    let expected =
        table_rows(&["total", "qty_total"], vec![row([numeric_cell("20"), CellValue::Int(-3)])]);
    assert_eq!(summed, expected);

    // SQL SUM over zero non-NULL rows returns NULL, for an empty table and an all-NULL column.
    let null_totals =
        table_rows(&["total", "qty_total"], vec![row([CellValue::Null, CellValue::Null])]);
    for dataset in [
        amounts(Vec::new()),
        amounts(vec![row([CellValue::Int(1), CellValue::Null, CellValue::Null])]),
    ] {
        assert_eq!(execute_in_duckdb(sql, &cat, &dataset), Ok(null_totals.clone()));
    }
}

fn single_column(name: &str, cells: Vec<CellValue>) -> TableInstance {
    table_rows(&[name], cells.into_iter().map(|cell| row([cell])).collect())
}

#[test]
fn preserves_sum_compares_mixed_int_and_numeric_sums_exactly() {
    let law = preserves_sum_law("orders", "qty", "total");
    let dataset = amounts(vec![
        row([CellValue::Int(1), CellValue::Int(2), CellValue::Null]),
        row([CellValue::Int(2), CellValue::Null, CellValue::Null]),
        row([CellValue::Int(3), CellValue::Int(1), CellValue::Null]),
    ]);
    let holds =
        |cells: Vec<CellValue>| evaluate_law(&dataset, &single_column("total", cells), &law);
    assert_eq!(holds(vec![numeric_cell("3")]), Ok(true));
    assert_eq!(holds(vec![numeric_cell("1.5"), CellValue::Null, numeric_cell("1.5")]), Ok(true));
    assert_eq!(holds(vec![numeric_cell("2.999999"), numeric_cell("0.000001")]), Ok(true));
    assert_eq!(holds(vec![numeric_cell("3.000001")]), Ok(false));
    assert_eq!(holds(vec![CellValue::Int(1), numeric_cell("2")]), Ok(true));
    assert_eq!(
        holds(vec![CellValue::Numeric(Numeric::NaN)]),
        Err(OracleError::NonFiniteNumericInSum {
            column: ColumnName::new("total"),
            value: CellValue::Numeric(Numeric::NaN),
        })
    );

    let numeric_law = preserves_sum_law("orders", "amount", "total");
    // COALESCE(SUM(col), 0) makes an empty or all-NULL numeric input match a zero output.
    let no_amounts = amounts(Vec::new());
    let numeric_holds = |cells: Vec<CellValue>| {
        evaluate_law(&no_amounts, &single_column("total", cells), &numeric_law)
    };
    assert_eq!(numeric_holds(Vec::new()), Ok(true));
    assert_eq!(numeric_holds(vec![CellValue::Int(0), CellValue::Null]), Ok(true));
    assert_eq!(numeric_holds(vec![numeric_cell("-0.01")]), Ok(false));
}

#[test]
fn counterexample_with_scale_zero_numeric_output_replays() {
    let cat = scales_catalog();
    let law = unique_law(&["whole"], false);
    let spec = oracle_spec(cat, Vec::new(), vec![law.clone()]);
    let duplicate = row([CellValue::Null, CellValue::Null, numeric_cell("3"), CellValue::Null]);
    let cx = Counterexample {
        inputs: scales_inputs(vec![duplicate.clone(), duplicate]),
        output: single_column("whole", vec![numeric_cell("3"), numeric_cell("3")]),
    };
    assert_eq!(verify_counterexample("SELECT whole FROM t", &spec, &law, &cx), Ok(()));
}

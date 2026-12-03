pub mod fuzz;
pub mod oracle;

use std::collections::BTreeMap;

use fuzz::r#gen::{
    FuzzCase, join_aggregate_case_strategy, join_case_strategy, single_table_case_strategy,
};
use fuzz::sample::sample_valid_datasets;
use fuzz::sql_render::render_sql;
use oracle::{
    DuckDbSession, assert_bag_eq, check_schema_and_axioms, evaluate_law, execute_in_duckdb,
    verify_counterexample,
};
use proptest::prelude::{BoxedStrategy, any};
use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};
use sqlws_ir::{
    AggOp, AggregateExpression, BinaryOp, Catalog, CellValue, ColumnDef, ColumnName, ColumnRef,
    Counterexample, JoinKind, Law, LawResult, Literal, ProjectionItem, RelationalExpression, Row,
    ScalarExpression, SqlType, TableInstance, TableName, TableSchema, VerificationOutcome,
    validate_plan,
};

const PROVEN_SAMPLE_COUNT: usize = 25;

struct ProvenBatchContext<'a> {
    case: &'a FuzzCase,
    sql: &'a str,
    laws: &'a [Law],
    bound: usize,
}

fn fuzz_config(default_cases: u32) -> Config {
    let mut config = Config {
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource(
            "proptest-regressions",
        ))),
        ..Config::with_source_file(file!())
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = default_cases;
    }
    config
}

#[cfg(test)]
fn run_fuzz_suite(default_cases: u32, case_strategy: BoxedStrategy<FuzzCase>) {
    let session = DuckDbSession::open().expect("DuckDB session must initialize");
    let mut runner = TestRunner::new(fuzz_config(default_cases));
    let strategy = (case_strategy, any::<u64>());
    runner
        .run(&strategy, |(case, sample_seed)| {
            assert_bidirectional_soundness(&case, sample_seed, &session);
            Ok(())
        })
        .unwrap_or_else(|err| panic!("bidirectional fuzz suite failed:\n{err}"));
}

#[cfg(test)]
fn assert_bidirectional_soundness(case: &FuzzCase, sample_seed: u64, session: &DuckDbSession) {
    let sql = render_sql(&case.plan);
    let results = match sqlws_solver::verify(&case.plan, &case.spec) {
        Ok(results) => results,
        Err(err) => panic!(
            "sqlws_solver::verify failed:\nsql: {sql}\nplan: {:#?}\nspec: {:#?}\nerror: {err:?}",
            case.plan, case.spec,
        ),
    };
    assert_eq!(
        results.len(),
        case.spec.laws.len(),
        "law result count mismatch:\nsql: {sql}\nplan: {:#?}\nspec: {:#?}\nresults: {results:#?}",
        case.plan,
        case.spec,
    );
    let (violated, proven) = partition_outcomes(case, &sql, results);
    for (law, cx) in &violated {
        assert_violated_outcome(case, &sql, law, cx);
    }
    if !proven.is_empty() {
        let ctx = ProvenBatchContext { case, sql: &sql, laws: &proven, bound: case.spec.max_bound };
        assert_proven_batch(&ctx, sample_seed, session);
    }
}

#[cfg(test)]
fn partition_outcomes(
    case: &FuzzCase,
    sql: &str,
    results: Vec<LawResult>,
) -> (Vec<(Law, Counterexample)>, Vec<Law>) {
    let mut violated = Vec::new();
    let mut proven = Vec::new();
    for LawResult { law, outcome } in results {
        match outcome {
            VerificationOutcome::Violated(cx) => violated.push((law, cx)),
            VerificationOutcome::ProvenUpToBound { bound } => {
                assert_eq!(
                    bound, case.spec.max_bound,
                    "proven bound mismatch:\nsql: {sql}\nplan: {:#?}\nspec: {:#?}\nlaw: {law:#?}",
                    case.plan, case.spec,
                );
                proven.push(law);
            }
            VerificationOutcome::Unsupported(reason) => panic!(
                "solver returned Unsupported:\nsql: {sql}\nplan: {:#?}\nspec: {:#?}\nlaw: {law:#?}\nreason: {reason}",
                case.plan, case.spec,
            ),
        }
    }
    (violated, proven)
}

#[cfg(test)]
fn assert_violated_outcome(case: &FuzzCase, sql: &str, law: &Law, cx: &Counterexample) {
    if let Err(err) = verify_counterexample(sql, &case.spec, law, cx) {
        panic!(
            "counterexample rejected by DuckDB oracle:\nsql: {sql}\nplan: {:#?}\nspec: {:#?}\nlaw: {law:#?}\ncounterexample: {cx:#?}\nerror: {err:?}",
            case.plan, case.spec,
        );
    }
}

#[cfg(test)]
fn assert_proven_batch(ctx: &ProvenBatchContext<'_>, sample_seed: u64, session: &DuckDbSession) {
    let datasets =
        sample_valid_datasets(&ctx.case.spec, ctx.bound, sample_seed, PROVEN_SAMPLE_COUNT);
    let Some(first_dataset) = datasets.first() else {
        panic!(
            "sample_valid_datasets returned no datasets:\nsql: {}\nplan: {:#?}\nspec: {:#?}\nlaws: {:#?}\nbound: {}",
            ctx.sql, ctx.case.plan, ctx.case.spec, ctx.laws, ctx.bound,
        );
    };
    assert!(
        first_dataset.values().all(|instance| instance.rows.is_empty()),
        "dataset #0 must be all-empty:\nsql: {}\nplan: {:#?}\nspec: {:#?}\nlaws: {:#?}\nbound: {}\ndataset0: {first_dataset:#?}",
        ctx.sql,
        ctx.case.plan,
        ctx.case.spec,
        ctx.laws,
        ctx.bound,
    );
    for dataset in &datasets {
        if let Err(err) = check_schema_and_axioms(&ctx.case.spec, dataset) {
            panic!(
                "sampled dataset failed schema/axiom check:\nsql: {}\nplan: {:#?}\nspec: {:#?}\nlaws: {:#?}\nbound: {}\ninputs: {dataset:#?}\nerror: {err:?}",
                ctx.sql, ctx.case.plan, ctx.case.spec, ctx.laws, ctx.bound,
            );
        }
    }
    let outputs = match session.execute_batch(ctx.sql, &ctx.case.spec.catalog, &datasets) {
        Ok(outputs) => outputs,
        Err(err) => panic!(
            "DuckDB failed to execute SQL for proven laws:\nsql: {}\nplan: {:#?}\nspec: {:#?}\nlaws: {:#?}\nbound: {}\nerror: {err:?}",
            ctx.sql, ctx.case.plan, ctx.case.spec, ctx.laws, ctx.bound,
        ),
    };
    for (dataset, actual) in datasets.iter().zip(outputs.iter()) {
        assert_proven_dataset(ctx, dataset, actual);
    }
}

#[cfg(test)]
fn assert_proven_dataset(
    ctx: &ProvenBatchContext<'_>,
    dataset: &BTreeMap<TableName, TableInstance>,
    actual: &TableInstance,
) {
    for law in ctx.laws {
        let eval_result = evaluate_law(dataset, actual, law);
        if eval_result != Ok(true) {
            let oracle_actual = execute_in_duckdb(ctx.sql, &ctx.case.spec.catalog, dataset);
            panic!(
                "proven law failed on sampled dataset:\nsql: {}\nplan: {:#?}\nspec: {:#?}\nlaw: {law:#?}\nbound: {}\ninputs: {dataset:#?}\nactual: {actual:#?}\noracle_cross_check: {oracle_actual:#?}\nevaluate_law: {eval_result:?}",
                ctx.sql, ctx.case.plan, ctx.case.spec, ctx.bound,
            );
        }
    }
}

#[test]
fn fuzz_single_table_queries() {
    run_fuzz_suite(32, single_table_case_strategy());
}

#[test]
fn fuzz_join_queries() {
    run_fuzz_suite(24, join_case_strategy());
}

#[test]
fn fuzz_join_aggregate_queries() {
    run_fuzz_suite(20, join_aggregate_case_strategy());
}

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

fn int_lit(value: i64) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Int(value))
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

fn grouped_compound_aggregate_plan() -> RelationalExpression {
    let grouped_agg = RelationalExpression::Aggregate {
        input: Box::new(scan("t0", None)),
        group_by: vec![uref("group_col")],
        aggregates: vec![agg_item(AggOp::Sum(uref("x")), "sum_x")],
    };
    RelationalExpression::Project {
        input: Box::new(grouped_agg),
        items: vec![
            proj_item(ucol("group_col"), "group_col"),
            proj_item(bin(BinaryOp::Add, ucol("sum_x"), int_lit(1)), "sum_plus_one"),
            proj_item(bin(BinaryOp::Add, ucol("sum_x"), ucol("group_col")), "sum_plus_group"),
        ],
    }
}

fn ungrouped_compound_aggregate_plan() -> RelationalExpression {
    let ungrouped_agg = RelationalExpression::Aggregate {
        input: Box::new(scan("t0", None)),
        group_by: Vec::new(),
        aggregates: vec![
            agg_item(AggOp::Sum(uref("x")), "sum_x"),
            agg_item(AggOp::CountStar, "row_count"),
        ],
    };
    RelationalExpression::Project {
        input: Box::new(ungrouped_agg),
        items: vec![
            proj_item(bin(BinaryOp::Add, ucol("sum_x"), int_lit(1)), "sum_plus_one"),
            proj_item(ucol("row_count"), "row_count"),
        ],
    }
}

fn self_join_parent_plan() -> RelationalExpression {
    let joined = RelationalExpression::Join {
        kind: JoinKind::Left,
        left: Box::new(scan("t0", Some("a"))),
        right: Box::new(scan("t0", Some("b"))),
        on: bin(BinaryOp::Eq, qcol("a", "parent_id"), qcol("b", "id")),
    };
    RelationalExpression::Project {
        input: Box::new(joined),
        items: vec![proj_item(qcol("a", "id"), "a_id"), proj_item(qcol("b", "id"), "b_id")],
    }
}

#[cfg(test)]
fn assert_rendered_sql_matches_bag(
    cat: &Catalog,
    plan: &RelationalExpression,
    input_tables: &BTreeMap<TableName, TableInstance>,
    expected: &TableInstance,
) {
    validate_plan(cat, plan).expect("unit-test IR plan must be valid");
    let sql = render_sql(plan);
    let actual = execute_in_duckdb(&sql, cat, input_tables)
        .unwrap_or_else(|err| panic!("DuckDB failed for rendered SQL `{sql}`: {err:?}"));
    assert_bag_eq(expected, &actual).unwrap_or_else(|err| {
        panic!(
            "rendered SQL bag mismatch:\nsql: {sql}\nexpected: {expected:#?}\nactual: {actual:#?}\nerror: {err:?}"
        )
    });
    let session = DuckDbSession::open().expect("DuckDB session must initialize");
    let batch_outputs = session
        .execute_batch(&sql, cat, std::slice::from_ref(input_tables))
        .unwrap_or_else(|err| panic!("pooled DuckDB failed for rendered SQL `{sql}`: {err:?}"));
    let batch_actual = batch_outputs.first().expect("batch execution must return one output");
    assert_bag_eq(&actual, batch_actual).unwrap_or_else(|err| {
        panic!(
            "pooled DuckDB diverged from oracle::execute_in_duckdb:\nsql: {sql}\noracle: {actual:#?}\npooled: {batch_actual:#?}\nerror: {err:?}"
        )
    });
}

#[test]
fn render_sql_handles_compound_and_empty_aggregates() {
    let cat = catalog(vec![table_schema(
        "t0",
        vec![null_col("group_col", SqlType::Int), null_col("x", SqlType::Int)],
    )]);

    let grouped_inputs = inputs([(
        "t0",
        table(
            &["group_col", "x"],
            vec![
                row([("group_col", CellValue::Int(10)), ("x", CellValue::Int(5))]),
                row([("group_col", CellValue::Int(10)), ("x", CellValue::Int(7))]),
                row([("group_col", CellValue::Int(20)), ("x", CellValue::Null)]),
                row([("group_col", CellValue::Null), ("x", CellValue::Int(3))]),
            ],
        ),
    )]);
    let grouped_expected = table(
        &["group_col", "sum_plus_one", "sum_plus_group"],
        vec![
            row([
                ("group_col", CellValue::Int(10)),
                ("sum_plus_one", CellValue::Int(13)),
                ("sum_plus_group", CellValue::Int(22)),
            ]),
            row([
                ("group_col", CellValue::Int(20)),
                ("sum_plus_one", CellValue::Null),
                ("sum_plus_group", CellValue::Null),
            ]),
            row([
                ("group_col", CellValue::Null),
                ("sum_plus_one", CellValue::Int(4)),
                ("sum_plus_group", CellValue::Null),
            ]),
        ],
    );
    assert_rendered_sql_matches_bag(
        &cat,
        &grouped_compound_aggregate_plan(),
        &grouped_inputs,
        &grouped_expected,
    );

    let empty_inputs = inputs([("t0", table(&["group_col", "x"], Vec::new()))]);
    let ungrouped_expected = table(
        &["sum_plus_one", "row_count"],
        vec![row([("sum_plus_one", CellValue::Null), ("row_count", CellValue::Int(0))])],
    );
    assert_rendered_sql_matches_bag(
        &cat,
        &ungrouped_compound_aggregate_plan(),
        &empty_inputs,
        &ungrouped_expected,
    );
}

#[test]
fn render_sql_handles_self_join_aliases_and_distinct_nulls() {
    let cat = catalog(vec![table_schema(
        "t0",
        vec![not_null_col("id", SqlType::Int), null_col("parent_id", SqlType::Int)],
    )]);
    let input_tables = inputs([(
        "t0",
        table(
            &["id", "parent_id"],
            vec![
                row([("id", CellValue::Int(1)), ("parent_id", CellValue::Null)]),
                row([("id", CellValue::Int(2)), ("parent_id", CellValue::Int(1))]),
                row([("id", CellValue::Int(3)), ("parent_id", CellValue::Null)]),
                row([("id", CellValue::Int(4)), ("parent_id", CellValue::Int(1))]),
                row([("id", CellValue::Int(5)), ("parent_id", CellValue::Int(99))]),
            ],
        ),
    )]);

    let self_join_expected = table(
        &["a_id", "b_id"],
        vec![
            row([("a_id", CellValue::Int(1)), ("b_id", CellValue::Null)]),
            row([("a_id", CellValue::Int(2)), ("b_id", CellValue::Int(1))]),
            row([("a_id", CellValue::Int(3)), ("b_id", CellValue::Null)]),
            row([("a_id", CellValue::Int(4)), ("b_id", CellValue::Int(1))]),
            row([("a_id", CellValue::Int(5)), ("b_id", CellValue::Null)]),
        ],
    );
    assert_rendered_sql_matches_bag(
        &cat,
        &self_join_parent_plan(),
        &input_tables,
        &self_join_expected,
    );

    let distinct_plan = RelationalExpression::Distinct {
        input: Box::new(RelationalExpression::Project {
            input: Box::new(scan("t0", None)),
            items: vec![proj_item(ucol("parent_id"), "parent_id")],
        }),
    };
    let distinct_expected = table(
        &["parent_id"],
        vec![
            row([("parent_id", CellValue::Null)]),
            row([("parent_id", CellValue::Int(1))]),
            row([("parent_id", CellValue::Int(99))]),
        ],
    );
    assert_rendered_sql_matches_bag(&cat, &distinct_plan, &input_tables, &distinct_expected);
}

#[test]
fn render_sql_preserves_filtered_join_operand_aliases() {
    let cat = catalog(vec![
        table_schema("t0", vec![not_null_col("id", SqlType::Int)]),
        table_schema(
            "t1",
            vec![not_null_col("id", SqlType::Int), not_null_col("left_id", SqlType::Int)],
        ),
    ]);
    let input_tables = inputs([
        (
            "t0",
            table(
                &["id"],
                vec![row([("id", CellValue::Int(1))]), row([("id", CellValue::Int(2))])],
            ),
        ),
        (
            "t1",
            table(
                &["id", "left_id"],
                vec![
                    row([("id", CellValue::Int(10)), ("left_id", CellValue::Int(2))]),
                    row([("id", CellValue::Int(11)), ("left_id", CellValue::Int(1))]),
                ],
            ),
        ),
    ]);
    let joined = RelationalExpression::Join {
        kind: JoinKind::Inner,
        left: Box::new(RelationalExpression::Filter {
            input: Box::new(scan("t0", Some("a"))),
            predicate: bin(BinaryOp::Gt, qcol("a", "id"), int_lit(1)),
        }),
        right: Box::new(RelationalExpression::Filter {
            input: Box::new(scan("t1", Some("b"))),
            predicate: bin(BinaryOp::Gt, qcol("b", "id"), int_lit(0)),
        }),
        on: bin(BinaryOp::Eq, qcol("a", "id"), qcol("b", "left_id")),
    };
    let plan = RelationalExpression::Project {
        input: Box::new(joined),
        items: vec![proj_item(qcol("a", "id"), "a_id"), proj_item(qcol("b", "id"), "b_id")],
    };
    let expected = table(
        &["a_id", "b_id"],
        vec![row([("a_id", CellValue::Int(2)), ("b_id", CellValue::Int(10))])],
    );
    assert_rendered_sql_matches_bag(&cat, &plan, &input_tables, &expected);
}

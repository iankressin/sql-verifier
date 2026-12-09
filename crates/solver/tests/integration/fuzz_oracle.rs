use std::cell::RefCell;
use std::collections::BTreeMap;

use proptest::prelude::{BoxedStrategy, any};
use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};
use sqlws_ir::{
    BinaryOp, CellValue, Counterexample, JoinKind, Law, LawResult, OutputSchema,
    RelationalExpression, SqlType, TableInstance, TableName, Timestamp, VerificationOutcome,
    validate_plan,
};

use crate::fuzz::r#gen::{
    FuzzCase, join_aggregate_case_strategy, join_case_strategy, single_table_case_strategy,
};
use crate::fuzz::sample::sample_valid_datasets;
use crate::fuzz::sql_render::render_sql;
use crate::law_checks::calls::holds_for_law;
use crate::oracle::{
    DuckDbSession, OracleError, OutputTypeHints, check_schema_and_axioms, duckdb_input_domain,
    evaluate_law, execute_in_duckdb, normalize_inputs, verify_counterexample_with,
};
use crate::support::dsl::{
    bin, catalog, inputs, int_lit, not_null_col, proj_item, qcol, row, scan, spec, table_rows,
    table_schema, timestamptz_lit, unique_axiom, unique_law,
};

const PROVEN_SAMPLE_COUNT: usize = 25;

struct ProvenBatchContext<'a> {
    case: &'a FuzzCase,
    sql: &'a str,
    laws: &'a [Law],
    bound: usize,
}

impl ProvenBatchContext<'_> {
    fn fmt_context(&self) -> String {
        format!(
            "sql: {}\n{}\nlaws: {:#?}\nbound: {}",
            self.sql,
            self.case.fmt_context(),
            self.laws,
            self.bound,
        )
    }
}

pub(crate) fn fuzz_config(source_file: &'static str, default_cases: u32) -> Config {
    let mut config = Config {
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource(
            "proptest-regressions",
        ))),
        ..Config::with_source_file(source_file)
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = default_cases;
    }
    config
}

fn run_fuzz_suite(default_cases: u32, case_strategy: BoxedStrategy<FuzzCase>) {
    let session = RefCell::new(DuckDbSession::open().expect("DuckDB session must initialize"));
    let mut runner = TestRunner::new(fuzz_config(file!(), default_cases));
    let strategy = (case_strategy, any::<u64>());
    runner
        .run(&strategy, |(case, sample_seed)| {
            assert_bidirectional_soundness(&case, sample_seed, &mut session.borrow_mut());
            Ok(())
        })
        .unwrap_or_else(|err| panic!("bidirectional fuzz suite failed:\n{err}"));
}

fn assert_bidirectional_soundness(case: &FuzzCase, sample_seed: u64, session: &mut DuckDbSession) {
    let sql = render_sql(&case.plan);
    let results = sqlws_solver::verify_in_domain(&case.plan, &case.spec, duckdb_input_domain())
        .unwrap_or_else(|err| {
            panic!(
                "sqlws_solver::verify_in_domain failed:\nsql: {sql}\n{}\nerror: {err:?}",
                case.fmt_context()
            )
        });
    assert_eq!(
        results.len(),
        case.spec.laws.len(),
        "law result count mismatch:\nsql: {sql}\n{}\nresults: {results:#?}",
        case.fmt_context(),
    );
    let (violated, proven) = partition_outcomes(case, &sql, results);
    for (law, cx) in &violated {
        assert_violated_outcome(case, &sql, law, cx, session);
    }
    if !proven.is_empty() {
        let ctx =
            ProvenBatchContext { case, sql: &sql, laws: &proven, bound: case.spec.max_bound.get() };
        assert_proven_batch(&ctx, sample_seed, session);
    }
}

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
                    bound,
                    case.spec.max_bound,
                    "proven bound mismatch:\nsql: {sql}\n{}\nlaw: {law:#?}",
                    case.fmt_context(),
                );
                proven.push(law);
            }
        }
    }
    (violated, proven)
}

fn plan_output_schema(case: &FuzzCase) -> OutputSchema {
    validate_plan(&case.spec.catalog, &case.plan)
        .unwrap_or_else(|err| panic!("fuzz plan must validate: {err:?}\n{}", case.fmt_context()))
}

fn assert_output_cells_match_plan_types(case: &FuzzCase, sql: &str, cx: &Counterexample) {
    let schema = plan_output_schema(case);
    for row in &cx.output.rows {
        for (cell, column) in row.cells.iter().zip(&schema.columns) {
            assert!(
                cell.matches_type(column.ty),
                "counterexample cell {cell:?} is not of the plan's {} type for `{}`:\nsql: {sql}\n{}\ncounterexample: {cx:#?}",
                column.ty,
                column.name,
                case.fmt_context(),
            );
        }
    }
}

fn assert_violated_outcome(
    case: &FuzzCase,
    sql: &str,
    law: &Law,
    cx: &Counterexample,
    session: &mut DuckDbSession,
) {
    assert_output_cells_match_plan_types(case, sql, cx);
    if let Err(err) = verify_counterexample_with(session, sql, &case.spec, law, cx) {
        panic!(
            "counterexample rejected by DuckDB oracle:\nsql: {sql}\n{}\nlaw: {law:#?}\ncounterexample: {cx:#?}\nerror: {err:?}",
            case.fmt_context(),
        );
    }
    let inputs = normalize_inputs(&case.spec.catalog, &cx.inputs);
    let holds_result = holds_for_law(case, law, &inputs, &cx.output);
    assert_eq!(
        holds_result,
        Ok(false),
        "holds accepts a counterexample the oracle rejects:\nsql: {sql}\n{}\nlaw: {law:#?}\ninputs: {inputs:#?}\ncounterexample: {cx:#?}",
        case.fmt_context(),
    );
}

fn assert_proven_batch(
    ctx: &ProvenBatchContext<'_>,
    sample_seed: u64,
    session: &mut DuckDbSession,
) {
    let datasets = sample_valid_datasets(
        &ctx.case.spec,
        ctx.bound,
        sample_seed,
        PROVEN_SAMPLE_COUNT,
        |dataset| check_schema_and_axioms(&ctx.case.spec, dataset).is_ok(),
    );
    let first_dataset = datasets.first().unwrap_or_else(|| {
        panic!("sample_valid_datasets returned no datasets:\n{}", ctx.fmt_context())
    });
    assert!(
        first_dataset.values().all(|instance| instance.rows.is_empty()),
        "dataset #0 must be all-empty:\n{}\ndataset0: {first_dataset:#?}",
        ctx.fmt_context(),
    );
    let hints = OutputTypeHints::from_schema(&plan_output_schema(ctx.case));
    let outputs = session
        .execute_batch_with_hints(ctx.sql, &ctx.case.spec.catalog, &datasets, &hints)
        .unwrap_or_else(|err| {
            panic!(
                "DuckDB failed to execute SQL for proven laws:\n{}\nerror: {err:?}",
                ctx.fmt_context()
            )
        });
    for (dataset, actual) in datasets.iter().zip(outputs.iter()) {
        assert_proven_dataset(ctx, dataset, actual);
    }
}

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
                "proven law failed on sampled dataset:\nsql: {}\n{}\nlaw: {law:#?}\nbound: {}\ninputs: {dataset:#?}\nactual: {actual:#?}\noracle_cross_check: {oracle_actual:#?}\nevaluate_law: {eval_result:?}",
                ctx.sql,
                ctx.case.fmt_context(),
                ctx.bound,
            );
        }
        let holds_result = holds_for_law(ctx.case, law, dataset, actual);
        assert_eq!(
            holds_result,
            Ok(true),
            "holds disagrees with evaluate_law on a sampled dataset:\nsql: {}\n{}\nlaw: {law:#?}\nbound: {}\nevaluate_law: {eval_result:?}\nholds: {holds_result:?}\ninputs: {dataset:#?}\nactual: {actual:#?}",
            ctx.sql,
            ctx.case.fmt_context(),
            ctx.bound,
        );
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

fn committed_regression_case() -> FuzzCase {
    let a_col = |column: &str| qcol("a", column);
    let on = bin(
        BinaryOp::Or,
        bin(BinaryOp::Neq, a_col("c2"), qcol("b", "c2")),
        bin(
            BinaryOp::And,
            a_col("c1"),
            bin(BinaryOp::Lte, bin(BinaryOp::Sub, qcol("b", "c0"), a_col("c0")), a_col("c0")),
        ),
    );
    let join = RelationalExpression::Join {
        kind: JoinKind::Left,
        left: Box::new(scan("t0", Some("a"))),
        right: Box::new(scan("t0", Some("b"))),
        on,
    };
    let since = Timestamp::from_micros(-63_082_281_600_000_001).expect("PostgreSQL timestamp");
    let plan = RelationalExpression::Project {
        input: Box::new(RelationalExpression::Filter {
            input: Box::new(join),
            predicate: bin(BinaryOp::Lte, timestamptz_lit(since), a_col("c2")),
        }),
        items: vec![proj_item(int_lit(0), "p0")],
    };
    let t0 = table_schema(
        "t0",
        vec![
            not_null_col("c0", SqlType::Int),
            not_null_col("c1", SqlType::Bool),
            not_null_col("c2", SqlType::TimestampTz),
        ],
    );
    let spec = spec(
        catalog(vec![t0]),
        vec![unique_axiom("t0", &["c2"], false)],
        vec![unique_law(&["p0"], false)],
        2,
    );
    FuzzCase { plan, spec }
}

fn assert_postgres_domain_witness_replays_or_exceeds_duckdb(
    session: &mut DuckDbSession,
    case: &FuzzCase,
    law: &Law,
    cx: &Counterexample,
) {
    let sql = render_sql(&case.plan);
    let replay = verify_counterexample_with(session, &sql, &case.spec, law, cx);
    assert!(
        matches!(replay, Ok(()) | Err(OracleError::UnrepresentableInDuckDb { .. })),
        "a PostgreSQL-domain witness replays or lies above DuckDB's maximum: {replay:?}\n{cx:#?}"
    );
}

#[test]
fn committed_regression_case_replays_in_duckdb_without_rejection() {
    let case = committed_regression_case();
    let mut session = DuckDbSession::open().expect("DuckDB session must initialize");
    let sql = render_sql(&case.plan);
    let postgres_results = sqlws_solver::verify(&case.plan, &case.spec).expect("verify");
    let (violated, _) = partition_outcomes(&case, &sql, postgres_results);
    let [(law, cx)] = violated.as_slice() else { panic!("one violated law: {violated:#?}") };
    assert_postgres_domain_witness_replays_or_exceeds_duckdb(&mut session, &case, law, cx);
    assert_bidirectional_soundness(&case, 455_010_624_383_219_941, &mut session);
}

#[test]
fn committed_regression_case_accepts_a_postgres_domain_witness_inside_duckdb_range() {
    let case = committed_regression_case();
    let mut session = DuckDbSession::open().expect("DuckDB session must initialize");
    let at = |micros| {
        CellValue::TimestampTz(Timestamp::from_micros(micros).expect("PostgreSQL timestamp"))
    };
    let t0 = table_rows(
        &["c0", "c1", "c2"],
        vec![
            row([CellValue::Int(0), CellValue::Bool(false), at(0)]),
            row([CellValue::Int(0), CellValue::Bool(false), at(1)]),
        ],
    );
    let duplicate_p0 =
        table_rows(&["p0"], vec![row([CellValue::Int(0)]), row([CellValue::Int(0)])]);
    let cx = Counterexample { inputs: inputs([("t0", t0)]), output: duplicate_p0 };
    let law = unique_law(&["p0"], false);
    assert_postgres_domain_witness_replays_or_exceeds_duckdb(&mut session, &case, &law, &cx);
}

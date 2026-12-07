use std::cell::RefCell;
use std::collections::BTreeMap;

use proptest::prelude::{BoxedStrategy, any};
use proptest::test_runner::{Config, FileFailurePersistence, TestCaseError, TestRunner};
use sqlws_ir::{Counterexample, Law, LawResult, TableInstance, TableName, VerificationOutcome};

use crate::fuzz::r#gen::{
    FuzzCase, join_aggregate_case_strategy, join_case_strategy, single_table_case_strategy,
};
use crate::fuzz::sample::sample_valid_datasets;
use crate::fuzz::sql_render::render_sql;
use crate::oracle::{
    DuckDbSession, OracleError, check_schema_and_axioms, evaluate_law, execute_in_duckdb,
    verify_counterexample_with,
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

fn run_fuzz_suite(default_cases: u32, case_strategy: BoxedStrategy<FuzzCase>) {
    let session = RefCell::new(DuckDbSession::open().expect("DuckDB session must initialize"));
    let mut runner = TestRunner::new(fuzz_config(default_cases));
    let strategy = (case_strategy, any::<u64>());
    runner
        .run(&strategy, |(case, sample_seed)| {
            assert_bidirectional_soundness(&case, sample_seed, &mut session.borrow_mut())
        })
        .unwrap_or_else(|err| panic!("bidirectional fuzz suite failed:\n{err}"));
}

fn assert_bidirectional_soundness(
    case: &FuzzCase,
    sample_seed: u64,
    session: &mut DuckDbSession,
) -> Result<(), TestCaseError> {
    let sql = render_sql(&case.plan);
    let results = sqlws_solver::verify(&case.plan, &case.spec).unwrap_or_else(|err| {
        panic!("sqlws_solver::verify failed:\nsql: {sql}\n{}\nerror: {err:?}", case.fmt_context())
    });
    assert_eq!(
        results.len(),
        case.spec.laws.len(),
        "law result count mismatch:\nsql: {sql}\n{}\nresults: {results:#?}",
        case.fmt_context(),
    );
    let (violated, proven) = partition_outcomes(case, &sql, results);
    for (law, cx) in &violated {
        assert_violated_outcome(case, &sql, law, cx, session)?;
    }
    if !proven.is_empty() {
        let ctx =
            ProvenBatchContext { case, sql: &sql, laws: &proven, bound: case.spec.max_bound.get() };
        assert_proven_batch(&ctx, sample_seed, session);
    }
    Ok(())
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

fn assert_violated_outcome(
    case: &FuzzCase,
    sql: &str,
    law: &Law,
    cx: &Counterexample,
    session: &mut DuckDbSession,
) -> Result<(), TestCaseError> {
    let checked = verify_counterexample_with(session, sql, &case.spec, law, cx);
    if let Err(OracleError::UnrepresentableInDuckDb { value }) = &checked {
        return Err(TestCaseError::reject(format!(
            "counterexample holds {value:?}, a PostgreSQL value beyond DuckDB's range"
        )));
    }
    if let Err(err) = checked {
        panic!(
            "counterexample rejected by DuckDB oracle:\nsql: {sql}\n{}\nlaw: {law:#?}\ncounterexample: {cx:#?}\nerror: {err:?}",
            case.fmt_context(),
        );
    }
    Ok(())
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
    let outputs =
        session.execute_batch(ctx.sql, &ctx.case.spec.catalog, &datasets).unwrap_or_else(|err| {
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

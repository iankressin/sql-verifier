#![cfg(test)]

use std::process::Command;

use sqlws::ExitStatus;

const SCHEMA_PATH: &str = "tests/fixtures/schema.toml";
const LEGACY_LAWS_SCHEMA_PATH: &str = "tests/fixtures/invalid_schema_legacy_laws.toml";
const PASSING_QUERY_PATH: &str = "tests/fixtures/passing_order_totals.sql";
const FAILING_QUERY_PATH: &str = "tests/fixtures/failing_left_join_fanout.sql";
const BOUND_OVERRIDE_QUERY_PATH: &str = "tests/fixtures/bound_override.sql";
const BAD_LAW_COLUMN_QUERY_PATH: &str = "tests/fixtures/bad_law_column.sql";
const NO_LAWS_QUERY_PATH: &str = "tests/fixtures/no_laws.sql";
const UNSUPPORTED_CTE_QUERY_PATH: &str = "tests/fixtures/unsupported_cte.sql";
const CTE_QUERY_PATH: &str = "tests/fixtures/cte_paid_orders.sql";

struct CliRun {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

fn run_cli(args: &[&str]) -> CliRun {
    let mut out = Vec::new();
    let mut err_out = Vec::new();
    let status = sqlws::run(args.iter().copied(), &mut out, &mut err_out);
    let stdout = String::from_utf8(out).expect("stdout should be valid UTF-8");
    let stderr = String::from_utf8(err_out).expect("stderr should be valid UTF-8");
    CliRun { status, stdout, stderr }
}

fn assert_all_outcomes_have_variant(file: &serde_json::Value, variant: &str) {
    let results = file["results"].as_array().expect("results should be a JSON array");
    assert!(!results.is_empty(), "expected at least one law result");
    assert!(
        results.iter().all(|entry| entry["outcome"].get(variant).is_some()),
        "expected every result to have outcome `{variant}`, got: {results:?}",
    );
}

fn run_binary(args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_sqlws"))
        .args(args)
        .output()
        .expect("sqlws binary should execute");
    let stdout = String::from_utf8(output.stdout).expect("stdout should be valid UTF-8");
    let stderr = String::from_utf8(output.stderr).expect("stderr should be valid UTF-8");
    (output.status.code(), stdout, stderr)
}

#[test]
fn single_file_all_pass_text() {
    let run = run_cli(&[
        "sqlws",
        "check",
        "--schema",
        SCHEMA_PATH,
        "--format",
        "text",
        PASSING_QUERY_PATH,
    ]);

    assert_eq!(run.status, ExitStatus::Pass);
    assert!(run.stderr.is_empty(), "expected empty stderr, got: {}", run.stderr);
    assert!(run.stdout.contains(PASSING_QUERY_PATH));
    assert!(run.stdout.contains("(bound: 3)"));
    assert!(run.stdout.contains("PASS"));
    assert!(run.stdout.contains("[proven up to 3 rows/table]"));
    assert!(!run.stdout.contains("FAIL"));

    insta::assert_snapshot!("single_file_pass_text", run.stdout);
}

#[test]
fn multi_file_mixed_pass_and_fail_text() {
    let run = run_cli(&[
        "sqlws",
        "check",
        "--schema",
        SCHEMA_PATH,
        PASSING_QUERY_PATH,
        FAILING_QUERY_PATH,
    ]);

    assert_eq!(run.status, ExitStatus::Violated);
    assert!(run.stderr.is_empty(), "expected empty stderr, got: {}", run.stderr);
    assert!(run.stdout.contains(PASSING_QUERY_PATH));
    assert!(run.stdout.contains(FAILING_QUERY_PATH));
    assert!(run.stdout.contains("PASS"));
    assert!(run.stdout.contains("FAIL"));
    assert!(run.stdout.contains("Input table: orders"));
    assert!(run.stdout.contains("Input table: payments"));
    assert!(run.stdout.contains("Query output"));

    insta::assert_snapshot!("multi_file_mixed_text", run.stdout);
}

#[test]
fn cli_bound_overrides_directive_bound() {
    let run = run_cli(&[
        "sqlws",
        "check",
        "--schema",
        SCHEMA_PATH,
        "--bound",
        "2",
        BOUND_OVERRIDE_QUERY_PATH,
    ]);

    assert_eq!(run.status, ExitStatus::Pass);
    assert!(run.stderr.is_empty(), "expected empty stderr, got: {}", run.stderr);
    assert!(run.stdout.contains(BOUND_OVERRIDE_QUERY_PATH));
    assert!(run.stdout.contains("(bound: 2)"));
    assert!(run.stdout.contains("[proven up to 2 rows/table]"));
    assert!(!run.stdout.contains("(bound: 4)"));
}

#[test]
fn multi_file_json_output() {
    let run = run_cli(&[
        "sqlws",
        "check",
        "--schema",
        SCHEMA_PATH,
        "--format",
        "json",
        PASSING_QUERY_PATH,
        FAILING_QUERY_PATH,
    ]);

    assert_eq!(run.status, ExitStatus::Violated);
    assert!(run.stderr.is_empty(), "expected empty stderr, got: {}", run.stderr);

    let report: serde_json::Value =
        serde_json::from_slice(run.stdout.as_bytes()).expect("stdout should be valid JSON");
    assert_eq!(report["schema"], SCHEMA_PATH);

    let files = report["files"].as_array().expect("files should be a JSON array");
    assert_eq!(files.len(), 2);

    assert_eq!(files[0]["query"], PASSING_QUERY_PATH);
    assert_eq!(files[0]["bound"], 3);
    assert_all_outcomes_have_variant(&files[0], "ProvenUpToBound");

    assert_eq!(files[1]["query"], FAILING_QUERY_PATH);
    assert_eq!(files[1]["bound"], 3);
    assert_all_outcomes_have_variant(&files[1], "Violated");
}

#[test]
fn cte_joined_on_shared_column_name_verifies_each_law() {
    let run =
        run_cli(&["sqlws", "check", "--schema", SCHEMA_PATH, "--format", "json", CTE_QUERY_PATH]);

    assert_eq!(run.status, ExitStatus::Violated);
    assert!(run.stderr.is_empty(), "expected empty stderr, got: {}", run.stderr);
    let report: serde_json::Value =
        serde_json::from_slice(run.stdout.as_bytes()).expect("stdout should be valid JSON");
    let results = &report["files"][0]["results"];
    assert!(results[0]["outcome"].get("ProvenUpToBound").is_some(), "unique: {results}");
    assert!(results[1]["outcome"].get("Violated").is_some(), "preserves_sum: {results}");
}

#[test]
fn bad_law_column_reports_miette_span_on_line_3() {
    let run = run_cli(&["sqlws", "check", "--schema", SCHEMA_PATH, BAD_LAW_COLUMN_QUERY_PATH]);

    assert_eq!(run.status, ExitStatus::Error);
    assert!(run.stdout.is_empty(), "expected empty stdout, got: {}", run.stdout);
    assert!(run.stderr.contains("ordr_id"));
    assert!(run.stderr.contains(BAD_LAW_COLUMN_QUERY_PATH));

    insta::assert_snapshot!("bad_law_column_stderr", run.stderr);
}

#[test]
fn legacy_laws_in_schema_reports_miette_error() {
    let run = run_cli(&["sqlws", "check", "--schema", LEGACY_LAWS_SCHEMA_PATH, PASSING_QUERY_PATH]);

    assert_eq!(run.status, ExitStatus::Error);
    assert!(run.stdout.is_empty(), "expected empty stdout, got: {}", run.stdout);
    assert!(run.stderr.contains("laws"));
    assert!(run.stderr.contains(LEGACY_LAWS_SCHEMA_PATH));

    insta::assert_snapshot!("invalid_schema_legacy_laws_stderr", run.stderr);
}

#[test]
fn zero_law_directives_fails_with_exit_2() {
    let run = run_cli(&["sqlws", "check", "--schema", SCHEMA_PATH, NO_LAWS_QUERY_PATH]);

    assert_eq!(run.status, ExitStatus::Error);
    assert!(run.stdout.is_empty(), "expected empty stdout, got: {}", run.stdout);
    assert!(run.stderr.contains("law directive"));
}

#[test]
fn unsupported_cte_reports_miette_error() {
    let run = run_cli(&["sqlws", "check", "--schema", SCHEMA_PATH, UNSUPPORTED_CTE_QUERY_PATH]);

    assert_eq!(run.status, ExitStatus::Error);
    assert!(run.stdout.is_empty(), "expected empty stdout, got: {}", run.stdout);
    assert!(run.stderr.contains("WITH"));
    assert!(run.stderr.contains(UNSUPPORTED_CTE_QUERY_PATH));

    insta::assert_snapshot!("unsupported_cte_stderr", run.stderr);
}

#[test]
fn missing_file_paths_fail_with_exit_2() {
    let missing_query = "tests/fixtures/does_not_exist.sql";
    let query_run = run_cli(&["sqlws", "check", "--schema", SCHEMA_PATH, missing_query]);
    assert_eq!(query_run.status, ExitStatus::Error);
    assert!(query_run.stdout.is_empty(), "expected empty stdout, got: {}", query_run.stdout);
    assert!(!query_run.stderr.is_empty());
    assert!(query_run.stderr.contains(missing_query));

    let missing_schema = "tests/fixtures/missing_schema.toml";
    let schema_run = run_cli(&["sqlws", "check", "--schema", missing_schema, PASSING_QUERY_PATH]);
    assert_eq!(schema_run.status, ExitStatus::Error);
    assert!(schema_run.stdout.is_empty(), "expected empty stdout, got: {}", schema_run.stdout);
    assert!(!schema_run.stderr.is_empty());
    assert!(schema_run.stderr.contains(missing_schema));
}

#[test]
fn compiled_binary_smoke_test() {
    let (pass_code, pass_stdout, pass_stderr) =
        run_binary(&["check", "--schema", SCHEMA_PATH, PASSING_QUERY_PATH]);
    assert_eq!(pass_code, Some(0));
    assert!(pass_stderr.is_empty(), "expected empty stderr, got: {pass_stderr}");
    assert!(pass_stdout.contains("PASS"));

    let (fail_code, fail_stdout, fail_stderr) =
        run_binary(&["check", "--schema", SCHEMA_PATH, FAILING_QUERY_PATH]);
    assert_eq!(fail_code, Some(1));
    assert!(fail_stderr.is_empty(), "expected empty stderr, got: {fail_stderr}");
    assert!(fail_stdout.contains("FAIL"));
}

#[test]
fn multi_file_json_emits_no_partial_output_when_second_query_fails() {
    let run = run_cli(&[
        "sqlws",
        "check",
        "--schema",
        SCHEMA_PATH,
        "--format",
        "json",
        PASSING_QUERY_PATH,
        BAD_LAW_COLUMN_QUERY_PATH,
    ]);

    assert_eq!(run.status, ExitStatus::Error);
    assert!(run.stdout.is_empty(), "expected empty stdout, got: {}", run.stdout);
    assert!(run.stderr.contains("ordr_id"));
}

#[test]
fn zero_bound_cli_flag_fails_with_exit_2() {
    let run =
        run_cli(&["sqlws", "check", "--schema", SCHEMA_PATH, "--bound", "0", PASSING_QUERY_PATH]);

    assert_eq!(run.status, ExitStatus::Error);
    assert!(run.stdout.is_empty(), "expected empty stdout, got: {}", run.stdout);
    assert!(run.stderr.contains("bound must be at least 1"));
    assert!(!run.stderr.contains(PASSING_QUERY_PATH));

    let missing_schema = "tests/fixtures/missing_schema.toml";
    let early_run = run_cli(&[
        "sqlws",
        "check",
        "--schema",
        missing_schema,
        "--bound",
        "0",
        PASSING_QUERY_PATH,
    ]);

    assert_eq!(early_run.status, ExitStatus::Error);
    assert!(early_run.stdout.is_empty(), "expected empty stdout, got: {}", early_run.stdout);
    assert!(early_run.stderr.contains("bound must be at least 1"));
    assert!(!early_run.stderr.contains(missing_schema));
    assert!(!early_run.stderr.contains(PASSING_QUERY_PATH));
}

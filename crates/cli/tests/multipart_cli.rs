#![cfg(test)]

use std::collections::BTreeSet;
use std::process::Command;

const ANALYTICS_PRICES_SCHEMA: &str = "tests/fixtures/multipart_analytics_prices.toml";
const ANALYTICS_PRICES_NO_KEY_SCHEMA: &str =
    "tests/fixtures/multipart_analytics_prices_no_key.toml";
const BTC_WEEK_QUERY: &str = "tests/fixtures/multipart_btc_week.sql";

const SEARCH_PATH_ORDERS_SCHEMA: &str = "tests/fixtures/multipart_search_path_orders.toml";
const UNQUALIFIED_ORDERS_QUERY: &str = "tests/fixtures/multipart_unqualified_orders.sql";
const QUALIFIED_PUBLIC_ORDERS_QUERY: &str = "tests/fixtures/multipart_qualified_public_orders.sql";
const CROSS_SCHEMA_INNER_JOIN_QUERY: &str = "tests/fixtures/multipart_cross_schema_inner_join.sql";
const CROSS_SCHEMA_LEFT_JOIN_QUERY: &str = "tests/fixtures/multipart_cross_schema_left_join.sql";

const FK_SCHEMA: &str = "tests/fixtures/multipart_fk.toml";
const FK_NO_AXIOM_SCHEMA: &str = "tests/fixtures/multipart_fk_no_axiom.toml";
const FK_NON_NULL_QUERY: &str = "tests/fixtures/multipart_fk_non_null.sql";
const FK_NULLABLE_QUERY: &str = "tests/fixtures/multipart_fk_nullable.sql";

const PRESERVES_SUM_SCHEMA: &str = "tests/fixtures/multipart_preserves_sum.toml";
const PRESERVES_SUM_PASS_QUERY: &str = "tests/fixtures/multipart_preserves_sum_pass.sql";
const PRESERVES_SUM_FAIL_QUERY: &str = "tests/fixtures/multipart_preserves_sum_fail.sql";

const DOTTED_NAMES_SCHEMA: &str = "tests/fixtures/multipart_dotted_names.toml";
const DOTTED_NAMES_QUERY: &str = "tests/fixtures/multipart_dotted_names.sql";

const ERR_AMBIGUOUS_TABLE_QUERY: &str = "tests/fixtures/multipart_err_ambiguous_table.sql";
const ERR_UNKNOWN_TABLE_QUERY: &str = "tests/fixtures/multipart_err_unknown_table.sql";
const ERR_CATALOG_TABLE_QUERY: &str = "tests/fixtures/multipart_err_catalog_table.sql";
const ERR_DOLLAR_USER_SCHEMA: &str = "tests/fixtures/multipart_err_dollar_user_schema.toml";
const ERR_FOUR_PART_PRESERVES_SUM_QUERY: &str =
    "tests/fixtures/multipart_err_four_part_preserves_sum.sql";

struct BinaryRun {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_sqlws(args: &[&str]) -> BinaryRun {
    let output = Command::new(env!("CARGO_BIN_EXE_sqlws"))
        .args(args)
        .output()
        .expect("sqlws binary should execute");
    let stdout = String::from_utf8(output.stdout).expect("stdout should be valid UTF-8");
    let stderr = String::from_utf8(output.stderr).expect("stderr should be valid UTF-8");
    BinaryRun { code: output.status.code(), stdout, stderr }
}

fn check_text(schema: &str, query: &str) -> BinaryRun {
    run_sqlws(&["check", "--schema", schema, "--format", "text", query])
}

fn check_json(schema: &str, query: &str) -> (Option<i32>, serde_json::Value) {
    let run = run_sqlws(&["check", "--schema", schema, "--format", "json", query]);
    assert!(run.stderr.is_empty(), "expected empty stderr, got:\n{}", run.stderr);
    let report = serde_json::from_str(&run.stdout).expect("stdout should be valid JSON");
    (run.code, report)
}

fn law_results(report: &serde_json::Value) -> &[serde_json::Value] {
    report["files"][0]["results"].as_array().expect("results should be a JSON array")
}

fn outcome_names(report: &serde_json::Value) -> Vec<&str> {
    law_results(report)
        .iter()
        .map(|result| {
            let outcome = result["outcome"].as_object().expect("outcome should be a JSON object");
            outcome.keys().next().expect("outcome should name its variant").as_str()
        })
        .collect()
}

fn violated_inputs(result: &serde_json::Value) -> &serde_json::Map<String, serde_json::Value> {
    result["outcome"]["Violated"]["counterexample"]["inputs"]
        .as_object()
        .expect("violated inputs should be a JSON object")
}

fn violated_input_keys(result: &serde_json::Value) -> BTreeSet<String> {
    violated_inputs(result).keys().cloned().collect()
}

fn assert_exit_2_diagnostic(
    schema: &str,
    query: &str,
    expected_message: &str,
    expected_location: &str,
    expected_underline: &str,
) {
    let run = run_sqlws(&["check", "--schema", schema, query]);
    assert_eq!(run.code, Some(2), "expected exit 2, stderr:\n{}", run.stderr);
    assert!(run.stdout.is_empty(), "expected empty stdout, got:\n{}", run.stdout);
    assert!(
        run.stderr.contains(expected_message),
        "expected `{expected_message}` in stderr:\n{}",
        run.stderr
    );
    assert!(
        run.stderr.contains(expected_location),
        "expected span location `{expected_location}` in stderr:\n{}",
        run.stderr
    );
    assert!(
        run.stderr.lines().any(|line| line.trim_end() == expected_underline),
        "expected exact span underline `{expected_underline}` in stderr:\n{}",
        run.stderr
    );
}

#[test]
fn adr_0004_motivating_query_passes_with_analytics_unique_axiom() {
    let run = check_text(ANALYTICS_PRICES_SCHEMA, BTC_WEEK_QUERY);
    assert_eq!(run.code, Some(0), "stdout:\n{}\nstderr:\n{}", run.stdout, run.stderr);
    assert!(run.stderr.is_empty(), "expected empty stderr, got:\n{}", run.stderr);
    assert!(run.stdout.contains("PASS  unique(open_time)  [proven up to 3 rows/table]"));
    assert!(run.stdout.contains("PASS  not_null(open_time)  [proven up to 3 rows/table]"));
    assert!(!run.stdout.contains("FAIL"));
}

#[test]
fn adr_0004_motivating_query_fails_without_unique_axiom_in_text_and_json() {
    let text_run = check_text(ANALYTICS_PRICES_NO_KEY_SCHEMA, BTC_WEEK_QUERY);
    assert_eq!(text_run.code, Some(1), "stdout:\n{}", text_run.stdout);
    assert!(text_run.stderr.is_empty(), "expected empty stderr, got:\n{}", text_run.stderr);
    assert!(text_run.stdout.contains("FAIL  unique(open_time)"));
    assert!(text_run.stdout.contains("PASS  not_null(open_time)"));
    assert!(text_run.stdout.contains("Input table: analytics.int_binance_token_prices"));

    let (json_code, report) = check_json(ANALYTICS_PRICES_NO_KEY_SCHEMA, BTC_WEEK_QUERY);
    assert_eq!(json_code, Some(1));
    assert_eq!(outcome_names(&report), ["Violated", "Proven"]);
    let unique_result = &law_results(&report)[0];
    assert_eq!(
        violated_input_keys(unique_result),
        BTreeSet::from([String::from("analytics.int_binance_token_prices")])
    );
    let output_rows = unique_result["outcome"]["Violated"]["counterexample"]["output"]["rows"]
        .as_array()
        .expect("output rows should be an array");
    assert!(output_rows.len() >= 2, "expected colliding BTC rows: {output_rows:?}");
    for row in output_rows {
        assert_eq!(row["cells"][0], serde_json::json!({"Text": "BTC"}));
        let open_time = row["cells"][1]["TimestampTz"]
            .as_str()
            .expect("open_time should be a TimestampTz string");
        let wall = open_time.strip_suffix("+00").expect("TimestampTz should render in UTC");
        assert!(
            ("2026-11-01 00:00:00".."2026-11-08 00:00:00").contains(&wall),
            "open_time `{open_time}` should lie in the requested week"
        );
    }
}

#[test]
fn search_path_resolves_unqualified_orders_to_billing_and_qualified_to_public() {
    let billing_run = check_text(SEARCH_PATH_ORDERS_SCHEMA, UNQUALIFIED_ORDERS_QUERY);
    assert_eq!(billing_run.code, Some(0), "stdout:\n{}", billing_run.stdout);
    assert!(billing_run.stderr.is_empty());
    assert!(billing_run.stdout.contains("PASS  not_null(id)"));

    let public_run = check_text(SEARCH_PATH_ORDERS_SCHEMA, QUALIFIED_PUBLIC_ORDERS_QUERY);
    assert_eq!(public_run.code, Some(1), "stdout:\n{}", public_run.stdout);
    assert!(public_run.stderr.is_empty());
    assert!(public_run.stdout.contains("Input table: public.orders"));
    assert!(public_run.stdout.contains("<NULL>"));

    let (json_code, report) = check_json(SEARCH_PATH_ORDERS_SCHEMA, QUALIFIED_PUBLIC_ORDERS_QUERY);
    assert_eq!(json_code, Some(1));
    assert_eq!(outcome_names(&report), ["Violated"]);
    let inputs = violated_inputs(&law_results(&report)[0]);
    assert!(inputs.contains_key("public.orders"));
    assert_eq!(inputs["public.orders"]["rows"][0]["cells"][0], serde_json::json!("Null"));
}

#[test]
fn cross_schema_inner_join_on_colliding_names_handles_nulls_and_bag_duplicates() {
    let (code, report) = check_json(SEARCH_PATH_ORDERS_SCHEMA, CROSS_SCHEMA_INNER_JOIN_QUERY);
    assert_eq!(code, Some(1));
    assert_eq!(outcome_names(&report), ["Proven", "Violated"]);

    let unique_result = &law_results(&report)[1];
    assert_eq!(
        violated_input_keys(unique_result),
        BTreeSet::from([String::from("billing.orders"), String::from("public.orders")])
    );
    let output_rows = unique_result["outcome"]["Violated"]["counterexample"]["output"]["rows"]
        .as_array()
        .expect("output rows should be an array");
    assert!(output_rows.len() >= 2, "bag duplicates should yield colliding rows: {output_rows:?}");
    let unique_ids: BTreeSet<String> =
        output_rows.iter().map(|row| row["cells"][0].to_string()).collect();
    assert!(
        unique_ids.len() < output_rows.len(),
        "expected at least two output rows sharing cells[0]: {output_rows:?}"
    );
}

#[test]
fn cross_schema_left_join_on_colliding_names_exposes_null_padding_and_fanout() {
    let text_run = check_text(SEARCH_PATH_ORDERS_SCHEMA, CROSS_SCHEMA_LEFT_JOIN_QUERY);
    assert_eq!(text_run.code, Some(1), "stdout:\n{}", text_run.stdout);
    assert!(text_run.stderr.is_empty());
    assert!(text_run.stdout.contains("Input table: billing.orders"));
    assert!(text_run.stdout.contains("Input table: public.orders"));

    let (code, report) = check_json(SEARCH_PATH_ORDERS_SCHEMA, CROSS_SCHEMA_LEFT_JOIN_QUERY);
    assert_eq!(code, Some(1));
    assert_eq!(outcome_names(&report), ["Violated", "Violated"]);

    let not_null_result = &law_results(&report)[0];
    let padded_rows = not_null_result["outcome"]["Violated"]["counterexample"]["output"]["rows"]
        .as_array()
        .expect("output rows should be an array");
    assert!(
        padded_rows.iter().any(|row| row["cells"][1] == serde_json::json!("Null")),
        "LEFT JOIN should NULL-pad unmatched right columns: {padded_rows:?}"
    );
    let unique_result = &law_results(&report)[1];
    let fanout_rows = unique_result["outcome"]["Violated"]["counterexample"]["output"]["rows"]
        .as_array()
        .expect("output rows should be an array");
    assert!(fanout_rows.len() >= 2, "duplicate rows should violate unique: {fanout_rows:?}");
}

#[test]
fn cross_schema_foreign_key_proves_non_null_join_and_allows_null_children() {
    let proven = check_text(FK_SCHEMA, FK_NON_NULL_QUERY);
    assert_eq!(proven.code, Some(0), "stdout:\n{}", proven.stdout);
    assert!(proven.stderr.is_empty());
    assert!(proven.stdout.contains("PASS  not_null(matched_order_id)"));

    let without_fk = check_text(FK_NO_AXIOM_SCHEMA, FK_NON_NULL_QUERY);
    assert_eq!(without_fk.code, Some(1), "stdout:\n{}", without_fk.stdout);
    assert!(without_fk.stderr.is_empty());
    assert!(without_fk.stdout.contains("Input table: billing.invoices"));
    assert!(without_fk.stdout.contains("Input table: public.orders"));

    let (null_child_code, null_child_report) = check_json(FK_SCHEMA, FK_NULLABLE_QUERY);
    assert_eq!(null_child_code, Some(1));
    assert_eq!(outcome_names(&null_child_report), ["Violated"]);
    let violated = &law_results(&null_child_report)[0];
    let invoice_rows = violated_inputs(violated)["billing.invoices"]["rows"]
        .as_array()
        .expect("billing.invoices rows should be an array");
    assert!(
        invoice_rows.iter().any(|row| row["cells"][1] == serde_json::json!("Null")),
        "NULL child value must satisfy the foreign key: {invoice_rows:?}"
    );
}

#[test]
fn schema_qualified_preserves_sum_passes_and_fails_with_canonical_rendering() {
    let pass_run = check_text(PRESERVES_SUM_SCHEMA, PRESERVES_SUM_PASS_QUERY);
    assert_eq!(pass_run.code, Some(0), "stdout:\n{}", pass_run.stdout);
    assert!(pass_run.stderr.is_empty());
    assert!(pass_run.stdout.contains("PASS  preserves_sum(analytics.orders.amount -> total)"));

    let fail_text = check_text(PRESERVES_SUM_SCHEMA, PRESERVES_SUM_FAIL_QUERY);
    assert_eq!(fail_text.code, Some(1), "stdout:\n{}", fail_text.stdout);
    assert!(fail_text.stderr.is_empty());
    assert!(fail_text.stdout.contains("FAIL  preserves_sum(analytics.orders.amount -> total)"));
    assert!(fail_text.stdout.contains("Input table: analytics.orders"));

    let (fail_json_code, report) = check_json(PRESERVES_SUM_SCHEMA, PRESERVES_SUM_FAIL_QUERY);
    assert_eq!(fail_json_code, Some(1));
    assert_eq!(outcome_names(&report), ["Violated"]);
    let result = &law_results(&report)[0];
    assert_eq!(result["label"]["law"], "preserves_sum");
    assert_eq!(result["label"]["text"], "preserves_sum(analytics.orders.amount -> total)");
    let violation_line = format!("]\n  Violation: {}\n", totals_violation(result));
    assert!(fail_text.stdout.contains(&violation_line), "{}", fail_text.stdout);
    assert_eq!(violated_input_keys(result), BTreeSet::from([String::from("analytics.orders")]));
}

fn totals_violation(result: &serde_json::Value) -> &str {
    let violation = result["violation"].as_str().expect("a violated result names its violation");
    let names_both_totals = violation.starts_with("SUM(total) = ")
        && violation.contains(", SUM(analytics.orders.amount) = ");
    assert!(names_both_totals, "{violation}");
    violation
}

#[test]
fn literal_dot_table_names_produce_distinct_canonical_json_keys() {
    let text_run = check_text(DOTTED_NAMES_SCHEMA, DOTTED_NAMES_QUERY);
    assert_eq!(text_run.code, Some(1), "stdout:\n{}", text_run.stdout);
    assert!(text_run.stderr.is_empty());
    assert!(text_run.stdout.contains("Input table: \"a.b\".c"));
    assert!(text_run.stdout.contains("Input table: a.\"b.c\""));

    let (json_code, report) = check_json(DOTTED_NAMES_SCHEMA, DOTTED_NAMES_QUERY);
    assert_eq!(json_code, Some(1));
    assert_eq!(outcome_names(&report), ["Violated"]);
    let keys = violated_input_keys(&law_results(&report)[0]);
    assert_eq!(keys, BTreeSet::from([String::from("\"a.b\".c"), String::from("a.\"b.c\"")]));
}

#[test]
fn ambiguous_table_reference_exits_2_with_exact_span() {
    assert_exit_2_diagnostic(
        SEARCH_PATH_ORDERS_SCHEMA,
        ERR_AMBIGUOUS_TABLE_QUERY,
        "ambiguous table reference `orders`",
        "tests/fixtures/multipart_err_ambiguous_table.sql:2:8",
        "   ·        ─────────",
    );
}

#[test]
fn unknown_qualified_table_exits_2_with_exact_span() {
    assert_exit_2_diagnostic(
        PRESERVES_SUM_SCHEMA,
        ERR_UNKNOWN_TABLE_QUERY,
        "unknown table `analytics.ghost`",
        "tests/fixtures/multipart_err_unknown_table.sql:3:6",
        "   ·      ───────────────",
    );
}

#[test]
fn catalog_qualified_table_name_exits_2_with_exact_span() {
    assert_exit_2_diagnostic(
        PRESERVES_SUM_SCHEMA,
        ERR_CATALOG_TABLE_QUERY,
        "catalog-qualified table name",
        "tests/fixtures/multipart_err_catalog_table.sql:3:6",
        "   ·      ───────────────────",
    );
}

#[test]
fn dollar_user_in_search_path_exits_2_with_schema_span() {
    assert_exit_2_diagnostic(
        ERR_DOLLAR_USER_SCHEMA,
        PRESERVES_SUM_PASS_QUERY,
        "\"$user\"",
        "tests/fixtures/multipart_err_dollar_user_schema.toml:2:15",
        "   ·               ───────────────────",
    );
}

#[test]
fn four_part_preserves_sum_exits_2_with_directive_span() {
    assert_exit_2_diagnostic(
        PRESERVES_SUM_SCHEMA,
        ERR_FOUR_PART_PRESERVES_SUM_QUERY,
        "catalog-qualified table name is not supported",
        "tests/fixtures/multipart_err_four_part_preserves_sum.sql:1:4",
        "   ·    ───────────────────────────────────────────────────────",
    );
}

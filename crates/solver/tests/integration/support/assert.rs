use sqlws_ir::{Counterexample, Law, RelationalExpression, VerificationOutcome, VerificationSpec};
use sqlws_solver::{verify, verify_in_domain};

use crate::oracle::{duckdb_input_domain, verify_counterexample};
use crate::support::dsl::bound;

pub(crate) fn assert_proven(
    plan: &RelationalExpression,
    spec: &VerificationSpec,
    expected_law: &Law,
    expected_bound: usize,
) {
    let results = verify(plan, spec).expect("verification must succeed");
    assert_eq!(results.len(), 1);
    let result = results.into_iter().next().expect("single law result must exist");
    assert_eq!(&result.law, expected_law);
    match result.outcome {
        VerificationOutcome::ProvenUpToBound { bound: actual } => {
            assert_eq!(actual, bound(expected_bound));
        }
        VerificationOutcome::Violated(cx) => {
            panic!("expected ProvenUpToBound {{ bound: {expected_bound} }}, got Violated({cx:?})")
        }
    }
}

pub(crate) fn expect_violated_oracle_ok(
    plan: &RelationalExpression,
    spec: &VerificationSpec,
    expected_law: &Law,
    sql: &str,
) -> Counterexample {
    let results =
        verify_in_domain(plan, spec, duckdb_input_domain()).expect("verification must succeed");
    assert_eq!(results.len(), 1);
    let result = results.into_iter().next().expect("single law result must exist");
    assert_eq!(&result.law, expected_law);
    let cx = match result.outcome {
        VerificationOutcome::Violated(cx) => cx,
        VerificationOutcome::ProvenUpToBound { bound } => {
            panic!("expected Violated, got ProvenUpToBound {{ bound: {bound} }}")
        }
    };
    verify_counterexample(sql, spec, expected_law, &cx)
        .unwrap_or_else(|err| panic!("DuckDB oracle rejected counterexample for `{sql}`: {err:?}"));
    cx
}

pub(crate) fn assert_smt2_snapshot(name: &str, smt2: &str) {
    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots"));
    settings.set_prepend_module_to_snapshot(false);
    settings.bind(|| {
        insta::assert_snapshot!(name, smt2);
    });
}

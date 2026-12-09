use sqlws_ir::{ClaimResult, Counterexample, Outcome, RelationalExpression};
use sqlws_laws::Call;
use sqlws_solver::{InputDomain, SolverError, dump_smt2};

use crate::oracle::{duckdb_input_domain, verify_counterexample};
use crate::support::case::{CallSpec, verified_in_domain};
use crate::support::dsl::bound;

pub(crate) fn assert_proven(
    plan: &RelationalExpression,
    spec: &CallSpec,
    expected_law: &Call,
    expected_bound: usize,
) {
    let result = result_for(plan, spec, expected_law, InputDomain::POSTGRES);
    match result.outcome {
        Outcome::Proven { bound: actual, uses: _ } => {
            assert_eq!(actual, bound(expected_bound));
        }
        Outcome::Violated { counterexample, witness } => panic!(
            "expected Proven {{ bound: {expected_bound} }}, got Violated({counterexample:?}, {witness:?})"
        ),
    }
}

pub(crate) fn expect_violated_oracle_ok(
    plan: &RelationalExpression,
    spec: &CallSpec,
    expected_law: &Call,
    sql: &str,
) -> Counterexample {
    let result = result_for(plan, spec, expected_law, duckdb_input_domain());
    let cx = match result.outcome {
        Outcome::Violated { counterexample, witness: _ } => counterexample,
        Outcome::Proven { bound, uses: _ } => {
            panic!("expected Violated, got Proven {{ bound: {bound} }}")
        }
    };
    verify_counterexample(sql, plan, spec, expected_law, &cx)
        .unwrap_or_else(|err| panic!("DuckDB oracle rejected counterexample for `{sql}`: {err:?}"));
    cx
}

fn result_for(
    plan: &RelationalExpression,
    spec: &CallSpec,
    expected_law: &Call,
    domain: InputDomain,
) -> ClaimResult {
    let pairs = verified_in_domain(plan, spec, domain);
    let mut matching = pairs.into_iter().filter(|(call, _)| call == expected_law);
    let (Some((_, result)), None) = (matching.next(), matching.next()) else {
        panic!("expected exactly one result for {expected_law:?}, laws: {:#?}", spec.laws);
    };
    result
}

pub(crate) fn law_smt2(
    plan: &RelationalExpression,
    spec: &CallSpec,
    law: &Call,
    max_bound: usize,
) -> Result<String, SolverError> {
    let bound_spec = spec.bind(plan).unwrap_or_else(|err| panic!("the spec must bind: {err:?}"));
    let claim = bound_spec
        .law_calls
        .iter()
        .zip(&bound_spec.spec.laws)
        .find_map(|(call, claim)| (call == law).then_some(claim))
        .unwrap_or_else(|| panic!("{law:?} must be one of the spec's laws"));
    dump_smt2(plan, &bound_spec.spec, claim, bound(max_bound))
}

pub(crate) fn assert_smt2_snapshot(name: &str, smt2: &str) {
    let mut settings = insta::Settings::clone_current();
    settings.set_snapshot_path(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/snapshots"));
    settings.set_prepend_module_to_snapshot(false);
    settings.bind(|| {
        insta::assert_snapshot!(name, smt2);
    });
}

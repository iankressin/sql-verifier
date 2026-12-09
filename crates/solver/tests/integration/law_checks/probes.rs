use std::cell::RefCell;
use std::slice;

use proptest::prelude::{BoxedStrategy, any};
use proptest::test_runner::TestRunner;
use sqlws_ir::{
    Claim, ClaimResult, Counterexample, Law, LawResult, Outcome, VerificationOutcome, Witness,
};
use sqlws_solver::{ClaimProblem, verify_claims_in_domain, verify_in_domain};

use super::calls::{CaseClaims, claims_for_case, holds_for_law};
use super::duck::probe_row_counts;
use crate::fuzz::r#gen::{
    FuzzCase, join_aggregate_case_strategy, join_case_strategy, single_table_case_strategy,
};
use crate::fuzz::sample::sample_valid_datasets;
use crate::fuzz_oracle::fuzz_config;
use crate::oracle::{
    DuckDbSession, check_schema_and_axioms, duckdb_input_domain, normalize_inputs,
};

const PROVEN_SAMPLE_COUNT: usize = 25;

fn run_probe_suite(default_cases: u32, case_strategy: BoxedStrategy<FuzzCase>) {
    let session = RefCell::new(DuckDbSession::open().expect("DuckDB session must initialize"));
    let mut runner = TestRunner::new(fuzz_config(file!(), default_cases));
    let strategy = (case_strategy, any::<u64>());
    runner
        .run(&strategy, |(case, sample_seed)| {
            assert_registry_probes(&case, sample_seed, &mut session.borrow_mut());
            Ok(())
        })
        .unwrap_or_else(|err| panic!("registry probe suite failed:\n{err}"));
}

fn assert_registry_probes(case: &FuzzCase, sample_seed: u64, session: &mut DuckDbSession) {
    let claims = claims_for_case(case);
    assert_labels(case, &claims);
    let claim_results = claim_verdicts(case, &claims);
    let law_results = law_verdicts(case);
    assert_same_verdict_kinds(case, &claim_results, &law_results);
    let mut proven = Vec::new();
    for ((law, claim), result) in case.spec.laws.iter().zip(&claims.laws).zip(&claim_results) {
        match &result.outcome {
            Outcome::Violated { counterexample, witness } => {
                let violation = Violation { law, claim, counterexample, witness };
                assert_violated_claim(case, &violation, session);
            }
            Outcome::Proven { .. } => proven.push(claim),
        }
    }
    if !proven.is_empty() {
        assert_proven_claims(case, &proven, sample_seed, session);
    }
}

fn assert_labels(case: &FuzzCase, claims: &CaseClaims) {
    assert_eq!(
        claims.laws.len(),
        case.spec.laws.len(),
        "one claim per law:\n{}\nclaims: {claims:#?}",
        case.fmt_context(),
    );
    for (law, claim) in case.spec.laws.iter().zip(&claims.laws) {
        assert_eq!(claim.label.text, law.to_string(), "law label:\n{}", case.fmt_context());
    }
    assert_eq!(
        claims.axioms.len(),
        case.spec.axioms.len(),
        "one claim per axiom:\n{}\nclaims: {claims:#?}",
        case.fmt_context(),
    );
    for (axiom, claim) in case.spec.axioms.iter().zip(&claims.axioms) {
        assert_eq!(claim.label.text, axiom.to_string(), "axiom label:\n{}", case.fmt_context());
    }
}

fn claim_verdicts(case: &FuzzCase, claims: &CaseClaims) -> Vec<ClaimResult> {
    let problem = ClaimProblem {
        catalog: &case.spec.catalog,
        axioms: &claims.axioms,
        laws: &claims.laws,
        max_bound: case.spec.max_bound,
    };
    verify_claims_in_domain(&case.plan, &problem, duckdb_input_domain()).unwrap_or_else(|err| {
        panic!("verify_claims_in_domain failed: {err:?}\n{}", case.fmt_context())
    })
}

fn law_verdicts(case: &FuzzCase) -> Vec<LawResult> {
    verify_in_domain(&case.plan, &case.spec, duckdb_input_domain())
        .unwrap_or_else(|err| panic!("verify_in_domain failed: {err:?}\n{}", case.fmt_context()))
}

fn assert_same_verdict_kinds(
    case: &FuzzCase,
    claim_results: &[ClaimResult],
    law_results: &[LawResult],
) {
    assert_eq!(
        claim_results.len(),
        law_results.len(),
        "result count mismatch:\n{}\nclaim results: {claim_results:#?}\nlaw results: {law_results:#?}",
        case.fmt_context(),
    );
    for (claim_result, law_result) in claim_results.iter().zip(law_results) {
        let claim_proven = matches!(claim_result.outcome, Outcome::Proven { .. });
        let law_proven = matches!(law_result.outcome, VerificationOutcome::ProvenUpToBound { .. });
        assert_eq!(
            claim_proven,
            law_proven,
            "verdict kinds differ for {}:\n{}\nclaim result: {claim_result:#?}\nlaw result: {law_result:#?}",
            law_result.law,
            case.fmt_context(),
        );
    }
}

struct Violation<'a> {
    law: &'a Law,
    claim: &'a Claim,
    counterexample: &'a Counterexample,
    witness: &'a Witness,
}

fn assert_violated_claim(case: &FuzzCase, violation: &Violation<'_>, session: &mut DuckDbSession) {
    let Violation { law, claim, counterexample, witness } = violation;
    let context = || {
        format!(
            "{}\nlaw: {law}\nclaim: {claim:#?}\ncounterexample: {counterexample:#?}\nwitness: {witness:#?}",
            case.fmt_context()
        )
    };
    if let Err(err) = check_schema_and_axioms(&case.spec, &counterexample.inputs) {
        panic!("counterexample breaks the schema or an axiom: {err:?}\n{}", context());
    }
    let inputs = normalize_inputs(&case.spec.catalog, &counterexample.inputs);
    let counts = probe_row_counts(session, &case.spec.catalog, claim, slice::from_ref(&inputs));
    let witnessed = counts.first().and_then(|probe_counts| probe_counts.get(witness.probe));
    assert!(
        witnessed.is_some_and(|count| *count >= 1),
        "DuckDB finds no row for probe #{} on the counterexample: {counts:?}\n{}",
        witness.probe,
        context(),
    );
    assert_eq!(
        holds_for_law(case, law, &inputs, &counterexample.output),
        Ok(false),
        "holds must reject the counterexample\n{}",
        context(),
    );
}

fn assert_proven_claims(
    case: &FuzzCase,
    proven: &[&Claim],
    sample_seed: u64,
    session: &mut DuckDbSession,
) {
    let datasets = sample_valid_datasets(
        &case.spec,
        case.spec.max_bound.get(),
        sample_seed,
        PROVEN_SAMPLE_COUNT,
        |dataset| check_schema_and_axioms(&case.spec, dataset).is_ok(),
    );
    assert!(!datasets.is_empty(), "the sampler returned no dataset:\n{}", case.fmt_context());
    for claim in proven {
        let counts = probe_row_counts(session, &case.spec.catalog, claim, &datasets);
        assert_eq!(counts.len(), datasets.len(), "one count row per dataset for {claim:#?}");
        for (dataset, probe_counts) in datasets.iter().zip(&counts) {
            assert!(
                probe_counts.iter().all(|count| *count == 0),
                "a probe of a proven claim finds rows: {probe_counts:?}\n{}\nclaim: {claim:#?}\ndataset: {dataset:#?}",
                case.fmt_context(),
            );
        }
    }
}

#[test]
fn registry_probes_single_table() {
    run_probe_suite(16, single_table_case_strategy());
}

#[test]
fn registry_probes_join() {
    run_probe_suite(12, join_case_strategy());
}

#[test]
fn registry_probes_join_aggregate() {
    run_probe_suite(10, join_aggregate_case_strategy());
}

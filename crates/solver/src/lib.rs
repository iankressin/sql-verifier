//! Solver backend for the SQL verifier: encodes `ir` values as Z3 constraints, runs
//! bounded model checking, and extracts counterexamples.
//!
//! This crate never sees SQL text or TOML; it consumes only `ir` values.

mod domain;
mod encode;
mod engine;
mod error;
mod extract;
mod relational;
mod scalar;
mod sym;
mod text_domain;
mod z3_ops;

#[cfg(test)]
#[path = "legacy/fuzz_shim.rs"]
mod fuzz;
mod legacy;
#[cfg(test)]
#[path = "legacy/oracle_shim.rs"]
mod oracle;
#[cfg(test)]
mod test_support;

use sqlws_ir::{
    Catalog, Claim, ClaimResult, Law, LawResult, RelationalExpression, VerificationBound,
    VerificationSpec,
};

use crate::engine::Engine;
use crate::legacy::{axiom_claim, law_claim, law_result};

pub use domain::{InputDomain, InputDomainError, MAX_BOUNDED_NUMERIC_PRECISION, NumericDomain};
pub use error::SolverError;

/// The claims to check against one query: axiom claims every input database satisfies, and law
/// claims the query's result must satisfy.
#[derive(Clone, Copy, Debug)]
pub struct ClaimProblem<'a> {
    pub catalog: &'a Catalog,
    pub axioms: &'a [Claim],
    pub laws: &'a [Claim],
    pub max_bound: VerificationBound,
}

/// Checks every law claim of `problem` against `plan` with iterative deepening from bound `1` up
/// to `problem.max_bound`, over every database `PostgreSQL` can store ([`InputDomain::POSTGRES`]).
///
/// # Errors
/// Returns [`SolverError`] if `plan`, the catalog or a claim fails IR validation, encoding fails,
/// Z3 returns `Unknown`, or counterexample extraction fails.
pub fn verify_claims(
    plan: &RelationalExpression,
    problem: &ClaimProblem<'_>,
) -> Result<Vec<ClaimResult>, SolverError> {
    verify_claims_in_domain(plan, problem, InputDomain::POSTGRES)
}

/// Checks like [`verify_claims`], but symbolic input cells only take values inside `domain`.
///
/// # Errors
/// Returns [`SolverError`] if `plan`, the catalog or a claim fails IR validation, encoding fails,
/// Z3 returns `Unknown`, or counterexample extraction fails.
pub fn verify_claims_in_domain(
    plan: &RelationalExpression,
    problem: &ClaimProblem<'_>,
    domain: InputDomain,
) -> Result<Vec<ClaimResult>, SolverError> {
    let output_schema = sqlws_ir::validate_plan(problem.catalog, plan)?;
    sqlws_ir::validate_catalog(problem.catalog)?;
    for claim in problem.axioms.iter().chain(problem.laws) {
        sqlws_ir::validate_claim(problem.catalog, claim)?;
    }
    let engine = Engine::new(plan, problem.catalog, problem.axioms, output_schema, domain);
    let verify_law = |law: &Claim| {
        let outcome = engine.verify(law, problem.max_bound)?;
        Ok(ClaimResult { label: law.label.clone(), outcome })
    };
    problem.laws.iter().map(verify_law).collect()
}

/// Verifies every law in `spec` against `plan` using iterative deepening from bound `1` up to
/// `spec.max_bound`, over every database `PostgreSQL` can store ([`InputDomain::POSTGRES`]).
///
/// # Errors
/// Returns [`SolverError`] if `plan` or `spec` fails IR validation, encoding fails, Z3 returns
/// `Unknown`, or counterexample extraction fails.
pub fn verify(
    plan: &RelationalExpression,
    spec: &VerificationSpec,
) -> Result<Vec<LawResult>, SolverError> {
    verify_in_domain(plan, spec, InputDomain::POSTGRES)
}

/// Verifies like [`verify`], but symbolic input cells only take values inside `domain`.
///
/// A law proven here holds only for databases whose input values lie in `domain`; with
/// [`InputDomain::POSTGRES`] this is exactly [`verify`].
///
/// # Errors
/// Returns [`SolverError`] if `plan` or `spec` fails IR validation, encoding fails, Z3 returns
/// `Unknown`, or counterexample extraction fails.
pub fn verify_in_domain(
    plan: &RelationalExpression,
    spec: &VerificationSpec,
    domain: InputDomain,
) -> Result<Vec<LawResult>, SolverError> {
    let output_schema = sqlws_ir::validate_plan(&spec.catalog, plan)?;
    sqlws_ir::validate_spec(spec, &output_schema)?;
    let axioms: Vec<Claim> = spec.axioms.iter().map(axiom_claim).collect();
    let engine = Engine::new(plan, &spec.catalog, &axioms, output_schema, domain);
    let verify_law = |law: &Law| {
        let outcome = engine.verify(&law_claim(plan, law), spec.max_bound)?;
        Ok(law_result(law, outcome))
    };
    spec.laws.iter().map(verify_law).collect()
}

/// Returns a deterministic SMT-LIB2 representation of the bounded verification constraints for
/// `(plan, spec, law, bound)` over [`InputDomain::POSTGRES`].
///
/// # Errors
/// Returns [`SolverError`] if `plan`, `spec`'s catalog or axioms, or `law` fails IR validation, or
/// encoding fails.
pub fn dump_smt2(
    plan: &RelationalExpression,
    spec: &VerificationSpec,
    law: &Law,
    bound: VerificationBound,
) -> Result<String, SolverError> {
    let output_schema = sqlws_ir::validate_plan(&spec.catalog, plan)?;
    sqlws_ir::validate_catalog(&spec.catalog)?;
    spec.axioms.iter().try_for_each(|axiom| sqlws_ir::validate_axiom(&spec.catalog, axiom))?;
    sqlws_ir::validate_law(&spec.catalog, &output_schema, law)?;
    let axioms: Vec<Claim> = spec.axioms.iter().map(axiom_claim).collect();
    let engine = Engine::new(plan, &spec.catalog, &axioms, output_schema, InputDomain::POSTGRES);
    engine.dump_smt2(&law_claim(plan, law), bound)
}

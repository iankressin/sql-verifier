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
#[cfg(test)]
mod legacy;
#[cfg(test)]
#[path = "legacy/oracle_shim.rs"]
mod oracle;
#[cfg(test)]
mod test_support;

use sqlws_ir::{
    Catalog, Claim, ClaimResult, Counterexample, Law, LawResult, OutputSchema,
    RelationalExpression, VerificationBound, VerificationOutcome, VerificationSpec,
};
use z3::{Config, SatResult, Solver};

use crate::domain::DecimalRefinement;
use crate::encode::{
    alloc_input_tables, decimal_refinement_constraints, encode_axioms, encode_law_violation,
    output_magnitude_constraints, unconstrained_numeric_cells,
};
use crate::engine::Engine;
use crate::extract::{ExtractOutcome, Extractor};
use crate::relational::encode_rel;
use crate::sym::{SymInputs, SymTable};
use crate::text_domain::TextDomain;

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
    let problem = Problem::new(plan, spec, domain)?;
    let verify_law = |law: &Law| Ok(LawResult { law: law.clone(), outcome: problem.verify(law)? });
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
    let problem = Problem {
        plan,
        spec,
        output_schema,
        text_domain: TextDomain::from_plan(plan),
        input_domain: InputDomain::POSTGRES,
    };
    problem.solve(law, bound.get(), |solver, _, _| Ok(solver.to_string()))
}

pub(crate) struct Problem<'a> {
    plan: &'a RelationalExpression,
    spec: &'a VerificationSpec,
    output_schema: OutputSchema,
    text_domain: TextDomain,
    input_domain: InputDomain,
}

impl<'a> Problem<'a> {
    fn new(
        plan: &'a RelationalExpression,
        spec: &'a VerificationSpec,
        input_domain: InputDomain,
    ) -> Result<Self, SolverError> {
        let output_schema = sqlws_ir::validate_plan(&spec.catalog, plan)?;
        sqlws_ir::validate_spec(spec, &output_schema)?;
        let text_domain = TextDomain::from_plan(plan);
        Ok(Self { plan, spec, output_schema, text_domain, input_domain })
    }

    fn verify(&self, law: &Law) -> Result<VerificationOutcome, SolverError> {
        for bound in 1..=self.spec.max_bound.get() {
            let counterexample = self.solve(law, bound, |solver, inputs, output| {
                self.find_counterexample(solver, &inputs, &output)
            })?;
            if let Some(cx) = counterexample {
                return Ok(VerificationOutcome::Violated(cx));
            }
        }
        Ok(VerificationOutcome::ProvenUpToBound { bound: self.spec.max_bound })
    }

    /// Solves over the reals first; a model whose unconstrained `numeric` cell holds a value
    /// `PostgreSQL` cannot store triggers a re-solve with those cells restricted to `PostgreSQL`'s
    /// decimals, so both verdicts stay exact.
    fn find_counterexample(
        &self,
        solver: &Solver,
        inputs: &SymInputs,
        output: &SymTable,
    ) -> Result<Option<Counterexample>, SolverError> {
        let mut applied: Option<DecimalRefinement> = None;
        loop {
            let needed = match self.check_and_extract(solver, inputs, output)? {
                None => return Ok(None),
                Some(ExtractOutcome::Counterexample(cx)) => return Ok(Some(cx)),
                Some(ExtractOutcome::NeedsRefinement(needed)) => needed,
            };
            if applied >= Some(needed) {
                return Err(SolverError::invariant(format!(
                    "model holds a numeric value PostgreSQL cannot store after {needed:?} refinement"
                )));
            }
            let cells = unconstrained_numeric_cells(&self.spec.catalog, inputs, self.input_domain)?;
            let mut constraints = decimal_refinement_constraints(&cells, needed);
            if needed == DecimalRefinement::ScaleAndMagnitude {
                constraints.extend(output_magnitude_constraints(output)?);
            }
            if constraints.is_empty() {
                return Err(SolverError::invariant(
                    "non-decimal value without unconstrained numeric inputs",
                ));
            }
            for constraint in constraints {
                solver.assert(&constraint);
            }
            applied = Some(needed);
        }
    }

    fn check_and_extract(
        &self,
        solver: &Solver,
        inputs: &SymInputs,
        output: &SymTable,
    ) -> Result<Option<ExtractOutcome>, SolverError> {
        match solver.check() {
            SatResult::Unsat => Ok(None),
            SatResult::Sat => {
                let model = solver.get_model().ok_or(SolverError::ModelMissing)?;
                let extractor = Extractor::new(&model, &self.text_domain);
                let catalog = &self.spec.catalog;
                extractor.counterexample(catalog, &self.output_schema, inputs, output).map(Some)
            }
            SatResult::Unknown => {
                let reason = solver.get_reason_unknown();
                let reason = reason.unwrap_or_else(|| String::from("unspecified"));
                Err(SolverError::SolverUnknown { reason })
            }
        }
    }

    fn solve<T: Send + Sync>(
        &self,
        law: &Law,
        bound: usize,
        inspect: impl FnOnce(&Solver, SymInputs, SymTable) -> Result<T, SolverError> + Send + Sync,
    ) -> Result<T, SolverError> {
        z3::with_z3_config(&Config::new(), || {
            let solver = Solver::new();
            let (inputs, schema_constraints) =
                alloc_input_tables(&self.spec.catalog, bound, self.input_domain);
            let axiom_constraints = encode_axioms(&self.spec.axioms, &inputs)?;
            let output = encode_rel(self.plan, &inputs, &self.text_domain)?;
            let violation = encode_law_violation(law, &inputs, &output)?;
            for constraint in schema_constraints.iter().chain(&axiom_constraints) {
                solver.assert(constraint);
            }
            solver.assert(&violation);
            inspect(&solver, inputs, output)
        })
    }
}

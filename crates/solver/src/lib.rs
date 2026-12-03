//! Solver backend for the SQL verifier: encodes `ir` values as Z3 constraints, runs
//! bounded model checking, and extracts counterexamples.
//!
//! This crate never sees SQL text or TOML; it consumes only `ir` values.

mod aggregate;
mod encode;
mod error;
mod extract;
mod law;
mod logic;
mod sym;
mod text_domain;

use ir::{
    Counterexample, IrError, Law, LawResult, OutputSchema, RelationalExpression,
    VerificationOutcome, VerificationSpec,
};
use z3::{Config, SatResult, Solver};

use crate::encode::{alloc_input_tables, encode_axioms, encode_rel};
use crate::extract::extract_counterexample;
use crate::law::encode_law_violation;
use crate::sym::{SymInputs, SymTable};
use crate::text_domain::TextDomain;

pub use error::SolverError;

/// Verifies every law in `spec` against `plan` using iterative deepening from bound `1` up to
/// `spec.max_bound`.
///
/// # Errors
/// Returns [`SolverError`] if `plan` or `spec` fails IR validation, encoding fails, Z3 returns
/// `Unknown`, or counterexample extraction fails.
pub fn verify(
    plan: &RelationalExpression,
    spec: &VerificationSpec,
) -> Result<Vec<LawResult>, SolverError> {
    let problem = Problem::new(plan, spec)?;
    let verify_law = |law: &Law| Ok(LawResult { law: law.clone(), outcome: problem.verify(law)? });
    spec.laws.iter().map(verify_law).collect()
}

/// Returns a deterministic SMT-LIB2 representation of the bounded verification constraints for
/// `(plan, spec, law, bound)`.
///
/// # Errors
/// Returns [`SolverError`] if `bound == 0`, `plan`, `spec`, or `law` fails IR validation, or
/// encoding fails.
pub fn dump_smt2(
    plan: &RelationalExpression,
    spec: &VerificationSpec,
    law: &Law,
    bound: usize,
) -> Result<String, SolverError> {
    if bound == 0 {
        return Err(SolverError::Ir(IrError::InvalidBound { max_bound: 0 }));
    }
    let problem = Problem::new(plan, spec)?;
    let standalone = VerificationSpec {
        catalog: spec.catalog.clone(),
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound,
    };
    ir::validate_spec(&standalone, &problem.output_schema)?;
    z3::with_z3_config(&Config::new(), || {
        let solver = Solver::new();
        problem.assert_bounded(&solver, law, bound)?;
        Ok(solver.to_string())
    })
}

pub(crate) struct Problem<'a> {
    plan: &'a RelationalExpression,
    spec: &'a VerificationSpec,
    output_schema: OutputSchema,
    text_domain: TextDomain,
}

impl<'a> Problem<'a> {
    fn new(
        plan: &'a RelationalExpression,
        spec: &'a VerificationSpec,
    ) -> Result<Self, SolverError> {
        let output_schema = ir::validate_plan(&spec.catalog, plan)?;
        ir::validate_spec(spec, &output_schema)?;
        Ok(Self { plan, spec, output_schema, text_domain: TextDomain::from_plan(plan) })
    }

    fn verify(&self, law: &Law) -> Result<VerificationOutcome, SolverError> {
        for bound in 1..=self.spec.max_bound {
            if let Some(cx) = self.find_counterexample(law, bound)? {
                return Ok(VerificationOutcome::Violated(cx));
            }
        }
        Ok(VerificationOutcome::ProvenUpToBound { bound: self.spec.max_bound })
    }

    fn find_counterexample(
        &self,
        law: &Law,
        bound: usize,
    ) -> Result<Option<Counterexample>, SolverError> {
        z3::with_z3_config(&Config::new(), || {
            let solver = Solver::new();
            let (inputs, output) = self.assert_bounded(&solver, law, bound)?;
            match solver.check() {
                SatResult::Unsat => Ok(None),
                SatResult::Sat => {
                    let model = solver.get_model().ok_or(SolverError::ModelMissing)?;
                    extract_counterexample(&model, self, &inputs, &output).map(Some)
                }
                SatResult::Unknown => {
                    let reason =
                        solver.get_reason_unknown().unwrap_or_else(|| String::from("unspecified"));
                    Err(SolverError::SolverUnknown { reason })
                }
            }
        })
    }

    fn assert_bounded(
        &self,
        solver: &Solver,
        law: &Law,
        bound: usize,
    ) -> Result<(SymInputs, SymTable), SolverError> {
        let (inputs, schema_constraints) = alloc_input_tables(&self.spec.catalog, bound);
        let axiom_constraints = encode_axioms(&self.spec.axioms, &inputs)?;
        let output = encode_rel(self.plan, &inputs, &self.text_domain)?;
        let violation = encode_law_violation(law, &inputs, &output)?;
        for constraint in schema_constraints.iter().chain(&axiom_constraints) {
            solver.assert(constraint);
        }
        solver.assert(&violation);
        Ok((inputs, output))
    }
}

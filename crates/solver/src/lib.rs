//! Solver backend for the SQL verifier: encodes `ir` values as Z3 constraints, runs
//! bounded model checking, and extracts counterexamples.
//!
//! This crate never sees SQL text or TOML; it consumes only `ir` values.

mod encode;
mod error;
mod extract;
mod law;
pub(crate) mod logic;
pub(crate) mod sym;
pub(crate) mod text_domain;

use std::collections::BTreeMap;

use ir::{
    Counterexample, IrError, Law, LawResult, OutputSchema, RelationalExpression, TableName,
    VerificationOutcome, VerificationSpec,
};
use z3::{Config, SatResult, Solver};

use crate::encode::{EncodeOutcome, alloc_input_tables, encode_axioms, encode_rel};
use crate::extract::{ExtractionContext, extract_counterexample};
use crate::law::encode_law_violation;
use crate::sym::SymTable;
use crate::text_domain::TextDomain;

pub use error::SolverError;

struct ProblemContext<'a> {
    plan: &'a RelationalExpression,
    spec: &'a VerificationSpec,
    output_schema: &'a OutputSchema,
    text_domain: &'a TextDomain,
}

struct EncodedProblem {
    inputs: BTreeMap<TableName, SymTable>,
    output: SymTable,
}

enum BoundOutcome {
    Unsat,
    Violated(Counterexample),
    Unsupported(String),
}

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
    let output_schema = ir::validate_plan(&spec.catalog, plan)?;
    ir::validate_spec(spec, &output_schema)?;
    let text_domain = TextDomain::from_plan(plan);
    let ctx =
        ProblemContext { plan, spec, output_schema: &output_schema, text_domain: &text_domain };

    let mut results = Vec::with_capacity(spec.laws.len());
    for current_law in &spec.laws {
        let outcome = verify_single_law(&ctx, current_law)?;
        results.push(LawResult { law: current_law.clone(), outcome });
    }
    Ok(results)
}

/// Returns a deterministic SMT-LIB2 representation of the bounded verification constraints for
/// `(plan, spec, law, bound)`.
///
/// # Errors
/// Returns [`SolverError`] if `bound == 0`, `plan`, `spec`, or `law` fails IR validation, or
/// encoding fails or encounters an unsupported construct.
pub fn dump_smt2(
    plan: &RelationalExpression,
    spec: &VerificationSpec,
    law: &Law,
    bound: usize,
) -> Result<String, SolverError> {
    if bound == 0 {
        return Err(SolverError::Ir(IrError::InvalidBound { max_bound: 0 }));
    }
    let output_schema = ir::validate_plan(&spec.catalog, plan)?;
    ir::validate_spec(spec, &output_schema)?;
    validate_standalone_law(spec, law, bound, &output_schema)?;

    let text_domain = TextDomain::from_plan(plan);
    let ctx =
        ProblemContext { plan, spec, output_schema: &output_schema, text_domain: &text_domain };
    z3::with_z3_config(&Config::new(), || {
        let solver = Solver::new();
        match assert_bounded_problem(&solver, &ctx, law, bound)? {
            EncodeOutcome::Encoded(_) => Ok(solver.to_string()),
            EncodeOutcome::Unsupported(reason) => Err(SolverError::SolverUnknown { reason }),
        }
    })
}

fn validate_standalone_law(
    spec: &VerificationSpec,
    law: &Law,
    bound: usize,
    output_schema: &OutputSchema,
) -> Result<(), SolverError> {
    let single = VerificationSpec {
        catalog: spec.catalog.clone(),
        axioms: Vec::new(),
        laws: vec![law.clone()],
        max_bound: bound,
    };
    ir::validate_spec(&single, output_schema)?;
    Ok(())
}

fn verify_single_law(
    ctx: &ProblemContext<'_>,
    law: &Law,
) -> Result<VerificationOutcome, SolverError> {
    for bound in 1..=ctx.spec.max_bound {
        match check_law_at_bound(ctx, law, bound)? {
            BoundOutcome::Violated(cx) => return Ok(VerificationOutcome::Violated(cx)),
            BoundOutcome::Unsupported(reason) => {
                return Ok(VerificationOutcome::Unsupported(reason));
            }
            BoundOutcome::Unsat => {}
        }
    }
    Ok(VerificationOutcome::ProvenUpToBound { bound: ctx.spec.max_bound })
}

fn check_law_at_bound(
    ctx: &ProblemContext<'_>,
    law: &Law,
    bound: usize,
) -> Result<BoundOutcome, SolverError> {
    z3::with_z3_config(&Config::new(), || {
        let solver = Solver::new();
        let problem = match assert_bounded_problem(&solver, ctx, law, bound)? {
            EncodeOutcome::Encoded(encoded) => encoded,
            EncodeOutcome::Unsupported(reason) => return Ok(BoundOutcome::Unsupported(reason)),
        };
        match solver.check() {
            SatResult::Sat => {
                let model = solver.get_model().ok_or(SolverError::ModelMissing)?;
                let extract_ctx = ExtractionContext {
                    catalog: &ctx.spec.catalog,
                    inputs: &problem.inputs,
                    output: &problem.output,
                    output_schema: ctx.output_schema,
                    text_domain: ctx.text_domain,
                };
                let cx = extract_counterexample(&model, &extract_ctx)?;
                Ok(BoundOutcome::Violated(cx))
            }
            SatResult::Unsat => Ok(BoundOutcome::Unsat),
            SatResult::Unknown => {
                let reason =
                    solver.get_reason_unknown().unwrap_or_else(|| String::from("unspecified"));
                Err(SolverError::SolverUnknown { reason })
            }
        }
    })
}

fn assert_bounded_problem(
    solver: &Solver,
    ctx: &ProblemContext<'_>,
    law: &Law,
    bound: usize,
) -> Result<EncodeOutcome<EncodedProblem>, SolverError> {
    let (inputs, schema_constraints) = alloc_input_tables(&ctx.spec.catalog, bound);
    let axiom_constraints = encode_axioms(&ctx.spec.axioms, &inputs)?;
    let output = match encode_rel(ctx.plan, &inputs, ctx.text_domain)? {
        EncodeOutcome::Encoded(table) => table,
        EncodeOutcome::Unsupported(reason) => return Ok(EncodeOutcome::Unsupported(reason)),
    };
    let violation = match encode_law_violation(law, &output)? {
        Ok(formula) => formula,
        Err(reason) => return Ok(EncodeOutcome::Unsupported(reason)),
    };
    for constraint in schema_constraints {
        solver.assert(&constraint);
    }
    for constraint in axiom_constraints {
        solver.assert(&constraint);
    }
    solver.assert(&violation);
    Ok(EncodeOutcome::Encoded(EncodedProblem { inputs, output }))
}

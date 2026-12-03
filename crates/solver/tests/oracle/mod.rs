mod bag;
mod db;
mod error;
mod eval;

use std::collections::BTreeMap;

use sqlws_ir::{Catalog, Counterexample, Law, TableInstance, TableName, VerificationSpec};

pub use bag::assert_bag_eq;
pub use db::{DuckDbSession, execute_in_duckdb};
pub use error::OracleError;
pub use eval::{check_schema_and_axioms, evaluate_law};

/// # Errors
/// Returns [`OracleError`] if the counterexample fails schema, axiom, `DuckDB` execution,
/// output bag, or law-violation checks.
pub fn verify_counterexample(
    sql: &str,
    spec: &VerificationSpec,
    law: &Law,
    cx: &Counterexample,
) -> Result<(), OracleError> {
    check_schema_and_axioms(spec, &cx.inputs)?;
    let actual_output = execute_in_duckdb(sql, &spec.catalog, &cx.inputs)?;
    assert_bag_eq(&cx.output, &actual_output)?;
    let normalized_inputs = normalize_inputs(&spec.catalog, &cx.inputs);
    let law_holds = evaluate_law(&normalized_inputs, &actual_output, law)?;
    if law_holds {
        return Err(OracleError::LawNotViolated { law: law.clone() });
    }
    Ok(())
}

fn normalize_inputs(
    catalog: &Catalog,
    inputs: &BTreeMap<TableName, TableInstance>,
) -> BTreeMap<TableName, TableInstance> {
    let mut normalized = inputs.clone();
    for (table_name, schema) in &catalog.tables {
        normalized.entry(table_name.clone()).or_insert_with(|| TableInstance {
            columns: schema.columns.iter().map(|column| column.name.clone()).collect(),
            rows: Vec::new(),
        });
    }
    normalized
}

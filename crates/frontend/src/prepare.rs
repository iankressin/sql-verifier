use sqlws_ir::{
    OutputSchema, RelationalExpression, VerificationBound, VerificationSpec, validate_law,
};

use crate::directives::{SpannedLaw, parse_sql_directives};
use crate::error::FrontendError;
use crate::lower::{LoweredQuery, parse_and_lower_sql};
use crate::schema::SchemaSpec;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreparedQuery {
    pub plan: RelationalExpression,
    pub output_schema: OutputSchema,
    pub spec: VerificationSpec,
}

/// Parses query directives and SQL, resolves verification bounds, validates the plan and each
/// declared law against the pre-validated schema, and returns a ready-to-verify [`PreparedQuery`].
///
/// # Errors
/// Returns [`FrontendError`] if directives are invalid or declare no laws, SQL parsing or lowering
/// fails, or IR validation fails on the query plan or any declared law.
pub fn prepare_query(
    sql: &str,
    schema: &SchemaSpec,
    cli_bound_override: Option<VerificationBound>,
) -> Result<PreparedQuery, FrontendError> {
    let directives = parse_sql_directives(sql)?;
    if directives.laws.is_empty() {
        return Err(FrontendError::NoLawsDeclared);
    }
    let max_bound = cli_bound_override
        .or_else(|| directives.bound_override.map(|(bound, _)| bound))
        .unwrap_or_else(|| schema.default_max_bound());
    let LoweredQuery { plan, output_schema } =
        parse_and_lower_sql(sql, schema.catalog(), schema.session())?;
    for SpannedLaw { law, span } in &directives.laws {
        validate_law(schema.catalog(), &output_schema, law)
            .map_err(|source| FrontendError::Ir { source, span: Some(*span) })?;
    }
    let laws = directives.laws.into_iter().map(|spanned| spanned.law).collect();
    let spec = VerificationSpec {
        catalog: schema.catalog().clone(),
        axioms: schema.axioms().to_vec(),
        laws,
        max_bound,
    };
    Ok(PreparedQuery { plan, output_schema, spec })
}

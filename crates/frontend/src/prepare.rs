use sqlws_ir::{
    Law, OutputSchema, RelationalExpression, VerificationBound, VerificationSpec, validate_law,
};

use crate::directives::{ParsedLaw, SpannedLaw, parse_sql_directives};
use crate::error::FrontendError;
use crate::lower::{LoweredQuery, parse_and_lower_sql};
use crate::schema::SchemaSpec;
use crate::span::TextSpan;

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
    let mut laws = Vec::with_capacity(directives.laws.len());
    for SpannedLaw { law, span } in directives.laws {
        let resolved = resolve_law(law, schema, span)?;
        validate_law(schema.catalog(), &output_schema, &resolved)
            .map_err(|source| FrontendError::Ir { source, span: Some(span) })?;
        laws.push(resolved);
    }
    let spec = VerificationSpec {
        catalog: schema.catalog().clone(),
        axioms: schema.axioms().to_vec(),
        laws,
        max_bound,
    };
    Ok(PreparedQuery { plan, output_schema, spec })
}

fn resolve_law(law: ParsedLaw, schema: &SchemaSpec, span: TextSpan) -> Result<Law, FrontendError> {
    match law {
        ParsedLaw::Unique { columns, nulls_distinct } => {
            Ok(Law::Unique { columns, nulls_distinct })
        }
        ParsedLaw::NotNull { column } => Ok(Law::NotNull { column }),
        ParsedLaw::PreservesSum { input_table, input_column, output_column } => {
            let input_table = schema
                .session()
                .resolve_table(schema.catalog(), &input_table)
                .map_err(|source| FrontendError::Ir { source, span: Some(span) })?;
            Ok(Law::PreservesSum { input_table, input_column, output_column })
        }
    }
}

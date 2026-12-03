use std::collections::BTreeMap;

use serde::Deserialize;
use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, OutputSchema, SqlType, TableName, TableSchema,
    VerificationSpec, validate_spec,
};

use crate::error::{ErrorSource, FrontendError};
use crate::span::from_byte_range;

const DEFAULT_MAX_BOUND: usize = 3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SchemaSpec {
    pub catalog: Catalog,
    pub axioms: Vec<Axiom>,
    pub default_max_bound: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSchema {
    max_bound: Option<usize>,
    #[serde(default)]
    tables: Vec<RawTable>,
    #[serde(default)]
    axioms: Vec<RawAxiom>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    name: TableName,
    columns: Vec<RawColumn>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawColumn {
    name: ColumnName,
    #[serde(rename = "type", with = "RawSqlType")]
    ty: SqlType,
    #[serde(default = "default_nullable")]
    nullable: bool,
}

#[derive(Deserialize)]
#[serde(remote = "SqlType", rename_all = "snake_case")]
enum RawSqlType {
    Int,
    Bool,
    Text,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawAxiom {
    Unique {
        table: TableName,
        columns: Vec<ColumnName>,
        #[serde(default)]
        nulls_distinct: bool,
    },
    NotNull {
        table: TableName,
        column: ColumnName,
    },
    ForeignKey {
        child_table: TableName,
        child_column: ColumnName,
        parent_table: TableName,
        parent_column: ColumnName,
    },
}

// SQL column nullability defaults to true unless NOT NULL is declared.
fn default_nullable() -> bool {
    true
}

impl From<RawAxiom> for Axiom {
    fn from(raw: RawAxiom) -> Self {
        match raw {
            RawAxiom::Unique { table, columns, nulls_distinct } => {
                Self::Unique { table, columns, nulls_distinct }
            }
            RawAxiom::NotNull { table, column } => Self::NotNull { table, column },
            RawAxiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
                Self::ForeignKey { child_table, child_column, parent_table, parent_column }
            }
        }
    }
}

/// Parses and validates a TOML schema specification into a [`SchemaSpec`].
///
/// # Errors
/// Returns [`FrontendError`] if TOML parsing fails, `max_bound` is `0`, no tables are declared,
/// duplicate table names appear, or catalog and axiom IR validation fails.
pub fn parse_schema_toml(input: &str) -> Result<SchemaSpec, FrontendError> {
    let raw: RawSchema = toml::from_str(input).map_err(|err| FrontendError::TomlParse {
        message: err.message().to_owned(),
        span: err.span().map(from_byte_range),
    })?;
    let default_max_bound = raw.max_bound.unwrap_or(DEFAULT_MAX_BOUND);
    if default_max_bound == 0 {
        return Err(FrontendError::InvalidBound {
            max_bound: 0,
            source: ErrorSource::Schema,
            span: None,
        });
    }
    if raw.tables.is_empty() {
        return Err(FrontendError::EmptyCatalog);
    }
    let catalog = build_catalog(raw.tables)?;
    let axioms = raw.axioms.into_iter().map(Axiom::from).collect();
    let spec = VerificationSpec { catalog, axioms, laws: Vec::new(), max_bound: default_max_bound };
    validate_spec(&spec, &OutputSchema::default()).map_err(FrontendError::SchemaIr)?;
    Ok(SchemaSpec { catalog: spec.catalog, axioms: spec.axioms, default_max_bound })
}

fn build_catalog(raw_tables: Vec<RawTable>) -> Result<Catalog, FrontendError> {
    let mut tables = BTreeMap::new();
    for RawTable { name, columns } in raw_tables {
        if tables.contains_key(&name) {
            return Err(FrontendError::DuplicateTableName(name));
        }
        let columns = columns
            .into_iter()
            .map(|RawColumn { name, ty, nullable }| ColumnDef { name, ty, nullable })
            .collect();
        tables.insert(name.clone(), TableSchema { name, columns });
    }
    Ok(Catalog { tables })
}

#[cfg(test)]
mod tests {
    use super::parse_schema_toml;
    use crate::error::FrontendError;
    use crate::span::TextSpan;

    #[test]
    fn array_form_axiom_with_missing_fields_reports_the_struct_variant() {
        let toml = "axioms = [[\"unique\", \"t\"]]\n\
                    [[tables]]\n\
                    name = \"t\"\n\
                    columns = [{ name = \"id\", type = \"int\" }]";
        assert_eq!(
            parse_schema_toml(toml),
            Err(FrontendError::TomlParse {
                message: String::from(
                    "invalid length 1, expected struct variant RawAxiom::Unique with 3 elements"
                ),
                span: Some(TextSpan { offset: 9, len: 17 }),
            })
        );
    }
}

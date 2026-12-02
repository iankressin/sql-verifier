use std::collections::BTreeMap;

use ir::{
    Axiom, Catalog, ColumnDef, ColumnName, OutputSchema, SqlType, TableName, TableSchema,
    VerificationSpec, validate_spec,
};
use serde::Deserialize;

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
    name: String,
    columns: Vec<RawColumn>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawColumn {
    name: String,
    #[serde(rename = "type")]
    ty: RawSqlType,
    #[serde(default = "default_nullable")]
    nullable: bool,
}

#[derive(Copy, Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RawSqlType {
    Int,
    Bool,
    Text,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawAxiom {
    Unique {
        table: String,
        columns: Vec<String>,
        #[serde(default)]
        nulls_distinct: bool,
    },
    NotNull {
        table: String,
        column: String,
    },
    ForeignKey {
        child_table: String,
        child_column: String,
        parent_table: String,
        parent_column: String,
    },
}

// SQL column nullability defaults to true unless NOT NULL is declared.
fn default_nullable() -> bool {
    true
}

impl From<RawSqlType> for SqlType {
    fn from(raw: RawSqlType) -> Self {
        match raw {
            RawSqlType::Int => Self::Int,
            RawSqlType::Bool => Self::Bool,
            RawSqlType::Text => Self::Text,
        }
    }
}

impl From<RawAxiom> for Axiom {
    fn from(raw: RawAxiom) -> Self {
        match raw {
            RawAxiom::Unique { table, columns, nulls_distinct } => Self::Unique {
                table: TableName::new(table),
                columns: columns.into_iter().map(ColumnName::new).collect(),
                nulls_distinct,
            },
            RawAxiom::NotNull { table, column } => {
                Self::NotNull { table: TableName::new(table), column: ColumnName::new(column) }
            }
            RawAxiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
                Self::ForeignKey {
                    child_table: TableName::new(child_table),
                    child_column: ColumnName::new(child_column),
                    parent_table: TableName::new(parent_table),
                    parent_column: ColumnName::new(parent_column),
                }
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
    for raw_table in raw_tables {
        let name = TableName::new(raw_table.name);
        if tables.contains_key(&name) {
            return Err(FrontendError::DuplicateTableName(name));
        }
        let columns = raw_table
            .columns
            .into_iter()
            .map(|column| ColumnDef {
                name: ColumnName::new(column.name),
                ty: column.ty.into(),
                nullable: column.nullable,
            })
            .collect();
        let schema = TableSchema { name: name.clone(), columns };
        tables.insert(name, schema);
    }
    Ok(Catalog { tables })
}

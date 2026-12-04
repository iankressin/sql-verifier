use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, Visitor};
use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, SqlType, TableName, TableSchema, VerificationBound,
    validate_axiom, validate_catalog,
};

use crate::error::FrontendError;
use crate::span::from_byte_range;

const DEFAULT_MAX_BOUND: usize = 3;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SchemaSpec {
    catalog: Catalog,
    axioms: Vec<Axiom>,
    default_max_bound: VerificationBound,
}

impl SchemaSpec {
    #[must_use]
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    #[must_use]
    pub fn axioms(&self) -> &[Axiom] {
        &self.axioms
    }

    #[must_use]
    pub const fn default_max_bound(&self) -> VerificationBound {
        self.default_max_bound
    }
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
    Date,
    Timestamp,
    #[serde(rename = "timestamptz")]
    TimestampTz,
}

#[derive(Debug)]
struct RawAxiom(Axiom);

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawAxiomSpec {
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

impl From<RawAxiomSpec> for Axiom {
    fn from(spec: RawAxiomSpec) -> Self {
        match spec {
            RawAxiomSpec::Unique { table, columns, nulls_distinct } => {
                Self::Unique { table, columns, nulls_distinct }
            }
            RawAxiomSpec::NotNull { table, column } => Self::NotNull { table, column },
            RawAxiomSpec::ForeignKey { child_table, child_column, parent_table, parent_column } => {
                Self::ForeignKey { child_table, child_column, parent_table, parent_column }
            }
        }
    }
}

struct AxiomTableVisitor;

impl<'de> Visitor<'de> for AxiomTableVisitor {
    type Value = toml::Table;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an axiom table")
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut table = toml::Table::new();
        while let Some((key, value)) = map.next_entry()? {
            table.insert(key, value);
        }
        Ok(table)
    }
}

impl<'de> Deserialize<'de> for RawAxiom {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let table = deserializer.deserialize_map(AxiomTableVisitor)?;
        let spec: RawAxiomSpec = toml::Value::Table(table)
            .try_into()
            .map_err(|err: toml::de::Error| de::Error::custom(err.message()))?;
        Ok(Self(spec.into()))
    }
}

// SQL column nullability defaults to true unless NOT NULL is declared.
fn default_nullable() -> bool {
    true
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
    let raw_bound = raw.max_bound.unwrap_or(DEFAULT_MAX_BOUND);
    let default_max_bound = VerificationBound::new(raw_bound)
        .ok_or(FrontendError::InvalidBound { max_bound: raw_bound, span: None })?;
    if raw.tables.is_empty() {
        return Err(FrontendError::EmptyCatalog);
    }
    let catalog = build_catalog(raw.tables)?;
    let axioms: Vec<Axiom> = raw.axioms.into_iter().map(|RawAxiom(axiom)| axiom).collect();
    validate_catalog(&catalog).map_err(|source| FrontendError::Ir { source, span: None })?;
    for axiom in &axioms {
        validate_axiom(&catalog, axiom)
            .map_err(|source| FrontendError::Ir { source, span: None })?;
    }
    Ok(SchemaSpec { catalog, axioms, default_max_bound })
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
        tables.insert(name, TableSchema { columns });
    }
    Ok(Catalog { tables })
}

#[cfg(test)]
mod tests {
    use super::parse_schema_toml;
    use crate::error::FrontendError;
    use crate::span::TextSpan;

    #[test]
    fn array_form_axiom_reports_user_facing_table_error_without_rust_names() {
        let toml = "axioms = [[\"unique\", \"t\"]]\n\
                    [[tables]]\n\
                    name = \"t\"\n\
                    columns = [{ name = \"id\", type = \"int\" }]";
        let err = parse_schema_toml(toml).expect_err("array-form axiom should fail");
        let FrontendError::TomlParse { message, span } = err else {
            panic!("expected TomlParse, got {err:?}");
        };
        assert!(!message.contains("RawAxiom"), "leaked internal Rust type in `{message}`");
        assert!(
            message.contains("expected an axiom table"),
            "expected user-facing axiom table error, got `{message}`"
        );
        assert_eq!(span, Some(TextSpan { offset: 10, len: 15 }));
    }
}

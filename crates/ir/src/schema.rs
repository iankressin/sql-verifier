use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::IrError;
use crate::names::{ColumnName, ColumnRef, TableName};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum SqlType {
    Int,
    Bool,
    Text,
    Date,
    Timestamp,
    TimestampTz,
}

impl SqlType {
    #[must_use]
    pub const fn is_orderable(self) -> bool {
        match self {
            Self::Int | Self::Date | Self::Timestamp | Self::TimestampTz => true,
            Self::Bool | Self::Text => false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct ColumnDef {
    pub name: ColumnName,
    pub ty: SqlType,
    pub nullable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct TableSchema {
    pub columns: Vec<ColumnDef>,
}

impl TableSchema {
    #[must_use]
    pub fn column(&self, name: &ColumnName) -> Option<&ColumnDef> {
        self.columns.iter().find(|column| &column.name == name)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Catalog {
    pub tables: BTreeMap<TableName, TableSchema>,
}

impl Catalog {
    #[must_use]
    pub fn table(&self, name: &TableName) -> Option<&TableSchema> {
        self.tables.get(name)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct OutputColumn {
    pub qualifier: Option<TableName>,
    pub name: ColumnName,
    pub ty: SqlType,
    pub nullable: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct OutputSchema {
    pub columns: Vec<OutputColumn>,
}

impl OutputSchema {
    /// # Errors
    /// Returns [`IrError::UnknownColumn`] if no column matches `col_ref`, or
    /// [`IrError::AmbiguousColumn`] if multiple columns match.
    pub fn resolve(&self, col_ref: &ColumnRef) -> Result<&OutputColumn, IrError> {
        let mut matches =
            self.columns.iter().filter(|col| col_ref.matches(col.qualifier.as_ref(), &col.name));
        let Some(first) = matches.next() else {
            return Err(IrError::UnknownColumn(col_ref.clone()));
        };
        if matches.next().is_some() {
            return Err(IrError::AmbiguousColumn(col_ref.column.clone()));
        }
        Ok(first)
    }

    /// # Errors
    /// Returns [`IrError::UnknownColumn`] if no column matches `column`, or
    /// [`IrError::AmbiguousColumn`] if multiple columns share `column`.
    pub fn resolve_unqualified(&self, column: &ColumnName) -> Result<&OutputColumn, IrError> {
        let mut matches = self.columns.iter().filter(|col| &col.name == column);
        let Some(first) = matches.next() else {
            return Err(IrError::UnknownColumn(ColumnRef::unqualified(column.clone())));
        };
        if matches.next().is_some() {
            return Err(IrError::AmbiguousColumn(column.clone()));
        }
        Ok(first)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Axiom {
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{Catalog, ColumnDef, OutputColumn, OutputSchema, SqlType, TableSchema};
    use crate::error::IrError;
    use crate::names::{ColumnName, ColumnRef, TableName};

    #[test]
    fn table_schema_and_catalog_lookups_return_expected_entries() {
        let id = ColumnDef { name: ColumnName::new("id"), ty: SqlType::Int, nullable: false };
        let note = ColumnDef { name: ColumnName::new("note"), ty: SqlType::Text, nullable: true };
        let users = TableSchema { columns: vec![id.clone(), note.clone()] };

        assert_eq!(users.column(&ColumnName::new("id")), Some(&id));
        assert_eq!(users.column(&ColumnName::new("note")), Some(&note));
        assert_eq!(users.column(&ColumnName::new("missing")), None);

        let mut tables = BTreeMap::new();
        tables.insert(TableName::new("users"), users.clone());
        let catalog = Catalog { tables };

        assert_eq!(catalog.table(&TableName::new("users")), Some(&users));
        assert_eq!(catalog.table(&TableName::new("orders")), None);
        assert!(Catalog::default().tables.is_empty());
    }

    #[test]
    fn output_schema_resolve_handles_unique_qualified_unknown_and_ambiguous() {
        let order_id = OutputColumn {
            qualifier: Some(TableName::new("orders")),
            name: ColumnName::new("id"),
            ty: SqlType::Int,
            nullable: false,
        };
        let customer_id = OutputColumn {
            qualifier: Some(TableName::new("customers")),
            name: ColumnName::new("id"),
            ty: SqlType::Int,
            nullable: true,
        };
        let total = OutputColumn {
            qualifier: None,
            name: ColumnName::new("total"),
            ty: SqlType::Int,
            nullable: true,
        };
        let schema =
            OutputSchema { columns: vec![order_id.clone(), customer_id.clone(), total.clone()] };

        assert_eq!(
            schema.resolve(&ColumnRef::qualified(TableName::new("orders"), ColumnName::new("id"))),
            Ok(&order_id)
        );
        assert_eq!(
            schema
                .resolve(&ColumnRef::qualified(TableName::new("customers"), ColumnName::new("id"))),
            Ok(&customer_id)
        );
        assert_eq!(schema.resolve(&ColumnRef::unqualified(ColumnName::new("total"))), Ok(&total));
        assert_eq!(
            schema.resolve(&ColumnRef::unqualified(ColumnName::new("id"))),
            Err(IrError::AmbiguousColumn(ColumnName::new("id")))
        );
        let missing = ColumnRef::qualified(TableName::new("orders"), ColumnName::new("missing"));
        assert_eq!(schema.resolve(&missing), Err(IrError::UnknownColumn(missing)));

        assert_eq!(schema.resolve_unqualified(&ColumnName::new("total")), Ok(&total));
        assert_eq!(
            schema.resolve_unqualified(&ColumnName::new("id")),
            Err(IrError::AmbiguousColumn(ColumnName::new("id")))
        );
        assert_eq!(
            schema.resolve_unqualified(&ColumnName::new("missing")),
            Err(IrError::UnknownColumn(ColumnRef::unqualified(ColumnName::new("missing"))))
        );
    }
}

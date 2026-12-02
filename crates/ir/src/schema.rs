use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::names::{ColumnName, TableName};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum SqlType {
    Int,
    Bool,
    Text,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct ColumnDef {
    pub name: ColumnName,
    pub ty: SqlType,
    pub nullable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct TableSchema {
    pub name: TableName,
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

    use super::{Catalog, ColumnDef, SqlType, TableSchema};
    use crate::names::{ColumnName, TableName};

    #[test]
    fn table_schema_and_catalog_lookups_return_expected_entries() {
        let id = ColumnDef { name: ColumnName::new("id"), ty: SqlType::Int, nullable: false };
        let note = ColumnDef { name: ColumnName::new("note"), ty: SqlType::Text, nullable: true };
        let columns = vec![id.clone(), note.clone()];
        let users = TableSchema { name: TableName::new("users"), columns };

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
}

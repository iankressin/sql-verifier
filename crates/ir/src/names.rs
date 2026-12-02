use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct TableName(String);

impl TableName {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for TableName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for TableName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct ColumnName(String);

impl ColumnName {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for ColumnName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ColumnName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct ColumnRef {
    pub table: Option<TableName>,
    pub column: ColumnName,
}

impl ColumnRef {
    #[must_use]
    pub fn unqualified(column: ColumnName) -> Self {
        Self { table: None, column }
    }

    #[must_use]
    pub fn qualified(table: TableName, column: ColumnName) -> Self {
        Self { table: Some(table), column }
    }
}

#[cfg(test)]
mod tests {
    use super::{ColumnName, ColumnRef, TableName};

    #[test]
    fn table_and_column_names_expose_inner_text() {
        let table = TableName::new("orders");
        assert_eq!(table.as_str(), "orders");
        assert_eq!(table.as_ref(), "orders");
        assert_eq!(table.to_string(), "orders");

        let column = ColumnName::new("customer_id");
        assert_eq!(column.as_str(), "customer_id");
        assert_eq!(column.as_ref(), "customer_id");
        assert_eq!(column.to_string(), "customer_id");
    }

    #[test]
    fn column_ref_constructors_set_qualifier() {
        let unqualified = ColumnRef::unqualified(ColumnName::new("amount"));
        assert_eq!(unqualified.table, None);
        assert_eq!(unqualified.column, ColumnName::new("amount"));

        let qualified = ColumnRef::qualified(TableName::new("orders"), ColumnName::new("amount"));
        assert_eq!(qualified.table, Some(TableName::new("orders")));
        assert_eq!(qualified.column, ColumnName::new("amount"));
    }
}

use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! string_name {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn new(name: impl Into<String>) -> Self {
                Self(name.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_name!(TableName);
string_name!(ColumnName);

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

    #[must_use]
    pub fn matches(&self, qualifier: Option<&TableName>, name: &ColumnName) -> bool {
        &self.column == name && self.table.as_ref().is_none_or(|table| qualifier == Some(table))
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

    #[test]
    fn column_ref_matches_respects_qualifier_and_name() {
        let orders = TableName::new("orders");
        let customers = TableName::new("customers");
        let id = ColumnName::new("id");
        let amount = ColumnName::new("amount");

        let unqualified = ColumnRef::unqualified(id.clone());
        assert!(unqualified.matches(None, &id));
        assert!(unqualified.matches(Some(&orders), &id));
        assert!(!unqualified.matches(None, &amount));
        assert!(!unqualified.matches(Some(&orders), &amount));

        let qualified = ColumnRef::qualified(orders.clone(), id.clone());
        assert!(qualified.matches(Some(&orders), &id));
        assert!(!qualified.matches(Some(&customers), &id));
        assert!(!qualified.matches(None, &id));
        assert!(!qualified.matches(Some(&orders), &amount));
    }
}

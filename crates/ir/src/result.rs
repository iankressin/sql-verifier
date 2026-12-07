use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::law::{Law, VerificationBound};
use crate::names::{ColumnName, TableName};
use crate::schema::SqlType;
use crate::temporal::{Date, Timestamp};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum CellValue {
    Null,
    Int(i128),
    Bool(bool),
    Text(String),
    Date(Date),
    Timestamp(Timestamp),
    TimestampTz(#[serde(with = "crate::temporal::utc_text")] Timestamp),
}

impl CellValue {
    #[must_use]
    pub const fn is_null(&self) -> bool {
        match self {
            Self::Null => true,
            Self::Int(_)
            | Self::Bool(_)
            | Self::Text(_)
            | Self::Date(_)
            | Self::Timestamp(_)
            | Self::TimestampTz(_) => false,
        }
    }

    #[must_use]
    pub const fn sql_type(&self) -> Option<SqlType> {
        match self {
            Self::Null => None,
            Self::Int(_) => Some(SqlType::Int),
            Self::Bool(_) => Some(SqlType::Bool),
            Self::Text(_) => Some(SqlType::Text),
            Self::Date(_) => Some(SqlType::Date),
            Self::Timestamp(_) => Some(SqlType::Timestamp),
            Self::TimestampTz(_) => Some(SqlType::TimestampTz),
        }
    }

    #[must_use]
    pub fn matches_type(&self, expected: SqlType) -> bool {
        self.sql_type().is_none_or(|actual| actual == expected)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Row {
    pub cells: Vec<CellValue>,
}

// SQL tables use bag (multiset) semantics: identical rows are distinct unless DISTINCT is present.
#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct TableInstance {
    pub columns: Vec<ColumnName>,
    pub rows: Vec<Row>,
}

impl TableInstance {
    #[must_use]
    pub fn column_index(&self, name: &ColumnName) -> Option<usize> {
        self.columns.iter().position(|column| column == name)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Counterexample {
    pub inputs: BTreeMap<TableName, TableInstance>,
    pub output: TableInstance,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum VerificationOutcome {
    ProvenUpToBound { bound: VerificationBound },
    Violated(Counterexample),
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct LawResult {
    pub law: Law,
    pub outcome: VerificationOutcome,
}

#[cfg(test)]
mod tests {
    use super::{CellValue, Row, TableInstance};
    use crate::names::ColumnName;
    use crate::schema::SqlType;
    use crate::temporal::{Date, Timestamp};

    const ALL_TYPES: [SqlType; 6] = [
        SqlType::Int,
        SqlType::Bool,
        SqlType::Text,
        SqlType::Date,
        SqlType::Timestamp,
        SqlType::TimestampTz,
    ];

    #[test]
    fn cell_value_is_null_and_sql_type_cover_all_variants() {
        assert!(CellValue::Null.is_null());
        assert!(!CellValue::Int(42).is_null());
        assert!(!CellValue::Bool(true).is_null());
        assert!(!CellValue::Text(String::from("ok")).is_null());
        assert!(!CellValue::Date(Date::INFINITY).is_null());
        assert!(!CellValue::Timestamp(Timestamp::NEG_INFINITY).is_null());
        assert!(!CellValue::TimestampTz(Timestamp::INFINITY).is_null());

        assert_eq!(CellValue::Null.sql_type(), None);
        assert_eq!(CellValue::Int(42).sql_type(), Some(SqlType::Int));
        assert_eq!(CellValue::Bool(true).sql_type(), Some(SqlType::Bool));
        assert_eq!(CellValue::Text(String::from("ok")).sql_type(), Some(SqlType::Text));
        assert_eq!(CellValue::Date(Date::INFINITY).sql_type(), Some(SqlType::Date));
        assert_eq!(CellValue::Timestamp(Timestamp::MIN).sql_type(), Some(SqlType::Timestamp));
        assert_eq!(CellValue::TimestampTz(Timestamp::MAX).sql_type(), Some(SqlType::TimestampTz));
    }

    #[test]
    fn cell_value_matches_type_accepts_null_and_matching_values() {
        for expected in ALL_TYPES {
            assert!(CellValue::Null.matches_type(expected));
        }

        let cases = [
            (CellValue::Int(42), SqlType::Int),
            (CellValue::Bool(true), SqlType::Bool),
            (CellValue::Text(String::from("ok")), SqlType::Text),
            (CellValue::Date(Date::MIN), SqlType::Date),
            (CellValue::Timestamp(Timestamp::MIN), SqlType::Timestamp),
            (CellValue::TimestampTz(Timestamp::MIN), SqlType::TimestampTz),
        ];
        for (value, own_type) in cases {
            for candidate in ALL_TYPES {
                assert_eq!(value.matches_type(candidate), candidate == own_type);
            }
        }
    }

    #[test]
    fn table_instance_column_index_resolves_positional_columns() {
        let table = TableInstance {
            columns: vec![ColumnName::new("id"), ColumnName::new("amount")],
            rows: vec![Row { cells: vec![CellValue::Int(1), CellValue::Null] }],
        };

        assert_eq!(table.column_index(&ColumnName::new("id")), Some(0));
        assert_eq!(table.column_index(&ColumnName::new("amount")), Some(1));
        assert_eq!(table.column_index(&ColumnName::new("missing")), None);
        assert_eq!(table.rows[0].cells[1], CellValue::Null);
    }
}

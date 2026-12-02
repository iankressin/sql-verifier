use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::law::Law;
use crate::names::{ColumnName, TableName};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum CellValue {
    Null,
    Int(i128),
    Bool(bool),
    Text(String),
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Row {
    pub cells: BTreeMap<ColumnName, CellValue>,
}

// SQL tables use bag (multiset) semantics: identical rows are distinct unless DISTINCT is present.
#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct TableInstance {
    pub columns: Vec<ColumnName>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Counterexample {
    pub inputs: BTreeMap<TableName, TableInstance>,
    pub output: TableInstance,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum VerificationOutcome {
    ProvenUpToBound { bound: usize },
    Violated(Counterexample),
    Unsupported(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct LawResult {
    pub law: Law,
    pub outcome: VerificationOutcome,
}

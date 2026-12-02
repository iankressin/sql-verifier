use serde::{Deserialize, Serialize};

use crate::names::{ColumnName, TableName};
use crate::schema::{Axiom, Catalog};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Law {
    Unique {
        columns: Vec<ColumnName>,
        #[serde(default)]
        nulls_distinct: bool,
    },
    NotNull {
        column: ColumnName,
    },
    PreservesSum {
        input_table: TableName,
        input_column: ColumnName,
        output_column: ColumnName,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct VerificationSpec {
    pub catalog: Catalog,
    pub axioms: Vec<Axiom>,
    pub laws: Vec<Law>,
    pub max_bound: usize,
}

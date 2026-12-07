use serde::{Deserialize, Serialize};

use crate::expression::{AggregateExpression, ScalarExpression};
use crate::names::{ColumnName, ColumnRef, RelationName, TableName};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum JoinKind {
    Inner,
    Left,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct ProjectionItem {
    pub expr: ScalarExpression,
    pub alias: ColumnName,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum RelationalExpression {
    Scan {
        table: TableName,
        alias: Option<RelationName>,
    },
    Filter {
        input: Box<RelationalExpression>,
        predicate: ScalarExpression,
    },
    Project {
        input: Box<RelationalExpression>,
        items: Vec<ProjectionItem>,
    },
    Join {
        kind: JoinKind,
        left: Box<RelationalExpression>,
        right: Box<RelationalExpression>,
        on: ScalarExpression,
    },
    Aggregate {
        input: Box<RelationalExpression>,
        group_by: Vec<ColumnRef>,
        aggregates: Vec<AggregateExpression>,
    },
    Distinct {
        input: Box<RelationalExpression>,
    },
    Rename {
        input: Box<RelationalExpression>,
        alias: RelationName,
    },
}

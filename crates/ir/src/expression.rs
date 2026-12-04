use serde::{Deserialize, Serialize};

use crate::names::{ColumnName, ColumnRef};
use crate::temporal::{Date, Timestamp};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Literal {
    Null,
    Int(i64),
    Bool(bool),
    Text(String),
    Date(Date),
    Timestamp(Timestamp),
    TimestampTz(#[serde(with = "crate::temporal::utc_text")] Timestamp),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum UnaryOp {
    Not,
    Neg,
    IsNull,
    IsNotNull,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum BinaryOp {
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    And,
    Or,
    Add,
    Sub,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum ScalarExpression {
    Column(ColumnRef),
    Literal(Literal),
    Unary { op: UnaryOp, expr: Box<ScalarExpression> },
    Binary { op: BinaryOp, left: Box<ScalarExpression>, right: Box<ScalarExpression> },
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub enum AggOp {
    CountStar,
    CountColumn(ColumnRef),
    Sum(ColumnRef),
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct AggregateExpression {
    pub op: AggOp,
    pub alias: ColumnName,
}

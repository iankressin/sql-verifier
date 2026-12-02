use crate::names::{ColumnName, ColumnRef, TableName};
use crate::schema::SqlType;

#[derive(Debug, Clone, Eq, PartialEq, thiserror::Error)]
pub enum IrError {
    #[error("unknown table `{0}`")]
    UnknownTable(TableName),

    #[error("duplicate table scope `{0}`")]
    DuplicateTableScope(TableName),

    #[error("unknown column `{0}`")]
    UnknownColumn(ColumnRef),

    #[error("ambiguous column `{0}`")]
    AmbiguousColumn(ColumnName),

    #[error("duplicate column name `{0}`")]
    DuplicateColumnName(ColumnName),

    #[error("projection must contain at least one item")]
    EmptyProjection,

    #[error("uniqueness constraint must list at least one column")]
    EmptyUniqueColumns,

    #[error("aggregate must specify at least one group-by column or aggregate expression")]
    EmptyAggregate,

    #[error("invalid verification bound {max_bound}: bound must be at least 1")]
    InvalidBound { max_bound: usize },

    #[error("type mismatch in {context}: expected {expected}, found {actual}")]
    TypeMismatch { expected: SqlType, actual: SqlType, context: String },

    #[error("predicate must have type BOOL, found {actual}")]
    PredicateNotBool { actual: SqlType },

    #[error("foreign key type mismatch: child is {child}, parent is {parent}")]
    ForeignKeyTypeMismatch { child: SqlType, parent: SqlType },
}

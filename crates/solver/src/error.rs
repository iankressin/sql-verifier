use sqlws_ir::{ColumnName, ColumnRef, IrError, TableName};

pub(crate) type Result<T, E = SolverError> = std::result::Result<T, E>;

#[derive(Debug, Clone, Eq, PartialEq, thiserror::Error)]
pub enum SolverError {
    #[error("{0}")]
    Ir(#[from] IrError),

    #[error("unknown table `{0}`")]
    UnknownTable(TableName),

    #[error("unknown column `{0}`")]
    UnknownColumn(ColumnRef),

    #[error("ambiguous column `{0}`")]
    AmbiguousColumn(ColumnName),

    #[error("type mismatch: expected {expected}, found {actual}")]
    TypeMismatch { expected: String, actual: String },

    #[error("solver reported SAT without a model")]
    ModelMissing,

    #[error("failed to evaluate model symbol `{symbol}`")]
    ModelEvaluationFailed { symbol: String },

    #[error("failed to parse integer value `{raw}` from model")]
    IntegerParseFailed { raw: String },

    #[error("solver returned unknown: {reason}")]
    SolverUnknown { reason: String },
}

impl SolverError {
    pub(crate) fn type_mismatch(expected: &str, actual: &str) -> Self {
        Self::TypeMismatch { expected: expected.to_owned(), actual: actual.to_owned() }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use sqlws_ir::{ColumnName, ColumnRef, IrError, TableName};

    use super::SolverError;

    #[test]
    fn ir_error_converts_and_chains_source() {
        let ir_error = IrError::UnknownTable(TableName::new("orders"));
        let solver_error: SolverError = ir_error.clone().into();
        assert_eq!(solver_error, SolverError::Ir(ir_error));
        assert_eq!(solver_error.to_string(), "unknown table `orders`");
        assert!(solver_error.source().is_some());
    }

    #[test]
    fn variants_format_readable_messages() {
        let unknown_table = SolverError::UnknownTable(TableName::new("users"));
        assert_eq!(unknown_table.to_string(), "unknown table `users`");

        let col = ColumnRef::qualified(TableName::new("users"), ColumnName::new("id"));
        let unknown_column = SolverError::UnknownColumn(col);
        assert_eq!(unknown_column.to_string(), "unknown column `users.id`");

        let ambiguous = SolverError::AmbiguousColumn(ColumnName::new("id"));
        assert_eq!(ambiguous.to_string(), "ambiguous column `id`");

        let mismatch = SolverError::TypeMismatch {
            expected: String::from("INT"),
            actual: String::from("TEXT"),
        };
        assert_eq!(mismatch.to_string(), "type mismatch: expected INT, found TEXT");

        assert_eq!(SolverError::ModelMissing.to_string(), "solver reported SAT without a model");

        let eval_failed = SolverError::ModelEvaluationFailed { symbol: String::from("r0_c0") };
        assert_eq!(eval_failed.to_string(), "failed to evaluate model symbol `r0_c0`");

        let parse_failed = SolverError::IntegerParseFailed { raw: String::from("abc") };
        assert_eq!(parse_failed.to_string(), "failed to parse integer value `abc` from model");

        let unknown = SolverError::SolverUnknown { reason: String::from("timeout") };
        assert_eq!(unknown.to_string(), "solver returned unknown: timeout");
    }
}

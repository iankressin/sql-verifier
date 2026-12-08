use sqlws_ir::{
    Axiom, CellValue, ColumnName, Law, NumericTypmod, SqlType, TableInstance, TableName,
};

#[derive(Debug, Clone, Eq, PartialEq, thiserror::Error)]
pub(crate) enum OracleError {
    #[error("duckdb error: {0}")]
    DuckDb(String),

    #[error("unknown input table `{0}`")]
    UnknownInputTable(TableName),

    #[error("column mismatch in table `{table}`: expected {expected:?}, actual {actual:?}")]
    ColumnMismatch { table: TableName, expected: Vec<ColumnName>, actual: Vec<ColumnName> },

    #[error("row shape mismatch in table `{table}` at row {row_index}")]
    RowShapeMismatch { table: TableName, row_index: usize },

    #[error("cell type mismatch in `{table}.{column}`: expected {expected}, actual {actual:?}")]
    CellTypeMismatch { table: TableName, column: ColumnName, expected: SqlType, actual: CellValue },

    #[error("`{table}.{column}` value {value:?} lies outside {typmod} at row {row_index}")]
    NumericTypmodViolated {
        table: TableName,
        column: ColumnName,
        typmod: NumericTypmod,
        row_index: usize,
        value: CellValue,
    },

    #[error("schema NOT NULL violated in `{table}.{column}` at row {row_index}")]
    SchemaNotNullViolated { table: TableName, column: ColumnName, row_index: usize },

    #[error("axiom violated ({axiom:?}): {detail}")]
    AxiomViolated { axiom: Box<Axiom>, detail: String },

    #[error("output columns mismatch: expected {expected:?}, actual {actual:?}")]
    OutputColumnsMismatch { expected: Vec<ColumnName>, actual: Vec<ColumnName> },

    #[error("output bag mismatch: expected {expected:?}, actual {actual:?}")]
    OutputBagMismatch { expected: TableInstance, actual: TableInstance },

    #[error("law was not violated by counterexample: {law:?}")]
    LawNotViolated { law: Law },

    #[error("missing law column `{column}`")]
    MissingLawColumn { column: ColumnName },

    #[error("missing input table `{table}` for law")]
    MissingInputTableForLaw { table: TableName },

    #[error("non-integer value {value:?} in SUM column `{column}`")]
    NonIntegerValueInSum { column: ColumnName, value: CellValue },

    #[error("non-finite value {value:?} in SUM column `{column}`")]
    NonFiniteNumericInSum { column: ColumnName, value: CellValue },

    #[error("integer overflow while evaluating law")]
    IntegerOverflow,

    #[error("unsupported DuckDB value: {0}")]
    UnsupportedDuckDbValue(String),

    #[error("{0} has no exact DuckDB DECIMAL column type")]
    UnsupportedNumericTypmod(NumericTypmod),

    #[error("{value:?} has no DuckDB representation")]
    UnrepresentableInDuckDb { value: CellValue },

    #[error("DuckDB {ty} value {raw} lies outside the PostgreSQL value domain")]
    OutsidePostgresDomain { ty: SqlType, raw: i64 },
}

impl From<duckdb::Error> for OracleError {
    fn from(err: duckdb::Error) -> Self {
        Self::DuckDb(err.to_string())
    }
}

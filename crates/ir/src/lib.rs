//! Pure domain model for the SQL verifier: schemas, axioms, relational IR, laws, and
//! counterexamples.
//!
//! This crate has no knowledge of SQL text, TOML, Z3, or terminal rendering.

pub mod display;
pub mod error;
pub mod expression;
pub mod law;
pub mod names;
pub mod numeric;
pub mod relational;
pub mod result;
pub mod schema;
pub mod temporal;
pub mod validate;

pub use error::{IrError, TypeContext};
pub use expression::{AggOp, AggregateExpression, BinaryOp, Literal, ScalarExpression, UnaryOp};
pub use law::{Law, VerificationBound, VerificationSpec};
pub use names::{ColumnName, ColumnRef, RelationName, SchemaName, TableName, TableQualifier};
pub use numeric::{
    Decimal, Numeric, NumericFieldOverflow, NumericParseError, NumericTypmod, NumericTypmodError,
};
pub use relational::{JoinKind, ProjectionItem, RelationalExpression};
pub use result::{CellValue, Counterexample, LawResult, Row, TableInstance, VerificationOutcome};
pub use schema::{Axiom, Catalog, ColumnDef, OutputColumn, OutputSchema, SqlType, TableSchema};
pub use temporal::{CivilDate, CivilTime, Date, Timestamp, TimestampTzDisplay};
pub use validate::{validate_axiom, validate_catalog, validate_law, validate_plan, validate_spec};

//! Frontend for the SQL verifier: parses SQL queries and TOML law/schema files and lowers
//! them into `ir` values.
//!
//! This crate never talks to the solver.

pub mod directives;
pub mod error;
pub mod lower;
pub mod schema;
pub mod span;

pub use directives::{QueryDirectives, SpannedLaw, parse_sql_directives};
pub use error::{ErrorSource, FrontendError};
pub use lower::{LoweredQuery, PreparedQuery, parse_and_lower_sql, prepare_query};
pub use schema::{SchemaSpec, parse_schema_toml};
pub use span::TextSpan;

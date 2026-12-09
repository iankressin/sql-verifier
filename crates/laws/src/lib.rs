//! Law definitions for the SQL verifier: violation queries and a plain check over rows.

mod host;
mod relation;
pub mod shared;
#[cfg(test)]
mod testing;

pub use host::{Host, HostError, TableRef};
pub use relation::Relation;

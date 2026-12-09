use crate::error::IrError;
use crate::law::VerificationSpec;
use crate::schema::Catalog;

use super::{validate_claim, validate_table_columns};

/// # Errors
/// Returns [`IrError`] if any catalog table defines duplicate column names.
pub fn validate_catalog(catalog: &Catalog) -> Result<(), IrError> {
    catalog.tables.values().try_for_each(validate_table_columns)
}

/// # Errors
/// Returns [`IrError`] if any catalog table is invalid, or if any axiom claim and then any law
/// claim fails [`validate_claim`]. The first error wins.
pub fn validate_spec(spec: &VerificationSpec) -> Result<(), IrError> {
    validate_catalog(&spec.catalog)?;
    spec.axioms.iter().chain(&spec.laws).try_for_each(|claim| validate_claim(&spec.catalog, claim))
}

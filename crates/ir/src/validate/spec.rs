use std::collections::BTreeSet;

use crate::error::{IrError, TypeContext};
use crate::law::{Law, VerificationSpec};
use crate::names::{ColumnName, ColumnRef, TableName};
use crate::schema::{Axiom, Catalog, ColumnDef, OutputSchema, SqlType};

use super::{claim_unique_name, lookup_table, require_type, validate_table_columns};

/// # Errors
/// Returns [`IrError`] if any catalog table defines duplicate column names.
pub fn validate_catalog(catalog: &Catalog) -> Result<(), IrError> {
    catalog.tables.values().try_for_each(validate_table_columns)
}

/// # Errors
/// Returns [`IrError`] if the axiom references unknown tables/columns, duplicates columns, lists
/// no unique columns, or pairs mismatched foreign-key types.
pub fn validate_axiom(catalog: &Catalog, axiom: &Axiom) -> Result<(), IrError> {
    match axiom {
        Axiom::Unique { table, columns, nulls_distinct: _ } => {
            lookup_table(catalog, table)?;
            validate_unique_columns(columns, |column| lookup_column(catalog, table, column))
        }
        Axiom::NotNull { table, column } => lookup_column(catalog, table, column).map(|_| ()),
        Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
            let child = lookup_column(catalog, child_table, child_column)?.ty;
            let parent = lookup_column(catalog, parent_table, parent_column)?.ty;
            if child != parent {
                return Err(IrError::ForeignKeyTypeMismatch { child, parent });
            }
            Ok(())
        }
    }
}

/// # Errors
/// Returns [`IrError`] if the law references unknown/ambiguous columns, lists empty or duplicate
/// unique columns, or applies `PreservesSum` to non-`INT` columns.
pub fn validate_law(catalog: &Catalog, output: &OutputSchema, law: &Law) -> Result<(), IrError> {
    match law {
        Law::Unique { columns, nulls_distinct: _ } => {
            validate_unique_columns(columns, |column| output.resolve_unqualified(column))
        }
        Law::NotNull { column } => output.resolve_unqualified(column).map(|_| ()),
        Law::PreservesSum { input_table, input_column, output_column } => {
            let input_ty = lookup_column(catalog, input_table, input_column)?.ty;
            require_type(input_ty, SqlType::Int, TypeContext::PreservesSumInputColumn)?;
            let output_ty = output.resolve_unqualified(output_column)?.ty;
            require_type(output_ty, SqlType::Int, TypeContext::PreservesSumOutputColumn)
        }
    }
}

/// # Errors
/// Returns [`IrError`] if any catalog table, axiom, or law is invalid.
pub fn validate_spec(spec: &VerificationSpec, output: &OutputSchema) -> Result<(), IrError> {
    validate_catalog(&spec.catalog)?;
    spec.axioms.iter().try_for_each(|axiom| validate_axiom(&spec.catalog, axiom))?;
    spec.laws.iter().try_for_each(|law| validate_law(&spec.catalog, output, law))
}

fn lookup_column<'a>(
    catalog: &'a Catalog,
    table: &TableName,
    column: &ColumnName,
) -> Result<&'a ColumnDef, IrError> {
    lookup_table(catalog, table)?.column(column).ok_or_else(|| {
        IrError::UnknownColumn(ColumnRef::qualified(table.qualifier(), column.clone()))
    })
}

fn validate_unique_columns<T>(
    columns: &[ColumnName],
    lookup: impl Fn(&ColumnName) -> Result<T, IrError>,
) -> Result<(), IrError> {
    if columns.is_empty() {
        return Err(IrError::EmptyUniqueColumns);
    }
    let mut seen = BTreeSet::new();
    columns.iter().try_for_each(|column| claim_unique_name(&mut seen, column))?;
    columns.iter().try_for_each(|column| lookup(column).map(|_| ()))
}

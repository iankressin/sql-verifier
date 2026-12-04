use std::collections::{BTreeMap, BTreeSet};

use sqlws_ir::{
    Axiom, Catalog, CellValue, ColumnDef, ColumnName, Law, Row, TableInstance, TableName,
    TableSchema, VerificationSpec,
};

use super::error::OracleError;

struct AxiomContext<'a> {
    catalog: &'a Catalog,
    inputs: &'a BTreeMap<TableName, TableInstance>,
}

impl AxiomContext<'_> {
    fn rows(&self, table: &TableName) -> &[Row] {
        self.inputs.get(table).map_or(&[], |instance| instance.rows.as_slice())
    }
}

struct UniqueTarget<'a> {
    table: &'a TableName,
    columns: &'a [ColumnName],
    nulls_distinct: bool,
}

struct ForeignKeyTarget<'a> {
    child_table: &'a TableName,
    child_column: &'a ColumnName,
    parent_table: &'a TableName,
    parent_column: &'a ColumnName,
}

enum UniqueOutcome {
    Unique,
    Duplicate { row_index: usize },
    MissingCell { row_index: usize, column: ColumnName },
}

/// # Errors
/// Returns [`OracleError`] if any input table violates the schema in `spec.catalog` or any axiom
/// in `spec.axioms`.
pub fn check_schema_and_axioms(
    spec: &VerificationSpec,
    inputs: &BTreeMap<TableName, TableInstance>,
) -> Result<(), OracleError> {
    for (table_name, instance) in inputs {
        let Some(schema) = spec.catalog.table(table_name) else {
            return Err(OracleError::UnknownInputTable(table_name.clone()));
        };
        check_table_schema(table_name, schema, instance)?;
    }
    let ctx = AxiomContext { catalog: &spec.catalog, inputs };
    for axiom in &spec.axioms {
        check_axiom(&ctx, axiom)?;
    }
    Ok(())
}

/// # Errors
/// Returns [`OracleError`] if a referenced law column or input table is missing, a summed cell is
/// non-integer, or `i128` addition overflows.
pub fn evaluate_law(
    inputs: &BTreeMap<TableName, TableInstance>,
    output: &TableInstance,
    law: &Law,
) -> Result<bool, OracleError> {
    match law {
        Law::NotNull { column } => evaluate_not_null_law(output, column),
        Law::Unique { columns, nulls_distinct } => {
            evaluate_unique_law(output, columns, *nulls_distinct)
        }
        Law::PreservesSum { input_table, input_column, output_column } => {
            evaluate_preserves_sum_law(inputs, output, input_table, input_column, output_column)
        }
    }
}

fn check_table_schema(
    table: &TableName,
    schema: &TableSchema,
    instance: &TableInstance,
) -> Result<(), OracleError> {
    let expected_columns: Vec<ColumnName> =
        schema.columns.iter().map(|col| col.name.clone()).collect();
    if instance.columns != expected_columns {
        return Err(OracleError::ColumnMismatch {
            table: table.clone(),
            expected: expected_columns,
            actual: instance.columns.clone(),
        });
    }
    for (row_index, row) in instance.rows.iter().enumerate() {
        if row.cells.len() != schema.columns.len() {
            return Err(OracleError::RowShapeMismatch { table: table.clone(), row_index });
        }
        check_row_cells(table, &schema.columns, row_index, row)?;
    }
    Ok(())
}

fn check_row_cells(
    table: &TableName,
    columns: &[ColumnDef],
    row_index: usize,
    row: &Row,
) -> Result<(), OracleError> {
    for (col_def, cell) in columns.iter().zip(&row.cells) {
        check_cell_schema(table, col_def, row_index, cell)?;
    }
    Ok(())
}

fn check_cell_schema(
    table: &TableName,
    col_def: &ColumnDef,
    row_index: usize,
    cell: &CellValue,
) -> Result<(), OracleError> {
    if !cell.matches_type(col_def.ty) {
        return Err(OracleError::CellTypeMismatch {
            table: table.clone(),
            column: col_def.name.clone(),
            expected: col_def.ty,
            actual: cell.clone(),
        });
    }
    if !col_def.nullable && cell.is_null() {
        return Err(OracleError::SchemaNotNullViolated {
            table: table.clone(),
            column: col_def.name.clone(),
            row_index,
        });
    }
    Ok(())
}

fn check_axiom(ctx: &AxiomContext<'_>, axiom: &Axiom) -> Result<(), OracleError> {
    match axiom {
        Axiom::NotNull { table, column } => check_not_null_axiom(ctx, axiom, table, column),
        Axiom::Unique { table, columns, nulls_distinct } => {
            let target = UniqueTarget { table, columns, nulls_distinct: *nulls_distinct };
            check_unique_axiom(ctx, axiom, &target)
        }
        Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
            let fk = ForeignKeyTarget { child_table, child_column, parent_table, parent_column };
            check_foreign_key_axiom(ctx, axiom, &fk)
        }
    }
}

fn check_catalog_column(
    catalog: &Catalog,
    table: &TableName,
    column: &ColumnName,
    axiom: &Axiom,
) -> Result<usize, OracleError> {
    let Some(schema) = catalog.table(table) else {
        return Err(OracleError::UnknownInputTable(table.clone()));
    };
    schema.columns.iter().position(|col| &col.name == column).ok_or_else(|| {
        OracleError::AxiomViolated {
            axiom: axiom.clone(),
            detail: format!("table `{table}` has no column `{column}`"),
        }
    })
}

fn check_not_null_axiom(
    ctx: &AxiomContext<'_>,
    axiom: &Axiom,
    table: &TableName,
    column: &ColumnName,
) -> Result<(), OracleError> {
    let col_idx = check_catalog_column(ctx.catalog, table, column, axiom)?;
    for (row_index, row) in ctx.rows(table).iter().enumerate() {
        let Some(cell) = row.cells.get(col_idx) else {
            return Err(OracleError::AxiomViolated {
                axiom: axiom.clone(),
                detail: format!("row {row_index} of `{table}` is missing column `{column}`"),
            });
        };
        if cell.is_null() {
            return Err(OracleError::AxiomViolated {
                axiom: axiom.clone(),
                detail: format!("row {row_index} of `{table}` has NULL in `{column}`"),
            });
        }
    }
    Ok(())
}

fn check_unique_axiom(
    ctx: &AxiomContext<'_>,
    axiom: &Axiom,
    target: &UniqueTarget<'_>,
) -> Result<(), OracleError> {
    let Some(schema) = ctx.catalog.table(target.table) else {
        return Err(OracleError::UnknownInputTable(target.table.clone()));
    };
    let mut col_indices = Vec::with_capacity(target.columns.len());
    for column in target.columns {
        let Some(col_idx) = schema.columns.iter().position(|col| &col.name == column) else {
            return Err(OracleError::AxiomViolated {
                axiom: axiom.clone(),
                detail: format!("table `{}` has no column `{column}`", target.table),
            });
        };
        col_indices.push((col_idx, column));
    }
    let rows = ctx.rows(target.table);
    match check_unique_rows(rows, &col_indices, target.nulls_distinct) {
        UniqueOutcome::Unique => Ok(()),
        UniqueOutcome::Duplicate { row_index } => Err(OracleError::AxiomViolated {
            axiom: axiom.clone(),
            detail: format!("duplicate key in `{}` at row {row_index}", target.table),
        }),
        UniqueOutcome::MissingCell { row_index, column } => Err(OracleError::AxiomViolated {
            axiom: axiom.clone(),
            detail: format!("row {row_index} of `{}` is missing column `{column}`", target.table),
        }),
    }
}

fn check_foreign_key_axiom(
    ctx: &AxiomContext<'_>,
    axiom: &Axiom,
    fk: &ForeignKeyTarget<'_>,
) -> Result<(), OracleError> {
    let child_idx = check_catalog_column(ctx.catalog, fk.child_table, fk.child_column, axiom)?;
    let parent_idx = check_catalog_column(ctx.catalog, fk.parent_table, fk.parent_column, axiom)?;
    let parent_values = collect_non_null_values(ctx.rows(fk.parent_table), parent_idx, fk, axiom)?;
    for (row_index, row) in ctx.rows(fk.child_table).iter().enumerate() {
        let Some(cell) = row.cells.get(child_idx) else {
            return Err(OracleError::AxiomViolated {
                axiom: axiom.clone(),
                detail: format!(
                    "row {row_index} of `{}` is missing column `{}`",
                    fk.child_table, fk.child_column
                ),
            });
        };
        // SQL foreign keys are vacuously satisfied when the referencing column is NULL.
        if cell.is_null() {
            continue;
        }
        if !parent_values.contains(cell) {
            return Err(OracleError::AxiomViolated {
                axiom: axiom.clone(),
                detail: format!(
                    "row {row_index} of `{}` has unmatched value {cell:?} in `{}`",
                    fk.child_table, fk.child_column
                ),
            });
        }
    }
    Ok(())
}

fn collect_non_null_values<'a>(
    rows: &'a [Row],
    col_idx: usize,
    fk: &ForeignKeyTarget<'_>,
    axiom: &Axiom,
) -> Result<BTreeSet<&'a CellValue>, OracleError> {
    let mut values = BTreeSet::new();
    for (row_index, row) in rows.iter().enumerate() {
        let Some(cell) = row.cells.get(col_idx) else {
            return Err(OracleError::AxiomViolated {
                axiom: axiom.clone(),
                detail: format!(
                    "row {row_index} of `{}` is missing column `{}`",
                    fk.parent_table, fk.parent_column
                ),
            });
        };
        if !cell.is_null() {
            values.insert(cell);
        }
    }
    Ok(values)
}

fn extract_unique_key<'a>(
    row: &'a Row,
    columns: &[(usize, &ColumnName)],
) -> Result<(Vec<&'a CellValue>, bool), ColumnName> {
    let mut key = Vec::with_capacity(columns.len());
    let mut has_null = false;
    for &(col_idx, column) in columns {
        let Some(cell) = row.cells.get(col_idx) else {
            return Err(column.clone());
        };
        if cell.is_null() {
            has_null = true;
        }
        key.push(cell);
    }
    Ok((key, has_null))
}

fn check_unique_rows(
    rows: &[Row],
    columns: &[(usize, &ColumnName)],
    nulls_distinct: bool,
) -> UniqueOutcome {
    let mut seen = BTreeSet::new();
    for (row_index, row) in rows.iter().enumerate() {
        let (key, has_null) = match extract_unique_key(row, columns) {
            Ok(extracted) => extracted,
            Err(column) => return UniqueOutcome::MissingCell { row_index, column },
        };
        // SQL UNIQUE NULLS DISTINCT treats any row with NULL in a key column as non-colliding;
        // NULLS NOT DISTINCT compares keys with IS NOT DISTINCT FROM (NULL equals NULL).
        if nulls_distinct && has_null {
            continue;
        }
        if !seen.insert(key) {
            return UniqueOutcome::Duplicate { row_index };
        }
    }
    UniqueOutcome::Unique
}

fn evaluate_not_null_law(output: &TableInstance, column: &ColumnName) -> Result<bool, OracleError> {
    let Some(col_idx) = output.column_index(column) else {
        return Err(OracleError::MissingLawColumn { column: column.clone() });
    };
    for row in &output.rows {
        let Some(cell) = row.cells.get(col_idx) else {
            return Err(OracleError::MissingLawColumn { column: column.clone() });
        };
        if cell.is_null() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn evaluate_unique_law(
    output: &TableInstance,
    columns: &[ColumnName],
    nulls_distinct: bool,
) -> Result<bool, OracleError> {
    let mut col_indices = Vec::with_capacity(columns.len());
    for column in columns {
        let Some(col_idx) = output.column_index(column) else {
            return Err(OracleError::MissingLawColumn { column: column.clone() });
        };
        col_indices.push((col_idx, column));
    }
    match check_unique_rows(&output.rows, &col_indices, nulls_distinct) {
        UniqueOutcome::Unique => Ok(true),
        UniqueOutcome::Duplicate { row_index: _ } => Ok(false),
        UniqueOutcome::MissingCell { row_index: _, column } => {
            Err(OracleError::MissingLawColumn { column })
        }
    }
}

fn evaluate_preserves_sum_law(
    inputs: &BTreeMap<TableName, TableInstance>,
    output: &TableInstance,
    input_table: &TableName,
    input_column: &ColumnName,
    output_column: &ColumnName,
) -> Result<bool, OracleError> {
    let Some(input_instance) = inputs.get(input_table) else {
        return Err(OracleError::MissingInputTableForLaw { table: input_table.clone() });
    };
    let input_sum = coalesced_int_sum(input_instance, input_column)?;
    let output_sum = coalesced_int_sum(output, output_column)?;
    Ok(input_sum == output_sum)
}

fn coalesced_int_sum(instance: &TableInstance, column: &ColumnName) -> Result<i128, OracleError> {
    let Some(col_idx) = instance.column_index(column) else {
        return Err(OracleError::MissingLawColumn { column: column.clone() });
    };
    // SQL SUM ignores NULLs; COALESCE(SUM(col), 0) yields 0 for empty or all-NULL multisets.
    let mut total: i128 = 0;
    for row in &instance.rows {
        let Some(cell) = row.cells.get(col_idx) else {
            return Err(OracleError::MissingLawColumn { column: column.clone() });
        };
        match cell {
            CellValue::Null => {}
            CellValue::Int(value) => {
                total = total.checked_add(*value).ok_or(OracleError::IntegerOverflow)?;
            }
            CellValue::Bool(_) | CellValue::Text(_) => {
                return Err(OracleError::NonIntegerValueInSum {
                    column: column.clone(),
                    value: cell.clone(),
                });
            }
        }
    }
    Ok(total)
}

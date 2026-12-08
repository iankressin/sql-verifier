use std::collections::{BTreeMap, BTreeSet};

use sqlws_ir::{
    Axiom, Catalog, CellValue, ColumnDef, ColumnName, Law, Numeric, Row, TableInstance, TableName,
    TableSchema, VerificationSpec,
};

use super::error::OracleError;
use super::numeric::ScaledDecimal;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NullabilityPolicy {
    EnforceSchemaNotNull,
    AllowNulls,
}

enum AxiomFailure {
    UnknownTable(TableName),
    Violated(String),
}

struct AxiomContext<'a> {
    catalog: &'a Catalog,
    inputs: &'a BTreeMap<TableName, TableInstance>,
}

impl<'a> AxiomContext<'a> {
    fn rows(&self, table: &TableName) -> &'a [Row] {
        self.inputs.get(table).map_or(&[], |instance| instance.rows.as_slice())
    }

    fn check_catalog_column(
        &self,
        table: &TableName,
        column: &ColumnName,
    ) -> Result<usize, AxiomFailure> {
        let Some(schema) = self.catalog.table(table) else {
            return Err(AxiomFailure::UnknownTable(table.clone()));
        };
        schema.columns.iter().position(|col| &col.name == column).ok_or_else(|| {
            AxiomFailure::Violated(format!("table `{table}` has no column `{column}`"))
        })
    }

    fn column_cells(
        &self,
        table: &TableName,
        column: &ColumnName,
    ) -> Result<Vec<&'a CellValue>, AxiomFailure> {
        let col_idx = self.check_catalog_column(table, column)?;
        let rows = self.rows(table);
        let mut cells = Vec::with_capacity(rows.len());
        for (row_index, row) in rows.iter().enumerate() {
            let Some(cell) = row.cells.get(col_idx) else {
                return Err(AxiomFailure::Violated(format!(
                    "row {row_index} of `{table}` is missing column `{column}`"
                )));
            };
            cells.push(cell);
        }
        Ok(cells)
    }

    fn check_not_null(&self, table: &TableName, column: &ColumnName) -> Result<(), AxiomFailure> {
        for (row_index, cell) in self.column_cells(table, column)?.into_iter().enumerate() {
            if cell.is_null() {
                return Err(AxiomFailure::Violated(format!(
                    "row {row_index} of `{table}` has NULL in `{column}`"
                )));
            }
        }
        Ok(())
    }

    fn check_unique(
        &self,
        table: &TableName,
        columns: &[ColumnName],
        nulls_distinct: bool,
    ) -> Result<(), AxiomFailure> {
        if self.catalog.table(table).is_none() {
            return Err(AxiomFailure::UnknownTable(table.clone()));
        }
        let mut col_indices = Vec::with_capacity(columns.len());
        for column in columns {
            col_indices.push((self.check_catalog_column(table, column)?, column));
        }
        match check_unique_rows(self.rows(table), &col_indices, nulls_distinct) {
            UniqueOutcome::Unique => Ok(()),
            UniqueOutcome::Duplicate { row_index } => Err(AxiomFailure::Violated(format!(
                "duplicate key in `{table}` at row {row_index}"
            ))),
            UniqueOutcome::MissingCell { row_index, column } => Err(AxiomFailure::Violated(
                format!("row {row_index} of `{table}` is missing column `{column}`"),
            )),
        }
    }

    fn check_foreign_key(
        &self,
        child_table: &TableName,
        child_column: &ColumnName,
        parent_table: &TableName,
        parent_column: &ColumnName,
    ) -> Result<(), AxiomFailure> {
        let parent_values: BTreeSet<&CellValue> = self
            .column_cells(parent_table, parent_column)?
            .into_iter()
            .filter(|cell| !cell.is_null())
            .collect();
        for (row_index, cell) in
            self.column_cells(child_table, child_column)?.into_iter().enumerate()
        {
            // SQL foreign keys are vacuously satisfied when the referencing column is NULL.
            if !cell.is_null() && !parent_values.contains(cell) {
                return Err(AxiomFailure::Violated(format!(
                    "row {row_index} of `{child_table}` has unmatched value {cell:?} in `{child_column}`"
                )));
            }
        }
        Ok(())
    }

    fn check_axiom(&self, axiom: &Axiom) -> Result<(), OracleError> {
        let outcome = match axiom {
            Axiom::NotNull { table, column } => self.check_not_null(table, column),
            Axiom::Unique { table, columns, nulls_distinct } => {
                self.check_unique(table, columns, *nulls_distinct)
            }
            Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
                self.check_foreign_key(child_table, child_column, parent_table, parent_column)
            }
        };
        outcome.map_err(|failure| match failure {
            AxiomFailure::UnknownTable(table) => OracleError::UnknownInputTable(table),
            AxiomFailure::Violated(detail) => {
                OracleError::AxiomViolated { axiom: Box::new(axiom.clone()), detail }
            }
        })
    }
}

enum UniqueOutcome {
    Unique,
    Duplicate { row_index: usize },
    MissingCell { row_index: usize, column: ColumnName },
}

pub(crate) fn check_schema_and_axioms(
    spec: &VerificationSpec,
    inputs: &BTreeMap<TableName, TableInstance>,
) -> Result<(), OracleError> {
    validate_input_tables(&spec.catalog, inputs, NullabilityPolicy::EnforceSchemaNotNull)?;
    let ctx = AxiomContext { catalog: &spec.catalog, inputs };
    for axiom in &spec.axioms {
        ctx.check_axiom(axiom)?;
    }
    Ok(())
}

pub(super) fn validate_input_tables(
    catalog: &Catalog,
    inputs: &BTreeMap<TableName, TableInstance>,
    policy: NullabilityPolicy,
) -> Result<(), OracleError> {
    for (table_name, instance) in inputs {
        let Some(schema) = catalog.table(table_name) else {
            return Err(OracleError::UnknownInputTable(table_name.clone()));
        };
        validate_table_instance(table_name, schema, instance, policy)?;
    }
    Ok(())
}

fn validate_table_instance(
    table: &TableName,
    schema: &TableSchema,
    instance: &TableInstance,
    policy: NullabilityPolicy,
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
        for (col_def, cell) in schema.columns.iter().zip(&row.cells) {
            validate_cell(table, col_def, row_index, cell, policy)?;
        }
    }
    Ok(())
}

fn validate_cell(
    table: &TableName,
    col_def: &ColumnDef,
    row_index: usize,
    cell: &CellValue,
    policy: NullabilityPolicy,
) -> Result<(), OracleError> {
    if !cell.matches_type(col_def.ty) {
        return Err(OracleError::CellTypeMismatch {
            table: table.clone(),
            column: col_def.name.clone(),
            expected: col_def.ty,
            actual: cell.clone(),
        });
    }
    if policy == NullabilityPolicy::EnforceSchemaNotNull && !col_def.nullable && cell.is_null() {
        return Err(OracleError::SchemaNotNullViolated {
            table: table.clone(),
            column: col_def.name.clone(),
            row_index,
        });
    }
    validate_numeric_typmod(table, col_def, row_index, cell)
}

fn validate_numeric_typmod(
    table: &TableName,
    col_def: &ColumnDef,
    row_index: usize,
    cell: &CellValue,
) -> Result<(), OracleError> {
    let (CellValue::Numeric(numeric), Some(typmod)) = (cell, col_def.numeric_typmod) else {
        return Ok(());
    };
    // PostgreSQL stores a numeric(p,s) value rounded to scale s and rejects magnitudes of
    // 10^(p-s) or more, so a stored cell is a fixed point of that rounding.
    if numeric.apply_typmod(typmod).is_ok_and(|stored| &stored == numeric) {
        return Ok(());
    }
    Err(OracleError::NumericTypmodViolated {
        table: table.clone(),
        column: col_def.name.clone(),
        typmod,
        row_index,
        value: cell.clone(),
    })
}

pub(crate) fn evaluate_law(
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
    let input_sum = coalesced_exact_sum(input_instance, input_column)?;
    let output_sum = coalesced_exact_sum(output, output_column)?;
    input_sum.numerically_eq(output_sum).ok_or(OracleError::IntegerOverflow)
}

fn coalesced_exact_sum(
    instance: &TableInstance,
    column: &ColumnName,
) -> Result<ScaledDecimal, OracleError> {
    let Some(col_idx) = instance.column_index(column) else {
        return Err(OracleError::MissingLawColumn { column: column.clone() });
    };
    // SQL SUM ignores NULLs; COALESCE(SUM(col), 0) yields 0 for empty or all-NULL multisets.
    let mut total = ScaledDecimal::ZERO;
    for row in &instance.rows {
        let Some(cell) = row.cells.get(col_idx) else {
            return Err(OracleError::MissingLawColumn { column: column.clone() });
        };
        let Some(addend) = summable_value(cell, column)? else {
            continue;
        };
        total = total.checked_add(addend).ok_or(OracleError::IntegerOverflow)?;
    }
    Ok(total)
}

fn summable_value(
    cell: &CellValue,
    column: &ColumnName,
) -> Result<Option<ScaledDecimal>, OracleError> {
    let non_finite =
        || OracleError::NonFiniteNumericInSum { column: column.clone(), value: cell.clone() };
    match cell {
        CellValue::Null => Ok(None),
        CellValue::Int(value) => Ok(Some(ScaledDecimal::from_int(*value))),
        CellValue::Numeric(Numeric::Finite(decimal)) => {
            ScaledDecimal::from_decimal(decimal).map(Some).ok_or(OracleError::IntegerOverflow)
        }
        CellValue::Numeric(Numeric::NegInfinity | Numeric::Infinity | Numeric::NaN) => {
            Err(non_finite())
        }
        CellValue::Bool(_)
        | CellValue::Text(_)
        | CellValue::Date(_)
        | CellValue::Timestamp(_)
        | CellValue::TimestampTz(_)
        | CellValue::Opaque(_) => {
            Err(OracleError::NonIntegerValueInSum { column: column.clone(), value: cell.clone() })
        }
    }
}

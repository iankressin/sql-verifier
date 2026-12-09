use sqlws_ir::{Axiom, ColumnName, ColumnRef, Law, SqlType};
use z3::ast::{Bool, Int, Real};

use crate::error::{Result, SolverError};
use crate::sym::{
    SymInputs, SymNumericVal, SymRow, SymTable, lookup_table, sum_int_column, sum_numeric_column,
};
use crate::z3_ops::{try_and, try_or};

pub(crate) fn encode_axioms(axioms: &[Axiom], inputs: &SymInputs) -> Result<Vec<Bool>> {
    let per_axiom = axioms.iter().map(|axiom| encode_axiom(axiom, inputs));
    Ok(per_axiom.collect::<Result<Vec<_>>>()?.concat())
}

fn encode_axiom(axiom: &Axiom, inputs: &SymInputs) -> Result<Vec<Bool>> {
    match axiom {
        Axiom::NotNull { table, column } => {
            let sym_table = lookup_table(inputs, table)?;
            let col_idx =
                sym_table.resolve(&ColumnRef::qualified(table.qualifier(), column.clone()))?;
            sym_table
                .rows
                .iter()
                .map(|row| Ok(row.present.implies(row.val(col_idx)?.is_null().not())))
                .collect()
        }
        Axiom::Unique { table, columns, nulls_distinct } => {
            let sym_table = lookup_table(inputs, table)?;
            let col_indices = sym_table.resolve_columns(columns)?;
            sym_table
                .row_pairs()
                .map(|(row_a, row_b)| {
                    let both_present = Bool::and(&[&row_a.present, &row_b.present]);
                    let collide = keys_collide(row_a, row_b, &col_indices, *nulls_distinct)?;
                    Ok(both_present.implies(collide.not()))
                })
                .collect()
        }
        Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
            let child = lookup_table(inputs, child_table)?;
            let parent = lookup_table(inputs, parent_table)?;
            let child_idx = child
                .resolve(&ColumnRef::qualified(child_table.qualifier(), child_column.clone()))?;
            let parent_idx = parent
                .resolve(&ColumnRef::qualified(parent_table.qualifier(), parent_column.clone()))?;
            child.rows.iter().map(|row| encode_fk_row(row, child_idx, parent, parent_idx)).collect()
        }
    }
}

fn encode_fk_row(
    child_row: &SymRow,
    child_idx: usize,
    parent: &SymTable,
    parent_idx: usize,
) -> Result<Bool> {
    let child_val = child_row.val(child_idx)?;
    let any_parent = try_or(parent.rows.iter().map(|parent_row| {
        let parent_val = parent_row.val(parent_idx)?;
        Ok(Bool::and(&[&parent_row.present, &child_val.eq_non_null(parent_val)?]))
    }))?;
    // SQL FOREIGN KEY constraints are vacuously satisfied when the child column is NULL.
    let child_active_non_null = Bool::and(&[&child_row.present, &child_val.is_null().not()]);
    Ok(child_active_non_null.implies(&any_parent))
}

pub(crate) fn keys_collide(
    row_a: &SymRow,
    row_b: &SymRow,
    col_indices: &[usize],
    nulls_distinct: bool,
) -> Result<Bool> {
    try_and(col_indices.iter().map(|&col_idx| {
        let (val_a, val_b) = (row_a.val(col_idx)?, row_b.val(col_idx)?);
        // SQL UNIQUE NULLS DISTINCT prevents collision when any key column is NULL;
        // NULLS NOT DISTINCT compares each key column via IS NOT DISTINCT FROM.
        if !nulls_distinct {
            return val_a.is_not_distinct_from(val_b);
        }
        val_a.eq_non_null(val_b)
    }))
}

pub(crate) fn encode_law_violation(
    law: &Law,
    inputs: &SymInputs,
    output: &SymTable,
) -> Result<Bool> {
    match law {
        Law::NotNull { column } => {
            let col_idx = output.resolve_column(column)?;
            try_or(
                output
                    .rows
                    .iter()
                    .map(|row| Ok(Bool::and(&[&row.present, row.val(col_idx)?.is_null()]))),
            )
        }
        Law::Unique { columns, nulls_distinct } => {
            let col_indices = output.resolve_columns(columns)?;
            try_or(output.row_pairs().map(|(row_a, row_b)| {
                let collide = keys_collide(row_a, row_b, &col_indices, *nulls_distinct)?;
                Ok(Bool::and(&[&row_a.present, &row_b.present, &collide]))
            }))
        }
        Law::PreservesSum { input_table, input_column, output_column } => {
            let in_total = coalesced_sum(lookup_table(inputs, input_table)?, input_column)?;
            let out_total = coalesced_sum(output, output_column)?;
            if let (SumTotal::Int(in_total), SumTotal::Int(out_total)) = (&in_total, &out_total) {
                return Ok(in_total.eq(out_total).not());
            }
            Ok(in_total.into_numeric().equals(&out_total.into_numeric()).not())
        }
    }
}

enum SumTotal {
    Int(Int),
    Numeric(SymNumericVal),
}

impl SumTotal {
    // PostgreSQL casts int to numeric exactly when an int total meets a numeric total.
    fn into_numeric(self) -> SymNumericVal {
        match self {
            Self::Int(total) => SymNumericVal::finite(Real::from_int(&total)),
            Self::Numeric(total) => total,
        }
    }
}

// SQL SUM ignores NULLs; PreservesSum compares COALESCE(SUM(col), 0) across input and output.
fn coalesced_sum(table: &SymTable, column: &ColumnName) -> Result<SumTotal> {
    let col_idx = table.resolve_column(column)?;
    let entries = table.rows.iter().map(|row| (row, &row.present));
    let meta = table.schema.get(col_idx).ok_or_else(|| {
        SolverError::invariant(format!("sum column index {col_idx} out of bounds"))
    })?;
    match meta.ty {
        SqlType::Int => Ok(SumTotal::Int(sum_int_column(entries, col_idx)?.val)),
        SqlType::Numeric => Ok(SumTotal::Numeric(sum_numeric_column(entries, col_idx)?.val)),
        ty @ (SqlType::Bool
        | SqlType::Text
        | SqlType::Date
        | SqlType::Timestamp
        | SqlType::TimestampTz
        | SqlType::Opaque) => {
            Err(SolverError::invariant(format!("preserves_sum over non-summable {ty} column")))
        }
    }
}

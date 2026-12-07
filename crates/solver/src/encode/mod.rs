use std::collections::BTreeSet;

use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, ColumnRef, Date, Law, SqlType, TableName, TableSchema,
    Timestamp,
};
use z3::ast::{Bool, Int, Real};

use crate::domain::InputDomain;
use crate::error::{Result, SolverError};
use crate::sym::{
    Nullable, SymColMeta, SymInputs, SymNumericVal, SymRow, SymTable, SymVal, lookup_table,
    sum_int_column, sum_numeric_column,
};
use crate::z3_ops::{try_and, try_or};

mod numeric;

use numeric::{alloc_numeric, numeric_cell_domain};
pub(crate) use numeric::{
    decimal_refinement_constraints, output_magnitude_constraints, unconstrained_numeric_cells,
};

pub(crate) fn alloc_input_tables(
    catalog: &Catalog,
    bound: usize,
    domain: InputDomain,
) -> (SymInputs, Vec<Bool>) {
    let mut constraints = Vec::new();
    let mut tables = SymInputs::new();
    for (table_idx, (name, schema)) in catalog.tables.iter().enumerate() {
        let qualifier = name.qualifier();
        let col_meta = schema
            .columns
            .iter()
            .map(|col| SymColMeta {
                qualifier: Some(qualifier.clone()),
                name: col.name.clone(),
                ty: col.ty,
            })
            .collect();
        let tbl_prefix = table_prefix(table_idx, name);
        let rows: Vec<SymRow> = (0..bound)
            .map(|row_idx| alloc_row(&tbl_prefix, schema, row_idx, domain, &mut constraints))
            .collect();
        constraints.extend(prefix_packed_symmetry_constraints(&rows));
        tables.insert(
            name.clone(),
            SymTable { schema: col_meta, scopes: BTreeSet::from([qualifier]), rows },
        );
    }
    (tables, constraints)
}

fn table_prefix(table_idx: usize, table_name: &TableName) -> String {
    format!("t{table_idx}_{table_name}")
}

fn row_prefix(table_prefix: &str, row_idx: usize) -> String {
    format!("{table_prefix}__r{row_idx}")
}

fn column_prefix(row_prefix: &str, col_idx: usize, column: &ColumnName) -> String {
    format!("{row_prefix}__c{col_idx}_{column}")
}

fn prefix_packed_symmetry_constraints(rows: &[SymRow]) -> impl Iterator<Item = Bool> + '_ {
    rows.iter().zip(rows.iter().skip(1)).map(|(prev, next)| next.present.implies(&prev.present))
}

fn alloc_row(
    table_prefix: &str,
    schema: &TableSchema,
    row_idx: usize,
    domain: InputDomain,
    constraints: &mut Vec<Bool>,
) -> SymRow {
    let row_prefix = row_prefix(table_prefix, row_idx);
    let present = Bool::new_const(format!("{row_prefix}__present"));
    let mut vals = Vec::with_capacity(schema.columns.len());
    for (col_idx, col) in schema.columns.iter().enumerate() {
        let col_prefix = column_prefix(&row_prefix, col_idx, &col.name);
        let is_null = Bool::new_const(format!("{col_prefix}__null"));
        let val = alloc_value(col, is_null, &col_prefix);
        if !col.nullable {
            constraints.push(present.implies(val.is_null().not()));
        }
        constraints.extend(value_domain(&val, col, &col_prefix, domain));
        vals.push(val);
    }
    SymRow { present, vals }
}

fn alloc_value(col: &ColumnDef, is_null: Bool, col_prefix: &str) -> SymVal {
    let val_name = format!("{col_prefix}__val");
    match col.ty {
        SqlType::Int => SymVal::Int(Nullable { is_null, val: Int::new_const(val_name) }),
        SqlType::Bool => SymVal::Bool(Nullable { is_null, val: Bool::new_const(val_name) }),
        SqlType::Text => SymVal::Text(Nullable { is_null, val: Int::new_const(val_name) }),
        SqlType::Date => SymVal::Date(Nullable { is_null, val: Int::new_const(val_name) }),
        SqlType::Timestamp => {
            SymVal::Timestamp(Nullable { is_null, val: Int::new_const(val_name) })
        }
        SqlType::TimestampTz => {
            SymVal::TimestampTz(Nullable { is_null, val: Int::new_const(val_name) })
        }
        SqlType::Numeric => SymVal::Numeric(Nullable { is_null, val: alloc_numeric(col_prefix) }),
        SqlType::Opaque => SymVal::Opaque(Nullable { is_null, val: Int::new_const(val_name) }),
    }
}

fn value_domain(val: &SymVal, col: &ColumnDef, col_prefix: &str, domain: InputDomain) -> Vec<Bool> {
    let (sym, temporal) = match val {
        SymVal::Date(sym) => (sym, TemporalDomain::date()),
        SymVal::Timestamp(sym) | SymVal::TimestampTz(sym) => {
            (sym, TemporalDomain::timestamp(domain))
        }
        SymVal::Numeric(sym) => {
            let numeric_domain = domain.numeric_domain();
            return numeric_cell_domain(&sym.val, col_prefix, col.numeric_typmod, numeric_domain);
        }
        SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_) | SymVal::Opaque(_) => {
            return Vec::new();
        }
    };
    vec![temporal.contains(&sym.val)]
}

struct TemporalDomain {
    neg_infinity: i64,
    min: i64,
    max: i64,
    infinity: i64,
}

impl TemporalDomain {
    fn date() -> Self {
        Self {
            neg_infinity: Date::NEG_INFINITY.days().into(),
            min: Date::MIN.days().into(),
            max: Date::MAX.days().into(),
            infinity: Date::INFINITY.days().into(),
        }
    }

    const fn timestamp(domain: InputDomain) -> Self {
        Self {
            neg_infinity: Timestamp::NEG_INFINITY.micros(),
            min: domain.finite_timestamp_min().micros(),
            max: domain.finite_timestamp_max().micros(),
            infinity: Timestamp::INFINITY.micros(),
        }
    }

    // PostgreSQL date and timestamp columns hold a value in the finite range or exactly one of
    // the special values '-infinity' and 'infinity', which sort below and above every finite value.
    fn contains(&self, val: &Int) -> Bool {
        let finite =
            Bool::and(&[&val.ge(Int::from_i64(self.min)), &val.le(Int::from_i64(self.max))]);
        let neg_infinity = val.eq(Int::from_i64(self.neg_infinity));
        let infinity = val.eq(Int::from_i64(self.infinity));
        Bool::or(&[&finite, &neg_infinity, &infinity])
    }
}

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

fn keys_collide(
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

#[cfg(test)]
mod tests;

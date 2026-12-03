use ir::{
    Axiom, Catalog, ColumnDef, ColumnName, ColumnRef, JoinKind, ProjectionItem,
    RelationalExpression, ScalarExpression, SqlType, TableName, TableSchema,
};
use z3::ast::{Bool, Int};

use crate::aggregate::{encode_aggregate, encode_distinct};
use crate::error::SolverError;
use crate::logic::{eval_predicate, eval_scalar, sym_is_not_distinct_from, try_and, try_or, z3_or};
use crate::sym::{Nullable, SymCol, SymInputs, SymRow, SymTable, SymVal, lookup_table};
use crate::text_domain::TextDomain;

pub(crate) fn alloc_input_tables(catalog: &Catalog, bound: usize) -> (SymInputs, Vec<Bool>) {
    let mut constraints = Vec::new();
    let tables = catalog
        .tables
        .iter()
        .map(|(name, schema)| (name.clone(), alloc_table(name, schema, bound, &mut constraints)))
        .collect();
    (tables, constraints)
}

fn alloc_table(
    table_name: &TableName,
    schema: &TableSchema,
    bound: usize,
    constraints: &mut Vec<Bool>,
) -> SymTable {
    let rows: Vec<SymRow> =
        (0..bound).map(|row_idx| alloc_row(table_name, schema, row_idx, constraints)).collect();
    // Prefix-packed symmetry breaking: active rows pack to indices 0..m to avoid duplicate permutations.
    let packed = rows.iter().zip(rows.iter().skip(1));
    constraints.extend(packed.map(|(prev, next)| next.present.implies(&prev.present)));
    SymTable { rows }
}

fn alloc_row(
    table_name: &TableName,
    schema: &TableSchema,
    row_idx: usize,
    constraints: &mut Vec<Bool>,
) -> SymRow {
    let row_prefix = format!("t_{table_name}__r{row_idx}");
    let present = Bool::new_const(format!("{row_prefix}__present"));
    let mut cols = Vec::with_capacity(schema.columns.len());
    for col in &schema.columns {
        let sym_col = alloc_sym_col(table_name, col, &row_prefix);
        if !col.nullable {
            constraints.push(present.implies(sym_col.val.is_null_bool().not()));
        }
        cols.push(sym_col);
    }
    SymRow { present, cols }
}

fn alloc_sym_col(table_name: &TableName, col: &ColumnDef, row_prefix: &str) -> SymCol {
    let col_prefix = format!("{row_prefix}__c_{}", col.name);
    let is_null = Bool::new_const(format!("{col_prefix}__null"));
    let val_name = format!("{col_prefix}__val");
    let val = match col.ty {
        SqlType::Int => SymVal::Int(Nullable { is_null, val: Int::new_const(val_name) }),
        SqlType::Bool => SymVal::Bool(Nullable { is_null, val: Bool::new_const(val_name) }),
        SqlType::Text => SymVal::Text(Nullable { is_null, val: Int::new_const(val_name) }),
    };
    SymCol { qualifier: Some(table_name.clone()), name: col.name.clone(), ty: col.ty, val }
}

pub(crate) fn encode_axioms(
    axioms: &[Axiom],
    inputs: &SymInputs,
) -> Result<Vec<Bool>, SolverError> {
    let per_axiom = axioms.iter().map(|axiom| encode_axiom(axiom, inputs));
    Ok(per_axiom.collect::<Result<Vec<_>, _>>()?.concat())
}

fn encode_axiom(axiom: &Axiom, inputs: &SymInputs) -> Result<Vec<Bool>, SolverError> {
    match axiom {
        Axiom::NotNull { table, column } => {
            let rows = &lookup_table(inputs, table)?.rows;
            let col_ref = ColumnRef::qualified(table.clone(), column.clone());
            rows.iter()
                .map(|row| Ok(row.present.implies(row.resolve(&col_ref)?.val.is_null_bool().not())))
                .collect()
        }
        Axiom::Unique { table, columns, nulls_distinct } => lookup_table(inputs, table)?
            .row_pairs()
            .map(|(row_a, row_b)| {
                let both_present = Bool::and(&[&row_a.present, &row_b.present]);
                let collide = keys_collide(row_a, row_b, columns, *nulls_distinct)?;
                Ok(both_present.implies(collide.not()))
            })
            .collect(),
        Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
            let child = lookup_table(inputs, child_table)?;
            let parent = lookup_table(inputs, parent_table)?;
            let child_ref = ColumnRef::qualified(child_table.clone(), child_column.clone());
            let parent_ref = ColumnRef::qualified(parent_table.clone(), parent_column.clone());
            child
                .rows
                .iter()
                .map(|row| encode_fk_row(row, &child_ref, parent, &parent_ref))
                .collect()
        }
    }
}

fn encode_fk_row(
    child_row: &SymRow,
    child_ref: &ColumnRef,
    parent: &SymTable,
    parent_ref: &ColumnRef,
) -> Result<Bool, SolverError> {
    let child_val = &child_row.resolve(child_ref)?.val;
    let any_parent = try_or(parent.rows.iter().map(|parent_row| {
        let parent_val = &parent_row.resolve(parent_ref)?.val;
        let vals_eq = match child_val.typed_pair(parent_val)? {
            Some(pair) => pair.vals_eq(),
            None => Bool::from_bool(false),
        };
        Ok(Bool::and(&[&parent_row.present, &parent_val.is_null_bool().not(), &vals_eq]))
    }))?;
    // SQL FOREIGN KEY constraints are vacuously satisfied when the child column is NULL.
    let child_active_non_null = Bool::and(&[&child_row.present, &child_val.is_null_bool().not()]);
    Ok(child_active_non_null.implies(&any_parent))
}

pub(crate) fn keys_collide(
    row_a: &SymRow,
    row_b: &SymRow,
    columns: &[ColumnName],
    nulls_distinct: bool,
) -> Result<Bool, SolverError> {
    try_and(columns.iter().map(|column| {
        let col_ref = ColumnRef::unqualified(column.clone());
        let (val_a, val_b) = (&row_a.resolve(&col_ref)?.val, &row_b.resolve(&col_ref)?.val);
        // SQL UNIQUE NULLS DISTINCT prevents collision when any key column is NULL;
        // NULLS NOT DISTINCT compares each key column via IS NOT DISTINCT FROM.
        if !nulls_distinct {
            return sym_is_not_distinct_from(val_a, val_b);
        }
        let Some(pair) = val_a.typed_pair(val_b)? else {
            return Ok(Bool::from_bool(false));
        };
        Ok(Bool::and(&[&pair.left_null.not(), &pair.right_null.not(), &pair.vals_eq()]))
    }))
}

pub(crate) fn encode_rel(
    plan: &RelationalExpression,
    inputs: &SymInputs,
    text_domain: &TextDomain,
) -> Result<SymTable, SolverError> {
    let encode_input = |input: &RelationalExpression| encode_rel(input, inputs, text_domain);
    match plan {
        RelationalExpression::Scan { table, alias } => {
            Ok(encode_scan(lookup_table(inputs, table)?, alias.as_ref().unwrap_or(table)))
        }
        RelationalExpression::Filter { input, predicate } => {
            encode_filter(encode_input(input)?, predicate, text_domain)
        }
        RelationalExpression::Project { input, items } => {
            encode_project(encode_input(input)?, items, text_domain)
        }
        RelationalExpression::Join { kind, left, right, on } => {
            let left_table = encode_input(left)?;
            encode_join(*kind, &left_table, &encode_input(right)?, on, text_domain)
        }
        RelationalExpression::Aggregate { input, group_by, aggregates } => {
            encode_aggregate(&encode_input(input)?, group_by, aggregates)
        }
        RelationalExpression::Distinct { input } => encode_distinct(&encode_input(input)?),
    }
}

fn encode_scan(base: &SymTable, qualifier: &TableName) -> SymTable {
    let requalify = |col: &SymCol| SymCol { qualifier: Some(qualifier.clone()), ..col.clone() };
    base.rows
        .iter()
        .map(|row| SymRow {
            present: row.present.clone(),
            cols: row.cols.iter().map(requalify).collect(),
        })
        .collect()
}

fn encode_filter(
    input: SymTable,
    predicate: &ScalarExpression,
    text_domain: &TextDomain,
) -> Result<SymTable, SolverError> {
    input
        .rows
        .into_iter()
        .map(|row| {
            let pred = eval_predicate(predicate, &row, text_domain)?;
            Ok(SymRow { present: Bool::and(&[&row.present, &pred]), cols: row.cols })
        })
        .collect()
}

fn encode_project(
    input: SymTable,
    items: &[ProjectionItem],
    text_domain: &TextDomain,
) -> Result<SymTable, SolverError> {
    let project_item = |item: &ProjectionItem, row: &SymRow| -> Result<SymCol, SolverError> {
        let (ty, val) = normalize_projected_val(eval_scalar(&item.expr, row, text_domain)?);
        Ok(SymCol { qualifier: None, name: item.alias.clone(), ty, val })
    };
    input
        .rows
        .into_iter()
        .map(|row| {
            let cols =
                items.iter().map(|item| project_item(item, &row)).collect::<Result<_, _>>()?;
            Ok(SymRow { present: row.present, cols })
        })
        .collect()
}

fn normalize_projected_val(val: SymVal) -> (SqlType, SymVal) {
    match val {
        SymVal::Int(_) => (SqlType::Int, val),
        SymVal::Bool(_) => (SqlType::Bool, val),
        SymVal::Text(_) => (SqlType::Text, val),
        // Bare untyped NULL in a projection defaults to nullable TEXT, matching IR validation.
        SymVal::UntypedNull => (SqlType::Text, SymVal::null_of_type(SqlType::Text)),
    }
}

fn encode_join(
    kind: JoinKind,
    left: &SymTable,
    right: &SymTable,
    on: &ScalarExpression,
    text_domain: &TextDomain,
) -> Result<SymTable, SolverError> {
    let right_nulls = match kind {
        JoinKind::Inner => None,
        JoinKind::Left => {
            Some(right.rows.first().map_or_else(Vec::new, |row| null_padded(&row.cols)))
        }
    };
    let mut rows = Vec::new();
    for l_row in &left.rows {
        let mut match_conds = Vec::with_capacity(right.rows.len());
        for r_row in &right.rows {
            let cols = [l_row.cols.as_slice(), &r_row.cols].concat();
            let probe = SymRow { present: Bool::from_bool(true), cols };
            let cond = eval_predicate(on, &probe, text_domain)?;
            let present = join_presence(kind, l_row, r_row, &cond, &mut match_conds);
            rows.push(SymRow { present, cols: probe.cols });
        }
        if let Some(null_cols) = &right_nulls {
            // LEFT JOIN emits one row with NULL-padded right columns when no right-hand row satisfies ON.
            let present = Bool::and(&[&l_row.present, &z3_or(&match_conds).not()]);
            rows.push(SymRow { present, cols: [l_row.cols.as_slice(), null_cols].concat() });
        }
    }
    Ok(SymTable { rows })
}

fn join_presence(
    kind: JoinKind,
    l_row: &SymRow,
    r_row: &SymRow,
    cond: &Bool,
    match_conds: &mut Vec<Bool>,
) -> Bool {
    match kind {
        JoinKind::Inner => Bool::and(&[&l_row.present, &r_row.present, cond]),
        JoinKind::Left => {
            let matched = Bool::and(&[&r_row.present, cond]);
            let present = Bool::and(&[&l_row.present, &matched]);
            match_conds.push(matched);
            present
        }
    }
}

fn null_padded(cols: &[SymCol]) -> Vec<SymCol> {
    cols.iter().map(|col| SymCol { val: SymVal::null_of_type(col.ty), ..col.clone() }).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ir::{
        Axiom, Catalog, ColumnDef, ColumnName, Literal, ProjectionItem, RelationalExpression,
        ScalarExpression, SqlType, TableName, TableSchema,
    };
    use z3::{Config, SatResult, Solver};

    use crate::text_domain::TextDomain;

    use super::{alloc_input_tables, encode_axioms, encode_rel, keys_collide};

    fn sample_catalog() -> Catalog {
        let mut tables = BTreeMap::new();
        tables.insert(
            TableName::new("parents"),
            TableSchema {
                name: TableName::new("parents"),
                columns: vec![ColumnDef {
                    name: ColumnName::new("code"),
                    ty: SqlType::Text,
                    nullable: false,
                }],
            },
        );
        tables.insert(
            TableName::new("children"),
            TableSchema {
                name: TableName::new("children"),
                columns: vec![
                    ColumnDef { name: ColumnName::new("code"), ty: SqlType::Text, nullable: true },
                    ColumnDef { name: ColumnName::new("flag"), ty: SqlType::Bool, nullable: false },
                ],
            },
        );
        Catalog { tables }
    }

    #[test]
    fn alloc_input_tables_enforces_prefix_packed_symmetry_and_not_null() {
        z3::with_z3_config(&Config::new(), || {
            let catalog = sample_catalog();
            let (inputs, constraints) = alloc_input_tables(&catalog, 2);
            let parents = &inputs[&TableName::new("parents")];
            assert_eq!(parents.rows.len(), 2);

            let solver = Solver::new();
            for constraint in &constraints {
                solver.assert(constraint);
            }
            solver.assert(&parents.rows[1].present);
            solver.assert(parents.rows[0].present.not());
            assert_eq!(solver.check(), SatResult::Unsat);

            let null_solver = Solver::new();
            for constraint in &constraints {
                null_solver.assert(constraint);
            }
            null_solver.assert(&parents.rows[0].present);
            null_solver.assert(parents.rows[0].cols[0].val.is_null_bool());
            assert_eq!(null_solver.check(), SatResult::Unsat);
        });
    }

    #[test]
    fn encode_axioms_handles_text_foreign_key_and_empty_parent_table() {
        z3::with_z3_config(&Config::new(), || {
            let catalog = sample_catalog();
            let (mut inputs, _) = alloc_input_tables(&catalog, 1);
            inputs.insert(TableName::new("parents"), crate::sym::SymTable { rows: Vec::new() });
            let fk = Axiom::ForeignKey {
                child_table: TableName::new("children"),
                child_column: ColumnName::new("code"),
                parent_table: TableName::new("parents"),
                parent_column: ColumnName::new("code"),
            };
            let fk_constraints = encode_axioms(&[fk], &inputs).expect("FK encoding must succeed");

            let solver_non_null = Solver::new();
            for constraint in &fk_constraints {
                solver_non_null.assert(constraint);
            }
            let child_row = &inputs[&TableName::new("children")].rows[0];
            solver_non_null.assert(&child_row.present);
            solver_non_null.assert(child_row.cols[0].val.is_null_bool().not());
            assert_eq!(solver_non_null.check(), SatResult::Unsat);

            let solver_null = Solver::new();
            for constraint in &fk_constraints {
                solver_null.assert(constraint);
            }
            solver_null.assert(&child_row.present);
            solver_null.assert(child_row.cols[0].val.is_null_bool());
            assert_eq!(solver_null.check(), SatResult::Sat);
        });
    }

    #[test]
    fn keys_collide_and_untyped_null_projection_respect_nulls_distinct() {
        z3::with_z3_config(&Config::new(), || {
            let catalog = sample_catalog();
            let (inputs, _) = alloc_input_tables(&catalog, 2);
            let plan = RelationalExpression::Project {
                input: Box::new(RelationalExpression::Scan {
                    table: TableName::new("parents"),
                    alias: None,
                }),
                items: vec![ProjectionItem {
                    expr: ScalarExpression::Literal(Literal::Null),
                    alias: ColumnName::new("k"),
                }],
            };
            let domain = TextDomain::from_plan(&plan);
            let out = encode_rel(&plan, &inputs, &domain).expect("project must encode");
            let cols = [ColumnName::new("k")];

            let not_distinct =
                keys_collide(&out.rows[0], &out.rows[1], &cols, false).expect("collide");
            let s1 = Solver::new();
            s1.assert(not_distinct.not());
            assert_eq!(s1.check(), SatResult::Unsat);

            let distinct = keys_collide(&out.rows[0], &out.rows[1], &cols, true).expect("collide");
            let s2 = Solver::new();
            s2.assert(&distinct);
            assert_eq!(s2.check(), SatResult::Unsat);
        });
    }
}

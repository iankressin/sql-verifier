use std::collections::BTreeMap;

use ir::{
    Axiom, Catalog, ColumnDef, ColumnName, ColumnRef, JoinKind, ProjectionItem,
    RelationalExpression, ScalarExpression, SqlType, TableName, TableSchema,
};
use z3::ast::{Bool, Int};

use crate::error::SolverError;
use crate::logic::{eval_predicate, eval_scalar, sym_is_not_distinct_from};
use crate::sym::{SymBool, SymCol, SymInt, SymRow, SymTable, SymText, SymVal};
use crate::text_domain::TextDomain;

#[derive(Clone, Debug)]
pub(crate) enum EncodeOutcome<T> {
    Encoded(T),
    Unsupported(String),
}

struct ForeignKeyRef<'a> {
    child_table: &'a TableName,
    child_column: &'a ColumnName,
    parent_table: &'a TableName,
    parent_column: &'a ColumnName,
}

struct EncodeEnv<'a> {
    inputs: &'a BTreeMap<TableName, SymTable>,
    text_domain: &'a TextDomain,
}

struct LeftJoinContext<'a> {
    right: &'a SymTable,
    on: &'a ScalarExpression,
    text_domain: &'a TextDomain,
    right_null_cols: &'a [SymCol],
}

#[must_use]
pub(crate) fn conjunction(terms: &[Bool]) -> Bool {
    match terms {
        [] => Bool::from_bool(true),
        [only] => only.clone(),
        many => {
            let refs: Vec<&Bool> = many.iter().collect();
            Bool::and(&refs)
        }
    }
}

#[must_use]
pub(crate) fn disjunction(terms: &[Bool]) -> Bool {
    match terms {
        [] => Bool::from_bool(false),
        [only] => only.clone(),
        many => {
            let refs: Vec<&Bool> = many.iter().collect();
            Bool::or(&refs)
        }
    }
}

#[must_use]
pub(crate) fn alloc_input_tables(
    catalog: &Catalog,
    bound: usize,
) -> (BTreeMap<TableName, SymTable>, Vec<Bool>) {
    let mut tables = BTreeMap::new();
    let mut constraints = Vec::new();
    for (table_name, schema) in &catalog.tables {
        let sym_table = alloc_table(table_name, schema, bound, &mut constraints);
        tables.insert(table_name.clone(), sym_table);
    }
    (tables, constraints)
}

fn alloc_table(
    table_name: &TableName,
    schema: &TableSchema,
    bound: usize,
    constraints: &mut Vec<Bool>,
) -> SymTable {
    let mut rows = Vec::with_capacity(bound);
    for row_idx in 0..bound {
        rows.push(alloc_row(table_name, schema, row_idx, constraints));
    }
    // Prefix-packed symmetry breaking: active rows pack to indices 0..m to avoid duplicate permutations.
    for (prev, next) in rows.iter().zip(rows.iter().skip(1)) {
        constraints.push(next.present.implies(&prev.present));
    }
    SymTable { rows }
}

fn alloc_row(
    table_name: &TableName,
    schema: &TableSchema,
    row_idx: usize,
    constraints: &mut Vec<Bool>,
) -> SymRow {
    let present = Bool::new_const(format!("t_{table_name}__r{row_idx}__present"));
    let mut cols = Vec::with_capacity(schema.columns.len());
    for col in &schema.columns {
        let sym_col = alloc_sym_col(table_name, col, row_idx);
        if !col.nullable {
            constraints.push(present.implies(sym_col.val.is_null_bool().not()));
        }
        cols.push(sym_col);
    }
    SymRow { present, cols }
}

fn alloc_sym_col(table_name: &TableName, col: &ColumnDef, row_idx: usize) -> SymCol {
    let col_name = &col.name;
    let is_null = Bool::new_const(format!("t_{table_name}__r{row_idx}__c_{col_name}__null"));
    let val_name = format!("t_{table_name}__r{row_idx}__c_{col_name}__val");
    let val = match col.ty {
        SqlType::Int => SymVal::Int(SymInt { is_null, val: Int::new_const(val_name) }),
        SqlType::Bool => SymVal::Bool(SymBool { is_null, val: Bool::new_const(val_name) }),
        SqlType::Text => SymVal::Text(SymText { is_null, val: Int::new_const(val_name) }),
    };
    SymCol { qualifier: Some(table_name.clone()), name: col.name.clone(), ty: col.ty, val }
}

pub(crate) fn encode_axioms(
    axioms: &[Axiom],
    inputs: &BTreeMap<TableName, SymTable>,
) -> Result<Vec<Bool>, SolverError> {
    let mut constraints = Vec::new();
    for axiom in axioms {
        match axiom {
            Axiom::NotNull { table, column } => {
                encode_not_null_axiom(table, column, inputs, &mut constraints)?;
            }
            Axiom::Unique { table, columns, nulls_distinct } => {
                encode_unique_axiom(table, columns, *nulls_distinct, inputs, &mut constraints)?;
            }
            Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
                let fk = ForeignKeyRef { child_table, child_column, parent_table, parent_column };
                encode_fk_axiom(&fk, inputs, &mut constraints)?;
            }
        }
    }
    Ok(constraints)
}

fn encode_not_null_axiom(
    table: &TableName,
    column: &ColumnName,
    inputs: &BTreeMap<TableName, SymTable>,
    constraints: &mut Vec<Bool>,
) -> Result<(), SolverError> {
    let sym_table = lookup_sym_table(inputs, table)?;
    let col_ref = ColumnRef::qualified(table.clone(), column.clone());
    for row in &sym_table.rows {
        let sym_col = row.resolve(&col_ref)?;
        constraints.push(row.present.implies(sym_col.val.is_null_bool().not()));
    }
    Ok(())
}

fn encode_unique_axiom(
    table: &TableName,
    columns: &[ColumnName],
    nulls_distinct: bool,
    inputs: &BTreeMap<TableName, SymTable>,
    constraints: &mut Vec<Bool>,
) -> Result<(), SolverError> {
    let sym_table = lookup_sym_table(inputs, table)?;
    for (i, row_i) in sym_table.rows.iter().enumerate() {
        for row_j in sym_table.rows.iter().skip(i + 1) {
            let both_present = Bool::and(&[&row_i.present, &row_j.present]);
            let collide = keys_collide(row_i, row_j, columns, nulls_distinct)?;
            constraints.push(both_present.implies(collide.not()));
        }
    }
    Ok(())
}

fn encode_fk_axiom(
    fk: &ForeignKeyRef<'_>,
    inputs: &BTreeMap<TableName, SymTable>,
    constraints: &mut Vec<Bool>,
) -> Result<(), SolverError> {
    let child = lookup_sym_table(inputs, fk.child_table)?;
    let parent = lookup_sym_table(inputs, fk.parent_table)?;
    let child_ref = ColumnRef::qualified(fk.child_table.clone(), fk.child_column.clone());
    let parent_ref = ColumnRef::qualified(fk.parent_table.clone(), fk.parent_column.clone());
    for c_row in &child.rows {
        let c_col = c_row.resolve(&child_ref)?;
        let mut parent_matches = Vec::with_capacity(parent.rows.len());
        for p_row in &parent.rows {
            let p_col = p_row.resolve(&parent_ref)?;
            let vals_eq = sym_values_equal(&c_col.val, &p_col.val)?;
            parent_matches.push(Bool::and(&[
                &p_row.present,
                &p_col.val.is_null_bool().not(),
                &vals_eq,
            ]));
        }
        let any_parent = disjunction(&parent_matches);
        // SQL FOREIGN KEY constraints are vacuously satisfied when the child column is NULL.
        let child_active_non_null = Bool::and(&[&c_row.present, &c_col.val.is_null_bool().not()]);
        constraints.push(child_active_non_null.implies(&any_parent));
    }
    Ok(())
}

pub(crate) fn keys_collide(
    row_a: &SymRow,
    row_b: &SymRow,
    columns: &[ColumnName],
    nulls_distinct: bool,
) -> Result<Bool, SolverError> {
    let mut terms = Vec::with_capacity(columns.len());
    for column in columns {
        let col_ref = ColumnRef::unqualified(column.clone());
        let col_a = row_a.resolve(&col_ref)?;
        let col_b = row_b.resolve(&col_ref)?;
        // SQL UNIQUE NULLS DISTINCT prevents collision when any key column is NULL;
        // NULLS NOT DISTINCT compares each key column via IS NOT DISTINCT FROM.
        let col_collides = if nulls_distinct {
            sym_non_null_equal(&col_a.val, &col_b.val)?
        } else {
            sym_is_not_distinct_from(&col_a.val, &col_b.val)?
        };
        terms.push(col_collides);
    }
    Ok(conjunction(&terms))
}

fn sym_non_null_equal(a: &SymVal, b: &SymVal) -> Result<Bool, SolverError> {
    match (a, b) {
        (SymVal::Int(left), SymVal::Int(right)) => {
            Ok(Bool::and(&[&left.is_null.not(), &right.is_null.not(), &left.val.eq(&right.val)]))
        }
        (SymVal::Bool(left), SymVal::Bool(right)) => {
            Ok(Bool::and(&[&left.is_null.not(), &right.is_null.not(), &left.val.eq(&right.val)]))
        }
        (SymVal::Text(left), SymVal::Text(right)) => {
            Ok(Bool::and(&[&left.is_null.not(), &right.is_null.not(), &left.val.eq(&right.val)]))
        }
        (
            SymVal::UntypedNull,
            SymVal::UntypedNull | SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_),
        )
        | (SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_), SymVal::UntypedNull) => {
            Ok(Bool::from_bool(false))
        }
        (SymVal::Int(_), SymVal::Bool(_) | SymVal::Text(_))
        | (SymVal::Bool(_), SymVal::Int(_) | SymVal::Text(_))
        | (SymVal::Text(_), SymVal::Int(_) | SymVal::Bool(_)) => Err(SolverError::TypeMismatch {
            expected: a.type_name().to_owned(),
            actual: b.type_name().to_owned(),
        }),
    }
}

fn sym_values_equal(a: &SymVal, b: &SymVal) -> Result<Bool, SolverError> {
    match (a, b) {
        (SymVal::Int(left), SymVal::Int(right)) => Ok(left.val.eq(&right.val)),
        (SymVal::Bool(left), SymVal::Bool(right)) => Ok(left.val.eq(&right.val)),
        (SymVal::Text(left), SymVal::Text(right)) => Ok(left.val.eq(&right.val)),
        (
            SymVal::UntypedNull,
            SymVal::UntypedNull | SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_),
        )
        | (SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_), SymVal::UntypedNull) => {
            Ok(Bool::from_bool(false))
        }
        (SymVal::Int(_), SymVal::Bool(_) | SymVal::Text(_))
        | (SymVal::Bool(_), SymVal::Int(_) | SymVal::Text(_))
        | (SymVal::Text(_), SymVal::Int(_) | SymVal::Bool(_)) => Err(SolverError::TypeMismatch {
            expected: a.type_name().to_owned(),
            actual: b.type_name().to_owned(),
        }),
    }
}

pub(crate) fn encode_rel(
    plan: &RelationalExpression,
    inputs: &BTreeMap<TableName, SymTable>,
    text_domain: &TextDomain,
) -> Result<EncodeOutcome<SymTable>, SolverError> {
    let env = EncodeEnv { inputs, text_domain };
    encode_rel_with_env(plan, &env)
}

fn encode_rel_with_env(
    plan: &RelationalExpression,
    env: &EncodeEnv<'_>,
) -> Result<EncodeOutcome<SymTable>, SolverError> {
    match plan {
        RelationalExpression::Scan { table, alias } => {
            Ok(EncodeOutcome::Encoded(encode_scan(table, alias.as_ref(), env.inputs)?))
        }
        RelationalExpression::Filter { input, predicate } => {
            let input_table = match encode_rel_with_env(input, env)? {
                EncodeOutcome::Encoded(table) => table,
                EncodeOutcome::Unsupported(reason) => {
                    return Ok(EncodeOutcome::Unsupported(reason));
                }
            };
            Ok(EncodeOutcome::Encoded(encode_filter(input_table, predicate, env.text_domain)?))
        }
        RelationalExpression::Project { input, items } => {
            let input_table = match encode_rel_with_env(input, env)? {
                EncodeOutcome::Encoded(table) => table,
                EncodeOutcome::Unsupported(reason) => {
                    return Ok(EncodeOutcome::Unsupported(reason));
                }
            };
            Ok(EncodeOutcome::Encoded(encode_project(input_table, items, env.text_domain)?))
        }
        RelationalExpression::Join { kind, left, right, on } => {
            encode_join(*kind, left, right, on, env)
        }
        RelationalExpression::Aggregate { .. } => Ok(EncodeOutcome::Unsupported(String::from(
            "Aggregate encoding is not yet implemented",
        ))),
        RelationalExpression::Distinct { .. } => {
            Ok(EncodeOutcome::Unsupported(String::from("Distinct encoding is not yet implemented")))
        }
    }
}

fn encode_join(
    kind: JoinKind,
    left: &RelationalExpression,
    right: &RelationalExpression,
    on: &ScalarExpression,
    env: &EncodeEnv<'_>,
) -> Result<EncodeOutcome<SymTable>, SolverError> {
    let left_table = match encode_rel_with_env(left, env)? {
        EncodeOutcome::Encoded(table) => table,
        EncodeOutcome::Unsupported(reason) => return Ok(EncodeOutcome::Unsupported(reason)),
    };
    let right_table = match encode_rel_with_env(right, env)? {
        EncodeOutcome::Encoded(table) => table,
        EncodeOutcome::Unsupported(reason) => return Ok(EncodeOutcome::Unsupported(reason)),
    };
    let joined = match kind {
        JoinKind::Inner => encode_inner_join(&left_table, &right_table, on, env.text_domain)?,
        JoinKind::Left => encode_left_join(&left_table, &right_table, on, env.text_domain)?,
    };
    Ok(EncodeOutcome::Encoded(joined))
}

fn encode_scan(
    table: &TableName,
    alias: Option<&TableName>,
    inputs: &BTreeMap<TableName, SymTable>,
) -> Result<SymTable, SolverError> {
    let base = lookup_sym_table(inputs, table)?;
    let qualifier = alias.cloned().unwrap_or_else(|| table.clone());
    let rows = base
        .rows
        .iter()
        .map(|row| {
            let cols = row
                .cols
                .iter()
                .map(|col| SymCol {
                    qualifier: Some(qualifier.clone()),
                    name: col.name.clone(),
                    ty: col.ty,
                    val: col.val.clone(),
                })
                .collect();
            SymRow { present: row.present.clone(), cols }
        })
        .collect();
    Ok(SymTable { rows })
}

fn encode_filter(
    input: SymTable,
    predicate: &ScalarExpression,
    text_domain: &TextDomain,
) -> Result<SymTable, SolverError> {
    let mut rows = Vec::with_capacity(input.rows.len());
    for row in input.rows {
        let pred = eval_predicate(predicate, &row, text_domain)?;
        let present = Bool::and(&[&row.present, &pred]);
        rows.push(SymRow { present, cols: row.cols });
    }
    Ok(SymTable { rows })
}

fn encode_project(
    input: SymTable,
    items: &[ProjectionItem],
    text_domain: &TextDomain,
) -> Result<SymTable, SolverError> {
    let mut rows = Vec::with_capacity(input.rows.len());
    for row in input.rows {
        let mut cols = Vec::with_capacity(items.len());
        for item in items {
            let raw_val = eval_scalar(&item.expr, &row, text_domain)?;
            let (ty, val) = normalize_projected_val(raw_val);
            cols.push(SymCol { qualifier: None, name: item.alias.clone(), ty, val });
        }
        rows.push(SymRow { present: row.present, cols });
    }
    Ok(SymTable { rows })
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

fn encode_inner_join(
    left: &SymTable,
    right: &SymTable,
    on: &ScalarExpression,
    text_domain: &TextDomain,
) -> Result<SymTable, SolverError> {
    let mut rows = Vec::with_capacity(left.rows.len().saturating_mul(right.rows.len()));
    for l_row in &left.rows {
        for r_row in &right.rows {
            let cols = combine_cols(&l_row.cols, &r_row.cols);
            let probe = SymRow { present: Bool::from_bool(true), cols };
            let cond = eval_predicate(on, &probe, text_domain)?;
            let present = Bool::and(&[&l_row.present, &r_row.present, &cond]);
            rows.push(SymRow { present, cols: probe.cols });
        }
    }
    Ok(SymTable { rows })
}

fn encode_left_join(
    left: &SymTable,
    right: &SymTable,
    on: &ScalarExpression,
    text_domain: &TextDomain,
) -> Result<SymTable, SolverError> {
    let right_null_cols = right.rows.first().map_or_else(Vec::new, |r| null_padded_cols(&r.cols));
    let ctx = LeftJoinContext { right, on, text_domain, right_null_cols: &right_null_cols };
    let per_left = right.rows.len().saturating_add(1);
    let mut rows = Vec::with_capacity(left.rows.len().saturating_mul(per_left));
    for l_row in &left.rows {
        encode_left_join_row(l_row, &ctx, &mut rows)?;
    }
    Ok(SymTable { rows })
}

fn encode_left_join_row(
    l_row: &SymRow,
    ctx: &LeftJoinContext<'_>,
    out_rows: &mut Vec<SymRow>,
) -> Result<(), SolverError> {
    let mut match_conds = Vec::with_capacity(ctx.right.rows.len());
    for r_row in &ctx.right.rows {
        let cols = combine_cols(&l_row.cols, &r_row.cols);
        let probe = SymRow { present: Bool::from_bool(true), cols };
        let cond = eval_predicate(ctx.on, &probe, ctx.text_domain)?;
        let matched = Bool::and(&[&r_row.present, &cond]);
        match_conds.push(matched.clone());
        out_rows.push(SymRow { present: Bool::and(&[&l_row.present, &matched]), cols: probe.cols });
    }
    // LEFT JOIN emits one row with NULL-padded right columns when no right-hand row satisfies ON.
    let any_match = disjunction(&match_conds);
    let fallback_present = Bool::and(&[&l_row.present, &any_match.not()]);
    let fallback_cols = combine_cols(&l_row.cols, ctx.right_null_cols);
    out_rows.push(SymRow { present: fallback_present, cols: fallback_cols });
    Ok(())
}

fn combine_cols(left: &[SymCol], right: &[SymCol]) -> Vec<SymCol> {
    let mut cols = Vec::with_capacity(left.len().saturating_add(right.len()));
    cols.extend(left.iter().cloned());
    cols.extend(right.iter().cloned());
    cols
}

fn null_padded_cols(right_cols: &[SymCol]) -> Vec<SymCol> {
    right_cols
        .iter()
        .map(|col| SymCol {
            qualifier: col.qualifier.clone(),
            name: col.name.clone(),
            ty: col.ty,
            val: SymVal::null_of_type(col.ty),
        })
        .collect()
}

fn lookup_sym_table<'a>(
    inputs: &'a BTreeMap<TableName, SymTable>,
    table: &TableName,
) -> Result<&'a SymTable, SolverError> {
    inputs.get(table).ok_or_else(|| SolverError::UnknownTable(table.clone()))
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

    use super::{
        EncodeOutcome, alloc_input_tables, conjunction, disjunction, encode_axioms, encode_rel,
        keys_collide,
    };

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
            let EncodeOutcome::Encoded(out) =
                encode_rel(&plan, &inputs, &domain).expect("project must encode")
            else {
                panic!("expected Encoded outcome");
            };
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

            assert_eq!(conjunction(&[]).as_bool(), Some(true));
            assert_eq!(disjunction(&[]).as_bool(), Some(false));
        });
    }
}

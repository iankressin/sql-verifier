use sqlws_ir::{Axiom, Catalog, ColumnName, ColumnRef, Law, SqlType, TableName, TableSchema};
use z3::ast::{Bool, Int};

use crate::error::{Result, SolverError};
use crate::logic::{sym_is_not_distinct_from, try_and, try_or, z3_sum_ints};
use crate::sym::{Nullable, SymCol, SymInputs, SymRow, SymTable, SymText, SymVal, lookup_table};

pub(crate) fn alloc_input_tables(catalog: &Catalog, bound: usize) -> (SymInputs, Vec<Bool>) {
    let mut constraints = Vec::new();
    let mut tables = SymInputs::new();
    for (name, schema) in &catalog.tables {
        let rows: Vec<SymRow> =
            (0..bound).map(|row_idx| alloc_row(name, schema, row_idx, &mut constraints)).collect();
        // Prefix-packed symmetry breaking: active rows pack to indices 0..m to avoid duplicate permutations.
        let packed = rows.iter().zip(rows.iter().skip(1));
        constraints.extend(packed.map(|(prev, next)| next.present.implies(&prev.present)));
        tables.insert(name.clone(), SymTable { rows });
    }
    (tables, constraints)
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
        let col_prefix = format!("{row_prefix}__c_{}", col.name);
        let is_null = Bool::new_const(format!("{col_prefix}__null"));
        let val_name = format!("{col_prefix}__val");
        let val = match col.ty {
            SqlType::Int => SymVal::Int(Nullable { is_null, val: Int::new_const(val_name) }),
            SqlType::Bool => SymVal::Bool(Nullable { is_null, val: Bool::new_const(val_name) }),
            SqlType::Text => SymVal::Text(SymText { is_null, val: Int::new_const(val_name) }),
        };
        if !col.nullable {
            constraints.push(present.implies(val.is_null_bool().not()));
        }
        let (qualifier, name) = (Some(table_name.clone()), col.name.clone());
        cols.push(SymCol { qualifier, name, ty: col.ty, val });
    }
    SymRow { present, cols }
}

pub(crate) fn encode_axioms(axioms: &[Axiom], inputs: &SymInputs) -> Result<Vec<Bool>> {
    let per_axiom = axioms.iter().map(|axiom| encode_axiom(axiom, inputs));
    Ok(per_axiom.collect::<Result<Vec<_>>>()?.concat())
}

fn encode_axiom(axiom: &Axiom, inputs: &SymInputs) -> Result<Vec<Bool>> {
    match axiom {
        Axiom::NotNull { table, column } => {
            let rows = &lookup_table(inputs, table)?.rows;
            let col_ref = ColumnRef::qualified(table.clone(), column.clone());
            rows.iter()
                .map(|row| {
                    let is_null = row.resolve(&col_ref)?.val.is_null_bool();
                    Ok(row.present.implies(is_null.not()))
                })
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
) -> Result<Bool> {
    let child_val = &child_row.resolve(child_ref)?.val;
    let any_parent = try_or(parent.rows.iter().map(|parent_row| {
        let parent_val = &parent_row.resolve(parent_ref)?.val;
        let vals_eq = match child_val.typed_pair(parent_val)? {
            Some([child, parent]) => child.val.eq(&parent.val),
            None => Bool::from_bool(false),
        };
        Ok(Bool::and(&[&parent_row.present, &parent_val.is_null_bool().not(), &vals_eq]))
    }))?;
    // SQL FOREIGN KEY constraints are vacuously satisfied when the child column is NULL.
    let child_active_non_null = Bool::and(&[&child_row.present, &child_val.is_null_bool().not()]);
    Ok(child_active_non_null.implies(&any_parent))
}

fn keys_collide(
    row_a: &SymRow,
    row_b: &SymRow,
    columns: &[ColumnName],
    nulls_distinct: bool,
) -> Result<Bool> {
    try_and(columns.iter().map(|column| {
        let col_ref = ColumnRef::unqualified(column.clone());
        let (val_a, val_b) = (&row_a.resolve(&col_ref)?.val, &row_b.resolve(&col_ref)?.val);
        // SQL UNIQUE NULLS DISTINCT prevents collision when any key column is NULL;
        // NULLS NOT DISTINCT compares each key column via IS NOT DISTINCT FROM.
        if !nulls_distinct {
            return sym_is_not_distinct_from(val_a, val_b);
        }
        let Some([left, right]) = val_a.typed_pair(val_b)? else {
            return Ok(Bool::from_bool(false));
        };
        Ok(Bool::and(&[&left.is_null.not(), &right.is_null.not(), &left.val.eq(&right.val)]))
    }))
}

pub(crate) fn encode_law_violation(
    law: &Law,
    inputs: &SymInputs,
    output: &SymTable,
) -> Result<Bool> {
    match law {
        Law::NotNull { column } => {
            let col_ref = ColumnRef::unqualified(column.clone());
            try_or(output.rows.iter().map(|row| {
                let is_null = row.resolve(&col_ref)?.val.is_null_bool();
                Ok(Bool::and(&[&row.present, &is_null]))
            }))
        }
        Law::Unique { columns, nulls_distinct } => {
            try_or(output.row_pairs().map(|(row_a, row_b)| {
                let collide = keys_collide(row_a, row_b, columns, *nulls_distinct)?;
                Ok(Bool::and(&[&row_a.present, &row_b.present, &collide]))
            }))
        }
        Law::PreservesSum { input_table, input_column, output_column } => {
            let in_total = coalesced_sum(lookup_table(inputs, input_table)?, input_column)?;
            let out_total = coalesced_sum(output, output_column)?;
            Ok(in_total.eq(&out_total).not())
        }
    }
}

// SQL SUM ignores NULLs; PreservesSum compares COALESCE(SUM(col), 0) across input and output.
fn coalesced_sum(table: &SymTable, column: &ColumnName) -> Result<Int> {
    let col_ref = ColumnRef::unqualified(column.clone());
    let zero = Int::from_i64(0);
    let mut terms = Vec::with_capacity(table.rows.len());
    for row in &table.rows {
        let sym_int = match &row.resolve(&col_ref)?.val {
            SymVal::Int(sym_int) => sym_int,
            val @ (SymVal::Bool(_) | SymVal::Text(_) | SymVal::UntypedNull) => {
                return Err(SolverError::type_mismatch("INT", val.type_name()));
            }
        };
        let active = Bool::and(&[&row.present, &sym_int.is_null.not()]);
        terms.push(active.ite(&sym_int.val, &zero));
    }
    Ok(z3_sum_ints(&terms))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sqlws_ir::{
        Axiom, Catalog, ColumnDef, ColumnName, Literal, ProjectionItem, RelationalExpression,
        ScalarExpression, SqlType, TableName, TableSchema,
    };
    use z3::{Config, SatResult, Solver};

    use crate::text_domain::TextDomain;

    use crate::relational::encode_rel;

    use super::{alloc_input_tables, encode_axioms, keys_collide};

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

#[cfg(test)]
mod law_tests {
    use std::collections::BTreeMap;

    use sqlws_ir::{ColumnName, Law, SqlType, TableName};
    use z3::ast::{Bool, Int};
    use z3::{Config, SatResult, Solver};

    use crate::error::SolverError;
    use crate::sym::{SymCol, SymInt, SymRow, SymTable, SymText, SymVal};

    use super::encode_law_violation;

    fn int_row(present: bool, name: &str, value: Option<i64>) -> SymRow {
        let sym_int = match value {
            Some(v) => SymInt { is_null: Bool::from_bool(false), val: Int::from_i64(v) },
            None => SymInt::null(),
        };
        SymRow {
            present: Bool::from_bool(present),
            cols: vec![SymCol {
                qualifier: None,
                name: ColumnName::new(name),
                ty: SqlType::Int,
                val: SymVal::Int(sym_int),
            }],
        }
    }

    fn preserves_sum_law() -> Law {
        Law::PreservesSum {
            input_table: TableName::new("orders"),
            input_column: ColumnName::new("amount"),
            output_column: ColumnName::new("amount"),
        }
    }

    fn is_sat(formula: &Bool) -> bool {
        let solver = Solver::new();
        solver.assert(formula);
        solver.check() == SatResult::Sat
    }

    #[test]
    fn empty_tables_satisfy_not_null_unique_and_preserves_sum() {
        z3::with_z3_config(&Config::new(), || {
            let empty = SymTable { rows: Vec::new() };
            let mut inputs = BTreeMap::new();
            inputs.insert(TableName::new("orders"), empty.clone());

            let not_null = encode_law_violation(
                &Law::NotNull { column: ColumnName::new("id") },
                &inputs,
                &empty,
            )
            .expect("NotNull must encode");
            assert!(!is_sat(&not_null));

            let unique = encode_law_violation(
                &Law::Unique { columns: vec![ColumnName::new("id")], nulls_distinct: false },
                &inputs,
                &empty,
            )
            .expect("Unique must encode");
            assert!(!is_sat(&unique));

            let preserves_sum = encode_law_violation(&preserves_sum_law(), &inputs, &empty)
                .expect("PreservesSum must encode");
            assert!(!is_sat(&preserves_sum));
        });
    }

    #[test]
    fn preserves_sum_handles_nulls_and_detects_mismatches() {
        z3::with_z3_config(&Config::new(), || {
            let mut inputs = BTreeMap::new();
            inputs.insert(
                TableName::new("orders"),
                SymTable {
                    rows: vec![
                        int_row(true, "amount", Some(10)),
                        int_row(true, "amount", None),
                        int_row(false, "amount", Some(99)),
                    ],
                },
            );

            let matching_output = SymTable {
                rows: vec![int_row(true, "amount", Some(4)), int_row(true, "amount", Some(6))],
            };
            let ok_violation =
                encode_law_violation(&preserves_sum_law(), &inputs, &matching_output)
                    .expect("matching PreservesSum must encode");
            assert!(!is_sat(&ok_violation));

            let all_null_input = BTreeMap::from([(
                TableName::new("orders"),
                SymTable { rows: vec![int_row(true, "amount", None)] },
            )]);
            let empty_output = SymTable { rows: Vec::new() };
            let null_vs_empty =
                encode_law_violation(&preserves_sum_law(), &all_null_input, &empty_output)
                    .expect("all-null vs empty PreservesSum must encode");
            assert!(!is_sat(&null_vs_empty));

            let mismatched_output = SymTable { rows: vec![int_row(true, "amount", Some(9))] };
            let bad_violation =
                encode_law_violation(&preserves_sum_law(), &inputs, &mismatched_output)
                    .expect("mismatched PreservesSum must encode");
            assert!(is_sat(&bad_violation));
        });
    }

    #[test]
    fn preserves_sum_rejects_unknown_table_and_non_int_column() {
        z3::with_z3_config(&Config::new(), || {
            let empty_inputs = BTreeMap::new();
            let empty_out = SymTable { rows: Vec::new() };
            assert_eq!(
                encode_law_violation(&preserves_sum_law(), &empty_inputs, &empty_out),
                Err(SolverError::UnknownTable(TableName::new("orders")))
            );

            let text_table = SymTable {
                rows: vec![SymRow {
                    present: Bool::from_bool(true),
                    cols: vec![SymCol {
                        qualifier: None,
                        name: ColumnName::new("amount"),
                        ty: SqlType::Text,
                        val: SymVal::Text(SymText::null()),
                    }],
                }],
            };
            let inputs = BTreeMap::from([(TableName::new("orders"), text_table)]);
            assert_eq!(
                encode_law_violation(&preserves_sum_law(), &inputs, &empty_out),
                Err(SolverError::TypeMismatch {
                    expected: String::from("INT"),
                    actual: String::from("TEXT"),
                })
            );
        });
    }

    #[test]
    fn preserves_sum_rejects_untyped_null_column() {
        z3::with_z3_config(&Config::new(), || {
            let untyped_null_table = SymTable {
                rows: vec![SymRow {
                    present: Bool::from_bool(true),
                    cols: vec![SymCol {
                        qualifier: None,
                        name: ColumnName::new("amount"),
                        ty: SqlType::Int,
                        val: SymVal::UntypedNull,
                    }],
                }],
            };
            let int_inputs = BTreeMap::from([(
                TableName::new("orders"),
                SymTable { rows: vec![int_row(true, "amount", Some(1))] },
            )]);
            assert_eq!(
                encode_law_violation(&preserves_sum_law(), &int_inputs, &untyped_null_table),
                Err(SolverError::TypeMismatch {
                    expected: String::from("INT"),
                    actual: String::from("NULL"),
                })
            );

            let null_inputs = BTreeMap::from([(TableName::new("orders"), untyped_null_table)]);
            let empty_output = SymTable { rows: Vec::new() };
            assert_eq!(
                encode_law_violation(&preserves_sum_law(), &null_inputs, &empty_output),
                Err(SolverError::TypeMismatch {
                    expected: String::from("INT"),
                    actual: String::from("NULL"),
                })
            );
        });
    }
}

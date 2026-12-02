use std::collections::BTreeMap;

use ir::{ColumnName, ColumnRef, Law, TableName};
use z3::ast::{Bool, Int};

use crate::encode::keys_collide;
use crate::error::SolverError;
use crate::logic::{z3_or, z3_sum_ints};
use crate::sym::{SymTable, SymVal};

pub(crate) fn encode_law_violation(
    law: &Law,
    inputs: &BTreeMap<TableName, SymTable>,
    output: &SymTable,
) -> Result<Bool, SolverError> {
    match law {
        Law::NotNull { column } => encode_not_null_violation(output, column),
        Law::Unique { columns, nulls_distinct } => {
            encode_unique_violation(output, columns, *nulls_distinct)
        }
        Law::PreservesSum { input_table, input_column, output_column } => {
            encode_preserves_sum_violation(inputs, output, input_table, input_column, output_column)
        }
    }
}

fn encode_not_null_violation(output: &SymTable, column: &ColumnName) -> Result<Bool, SolverError> {
    let col_ref = ColumnRef::unqualified(column.clone());
    let mut terms = Vec::with_capacity(output.rows.len());
    for row in &output.rows {
        let sym_col = row.resolve(&col_ref)?;
        terms.push(Bool::and(&[&row.present, &sym_col.val.is_null_bool()]));
    }
    Ok(z3_or(&terms))
}

fn encode_unique_violation(
    output: &SymTable,
    columns: &[ColumnName],
    nulls_distinct: bool,
) -> Result<Bool, SolverError> {
    let mut terms = Vec::new();
    for (i, row_i) in output.rows.iter().enumerate() {
        for row_j in output.rows.iter().skip(i + 1) {
            let collide = keys_collide(row_i, row_j, columns, nulls_distinct)?;
            terms.push(Bool::and(&[&row_i.present, &row_j.present, &collide]));
        }
    }
    Ok(z3_or(&terms))
}

fn encode_preserves_sum_violation(
    inputs: &BTreeMap<TableName, SymTable>,
    output: &SymTable,
    input_table: &TableName,
    input_column: &ColumnName,
    output_column: &ColumnName,
) -> Result<Bool, SolverError> {
    let in_table =
        inputs.get(input_table).ok_or_else(|| SolverError::UnknownTable(input_table.clone()))?;
    let in_total = coalesced_table_sum(in_table, input_column)?;
    let out_total = coalesced_table_sum(output, output_column)?;
    Ok(in_total.eq(&out_total).not())
}

fn coalesced_table_sum(table: &SymTable, column: &ColumnName) -> Result<Int, SolverError> {
    let col_ref = ColumnRef::unqualified(column.clone());
    let zero = Int::from_i64(0);
    let mut terms = Vec::with_capacity(table.rows.len());
    // SQL SUM ignores NULLs; PreservesSum compares COALESCE(SUM(col), 0) across input and output.
    for row in &table.rows {
        let sym_col = row.resolve(&col_ref)?;
        match &sym_col.val {
            SymVal::Int(sym_int) => {
                let active = Bool::and(&[&row.present, &sym_int.is_null.not()]);
                terms.push(active.ite(&sym_int.val, &zero));
            }
            SymVal::Bool(_) | SymVal::Text(_) | SymVal::UntypedNull => {
                return Err(SolverError::TypeMismatch {
                    expected: String::from("INT"),
                    actual: sym_col.val.type_name().to_owned(),
                });
            }
        }
    }
    Ok(z3_sum_ints(&terms))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ir::{ColumnName, Law, SqlType, TableName};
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
}

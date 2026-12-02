use ir::{ColumnName, ColumnRef, Law};
use z3::ast::Bool;

use crate::encode::{disjunction, keys_collide};
use crate::error::SolverError;
use crate::sym::SymTable;

pub(crate) fn encode_law_violation(
    law: &Law,
    output: &SymTable,
) -> Result<Result<Bool, String>, SolverError> {
    match law {
        Law::NotNull { column } => encode_not_null_violation(output, column).map(Ok),
        Law::Unique { columns, nulls_distinct } => {
            encode_unique_violation(output, columns, *nulls_distinct).map(Ok)
        }
        Law::PreservesSum { .. } => {
            Ok(Err(String::from("PreservesSum encoding is not yet implemented")))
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
    Ok(disjunction(&terms))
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
    Ok(disjunction(&terms))
}

#[cfg(test)]
mod tests {
    use ir::{ColumnName, Law, TableName};
    use z3::{Config, SatResult, Solver};

    use crate::sym::SymTable;

    use super::encode_law_violation;

    #[test]
    fn empty_output_table_cannot_violate_not_null_or_unique() {
        z3::with_z3_config(&Config::new(), || {
            let empty = SymTable { rows: Vec::new() };

            let not_null =
                encode_law_violation(&Law::NotNull { column: ColumnName::new("id") }, &empty)
                    .expect("NotNull must encode")
                    .expect("NotNull is supported");
            let s1 = Solver::new();
            s1.assert(&not_null);
            assert_eq!(s1.check(), SatResult::Unsat);

            let unique = encode_law_violation(
                &Law::Unique { columns: vec![ColumnName::new("id")], nulls_distinct: false },
                &empty,
            )
            .expect("Unique must encode")
            .expect("Unique is supported");
            let s2 = Solver::new();
            s2.assert(&unique);
            assert_eq!(s2.check(), SatResult::Unsat);

            let preserves_sum = encode_law_violation(
                &Law::PreservesSum {
                    input_table: TableName::new("orders"),
                    input_column: ColumnName::new("amount"),
                    output_column: ColumnName::new("amount"),
                },
                &empty,
            )
            .expect("PreservesSum must not fail with SolverError");
            assert!(preserves_sum.is_err());
        });
    }
}

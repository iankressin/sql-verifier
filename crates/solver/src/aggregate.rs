use ir::{AggOp, AggregateExpression, ColumnRef, SqlType};
use z3::ast::{Bool, Int};

use crate::error::SolverError;
use crate::logic::{sym_is_not_distinct_from, z3_and, z3_or, z3_sum_ints};
use crate::sym::{SymCol, SymInt, SymRow, SymTable, SymVal};

pub(crate) fn encode_distinct(input: &SymTable) -> Result<SymTable, SolverError> {
    let mut rows = Vec::with_capacity(input.rows.len());
    for (idx, row_i) in input.rows.iter().enumerate() {
        let prior = input.rows.get(..idx).unwrap_or_default();
        let mut not_duplicate_terms = Vec::with_capacity(prior.len());
        for row_j in prior {
            // SQL DISTINCT compares tuples via IS NOT DISTINCT FROM so NULLs deduplicate together.
            let dup_ij = Bool::and(&[&row_j.present, &rows_not_distinct(row_j, row_i)?]);
            not_duplicate_terms.push(dup_ij.not());
        }
        let is_first = z3_and(&not_duplicate_terms);
        let present = Bool::and(&[&row_i.present, &is_first]);
        rows.push(SymRow { present, cols: row_i.cols.clone() });
    }
    Ok(SymTable { rows })
}

pub(crate) fn encode_aggregate(
    input: &SymTable,
    group_by: &[ColumnRef],
    aggregates: &[AggregateExpression],
) -> Result<SymTable, SolverError> {
    if group_by.is_empty() {
        return encode_ungrouped_aggregate(input, aggregates);
    }
    encode_grouped_aggregate(input, group_by, aggregates)
}

fn encode_ungrouped_aggregate(
    input: &SymTable,
    aggregates: &[AggregateExpression],
) -> Result<SymTable, SolverError> {
    // SQL ungrouped aggregation always emits one row even when the input relation is empty.
    let members: Vec<Bool> = input.rows.iter().map(|row| row.present.clone()).collect();
    let cols = eval_aggregates(&input.rows, &members, aggregates)?;
    Ok(SymTable { rows: vec![SymRow { present: Bool::from_bool(true), cols }] })
}

fn encode_grouped_aggregate(
    input: &SymTable,
    group_by: &[ColumnRef],
    aggregates: &[AggregateExpression],
) -> Result<SymTable, SolverError> {
    if input.rows.is_empty() {
        return Ok(SymTable { rows: Vec::new() });
    }
    let mut rows = Vec::with_capacity(input.rows.len());
    for (idx, row_i) in input.rows.iter().enumerate() {
        let prior = input.rows.get(..idx).unwrap_or_default();
        let is_first = is_first_group_representative(prior, row_i, group_by)?;
        let present = Bool::and(&[&row_i.present, &is_first]);
        let tail = input.rows.get(idx..).unwrap_or_default();
        let members = group_membership_mask(row_i, tail, group_by)?;
        let cols = build_group_output_cols(row_i, group_by, tail, &members, aggregates)?;
        rows.push(SymRow { present, cols });
    }
    Ok(SymTable { rows })
}

fn is_first_group_representative(
    prior: &[SymRow],
    row_i: &SymRow,
    group_by: &[ColumnRef],
) -> Result<Bool, SolverError> {
    let mut not_prior_match = Vec::with_capacity(prior.len());
    for row_j in prior {
        let same_group = group_keys_match(row_j, row_i, group_by)?;
        let dup = Bool::and(&[&row_j.present, &same_group]);
        not_prior_match.push(dup.not());
    }
    Ok(z3_and(&not_prior_match))
}

fn group_membership_mask(
    rep: &SymRow,
    tail: &[SymRow],
    group_by: &[ColumnRef],
) -> Result<Vec<Bool>, SolverError> {
    let mut members = Vec::with_capacity(tail.len());
    members.push(rep.present.clone());
    for row_k in tail.iter().skip(1) {
        let same_group = group_keys_match(row_k, rep, group_by)?;
        members.push(Bool::and(&[&row_k.present, &same_group]));
    }
    Ok(members)
}

fn build_group_output_cols(
    rep: &SymRow,
    group_by: &[ColumnRef],
    tail: &[SymRow],
    members: &[Bool],
    aggregates: &[AggregateExpression],
) -> Result<Vec<SymCol>, SolverError> {
    let mut cols = Vec::with_capacity(group_by.len().saturating_add(aggregates.len()));
    for col_ref in group_by {
        cols.push(rep.resolve(col_ref)?.clone());
    }
    cols.extend(eval_aggregates(tail, members, aggregates)?);
    Ok(cols)
}

fn rows_not_distinct(left: &SymRow, right: &SymRow) -> Result<Bool, SolverError> {
    if left.cols.len() != right.cols.len() {
        return Err(SolverError::TypeMismatch {
            expected: format!("{} columns", left.cols.len()),
            actual: format!("{} columns", right.cols.len()),
        });
    }
    let mut terms = Vec::with_capacity(left.cols.len());
    for (left_col, right_col) in left.cols.iter().zip(&right.cols) {
        terms.push(sym_is_not_distinct_from(&left_col.val, &right_col.val)?);
    }
    Ok(z3_and(&terms))
}

fn group_keys_match(
    left: &SymRow,
    right: &SymRow,
    group_by: &[ColumnRef],
) -> Result<Bool, SolverError> {
    // SQL GROUP BY treats NULL keys as equal via IS NOT DISTINCT FROM.
    let mut terms = Vec::with_capacity(group_by.len());
    for col_ref in group_by {
        let left_col = left.resolve(col_ref)?;
        let right_col = right.resolve(col_ref)?;
        terms.push(sym_is_not_distinct_from(&left_col.val, &right_col.val)?);
    }
    Ok(z3_and(&terms))
}

fn eval_aggregates(
    rows: &[SymRow],
    members: &[Bool],
    aggregates: &[AggregateExpression],
) -> Result<Vec<SymCol>, SolverError> {
    let mut cols = Vec::with_capacity(aggregates.len());
    for agg in aggregates {
        let sym_int = eval_aggregate_op(rows, members, &agg.op)?;
        cols.push(SymCol {
            qualifier: None,
            name: agg.alias.clone(),
            ty: SqlType::Int,
            val: SymVal::Int(sym_int),
        });
    }
    Ok(cols)
}

fn eval_aggregate_op(rows: &[SymRow], members: &[Bool], op: &AggOp) -> Result<SymInt, SolverError> {
    match op {
        AggOp::CountStar => Ok(eval_count_star(members)),
        AggOp::CountColumn(col_ref) => eval_count_column(rows, members, col_ref),
        AggOp::Sum(col_ref) => eval_sum(rows, members, col_ref),
    }
}

fn eval_count_star(members: &[Bool]) -> SymInt {
    let zero = Int::from_i64(0);
    let one = Int::from_i64(1);
    let terms: Vec<Int> = members.iter().map(|member| member.ite(&one, &zero)).collect();
    SymInt { is_null: Bool::from_bool(false), val: z3_sum_ints(&terms) }
}

fn eval_count_column(
    rows: &[SymRow],
    members: &[Bool],
    col_ref: &ColumnRef,
) -> Result<SymInt, SolverError> {
    let zero = Int::from_i64(0);
    let one = Int::from_i64(1);
    let mut terms = Vec::with_capacity(rows.len());
    for (row, member) in rows.iter().zip(members) {
        let col = row.resolve(col_ref)?;
        let active = Bool::and(&[member, &col.val.is_null_bool().not()]);
        terms.push(active.ite(&one, &zero));
    }
    Ok(SymInt { is_null: Bool::from_bool(false), val: z3_sum_ints(&terms) })
}

fn eval_sum(rows: &[SymRow], members: &[Bool], col_ref: &ColumnRef) -> Result<SymInt, SolverError> {
    let zero = Int::from_i64(0);
    let mut actives = Vec::with_capacity(rows.len());
    let mut terms = Vec::with_capacity(rows.len());
    for (row, member) in rows.iter().zip(members) {
        let col = row.resolve(col_ref)?;
        match &col.val {
            SymVal::Int(sym_int) => {
                let active = Bool::and(&[member, &sym_int.is_null.not()]);
                terms.push(active.ite(&sym_int.val, &zero));
                actives.push(active);
            }
            SymVal::UntypedNull => {}
            SymVal::Bool(_) | SymVal::Text(_) => {
                return Err(SolverError::TypeMismatch {
                    expected: String::from("INT"),
                    actual: col.val.type_name().to_owned(),
                });
            }
        }
    }
    // SQL SUM over zero non-NULL rows returns NULL, whereas COUNT returns 0.
    Ok(SymInt { is_null: z3_or(&actives).not(), val: z3_sum_ints(&terms) })
}

#[cfg(test)]
mod tests {
    use ir::{AggOp, AggregateExpression, ColumnName, ColumnRef, SqlType, TableName};
    use z3::ast::{Bool, Int};
    use z3::{Config, SatResult, Solver, with_z3_config};

    use crate::error::SolverError;
    use crate::sym::{SymBool, SymCol, SymInt, SymRow, SymTable, SymText, SymVal};

    use super::{encode_aggregate, encode_distinct};

    fn eval_bool(ast: &Bool) -> bool {
        let solver = Solver::new();
        assert_eq!(solver.check(), SatResult::Sat);
        let model = solver.get_model().expect("model must exist");
        let value = model.eval(ast, true).and_then(|v| v.as_bool()).expect("bool eval");
        let uniq = Solver::new();
        uniq.assert(if value { ast.not() } else { ast.clone() });
        assert_eq!(uniq.check(), SatResult::Unsat);
        value
    }

    fn eval_i64(ast: &Int) -> i64 {
        let solver = Solver::new();
        assert_eq!(solver.check(), SatResult::Sat);
        let model = solver.get_model().expect("model must exist");
        let value = model.eval(ast, true).and_then(|v| v.as_i64()).expect("int eval");
        let uniq = Solver::new();
        uniq.assert(ast.eq(Int::from_i64(value)).not());
        assert_eq!(uniq.check(), SatResult::Unsat);
        value
    }

    fn int_col(qualifier: Option<&str>, name: &str, value: Option<i64>) -> SymCol {
        let sym_int = match value {
            Some(v) => SymInt { is_null: Bool::from_bool(false), val: Int::from_i64(v) },
            None => SymInt::null(),
        };
        SymCol {
            qualifier: qualifier.map(TableName::new),
            name: ColumnName::new(name),
            ty: SqlType::Int,
            val: SymVal::Int(sym_int),
        }
    }

    fn bool_col(name: &str, value: bool) -> SymCol {
        SymCol {
            qualifier: None,
            name: ColumnName::new(name),
            ty: SqlType::Bool,
            val: SymVal::Bool(SymBool {
                is_null: Bool::from_bool(false),
                val: Bool::from_bool(value),
            }),
        }
    }

    fn text_col(name: &str, id: i64) -> SymCol {
        SymCol {
            qualifier: None,
            name: ColumnName::new(name),
            ty: SqlType::Text,
            val: SymVal::Text(SymText { is_null: Bool::from_bool(false), val: Int::from_i64(id) }),
        }
    }

    fn untyped_null_col(name: &str) -> SymCol {
        SymCol {
            qualifier: None,
            name: ColumnName::new(name),
            ty: SqlType::Text,
            val: SymVal::UntypedNull,
        }
    }

    fn assert_int_val(val: &SymVal, expected: Option<i64>) {
        match val {
            SymVal::Int(si) => {
                assert_eq!(eval_bool(&si.is_null), expected.is_none());
                if let Some(v) = expected {
                    assert_eq!(eval_i64(&si.val), v);
                }
            }
            SymVal::Bool(_) | SymVal::Text(_) | SymVal::UntypedNull => {
                panic!("expected SymVal::Int, got {}", val.type_name());
            }
        }
    }

    fn uref(name: &str) -> ColumnRef {
        ColumnRef::unqualified(ColumnName::new(name))
    }

    fn qref(table: &str, name: &str) -> ColumnRef {
        ColumnRef::qualified(TableName::new(table), ColumnName::new(name))
    }

    fn agg(op: AggOp, alias: &str) -> AggregateExpression {
        AggregateExpression { op, alias: ColumnName::new(alias) }
    }

    #[test]
    fn distinct_handles_empty_nulls_duplicates_and_absent_rows() {
        with_z3_config(&Config::new(), || {
            let empty = encode_distinct(&SymTable { rows: Vec::new() }).expect("empty distinct");
            assert!(empty.rows.is_empty());

            let table = SymTable {
                rows: vec![
                    SymRow {
                        present: Bool::from_bool(false),
                        cols: vec![int_col(Some("t"), "k", Some(1))],
                    },
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![int_col(Some("t"), "k", Some(1))],
                    },
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![int_col(Some("t"), "k", Some(1))],
                    },
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![int_col(Some("t"), "k", None)],
                    },
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![int_col(Some("t"), "k", None)],
                    },
                ],
            };
            let out = encode_distinct(&table).expect("distinct must encode");
            assert_eq!(out.rows.len(), 5);
            let presences: Vec<bool> = out.rows.iter().map(|r| eval_bool(&r.present)).collect();
            assert_eq!(presences, vec![false, true, false, true, false]);
            assert_eq!(out.rows[1].cols[0].qualifier, Some(TableName::new("t")));
        });
    }

    #[test]
    fn distinct_rejects_mismatched_column_counts() {
        with_z3_config(&Config::new(), || {
            let mismatched = SymTable {
                rows: vec![
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![int_col(None, "a", Some(1))],
                    },
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![int_col(None, "a", Some(1)), int_col(None, "b", Some(2))],
                    },
                ],
            };
            assert!(matches!(encode_distinct(&mismatched), Err(SolverError::TypeMismatch { .. })));
        });
    }

    #[test]
    fn ungrouped_aggregate_empty_nulls_and_untyped_null() {
        with_z3_config(&Config::new(), || {
            let aggs = vec![
                agg(AggOp::CountStar, "cnt_all"),
                agg(AggOp::CountColumn(uref("v")), "cnt_v"),
                agg(AggOp::Sum(uref("v")), "sum_v"),
            ];
            let empty_out =
                encode_aggregate(&SymTable { rows: Vec::new() }, &[], &aggs).expect("empty agg");
            assert_eq!(empty_out.rows.len(), 1);
            assert!(eval_bool(&empty_out.rows[0].present));
            assert_int_val(&empty_out.rows[0].cols[0].val, Some(0));
            assert_int_val(&empty_out.rows[0].cols[1].val, Some(0));
            assert_int_val(&empty_out.rows[0].cols[2].val, None);

            let null_table = SymTable {
                rows: vec![
                    SymRow { present: Bool::from_bool(true), cols: vec![int_col(None, "v", None)] },
                    SymRow {
                        present: Bool::from_bool(false),
                        cols: vec![int_col(None, "v", Some(99))],
                    },
                ],
            };
            let null_out = encode_aggregate(&null_table, &[], &aggs).expect("all-null agg");
            assert_eq!(null_out.rows.len(), 1);
            assert_int_val(&null_out.rows[0].cols[0].val, Some(1));
            assert_int_val(&null_out.rows[0].cols[1].val, Some(0));
            assert_int_val(&null_out.rows[0].cols[2].val, None);

            let untyped_table = SymTable {
                rows: vec![SymRow {
                    present: Bool::from_bool(true),
                    cols: vec![untyped_null_col("v")],
                }],
            };
            let untyped_out =
                encode_aggregate(&untyped_table, &[], &aggs).expect("untyped null agg");
            assert_int_val(&untyped_out.rows[0].cols[0].val, Some(1));
            assert_int_val(&untyped_out.rows[0].cols[1].val, Some(0));
            assert_int_val(&untyped_out.rows[0].cols[2].val, None);
        });
    }

    fn order_row(key: Option<i64>, amt: Option<i64>) -> SymRow {
        SymRow {
            present: Bool::from_bool(true),
            cols: vec![int_col(Some("orders"), "k", key), int_col(Some("orders"), "amt", amt)],
        }
    }

    #[test]
    fn grouped_aggregate_handles_empty_null_keys_duplicates_and_metadata() {
        with_z3_config(&Config::new(), || {
            let group_by = vec![qref("orders", "k")];
            let aggs = vec![
                agg(AggOp::CountStar, "cnt_all"),
                agg(AggOp::CountColumn(qref("orders", "amt")), "cnt_amt"),
                agg(AggOp::Sum(qref("orders", "amt")), "sum_amt"),
            ];

            let empty_out = encode_aggregate(&SymTable { rows: Vec::new() }, &group_by, &aggs)
                .expect("empty grouped agg");
            assert!(empty_out.rows.is_empty());

            let table = SymTable {
                rows: vec![
                    order_row(Some(10), Some(5)),
                    order_row(Some(10), Some(5)),
                    order_row(None, None),
                    order_row(None, Some(7)),
                ],
            };
            let out = encode_aggregate(&table, &group_by, &aggs).expect("grouped agg");
            assert_eq!(out.rows.len(), 4);
            let presences: Vec<bool> = out.rows.iter().map(|r| eval_bool(&r.present)).collect();
            assert_eq!(presences, vec![true, false, true, false]);

            let g0 = &out.rows[0];
            assert_eq!(g0.cols[0].qualifier, Some(TableName::new("orders")));
            assert_eq!(g0.cols[0].name, ColumnName::new("k"));
            assert_eq!(g0.cols[0].ty, SqlType::Int);
            assert_eq!(g0.cols[1].qualifier, None);
            assert_eq!(g0.cols[1].name, ColumnName::new("cnt_all"));
            assert_eq!(g0.cols[1].ty, SqlType::Int);
            assert_int_val(&g0.cols[0].val, Some(10));
            assert_int_val(&g0.cols[1].val, Some(2));
            assert_int_val(&g0.cols[2].val, Some(2));
            assert_int_val(&g0.cols[3].val, Some(10));

            let g2 = &out.rows[2];
            assert_int_val(&g2.cols[0].val, None);
            assert_int_val(&g2.cols[1].val, Some(2));
            assert_int_val(&g2.cols[2].val, Some(1));
            assert_int_val(&g2.cols[3].val, Some(7));
        });
    }

    #[test]
    fn group_only_aggregate_and_sum_type_mismatch() {
        with_z3_config(&Config::new(), || {
            let table = SymTable {
                rows: vec![
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![
                            int_col(Some("t"), "k", Some(1)),
                            bool_col("flag", true),
                            text_col("label", 0),
                        ],
                    },
                    SymRow {
                        present: Bool::from_bool(true),
                        cols: vec![
                            int_col(Some("t"), "k", Some(1)),
                            bool_col("flag", false),
                            text_col("label", 1),
                        ],
                    },
                ],
            };
            let group_only = encode_aggregate(&table, &[qref("t", "k")], &[])
                .expect("group-only aggregate must succeed");
            assert_eq!(group_only.rows.len(), 2);
            assert!(eval_bool(&group_only.rows[0].present));
            assert!(!eval_bool(&group_only.rows[1].present));
            assert_eq!(group_only.rows[0].cols.len(), 1);
            assert_eq!(group_only.rows[0].cols[0].qualifier, Some(TableName::new("t")));

            let bool_err = encode_aggregate(&table, &[], &[agg(AggOp::Sum(uref("flag")), "s")]);
            assert_eq!(
                bool_err.err(),
                Some(SolverError::TypeMismatch {
                    expected: String::from("INT"),
                    actual: String::from("BOOL"),
                })
            );

            let text_err = encode_aggregate(&table, &[], &[agg(AggOp::Sum(uref("label")), "s")]);
            assert_eq!(
                text_err.err(),
                Some(SolverError::TypeMismatch {
                    expected: String::from("INT"),
                    actual: String::from("TEXT"),
                })
            );
        });
    }
}

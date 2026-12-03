use ir::{
    AggOp, AggregateExpression, ColumnRef, JoinKind, ProjectionItem, RelationalExpression,
    ScalarExpression, SqlType, TableName,
};
use z3::ast::{Bool, Int};

use crate::error::{Result, SolverError};
use crate::logic::{
    eval_predicate, eval_scalar, expect_int_or_null, sym_is_not_distinct_from, try_and, z3_or,
    z3_sum_ints,
};
use crate::sym::{SymCol, SymInputs, SymInt, SymRow, SymTable, SymVal, lookup_table};
use crate::text_domain::TextDomain;

pub(crate) fn encode_rel(
    plan: &RelationalExpression,
    inputs: &SymInputs,
    text_domain: &TextDomain,
) -> Result<SymTable> {
    let encode_input = |input: &RelationalExpression| encode_rel(input, inputs, text_domain);
    match plan {
        RelationalExpression::Scan { table, alias } => {
            Ok(encode_scan(lookup_table(inputs, table)?, alias.as_ref().unwrap_or(table)))
        }
        RelationalExpression::Filter { input, predicate } => encode_input(input)?
            .rows
            .into_iter()
            .map(|row| {
                let pred = eval_predicate(predicate, &row, text_domain)?;
                Ok(SymRow { present: Bool::and(&[&row.present, &pred]), cols: row.cols })
            })
            .collect(),
        RelationalExpression::Project { input, items } => encode_input(input)?
            .rows
            .into_iter()
            .map(|row| {
                let cols = items.iter().map(|item| project_item(item, &row, text_domain));
                Ok(SymRow { cols: cols.collect::<Result<_>>()?, present: row.present })
            })
            .collect(),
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

fn project_item(item: &ProjectionItem, row: &SymRow, text_domain: &TextDomain) -> Result<SymCol> {
    let (ty, val) = match eval_scalar(&item.expr, row, text_domain)? {
        val @ SymVal::Int(_) => (SqlType::Int, val),
        val @ SymVal::Bool(_) => (SqlType::Bool, val),
        val @ SymVal::Text(_) => (SqlType::Text, val),
        // Bare untyped NULL in a projection defaults to nullable TEXT, matching IR validation.
        SymVal::UntypedNull => (SqlType::Text, SymVal::null_of_type(SqlType::Text)),
    };
    Ok(SymCol { qualifier: None, name: item.alias.clone(), ty, val })
}

fn encode_join(
    kind: JoinKind,
    left: &SymTable,
    right: &SymTable,
    on: &ScalarExpression,
    text_domain: &TextDomain,
) -> Result<SymTable> {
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
            let present = match kind {
                JoinKind::Inner => Bool::and(&[&l_row.present, &r_row.present, &cond]),
                JoinKind::Left => {
                    let matched = Bool::and(&[&r_row.present, &cond]);
                    let present = Bool::and(&[&l_row.present, &matched]);
                    match_conds.push(matched);
                    present
                }
            };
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

fn null_padded(cols: &[SymCol]) -> Vec<SymCol> {
    cols.iter().map(|col| SymCol { val: SymVal::null_of_type(col.ty), ..col.clone() }).collect()
}

pub(crate) fn encode_distinct(input: &SymTable) -> Result<SymTable> {
    let rows = &input.rows;
    rows.iter()
        .enumerate()
        .map(|(idx, row)| {
            // SQL DISTINCT compares tuples via IS NOT DISTINCT FROM so NULLs deduplicate together.
            let present = first_occurrence(rows.get(..idx).unwrap_or_default(), row, same_tuple)?;
            Ok(SymRow { present, cols: row.cols.clone() })
        })
        .collect()
}

pub(crate) fn encode_aggregate(
    input: &SymTable,
    group_by: &[ColumnRef],
    aggregates: &[AggregateExpression],
) -> Result<SymTable> {
    let rows = &input.rows;
    if group_by.is_empty() {
        // SQL ungrouped aggregation always emits one row even when the input relation is empty.
        let members: Vec<Bool> = rows.iter().map(|row| row.present.clone()).collect();
        let cols = eval_aggregates(rows, &members, aggregates)?;
        return Ok(SymTable { rows: vec![SymRow { present: Bool::from_bool(true), cols }] });
    }
    let same_group = |a: &SymRow, b: &SymRow| group_keys_match(a, b, group_by);
    rows.iter()
        .enumerate()
        .map(|(idx, rep)| {
            let present = first_occurrence(rows.get(..idx).unwrap_or_default(), rep, same_group)?;
            let tail = rows.get(idx..).unwrap_or_default();
            let mut members = vec![rep.present.clone()];
            for later in tail.iter().skip(1) {
                members.push(Bool::and(&[&later.present, &same_group(later, rep)?]));
            }
            let mut cols: Vec<SymCol> =
                group_by.iter().map(|col| rep.resolve(col).cloned()).collect::<Result<_>>()?;
            cols.extend(eval_aggregates(tail, &members, aggregates)?);
            Ok(SymRow { present, cols })
        })
        .collect()
}

fn first_occurrence(
    earlier: &[SymRow],
    row: &SymRow,
    same: impl Fn(&SymRow, &SymRow) -> Result<Bool>,
) -> Result<Bool> {
    let unmatched = try_and(
        earlier.iter().map(|prior| Ok(Bool::and(&[&prior.present, &same(prior, row)?]).not())),
    )?;
    Ok(Bool::and(&[&row.present, &unmatched]))
}

fn same_tuple(left: &SymRow, right: &SymRow) -> Result<Bool> {
    if left.cols.len() != right.cols.len() {
        return Err(SolverError::type_mismatch(
            &format!("{} columns", left.cols.len()),
            &format!("{} columns", right.cols.len()),
        ));
    }
    try_and(
        left.cols.iter().zip(&right.cols).map(|(l, r)| sym_is_not_distinct_from(&l.val, &r.val)),
    )
}

// SQL GROUP BY treats NULL keys as equal via IS NOT DISTINCT FROM.
fn group_keys_match(left: &SymRow, right: &SymRow, group_by: &[ColumnRef]) -> Result<Bool> {
    try_and(group_by.iter().map(|col_ref| {
        sym_is_not_distinct_from(&left.resolve(col_ref)?.val, &right.resolve(col_ref)?.val)
    }))
}

fn eval_aggregates(
    rows: &[SymRow],
    members: &[Bool],
    aggregates: &[AggregateExpression],
) -> Result<Vec<SymCol>> {
    aggregates
        .iter()
        .map(|agg| {
            let sym_int = match &agg.op {
                AggOp::CountStar => count_true(members.iter().cloned().map(Ok))?,
                AggOp::CountColumn(col_ref) => {
                    count_true(rows.iter().zip(members).map(|(row, member)| {
                        Ok(Bool::and(&[member, &row.resolve(col_ref)?.val.is_null_bool().not()]))
                    }))?
                }
                AggOp::Sum(col_ref) => {
                    let (actives, terms) = sum_terms(rows, members, col_ref)?;
                    // SQL SUM over zero non-NULL rows returns NULL, whereas COUNT returns 0.
                    SymInt { is_null: z3_or(&actives).not(), val: z3_sum_ints(&terms) }
                }
            };
            let val = SymVal::Int(sym_int);
            Ok(SymCol { qualifier: None, name: agg.alias.clone(), ty: SqlType::Int, val })
        })
        .collect()
}

fn count_true(conds: impl Iterator<Item = Result<Bool>>) -> Result<SymInt> {
    let (zero, one) = (Int::from_i64(0), Int::from_i64(1));
    let terms = conds.map(|cond| Ok(cond?.ite(&one, &zero))).collect::<Result<Vec<_>>>()?;
    Ok(SymInt::non_null(z3_sum_ints(&terms)))
}

/// Per-row `(contributes, contribution)` terms of `SUM(col_ref)` over the `members` rows.
pub(crate) fn sum_terms(
    rows: &[SymRow],
    members: &[Bool],
    col_ref: &ColumnRef,
) -> Result<(Vec<Bool>, Vec<Int>)> {
    let zero = Int::from_i64(0);
    let (mut actives, mut terms) = (Vec::new(), Vec::new());
    for (row, member) in rows.iter().zip(members) {
        let Some(sym_int) = expect_int_or_null(row.resolve(col_ref)?.val.clone())? else {
            continue;
        };
        let active = Bool::and(&[member, &sym_int.is_null.not()]);
        terms.push(active.ite(&sym_int.val, &zero));
        actives.push(active);
    }
    Ok((actives, terms))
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

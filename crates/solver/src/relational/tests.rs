use sqlws_ir::{
    AggOp, AggregateExpression, BinaryOp, ColumnName, ColumnRef, JoinKind, RelationalExpression,
    ScalarExpression, SqlType, TableName,
};
use z3::{Config, with_z3_config};

use crate::sym::{SymInputs, SymVal};
use crate::test_support::{
    assert_invariant_err, bool_val, col_meta, eval_z3_bool, eval_z3_int, int_val, sym_row,
    sym_table, text_val,
};
use crate::text_domain::TextDomain;

use super::{encode_aggregate, encode_distinct, encode_rel};

fn assert_int_val(val: &SymVal, expected: Option<i64>) {
    match val {
        SymVal::Int(si) => {
            assert_eq!(eval_z3_bool(&si.is_null), expected.is_none());
            if let Some(v) = expected {
                assert_eq!(eval_z3_int(&si.val), v);
            }
        }
        SymVal::Bool(_) | SymVal::Text(_) => {
            panic!("expected SymVal::Int, got {}", val.sql_type());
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
fn left_join_with_empty_right_table_emits_null_padded_right_columns() {
    with_z3_config(&Config::new(), || {
        let left_table = sym_table(
            vec![col_meta(Some("orders"), "id", SqlType::Int)],
            vec![sym_row(true, vec![int_val(Some(10))]), sym_row(false, vec![int_val(Some(20))])],
        );
        let empty_right = sym_table(
            vec![
                col_meta(Some("payments"), "order_id", SqlType::Int),
                col_meta(Some("payments"), "paid", SqlType::Bool),
                col_meta(Some("payments"), "note", SqlType::Text),
            ],
            Vec::new(),
        );
        let inputs = SymInputs::from([
            (TableName::new("orders"), left_table),
            (TableName::new("payments"), empty_right),
        ]);
        let plan = RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(RelationalExpression::Scan {
                table: TableName::new("orders"),
                alias: None,
            }),
            right: Box::new(RelationalExpression::Scan {
                table: TableName::new("payments"),
                alias: None,
            }),
            on: ScalarExpression::Binary {
                op: BinaryOp::Eq,
                left: Box::new(ScalarExpression::Column(qref("orders", "id"))),
                right: Box::new(ScalarExpression::Column(qref("payments", "order_id"))),
            },
        };
        let domain = TextDomain::from_plan(&plan);
        let out = encode_rel(&plan, &inputs, &domain).expect("left join must encode");

        assert_eq!(
            out.schema,
            vec![
                col_meta(Some("orders"), "id", SqlType::Int),
                col_meta(Some("payments"), "order_id", SqlType::Int),
                col_meta(Some("payments"), "paid", SqlType::Bool),
                col_meta(Some("payments"), "note", SqlType::Text),
            ]
        );

        let presences: Vec<bool> = out.rows.iter().map(|r| eval_z3_bool(&r.present)).collect();
        assert_eq!(presences, vec![true, false]);

        let row0 = &out.rows[0];
        assert_int_val(&row0.vals[0], Some(10));
        let right_types: Vec<SqlType> = row0.vals[1..].iter().map(SymVal::sql_type).collect();
        assert_eq!(right_types, vec![SqlType::Int, SqlType::Bool, SqlType::Text]);
        assert!(row0.vals[1..].iter().all(|val| eval_z3_bool(val.is_null())));
    });
}

#[test]
fn rename_requalifies_every_column_and_leaves_rows_untouched() {
    with_z3_config(&Config::new(), || {
        let orders = sym_table(
            vec![
                col_meta(Some("orders"), "id", SqlType::Int),
                col_meta(Some("orders"), "note", SqlType::Text),
            ],
            vec![
                sym_row(true, vec![int_val(Some(1)), text_val(None)]),
                sym_row(true, vec![int_val(Some(1)), text_val(None)]),
                sym_row(false, vec![int_val(None), text_val(Some(0))]),
            ],
        );
        let empty = sym_table(vec![col_meta(Some("empty"), "id", SqlType::Int)], Vec::new());
        let inputs = SymInputs::from([
            (TableName::new("orders"), orders.clone()),
            (TableName::new("empty"), empty),
        ]);
        let rename = |input, alias| RelationalExpression::Rename {
            input: Box::new(input),
            alias: TableName::new(alias),
        };
        let scan = |table| RelationalExpression::Scan {
            table: TableName::new(table),
            alias: Some(TableName::new("o")),
        };

        let plan = rename(rename(scan("orders"), "inner"), "outer");
        let out = encode_rel(&plan, &inputs, &TextDomain::from_plan(&plan)).expect("rename");
        assert_eq!(
            out.schema,
            vec![
                col_meta(Some("outer"), "id", SqlType::Int),
                col_meta(Some("outer"), "note", SqlType::Text),
            ]
        );
        assert_eq!(format!("{:?}", out.rows), format!("{:?}", orders.rows));

        let empty_plan = rename(scan("empty"), "none");
        let empty_out =
            encode_rel(&empty_plan, &inputs, &TextDomain::from_plan(&empty_plan)).expect("empty");
        assert!(empty_out.rows.is_empty());
        assert_eq!(empty_out.schema, vec![col_meta(Some("none"), "id", SqlType::Int)]);
    });
}

#[test]
fn distinct_handles_empty_nulls_duplicates_and_absent_rows() {
    with_z3_config(&Config::new(), || {
        let schema = vec![col_meta(Some("t"), "k", SqlType::Int)];
        let empty = encode_distinct(&sym_table(schema.clone(), Vec::new())).expect("empty");
        assert!(empty.rows.is_empty());
        assert_eq!(empty.schema, schema);

        let table = sym_table(
            schema,
            vec![
                sym_row(false, vec![int_val(Some(1))]),
                sym_row(true, vec![int_val(Some(1))]),
                sym_row(true, vec![int_val(Some(1))]),
                sym_row(true, vec![int_val(None)]),
                sym_row(true, vec![int_val(None)]),
            ],
        );
        let out = encode_distinct(&table).expect("distinct must encode");
        assert_eq!(out.rows.len(), 5);
        let presences: Vec<bool> = out.rows.iter().map(|r| eval_z3_bool(&r.present)).collect();
        assert_eq!(presences, vec![false, true, false, true, false]);
        assert_eq!(out.schema[0].qualifier, Some(TableName::new("t")));
    });
}

#[test]
fn ungrouped_aggregate_handles_empty_and_all_null_tables() {
    with_z3_config(&Config::new(), || {
        let schema = vec![col_meta(None, "v", SqlType::Int)];
        let aggs = vec![
            agg(AggOp::CountStar, "cnt_all"),
            agg(AggOp::CountColumn(uref("v")), "cnt_v"),
            agg(AggOp::Sum(uref("v")), "sum_v"),
        ];
        let empty_out =
            encode_aggregate(&sym_table(schema.clone(), Vec::new()), &[], &aggs).expect("empty");
        assert_eq!(empty_out.rows.len(), 1);
        assert!(eval_z3_bool(&empty_out.rows[0].present));
        assert_int_val(&empty_out.rows[0].vals[0], Some(0));
        assert_int_val(&empty_out.rows[0].vals[1], Some(0));
        assert_int_val(&empty_out.rows[0].vals[2], None);

        let null_table = sym_table(
            schema,
            vec![sym_row(true, vec![int_val(None)]), sym_row(false, vec![int_val(Some(99))])],
        );
        let null_out = encode_aggregate(&null_table, &[], &aggs).expect("all-null agg");
        assert_eq!(null_out.rows.len(), 1);
        assert_int_val(&null_out.rows[0].vals[0], Some(1));
        assert_int_val(&null_out.rows[0].vals[1], Some(0));
        assert_int_val(&null_out.rows[0].vals[2], None);
    });
}

#[test]
fn grouped_aggregate_handles_empty_null_keys_duplicates_and_metadata() {
    with_z3_config(&Config::new(), || {
        let schema = vec![
            col_meta(Some("orders"), "k", SqlType::Int),
            col_meta(Some("orders"), "amt", SqlType::Int),
        ];
        let group_by = vec![qref("orders", "k")];
        let aggs = vec![
            agg(AggOp::CountStar, "cnt_all"),
            agg(AggOp::CountColumn(qref("orders", "amt")), "cnt_amt"),
            agg(AggOp::Sum(qref("orders", "amt")), "sum_amt"),
        ];

        let empty_out = encode_aggregate(&sym_table(schema.clone(), Vec::new()), &group_by, &aggs)
            .expect("empty grouped agg");
        assert!(empty_out.rows.is_empty());
        assert_eq!(empty_out.schema.len(), 4);

        let table = sym_table(
            schema,
            vec![
                sym_row(true, vec![int_val(Some(10)), int_val(Some(5))]),
                sym_row(true, vec![int_val(Some(10)), int_val(Some(5))]),
                sym_row(true, vec![int_val(None), int_val(None)]),
                sym_row(true, vec![int_val(None), int_val(Some(7))]),
            ],
        );
        let out = encode_aggregate(&table, &group_by, &aggs).expect("grouped agg");
        assert_eq!(out.rows.len(), 4);
        let presences: Vec<bool> = out.rows.iter().map(|r| eval_z3_bool(&r.present)).collect();
        assert_eq!(presences, vec![true, false, true, false]);

        assert_eq!(out.schema[0], col_meta(Some("orders"), "k", SqlType::Int));
        assert_eq!(out.schema[1], col_meta(None, "cnt_all", SqlType::Int));

        let g0 = &out.rows[0];
        assert_int_val(&g0.vals[0], Some(10));
        assert_int_val(&g0.vals[1], Some(2));
        assert_int_val(&g0.vals[2], Some(2));
        assert_int_val(&g0.vals[3], Some(10));

        let g2 = &out.rows[2];
        assert_int_val(&g2.vals[0], None);
        assert_int_val(&g2.vals[1], Some(2));
        assert_int_val(&g2.vals[2], Some(1));
        assert_int_val(&g2.vals[3], Some(7));
    });
}

#[test]
fn group_only_aggregate_and_sum_type_mismatch() {
    with_z3_config(&Config::new(), || {
        let table = sym_table(
            vec![
                col_meta(Some("t"), "k", SqlType::Int),
                col_meta(None, "flag", SqlType::Bool),
                col_meta(None, "label", SqlType::Text),
            ],
            vec![
                sym_row(true, vec![int_val(Some(1)), bool_val(Some(true)), text_val(Some(0))]),
                sym_row(true, vec![int_val(Some(1)), bool_val(Some(false)), text_val(Some(1))]),
            ],
        );
        let group_only = encode_aggregate(&table, &[qref("t", "k")], &[])
            .expect("group-only aggregate must succeed");
        assert_eq!(group_only.rows.len(), 2);
        assert!(eval_z3_bool(&group_only.rows[0].present));
        assert!(!eval_z3_bool(&group_only.rows[1].present));
        assert_eq!(group_only.schema, vec![col_meta(Some("t"), "k", SqlType::Int)]);

        assert_invariant_err(&encode_aggregate(&table, &[], &[agg(AggOp::Sum(uref("flag")), "s")]));
        assert_invariant_err(&encode_aggregate(
            &table,
            &[],
            &[agg(AggOp::Sum(uref("label")), "s")],
        ));
    });
}

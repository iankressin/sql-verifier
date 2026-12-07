use sqlws_ir::{
    AggOp, AggregateExpression, BinaryOp, ColumnName, ColumnRef, Date, JoinKind, Literal,
    ProjectionItem, RelationalExpression, ScalarExpression, SqlType, TableName, Timestamp,
};
use z3::{Config, with_z3_config};

use crate::sym::{SymInputs, SymVal};
use crate::test_support::{
    assert_invariant_err, bool_val, civil_date, civil_timestamp, col_meta, date_val, eval_z3_bool,
    eval_z3_int, int_val, sym_row, sym_table, text_val, timestamp_val, timestamptz_val,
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
        SymVal::Bool(_)
        | SymVal::Text(_)
        | SymVal::Date(_)
        | SymVal::Timestamp(_)
        | SymVal::TimestampTz(_) => {
            panic!("expected SymVal::Int, got {}", val.sql_type());
        }
    }
}

fn uref(name: &str) -> ColumnRef {
    ColumnRef::unqualified(ColumnName::new(name))
}

fn qref(table: &str, name: &str) -> ColumnRef {
    ColumnRef::qualified(TableName::public(table), ColumnName::new(name))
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
            (TableName::public("orders"), left_table),
            (TableName::public("payments"), empty_right),
        ]);
        let plan = RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(RelationalExpression::Scan {
                table: TableName::public("orders"),
                alias: None,
            }),
            right: Box::new(RelationalExpression::Scan {
                table: TableName::public("payments"),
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
        assert_eq!(out.schema[0].qualifier, Some(TableName::public("t").qualifier()));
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

#[test]
fn distinct_and_group_by_treat_equal_and_null_temporal_values_as_one_key() {
    with_z3_config(&Config::new(), || {
        let day = civil_date(2026, 11, 1);
        let instant = civil_timestamp(2026, 11, 1, 12);
        let table = sym_table(
            vec![
                col_meta(Some("t"), "d", SqlType::Date),
                col_meta(Some("t"), "ts", SqlType::Timestamp),
                col_meta(Some("t"), "tz", SqlType::TimestampTz),
            ],
            vec![
                sym_row(
                    true,
                    vec![date_val(Some(day)), timestamp_val(Some(instant)), timestamptz_val(None)],
                ),
                sym_row(
                    true,
                    vec![date_val(Some(day)), timestamp_val(Some(instant)), timestamptz_val(None)],
                ),
                sym_row(
                    true,
                    vec![date_val(None), timestamp_val(None), timestamptz_val(Some(instant))],
                ),
                sym_row(
                    true,
                    vec![date_val(None), timestamp_val(None), timestamptz_val(Some(instant))],
                ),
                sym_row(
                    true,
                    vec![
                        date_val(Some(Date::INFINITY)),
                        timestamp_val(Some(Timestamp::NEG_INFINITY)),
                        timestamptz_val(Some(Timestamp::INFINITY)),
                    ],
                ),
            ],
        );
        let distinct = encode_distinct(&table).expect("distinct over temporal columns");
        let presences: Vec<bool> = distinct.rows.iter().map(|r| eval_z3_bool(&r.present)).collect();
        assert_eq!(presences, vec![true, false, true, false, true]);

        let grouped = encode_aggregate(
            &table,
            &[qref("t", "d")],
            &[agg(AggOp::CountColumn(qref("t", "ts")), "n")],
        )
        .expect("group by date");
        let presences: Vec<bool> = grouped.rows.iter().map(|r| eval_z3_bool(&r.present)).collect();
        assert_eq!(presences, vec![true, false, true, false, true]);
        assert_eq!(grouped.schema[0], col_meta(Some("t"), "d", SqlType::Date));
        assert_int_val(&grouped.rows[0].vals[1], Some(2));
        assert_int_val(&grouped.rows[2].vals[1], Some(0));

        for column in ["d", "ts", "tz"] {
            let sum = [agg(AggOp::Sum(uref(column)), "s")];
            assert_invariant_err(&encode_aggregate(&table, &[], &sum));
        }
    });
}

#[test]
fn left_join_null_pads_temporal_right_columns_with_their_own_types() {
    with_z3_config(&Config::new(), || {
        let left = sym_table(
            vec![col_meta(Some("l"), "id", SqlType::Int)],
            vec![sym_row(true, vec![int_val(Some(1))])],
        );
        let empty_right = sym_table(
            vec![
                col_meta(Some("r"), "d", SqlType::Date),
                col_meta(Some("r"), "ts", SqlType::Timestamp),
                col_meta(Some("r"), "tz", SqlType::TimestampTz),
            ],
            Vec::new(),
        );
        let inputs = SymInputs::from([
            (TableName::public("l"), left),
            (TableName::public("r"), empty_right),
        ]);
        let plan = RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(RelationalExpression::Scan {
                table: TableName::public("l"),
                alias: None,
            }),
            right: Box::new(RelationalExpression::Scan {
                table: TableName::public("r"),
                alias: None,
            }),
            on: ScalarExpression::Literal(Literal::Bool(true)),
        };
        let out = encode_rel(&plan, &inputs, &TextDomain::from_plan(&plan)).expect("left join");
        let row = &out.rows[0];
        assert!(eval_z3_bool(&row.present));
        let right_types: Vec<SqlType> = row.vals[1..].iter().map(SymVal::sql_type).collect();
        assert_eq!(right_types, vec![SqlType::Date, SqlType::Timestamp, SqlType::TimestampTz]);
        assert!(row.vals[1..].iter().all(|val| eval_z3_bool(val.is_null())));
    });
}

fn typed_null_item(ty: SqlType, alias: &str) -> ProjectionItem {
    ProjectionItem {
        expr: ScalarExpression::Literal(Literal::TypedNull(ty)),
        alias: ColumnName::new(alias),
    }
}

fn single_column_inputs(presences: &[bool]) -> SymInputs {
    let rows = presences.iter().map(|&present| sym_row(present, vec![int_val(Some(7))])).collect();
    let table = sym_table(vec![col_meta(Some("t"), "id", SqlType::Int)], rows);
    SymInputs::from([(TableName::public("t"), table)])
}

fn scan_t() -> RelationalExpression {
    RelationalExpression::Scan { table: TableName::public("t"), alias: None }
}

#[test]
fn projected_typed_nulls_keep_their_types_and_untyped_null_defaults_to_text() {
    with_z3_config(&Config::new(), || {
        let typed = [
            (SqlType::Int, "i"),
            (SqlType::Bool, "b"),
            (SqlType::Text, "s"),
            (SqlType::Date, "d"),
            (SqlType::Timestamp, "ts"),
            (SqlType::TimestampTz, "tz"),
        ];
        let mut items: Vec<ProjectionItem> =
            typed.iter().map(|&(ty, alias)| typed_null_item(ty, alias)).collect();
        items.push(ProjectionItem {
            expr: ScalarExpression::Literal(Literal::Null),
            alias: ColumnName::new("untyped"),
        });
        let plan = RelationalExpression::Project { input: Box::new(scan_t()), items };
        let mut expected_types: Vec<SqlType> = typed.iter().map(|&(ty, _)| ty).collect();
        expected_types.push(SqlType::Text);

        for presences in [&[][..], &[true, true, false][..]] {
            let inputs = single_column_inputs(presences);
            let out = encode_rel(&plan, &inputs, &TextDomain::from_plan(&plan)).expect("project");
            let schema_types: Vec<SqlType> = out.schema.iter().map(|meta| meta.ty).collect();
            assert_eq!(schema_types, expected_types);
            assert!(out.schema.iter().all(|meta| meta.qualifier.is_none()));
            assert_eq!(out.rows.len(), presences.len());
            for row in &out.rows {
                let row_types: Vec<SqlType> = row.vals.iter().map(SymVal::sql_type).collect();
                assert_eq!(row_types, expected_types);
                assert!(row.vals.iter().all(|val| eval_z3_bool(val.is_null())));
            }
        }
    });
}

#[test]
fn distinct_and_group_by_collapse_a_typed_null_column_into_one_row() {
    with_z3_config(&Config::new(), || {
        let project = RelationalExpression::Project {
            input: Box::new(scan_t()),
            items: vec![typed_null_item(SqlType::Date, "d")],
        };
        let distinct = RelationalExpression::Distinct { input: Box::new(project.clone()) };
        let grouped = RelationalExpression::Aggregate {
            input: Box::new(project),
            group_by: vec![uref("d")],
            aggregates: vec![agg(AggOp::CountStar, "n"), agg(AggOp::CountColumn(uref("d")), "c")],
        };
        let duplicates = single_column_inputs(&[true, true, false, true]);
        let domain = TextDomain::from_plan(&grouped);

        let out = encode_rel(&distinct, &duplicates, &domain).expect("distinct");
        let presences: Vec<bool> = out.rows.iter().map(|r| eval_z3_bool(&r.present)).collect();
        assert_eq!(presences, vec![true, false, false, false]);
        assert_eq!(out.schema, vec![col_meta(None, "d", SqlType::Date)]);

        let out = encode_rel(&grouped, &duplicates, &domain).expect("group by");
        let presences: Vec<bool> = out.rows.iter().map(|r| eval_z3_bool(&r.present)).collect();
        assert_eq!(presences, vec![true, false, false, false]);
        assert_eq!(out.schema[0], col_meta(None, "d", SqlType::Date));
        assert_eq!(out.rows[0].vals[0].sql_type(), SqlType::Date);
        assert!(eval_z3_bool(out.rows[0].vals[0].is_null()));
        assert_int_val(&out.rows[0].vals[1], Some(3));
        assert_int_val(&out.rows[0].vals[2], Some(0));

        let empty = single_column_inputs(&[]);
        assert!(encode_rel(&distinct, &empty, &domain).expect("empty distinct").rows.is_empty());
        assert!(encode_rel(&grouped, &empty, &domain).expect("empty group by").rows.is_empty());
    });
}

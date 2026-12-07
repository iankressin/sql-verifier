use std::collections::BTreeMap;

use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, Date, Law, Literal, ProjectionItem,
    RelationalExpression, ScalarExpression, SqlType, TableName, TableSchema, Timestamp,
};
use z3::ast::{Bool, Int};
use z3::{Config, SatResult, Solver};

use crate::domain::InputDomain;
use crate::relational::encode_rel;
use crate::sym::{SymTable, SymVal};
use crate::test_support::{
    assert_invariant_err, civil_timestamp, col_meta, int_val, sym_row, sym_table,
};
use crate::text_domain::TextDomain;

use super::{alloc_input_tables, encode_axioms, encode_law_violation, keys_collide};

fn sample_catalog() -> Catalog {
    let mut tables = BTreeMap::new();
    tables.insert(
        TableName::public("parents"),
        TableSchema {
            columns: vec![ColumnDef {
                name: ColumnName::new("code"),
                ty: SqlType::Text,
                nullable: false,
            }],
        },
    );
    tables.insert(
        TableName::public("children"),
        TableSchema {
            columns: vec![
                ColumnDef { name: ColumnName::new("code"), ty: SqlType::Text, nullable: true },
                ColumnDef { name: ColumnName::new("flag"), ty: SqlType::Bool, nullable: false },
            ],
        },
    );
    Catalog { tables }
}

fn preserves_sum_law() -> Law {
    Law::PreservesSum {
        input_table: TableName::public("orders"),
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
fn alloc_input_tables_enforces_prefix_packed_symmetry_and_not_null() {
    z3::with_z3_config(&Config::new(), || {
        let catalog = sample_catalog();
        let (inputs, constraints) = alloc_input_tables(&catalog, 2, InputDomain::POSTGRES);
        let parents = &inputs[&TableName::public("parents")];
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
        null_solver.assert(parents.rows[0].vals[0].is_null());
        assert_eq!(null_solver.check(), SatResult::Unsat);
    });
}

#[test]
fn encode_axioms_handles_text_foreign_key_and_empty_parent_table() {
    z3::with_z3_config(&Config::new(), || {
        let catalog = sample_catalog();
        let (mut inputs, _) = alloc_input_tables(&catalog, 1, InputDomain::POSTGRES);
        let parent_schema = inputs[&TableName::public("parents")].schema.clone();
        let parent_scopes = inputs[&TableName::public("parents")].scopes.clone();
        inputs.insert(
            TableName::public("parents"),
            SymTable { schema: parent_schema, scopes: parent_scopes, rows: Vec::new() },
        );
        let fk = Axiom::ForeignKey {
            child_table: TableName::public("children"),
            child_column: ColumnName::new("code"),
            parent_table: TableName::public("parents"),
            parent_column: ColumnName::new("code"),
        };
        let fk_constraints = encode_axioms(&[fk], &inputs).expect("FK encoding must succeed");

        let solver_non_null = Solver::new();
        for constraint in &fk_constraints {
            solver_non_null.assert(constraint);
        }
        let child_row = &inputs[&TableName::public("children")].rows[0];
        solver_non_null.assert(&child_row.present);
        solver_non_null.assert(child_row.vals[0].is_null().not());
        assert_eq!(solver_non_null.check(), SatResult::Unsat);

        let solver_null = Solver::new();
        for constraint in &fk_constraints {
            solver_null.assert(constraint);
        }
        solver_null.assert(&child_row.present);
        solver_null.assert(child_row.vals[0].is_null());
        assert_eq!(solver_null.check(), SatResult::Sat);
    });
}

#[test]
fn keys_collide_and_null_literal_projection_respect_nulls_distinct() {
    z3::with_z3_config(&Config::new(), || {
        let catalog = sample_catalog();
        let (inputs, _) = alloc_input_tables(&catalog, 2, InputDomain::POSTGRES);
        let plan = RelationalExpression::Project {
            input: Box::new(RelationalExpression::Scan {
                table: TableName::public("parents"),
                alias: None,
            }),
            items: vec![ProjectionItem {
                expr: ScalarExpression::Literal(Literal::Null),
                alias: ColumnName::new("k"),
            }],
        };
        let domain = TextDomain::from_plan(&plan);
        let out = encode_rel(&plan, &inputs, &domain).expect("project must encode");
        assert_eq!(out.schema[0].ty, SqlType::Text);

        let not_distinct = keys_collide(&out.rows[0], &out.rows[1], &[0], false).expect("collide");
        let s1 = Solver::new();
        s1.assert(not_distinct.not());
        assert_eq!(s1.check(), SatResult::Unsat);

        let distinct = keys_collide(&out.rows[0], &out.rows[1], &[0], true).expect("collide");
        let s2 = Solver::new();
        s2.assert(&distinct);
        assert_eq!(s2.check(), SatResult::Unsat);
    });
}

#[test]
fn empty_tables_satisfy_not_null_unique_and_preserves_sum() {
    z3::with_z3_config(&Config::new(), || {
        let empty = sym_table(
            vec![col_meta(None, "id", SqlType::Int), col_meta(None, "amount", SqlType::Int)],
            Vec::new(),
        );
        let mut inputs = BTreeMap::new();
        inputs.insert(TableName::public("orders"), empty.clone());

        let not_null =
            encode_law_violation(&Law::NotNull { column: ColumnName::new("id") }, &inputs, &empty)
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
        let schema = vec![col_meta(None, "amount", SqlType::Int)];
        let inputs = BTreeMap::from([(
            TableName::public("orders"),
            sym_table(
                schema.clone(),
                vec![
                    sym_row(true, vec![int_val(Some(10))]),
                    sym_row(true, vec![int_val(None)]),
                    sym_row(false, vec![int_val(Some(99))]),
                ],
            ),
        )]);

        let matching_output = sym_table(
            schema.clone(),
            vec![sym_row(true, vec![int_val(Some(4))]), sym_row(true, vec![int_val(Some(6))])],
        );
        let ok_violation = encode_law_violation(&preserves_sum_law(), &inputs, &matching_output)
            .expect("matching PreservesSum must encode");
        assert!(!is_sat(&ok_violation));

        let all_null_input = BTreeMap::from([(
            TableName::public("orders"),
            sym_table(schema.clone(), vec![sym_row(true, vec![int_val(None)])]),
        )]);
        let empty_output = sym_table(schema.clone(), Vec::new());
        let null_vs_empty =
            encode_law_violation(&preserves_sum_law(), &all_null_input, &empty_output)
                .expect("all-null vs empty PreservesSum must encode");
        assert!(!is_sat(&null_vs_empty));

        let mismatched_output = sym_table(schema, vec![sym_row(true, vec![int_val(Some(9))])]);
        let bad_violation = encode_law_violation(&preserves_sum_law(), &inputs, &mismatched_output)
            .expect("mismatched PreservesSum must encode");
        assert!(is_sat(&bad_violation));
    });
}

#[test]
fn preserves_sum_rejects_unknown_table_and_non_int_column() {
    z3::with_z3_config(&Config::new(), || {
        let empty_inputs = BTreeMap::new();
        let empty_out = sym_table(vec![col_meta(None, "amount", SqlType::Int)], Vec::new());
        assert_invariant_err(&encode_law_violation(
            &preserves_sum_law(),
            &empty_inputs,
            &empty_out,
        ));

        let text_table = sym_table(
            vec![col_meta(None, "amount", SqlType::Text)],
            vec![sym_row(true, vec![SymVal::null_of_type(SqlType::Text)])],
        );
        let inputs = BTreeMap::from([(TableName::public("orders"), text_table)]);
        assert_invariant_err(&encode_law_violation(&preserves_sum_law(), &inputs, &empty_out));
    });
}

fn temporal_catalog() -> Catalog {
    let column = |name: &str, ty, nullable| ColumnDef { name: ColumnName::new(name), ty, nullable };
    let columns = vec![
        column("d", SqlType::Date, true),
        column("ts", SqlType::Timestamp, true),
        column("tz", SqlType::TimestampTz, false),
        column("n", SqlType::Int, true),
    ];
    Catalog { tables: BTreeMap::from([(TableName::public("t"), TableSchema { columns })]) }
}

fn temporal_term(val: &SymVal) -> &Int {
    match val {
        SymVal::Date(sym) | SymVal::Timestamp(sym) | SymVal::TimestampTz(sym) => &sym.val,
        SymVal::Int(_) | SymVal::Bool(_) | SymVal::Text(_) => {
            panic!("expected a temporal value, got {}", val.sql_type())
        }
    }
}

fn admits(constraints: &[Bool], term: &Int, value: i128) -> bool {
    let solver = Solver::new();
    for constraint in constraints {
        solver.assert(constraint);
    }
    solver.assert(term.eq(Int::from_i128(value)));
    solver.check() == SatResult::Sat
}

fn domain_edges(neg_infinity: i128, min: i128, max: i128, infinity: i128) -> [(i128, bool); 10] {
    [
        (neg_infinity - 1, false),
        (neg_infinity, true),
        (neg_infinity + 1, false),
        (min - 1, false),
        (min, true),
        (0, true),
        (max, true),
        (max + 1, false),
        (infinity - 1, false),
        (infinity, true),
    ]
}

#[test]
fn temporal_columns_admit_only_the_finite_range_and_the_two_infinities() {
    z3::with_z3_config(&Config::new(), || {
        let (inputs, constraints) =
            alloc_input_tables(&temporal_catalog(), 1, InputDomain::POSTGRES);
        let row = &inputs[&TableName::public("t")].rows[0];
        let date_edges = domain_edges(
            Date::NEG_INFINITY.days().into(),
            Date::MIN.days().into(),
            Date::MAX.days().into(),
            Date::INFINITY.days().into(),
        );
        let timestamp_edges = domain_edges(
            Timestamp::NEG_INFINITY.micros().into(),
            Timestamp::MIN.micros().into(),
            Timestamp::MAX.micros().into(),
            Timestamp::INFINITY.micros().into(),
        );
        for (col_idx, edges) in [(0, date_edges), (1, timestamp_edges), (2, timestamp_edges)] {
            let term = temporal_term(&row.vals[col_idx]);
            for (value, expected) in edges {
                assert_eq!(
                    admits(&constraints, term, value),
                    expected,
                    "column {col_idx} = {value}"
                );
            }
        }
    });
}

#[test]
fn domain_constraints_are_added_once_per_temporal_cell_and_hold_for_null_cells() {
    z3::with_z3_config(&Config::new(), || {
        let (inputs, constraints) =
            alloc_input_tables(&temporal_catalog(), 2, InputDomain::POSTGRES);
        let symmetry = 1;
        let tz_not_null = 2;
        let temporal_cells = 3 * 2;
        assert_eq!(constraints.len(), symmetry + tz_not_null + temporal_cells);

        let (_, int_bool_text_constraints) =
            alloc_input_tables(&sample_catalog(), 2, InputDomain::POSTGRES);
        let symmetry_per_table = 2;
        let not_null_cells = 2 * 2;
        assert_eq!(int_bool_text_constraints.len(), symmetry_per_table + not_null_cells);

        let row = &inputs[&TableName::public("t")].rows[0];
        let solver = Solver::new();
        for constraint in &constraints {
            solver.assert(constraint);
        }
        solver.assert(row.vals[0].is_null());
        solver.assert(temporal_term(&row.vals[0]).eq(Int::from_i64(i64::from(i32::MAX) - 1)));
        assert_eq!(solver.check(), SatResult::Unsat);
    });
}

#[test]
fn narrowed_domain_bounds_only_finite_timestamps_and_keeps_infinities_and_dates() {
    z3::with_z3_config(&Config::new(), || {
        let (min, max) = (civil_timestamp(1900, 1, 1, 0), civil_timestamp(2100, 1, 1, 0));
        let domain = InputDomain::with_finite_timestamp_range(min, max).expect("valid range");
        let (inputs, constraints) = alloc_input_tables(&temporal_catalog(), 1, domain);
        let row = &inputs[&TableName::public("t")].rows[0];
        let date_edges = domain_edges(
            Date::NEG_INFINITY.days().into(),
            Date::MIN.days().into(),
            Date::MAX.days().into(),
            Date::INFINITY.days().into(),
        );
        let narrowed_edges = domain_edges(
            Timestamp::NEG_INFINITY.micros().into(),
            min.micros().into(),
            max.micros().into(),
            Timestamp::INFINITY.micros().into(),
        );
        let postgres_extremes =
            [(Timestamp::MIN.micros().into(), false), (Timestamp::MAX.micros().into(), false)];
        let timestamp_cases: Vec<(i128, bool)> =
            narrowed_edges.into_iter().chain(postgres_extremes).collect();
        for (col_idx, edges) in
            [(0, date_edges.to_vec()), (1, timestamp_cases.clone()), (2, timestamp_cases)]
        {
            let term = temporal_term(&row.vals[col_idx]);
            for (value, expected) in edges {
                assert_eq!(
                    admits(&constraints, term, value),
                    expected,
                    "column {col_idx} = {value}"
                );
            }
        }
    });
}

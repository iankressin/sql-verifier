use std::collections::BTreeMap;

use sqlws_ir::numeric::MAX_INTEGER_DIGITS;
use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, Date, Law, Literal, NumericTypmod, ProjectionItem,
    RelationalExpression, ScalarExpression, SqlType, TableName, TableSchema, Timestamp,
};
use z3::ast::{Bool, Int, Real};
use z3::{Config, SatResult, Solver};

use crate::domain::{DecimalRefinement, InputDomain};
use crate::legacy::old_encoders::{encode_axioms, encode_law_violation, keys_collide};
use crate::relational::encode_rel;
use crate::sym::{NumericKind, SymInputs, SymNumericVal, SymTable, SymVal};
use crate::test_support::{
    assert_invariant_err, civil_timestamp, col_meta, int_val, numeric_sym, numeric_val, sym_row,
    sym_table,
};
use crate::text_domain::TextDomain;
use crate::z3_ops::pow10_int;

use super::{alloc_input_tables, decimal_refinement_constraints, unconstrained_numeric_cells};

fn column_def(name: &str, ty: SqlType, nullable: bool) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable, numeric_typmod: None }
}

fn sample_catalog() -> Catalog {
    let mut tables = BTreeMap::new();
    tables.insert(
        TableName::public("parents"),
        TableSchema { columns: vec![column_def("code", SqlType::Text, false)] },
    );
    tables.insert(
        TableName::public("children"),
        TableSchema {
            columns: vec![
                column_def("code", SqlType::Text, true),
                column_def("flag", SqlType::Bool, false),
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
    let columns = vec![
        column_def("d", SqlType::Date, true),
        column_def("ts", SqlType::Timestamp, true),
        column_def("tz", SqlType::TimestampTz, false),
        column_def("n", SqlType::Int, true),
    ];
    Catalog { tables: BTreeMap::from([(TableName::public("t"), TableSchema { columns })]) }
}

fn temporal_term(val: &SymVal) -> &Int {
    match val {
        SymVal::Date(sym) | SymVal::Timestamp(sym) | SymVal::TimestampTz(sym) => &sym.val,
        SymVal::Int(_)
        | SymVal::Bool(_)
        | SymVal::Text(_)
        | SymVal::Numeric(_)
        | SymVal::Opaque(_) => {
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

fn opaque_term(val: &SymVal) -> &Int {
    match val {
        SymVal::Opaque(sym) => &sym.val,
        SymVal::Int(_)
        | SymVal::Bool(_)
        | SymVal::Text(_)
        | SymVal::Date(_)
        | SymVal::Timestamp(_)
        | SymVal::TimestampTz(_)
        | SymVal::Numeric(_) => panic!("expected an opaque value, got {}", val.sql_type()),
    }
}

#[test]
fn opaque_columns_allocate_unconstrained_integer_ids() {
    z3::with_z3_config(&Config::new(), || {
        let columns = vec![
            column_def("id", SqlType::Opaque, false),
            column_def("ref", SqlType::Opaque, true),
        ];
        let catalog =
            Catalog { tables: BTreeMap::from([(TableName::public("t"), TableSchema { columns })]) };
        let (inputs, constraints) = alloc_input_tables(&catalog, 2, InputDomain::POSTGRES);
        let symmetry = 1;
        let id_not_null = 2;
        assert_eq!(constraints.len(), symmetry + id_not_null);

        let rows = &inputs[&TableName::public("t")].rows;
        assert!(rows.iter().flat_map(|row| &row.vals).all(|val| val.sql_type() == SqlType::Opaque));
        for value in [i128::from(i64::MIN) - 1, -1, 0, 7, i128::from(i64::MAX) + 1] {
            assert!(admits(&constraints, opaque_term(&rows[0].vals[0]), value), "{value}");
            assert!(admits(&constraints, opaque_term(&rows[1].vals[1]), value), "{value}");
        }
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

fn numeric_catalog() -> Catalog {
    let typmod_col = |name: &str, precision: u16, scale: i16| ColumnDef {
        numeric_typmod: Some(NumericTypmod::new(precision, scale).expect("valid typmod")),
        ..column_def(name, SqlType::Numeric, true)
    };
    let columns = vec![
        column_def("free", SqlType::Numeric, true),
        typmod_col("money", 5, 2),
        typmod_col("thousands", 2, -3),
        typmod_col("tiny", 3, 5),
        typmod_col("wide", 30, 2),
    ];
    Catalog { tables: BTreeMap::from([(TableName::public("t"), TableSchema { columns })]) }
}

fn numeric_cell(val: &SymVal) -> &SymNumericVal {
    &val.as_numeric().expect("numeric cell").val
}

fn admits_numeric(constraints: &[Bool], cell: &SymNumericVal, value: &str) -> bool {
    let solver = Solver::new();
    for constraint in constraints {
        solver.assert(constraint);
    }
    solver.assert(cell.equals(&numeric_sym(value)));
    solver.check() == SatResult::Sat
}

fn assert_numeric_domain(domain: InputDomain, column_cases: &[(usize, &[(&str, bool)])]) {
    let (inputs, constraints) = alloc_input_tables(&numeric_catalog(), 1, domain);
    let row = &inputs[&TableName::public("t")].rows[0];
    for &(col_idx, cases) in column_cases {
        let cell = numeric_cell(&row.vals[col_idx]);
        for &(value, expected) in cases {
            assert_eq!(
                admits_numeric(&constraints, cell, value),
                expected,
                "column {col_idx} = {value}"
            );
        }
    }
}

#[test]
fn postgres_numeric_columns_admit_exactly_the_values_their_typmod_stores() {
    z3::with_z3_config(&Config::new(), || {
        let huge = format!("{}.{}", "9".repeat(50), "1".repeat(30));
        let free: &[(&str, bool)] = &[
            ("-Infinity", true),
            ("Infinity", true),
            ("NaN", true),
            ("0.001", true),
            (&huge, true),
        ];
        let money: &[(&str, bool)] = &[
            ("999.99", true),
            ("-999.99", true),
            ("NaN", true),
            ("0", true),
            ("1000", false),
            ("0.001", false),
            ("Infinity", false),
            ("-Infinity", false),
        ];
        let thousands: &[(&str, bool)] = &[
            ("12000", true),
            ("-99000", true),
            ("NaN", true),
            ("100000", false),
            ("12500", false),
            ("1", false),
        ];
        let tiny: &[(&str, bool)] =
            &[("0.00999", true), ("-0.0012", true), ("0.01", false), ("0.000001", false)];
        assert_numeric_domain(
            InputDomain::POSTGRES,
            &[(0, free), (1, money), (2, thousands), (3, tiny)],
        );
    });
}

#[test]
fn unconstrained_postgres_numeric_kind_stays_in_range_and_special_values_are_canonical() {
    z3::with_z3_config(&Config::new(), || {
        let (inputs, constraints) =
            alloc_input_tables(&numeric_catalog(), 1, InputDomain::POSTGRES);
        let cell = numeric_cell(&inputs[&TableName::public("t")].rows[0].vals[0]);
        let with = |extra: Bool| {
            let solver = Solver::new();
            for constraint in &constraints {
                solver.assert(constraint);
            }
            solver.assert(extra);
            solver.check()
        };
        assert_eq!(with(cell.kind.eq(Int::from_i64(4))), SatResult::Unsat);
        assert_eq!(with(cell.kind.eq(Int::from_i64(-1))), SatResult::Unsat);
        let infinite_with_payload = Bool::and(&[
            &cell.is_kind(NumericKind::Infinity),
            &cell.finite.eq(Real::from_rational(5, 1)),
        ]);
        assert_eq!(with(infinite_with_payload), SatResult::Unsat);
        let third = Bool::and(&[
            &cell.is_kind(NumericKind::Finite),
            &cell.finite.eq(Real::from_rational(1, 3)),
        ]);
        assert_eq!(with(third), SatResult::Sat);
    });
}

#[test]
fn bounded_numeric_domain_is_finite_and_caps_precision() {
    z3::with_z3_config(&Config::new(), || {
        let domain = InputDomain::POSTGRES.with_bounded_numeric(18, 6).expect("valid domain");
        let free: &[(&str, bool)] = &[
            ("123456789012.123456", true),
            ("-999999999999.999999", true),
            ("1234567890123.123456", false),
            ("0.0000001", false),
            ("NaN", false),
            ("Infinity", false),
        ];
        let money: &[(&str, bool)] = &[("999.99", true), ("NaN", false), ("1000", false)];
        let wide: &[(&str, bool)] =
            &[("9999999999999999.99", true), ("10000000000000000", false), ("0.001", false)];
        assert_numeric_domain(domain, &[(0, free), (1, money), (4, wide)]);
    });
}

fn numeric_sum_inputs(rows: &[(bool, Option<i64>)]) -> SymInputs {
    let rows =
        rows.iter().map(|&(present, value)| sym_row(present, vec![int_val(value)])).collect();
    BTreeMap::from([(
        TableName::public("orders"),
        sym_table(vec![col_meta(None, "amount", SqlType::Int)], rows),
    )])
}

fn numeric_output(values: &[Option<&str>]) -> SymTable {
    let rows = values.iter().map(|&value| sym_row(true, vec![numeric_val(value)])).collect();
    sym_table(vec![col_meta(None, "amount", SqlType::Numeric)], rows)
}

#[test]
fn preserves_sum_compares_int_and_numeric_totals_exactly() {
    z3::with_z3_config(&Config::new(), || {
        let inputs = numeric_sum_inputs(&[(true, Some(10)), (true, None), (false, Some(99))]);
        for (output, violated) in [
            (numeric_output(&[Some("4.0"), Some("6"), None]), false),
            (numeric_output(&[Some("10.5"), Some("-0.5")]), false),
            (numeric_output(&[Some("10.01")]), true),
            (numeric_output(&[Some("NaN")]), true),
        ] {
            let violation = encode_law_violation(&preserves_sum_law(), &inputs, &output)
                .expect("mixed PreservesSum must encode");
            assert_eq!(is_sat(&violation), violated);
        }
        let empty_inputs = numeric_sum_inputs(&[]);
        let all_null_output = numeric_output(&[None, None]);
        let violation = encode_law_violation(&preserves_sum_law(), &empty_inputs, &all_null_output)
            .expect("empty PreservesSum must encode");
        assert!(!is_sat(&violation));
    });
}

#[test]
fn preserves_sum_between_numeric_columns_treats_nan_totals_as_equal() {
    z3::with_z3_config(&Config::new(), || {
        let input = numeric_output(&[Some("Infinity"), Some("-Infinity")]);
        let inputs = BTreeMap::from([(TableName::public("orders"), input)]);
        for (output, violated) in [
            (numeric_output(&[Some("NaN")]), false),
            (numeric_output(&[Some("Infinity")]), true),
            (numeric_output(&[Some("0")]), true),
        ] {
            let violation = encode_law_violation(&preserves_sum_law(), &inputs, &output)
                .expect("numeric PreservesSum must encode");
            assert_eq!(is_sat(&violation), violated);
        }
    });
}

#[test]
fn unconstrained_numeric_cells_are_the_postgres_domain_cells_without_typmod() {
    z3::with_z3_config(&Config::new(), || {
        let (inputs, _) = alloc_input_tables(&numeric_catalog(), 2, InputDomain::POSTGRES);
        let cells = unconstrained_numeric_cells(&numeric_catalog(), &inputs, InputDomain::POSTGRES)
            .expect("cells resolve");
        let names: Vec<&str> = cells.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["t0_public.t__r0__c0_free", "t0_public.t__r1__c0_free"]);
        let bounded = InputDomain::POSTGRES.with_bounded_numeric(18, 6).expect("valid domain");
        let cells = unconstrained_numeric_cells(&numeric_catalog(), &inputs, bounded)
            .expect("cells resolve");
        assert!(cells.is_empty());
    });
}

#[test]
fn scale_refinement_admits_exactly_the_decimals_with_at_most_16383_fractional_digits() {
    z3::with_z3_config(&Config::new(), || {
        let free =
            SymNumericVal { kind: NumericKind::Finite.ast(), finite: Real::new_const("free") };
        let cells = vec![(String::from("free"), &free)];
        let constraints = decimal_refinement_constraints(&cells, DecimalRefinement::Scale);
        assert_eq!(constraints.len(), 1);
        let finest = format!("0.{}1", "0".repeat(16_382));
        let too_fine = format!("0.{}1", "0".repeat(16_383));
        let large = format!("1{}", "0".repeat(1_000));
        for (value, expected) in [
            ("0.5", true),
            (finest.as_str(), true),
            (too_fine.as_str(), false),
            (large.as_str(), true),
        ] {
            let solver = Solver::new();
            for constraint in &constraints {
                solver.assert(constraint);
            }
            let (numerator, denominator) = decimal_parts(value);
            let exact = Real::from_rational_str(&numerator, &denominator).expect("rational");
            solver.assert(free.finite.eq(&exact));
            assert_eq!(solver.check() == SatResult::Sat, expected, "{value}");
        }
        let solver = Solver::new();
        for constraint in &constraints {
            solver.assert(constraint);
        }
        solver.assert(free.finite.eq(Real::from_rational(1, 3)));
        assert_eq!(solver.check(), SatResult::Unsat);
    });
}

fn decimal_parts(text: &str) -> (String, String) {
    let Some((integer, fraction)) = text.split_once('.') else {
        return (text.to_owned(), String::from("1"));
    };
    (format!("{integer}{fraction}"), format!("1{}", "0".repeat(fraction.len())))
}

#[test]
fn magnitude_refinement_also_bounds_integer_digits() {
    z3::with_z3_config(&Config::new(), || {
        let free =
            SymNumericVal { kind: NumericKind::Finite.ast(), finite: Real::new_const("free") };
        let cells = vec![(String::from("free"), &free)];
        let constraints =
            decimal_refinement_constraints(&cells, DecimalRefinement::ScaleAndMagnitude);
        assert_eq!(constraints.len(), 2);
        let magnitude = &constraints[1];
        let limit = Real::from_int(&pow10_int(MAX_INTEGER_DIGITS));
        let widest = Real::sub(&[&Real::from_rational(1, 2), &limit]);
        for (value, expected) in
            [(widest, true), (limit.clone(), false), (limit.unary_minus(), false)]
        {
            let solver = Solver::new();
            solver.assert(magnitude);
            solver.assert(free.finite.eq(&value));
            assert_eq!(solver.check() == SatResult::Sat, expected);
        }
    });
}

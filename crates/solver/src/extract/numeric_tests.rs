use std::time::{Duration, Instant};

use sqlws_ir::numeric::{MAX_FRACTIONAL_DIGITS, MAX_INTEGER_DIGITS};
use sqlws_ir::{CellValue, RelationalExpression, TableName};
use z3::ast::{Int, Real};
use z3::{Config, Model, SatResult, Solver};

use crate::domain::DecimalRefinement;
use crate::error::SolverError;
use crate::sym::{NumericKind, SymNumeric, SymNumericVal, SymVal};
use crate::test_support::{numeric, numeric_val};
use crate::text_domain::TextDomain;
use crate::z3_ops::{pow10_int, real_zero};

use super::{
    DecimalReading, Extractor, SmtReal, parse_smt_real, read_plain_decimal, terminating_scale,
};

fn model_value(value: &Real) -> Real {
    let solver = Solver::new();
    let x = Real::new_const("x");
    solver.assert(x.eq(value));
    assert_eq!(solver.check(), SatResult::Sat);
    let model = solver.get_model().expect("model");
    model.eval(&x, true).expect("evaluated real")
}

#[test]
fn z3_prints_model_reals_as_smt_rationals_and_approx_truncates_to_the_requested_digits() {
    z3::with_z3_config(&Config::new(), || {
        let big = Real::from_rational_str("123456789012345678901234567890123456789012345", "1000")
            .expect("big rational");
        let cases = [
            (Real::from_rational(0, 1), "0.0", "0"),
            (Real::from_rational(7, 1), "7.0", "7"),
            (Real::from_rational(-5, 1), "(- 5.0)", "-5"),
            (Real::from_rational(-5, 2), "(- (/ 5.0 2.0))", "-2.5"),
            (Real::from_rational(1, 8), "(/ 1.0 8.0)", "0.125"),
            (Real::from_rational(1, 3), "(/ 1.0 3.0)", "0.33333"),
            (
                big,
                "(/ 24691357802469135780246913578024691357802469.0 200.0)",
                "123456789012345678901234567890123456789012.345",
            ),
        ];
        for (value, smt, approx) in cases {
            let evaluated = model_value(&value);
            assert_eq!(evaluated.to_string(), smt);
            assert_eq!(evaluated.approx(5), approx, "{smt}");
        }
        assert_eq!(model_value(&Real::from_rational(1, 8)).approx(2), "0.12");
    });
}

#[test]
fn postgresql_scale_grid_decides_non_terminating_fractions_in_milliseconds() {
    z3::with_z3_config(&Config::new(), || {
        let shift = Real::from_int(&pow10_int(MAX_FRACTIONAL_DIGITS));
        for (copies, expected) in [(3, None), (2, Some("(/ 1.0 2.0)"))] {
            let solver = Solver::new();
            let x = Real::new_const("x");
            solver.assert(Real::mul(&[&x, &shift]).eq(Real::from_int(&Int::new_const("u"))));
            solver.assert(Real::add(&vec![&x; copies]).eq(Real::from_rational(1, 1)));
            let started = Instant::now();
            let result = solver.check();
            assert!(started.elapsed() < Duration::from_secs(5), "{copies}x = 1 took too long");
            let value = solver.get_model().and_then(|model| model.eval(&x, true));
            assert_eq!(value.map(|v| v.to_string()).as_deref(), expected);
            let expected_result =
                if expected.is_some() { SatResult::Sat } else { SatResult::Unsat };
            assert_eq!(result, expected_result);
        }
    });
}

#[test]
fn parse_smt_real_accepts_plain_and_fraction_numerals_only() {
    let plain = |text: &str| Ok(SmtReal::Plain(text.to_owned()));
    let fraction = |den: &str| Ok(SmtReal::Fraction { denominator: den.to_owned() });
    assert_eq!(parse_smt_real("5.0"), plain("5.0"));
    assert_eq!(parse_smt_real("(- 5.0)"), plain("-5.0"));
    assert_eq!(parse_smt_real("0.25"), plain("0.25"));
    assert_eq!(parse_smt_real("(/ 1.0 8.0)"), fraction("8"));
    assert_eq!(parse_smt_real("(- (/ 5.0 2.0))"), fraction("2"));
    assert_eq!(parse_smt_real("(/ 7 40)"), fraction("40"));
    for bad in
        ["", "abc", "(- )", "(/ 1.0)", "(/ x 2.0)", "(/ 1.0 y)", "(root-obj (+ x 1) 1)", "-5.0"]
    {
        assert_eq!(parse_smt_real(bad), Err(SolverError::RealParseFailed { raw: bad.to_owned() }));
    }
}

#[test]
fn terminating_scale_accepts_only_powers_of_two_and_five_up_to_postgresql_scale() {
    for (denominator, expected) in [
        ("1", Some(0)),
        ("2", Some(1)),
        ("8", Some(3)),
        ("5", Some(1)),
        ("40", Some(3)),
        ("1024", Some(10)),
        ("3", None),
        ("6", None),
        ("0", None),
    ] {
        assert_eq!(terminating_scale(denominator), expected, "{denominator}");
    }
    let max_scale = format!("1{}", "0".repeat(16_383));
    assert_eq!(terminating_scale(&max_scale), Some(MAX_FRACTIONAL_DIGITS));
    let beyond = format!("1{}", "0".repeat(16_384));
    assert_eq!(terminating_scale(&beyond), None);
}

fn with_empty_model(check: impl FnOnce(&mut Extractor<'_>)) {
    let solver = Solver::new();
    assert_eq!(solver.check(), SatResult::Sat);
    let model: Model = solver.get_model().expect("empty solver must produce a model");
    let plan = RelationalExpression::Scan { table: TableName::public("t"), alias: None };
    let text_domain = TextDomain::from_plan(&plan);
    let mut extractor = Extractor::new(&model, &text_domain);
    check(&mut extractor);
}

#[test]
fn numeric_cells_decode_special_values_and_exact_decimals() {
    z3::with_z3_config(&Config::new(), || {
        with_empty_model(|extractor| {
            let huge = format!("-{}.{}", "9".repeat(45), "0".repeat(20) + "1");
            for text in ["-Infinity", "0", "12.5", "-0.001", "7", "Infinity", "NaN", huge.as_str()]
            {
                let cell = extractor.cell(&numeric_val(Some(text)), "t[0].n");
                assert_eq!(cell, Ok(CellValue::Numeric(numeric(text))), "{text}");
            }
            assert_eq!(extractor.cell(&numeric_val(None), "t[0].n"), Ok(CellValue::Null));
            assert_eq!(extractor.refinement, None);
        });
    });
}

fn finite_cell(value: Real) -> SymVal {
    SymVal::Numeric(SymNumeric::non_null(SymNumericVal::finite(value)))
}

#[test]
fn numeric_cells_postgresql_cannot_store_request_refinement() {
    z3::with_z3_config(&Config::new(), || {
        with_empty_model(|extractor| {
            assert_eq!(
                extractor.cell(&finite_cell(Real::from_rational(1, 3)), "t[0].n"),
                Ok(CellValue::Null)
            );
            assert_eq!(extractor.refinement, Some(DecimalRefinement::Scale));
            let tiny =
                Real::from_rational_str("1", &format!("1{}", "0".repeat(16_384))).expect("tiny");
            assert_eq!(extractor.cell(&finite_cell(tiny), "t[0].n"), Ok(CellValue::Null));
            assert_eq!(extractor.refinement, Some(DecimalRefinement::Scale));
            extractor.placeholder_pending_refinement(DecimalRefinement::ScaleAndMagnitude);
            assert_eq!(
                extractor.cell(&finite_cell(Real::from_rational(1, 7)), "t[0].n"),
                Ok(CellValue::Null)
            );
            assert_eq!(extractor.refinement, Some(DecimalRefinement::ScaleAndMagnitude));
        });
    });
}

#[test]
fn plain_decimals_beyond_postgresql_limits_name_the_refinement_that_excludes_them() {
    let digits = |count: u32| "9".repeat(usize::try_from(count).expect("small count"));
    let widest = format!("{}.{}", digits(MAX_INTEGER_DIGITS), digits(MAX_FRACTIONAL_DIGITS));
    let too_long =
        format!("-1{}.0", "0".repeat(usize::try_from(MAX_INTEGER_DIGITS).expect("fits")));
    let too_fine =
        format!("0.{}1", "0".repeat(usize::try_from(MAX_FRACTIONAL_DIGITS).expect("fits")));
    let exact = read_plain_decimal(&widest, "raw").expect("widest PostgreSQL value reads");
    assert!(matches!(exact, DecimalReading::Exact(_)));
    assert_eq!(
        read_plain_decimal(&too_long, "raw"),
        Ok(DecimalReading::NotStorable(DecimalRefinement::ScaleAndMagnitude))
    );
    assert_eq!(
        read_plain_decimal(&too_fine, "raw"),
        Ok(DecimalReading::NotStorable(DecimalRefinement::Scale))
    );
    assert_eq!(
        read_plain_decimal("1.2.3", "raw"),
        Err(SolverError::RealParseFailed { raw: String::from("raw") })
    );
}

#[test]
fn numeric_cells_reject_kinds_outside_the_four_postgresql_categories() {
    z3::with_z3_config(&Config::new(), || {
        with_empty_model(|extractor| {
            for raw in [-1, 4, 7] {
                let bad = SymNumericVal { kind: Int::from_i64(raw), finite: real_zero() };
                assert_eq!(
                    extractor.cell(&SymVal::Numeric(SymNumeric::non_null(bad)), "t[0].n"),
                    Err(SolverError::NumericKindOutOfDomain { raw: i128::from(raw) })
                );
            }
            let nan = SymNumericVal::special(NumericKind::NaN);
            let cell = extractor.cell(&SymVal::Numeric(SymNumeric::non_null(nan)), "t[0].n");
            assert_eq!(cell, Ok(CellValue::Numeric(numeric("NaN"))));
        });
    });
}

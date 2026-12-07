mod pg16_cases;

use std::fmt::Display;

use sqlws_ir::NumericTypmod;

use super::{IntegerTarget, NumericError, apply_typmod, cast_numeric_to_integer, parse_numeric};

/// Outcome `PostgreSQL` 16 recorded for one input.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Expect {
    /// Canonical text of the value, as `trim_scale(...)::text` prints it.
    V(&'static str),
    /// Length and FNV-1a hash of the canonical text of a value too long to spell out.
    Digest(usize, u64),
    Syntax,
    Overflow,
    /// Any other error, as `PostgreSQL`'s message and detail joined by `": "`.
    Error(&'static str),
}

type Case = (&'static str, Expect);

/// Input `prefix + fill.repeat(count) + suffix`.
type LongCase = (&'static str, &'static str, usize, &'static str, Expect);

type TypmodCase = (&'static str, u16, i16, Expect);

type IntegerCase = (&'static str, IntegerTarget, Expect);

fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn expected_text(input: &str, expected: Expect) -> String {
    match expected {
        Expect::V(text) => format!("value {text}"),
        Expect::Digest(len, hash) => format!("value of {len} bytes hashing to {hash:#018x}"),
        Expect::Syntax => format!("error invalid input syntax for type numeric: \"{input}\""),
        Expect::Overflow => String::from("error value overflows numeric format"),
        Expect::Error(message) => format!("error {message}"),
    }
}

fn observed_text<T: Display>(result: Result<T, NumericError>, expected: Expect) -> String {
    match (result, expected) {
        (Ok(value), Expect::Digest(..)) => {
            let text = value.to_string();
            format!("value of {} bytes hashing to {:#018x}", text.len(), fnv1a(&text))
        }
        (Ok(value), _) => format!("value {value}"),
        (Err(error), _) => format!("error {error}"),
    }
}

fn abbreviate(text: &str) -> String {
    if text.len() <= 160 {
        return format!("{text:?}");
    }
    let head: String = text.chars().take(60).collect();
    let tail: String = text.chars().rev().take(60).collect::<Vec<_>>().into_iter().rev().collect();
    format!("{head:?}…{tail:?} ({} bytes)", text.len())
}

fn mismatch<T: Display>(
    label: &str,
    input: &str,
    result: Result<T, NumericError>,
    expected: Expect,
) -> Option<String> {
    let want = expected_text(input, expected);
    let got = observed_text(result, expected);
    (got != want).then(|| {
        format!(
            "{} {label}: expected {}, got {}",
            abbreviate(input),
            abbreviate(&want),
            abbreviate(&got)
        )
    })
}

fn assert_no_mismatches(mismatches: &[String]) {
    assert!(mismatches.is_empty(), "{} mismatches:\n{}", mismatches.len(), mismatches.join("\n"));
}

fn check_long_cases(cases: &[LongCase]) {
    let mismatches: Vec<String> = cases
        .iter()
        .filter_map(|(prefix, fill, count, suffix, expected)| {
            let input = format!("{prefix}{}{suffix}", fill.repeat(*count));
            mismatch("as numeric", &input, parse_numeric(&input), *expected)
        })
        .collect();
    assert_no_mismatches(&mismatches);
}

#[test]
fn parses_like_postgres_16() {
    let mismatches: Vec<String> = pg16_cases::CASES
        .iter()
        .filter_map(|(input, expected)| {
            mismatch("as numeric", input, parse_numeric(input), *expected)
        })
        .collect();
    assert_no_mismatches(&mismatches);
}

#[test]
fn long_decimal_inputs_hit_postgres_16_digit_limits() {
    check_long_cases(pg16_cases::LONG_DECIMAL_CASES);
}

#[test]
fn long_hexadecimal_inputs_hit_postgres_16_digit_limits() {
    check_long_cases(pg16_cases::LONG_HEXADECIMAL_CASES);
}

#[test]
fn long_octal_inputs_hit_postgres_16_digit_limits() {
    check_long_cases(pg16_cases::LONG_OCTAL_CASES);
}

#[test]
fn long_binary_inputs_hit_postgres_16_digit_limits() {
    check_long_cases(pg16_cases::LONG_BINARY_CASES);
}

#[test]
fn typmods_round_and_overflow_like_postgres_16() {
    let mismatches: Vec<String> = pg16_cases::TYPMOD_CASES
        .iter()
        .filter_map(|(input, precision, scale, expected)| {
            let typmod = NumericTypmod::new(*precision, *scale).expect("a valid typmod");
            let result = parse_numeric(input).and_then(|value| apply_typmod(&value, typmod));
            mismatch(&format!("as numeric({precision},{scale})"), input, result, *expected)
        })
        .collect();
    assert_no_mismatches(&mismatches);
}

#[test]
fn integer_casts_round_and_overflow_like_postgres_16() {
    let mismatches: Vec<String> = pg16_cases::INTEGER_CASES
        .iter()
        .filter_map(|(input, target, expected)| {
            let result =
                parse_numeric(input).and_then(|value| cast_numeric_to_integer(&value, *target));
            mismatch(&format!("as numeric::{target}"), input, result, *expected)
        })
        .collect();
    assert_no_mismatches(&mismatches);
}

#[test]
fn recorded_cases_cover_every_outcome() {
    let kinds = |expected: &Expect| match expected {
        Expect::V(_) => 0,
        Expect::Digest(..) => 1,
        Expect::Syntax => 2,
        Expect::Overflow => 3,
        Expect::Error(_) => 4,
    };
    let main: Vec<usize> = pg16_cases::CASES.iter().map(|(_, expected)| kinds(expected)).collect();
    assert!(main.len() >= 200);
    for kind in 0..4 {
        assert!(main.contains(&kind), "no main case of kind {kind}");
    }
    for special in ["NaN", "Infinity", "-Infinity"] {
        assert!(pg16_cases::CASES.iter().any(|(_, expected)| *expected == Expect::V(special)));
    }
    assert!(pg16_cases::TYPMOD_CASES.iter().any(|case| case.3 == Expect::V("NaN")));
    for target in [IntegerTarget::SmallInt, IntegerTarget::Int, IntegerTarget::BigInt] {
        assert!(pg16_cases::INTEGER_CASES.iter().any(|case| case.1 == target));
    }
}

#[test]
fn syntax_errors_keep_the_raw_input() {
    let error = parse_numeric(" 1_ ").expect_err("a trailing underscore");
    assert_eq!(error, NumericError::InvalidSyntax { input: String::from(" 1_ ") });
}

use sqlws_ir::{
    BinaryOp, Catalog, CellValue, CivilDate, CivilTime, ClaimResult, ColumnName, Counterexample,
    Date, Literal, Outcome, RelationalExpression, ScalarExpression, SqlType, TableName, Timestamp,
};
use sqlws_laws::Call;
use sqlws_solver::{InputDomain, InputDomainError, verify, verify_in_domain};

use crate::support::case::{CallSpec, verified, verified_in_domain};
use crate::support::dsl::{
    bin, bound, catalog, date_lit, not_null_col, not_null_law, null_col, proj_item, scan, spec,
    table_schema, timestamp_lit, timestamptz_lit, ucol,
};

const TIMESTAMP_TYPES: [SqlType; 2] = [SqlType::Timestamp, SqlType::TimestampTz];

fn midnight(year: i32, month: u8, day: u8) -> Timestamp {
    Timestamp::from_civil(CivilDate::new(year, month, day), CivilTime::default())
        .expect("valid timestamp")
}

fn twentieth_and_twenty_first_centuries() -> InputDomain {
    InputDomain::with_finite_timestamp_range(midnight(1900, 1, 1), midnight(2100, 1, 1))
        .expect("valid range")
}

fn lit_of(ty: SqlType, value: Timestamp) -> ScalarExpression {
    match ty {
        SqlType::TimestampTz => timestamptz_lit(value),
        SqlType::Int
        | SqlType::Bool
        | SqlType::Text
        | SqlType::Date
        | SqlType::Timestamp
        | SqlType::Numeric
        | SqlType::Opaque => timestamp_lit(value),
    }
}

fn events_catalog(at_type: SqlType) -> Catalog {
    catalog(vec![table_schema(
        "events",
        vec![null_col("note", SqlType::Int), not_null_col("at", at_type)],
    )])
}

fn notes_where(predicate: ScalarExpression) -> RelationalExpression {
    RelationalExpression::Project {
        input: Box::new(RelationalExpression::Filter {
            input: Box::new(scan("events", None)),
            predicate,
        }),
        items: vec![proj_item(ucol("note"), "note")],
    }
}

fn and(left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
    bin(BinaryOp::And, left, right)
}

fn single_outcome(pairs: Vec<(Call, ClaimResult)>, law: &Call) -> Outcome {
    let [(call, result)] =
        <[(Call, ClaimResult); 1]>::try_from(pairs).expect("one law, one result");
    assert_eq!(&call, law);
    result.outcome
}

fn violated(outcome: Outcome) -> Counterexample {
    match outcome {
        Outcome::Violated { counterexample, witness: _ } => counterexample,
        Outcome::Proven { bound, uses: _ } => {
            panic!("expected a violation, got a proof up to {bound:?}")
        }
    }
}

fn is_proven_up_to(outcome: &Outcome, expected: usize) -> bool {
    matches!(outcome, Outcome::Proven { bound: proven, .. } if *proven == bound(expected))
}

fn event_instants(cx: &Counterexample) -> Vec<Timestamp> {
    let events = &cx.inputs[&TableName::public("events")];
    let at = events.column_index(&ColumnName::new("at")).expect("`at` column");
    events
        .rows
        .iter()
        .map(|row| match &row.cells[at] {
            CellValue::Timestamp(value) | CellValue::TimestampTz(value) => *value,
            other @ (CellValue::Null
            | CellValue::Int(_)
            | CellValue::Bool(_)
            | CellValue::Text(_)
            | CellValue::Date(_)
            | CellValue::Numeric(_)
            | CellValue::Opaque(_)) => panic!("unexpected `at` cell {other:?}"),
        })
        .collect()
}

fn outcomes(
    plan: &RelationalExpression,
    verification: &CallSpec,
    law: &Call,
    domain: InputDomain,
) -> (Outcome, Outcome) {
    let full = verified(plan, verification);
    let narrowed = verified_in_domain(plan, verification, domain);
    (single_outcome(full, law), single_outcome(narrowed, law))
}

#[test]
fn a_law_broken_only_above_the_narrowed_max_is_proven_there_and_violated_by_default() {
    let domain = twentieth_and_twenty_first_centuries();
    let max = domain.finite_timestamp_max();
    let law = not_null_law("note");
    for ty in TIMESTAMP_TYPES {
        let finite_after_max = and(
            bin(BinaryOp::Gt, ucol("at"), lit_of(ty, max)),
            bin(BinaryOp::Lt, ucol("at"), lit_of(ty, Timestamp::INFINITY)),
        );
        let plan = notes_where(finite_after_max);
        let verification = spec(events_catalog(ty), Vec::new(), vec![law.clone()], 2);
        let (full, narrowed) = outcomes(&plan, &verification, &law, domain);
        assert!(is_proven_up_to(&narrowed, 2), "{ty}: {narrowed:?}");
        let cx = violated(full);
        let witness = event_instants(&cx).into_iter().find(|at| max < *at && at.is_finite());
        assert!(witness.is_some(), "{ty}: the witness lies above the narrowed max: {cx:?}");
    }
}

#[test]
fn a_law_broken_only_below_the_narrowed_min_is_proven_there_and_violated_by_default() {
    let domain = twentieth_and_twenty_first_centuries();
    let min = domain.finite_timestamp_min();
    let law = not_null_law("note");
    for ty in TIMESTAMP_TYPES {
        let finite_before_min = and(
            bin(BinaryOp::Lt, ucol("at"), lit_of(ty, min)),
            bin(BinaryOp::Gt, ucol("at"), lit_of(ty, Timestamp::NEG_INFINITY)),
        );
        let plan = notes_where(finite_before_min);
        let verification = spec(events_catalog(ty), Vec::new(), vec![law.clone()], 2);
        let (full, narrowed) = outcomes(&plan, &verification, &law, domain);
        assert!(is_proven_up_to(&narrowed, 2), "{ty}: {narrowed:?}");
        let cx = violated(full);
        let witness = event_instants(&cx).into_iter().find(|at| *at < min && at.is_finite());
        assert!(witness.is_some(), "{ty}: the witness lies below the narrowed min: {cx:?}");
    }
}

#[test]
fn narrowed_counterexamples_stay_inside_the_range_or_at_an_infinity() {
    let domain = twentieth_and_twenty_first_centuries();
    let (min, max) = (domain.finite_timestamp_min(), domain.finite_timestamp_max());
    let law = not_null_law("note");
    for ty in TIMESTAMP_TYPES {
        let verification = spec(events_catalog(ty), Vec::new(), vec![law.clone()], 3);
        let after_max = notes_where(bin(BinaryOp::Gt, ucol("at"), lit_of(ty, max)));
        let (_, narrowed) = outcomes(&after_max, &verification, &law, domain);
        let instants = event_instants(&violated(narrowed));
        assert!(instants.contains(&Timestamp::INFINITY), "{ty}: infinity stays allowed");

        let every_row = notes_where(ScalarExpression::Literal(Literal::Bool(true)));
        let (_, narrowed) = outcomes(&every_row, &verification, &law, domain);
        for at in event_instants(&violated(narrowed)) {
            assert!(!at.is_finite() || (min <= at && at <= max), "{ty}: {at} escapes the range");
        }
    }
}

#[test]
fn narrowing_timestamps_leaves_dates_on_postgresql_full_range() {
    let domain = twentieth_and_twenty_first_centuries();
    let law = not_null_law("note");
    let cat = catalog(vec![table_schema(
        "events",
        vec![null_col("note", SqlType::Int), not_null_col("day", SqlType::Date)],
    )]);
    let after_2100 = Date::from_civil(CivilDate::new(2100, 1, 2)).expect("valid date");
    let finite_after = and(
        bin(BinaryOp::Gt, ucol("day"), date_lit(after_2100)),
        bin(BinaryOp::Lt, ucol("day"), date_lit(Date::INFINITY)),
    );
    let plan = notes_where(finite_after);
    let verification = spec(cat, Vec::new(), vec![law.clone()], 2);
    let (full, narrowed) = outcomes(&plan, &verification, &law, domain);
    assert!(matches!(full, Outcome::Violated { .. }));
    assert!(matches!(narrowed, Outcome::Violated { .. }));
}

#[test]
fn postgres_domain_is_the_default_and_matches_verify() {
    assert_eq!(InputDomain::default(), InputDomain::POSTGRES);
    let law = not_null_law("note");
    let plan = notes_where(bin(BinaryOp::Gt, ucol("at"), timestamp_lit(Timestamp::MAX)));
    let verification = spec(events_catalog(SqlType::Timestamp), Vec::new(), vec![law], 2)
        .bind(&plan)
        .expect("the spec must bind")
        .spec;
    assert_eq!(
        verify_in_domain(&plan, &verification, InputDomain::POSTGRES),
        verify(&plan, &verification)
    );
}

#[test]
fn invalid_narrowing_is_rejected() {
    let (early, late) = (midnight(1900, 1, 1), midnight(2100, 1, 1));
    assert_eq!(
        InputDomain::with_finite_timestamp_range(late, early),
        Err(InputDomainError::EmptyTimestampRange { min: late, max: early })
    );
    for (min, max, bound) in [
        (Timestamp::NEG_INFINITY, late, Timestamp::NEG_INFINITY),
        (early, Timestamp::INFINITY, Timestamp::INFINITY),
    ] {
        assert_eq!(
            InputDomain::with_finite_timestamp_range(min, max),
            Err(InputDomainError::InfiniteTimestampBound { bound })
        );
    }
}

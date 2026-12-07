use std::cmp::Ordering;

use sqlws_ir::{Date, Literal, SqlType, Timestamp};

use crate::temporal::{
    SessionSettings, TemporalError, parse_date, parse_timestamp, parse_timestamptz,
};

const MAX_TIMESTAMP_PRECISION: u64 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TemporalType {
    Date,
    Timestamp,
    TimestampTz,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum TemporalValue {
    Date(Date),
    Timestamp(Timestamp),
    TimestampTz(Timestamp),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Placement {
    Exact(TemporalValue),
    Between { below: TemporalValue, above: TemporalValue },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Position {
    BelowFinite,
    At(Timestamp),
    AboveFinite,
}

impl TemporalType {
    pub(super) const fn from_sql_type(ty: SqlType) -> Option<Self> {
        match ty {
            SqlType::Date => Some(Self::Date),
            SqlType::Timestamp => Some(Self::Timestamp),
            SqlType::TimestampTz => Some(Self::TimestampTz),
            SqlType::Int | SqlType::Bool | SqlType::Text | SqlType::Numeric | SqlType::Opaque => {
                None
            }
        }
    }

    pub(super) const fn sql_type(self) -> SqlType {
        match self {
            Self::Date => SqlType::Date,
            Self::Timestamp => SqlType::Timestamp,
            Self::TimestampTz => SqlType::TimestampTz,
        }
    }

    // PostgreSQL's implicit casts widen date -> timestamp -> timestamptz, never the other way.
    const fn implicit_cast_rank(self) -> u8 {
        match self {
            Self::Date => 0,
            Self::Timestamp => 1,
            Self::TimestampTz => 2,
        }
    }

    pub(super) const fn is_narrower_than(self, other: Self) -> bool {
        self.implicit_cast_rank() < other.implicit_cast_rank()
    }

    pub(super) const fn implicitly_casts_to(self, target: Self) -> bool {
        self.implicit_cast_rank() <= target.implicit_cast_rank()
    }

    pub(super) const fn neg_infinity(self) -> TemporalValue {
        match self {
            Self::Date => TemporalValue::Date(Date::NEG_INFINITY),
            Self::Timestamp => TemporalValue::Timestamp(Timestamp::NEG_INFINITY),
            Self::TimestampTz => TemporalValue::TimestampTz(Timestamp::NEG_INFINITY),
        }
    }
}

impl TemporalValue {
    pub(super) fn parse(
        ty: TemporalType,
        input: &str,
        session: &SessionSettings,
    ) -> Result<Self, TemporalError> {
        match ty {
            TemporalType::Date => parse_date(input, session).map(Self::Date),
            TemporalType::Timestamp => parse_timestamp(input, session).map(Self::Timestamp),
            TemporalType::TimestampTz => parse_timestamptz(input, session).map(Self::TimestampTz),
        }
    }

    pub(super) const fn from_literal(literal: &Literal) -> Option<Self> {
        match literal {
            Literal::Date(date) => Some(Self::Date(*date)),
            Literal::Timestamp(timestamp) => Some(Self::Timestamp(*timestamp)),
            Literal::TimestampTz(timestamp) => Some(Self::TimestampTz(*timestamp)),
            Literal::Null
            | Literal::TypedNull(_)
            | Literal::Int(_)
            | Literal::Bool(_)
            | Literal::Text(_)
            | Literal::Numeric(_) => None,
        }
    }

    pub(super) const fn ty(self) -> TemporalType {
        match self {
            Self::Date(_) => TemporalType::Date,
            Self::Timestamp(_) => TemporalType::Timestamp,
            Self::TimestampTz(_) => TemporalType::TimestampTz,
        }
    }

    pub(super) const fn literal(self) -> Literal {
        match self {
            Self::Date(date) => Literal::Date(date),
            Self::Timestamp(timestamp) => Literal::Timestamp(timestamp),
            Self::TimestampTz(timestamp) => Literal::TimestampTz(timestamp),
        }
    }

    /// Converts like an explicit `PostgreSQL` cast (`date_timestamp`, `timestamptz_date`, ...),
    /// reading and writing wall-clock values in the session time zone.
    pub(super) fn cast(
        self,
        target: TemporalType,
        session: &SessionSettings,
    ) -> Result<Self, TemporalError> {
        match (self, target) {
            (Self::Date(_), TemporalType::Date)
            | (Self::Timestamp(_), TemporalType::Timestamp)
            | (Self::TimestampTz(_), TemporalType::TimestampTz) => Ok(self),
            (Self::Date(date), TemporalType::Timestamp) => date_midnight(date).map(Self::Timestamp),
            (Self::Date(date), TemporalType::TimestampTz) => {
                session.local_to_instant(date_midnight(date)?).map(Self::TimestampTz)
            }
            (Self::Timestamp(timestamp), TemporalType::Date) => {
                timestamp_date(timestamp).map(Self::Date)
            }
            (Self::Timestamp(timestamp), TemporalType::TimestampTz) => {
                session.local_to_instant(timestamp).map(Self::TimestampTz)
            }
            (Self::TimestampTz(instant), TemporalType::Date) => {
                session.instant_to_local_date(instant).map(Self::Date)
            }
            (Self::TimestampTz(instant), TemporalType::Timestamp) => {
                session.instant_to_local(instant).map(Self::Timestamp)
            }
        }
    }

    /// Applies a `timestamp(p)` type modifier, as `PostgreSQL`'s `AdjustTimestampForTypmod`.
    pub(super) fn round_to_precision(self, precision: u8) -> Result<Self, TemporalError> {
        let out_of_range = |ty: SqlType, input: String| TemporalError::OutOfRange { ty, input };
        match self {
            Self::Date(_) => Ok(self),
            Self::Timestamp(timestamp) => timestamp
                .round_to_precision(precision)
                .map(Self::Timestamp)
                .ok_or_else(|| out_of_range(SqlType::Timestamp, timestamp.to_string())),
            Self::TimestampTz(instant) => {
                instant.round_to_precision(precision).map(Self::TimestampTz).ok_or_else(|| {
                    out_of_range(SqlType::TimestampTz, instant.display_utc().to_string())
                })
            }
        }
    }

    /// Places this value in the domain of `target` the way `PostgreSQL`'s cross-type comparison
    /// operators compare it with a `target` value: the narrower operand is converted to the wider
    /// type, so for a wider `self` the placement is its preimage among `target` values.
    pub(super) fn place_in(
        self,
        target: TemporalType,
        session: &SessionSettings,
    ) -> Result<Placement, TemporalError> {
        match (self, target) {
            (Self::Date(_), TemporalType::Date)
            | (Self::Timestamp(_), TemporalType::Timestamp)
            | (Self::TimestampTz(_), TemporalType::TimestampTz) => Ok(Placement::Exact(self)),
            (Self::Date(date), TemporalType::Timestamp) => {
                Ok(timestamp_placement(date_position(date), Self::Timestamp))
            }
            (Self::Date(date), TemporalType::TimestampTz) => {
                let instant = instant_position(date_position(date), session)?;
                Ok(timestamp_placement(instant, Self::TimestampTz))
            }
            (Self::Timestamp(timestamp), TemporalType::TimestampTz) => {
                let instant = instant_position(Position::At(timestamp), session)?;
                Ok(timestamp_placement(instant, Self::TimestampTz))
            }
            (Self::Timestamp(timestamp), TemporalType::Date) => {
                date_placement(Position::At(timestamp))
            }
            (Self::TimestampTz(instant), TemporalType::Date) => {
                date_placement(local_position(instant, session)?)
            }
            (Self::TimestampTz(instant), TemporalType::Timestamp) => {
                Ok(timestamp_placement(local_position(instant, session)?, Self::Timestamp))
            }
        }
    }

    /// Orders this value against `instant` as `PostgreSQL`'s cross-type comparison operators do,
    /// converting it to `timestamptz` in the session time zone.
    pub(super) fn cmp_as_instant(
        self,
        instant: Timestamp,
        session: &SessionSettings,
    ) -> Result<Ordering, TemporalError> {
        let position = match self {
            Self::Date(date) => instant_position(date_position(date), session)?,
            Self::Timestamp(timestamp) => instant_position(Position::At(timestamp), session)?,
            Self::TimestampTz(value) => Position::At(value),
        };
        Ok(position.cmp_instant(instant))
    }
}

impl Position {
    fn cmp_instant(self, instant: Timestamp) -> Ordering {
        match self {
            Self::BelowFinite if instant == Timestamp::NEG_INFINITY => Ordering::Greater,
            Self::BelowFinite => Ordering::Less,
            Self::At(timestamp) => timestamp.cmp(&instant),
            Self::AboveFinite if instant == Timestamp::INFINITY => Ordering::Less,
            Self::AboveFinite => Ordering::Greater,
        }
    }
}

// PostgreSQL caps a timestamp(p) type modifier at 6 fractional digits (with a WARNING), the
// microsecond resolution values are stored at, so only p < 6 rounds.
pub(super) fn rounding_precision(precision: Option<u64>) -> Option<u8> {
    precision.filter(|digits| *digits < MAX_TIMESTAMP_PRECISION).and_then(|p| u8::try_from(p).ok())
}

fn date_midnight(date: Date) -> Result<Timestamp, TemporalError> {
    date.to_timestamp().ok_or_else(|| TemporalError::OutOfRange {
        ty: SqlType::Timestamp,
        input: date.to_string(),
    })
}

fn timestamp_date(timestamp: Timestamp) -> Result<Date, TemporalError> {
    timestamp.date().ok_or_else(|| TemporalError::OutOfRange {
        ty: SqlType::Date,
        input: timestamp.to_string(),
    })
}

// PostgreSQL's date2timestamp_opt_overflow: a date past the timestamp range compares greater than
// every finite timestamp and less than infinity, whatever the session time zone.
fn date_position(date: Date) -> Position {
    date.to_timestamp().map_or(Position::AboveFinite, Position::At)
}

fn instant_position(local: Position, session: &SessionSettings) -> Result<Position, TemporalError> {
    match local {
        Position::At(timestamp) => shifted_position(timestamp, session.local_to_instant(timestamp)),
        Position::BelowFinite | Position::AboveFinite => Ok(local),
    }
}

fn local_position(
    instant: Timestamp,
    session: &SessionSettings,
) -> Result<Position, TemporalError> {
    shifted_position(instant, session.instant_to_local(instant))
}

// PostgreSQL's cross-type comparisons treat a time-zone shift that leaves the timestamp range as
// landing between the finite range and the infinity on that side, instead of raising an error.
fn shifted_position(
    origin: Timestamp,
    shifted: Result<Timestamp, TemporalError>,
) -> Result<Position, TemporalError> {
    match shifted {
        Ok(timestamp) => Ok(Position::At(timestamp)),
        Err(TemporalError::OutOfRange { .. }) if origin.micros() < 0 => Ok(Position::BelowFinite),
        Err(TemporalError::OutOfRange { .. }) => Ok(Position::AboveFinite),
        Err(
            err @ (TemporalError::InvalidSyntax { .. }
            | TemporalError::FieldOutOfRange { .. }
            | TemporalError::TimeZoneDisplacementOutOfRange { .. }
            | TemporalError::ClockDependent { .. }
            | TemporalError::NamedTimeZone { .. }),
        ) => Err(err),
    }
}

fn timestamp_placement(position: Position, wrap: fn(Timestamp) -> TemporalValue) -> Placement {
    match position {
        Position::BelowFinite => {
            Placement::Between { below: wrap(Timestamp::NEG_INFINITY), above: wrap(Timestamp::MIN) }
        }
        Position::At(timestamp) => Placement::Exact(wrap(timestamp)),
        Position::AboveFinite => {
            Placement::Between { below: wrap(Timestamp::MAX), above: wrap(Timestamp::INFINITY) }
        }
    }
}

// A date compares with a timestamp as its midnight, so a timestamp lies exactly on the date
// containing it when it is that midnight, and strictly between that date and the next otherwise.
fn date_placement(local: Position) -> Result<Placement, TemporalError> {
    let floor = match local {
        Position::BelowFinite => Date::NEG_INFINITY,
        Position::At(timestamp) => timestamp_date(timestamp)?,
        Position::AboveFinite => timestamp_date(Timestamp::MAX)?,
    };
    if let Position::At(timestamp) = local
        && floor.to_timestamp() == Some(timestamp)
    {
        return Ok(Placement::Exact(TemporalValue::Date(floor)));
    }
    Ok(Placement::Between {
        below: TemporalValue::Date(floor),
        above: TemporalValue::Date(date_successor(floor)),
    })
}

fn date_successor(date: Date) -> Date {
    if date == Date::NEG_INFINITY {
        return Date::MIN;
    }
    date.checked_add_days(1).unwrap_or(Date::INFINITY)
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{CivilDate, CivilTime, Date, SqlType, Timestamp};

    use super::{Placement, TemporalType, TemporalValue, rounding_precision};
    use crate::temporal::{DateOrder, SessionSettings, SessionTimeZone, TemporalError, UtcOffset};

    fn date(year: i32, month: u8, day: u8) -> Date {
        Date::from_civil(CivilDate::new(year, month, day)).expect("valid date")
    }

    fn at(year: i32, month: u8, day: u8, hour: u8, microsecond: u32) -> Timestamp {
        let time = CivilTime { hour, minute: 0, second: 0, microsecond };
        Timestamp::from_civil(CivilDate::new(year, month, day), time).expect("valid timestamp")
    }

    fn zone(hours_east: i32) -> SessionSettings {
        SessionSettings {
            time_zone: SessionTimeZone::Fixed(UtcOffset::from_seconds_east(hours_east * 3600)),
            date_order: DateOrder::Mdy,
            ..SessionSettings::default()
        }
    }

    fn named_zone() -> SessionSettings {
        SessionSettings {
            time_zone: SessionTimeZone::Named("America/Sao_Paulo".into()),
            date_order: DateOrder::Mdy,
            ..SessionSettings::default()
        }
    }

    fn between(below: TemporalValue, above: TemporalValue) -> Placement {
        Placement::Between { below, above }
    }

    #[test]
    fn casts_between_temporal_types_through_the_session_zone() {
        let plus5 = zone(5);
        let cast = |value: TemporalValue, ty| value.cast(ty, &plus5).expect("castable");
        let nov1 = TemporalValue::Date(date(2026, 11, 1));
        assert_eq!(
            cast(nov1, TemporalType::Timestamp),
            TemporalValue::Timestamp(at(2026, 11, 1, 0, 0))
        );
        assert_eq!(
            cast(nov1, TemporalType::TimestampTz),
            TemporalValue::TimestampTz(at(2026, 10, 31, 19, 0))
        );
        let ten_am = TemporalValue::Timestamp(at(2026, 11, 1, 10, 0));
        assert_eq!(
            cast(ten_am, TemporalType::TimestampTz),
            TemporalValue::TimestampTz(at(2026, 11, 1, 5, 0))
        );
        let late = TemporalValue::Timestamp(at(2026, 11, 1, 23, 900_000));
        assert_eq!(cast(late, TemporalType::Date), TemporalValue::Date(date(2026, 11, 1)));
        let instant = TemporalValue::TimestampTz(at(2026, 11, 1, 22, 0));
        assert_eq!(cast(instant, TemporalType::Date), TemporalValue::Date(date(2026, 11, 2)));
        assert_eq!(
            cast(instant, TemporalType::Timestamp),
            TemporalValue::Timestamp(at(2026, 11, 2, 3, 0))
        );
        let infinity = TemporalValue::Date(Date::INFINITY);
        assert_eq!(
            cast(infinity, TemporalType::TimestampTz),
            TemporalValue::TimestampTz(Timestamp::INFINITY)
        );
        let neg_infinity = TemporalValue::TimestampTz(Timestamp::NEG_INFINITY);
        assert_eq!(cast(neg_infinity, TemporalType::Date), TemporalValue::Date(Date::NEG_INFINITY));
    }

    #[test]
    fn explicit_casts_out_of_the_timestamp_range_fail() {
        let past_timestamps = TemporalValue::Date(date(294_277, 1, 1));
        assert_eq!(
            past_timestamps.cast(TemporalType::Timestamp, &zone(0)),
            Err(TemporalError::OutOfRange { ty: SqlType::Timestamp, input: "294277-01-01".into() })
        );
        let first = TemporalValue::Timestamp(Timestamp::MIN);
        assert!(matches!(
            first.cast(TemporalType::TimestampTz, &zone(5)),
            Err(TemporalError::OutOfRange { ty: SqlType::TimestampTz, .. })
        ));
    }

    #[test]
    fn casts_through_named_zones_take_the_later_instant_of_skipped_and_repeated_times() {
        let named = |zone: &str| SessionSettings {
            time_zone: SessionTimeZone::Named(zone.into()),
            date_order: DateOrder::Mdy,
            ..SessionSettings::default()
        };
        let new_york = named("America/New_York");
        let cast = |value: TemporalValue, ty, session: &SessionSettings| {
            value.cast(ty, session).expect("castable")
        };
        let skipped = TemporalValue::Timestamp(at(2026, 3, 8, 2, 0));
        assert_eq!(
            cast(skipped, TemporalType::TimestampTz, &new_york),
            TemporalValue::TimestampTz(at(2026, 3, 8, 7, 0))
        );
        let repeated = TemporalValue::Timestamp(at(2026, 11, 1, 1, 0));
        assert_eq!(
            cast(repeated, TemporalType::TimestampTz, &new_york),
            TemporalValue::TimestampTz(at(2026, 11, 1, 6, 0))
        );
        let sao_paulo = named("America/Sao_Paulo");
        let skipped_midnight = TemporalValue::Date(date(2018, 11, 4));
        assert_eq!(
            cast(skipped_midnight, TemporalType::TimestampTz, &sao_paulo),
            TemporalValue::TimestampTz(at(2018, 11, 4, 3, 0))
        );
        let before_gap = TemporalValue::TimestampTz(at(2018, 11, 4, 2, 999_999));
        assert_eq!(
            cast(before_gap, TemporalType::Date, &sao_paulo),
            TemporalValue::Date(date(2018, 11, 3))
        );
        let after_gap = TemporalValue::TimestampTz(at(2018, 11, 4, 3, 0));
        assert_eq!(
            cast(after_gap, TemporalType::Timestamp, &sao_paulo),
            TemporalValue::Timestamp(at(2018, 11, 4, 1, 0))
        );
    }

    #[test]
    fn casts_late_instants_to_local_dates_past_the_timestamp_range() {
        let plus5 = zone(5);
        let next_year = TemporalValue::Date(date(294_277, 1, 1));
        let late = TemporalValue::TimestampTz(at(294_276, 12, 31, 23, 0));
        assert_eq!(late.cast(TemporalType::Date, &plus5), Ok(next_year));
        let last_instant = TemporalValue::TimestampTz(Timestamp::MAX);
        assert_eq!(last_instant.cast(TemporalType::Date, &plus5), Ok(next_year));
        let before_local_midnight = TemporalValue::TimestampTz(at(294_276, 12, 31, 18, 999_999));
        assert_eq!(
            before_local_midnight.cast(TemporalType::Date, &plus5),
            Ok(TemporalValue::Date(date(294_276, 12, 31)))
        );
        assert!(matches!(
            late.cast(TemporalType::Timestamp, &plus5),
            Err(TemporalError::OutOfRange { ty: SqlType::Timestamp, .. })
        ));
        let first_local_day = TemporalValue::TimestampTz(at(-4713, 11, 24, 5, 0));
        assert_eq!(
            first_local_day.cast(TemporalType::Date, &zone(-5)),
            Ok(TemporalValue::Date(Date::MIN))
        );
        // PostgreSQL 16 returns 4714-11-23 BC here, a value below the date range that DATE input
        // rejects with "date out of range".
        assert_eq!(
            TemporalValue::TimestampTz(Timestamp::MIN).cast(TemporalType::Date, &zone(-5)),
            Err(TemporalError::OutOfRange {
                ty: SqlType::Date,
                input: "4714-11-24 00:00:00+00 BC".into()
            })
        );
    }

    #[test]
    fn infinities_cast_and_compare_without_resolving_a_named_session_zone() {
        let named = named_zone();
        let cast = |value: TemporalValue, ty| value.cast(ty, &named).expect("castable");
        let place = |value: TemporalValue, ty| value.place_in(ty, &named).expect("placeable");
        let infinity_tz = TemporalValue::TimestampTz(Timestamp::INFINITY);
        let neg_infinity_tz = TemporalValue::TimestampTz(Timestamp::NEG_INFINITY);
        let infinity_day = TemporalValue::Date(Date::INFINITY);
        let neg_infinity_day = TemporalValue::Date(Date::NEG_INFINITY);
        let neg_infinity_local = TemporalValue::Timestamp(Timestamp::NEG_INFINITY);
        assert_eq!(cast(infinity_day, TemporalType::TimestampTz), infinity_tz);
        assert_eq!(cast(neg_infinity_local, TemporalType::TimestampTz), neg_infinity_tz);
        assert_eq!(cast(neg_infinity_tz, TemporalType::Timestamp), neg_infinity_local);
        assert_eq!(cast(neg_infinity_tz, TemporalType::Date), neg_infinity_day);
        assert_eq!(place(infinity_day, TemporalType::TimestampTz), Placement::Exact(infinity_tz));
        assert_eq!(
            place(neg_infinity_local, TemporalType::TimestampTz),
            Placement::Exact(neg_infinity_tz)
        );
        assert_eq!(place(neg_infinity_tz, TemporalType::Date), Placement::Exact(neg_infinity_day));
        assert_eq!(
            place(infinity_tz, TemporalType::Timestamp),
            Placement::Exact(TemporalValue::Timestamp(Timestamp::INFINITY))
        );
    }

    #[test]
    fn rounds_timestamps_like_postgres_typmod_and_caps_precision_at_six() {
        let round = |timestamp: Timestamp, digits| {
            TemporalValue::Timestamp(timestamp).round_to_precision(digits).expect("in range")
        };
        assert_eq!(
            round(at(2026, 11, 1, 0, 250_000), 1),
            TemporalValue::Timestamp(at(2026, 11, 1, 0, 300_000))
        );
        let before_epoch = Timestamp::from_micros(-500_000).expect("valid");
        let rounded_away = Timestamp::from_micros(-1_000_000).expect("valid");
        assert_eq!(round(before_epoch, 0), TemporalValue::Timestamp(rounded_away));
        assert_eq!(rounding_precision(None), None);
        assert_eq!(rounding_precision(Some(3)), Some(3));
        assert_eq!(rounding_precision(Some(6)), None);
        assert_eq!(rounding_precision(Some(7)), None);
    }

    #[test]
    fn places_narrower_literals_in_wider_domains_like_postgres_comparisons() {
        let plus5 = zone(5);
        let place = |value: TemporalValue, ty| value.place_in(ty, &plus5).expect("placeable");
        let nov1 = TemporalValue::Date(date(2026, 11, 1));
        assert_eq!(
            place(nov1, TemporalType::Timestamp),
            Placement::Exact(TemporalValue::Timestamp(at(2026, 11, 1, 0, 0)))
        );
        assert_eq!(
            place(nov1, TemporalType::TimestampTz),
            Placement::Exact(TemporalValue::TimestampTz(at(2026, 10, 31, 19, 0)))
        );
        let past_timestamps = TemporalValue::Date(date(294_277, 1, 1));
        let above_finite = |wrap: fn(Timestamp) -> TemporalValue| {
            between(wrap(Timestamp::MAX), wrap(Timestamp::INFINITY))
        };
        assert_eq!(
            place(past_timestamps, TemporalType::Timestamp),
            above_finite(TemporalValue::Timestamp)
        );
        assert_eq!(
            place(past_timestamps, TemporalType::TimestampTz),
            above_finite(TemporalValue::TimestampTz)
        );
        let below_finite = between(
            TemporalValue::TimestampTz(Timestamp::NEG_INFINITY),
            TemporalValue::TimestampTz(Timestamp::MIN),
        );
        assert_eq!(place(TemporalValue::Date(Date::MIN), TemporalType::TimestampTz), below_finite);
        assert_eq!(
            place(TemporalValue::Timestamp(Timestamp::MIN), TemporalType::TimestampTz),
            below_finite
        );
        let infinity = TemporalValue::Date(Date::INFINITY);
        assert_eq!(
            place(infinity, TemporalType::TimestampTz),
            Placement::Exact(TemporalValue::TimestampTz(Timestamp::INFINITY))
        );
    }

    #[test]
    fn places_wider_literals_among_narrower_values_like_postgres_comparisons() {
        let plus5 = zone(5);
        let place = |value: TemporalValue, ty| value.place_in(ty, &plus5).expect("placeable");
        let day = |year, month, day_of_month| TemporalValue::Date(date(year, month, day_of_month));
        let noon = TemporalValue::Timestamp(at(2026, 11, 1, 12, 0));
        assert_eq!(place(noon, TemporalType::Date), between(day(2026, 11, 1), day(2026, 11, 2)));
        let midnight = TemporalValue::Timestamp(at(2026, 11, 1, 0, 0));
        assert_eq!(place(midnight, TemporalType::Date), Placement::Exact(day(2026, 11, 1)));
        let local_midnight = TemporalValue::TimestampTz(at(2026, 11, 1, 19, 0));
        assert_eq!(place(local_midnight, TemporalType::Date), Placement::Exact(day(2026, 11, 2)));
        let after_local_midnight = TemporalValue::TimestampTz(at(2026, 11, 1, 20, 0));
        assert_eq!(
            place(after_local_midnight, TemporalType::Date),
            between(day(2026, 11, 2), day(2026, 11, 3))
        );
        let utc_midnight = TemporalValue::TimestampTz(at(2026, 11, 1, 0, 0));
        assert_eq!(
            place(utc_midnight, TemporalType::Timestamp),
            Placement::Exact(TemporalValue::Timestamp(at(2026, 11, 1, 5, 0)))
        );
        let last_instant = TemporalValue::TimestampTz(Timestamp::MAX);
        assert_eq!(
            place(last_instant, TemporalType::Date),
            between(day(294_276, 12, 31), day(294_277, 1, 1))
        );
        assert_eq!(
            place(last_instant, TemporalType::Timestamp),
            between(
                TemporalValue::Timestamp(Timestamp::MAX),
                TemporalValue::Timestamp(Timestamp::INFINITY)
            )
        );
        let first_instant = TemporalValue::TimestampTz(Timestamp::MIN);
        let minus5 = zone(-5);
        assert_eq!(
            first_instant.place_in(TemporalType::Date, &minus5).expect("placeable"),
            between(TemporalValue::Date(Date::NEG_INFINITY), TemporalValue::Date(Date::MIN))
        );
        assert_eq!(
            first_instant.place_in(TemporalType::Timestamp, &minus5).expect("placeable"),
            between(
                TemporalValue::Timestamp(Timestamp::NEG_INFINITY),
                TemporalValue::Timestamp(Timestamp::MIN)
            )
        );
        let neg_infinity = TemporalValue::TimestampTz(Timestamp::NEG_INFINITY);
        assert_eq!(
            place(neg_infinity, TemporalType::Date),
            Placement::Exact(TemporalValue::Date(Date::NEG_INFINITY))
        );
    }
}

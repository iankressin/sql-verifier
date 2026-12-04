use std::fmt;

use serde::{Deserialize, Serialize};

pub const MICROS_PER_SECOND: i64 = 1_000_000;
pub const MICROS_PER_DAY: i64 = 86_400 * MICROS_PER_SECOND;

const UNIX_EPOCH_DAYS_BEFORE_2000: i64 = 10_957;
const MIN_DATE_DAYS: i32 = -2_451_545;
const MAX_DATE_DAYS: i32 = 2_145_031_948;
const MIN_TIMESTAMP_MICROS: i64 = -211_813_488_000_000_000;
const MAX_TIMESTAMP_MICROS: i64 = 9_223_371_331_199_999_999;
const MAX_TIMESTAMP_PRECISION: u8 = 6;

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct CivilDate {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct CivilTime {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub microsecond: u32,
}

/// A `PostgreSQL` `date`: days since 2000-01-01 in the proleptic Gregorian calendar, with
/// `i32::MIN` and `i32::MAX` standing for `-infinity` and `infinity`.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Date(i32);

/// A `PostgreSQL` `timestamp` or `timestamptz`: microseconds since 2000-01-01 00:00:00 (wall clock
/// for `timestamp`, UTC for `timestamptz`), with `i64::MIN` and `i64::MAX` standing for
/// `-infinity` and `infinity`.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Timestamp(i64);

#[derive(Copy, Clone, Debug)]
pub struct TimestampTzDisplay(Timestamp);

impl CivilDate {
    #[must_use]
    pub const fn new(year: i32, month: u8, day: u8) -> Self {
        Self { year, month, day }
    }

    #[must_use]
    pub const fn days_in_month(year: i32, month: u8) -> Option<u8> {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
            4 | 6 | 9 | 11 => Some(30),
            2 if is_leap_year(year) => Some(29),
            2 => Some(28),
            _ => None,
        }
    }

    #[must_use]
    pub const fn is_valid(self) -> bool {
        match Self::days_in_month(self.year, self.month) {
            Some(last_day) => self.day >= 1 && self.day <= last_day,
            None => false,
        }
    }
}

impl CivilTime {
    #[must_use]
    pub fn micros_of_day(self) -> i64 {
        let seconds =
            i64::from(self.hour) * 3_600 + i64::from(self.minute) * 60 + i64::from(self.second);
        seconds * MICROS_PER_SECOND + i64::from(self.microsecond)
    }

    fn from_micros_of_day(micros: i64) -> Option<Self> {
        let seconds = micros.div_euclid(MICROS_PER_SECOND);
        Some(Self {
            hour: u8::try_from(seconds / 3_600).ok()?,
            minute: u8::try_from(seconds / 60 % 60).ok()?,
            second: u8::try_from(seconds % 60).ok()?,
            microsecond: u32::try_from(micros.rem_euclid(MICROS_PER_SECOND)).ok()?,
        })
    }
}

/// Leap-year rule of the proleptic Gregorian calendar on astronomical years (year 0 is 1 BC).
#[must_use]
pub const fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

impl Date {
    pub const NEG_INFINITY: Self = Self(i32::MIN);
    pub const INFINITY: Self = Self(i32::MAX);
    pub const MIN: Self = Self(MIN_DATE_DAYS);
    pub const MAX: Self = Self(MAX_DATE_DAYS);

    #[must_use]
    pub const fn from_days(days: i32) -> Option<Self> {
        if days == i32::MIN || days == i32::MAX || (days >= MIN_DATE_DAYS && days <= MAX_DATE_DAYS)
        {
            return Some(Self(days));
        }
        None
    }

    #[must_use]
    pub const fn days(self) -> i32 {
        self.0
    }

    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.0 != i32::MIN && self.0 != i32::MAX
    }

    #[must_use]
    pub fn from_civil(date: CivilDate) -> Option<Self> {
        if !date.is_valid() {
            return None;
        }
        let days = days_from_civil(date) - UNIX_EPOCH_DAYS_BEFORE_2000;
        Self::from_days(i32::try_from(days).ok()?).filter(|parsed| parsed.is_finite())
    }

    #[must_use]
    pub fn civil(self) -> Option<CivilDate> {
        if !self.is_finite() {
            return None;
        }
        civil_from_days(i64::from(self.0) + UNIX_EPOCH_DAYS_BEFORE_2000)
    }

    /// Shifts a finite date by `days`; `-infinity` and `infinity` are returned unchanged.
    #[must_use]
    pub fn checked_add_days(self, days: i64) -> Option<Self> {
        if !self.is_finite() {
            return Some(self);
        }
        let shifted = i64::from(self.0).checked_add(days)?;
        Self::from_days(i32::try_from(shifted).ok()?).filter(|date| date.is_finite())
    }

    /// Midnight at the start of this date, as `PostgreSQL` casts `date` to `timestamp`.
    #[must_use]
    pub fn to_timestamp(self) -> Option<Timestamp> {
        match self {
            Self::NEG_INFINITY => Some(Timestamp::NEG_INFINITY),
            Self::INFINITY => Some(Timestamp::INFINITY),
            Self(days) => Timestamp::from_date_and_time(Self(days), 0),
        }
    }
}

impl Timestamp {
    pub const NEG_INFINITY: Self = Self(i64::MIN);
    pub const INFINITY: Self = Self(i64::MAX);
    pub const MIN: Self = Self(MIN_TIMESTAMP_MICROS);
    pub const MAX: Self = Self(MAX_TIMESTAMP_MICROS);

    #[must_use]
    pub const fn from_micros(micros: i64) -> Option<Self> {
        if micros == i64::MIN
            || micros == i64::MAX
            || (micros >= MIN_TIMESTAMP_MICROS && micros <= MAX_TIMESTAMP_MICROS)
        {
            return Some(Self(micros));
        }
        None
    }

    #[must_use]
    pub const fn micros(self) -> i64 {
        self.0
    }

    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.0 != i64::MIN && self.0 != i64::MAX
    }

    /// Combines a finite date with an offset from its midnight, which may exceed one day
    /// (`PostgreSQL` accepts `24:00:00` and second `60`).
    #[must_use]
    pub fn from_date_and_time(date: Date, micros_of_day: i64) -> Option<Self> {
        if !date.is_finite() {
            return None;
        }
        let micros = i64::from(date.0).checked_mul(MICROS_PER_DAY)?.checked_add(micros_of_day)?;
        Self::from_micros(micros).filter(|timestamp| timestamp.is_finite())
    }

    #[must_use]
    pub fn from_civil(date: CivilDate, time: CivilTime) -> Option<Self> {
        Self::from_date_and_time(Date::from_civil(date)?, time.micros_of_day())
    }

    /// The date containing this instant, as `PostgreSQL` casts `timestamp` to `date`.
    #[must_use]
    pub fn date(self) -> Option<Date> {
        match self {
            Self::NEG_INFINITY => Some(Date::NEG_INFINITY),
            Self::INFINITY => Some(Date::INFINITY),
            Self(micros) => Date::from_days(i32::try_from(micros.div_euclid(MICROS_PER_DAY)).ok()?),
        }
    }

    #[must_use]
    pub fn civil(self) -> Option<(CivilDate, CivilTime)> {
        if !self.is_finite() {
            return None;
        }
        let date = self.date()?.civil()?;
        let time = CivilTime::from_micros_of_day(self.0.rem_euclid(MICROS_PER_DAY))?;
        Some((date, time))
    }

    /// Shifts a finite timestamp by `delta` microseconds; `-infinity` and `infinity` are
    /// returned unchanged, as `PostgreSQL` keeps infinities through time-zone conversion.
    #[must_use]
    pub fn checked_add_micros(self, delta: i64) -> Option<Self> {
        if !self.is_finite() {
            return Some(self);
        }
        Self::from_micros(self.0.checked_add(delta)?).filter(|timestamp| timestamp.is_finite())
    }

    /// Rounds to `precision` fractional-second digits like `PostgreSQL`'s
    /// `AdjustTimestampForTypmod`: halves round away from 2000-01-01 00:00:00, not upward.
    #[must_use]
    pub fn round_to_precision(self, precision: u8) -> Option<Self> {
        if !self.is_finite() || precision >= MAX_TIMESTAMP_PRECISION {
            return Some(self);
        }
        let scale = 10_i64.pow(u32::from(MAX_TIMESTAMP_PRECISION - precision));
        let half = scale / 2;
        let magnitude = self.0.checked_abs()?.checked_add(half)? / scale * scale;
        let rounded = if self.0 >= 0 { magnitude } else { -magnitude };
        Self::from_micros(rounded).filter(|timestamp| timestamp.is_finite())
    }

    #[must_use]
    pub const fn display_utc(self) -> TimestampTzDisplay {
        TimestampTzDisplay(self)
    }
}

fn days_from_civil(date: CivilDate) -> i64 {
    let month = i64::from(date.month);
    let year = i64::from(date.year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + i64::from(date.day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days_since_unix_epoch: i64) -> Option<CivilDate> {
    let shifted = days_since_unix_epoch + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 { month_from_march + 3 } else { month_from_march - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    Some(CivilDate {
        year: i32::try_from(year).ok()?,
        month: u8::try_from(month).ok()?,
        day: u8::try_from(day).ok()?,
    })
}

// PostgreSQL ISO output prints astronomical year 0 as 0001 BC, year -1 as 0002 BC, and so on.
fn write_civil_date(f: &mut fmt::Formatter<'_>, date: CivilDate) -> fmt::Result {
    let display_year = if date.year > 0 { i64::from(date.year) } else { 1 - i64::from(date.year) };
    write!(f, "{display_year:04}-{:02}-{:02}", date.month, date.day)
}

fn write_era(f: &mut fmt::Formatter<'_>, date: CivilDate) -> fmt::Result {
    if date.year > 0 {
        return Ok(());
    }
    f.write_str(" BC")
}

// PostgreSQL prints fractional seconds only when non-zero, without trailing zeros.
fn write_civil_time(f: &mut fmt::Formatter<'_>, time: CivilTime) -> fmt::Result {
    write!(f, "{:02}:{:02}:{:02}", time.hour, time.minute, time.second)?;
    if time.microsecond == 0 {
        return Ok(());
    }
    let fraction = format!("{:06}", time.microsecond);
    write!(f, ".{}", fraction.trim_end_matches('0'))
}

impl Date {
    const fn infinity_keyword(self) -> &'static str {
        if self.0 == i32::MIN { "-infinity" } else { "infinity" }
    }
}

impl Timestamp {
    const fn infinity_keyword(self) -> &'static str {
        if self.0 == i64::MIN { "-infinity" } else { "infinity" }
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(date) = self.civil() else {
            return f.write_str(self.infinity_keyword());
        };
        write_civil_date(f, date)?;
        write_era(f, date)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((date, time)) = self.civil() else {
            return f.write_str(self.infinity_keyword());
        };
        write_civil_date(f, date)?;
        f.write_str(" ")?;
        write_civil_time(f, time)?;
        write_era(f, date)
    }
}

impl fmt::Display for TimestampTzDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some((date, time)) = self.0.civil() else {
            return f.write_str(self.0.infinity_keyword());
        };
        write_civil_date(f, date)?;
        f.write_str(" ")?;
        write_civil_time(f, time)?;
        f.write_str("+00")?;
        write_era(f, date)
    }
}

#[cfg(test)]
mod tests {
    use super::{CivilDate, CivilTime, Date, MICROS_PER_DAY, Timestamp};

    fn date(year: i32, month: u8, day: u8) -> Date {
        Date::from_civil(CivilDate::new(year, month, day)).expect("valid date")
    }

    fn timestamp(year: i32, month: u8, day: u8, time: CivilTime) -> Timestamp {
        Timestamp::from_civil(CivilDate::new(year, month, day), time).expect("valid timestamp")
    }

    fn hms(hour: u8, minute: u8, second: u8, microsecond: u32) -> CivilTime {
        CivilTime { hour, minute, second, microsecond }
    }

    #[test]
    fn date_epoch_and_postgres_range_limits_match_postgres_day_numbers() {
        assert_eq!(date(2000, 1, 1).days(), 0);
        assert_eq!(date(1970, 1, 1).days(), -10_957);
        assert_eq!(date(-4713, 11, 24), Date::MIN);
        assert_eq!(date(5_874_897, 12, 31), Date::MAX);
        assert_eq!(Date::from_civil(CivilDate::new(-4713, 11, 23)), None);
        assert_eq!(Date::from_civil(CivilDate::new(5_874_898, 1, 1)), None);
        assert_eq!(Date::from_days(i32::MIN), Some(Date::NEG_INFINITY));
        assert_eq!(Date::from_days(i32::MAX), Some(Date::INFINITY));
        assert_eq!(Date::from_days(Date::MIN.days() - 1), None);
    }

    #[test]
    fn date_rejects_impossible_calendar_days() {
        assert!(Date::from_civil(CivilDate::new(2023, 2, 29)).is_none());
        assert!(Date::from_civil(CivilDate::new(2024, 2, 29)).is_some());
        assert!(Date::from_civil(CivilDate::new(1900, 2, 29)).is_none());
        assert!(Date::from_civil(CivilDate::new(2000, 2, 29)).is_some());
        assert!(Date::from_civil(CivilDate::new(2026, 4, 31)).is_none());
        assert!(Date::from_civil(CivilDate::new(2026, 13, 1)).is_none());
        assert!(Date::from_civil(CivilDate::new(2026, 1, 0)).is_none());
    }

    #[test]
    fn date_round_trips_through_civil_across_eras() {
        for days in (Date::MIN.days()..=Date::MAX.days()).step_by(9_973) {
            let original = Date::from_days(days).expect("in range");
            let civil = original.civil().expect("finite");
            assert_eq!(Date::from_civil(civil), Some(original), "{civil:?}");
        }
    }

    #[test]
    fn timestamp_range_limits_match_postgres() {
        assert_eq!(timestamp(-4713, 11, 24, CivilTime::default()), Timestamp::MIN);
        assert_eq!(timestamp(294_276, 12, 31, hms(23, 59, 59, 999_999)), Timestamp::MAX);
        assert_eq!(
            Timestamp::from_civil(CivilDate::new(294_277, 1, 1), CivilTime::default()),
            None
        );
        assert_eq!(Timestamp::from_micros(Timestamp::MIN.micros() - 1), None);
        assert_eq!(Timestamp::from_micros(i64::MIN), Some(Timestamp::NEG_INFINITY));
        assert_eq!(Timestamp::from_micros(i64::MAX), Some(Timestamp::INFINITY));
    }

    #[test]
    fn timestamp_accepts_end_of_day_overflow_into_next_day() {
        let midnight = Timestamp::from_date_and_time(date(2026, 11, 1), MICROS_PER_DAY);
        assert_eq!(midnight, Some(timestamp(2026, 11, 2, CivilTime::default())));
        assert_eq!(Timestamp::from_date_and_time(Date::INFINITY, 0), None);
    }

    #[test]
    fn date_and_timestamp_conversions_follow_postgres_casts() {
        let before_epoch = timestamp(1999, 12, 31, hms(23, 59, 59, 900_000));
        assert_eq!(before_epoch.date(), Some(date(1999, 12, 31)));
        assert_eq!(Timestamp::INFINITY.date(), Some(Date::INFINITY));
        assert_eq!(Timestamp::NEG_INFINITY.date(), Some(Date::NEG_INFINITY));
        assert_eq!(date(2026, 11, 1).to_timestamp(), Some(timestamp(2026, 11, 1, hms(0, 0, 0, 0))));
        assert_eq!(Date::INFINITY.to_timestamp(), Some(Timestamp::INFINITY));
        assert_eq!(Date::NEG_INFINITY.to_timestamp(), Some(Timestamp::NEG_INFINITY));
        assert_eq!(date(294_277, 1, 1).to_timestamp(), None);
    }

    #[test]
    fn shifting_keeps_infinities_and_rejects_leaving_the_range() {
        assert_eq!(Timestamp::INFINITY.checked_add_micros(-1), Some(Timestamp::INFINITY));
        assert_eq!(Timestamp::MAX.checked_add_micros(1), None);
        assert_eq!(Timestamp::MIN.checked_add_micros(-1), None);
        assert_eq!(date(2026, 11, 1).checked_add_days(1), Some(date(2026, 11, 2)));
        assert_eq!(Date::NEG_INFINITY.checked_add_days(1), Some(Date::NEG_INFINITY));
        assert_eq!(Date::MAX.checked_add_days(1), None);
    }

    #[test]
    fn rounding_to_precision_matches_postgres_half_away_from_2000() {
        let round = |time: CivilTime, precision| {
            timestamp(2026, 11, 1, time).round_to_precision(precision).expect("in range")
        };
        assert_eq!(round(hms(0, 0, 0, 500), 3), timestamp(2026, 11, 1, hms(0, 0, 0, 1_000)));
        assert_eq!(round(hms(0, 0, 0, 1_500), 3), timestamp(2026, 11, 1, hms(0, 0, 0, 2_000)));
        assert_eq!(round(hms(0, 0, 0, 499_999), 0), timestamp(2026, 11, 1, hms(0, 0, 0, 0)));
        let before_epoch = timestamp(1999, 12, 31, hms(23, 59, 59, 999_500));
        assert_eq!(
            before_epoch.round_to_precision(3),
            Some(timestamp(1999, 12, 31, hms(23, 59, 59, 999_000)))
        );
        assert_eq!(Timestamp::INFINITY.round_to_precision(0), Some(Timestamp::INFINITY));
        assert_eq!(Timestamp::MAX.round_to_precision(0), None);
    }

    #[test]
    fn formats_like_postgres_iso_output() {
        assert_eq!(date(2026, 11, 1).to_string(), "2026-11-01");
        assert_eq!(date(0, 1, 1).to_string(), "0001-01-01 BC");
        assert_eq!(date(-4713, 11, 24).to_string(), "4714-11-24 BC");
        assert_eq!(date(5_874_897, 12, 31).to_string(), "5874897-12-31");
        assert_eq!(Date::INFINITY.to_string(), "infinity");
        assert_eq!(Date::NEG_INFINITY.to_string(), "-infinity");

        let fractional = timestamp(2026, 11, 1, hms(10, 11, 12, 500_000));
        assert_eq!(fractional.to_string(), "2026-11-01 10:11:12.5");
        assert_eq!(fractional.display_utc().to_string(), "2026-11-01 10:11:12.5+00");
        let micro = timestamp(2026, 11, 1, hms(0, 0, 0, 1));
        assert_eq!(micro.to_string(), "2026-11-01 00:00:00.000001");
        let bc = timestamp(0, 1, 1, CivilTime::default());
        assert_eq!(bc.to_string(), "0001-01-01 00:00:00 BC");
        assert_eq!(bc.display_utc().to_string(), "0001-01-01 00:00:00+00 BC");
        assert_eq!(Timestamp::NEG_INFINITY.display_utc().to_string(), "-infinity");
        assert_eq!(Timestamp::INFINITY.to_string(), "infinity");
    }
}

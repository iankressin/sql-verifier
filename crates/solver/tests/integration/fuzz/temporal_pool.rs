use sqlws_ir::{CivilDate, CivilTime, Date, Timestamp};

fn civil_date(year: i32, month: u8, day: u8) -> Date {
    Date::from_civil(CivilDate::new(year, month, day)).expect("pool date must be valid")
}

fn civil_timestamp(year: i32, month: u8, day: u8, time: CivilTime) -> Timestamp {
    Timestamp::from_civil(CivilDate::new(year, month, day), time)
        .expect("pool timestamp must be valid")
}

const fn clock(hour: u8, minute: u8, second: u8, microsecond: u32) -> CivilTime {
    CivilTime { hour, minute, second, microsecond }
}

#[must_use]
pub(crate) fn date_pool() -> Vec<Date> {
    vec![
        Date::NEG_INFINITY,
        Date::MIN,
        civil_date(0, 12, 31),
        civil_date(2000, 1, 1),
        civil_date(2026, 11, 1),
        Date::MAX,
        Date::INFINITY,
    ]
}

#[must_use]
pub(crate) fn timestamp_pool() -> Vec<Timestamp> {
    vec![
        Timestamp::NEG_INFINITY,
        Timestamp::MIN,
        civil_timestamp(0, 12, 31, clock(23, 59, 59, 999_999)),
        civil_timestamp(2000, 1, 1, clock(0, 0, 0, 0)),
        civil_timestamp(2026, 11, 1, clock(12, 0, 0, 500_000)),
        duckdb_max_timestamp(),
        Timestamp::INFINITY,
    ]
}

#[must_use]
pub(crate) fn duckdb_max_timestamp() -> Timestamp {
    civil_timestamp(294_247, 1, 10, clock(4, 0, 54, 775_806))
}

use duckdb::core::LogicalTypeId;
use duckdb::types::{TimeUnit, Value};
use sqlws_ir::{CellValue, Date, SqlType, Timestamp};

use super::error::OracleError;

const UNIX_EPOCH_DAYS_BEFORE_2000: i64 = 10_957;
const UNIX_EPOCH_MICROS_BEFORE_2000: i64 = 946_684_800_000_000;
const DUCKDB_DATE_INFINITY: i32 = i32::MAX;
const DUCKDB_DATE_NEG_INFINITY: i32 = -i32::MAX;
const DUCKDB_TIMESTAMP_INFINITY: i64 = i64::MAX;
const DUCKDB_TIMESTAMP_NEG_INFINITY: i64 = -i64::MAX;

pub(super) fn date_value(date: Date) -> Option<Value> {
    let days = match date {
        Date::NEG_INFINITY => DUCKDB_DATE_NEG_INFINITY,
        Date::INFINITY => DUCKDB_DATE_INFINITY,
        finite => finite_duckdb_days(finite)?,
    };
    Some(Value::Date32(days))
}

pub(super) fn timestamp_value(timestamp: Timestamp) -> Option<Value> {
    let micros = match timestamp {
        Timestamp::NEG_INFINITY => DUCKDB_TIMESTAMP_NEG_INFINITY,
        Timestamp::INFINITY => DUCKDB_TIMESTAMP_INFINITY,
        finite => finite_duckdb_micros(finite)?,
    };
    Some(Value::Timestamp(TimeUnit::Microsecond, micros))
}

fn finite_duckdb_days(date: Date) -> Option<i32> {
    let shifted = i32::try_from(i64::from(date.days()) + UNIX_EPOCH_DAYS_BEFORE_2000).ok()?;
    (DUCKDB_DATE_NEG_INFINITY < shifted && shifted < DUCKDB_DATE_INFINITY).then_some(shifted)
}

fn finite_duckdb_micros(timestamp: Timestamp) -> Option<i64> {
    let shifted = timestamp.micros().checked_add(UNIX_EPOCH_MICROS_BEFORE_2000)?;
    (DUCKDB_TIMESTAMP_NEG_INFINITY < shifted && shifted < DUCKDB_TIMESTAMP_INFINITY)
        .then_some(shifted)
}

pub(super) fn date_cell(days: i32) -> Result<CellValue, OracleError> {
    let date = match days {
        DUCKDB_DATE_NEG_INFINITY => Some(Date::NEG_INFINITY),
        DUCKDB_DATE_INFINITY => Some(Date::INFINITY),
        finite => i32::try_from(i64::from(finite) - UNIX_EPOCH_DAYS_BEFORE_2000)
            .ok()
            .and_then(Date::from_days)
            .filter(|date| date.is_finite()),
    };
    let outside = || OracleError::OutsidePostgresDomain { ty: SqlType::Date, raw: days.into() };
    date.map(CellValue::Date).ok_or_else(outside)
}

pub(super) fn timestamp_cell(
    unit: TimeUnit,
    micros: i64,
    column_type: LogicalTypeId,
) -> Result<CellValue, OracleError> {
    let (ty, wrap) = timestamp_column_kind(column_type)?;
    if !matches!(unit, TimeUnit::Microsecond) {
        return Err(OracleError::UnsupportedDuckDbValue(format!("{ty} in {unit:?}")));
    }
    let timestamp = match micros {
        DUCKDB_TIMESTAMP_NEG_INFINITY => Some(Timestamp::NEG_INFINITY),
        DUCKDB_TIMESTAMP_INFINITY => Some(Timestamp::INFINITY),
        finite => finite
            .checked_sub(UNIX_EPOCH_MICROS_BEFORE_2000)
            .and_then(Timestamp::from_micros)
            .filter(|timestamp| timestamp.is_finite()),
    };
    timestamp.map(wrap).ok_or(OracleError::OutsidePostgresDomain { ty, raw: micros })
}

type TimestampCell = fn(Timestamp) -> CellValue;

fn timestamp_column_kind(
    column_type: LogicalTypeId,
) -> Result<(SqlType, TimestampCell), OracleError> {
    if column_type == LogicalTypeId::Timestamp {
        return Ok((SqlType::Timestamp, CellValue::Timestamp));
    }
    if column_type == LogicalTypeId::TimestampTZ {
        return Ok((SqlType::TimestampTz, CellValue::TimestampTz));
    }
    Err(OracleError::UnsupportedDuckDbValue(format!("timestamp value in a {column_type:?} column")))
}

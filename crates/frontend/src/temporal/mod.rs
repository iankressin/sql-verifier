mod session;

use sqlws_ir::{Date, SqlType, Timestamp};
use thiserror::Error;

pub use session::{DateOrder, SessionSettings, SessionTimeZone, UtcOffset};

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum TemporalError {
    #[error("invalid input syntax for type {ty}: \"{input}\"")]
    InvalidSyntax { ty: SqlType, input: String },
    #[error("{ty} value out of range: \"{input}\"")]
    OutOfRange { ty: SqlType, input: String },
    #[error("{ty} input \"{input}\" depends on the current time, which sqlws does not model")]
    ClockDependent { ty: SqlType, input: String },
    #[error("time zone \"{zone}\" needs a time-zone database, which sqlws does not bundle yet")]
    NamedTimeZone { zone: String },
}

pub(crate) fn parse_date(input: &str, _session: &SessionSettings) -> Result<Date, TemporalError> {
    Err(TemporalError::InvalidSyntax { ty: SqlType::Date, input: input.to_owned() })
}

pub(crate) fn parse_timestamp(
    input: &str,
    _session: &SessionSettings,
) -> Result<Timestamp, TemporalError> {
    Err(TemporalError::InvalidSyntax { ty: SqlType::Timestamp, input: input.to_owned() })
}

pub(crate) fn parse_timestamptz(
    input: &str,
    _session: &SessionSettings,
) -> Result<Timestamp, TemporalError> {
    Err(TemporalError::InvalidSyntax { ty: SqlType::TimestampTz, input: input.to_owned() })
}

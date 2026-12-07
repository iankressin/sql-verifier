use sqlws_ir::temporal::MICROS_PER_SECOND;
use sqlws_ir::{SqlType, Timestamp};

use super::TemporalError;
use super::zones;

/// `PostgreSQL` session settings that change how date/time literals are read.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionSettings {
    pub time_zone: SessionTimeZone,
    pub date_order: DateOrder,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionTimeZone {
    Fixed(UtcOffset),
    Named(String),
}

/// Seconds east of UTC, the ISO 8601 sign convention.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub struct UtcOffset {
    seconds_east: i32,
}

/// `PostgreSQL` `DateStyle` field order for ambiguous numeric dates such as `01/02/03`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum DateOrder {
    #[default]
    Mdy,
    Dmy,
    Ymd,
}

impl Default for SessionTimeZone {
    fn default() -> Self {
        Self::Fixed(UtcOffset::UTC)
    }
}

impl UtcOffset {
    pub const UTC: Self = Self { seconds_east: 0 };

    #[must_use]
    pub const fn from_seconds_east(seconds_east: i32) -> Self {
        Self { seconds_east }
    }

    #[must_use]
    pub const fn seconds_east(self) -> i32 {
        self.seconds_east
    }

    const fn micros_east(self) -> i64 {
        self.seconds_east as i64 * MICROS_PER_SECOND
    }
}

impl SessionSettings {
    pub(crate) fn local_to_instant(&self, local: Timestamp) -> Result<Timestamp, TemporalError> {
        if !local.is_finite() {
            return Ok(local);
        }
        let offset = self.fixed_offset()?;
        local.checked_add_micros(-offset.micros_east()).ok_or_else(|| TemporalError::OutOfRange {
            ty: SqlType::TimestampTz,
            input: local.to_string(),
        })
    }

    pub(crate) fn instant_to_local(&self, instant: Timestamp) -> Result<Timestamp, TemporalError> {
        if !instant.is_finite() {
            return Ok(instant);
        }
        let offset = self.fixed_offset()?;
        instant.checked_add_micros(offset.micros_east()).ok_or_else(|| TemporalError::OutOfRange {
            ty: SqlType::Timestamp,
            input: instant.display_utc().to_string(),
        })
    }

    pub(super) fn fixed_offset(&self) -> Result<UtcOffset, TemporalError> {
        match &self.time_zone {
            SessionTimeZone::Fixed(offset) => Ok(*offset),
            SessionTimeZone::Named(zone) => {
                Err(TemporalError::NamedTimeZone { zone: zone.clone() })
            }
        }
    }
}

impl SessionTimeZone {
    /// Reads a `[session] time_zone` value: a name that always means UTC (`UTC`, `GMT`, `Z`,
    /// `Zulu`, `Etc/UTC`, `Universal`, ...), an ISO 8601 offset east of UTC such as `+05:30`, or
    /// a zone name resolved only when a literal needs it.
    #[must_use]
    pub fn from_setting(setting: &str) -> Option<Self> {
        let trimmed = setting.trim();
        if zones::is_utc_zone_name(&trimmed.to_ascii_lowercase()) {
            return Some(Self::Fixed(UtcOffset::UTC));
        }
        if trimmed.is_empty() {
            return None;
        }
        if !trimmed.starts_with(['+', '-']) {
            return Some(Self::Named(trimmed.to_owned()));
        }
        let has_digits = trimmed.contains(|c: char| c.is_ascii_digit());
        let seconds_east = zones::parse_numeric_offset(trimmed).ok().filter(|_| has_digits)?;
        Some(Self::Fixed(UtcOffset::from_seconds_east(seconds_east)))
    }
}

impl DateOrder {
    #[must_use]
    pub fn from_setting(setting: &str) -> Option<Self> {
        match setting.trim().to_ascii_uppercase().as_str() {
            "MDY" => Some(Self::Mdy),
            "DMY" => Some(Self::Dmy),
            "YMD" => Some(Self::Ymd),
            _ => None,
        }
    }
}

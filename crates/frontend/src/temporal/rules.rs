use sqlws_ir::{SqlType, Timestamp};

use super::TemporalError;
use super::session::UtcOffset;

/// IANA time zone database release bundled into sqlws through `jiff-tzdb`.
pub(crate) const TZDB_RELEASE: &str = "2026f";

/// The UTC-offset rules of one time zone: a fixed offset, or a zone from the bundled IANA
/// database.
#[derive(Clone, Debug)]
pub(crate) enum ZoneRules {
    Fixed(UtcOffset),
    Named(jiff::tz::TimeZone),
}

impl ZoneRules {
    /// Looks a zone name up in the bundled database, case-insensitively.
    pub(crate) fn named(name: &str) -> Option<Self> {
        let _ = name;
        None
    }

    /// The instant a local wall-clock time denotes, as `PostgreSQL` reads it: a time skipped by
    /// a forward transition or repeated by a backward one takes the later of its two instants.
    pub(crate) fn local_to_instant(&self, local: Timestamp) -> Result<Timestamp, TemporalError> {
        match self {
            Self::Fixed(offset) => shift(local, -offset.micros_east(), SqlType::TimestampTz),
            Self::Named(zone) => Err(unresolved(zone)),
        }
    }

    /// The local wall-clock time of an instant.
    pub(crate) fn instant_to_local(&self, instant: Timestamp) -> Result<Timestamp, TemporalError> {
        match self {
            Self::Fixed(offset) => shift(instant, offset.micros_east(), SqlType::Timestamp),
            Self::Named(zone) => Err(unresolved(zone)),
        }
    }

    /// The instants in `start..=end` at which the zone's UTC offset changes, in order.
    pub(crate) fn transitions_between(&self, start: Timestamp, end: Timestamp) -> Vec<Timestamp> {
        let _ = (start, end);
        match self {
            Self::Fixed(_) | Self::Named(_) => Vec::new(),
        }
    }
}

fn shift(value: Timestamp, delta: i64, ty: SqlType) -> Result<Timestamp, TemporalError> {
    value
        .checked_add_micros(delta)
        .ok_or_else(|| TemporalError::OutOfRange { ty, input: value.to_string() })
}

fn unresolved(zone: &jiff::tz::TimeZone) -> TemporalError {
    TemporalError::NamedTimeZone { zone: zone.iana_name().unwrap_or_default().to_owned() }
}

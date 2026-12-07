use std::fmt;

use sqlparser::ast::{CharacterLength, DataType, TimezoneInfo};
use sqlws_ir::SqlType;

use super::temporal::{TemporalType, rounding_precision};

const MAX_VARCHAR_LENGTH: u64 = 10_485_760;

/// A type named by a cast. Unlike [`SqlType`] it keeps the integer width, which decides whether
/// `PostgreSQL` can cast a `boolean` to it. `VARCHAR` is [`CastType::Text`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CastType {
    SmallInt,
    Int,
    BigInt,
    Bool,
    Text,
    Date,
    Timestamp,
    TimestampTz,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ExplicitCast {
    Exists,
    Missing,
    DependsOnIntegerWidth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct CastTarget {
    pub(super) ty: CastType,
    pub(super) rounding: Option<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TemporalTarget {
    pub(super) ty: TemporalType,
    pub(super) rounding: Option<u8>,
}

impl CastType {
    #[must_use]
    pub const fn sql_type(self) -> SqlType {
        match self {
            Self::SmallInt | Self::Int | Self::BigInt => SqlType::Int,
            Self::Bool => SqlType::Bool,
            Self::Text => SqlType::Text,
            Self::Date => SqlType::Date,
            Self::Timestamp => SqlType::Timestamp,
            Self::TimestampTz => SqlType::TimestampTz,
        }
    }

    // PostgreSQL's pg_cast among the modeled types: text converts to and from every type through
    // the I/O functions, integers convert among themselves, date/timestamp/timestamptz convert
    // among themselves, and boolean converts only to and from the 4-byte integer.
    pub(super) const fn explicit_cast_from(self, source: SqlType) -> ExplicitCast {
        match source {
            SqlType::Text => ExplicitCast::Exists,
            SqlType::Int => self.cast_from_integer(),
            SqlType::Bool => self.cast_from_boolean(),
            SqlType::Date | SqlType::Timestamp | SqlType::TimestampTz => self.cast_from_temporal(),
            SqlType::Numeric => self.cast_from_numeric(),
        }
    }

    const fn cast_from_numeric(self) -> ExplicitCast {
        match self {
            Self::SmallInt | Self::Int | Self::BigInt | Self::Text => ExplicitCast::Exists,
            Self::Bool | Self::Date | Self::Timestamp | Self::TimestampTz => ExplicitCast::Missing,
        }
    }

    const fn cast_from_integer(self) -> ExplicitCast {
        match self {
            Self::SmallInt | Self::Int | Self::BigInt | Self::Text => ExplicitCast::Exists,
            Self::Bool => ExplicitCast::DependsOnIntegerWidth,
            Self::Date | Self::Timestamp | Self::TimestampTz => ExplicitCast::Missing,
        }
    }

    const fn cast_from_boolean(self) -> ExplicitCast {
        match self {
            Self::Int | Self::Bool | Self::Text => ExplicitCast::Exists,
            Self::SmallInt | Self::BigInt | Self::Date | Self::Timestamp | Self::TimestampTz => {
                ExplicitCast::Missing
            }
        }
    }

    const fn cast_from_temporal(self) -> ExplicitCast {
        match self {
            Self::Text | Self::Date | Self::Timestamp | Self::TimestampTz => ExplicitCast::Exists,
            Self::SmallInt | Self::Int | Self::BigInt | Self::Bool => ExplicitCast::Missing,
        }
    }

    const fn temporal(self) -> Option<TemporalType> {
        match self {
            Self::Date => Some(TemporalType::Date),
            Self::Timestamp => Some(TemporalType::Timestamp),
            Self::TimestampTz => Some(TemporalType::TimestampTz),
            Self::SmallInt | Self::Int | Self::BigInt | Self::Bool | Self::Text => None,
        }
    }
}

impl fmt::Display for CastType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SmallInt => f.write_str("SMALLINT"),
            Self::BigInt => f.write_str("BIGINT"),
            Self::Int
            | Self::Bool
            | Self::Text
            | Self::Date
            | Self::Timestamp
            | Self::TimestampTz => self.sql_type().fmt(f),
        }
    }
}

impl CastTarget {
    pub(super) fn from_data_type(data_type: &DataType) -> Option<Self> {
        let plain = |ty| Some(Self { ty, rounding: None });
        #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
        match data_type {
            DataType::SmallInt(None) | DataType::Int2(None) => plain(CastType::SmallInt),
            DataType::Int(None) | DataType::Integer(None) | DataType::Int4(None) => {
                plain(CastType::Int)
            }
            DataType::BigInt(None) | DataType::Int8(None) => plain(CastType::BigInt),
            DataType::Bool | DataType::Boolean => plain(CastType::Bool),
            DataType::Text => plain(CastType::Text),
            DataType::Varchar(length) | DataType::CharacterVarying(length)
                if is_valid_varchar_length(length.as_ref()) =>
            {
                plain(CastType::Text)
            }
            DataType::Date => plain(CastType::Date),
            DataType::Timestamp(precision, time_zone) => Some(Self {
                ty: timestamp_type(*time_zone),
                rounding: rounding_precision(*precision),
            }),
            _ => None,
        }
    }

    pub(super) const fn temporal(self) -> Option<TemporalTarget> {
        match self.ty.temporal() {
            Some(ty) => Some(TemporalTarget { ty, rounding: self.rounding }),
            None => None,
        }
    }
}

// PostgreSQL accepts varchar lengths from 1 to 10485760 characters and has no length units.
const fn is_valid_varchar_length(length: Option<&CharacterLength>) -> bool {
    match length {
        None => true,
        Some(CharacterLength::IntegerLength { length, unit: None }) => {
            *length >= 1 && *length <= MAX_VARCHAR_LENGTH
        }
        Some(CharacterLength::IntegerLength { unit: Some(_), .. } | CharacterLength::Max) => false,
    }
}

const fn timestamp_type(time_zone: TimezoneInfo) -> CastType {
    match time_zone {
        TimezoneInfo::None | TimezoneInfo::WithoutTimeZone => CastType::Timestamp,
        TimezoneInfo::WithTimeZone | TimezoneInfo::Tz => CastType::TimestampTz,
    }
}

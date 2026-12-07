use sqlws_ir::Timestamp;

/// The values the solver may choose for symbolic input cells.
///
/// [`InputDomain::POSTGRES`], the default, is every value a `PostgreSQL` column of each type can
/// store, so a proof covers every database `PostgreSQL` accepts. A narrowed domain restricts only
/// the finite range of `timestamp` and `timestamptz` input cells: `NULL`, `-infinity` and
/// `infinity` stay allowed, and every other type keeps its full domain. A law proven in a
/// narrowed domain is proven only for databases whose values lie inside it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InputDomain {
    finite_timestamp_min: Timestamp,
    finite_timestamp_max: Timestamp,
}

/// Why [`InputDomain::with_finite_timestamp_range`] rejected a range.
#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
pub enum InputDomainError {
    #[error(
        "timestamp range bound {bound} must be finite; -infinity and infinity stay allowed in every input domain"
    )]
    InfiniteTimestampBound { bound: Timestamp },

    #[error("timestamp range is empty: its minimum {min} is after its maximum {max}")]
    EmptyTimestampRange { min: Timestamp, max: Timestamp },
}

impl InputDomain {
    /// `PostgreSQL`'s full domain: finite `timestamp` and `timestamptz` cells range over
    /// [`Timestamp::MIN`]`..=`[`Timestamp::MAX`].
    pub const POSTGRES: Self =
        Self { finite_timestamp_min: Timestamp::MIN, finite_timestamp_max: Timestamp::MAX };

    /// Restricts finite `timestamp` and `timestamptz` input cells to `min..=max`.
    ///
    /// Every finite [`Timestamp`] lies inside `PostgreSQL`'s finite range, so the narrowed range
    /// always does too.
    ///
    /// # Errors
    /// Returns [`InputDomainError::InfiniteTimestampBound`] if `min` or `max` is `-infinity` or
    /// `infinity`, and [`InputDomainError::EmptyTimestampRange`] if `min` is after `max`.
    pub fn with_finite_timestamp_range(
        min: Timestamp,
        max: Timestamp,
    ) -> Result<Self, InputDomainError> {
        if let Some(bound) = [min, max].into_iter().find(|bound| !bound.is_finite()) {
            return Err(InputDomainError::InfiniteTimestampBound { bound });
        }
        if min > max {
            return Err(InputDomainError::EmptyTimestampRange { min, max });
        }
        Ok(Self { finite_timestamp_min: min, finite_timestamp_max: max })
    }

    #[must_use]
    pub const fn finite_timestamp_min(self) -> Timestamp {
        self.finite_timestamp_min
    }

    #[must_use]
    pub const fn finite_timestamp_max(self) -> Timestamp {
        self.finite_timestamp_max
    }
}

impl Default for InputDomain {
    fn default() -> Self {
        Self::POSTGRES
    }
}

#[cfg(test)]
mod tests {
    use sqlws_ir::Timestamp;

    use super::{InputDomain, InputDomainError};
    use crate::test_support::civil_timestamp;

    #[test]
    fn default_is_postgresql_full_finite_timestamp_range() {
        let domain = InputDomain::default();
        assert_eq!(domain, InputDomain::POSTGRES);
        assert_eq!(domain.finite_timestamp_min(), Timestamp::MIN);
        assert_eq!(domain.finite_timestamp_max(), Timestamp::MAX);
        assert_eq!(
            InputDomain::with_finite_timestamp_range(Timestamp::MIN, Timestamp::MAX),
            Ok(InputDomain::POSTGRES)
        );
    }

    #[test]
    fn narrowing_accepts_any_finite_non_empty_range() {
        let (from, until) = (civil_timestamp(1900, 1, 1, 0), civil_timestamp(2100, 1, 1, 0));
        for (min, max) in [(from, until), (from, from), (Timestamp::MAX, Timestamp::MAX)] {
            let domain = InputDomain::with_finite_timestamp_range(min, max).expect("valid range");
            assert_eq!((domain.finite_timestamp_min(), domain.finite_timestamp_max()), (min, max));
        }
    }

    #[test]
    fn narrowing_rejects_infinite_bounds_and_empty_ranges() {
        let midday = civil_timestamp(2026, 11, 1, 12);
        for (min, max, bound) in [
            (Timestamp::NEG_INFINITY, midday, Timestamp::NEG_INFINITY),
            (midday, Timestamp::INFINITY, Timestamp::INFINITY),
            (Timestamp::INFINITY, Timestamp::NEG_INFINITY, Timestamp::INFINITY),
        ] {
            assert_eq!(
                InputDomain::with_finite_timestamp_range(min, max),
                Err(InputDomainError::InfiniteTimestampBound { bound })
            );
        }
        let earlier = civil_timestamp(2026, 11, 1, 11);
        let empty = InputDomain::with_finite_timestamp_range(midday, earlier);
        assert_eq!(empty, Err(InputDomainError::EmptyTimestampRange { min: midday, max: earlier }));
    }

    #[test]
    fn errors_name_the_offending_bounds() {
        let infinite = InputDomainError::InfiniteTimestampBound { bound: Timestamp::INFINITY };
        assert_eq!(
            infinite.to_string(),
            "timestamp range bound infinity must be finite; -infinity and infinity stay allowed in every input domain"
        );
        let empty = InputDomainError::EmptyTimestampRange {
            min: civil_timestamp(2026, 11, 1, 12),
            max: civil_timestamp(2026, 11, 1, 11),
        };
        assert_eq!(
            empty.to_string(),
            "timestamp range is empty: its minimum 2026-11-01 12:00:00 is after its maximum 2026-11-01 11:00:00"
        );
    }
}

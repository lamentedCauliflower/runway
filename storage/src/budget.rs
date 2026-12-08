//! The Storage Budget, and the byte-count type every byte quantity uses.
//!
//! [`Bytes`] is a whole number of bytes, so a count carries its unit in its
//! type: Rendition byte sizes, stored and added bytes, a Heartbeat's stored
//! bytes, and the Storage Budget itself.
//!
//! `RUNWAY_STORAGE_BUDGET` is the most bytes of Renditions the catalogue may
//! hold: a whole number of bytes, or a number with a suffix. `KB`, `MB`, `GB`,
//! `TB` are powers of 1000, and `KiB`, `MiB`, `GiB`, `TiB` are powers of 1024.
//! Unset means no limit. The Admin Console's budget form and JSON API parse
//! with [`parse`], so an Admin can set exactly what the Worker accepts in its
//! environment.

use std::fmt;
use std::ops::{Add, Div};

/// A count of bytes, so a byte quantity carries its unit in its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Bytes(i64);

impl Bytes {
    /// No bytes at all.
    pub const ZERO: Self = Self(0);

    /// The count as a non-negative whole number.
    ///
    /// # Errors
    ///
    /// Returns [`Negative`] when the count is negative.
    pub const fn new(bytes: i64) -> Result<Self, Negative> {
        if bytes < 0 {
            Err(Negative(bytes))
        } else {
            Ok(Self(bytes))
        }
    }

    /// The count as a whole number of bytes.
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// Why a whole number is not a byte count: it is negative.
#[derive(Debug, thiserror::Error)]
#[error("a byte count cannot be negative: {0}")]
pub struct Negative(i64);

// `worker/tests/worker.rs` prints a Rendition's `byte_size` with `{}`, and
// those end-to-end tests stay unmodified, so a `Bytes` prints as its number.
impl fmt::Display for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

// The tests of other crates compare (both ways), order, add and divide a byte
// count against the `i64` their helpers take (`set_budget_override`,
// `start_with_budget` and `heartbeat_budget` in `worker/tests/worker.rs`), as
// do this module's tests of `parse`, so a `Bytes` does what the number it holds
// does. `Add` and `Div` return the bare `i64` those helpers compare with, so
// arithmetic drops the unit.
impl PartialEq<i64> for Bytes {
    fn eq(&self, other: &i64) -> bool {
        self.0 == *other
    }
}

impl PartialEq<Bytes> for i64 {
    fn eq(&self, other: &Bytes) -> bool {
        *self == other.0
    }
}

impl PartialOrd<i64> for Bytes {
    fn partial_cmp(&self, other: &i64) -> Option<std::cmp::Ordering> {
        self.0.partial_cmp(other)
    }
}

impl Add<i64> for Bytes {
    type Output = i64;

    fn add(self, other: i64) -> i64 {
        self.0 + other
    }
}

impl Div<i64> for Bytes {
    type Output = i64;

    fn div(self, other: i64) -> i64 {
        self.0 / other
    }
}

const UNITS: [(&str, u64); 8] = [
    ("KiB", 1 << 10),
    ("MiB", 1 << 20),
    ("GiB", 1 << 30),
    ("TiB", 1 << 40),
    ("KB", 1_000),
    ("MB", 1_000_000),
    ("GB", 1_000_000_000),
    ("TB", 1_000_000_000_000),
];

/// The environment variable the budget comes from.
pub const VARIABLE: &str = "RUNWAY_STORAGE_BUDGET";

/// Why a Storage Budget could not be read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The value is not a whole number with a known unit.
    #[error("{value:?} is not a whole number of bytes")]
    WholeNumber {
        /// The value that was refused.
        value: String,
        /// What the number parser said.
        #[source]
        source: std::num::ParseIntError,
    },
    /// The value times its unit is more than `i64::MAX` bytes.
    #[error("{value:?} is too large a Storage Budget")]
    TooLarge {
        /// The value that was refused.
        value: String,
    },
    /// `RUNWAY_STORAGE_BUDGET` holds a value [`parse`] refuses.
    #[error("{VARIABLE} is not a byte size: {value}")]
    NotAByteSize {
        /// The value that was refused.
        value: String,
        /// Why [`parse`] refused it.
        #[source]
        source: Box<Error>,
    },
    /// `RUNWAY_STORAGE_BUDGET` holds text that is not UTF-8.
    #[error("reading {VARIABLE}")]
    Environment(#[source] std::env::VarError),
}

/// The budget from `RUNWAY_STORAGE_BUDGET`, in bytes; `None` when unset.
///
/// # Errors
///
/// Returns [`Error::NotAByteSize`] when the variable holds a value [`parse`]
/// refuses, and [`Error::Environment`] when it is not UTF-8.
pub fn from_env() -> Result<Option<Bytes>, Error> {
    from_value(std::env::var(VARIABLE))
}

fn from_value(
    value: std::result::Result<String, std::env::VarError>,
) -> Result<Option<Bytes>, Error> {
    match value {
        Ok(value) => parse(&value)
            .map(Some)
            .map_err(|source| Error::NotAByteSize {
                value,
                source: Box::new(source),
            }),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(source) => Err(Error::Environment(source)),
    }
}

/// A whole number, then an optional unit; no unit means bytes.
///
/// # Errors
///
/// Returns [`Error::WholeNumber`] when the number or unit is unreadable, and
/// [`Error::TooLarge`] when the value is more than `i64::MAX` bytes.
pub fn parse(value: &str) -> Result<Bytes, Error> {
    let (digits, unit) = UNITS
        .iter()
        .find_map(|(suffix, unit)| Some((value.strip_suffix(suffix)?, *unit)))
        .unwrap_or((value, 1));
    let count: u64 = digits.parse().map_err(|source| Error::WholeNumber {
        value: value.to_string(),
        source,
    })?;
    let bytes = count
        .checked_mul(unit)
        .filter(|bytes| *bytes <= i64::MAX as u64)
        .ok_or_else(|| Error::TooLarge {
            value: value.to_string(),
        })?;
    Ok(Bytes::new(bytes as i64).expect("checked against i64::MAX"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_number_without_a_unit_is_bytes() {
        assert_eq!(parse("500").expect("500 is a byte size"), 500);
    }

    #[test]
    fn the_decimal_units_are_powers_of_1000() {
        assert_eq!(parse("10GB").expect("10GB is a byte size"), 10_000_000_000);
        assert_eq!(parse("2KB").expect("2KB is a byte size"), 2_000);
        assert_eq!(parse("3MB").expect("3MB is a byte size"), 3_000_000);
        assert_eq!(parse("4TB").expect("4TB is a byte size"), 4_000_000_000_000);
    }

    #[test]
    fn the_binary_units_are_powers_of_1024() {
        assert_eq!(
            parse("10GiB").expect("10GiB is a byte size"),
            10 * 1024 * 1024 * 1024
        );
        assert_eq!(parse("2KiB").expect("2KiB is a byte size"), 2 * 1024);
        assert_eq!(parse("3MiB").expect("3MiB is a byte size"), 3 << 20);
        assert_eq!(parse("4TiB").expect("4TiB is a byte size"), 4 << 40);
    }

    #[test]
    fn an_unset_budget_is_no_limit_but_a_value_that_is_not_utf8_is_not_unset() {
        assert_eq!(
            from_value(Err(std::env::VarError::NotPresent)).expect("unset is no limit"),
            None
        );
        let not_unicode = std::env::VarError::NotUnicode("10GB".into());
        assert!(
            from_value(Err(not_unicode)).is_err(),
            "a value that is not UTF-8 is not a byte size"
        );
    }

    #[test]
    fn a_fraction_an_unknown_unit_or_no_number_is_not_a_byte_size() {
        for value in ["ten", "1.5TB", "10XB", "", "GB", "-5", "10kb"] {
            assert!(parse(value).is_err(), "{value:?} is not a byte size");
        }
    }
}

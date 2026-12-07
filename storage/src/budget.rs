//! The Storage Budget: the most bytes of Renditions the catalogue may hold.
//!
//! `RUNWAY_STORAGE_BUDGET` is a whole number of bytes, or a number with a
//! suffix: `KB`, `MB`, `GB`, `TB` are powers of 1000, and `KiB`, `MiB`, `GiB`,
//! `TiB` are powers of 1024. Unset means no limit. The Admin Console's budget form and JSON API parse with [`parse`], so an Admin can set exactly what the Worker accepts in its environment.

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
        value: String,
        #[source]
        source: std::num::ParseIntError,
    },
    /// The value times its unit is more than `i64::MAX` bytes.
    #[error("{value:?} is too large a Storage Budget")]
    TooLarge { value: String },
    /// `RUNWAY_STORAGE_BUDGET` holds a value [`parse`] refuses.
    #[error("{VARIABLE} is not a byte size: {value}")]
    NotAByteSize {
        value: String,
        #[source]
        source: Box<Error>,
    },
    /// `RUNWAY_STORAGE_BUDGET` holds text that is not UTF-8.
    #[error("reading {VARIABLE}")]
    Environment(#[source] std::env::VarError),
}

/// The budget from `RUNWAY_STORAGE_BUDGET`, in bytes; `None` when unset.
pub fn from_env() -> Result<Option<i64>, Error> {
    from_value(std::env::var(VARIABLE))
}

fn from_value(
    value: std::result::Result<String, std::env::VarError>,
) -> Result<Option<i64>, Error> {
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
pub fn parse(value: &str) -> Result<i64, Error> {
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
    Ok(bytes as i64)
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

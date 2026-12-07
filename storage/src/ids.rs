//! The catalogue's record ids, each its own type so the compiler keeps them
//! apart. Postgres and JSON see them as the integers they wrap.

use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

macro_rules! id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            sqlx::Type,
            serde::Serialize,
            serde::Deserialize,
        )]
        #[sqlx(transparent)]
        #[serde(transparent)]
        pub struct $name(i64);

        impl $name {
            /// The id with this value. Call it where Postgres, a cursor or a
            /// query string has parsed an integer into a record id.
            pub const fn new(id: i64) -> Self {
                Self(id)
            }

            /// The integer Postgres and JSON use for this id.
            pub const fn get(self) -> i64 {
                self.0
            }
        }

        impl From<i64> for $name {
            fn from(id: i64) -> Self {
                Self(id)
            }
        }

        impl From<$name> for i64 {
            fn from(id: $name) -> Self {
                id.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = ParseIntError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                text.parse().map(Self)
            }
        }
    };
}

id! {
    /// A Designer's id.
    DesignerId
}

id! {
    /// A Collection's id.
    CollectionId
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_parses_and_prints_as_its_integer() {
        let id: DesignerId = "42".parse().expect("a whole number is an id");
        assert_eq!(id.get(), 42);
        assert_eq!(id.to_string(), "42");
    }
}

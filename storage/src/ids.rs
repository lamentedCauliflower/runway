//! The record ids of the catalogue and the Console, each its own type so the
//! compiler keeps them apart. Postgres and JSON see them as the integers they
//! wrap.

use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

macro_rules! id {
    ($(#[$meta:meta])* $name:ident over $integer:ty) => {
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
        pub struct $name($integer);

        impl $name {
            /// The id with this value. Call it where Postgres, a cursor or a
            /// query string has parsed an integer into a record id.
            pub const fn new(id: $integer) -> Self {
                Self(id)
            }

            /// The integer Postgres and JSON use for this id.
            pub const fn get(self) -> $integer {
                self.0
            }
        }

        impl From<$name> for $integer {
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
    DesignerId over i64
}

id! {
    /// A Collection's id.
    CollectionId over i64
}

id! {
    /// An Image Collection's id.
    ImageCollectionId over i64
}

id! {
    /// An Image's id.
    ImageId over i64
}

id! {
    /// A Source's id.
    SourceId over i16
}

id! {
    /// An Admin's id.
    AdminId over i64
}

id! {
    /// A Client's id.
    ClientId over i64
}

id! {
    /// An API key's id.
    ApiKeyId over i64
}

id! {
    /// An audit action's id.
    AdminActionId over i64
}

id! {
    /// A City's id.
    CityId over i32
}

id! {
    /// A listing page work unit's id.
    ListingPageId over i64
}

id! {
    /// An Image Collection Fetch work unit's id.
    ImageCollectionFetchId over i64
}

id! {
    /// An Image download work unit's id.
    ImageDownloadId over i64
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

    #[test]
    fn every_catalogue_id_parses_and_prints_as_its_integer() {
        let collection: CollectionId = "1".parse().expect("a whole number is an id");
        let image_collection: ImageCollectionId = "2".parse().expect("a whole number is an id");
        let image: ImageId = "3".parse().expect("a whole number is an id");
        let source: SourceId = "4".parse().expect("a smallint is a Source id");
        let city: CityId = "5".parse().expect("an integer is a City id");
        assert_eq!(
            (
                collection.get(),
                image_collection.get(),
                image.get(),
                source.get(),
                city.get()
            ),
            (1, 2, 3, 4, 5)
        );
        assert_eq!(
            (
                collection.to_string(),
                image_collection.to_string(),
                image.to_string(),
                source.to_string(),
                city.to_string()
            ),
            (
                "1".to_string(),
                "2".to_string(),
                "3".to_string(),
                "4".to_string(),
                "5".to_string()
            )
        );
    }

    #[test]
    fn every_work_unit_id_parses_and_prints_as_its_integer() {
        let listing: ListingPageId = "6".parse().expect("a whole number is an id");
        let fetch: ImageCollectionFetchId = "7".parse().expect("a whole number is an id");
        let download: ImageDownloadId = "8".parse().expect("a whole number is an id");
        assert_eq!((listing.get(), fetch.get(), download.get()), (6, 7, 8));
        assert_eq!(
            (listing.to_string(), fetch.to_string(), download.to_string()),
            ("6".to_string(), "7".to_string(), "8".to_string())
        );
    }

    #[test]
    fn every_console_id_parses_and_prints_as_its_integer() {
        let admin: AdminId = "5".parse().expect("a whole number is an id");
        let client: ClientId = "6".parse().expect("a whole number is an id");
        let api_key: ApiKeyId = "7".parse().expect("a whole number is an id");
        let action: AdminActionId = "8".parse().expect("a whole number is an id");
        assert_eq!(
            (admin.get(), client.get(), api_key.get(), action.get()),
            (5, 6, 7, 8)
        );
        assert_eq!(
            (
                admin.to_string(),
                client.to_string(),
                api_key.to_string(),
                action.to_string()
            ),
            (
                "5".to_string(),
                "6".to_string(),
                "7".to_string(),
                "8".to_string()
            )
        );
    }
}

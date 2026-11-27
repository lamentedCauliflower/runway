//! The Crawl Order: the key the Worker enqueues Fetch work under, so the
//! Image Collections are fetched in the order the Operator asked for.

use anyhow::{Result, bail};
use runway_storage::{Season, SeasonTerm};
use sha2::{Digest, Sha256};

/// How the Worker orders the Image Collections it fetches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrawlOrder {
    Oldest,
    Random { seed: u64 },
}

impl CrawlOrder {
    /// `RUNWAY_CRAWL_ORDER`, with the seed `RUNWAY_CRAWL_SEED` gives.
    pub fn parse(value: &str, seed: u64) -> Result<Self> {
        match value {
            "oldest" => Ok(Self::Oldest),
            "random" => Ok(Self::Random { seed }),
            other => bail!("RUNWAY_CRAWL_ORDER must be oldest or random, not {other}"),
        }
    }

    /// One Image Collection's order key: the smallest key is fetched first, and
    /// an Image download inherits its Image Collection's key.
    pub fn key(self, source: &str, source_ref: &str, season: Season) -> i64 {
        match self {
            // The Season's year and term, then the Source's own id for the
            // Image Collection, so a Season has one stable order.
            Self::Oldest => {
                let term = match season.term {
                    SeasonTerm::YearOnly => 0,
                    SeasonTerm::Cruise => 1,
                    SeasonTerm::SpringSummer => 2,
                    SeasonTerm::Prefall => 3,
                    SeasonTerm::FallWinter => 4,
                };
                let season = (i64::from(season.year) - 1900) * 5 + term;
                let tiebreak = digest(&[source.as_bytes(), b"\0", source_ref.as_bytes()]);
                let within =
                    u32::from_be_bytes(tiebreak[..4].try_into().expect("sha256 is 32 bytes"));
                (season << 32) | i64::from(within)
            }
            // A fixed algorithm, so every run and every build agrees on the
            // order: never `DefaultHasher`, whose output may change between
            // Rust releases.
            Self::Random { seed } => {
                let bytes = digest(&[
                    &seed.to_be_bytes(),
                    source.as_bytes(),
                    b"\0",
                    source_ref.as_bytes(),
                ]);
                i64::from_be_bytes(bytes[..8].try_into().expect("sha256 is 32 bytes"))
            }
        }
    }
}

fn digest(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn season(year: i16, term: SeasonTerm) -> Season {
        Season { year, term }
    }

    fn key(order: CrawlOrder, year: i16, term: SeasonTerm) -> i64 {
        order.key("firstview", "58096", season(year, term))
    }

    #[test]
    fn oldest_puts_the_earlier_year_first() {
        let old = key(CrawlOrder::Oldest, 1989, SeasonTerm::FallWinter);
        let new = key(CrawlOrder::Oldest, 2027, SeasonTerm::SpringSummer);
        assert!(old < new, "{old} is before {new}");
    }

    #[test]
    fn oldest_orders_one_year_by_its_terms() {
        let keys = [
            SeasonTerm::YearOnly,
            SeasonTerm::Cruise,
            SeasonTerm::SpringSummer,
            SeasonTerm::Prefall,
            SeasonTerm::FallWinter,
        ]
        .map(|term| key(CrawlOrder::Oldest, 2026, term));
        assert!(
            keys.windows(2).all(|pair| pair[0] < pair[1]),
            "the enum's declared order, oldest to newest: {keys:?}"
        );
        assert!(
            keys[4] < key(CrawlOrder::Oldest, 2027, SeasonTerm::YearOnly),
            "every term of a year comes before the next year"
        );
    }

    #[test]
    fn oldest_breaks_a_tie_by_the_source_id() {
        let one =
            CrawlOrder::Oldest.key("firstview", "58096", season(2027, SeasonTerm::SpringSummer));
        let other =
            CrawlOrder::Oldest.key("firstview", "58097", season(2027, SeasonTerm::SpringSummer));
        assert_ne!(one, other, "two Image Collections of one Season keep apart");
    }

    #[test]
    fn the_random_key_for_a_seed_and_source_id_is_pinned() {
        // sha256(42_u64.to_be_bytes() ++ "firstview" ++ 0 ++ "58096")'s first
        // 8 bytes, an independent source of truth for the fixed algorithm.
        assert_eq!(
            key(
                CrawlOrder::Random { seed: 42 },
                2027,
                SeasonTerm::SpringSummer
            ),
            -6220545082590778899
        );
    }

    #[test]
    fn another_seed_gives_another_key() {
        assert_ne!(
            key(
                CrawlOrder::Random { seed: 42 },
                2027,
                SeasonTerm::SpringSummer
            ),
            key(
                CrawlOrder::Random { seed: 43 },
                2027,
                SeasonTerm::SpringSummer
            )
        );
    }
}

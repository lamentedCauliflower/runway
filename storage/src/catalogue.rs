//! The Catalogue API's reads: the only queries `runway-api` makes, kept here
//! so the API crate never talks to Postgres itself.
//!
//! Every read follows the catalogue's visibility rules: a merged record is
//! never listed, a Hidden one and everything under it are absent, and a
//! merged id resolves to the survivor (migrations 0002 and 0012).

use anyhow::{Context, Result};

use crate::{Category, City, Collection, Designer, Gender, Season, SeasonTerm, Storage};

/// Where a Designer page stopped: the keyset position `(normalise_name, id)`.
///
/// The API makes it opaque; the storage crate returns it so the next page
/// continues exactly where this one ended, with no offset and no repetition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignerPosition {
    pub normalised_name: String,
    pub id: i64,
}

/// Where a ranked Designer search stopped: the trigram distance, then the
/// normalised name and id that break its ties.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignerSearchPosition {
    pub distance: f32,
    pub normalised_name: String,
    pub id: i64,
}

/// One page of surviving, visible Designers, in normalised name order, and
/// the position to continue after when there are more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignerPage {
    pub designers: Vec<Designer>,
    pub next: Option<DesignerPosition>,
}

/// One page of a ranked search, closest first, and where to continue.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignerSearchPage {
    pub designers: Vec<Designer>,
    pub next: Option<DesignerSearchPosition>,
}

/// One Designer with the visible Collections of it and of every Designer
/// merged into it, newest Season first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignerWithCollections {
    pub designer: Designer,
    pub collections: Vec<Collection>,
}

impl Storage {
    /// The Client an unrevoked API key belongs to, or `None` when no key has
    /// that sha256 or the key is revoked. `api_key_client()` (0009) is the
    /// only lookup, so a revoked key stops working at once.
    pub async fn api_key_client(&self, key_hash: &[u8]) -> Result<Option<i64>> {
        sqlx::query_scalar!(
            r#"SELECT api_key_client($1::sha256_digest) AS "client_id""#,
            key_hash
        )
        .fetch_one(&self.pool)
        .await
        .context("reading the Client of an API key")
    }

    /// The stored object a sha256 names, when some visible Image uses it.
    /// `None` covers both an unknown object and one every Image using it hides.
    pub async fn catalogue_rendition(&self, sha256: &[u8]) -> Result<Option<String>> {
        sqlx::query_scalar!(
            r#"
            SELECT content_type::text AS "content_type!"
              FROM stored_object
             WHERE sha256 = $1::bytea::sha256_digest
               AND stored_object_visible($1::bytea::sha256_digest)
            "#,
            sha256
        )
        .fetch_optional(&self.pool)
        .await
        .context("reading a visible stored object")
    }

    /// Up to `limit` surviving, visible Designers after `after`, in normalised
    /// name order. When more follow, the page's `next` is where to resume.
    pub async fn catalogue_designers(
        &self,
        after: Option<&DesignerPosition>,
        limit: i64,
    ) -> Result<DesignerPage> {
        let name = after.map(|position| position.normalised_name.as_str());
        let id = after.map_or(0, |position| position.id);
        let mut rows = sqlx::query!(
            r#"
            SELECT d.id AS "id!",
                   d.name::text AS "name!",
                   normalise_name(d.name) AS "normalised_name!"
              FROM designer d
             WHERE d.merged_into_id IS NULL
               AND NOT EXISTS (
                   SELECT 1 FROM designer_hidden h WHERE h.designer_id = d.id
               )
               AND ($1::text IS NULL OR (normalise_name(d.name), d.id) > ($1, $2))
             ORDER BY normalise_name(d.name), d.id
             LIMIT $3
            "#,
            name,
            id,
            limit + 1
        )
        .fetch_all(&self.pool)
        .await
        .context("reading a page of the Designers")?;

        let mut designers = Vec::with_capacity(rows.len().min(limit as usize));
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| DesignerPosition {
                normalised_name: row.normalised_name.clone(),
                id: row.id,
            })
        } else {
            None
        };
        for row in rows {
            designers.push(Designer {
                id: row.id,
                name: row.name,
            });
        }
        Ok(DesignerPage { designers, next })
    }

    /// Up to `limit` surviving, visible Designers nearest by trigram distance
    /// of their normalised name to the normalised `query`, closest first, after
    /// `after`. 0013's GiST index serves the `<->` ordering. When more follow,
    /// the page's `next` is where to resume.
    pub async fn catalogue_designers_search(
        &self,
        query: &str,
        after: Option<&DesignerSearchPosition>,
        limit: i64,
    ) -> Result<DesignerSearchPage> {
        let (distance, name, id) = match after {
            Some(position) => (
                Some(position.distance),
                Some(position.normalised_name.as_str()),
                Some(position.id),
            ),
            None => (None, None, None),
        };
        let mut rows = sqlx::query!(
            r#"
            SELECT d.id AS "id!",
                   d.name::text AS "name!",
                   normalise_name(d.name) AS "normalised_name!",
                   normalise_name(d.name) <-> normalise_name($1::text) AS "distance!"
              FROM designer d
             WHERE d.merged_into_id IS NULL
               AND NOT EXISTS (
                   SELECT 1 FROM designer_hidden h WHERE h.designer_id = d.id
               )
               AND ($2::real IS NULL
                    OR normalise_name(d.name) <-> normalise_name($1::text) > $2
                    OR (normalise_name(d.name) <-> normalise_name($1::text) = $2
                        AND (normalise_name(d.name), d.id) > ($3::text, $4::bigint)))
             ORDER BY normalise_name(d.name) <-> normalise_name($1::text),
                      normalise_name(d.name),
                      d.id
             LIMIT $5
            "#,
            query,
            distance,
            name,
            id,
            limit + 1
        )
        .fetch_all(&self.pool)
        .await
        .context("searching the Designers")?;

        let mut designers = Vec::with_capacity(rows.len().min(limit as usize));
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| DesignerSearchPosition {
                distance: row.distance,
                normalised_name: row.normalised_name.clone(),
                id: row.id,
            })
        } else {
            None
        };
        for row in rows {
            designers.push(Designer {
                id: row.id,
                name: row.name,
            });
        }
        Ok(DesignerSearchPage { designers, next })
    }

    /// One visible Designer, resolved to its Merge chain's survivor, with the
    /// visible Collections of the survivor and of every Designer merged into
    /// it, newest Season first. `None` when the id is unknown or Hidden, itself
    /// or through its chain.
    pub async fn catalogue_designer(&self, id: i64) -> Result<Option<DesignerWithCollections>> {
        let designer = sqlx::query!(
            r#"
            WITH RECURSIVE chain (id, merged_into_id) AS (
                SELECT d.id, d.merged_into_id
                  FROM designer d
                 WHERE d.id = $1
                UNION
                SELECT d.id, d.merged_into_id
                  FROM designer d
                  JOIN chain ON d.id = chain.merged_into_id
            )
            SELECT d.id AS "id!",
                   d.name::text AS "name!"
              FROM designer d
             WHERE d.id = (SELECT id FROM chain WHERE merged_into_id IS NULL)
               AND designer_visible($1)
            "#,
            id
        )
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("reading Designer {id}"))?;
        let Some(designer) = designer else {
            return Ok(None);
        };

        let rows = sqlx::query!(
            r#"
            WITH RECURSIVE designers (id) AS (
                SELECT $1::bigint
                UNION
                SELECT d.id
                  FROM designer d
                  JOIN designers ON d.merged_into_id = designers.id
            ),
            collections (id, merged_into_id) AS (
                SELECT c.id, c.merged_into_id
                  FROM collection c
                 WHERE c.designer_id IN (SELECT id FROM designers)
                UNION
                SELECT c.id, c.merged_into_id
                  FROM collection c
                  JOIN collections ch ON c.id = ch.merged_into_id
            )
            SELECT c.id AS "id!",
                   c.season_year::smallint AS "season_year!",
                   c.season_term AS "season_term!: SeasonTerm",
                   c.category AS "category!: Category",
                   c.gender AS "gender!: Gender",
                   city.country::text AS "country",
                   city.name::text AS "city_name"
              FROM collections ch
              JOIN collection c ON c.id = ch.id AND c.merged_into_id IS NULL
              LEFT JOIN collection_city cc ON cc.collection_id = c.id
              LEFT JOIN city ON city.id = cc.city_id
             WHERE collection_visible(c.id)
             ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC
            "#,
            designer.id
        )
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("reading Designer {}'s Collections", designer.id))?;

        let collections = rows
            .into_iter()
            .map(|row| Collection {
                id: row.id,
                season: Season {
                    year: row.season_year,
                    term: row.season_term,
                },
                category: row.category,
                gender: row.gender,
                city: match (row.country, row.city_name) {
                    (Some(country), Some(name)) => Some(City { country, name }),
                    _ => None,
                },
            })
            .collect();
        Ok(Some(DesignerWithCollections {
            designer: Designer {
                id: designer.id,
                name: designer.name,
            },
            collections,
        }))
    }
}

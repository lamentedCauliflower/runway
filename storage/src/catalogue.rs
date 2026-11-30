//! The Catalogue API's reads: the only queries `runway-api` makes, kept here
//! so the API crate never talks to Postgres itself.
//!
//! Every read follows the catalogue's visibility rules: a merged record is
//! never listed, a Hidden one and everything under it are absent, and a
//! merged id resolves to the survivor (migrations 0002 and 0012).

use anyhow::{Context, Result};

use crate::{Designer, Storage};

/// Where a Designer page stopped: the keyset position `(normalise_name, id)`.
///
/// The API makes it opaque; the storage crate returns it so the next page
/// continues exactly where this one ended, with no offset and no repetition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignerPosition {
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
}

//! The Catalogue API's reads: the only queries `runway-api` makes, kept here
//! so the API crate never talks to Postgres itself.
//!
//! Every read follows the catalogue's visibility rules: a merged record is
//! never listed, a Hidden one and everything under it are absent, and a
//! merged id resolves to the survivor (migrations 0002 and 0012).

use crate::{
    Bytes, Category, CityId, ClientId, CollectionId, Designer, DesignerId, Gender,
    ImageCollectionId, ImageCollectionKind, ImageId, Season, SeasonTerm, Storage,
};

/// Why reading the Catalogue failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The database could not be read.
    #[error("{operation}")]
    Database {
        /// The read that failed, for the log line.
        operation: String,
        /// What Postgres said.
        #[source]
        source: sqlx::Error,
    },
}

impl From<sqlx::Error> for Error {
    fn from(source: sqlx::Error) -> Self {
        Self::Database {
            operation: "acquiring a Postgres connection".to_string(),
            source,
        }
    }
}

impl Error {
    fn database(operation: impl Into<String>) -> impl FnOnce(sqlx::Error) -> Self {
        move |source| Self::Database {
            operation: operation.into(),
            source,
        }
    }
}

/// A City as the filter offers it: its id joins a Collection to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueCity {
    /// The City's id, which the Collection filter takes.
    pub id: CityId,
    /// The city's name.
    pub name: String,
    /// The country's name.
    pub country: String,
}

/// One surviving, visible Collection, with its Designer resolved through the
/// Merge chain and its City when it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueCollection {
    /// The Collection's id.
    pub id: CollectionId,
    /// Its Designer, resolved through the Merge chain.
    pub designer: Designer,
    /// Its Season.
    pub season: Season,
    /// Its category.
    pub category: Category,
    /// Its gender.
    pub gender: Gender,
    /// The City it was shown in, when one is recorded.
    pub city: Option<CatalogueCity>,
    /// The Image that is its Cover, when the read selected one. The Image
    /// reads leave it `None`: an Image item's Collection carries no Cover.
    pub cover: Option<ImageId>,
}

/// One of a Collection's visible Image Collections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionImageCollection {
    /// The Image Collection's id.
    pub id: ImageCollectionId,
    /// What kind of Image Collection it is.
    pub kind: ImageCollectionKind,
}

/// One Collection with its visible Image Collections, those of the Collections
/// merged into it included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueCollectionDetail {
    /// The Collection itself.
    pub collection: CatalogueCollection,
    /// Its visible Image Collections.
    pub image_collections: Vec<CollectionImageCollection>,
}

/// One stored size of an Image, with the facts about its stored bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueRendition {
    /// The sha256 of its bytes, which also names their object.
    pub sha256: [u8; 32],
    /// Its width in pixels.
    pub width: i32,
    /// Its height in pixels.
    pub height: i32,
    /// The size of its bytes.
    pub byte_size: Bytes,
    /// Its MIME type.
    pub content_type: String,
}

/// One visible Image with both Renditions, its Image Collection and its
/// Collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueImage {
    /// The Image's id.
    pub id: ImageId,
    /// Its position on the page.
    pub position: i32,
    /// The Image Collection it belongs to.
    pub image_collection: CollectionImageCollection,
    /// The Collection it belongs to.
    pub collection: CatalogueCollection,
    /// Its thumbnail Rendition.
    pub thumbnail: CatalogueRendition,
    /// Its full Rendition.
    pub full: CatalogueRendition,
}

/// Where an Images page stopped: the keyset position `(position, id)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImagePosition {
    /// The Image's position on the page.
    pub position: i32,
    /// The Image's id.
    pub id: ImageId,
}

/// One page of an Image Collection's Images, in position order, and the
/// position to continue after when there are more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePage {
    /// The page's Images.
    pub images: Vec<CatalogueImage>,
    /// Where to continue after this page, when there are more.
    pub next: Option<ImagePosition>,
}

/// The filters `GET /v1/collections` accepts; each is optional.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CollectionFilter {
    /// Keep only this Designer's Collections.
    pub designer: Option<DesignerId>,
    /// Keep only this Season year's Collections.
    pub season_year: Option<i16>,
    /// Keep only this Season term's Collections.
    pub season_term: Option<SeasonTerm>,
    /// Keep only this category's Collections.
    pub category: Option<Category>,
    /// Keep only this gender's Collections.
    pub gender: Option<Gender>,
    /// Keep only Collections shown in this City.
    pub city: Option<CityId>,
}

/// The filters `GET /v1/images` accepts: the Collection filters and an Image
/// Collection's kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageFeedFilter {
    /// The Collection filters.
    pub collection: CollectionFilter,
    /// Keep only this kind of Image Collection.
    pub kind: Option<ImageCollectionKind>,
}

/// Where a newest-first Image feed page stopped: the survivor Collection's
/// Season and id, then the Image Collection, the position and the Image id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewestImagePosition {
    /// The survivor Collection's Season year.
    pub season_year: i16,
    /// The survivor Collection's Season term.
    pub season_term: SeasonTerm,
    /// The survivor Collection's id.
    pub collection_id: CollectionId,
    /// The Image Collection's id.
    pub image_collection_id: ImageCollectionId,
    /// The Image's position on the page.
    pub position: i32,
    /// The Image's id.
    pub id: ImageId,
}

/// One page of the newest-first Image feed and where to continue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewestImagePage {
    /// The page's Images.
    pub images: Vec<CatalogueImage>,
    /// Where to continue after this page, when there are more.
    pub next: Option<NewestImagePosition>,
}

/// Where a shuffled Image feed stopped: the Image's shuffle key and id, the
/// seed's start key, and whether the walk has wrapped to the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShuffleImagePosition {
    /// The Image's shuffle key.
    pub key: i64,
    /// The Image's id.
    pub id: ImageId,
    /// The seed's start key.
    pub start_key: i64,
    /// Whether the walk has wrapped to the start.
    pub wrapped: bool,
}

/// One page of the shuffled Image feed and where to continue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShuffleImagePage {
    /// The page's Images.
    pub images: Vec<CatalogueImage>,
    /// Where to continue after this page, when there are more.
    pub next: Option<ShuffleImagePosition>,
}

/// Where a Collections page stopped: the keyset position
/// `(season_year, season_term, id)` in newest-first order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectionPosition {
    /// The Collection's Season year.
    pub season_year: i16,
    /// The Collection's Season term.
    pub season_term: SeasonTerm,
    /// The Collection's id.
    pub id: CollectionId,
}

/// One page of Collections, newest Season first, and the position to continue
/// after when there are more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionPage {
    /// The page's Collections.
    pub collections: Vec<CatalogueCollection>,
    /// Where to continue after this page, when there are more.
    pub next: Option<CollectionPosition>,
}

/// Where a Designer page stopped: the keyset position `(normalise_name, id)`.
///
/// The API makes it opaque; the storage crate returns it so the next page
/// continues exactly where this one ended, with no offset and no repetition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignerPosition {
    /// The Designer's normalised name.
    pub normalised_name: String,
    /// The Designer's id.
    pub id: DesignerId,
}

/// One surviving, visible Designer with the Image that is its Cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueDesigner {
    /// The Designer.
    pub designer: Designer,
    /// The Image that is its Cover, or `None` when it has none.
    pub cover: Option<ImageId>,
}

/// One page of surviving, visible Designers, in normalised name order, and
/// the position to continue after when there are more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignerPage {
    /// The page's Designers.
    pub designers: Vec<CatalogueDesigner>,
    /// Where to continue after this page, when there are more.
    pub next: Option<DesignerPosition>,
}

/// Where a ranked Designer search stopped: the trigram distance, then the
/// normalised name and id that break its ties.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignerSearchPosition {
    /// The trigram distance that ranked it.
    pub distance: f32,
    /// The Designer's normalised name.
    pub normalised_name: String,
    /// The Designer's id.
    pub id: DesignerId,
}

/// One page of a ranked search, closest first, and where to continue.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignerSearchPage {
    /// The page's Designers, closest first.
    pub designers: Vec<CatalogueDesigner>,
    /// Where to continue after this page, when there are more.
    pub next: Option<DesignerSearchPosition>,
}

/// One Designer with the visible Collections of it and of every Designer
/// merged into it, newest Season first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesignerWithCollections {
    /// The Designer.
    pub designer: Designer,
    /// The Image that is its Cover, or `None` when it has none.
    pub cover: Option<ImageId>,
    /// Its visible Collections and those of every Designer merged into it.
    pub collections: Vec<CatalogueCollection>,
    /// The Cover Image of each Collection that has one, as an item shows it.
    pub cover_images: Vec<CatalogueImage>,
}

impl Storage {
    /// The Client an unrevoked API key belongs to, or `None` when no key has
    /// that sha256 or the key is revoked. `api_key_client()` (0009) is the
    /// only lookup, so a revoked key stops working at once.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn api_key_client(&self, key_hash: &[u8]) -> Result<Option<ClientId>, Error> {
        sqlx::query_scalar!(
            r#"SELECT api_key_client($1::sha256_digest) AS "client_id""#,
            key_hash
        )
        .fetch_one(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading the Client of an API key"))
        .map(|id| id.map(ClientId::new))
    }

    /// The stored object a sha256 names, when some visible Image uses it.
    /// `None` covers both an unknown object and one every Image using it hides.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_rendition(&self, sha256: &[u8]) -> Result<Option<String>, Error> {
        sqlx::query_scalar!(
            r#"
            SELECT content_type::text AS "content_type!"
              FROM stored_object
             WHERE sha256 = $1::bytea::sha256_digest
               AND stored_object_visible($1::bytea::sha256_digest)
            "#,
            sha256
        )
        .fetch_optional(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading a visible stored object"))
    }

    /// Up to `limit` surviving, visible Designers after `after`, in normalised
    /// name order. When more follow, the page's `next` is where to resume.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_designers(
        &self,
        after: Option<&DesignerPosition>,
        limit: i64,
    ) -> Result<DesignerPage, Error> {
        let name = after.map(|position| position.normalised_name.as_str());
        let id = after.map_or(DesignerId::new(0), |position| position.id);
        let mut rows = sqlx::query!(
            r#"
            SELECT d.id AS "id!",
                   d.name::text AS "name!",
                   normalise_name(d.name) AS "normalised_name!",
                   designer_cover(d.id) AS "cover_id?"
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
            id.get(),
            limit + 1
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading a page of the Designers"))?;

        let mut designers = Vec::with_capacity(rows.len().min(limit as usize));
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| DesignerPosition {
                normalised_name: row.normalised_name.clone(),
                id: DesignerId::new(row.id),
            })
        } else {
            None
        };
        for row in rows {
            designers.push(CatalogueDesigner {
                designer: Designer {
                    id: DesignerId::new(row.id),
                    name: row.name,
                },
                cover: row.cover_id.map(ImageId::new),
            });
        }
        Ok(DesignerPage { designers, next })
    }

    /// Up to `limit` surviving, visible Designers nearest by trigram distance
    /// of their normalised name to the normalised `query`, closest first, after
    /// `after`. 0013's GiST index serves the `<->` ordering. When more follow,
    /// the page's `next` is where to resume.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_designers_search(
        &self,
        query: &str,
        after: Option<&DesignerSearchPosition>,
        limit: i64,
    ) -> Result<DesignerSearchPage, Error> {
        let (distance, name, id) = match after {
            Some(position) => (
                Some(position.distance),
                Some(position.normalised_name.as_str()),
                Some(position.id.get()),
            ),
            None => (None, None, None),
        };
        let mut rows = sqlx::query!(
            r#"
            SELECT d.id AS "id!",
                   d.name::text AS "name!",
                   normalise_name(d.name) AS "normalised_name!",
                   normalise_name(d.name) <-> normalise_name($1::text) AS "distance!",
                   designer_cover(d.id) AS "cover_id?"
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
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("searching the Designers"))?;

        let mut designers = Vec::with_capacity(rows.len().min(limit as usize));
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| DesignerSearchPosition {
                distance: row.distance,
                normalised_name: row.normalised_name.clone(),
                id: DesignerId::new(row.id),
            })
        } else {
            None
        };
        for row in rows {
            designers.push(CatalogueDesigner {
                designer: Designer {
                    id: DesignerId::new(row.id),
                    name: row.name,
                },
                cover: row.cover_id.map(ImageId::new),
            });
        }
        Ok(DesignerSearchPage { designers, next })
    }

    /// One visible Designer, resolved to its Merge chain's survivor, with the
    /// visible Collections of the survivor and of every Designer merged into
    /// it, newest Season first, and the item of each Collection's Cover. `None`
    /// when the id is unknown or Hidden, itself or through its chain. One
    /// statement.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_designer(
        &self,
        id: DesignerId,
    ) -> Result<Option<DesignerWithCollections>, Error> {
        // One statement. `found` is the survivor, read from visible_designer
        // (0031) by the requested id: a row exists exactly when the Designer is
        // visible. The Collections are the survivors of the Collections of the
        // survivor's merged tree, walked through collection_designer_id_idx and
        // collection_pkey with the columns carried along. A survivor is visible
        // when it has a Cover row, because 0028 stores a Cover only for a
        // visible Collection, and otherwise when visible_collection (0031) has
        // its row, so the second probe is paid only by a Collection without a
        // Cover. Every probe is a LATERAL with
        // OFFSET 0, the fence 0029 uses: a recursive CTE's row count is a guess,
        // and without the fence the planner hashes whole tables instead. The
        // Designer's Cover is the Cover of its newest Collection that has one,
        // which is what designer_cover (0029) answers, so it is read off the
        // list here instead of walking the Collections again. Each Cover's item
        // is read from 0032's stored rows in the same statement, one probe of
        // feed_image and one of feed_image_collection: an Image has both rows
        // exactly when it is visible and has both Renditions, as a Cover is.
        // That row also carries the survivor Collection's City (0032), so the
        // City is read from collection_city and city only for a Collection
        // whose Cover item is missing.
        let rows = sqlx::query!(
            r#"
            WITH RECURSIVE
                found AS (
                    SELECT d.id, d.name::text AS name
                      FROM visible_designer vd
                      JOIN designer d ON d.id = vd.survivor_id
                     WHERE vd.designer_id = $1::bigint
                ),
                designers (id) AS (
                    SELECT id FROM found
                    UNION
                    SELECT d.id
                      FROM designers s
                     CROSS JOIN LATERAL (
                         SELECT d.id
                           FROM designer d
                          WHERE d.merged_into_id = s.id
                          OFFSET 0
                     ) d
                ),
                collections (id, merged_into_id, season_year, season_term, category,
                             gender) AS (
                    SELECT c.id, c.merged_into_id, c.season_year, c.season_term,
                           c.category, c.gender
                      FROM designers x
                     CROSS JOIN LATERAL (
                         SELECT c.id, c.merged_into_id, c.season_year, c.season_term,
                                c.category, c.gender
                           FROM collection c
                          WHERE c.designer_id = x.id
                          OFFSET 0
                     ) c
                    UNION
                    SELECT c.id, c.merged_into_id, c.season_year, c.season_term,
                           c.category, c.gender
                      FROM collections ch
                     CROSS JOIN LATERAL (
                         SELECT c.id, c.merged_into_id, c.season_year, c.season_term,
                                c.category, c.gender
                           FROM collection c
                          WHERE c.id = ch.merged_into_id
                          OFFSET 0
                     ) c
                ),
                listed AS (
                    SELECT ch.id, ch.season_year, ch.season_term, ch.category, ch.gender,
                           cv.image_id AS cover_id
                      FROM collections ch
                      LEFT JOIN LATERAL (
                         SELECT cc.image_id
                           FROM collection_cover cc
                          WHERE cc.collection_id = ch.id
                          OFFSET 0
                     ) cv ON true
                      LEFT JOIN LATERAL (
                         SELECT true AS visible
                           FROM visible_collection vc
                          WHERE vc.collection_id = ch.id
                            AND cv.image_id IS NULL
                          OFFSET 0
                     ) vc ON true
                     WHERE ch.merged_into_id IS NULL
                       AND (cv.image_id IS NOT NULL OR vc.visible)
                )
            SELECT f.id AS "designer_id!",
                   f.name AS "designer_name!",
                   l.id AS "id?",
                   l.season_year::smallint AS "season_year?",
                   l.season_term AS "season_term?: SeasonTerm",
                   l.category AS "category?: Category",
                   l.gender AS "gender?: Gender",
                   COALESCE(img.city_id, ct.id) AS "city_id?",
                   COALESCE(img.city_name, ct.name)::text AS "city_name",
                   COALESCE(img.city_country, ct.country)::text AS "city_country",
                   l.cover_id AS "cover_id?",
                   img.position::integer AS "img_position?",
                   img.image_collection_id AS "img_image_collection_id?",
                   img.kind AS "img_kind?: ImageCollectionKind",
                   img.collection_id AS "img_collection_id?",
                   img.designer_id AS "img_designer_id?",
                   img.designer_name::text AS "img_designer_name",
                   img.season_year::smallint AS "img_season_year?",
                   img.season_term AS "img_season_term?: SeasonTerm",
                   img.category AS "img_category?: Category",
                   img.gender AS "img_gender?: Gender",
                   img.city_id AS "img_city_id?",
                   img.city_name::text AS "img_city_name",
                   img.city_country::text AS "img_city_country",
                   img.thumbnail_sha256::bytea AS "img_thumbnail_sha256",
                   img.thumbnail_width::integer AS "img_thumbnail_width?",
                   img.thumbnail_height::integer AS "img_thumbnail_height?",
                   img.thumbnail_byte_size::bigint AS "img_thumbnail_byte_size?",
                   img.thumbnail_content_type::text AS "img_thumbnail_content_type",
                   img.full_sha256::bytea AS "img_full_sha256",
                   img.full_width::integer AS "img_full_width?",
                   img.full_height::integer AS "img_full_height?",
                   img.full_byte_size::bigint AS "img_full_byte_size?",
                   img.full_content_type::text AS "img_full_content_type"
              FROM found f
              LEFT JOIN listed l ON true
              LEFT JOIN LATERAL (
                  SELECT fi.position, fi.thumbnail_sha256, fi.thumbnail_width,
                         fi.thumbnail_height, fi.thumbnail_byte_size,
                         fi.thumbnail_content_type, fi.full_sha256, fi.full_width,
                         fi.full_height, fi.full_byte_size, fi.full_content_type,
                         fic.image_collection_id, fic.kind, fic.collection_id,
                         fic.designer_id, fic.designer_name, fic.season_year,
                         fic.season_term, fic.category, fic.gender, fic.city_id,
                         fic.city_name, fic.city_country
                    FROM feed_image fi
                    JOIN feed_image_collection fic
                      ON fic.image_collection_id = fi.image_collection_id
                   WHERE fi.image_id = l.cover_id
                   OFFSET 0
              ) img ON true
              LEFT JOIN LATERAL (
                  SELECT ct.id, ct.name, ct.country
                    FROM collection_city cc
                    JOIN city ct ON ct.id = cc.city_id
                   WHERE cc.collection_id = l.id
                     AND l.id IS NOT NULL
                     AND img.image_collection_id IS NULL
                   OFFSET 0
              ) ct ON true
             ORDER BY l.season_year DESC, l.season_term DESC, l.id DESC
            "#,
            id.get()
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database(format!("reading Designer {id}")))?;
        let Some(first) = rows.first() else {
            return Ok(None);
        };

        let designer = Designer {
            id: DesignerId::new(first.designer_id),
            name: first.designer_name.clone(),
        };
        let mut collections = Vec::with_capacity(rows.len());
        let mut cover_images = Vec::new();
        for row in rows {
            let (Some(id), Some(year), Some(term), Some(category), Some(gender)) = (
                row.id,
                row.season_year,
                row.season_term,
                row.category,
                row.gender,
            ) else {
                continue;
            };
            collections.push(CatalogueCollection {
                id: CollectionId::new(id),
                designer: designer.clone(),
                season: Season { year, term },
                category,
                gender,
                city: city(row.city_id, row.city_name, row.city_country),
                cover: row.cover_id.map(ImageId::new),
            });
            // The Cover's item. A Cover whose stored rows are missing has no
            // item, as a Cover that the Image read left out never had.
            if let Some(image) = row.cover_id.and_then(|id| {
                Some(ImageRow {
                    id,
                    position: row.img_position?,
                    image_collection_id: row.img_image_collection_id?,
                    image_collection_kind: row.img_kind?,
                    collection_id: row.img_collection_id?,
                    designer_id: row.img_designer_id?,
                    designer_name: row.img_designer_name?,
                    season_year: row.img_season_year?,
                    season_term: row.img_season_term?,
                    category: row.img_category?,
                    gender: row.img_gender?,
                    city_id: row.img_city_id,
                    city_name: row.img_city_name,
                    city_country: row.img_city_country,
                    thumbnail_sha256: row.img_thumbnail_sha256?,
                    thumbnail_width: row.img_thumbnail_width?,
                    thumbnail_height: row.img_thumbnail_height?,
                    thumbnail_byte_size: row.img_thumbnail_byte_size?,
                    thumbnail_content_type: row.img_thumbnail_content_type?,
                    full_sha256: row.img_full_sha256?,
                    full_width: row.img_full_width?,
                    full_height: row.img_full_height?,
                    full_byte_size: row.img_full_byte_size?,
                    full_content_type: row.img_full_content_type?,
                })
            }) {
                cover_images.push(image_from_row(image));
            }
        }
        let cover = collections.iter().find_map(|collection| collection.cover);
        Ok(Some(DesignerWithCollections {
            designer,
            cover,
            collections,
            cover_images,
        }))
    }

    /// Up to `limit` surviving, visible Collections matching `filter`, newest
    /// Season first (year, then term, then id, descending), after `after`.
    /// When more follow, the page's `next` is where to resume.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_collections(
        &self,
        filter: &CollectionFilter,
        after: Option<&CollectionPosition>,
        limit: i64,
    ) -> Result<CollectionPage, Error> {
        let mut rows = sqlx::query!(
            r#"
            WITH RECURSIVE
                designer_up (id, merged_into_id) AS (
                    SELECT d.id, d.merged_into_id
                      FROM designer d
                     WHERE d.id = $1::bigint
                    UNION ALL
                    SELECT d.id, d.merged_into_id
                      FROM designer d
                      JOIN designer_up s ON d.id = s.merged_into_id
                ),
                designer_down (id) AS (
                    SELECT id FROM designer_up WHERE merged_into_id IS NULL
                    UNION ALL
                    SELECT d.id
                      FROM designer d
                      JOIN designer_down s ON d.merged_into_id = s.id
                ),
                page (id, designer_id, season_year, season_term, category, gender) AS (
                    SELECT c.id, c.designer_id, c.season_year, c.season_term,
                           c.category, c.gender
                      FROM collection c
                     WHERE c.merged_into_id IS NULL
                       AND NOT EXISTS (
                           SELECT 1 FROM collection_hidden h
                            WHERE h.collection_id = c.id
                       )
                       AND designer_visible(c.designer_id)
                       AND ($1::bigint IS NULL
                            OR c.designer_id IN (SELECT id FROM designer_down))
                       AND ($2::smallint IS NULL OR c.season_year = $2)
                       AND ($3::text IS NULL OR c.season_term = $3::text::season_term)
                       AND ($4::text IS NULL OR c.category = $4::text::category)
                       AND ($5::text IS NULL OR c.gender = $5::text::gender)
                       AND ($6::integer IS NULL OR EXISTS (
                               SELECT 1 FROM collection_city cc
                                WHERE cc.collection_id = c.id
                                  AND cc.city_id = $6
                           ))
                       AND ($7::smallint IS NULL
                            OR (c.season_year, c.season_term, c.id)
                               < ($7::smallint, $8::text::season_term, $9::bigint))
                     ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC
                     LIMIT $10
                ),
                designer_chain (from_id, id, name, merged_into_id) AS (
                    SELECT d.id, d.id, d.name::text, d.merged_into_id
                      FROM designer d
                      JOIN (SELECT DISTINCT designer_id FROM page) p
                        ON p.designer_id = d.id
                    UNION ALL
                    SELECT ch.from_id, d.id, d.name::text, d.merged_into_id
                      FROM designer d
                      JOIN designer_chain ch ON d.id = ch.merged_into_id
                )
            SELECT p.id AS "id!",
                   p.season_year::smallint AS "season_year!",
                   p.season_term AS "season_term!: SeasonTerm",
                   p.category AS "category!: Category",
                   p.gender AS "gender!: Gender",
                   ch.id AS "designer_id!",
                   ch.name AS "designer_name!",
                   ct.id AS "city_id?",
                   ct.name::text AS "city_name",
                   ct.country::text AS "city_country",
                   collection_cover(p.id) AS "cover_id?"
              FROM page p
              JOIN designer_chain ch
                ON ch.from_id = p.designer_id AND ch.merged_into_id IS NULL
              LEFT JOIN collection_city cc ON cc.collection_id = p.id
              LEFT JOIN city ct ON ct.id = cc.city_id
             ORDER BY p.season_year DESC, p.season_term DESC, p.id DESC
            "#,
            filter.designer.map(DesignerId::get),
            filter.season_year,
            filter.season_term.map(SeasonTerm::as_str),
            filter.category.map(Category::as_str),
            filter.gender.map(Gender::as_str),
            filter.city.map(CityId::get),
            after.map(|position| position.season_year),
            after.map(|position| position.season_term.as_str()),
            after.map(|position| position.id.get()),
            limit + 1
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading a page of the Collections"))?;

        let mut collections = Vec::with_capacity(rows.len().min(limit as usize));
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| CollectionPosition {
                season_year: row.season_year,
                season_term: row.season_term,
                id: CollectionId::new(row.id),
            })
        } else {
            None
        };
        for row in rows {
            collections.push(CatalogueCollection {
                id: CollectionId::new(row.id),
                designer: Designer {
                    id: DesignerId::new(row.designer_id),
                    name: row.designer_name,
                },
                season: Season {
                    year: row.season_year,
                    term: row.season_term,
                },
                category: row.category,
                gender: row.gender,
                city: city(row.city_id, row.city_name, row.city_country),
                cover: row.cover_id.map(ImageId::new),
            });
        }
        Ok(CollectionPage { collections, next })
    }

    /// Every City, in name order, so a UI can offer the filter.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_cities(&self) -> Result<Vec<CatalogueCity>, Error> {
        let rows = sqlx::query!(
            r#"
            SELECT id AS "id!",
                   name::text AS "name!",
                   country::text AS "country!"
              FROM city
             ORDER BY name, country, id
            "#
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading the Cities"))?;
        Ok(rows
            .into_iter()
            .map(|row| CatalogueCity {
                id: CityId::new(row.id),
                name: row.name,
                country: row.country,
            })
            .collect())
    }

    /// Every Season that has a visible Collection, newest first. The view
    /// `season_visible` owns which Seasons those are, so this read adds no
    /// visibility rule of its own.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_seasons(&self) -> Result<Vec<Season>, Error> {
        let rows = sqlx::query!(
            r#"
            SELECT season_year AS "season_year!",
                   season_term AS "season_term!: SeasonTerm"
              FROM season_visible
             ORDER BY season_year DESC, season_term DESC
            "#
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading the Seasons"))?;
        Ok(rows
            .into_iter()
            .map(|row| Season {
                year: row.season_year,
                term: row.season_term,
            })
            .collect())
    }

    /// One Collection, its id resolved through the Merge chain, with its
    /// visible Image Collections. `None` when the id names no visible
    /// Collection, merging a Hidden one included.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_collection(
        &self,
        id: CollectionId,
    ) -> Result<Option<CatalogueCollectionDetail>, Error> {
        let survivor = sqlx::query_scalar!(
            r#"
            WITH RECURSIVE up (id, merged_into_id) AS (
                SELECT c.id, c.merged_into_id
                  FROM collection c
                 WHERE c.id = $1
                UNION ALL
                SELECT c.id, c.merged_into_id
                  FROM collection c
                  JOIN up ON c.id = up.merged_into_id
            )
            SELECT up.id AS "id!"
              FROM up
             WHERE up.merged_into_id IS NULL AND collection_visible(up.id)
            "#,
            id.get()
        )
        .fetch_optional(&mut *self.connection().await?)
        .await
        .map_err(Error::database(format!(
            "resolving Collection {id} through its Merge chain"
        )))?;
        let Some(survivor) = survivor.map(CollectionId::new) else {
            return Ok(None);
        };

        let row = sqlx::query!(
            r#"
            WITH RECURSIVE designer_chain (from_id, id, name, merged_into_id) AS (
                SELECT d.id, d.id, d.name::text, d.merged_into_id
                  FROM designer d
                 WHERE d.id = (SELECT c.designer_id FROM collection c WHERE c.id = $1)
                UNION ALL
                SELECT ch.from_id, d.id, d.name::text, d.merged_into_id
                  FROM designer d
                  JOIN designer_chain ch ON d.id = ch.merged_into_id
            )
            SELECT c.id AS "id!",
                   c.season_year::smallint AS "season_year!",
                   c.season_term AS "season_term!: SeasonTerm",
                   c.category AS "category!: Category",
                   c.gender AS "gender!: Gender",
                   ch.id AS "designer_id!",
                   ch.name AS "designer_name!",
                   ct.id AS "city_id?",
                   ct.name::text AS "city_name",
                   ct.country::text AS "city_country",
                   collection_cover(c.id) AS "cover_id?"
              FROM collection c
              JOIN designer_chain ch
                ON ch.from_id = c.designer_id AND ch.merged_into_id IS NULL
              LEFT JOIN collection_city cc ON cc.collection_id = c.id
              LEFT JOIN city ct ON ct.id = cc.city_id
             WHERE c.id = $1
            "#,
            survivor.get()
        )
        .fetch_one(&mut *self.connection().await?)
        .await
        .map_err(Error::database(format!("reading Collection {survivor}")))?;

        let image_collections = sqlx::query!(
            r#"
            WITH RECURSIVE chain (id) AS (
                SELECT c.id
                  FROM collection c
                 WHERE c.id = $1
                UNION ALL
                SELECT c.id
                  FROM collection c
                  JOIN chain ON c.merged_into_id = chain.id
            )
            SELECT ic.id AS "id!",
                   ic.kind AS "kind!: ImageCollectionKind"
              FROM image_collection ic
             WHERE ic.collection_id IN (SELECT id FROM chain)
               AND image_collection_visible(ic.id)
             ORDER BY ic.id
            "#,
            survivor.get()
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database(format!(
            "reading Collection {survivor}'s Image Collections"
        )))?;

        Ok(Some(CatalogueCollectionDetail {
            collection: CatalogueCollection {
                id: CollectionId::new(row.id),
                designer: Designer {
                    id: DesignerId::new(row.designer_id),
                    name: row.designer_name,
                },
                season: Season {
                    year: row.season_year,
                    term: row.season_term,
                },
                category: row.category,
                gender: row.gender,
                city: city(row.city_id, row.city_name, row.city_country),
                cover: row.cover_id.map(ImageId::new),
            },
            image_collections: image_collections
                .into_iter()
                .map(|row| CollectionImageCollection {
                    id: ImageCollectionId::new(row.id),
                    kind: row.kind,
                })
                .collect(),
        }))
    }

    /// One page of a visible Image Collection's visible Images that have both
    /// Renditions, in position order, after `after`. `None` when the Image
    /// Collection is unknown or Hidden, so its list answers 404. An Image its
    /// Source no longer lists is still returned.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_image_collection_images(
        &self,
        image_collection: ImageCollectionId,
        after: Option<&ImagePosition>,
        limit: i64,
    ) -> Result<Option<ImagePage>, Error> {
        let visible = sqlx::query_scalar!(
            r#"SELECT image_collection_visible($1) AS "visible!""#,
            image_collection.get()
        )
        .fetch_one(&mut *self.connection().await?)
        .await
        .map_err(Error::database(format!(
            "reading Image Collection {image_collection}'s visibility"
        )))?;
        if !visible {
            return Ok(None);
        }

        let mut rows = self
            .catalogue_image_rows(image_collection, after, limit + 1)
            .await?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| ImagePosition {
                position: row.position,
                id: ImageId::new(row.id),
            })
        } else {
            None
        };
        Ok(Some(ImagePage {
            images: rows.into_iter().map(image_from_row).collect(),
            next,
        }))
    }

    /// One visible Image with both Renditions. `None` when the id is unknown,
    /// Hidden or short of a Rendition, so its detail answers 404.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_image(&self, id: ImageId) -> Result<Option<CatalogueImage>, Error> {
        let mut rows = self.image_rows_by_id(std::slice::from_ref(&id)).await?;
        Ok(rows.pop().map(image_from_row))
    }

    /// One page of the newest-first Image feed: the surviving Collections
    /// newest Season first, then their Image Collections by id and their Images
    /// by position, with `filter` and after `after`, each Image with what its
    /// item shows.
    ///
    /// The page is one statement over 0032's stored rows. A recursive walk
    /// steps through `feed_image_collection`, one row per visible Image
    /// Collection with its survivor's Season, category, gender, Designer and
    /// City, in feed order, one index probe per step. Each step takes only as
    /// many of that Image Collection's `feed_image` rows, in position order, as
    /// the page still needs, so it never reads past the page. A Designer
    /// filter steps through that Designer's index instead of the newest one.
    /// The Image items come from the same rows: no second statement.
    ///
    /// Every parameter is read through an InitPlan, `(SELECT $n)`, so a custom
    /// plan can never look cheaper than the generic one: Postgres plans the
    /// statement once per connection instead of on every request. The
    /// Collection filters sit in one `CASE`, so the generic plan does not
    /// multiply their default selectivities into a one-row estimate.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_images_newest(
        &self,
        filter: &ImageFeedFilter,
        after: Option<&NewestImagePosition>,
        limit: i64,
    ) -> Result<NewestImagePage, Error> {
        let collection = filter.collection;
        let mut rows = sqlx::query_as!(
            ImageRow,
            r#"
            WITH RECURSIVE walk (
                first, season_year, season_term, collection_id, image_collection_id,
                taken, kind, designer_id, designer_name, category, gender,
                city_id, city_name, city_country, items
            ) AS (
                -- Where the walk starts: just before the cursor's Image
                -- Collection, or at the top of the Season filter, or above
                -- every Season. `-image_collection_id` is the last key of the
                -- order, so "after" is one row comparison.
                SELECT true,
                       COALESCE((SELECT $8::smallint), (SELECT $2::smallint),
                                32767::smallint),
                       COALESCE((SELECT $9::text)::season_term,
                                CASE WHEN (SELECT $2::smallint) IS NOT NULL
                                     THEN (SELECT $3::text)::season_term END,
                                enum_last(NULL::season_term)),
                       COALESCE((SELECT $10::bigint), 9223372036854775807),
                       COALESCE((SELECT $11::bigint) - 1, 0::bigint),
                       0::bigint,
                       NULL::image_collection_kind, NULL::bigint, NULL::text,
                       NULL::category, NULL::gender,
                       NULL::integer, NULL::text, NULL::text,
                       NULL::feed_image[]
                UNION ALL
                -- Each step: the next visible Image Collection in feed order,
                -- and as many of its Images, in position order, as the page
                -- still needs. Without a Designer filter the step reads the
                -- Image Collections in feed order; with one it reads that
                -- Designer's. One branch is gated off by its InitPlan, and each
                -- keeps its own LIMIT 1 plan.
                SELECT false,
                       nxt.season_year::smallint, nxt.season_term, nxt.collection_id,
                       nxt.image_collection_id,
                       w.taken + COALESCE(cardinality(imgs.items), 0),
                       nxt.kind, nxt.designer_id, nxt.designer_name::text,
                       nxt.category, nxt.gender,
                       nxt.city_id, nxt.city_name::text, nxt.city_country::text,
                       imgs.items
                  FROM walk w
                  CROSS JOIN LATERAL (
                    (
                      SELECT fic.*
                        FROM feed_image_collection fic
                       WHERE (SELECT $1::bigint) IS NULL
                         AND (fic.season_year, fic.season_term, fic.collection_id,
                              -fic.image_collection_id)
                             < (w.season_year, w.season_term, w.collection_id,
                                -w.image_collection_id)
                         -- The bottom of the Season filter ends the walk.
                         AND (fic.season_year, fic.season_term)
                             >= (COALESCE((SELECT $2::smallint), (-32768)::smallint),
                                 COALESCE(CASE WHEN (SELECT $2::smallint) IS NOT NULL
                                               THEN (SELECT $3::text)::season_term END,
                                          enum_first(NULL::season_term)))
                         AND CASE WHEN ((SELECT $3::text) IS NULL
                                        OR fic.season_term = (SELECT $3::text)::season_term)
                                   AND ((SELECT $4::text) IS NULL
                                        OR fic.category = (SELECT $4::text)::category)
                                   AND ((SELECT $5::text) IS NULL
                                        OR fic.gender = (SELECT $5::text)::gender)
                                   AND ((SELECT $6::integer) IS NULL
                                        OR fic.city_id = (SELECT $6::integer))
                                   AND ((SELECT $7::text) IS NULL
                                        OR fic.kind = (SELECT $7::text)::image_collection_kind)
                                  THEN true ELSE false END
                       ORDER BY fic.season_year DESC, fic.season_term DESC,
                                fic.collection_id DESC, -fic.image_collection_id DESC
                       LIMIT 1
                    )
                    UNION ALL
                    (
                      SELECT fic.*
                        FROM feed_image_collection fic
                       WHERE (SELECT $1::bigint) IS NOT NULL
                         AND fic.designer_id = (
                                 SELECT s.survivor_id FROM visible_designer s
                                  WHERE s.designer_id = (SELECT $1::bigint))
                         AND (fic.season_year, fic.season_term, fic.collection_id,
                              -fic.image_collection_id)
                             < (w.season_year, w.season_term, w.collection_id,
                                -w.image_collection_id)
                         -- The bottom of the Season filter ends the walk.
                         AND (fic.season_year, fic.season_term)
                             >= (COALESCE((SELECT $2::smallint), (-32768)::smallint),
                                 COALESCE(CASE WHEN (SELECT $2::smallint) IS NOT NULL
                                               THEN (SELECT $3::text)::season_term END,
                                          enum_first(NULL::season_term)))
                         AND CASE WHEN ((SELECT $3::text) IS NULL
                                        OR fic.season_term = (SELECT $3::text)::season_term)
                                   AND ((SELECT $4::text) IS NULL
                                        OR fic.category = (SELECT $4::text)::category)
                                   AND ((SELECT $5::text) IS NULL
                                        OR fic.gender = (SELECT $5::text)::gender)
                                   AND ((SELECT $6::integer) IS NULL
                                        OR fic.city_id = (SELECT $6::integer))
                                   AND ((SELECT $7::text) IS NULL
                                        OR fic.kind = (SELECT $7::text)::image_collection_kind)
                                  THEN true ELSE false END
                       ORDER BY fic.season_year DESC, fic.season_term DESC,
                                fic.collection_id DESC, -fic.image_collection_id DESC
                       LIMIT 1
                    )
                  ) nxt
                  CROSS JOIN LATERAL (
                      SELECT array_agg(x.fi ORDER BY (x.fi).position, (x.fi).image_id)
                                 AS items
                        FROM (
                            SELECT fi AS fi
                              FROM feed_image fi
                             WHERE fi.image_collection_id = nxt.image_collection_id
                               AND (fi.position, fi.image_id)
                                   > (CASE WHEN w.first
                                                AND nxt.image_collection_id
                                                    = (SELECT $11::bigint)
                                                AND (nxt.season_year, nxt.season_term,
                                                     nxt.collection_id)
                                                    = ((SELECT $8::smallint),
                                                       (SELECT $9::text)::season_term,
                                                       (SELECT $10::bigint))
                                           THEN (SELECT $12::integer) ELSE -1 END,
                                      CASE WHEN w.first
                                                AND nxt.image_collection_id
                                                    = (SELECT $11::bigint)
                                                AND (nxt.season_year, nxt.season_term,
                                                     nxt.collection_id)
                                                    = ((SELECT $8::smallint),
                                                       (SELECT $9::text)::season_term,
                                                       (SELECT $10::bigint))
                                           THEN (SELECT $13::bigint) ELSE 0 END)
                             ORDER BY fi.position, fi.image_id
                             LIMIT (SELECT $14::bigint) - w.taken
                        ) x
                  ) imgs
                 WHERE w.taken < (SELECT $14::bigint)
            )
            SELECT
                   u.image_id AS "id!",
                   u.position::integer AS "position!",
                   w.image_collection_id AS "image_collection_id!",
                   w.kind AS "image_collection_kind!: ImageCollectionKind",
                   w.collection_id AS "collection_id!",
                   w.designer_id AS "designer_id!",
                   w.designer_name::text AS "designer_name!",
                   w.season_year::smallint AS "season_year!",
                   w.season_term AS "season_term!: SeasonTerm",
                   w.category AS "category!: Category",
                   w.gender AS "gender!: Gender",
                   w.city_id AS "city_id?",
                   w.city_name::text AS "city_name",
                   w.city_country::text AS "city_country",
                   u.thumbnail_sha256::bytea AS "thumbnail_sha256!",
                   u.thumbnail_width::integer AS "thumbnail_width!",
                   u.thumbnail_height::integer AS "thumbnail_height!",
                   u.thumbnail_byte_size::bigint AS "thumbnail_byte_size!",
                   u.thumbnail_content_type::text AS "thumbnail_content_type!",
                   u.full_sha256::bytea AS "full_sha256!",
                   u.full_width::integer AS "full_width!",
                   u.full_height::integer AS "full_height!",
                   u.full_byte_size::bigint AS "full_byte_size!",
                   u.full_content_type::text AS "full_content_type!"
              FROM walk w
              CROSS JOIN LATERAL unnest(w.items) AS u
             ORDER BY w.season_year DESC, w.season_term DESC, w.collection_id DESC,
                      w.image_collection_id, u.position, u.image_id
            "#,
            collection.designer.map(DesignerId::get),
            collection.season_year,
            collection.season_term.map(SeasonTerm::as_str),
            collection.category.map(Category::as_str),
            collection.gender.map(Gender::as_str),
            collection.city.map(CityId::get),
            filter.kind.map(ImageCollectionKind::as_str),
            after.map(|position| position.season_year),
            after.map(|position| position.season_term.as_str()),
            after.map(|position| position.collection_id.get()),
            after.map(|position| position.image_collection_id.get()),
            after.map(|position| position.position),
            after.map(|position| position.id.get()),
            limit + 1
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading a page of the newest Image feed"))?;

        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| NewestImagePosition {
                season_year: row.season_year,
                season_term: row.season_term,
                collection_id: CollectionId::new(row.collection_id),
                image_collection_id: ImageCollectionId::new(row.image_collection_id),
                position: row.position,
                id: ImageId::new(row.id),
            })
        } else {
            None
        };
        Ok(NewestImagePage {
            images: rows.into_iter().map(image_from_row).collect(),
            next,
        })
    }

    /// One page of the shuffled Image feed: 0014's fixed order from the seed's
    /// start key, wrapping once, with `filter` and after `after`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_images_shuffled(
        &self,
        filter: &ImageFeedFilter,
        seed: i64,
        after: Option<&ShuffleImagePosition>,
        limit: i64,
    ) -> Result<ShuffleImagePage, Error> {
        let start_key = match after {
            Some(position) => position.start_key,
            None => image_shuffle_key(seed),
        };
        // Where the page resumes: the previous page's cursor, or the seed's
        // start key at the bottom of the walk. `wrapped` says whether the
        // cursor is in the region below the start key, which the walk reaches
        // after one wrap of the fixed order.
        let (mut cursor_key, mut cursor_id, wrapped) = match after {
            Some(position) => (position.key, position.id.get(), position.wrapped),
            None => (start_key, i64::MIN, false),
        };

        let mut rows: Vec<ImageRow> = Vec::new();
        let mut next = None;
        if !wrapped {
            // The region from the cursor up to the top of the fixed order.
            let above = self
                .shuffle_rows(filter, (cursor_key, cursor_id), None, limit + 1)
                .await?;
            if above.len() as i64 > limit {
                // The region above the start key fills the page, so the next
                // page carries on from the last row returned.
                rows = above;
                rows.truncate(limit as usize);
                next = rows.last().map(|row| ShuffleImagePosition {
                    key: image_shuffle_key(row.id),
                    id: ImageId::new(row.id),
                    start_key,
                    wrapped: false,
                });
            } else {
                // The region above the start key ends on this page; the walk
                // continues at the bottom of the order, below the start key.
                rows = above;
                cursor_key = i64::MIN;
                cursor_id = i64::MIN;
            }
        }

        if next.is_none() {
            // The wrapped region: from the cursor up to just below the start
            // key. A fetch short of what was asked for exhausts the walk.
            let full_page_at_boundary = rows.len() as i64 == limit;
            let remaining = limit + 1 - rows.len() as i64;
            let rest = self
                .shuffle_rows(
                    filter,
                    (cursor_key, cursor_id),
                    Some((start_key, i64::MIN)),
                    remaining,
                )
                .await?;
            if rest.len() as i64 == remaining {
                rows.extend(rest);
                rows.truncate(limit as usize);
                next = Some(if full_page_at_boundary {
                    // The page ends where the walk wraps, so the next page
                    // starts at the first row of the wrapped region.
                    ShuffleImagePosition {
                        key: i64::MIN,
                        id: ImageId::new(i64::MIN),
                        start_key,
                        wrapped: true,
                    }
                } else {
                    let id = rows.last().expect("a full page").id;
                    ShuffleImagePosition {
                        key: image_shuffle_key(id),
                        id: ImageId::new(id),
                        start_key,
                        wrapped: true,
                    }
                });
            } else {
                rows.extend(rest);
            }
        }
        Ok(ShuffleImagePage {
            images: rows.into_iter().map(image_from_row).collect(),
            next,
        })
    }

    /// One page of the shuffled walk, each Image with what its item shows, in
    /// the fixed order after `after` and before `before`, both keyset bounds
    /// being `(key, id)`. `limit` is at most [`SHUFFLE_ROWS_MAX`].
    ///
    /// The walk reads `feed_image_shuffle_idx` from `after` and joins each
    /// Image to its `feed_image_collection` row for the filter. As in [`Self::catalogue_images_newest`], every
    /// parameter is read through an InitPlan, so the statement keeps its
    /// generic plan. The walk's constant `LIMIT` caps the generic plan's row
    /// estimate, which would otherwise make a parallel scan look cheaper.
    async fn shuffle_rows(
        &self,
        filter: &ImageFeedFilter,
        after: (i64, i64),
        before: Option<(i64, i64)>,
        limit: i64,
    ) -> Result<Vec<ImageRow>, Error> {
        assert!(
            limit <= SHUFFLE_ROWS_MAX,
            "a shuffled page reads at most {SHUFFLE_ROWS_MAX} rows"
        );
        let collection = filter.collection;
        sqlx::query_as!(
            ImageRow,
            r#"
            SELECT
                   fi.image_id AS "id!",
                   fi.position::integer AS "position!",
                   fic.image_collection_id AS "image_collection_id!",
                   fic.kind AS "image_collection_kind!: ImageCollectionKind",
                   fic.collection_id AS "collection_id!",
                   fic.designer_id AS "designer_id!",
                   fic.designer_name::text AS "designer_name!",
                   fic.season_year::smallint AS "season_year!",
                   fic.season_term AS "season_term!: SeasonTerm",
                   fic.category AS "category!: Category",
                   fic.gender AS "gender!: Gender",
                   fic.city_id AS "city_id?",
                   fic.city_name::text AS "city_name",
                   fic.city_country::text AS "city_country",
                   fi.thumbnail_sha256::bytea AS "thumbnail_sha256!",
                   fi.thumbnail_width::integer AS "thumbnail_width!",
                   fi.thumbnail_height::integer AS "thumbnail_height!",
                   fi.thumbnail_byte_size::bigint AS "thumbnail_byte_size!",
                   fi.thumbnail_content_type::text AS "thumbnail_content_type!",
                   fi.full_sha256::bytea AS "full_sha256!",
                   fi.full_width::integer AS "full_width!",
                   fi.full_height::integer AS "full_height!",
                   fi.full_byte_size::bigint AS "full_byte_size!",
                   fi.full_content_type::text AS "full_content_type!"
              FROM feed_image fi
              JOIN feed_image_collection fic
                ON fic.image_collection_id = fi.image_collection_id
             WHERE (image_shuffle_key(fi.image_id), fi.image_id)
                   > ((SELECT $8::bigint), (SELECT $9::bigint))
               AND (image_shuffle_key(fi.image_id), fi.image_id)
                   < (COALESCE((SELECT $10::bigint), 9223372036854775807),
                      COALESCE((SELECT $11::bigint), 9223372036854775807))
               AND CASE WHEN ((SELECT $1::bigint) IS NULL
                              OR fic.designer_id = (
                                  SELECT s.survivor_id FROM visible_designer s
                                   WHERE s.designer_id = (SELECT $1::bigint)))
                         AND ((SELECT $2::smallint) IS NULL
                              OR fic.season_year = (SELECT $2::smallint))
                         AND ((SELECT $3::text) IS NULL
                              OR fic.season_term = (SELECT $3::text)::season_term)
                         AND ((SELECT $4::text) IS NULL
                              OR fic.category = (SELECT $4::text)::category)
                         AND ((SELECT $5::text) IS NULL
                              OR fic.gender = (SELECT $5::text)::gender)
                         AND ((SELECT $6::integer) IS NULL
                              OR fic.city_id = (SELECT $6::integer))
                         AND ((SELECT $7::text) IS NULL
                              OR fic.kind = (SELECT $7::text)::image_collection_kind)
                        THEN true ELSE false END
             ORDER BY image_shuffle_key(fi.image_id), fi.image_id
             LIMIT (SELECT $12::bigint)
            "#,
            collection.designer.map(DesignerId::get),
            collection.season_year,
            collection.season_term.map(SeasonTerm::as_str),
            collection.category.map(Category::as_str),
            collection.gender.map(Gender::as_str),
            collection.city.map(CityId::get),
            filter.kind.map(ImageCollectionKind::as_str),
            after.0,
            after.1,
            before.map(|(key, _)| key),
            before.map(|(_, id)| id),
            limit
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading a page of the shuffled Image feed"))
    }

    /// Up to 100 visible Images by id, each with both Renditions. An id that
    /// is unknown, Hidden or short of a Rendition is simply absent.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn catalogue_images(&self, ids: &[ImageId]) -> Result<Vec<CatalogueImage>, Error> {
        let rows = self.image_rows_by_id(ids).await?;
        Ok(rows.into_iter().map(image_from_row).collect())
    }

    /// The Image rows of the given ids, from 0032's stored rows: an Image has a
    /// `feed_image` row exactly when it has both Renditions and is not Hidden,
    /// and its Image Collection a `feed_image_collection` row exactly when it
    /// and its Collection and Designer are visible, so the join is the
    /// visibility rule and the two Renditions the Image shows. Each Image costs
    /// one probe of each table, in `position`, `id` order.
    async fn image_rows_by_id(&self, ids: &[ImageId]) -> Result<Vec<ImageRow>, Error> {
        let ids: Vec<i64> = ids.iter().map(|id| id.get()).collect();
        sqlx::query_as!(
            ImageRow,
            r#"
            SELECT
                   fi.image_id AS "id!",
                   fi.position::integer AS "position!",
                   fic.image_collection_id AS "image_collection_id!",
                   fic.kind AS "image_collection_kind!: ImageCollectionKind",
                   fic.collection_id AS "collection_id!",
                   fic.designer_id AS "designer_id!",
                   fic.designer_name::text AS "designer_name!",
                   fic.season_year::smallint AS "season_year!",
                   fic.season_term AS "season_term!: SeasonTerm",
                   fic.category AS "category!: Category",
                   fic.gender AS "gender!: Gender",
                   fic.city_id AS "city_id?",
                   fic.city_name::text AS "city_name",
                   fic.city_country::text AS "city_country",
                   fi.thumbnail_sha256::bytea AS "thumbnail_sha256!",
                   fi.thumbnail_width::integer AS "thumbnail_width!",
                   fi.thumbnail_height::integer AS "thumbnail_height!",
                   fi.thumbnail_byte_size::bigint AS "thumbnail_byte_size!",
                   fi.thumbnail_content_type::text AS "thumbnail_content_type!",
                   fi.full_sha256::bytea AS "full_sha256!",
                   fi.full_width::integer AS "full_width!",
                   fi.full_height::integer AS "full_height!",
                   fi.full_byte_size::bigint AS "full_byte_size!",
                   fi.full_content_type::text AS "full_content_type!"
              FROM feed_image fi
              JOIN feed_image_collection fic
                ON fic.image_collection_id = fi.image_collection_id
             WHERE fi.image_id = ANY($1::bigint[])
             ORDER BY fi.position, fi.image_id
            "#,
            &ids
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading Images by id"))
    }

    /// One Image Collection's Image rows, after `after`, with the shared
    /// statement that reads them from the base tables.
    async fn catalogue_image_rows(
        &self,
        image_collection: ImageCollectionId,
        after: Option<&ImagePosition>,
        limit: i64,
    ) -> Result<Vec<ImageRow>, Error> {
        sqlx::query_as!(
            ImageRow,
            r#"
            WITH RECURSIVE page (
                id, position, image_collection_id, image_collection_kind,
                collection_id,
                thumbnail_sha256, thumbnail_width, thumbnail_height,
                thumbnail_byte_size, thumbnail_content_type,
                full_sha256, full_width, full_height,
                full_byte_size, full_content_type
            ) AS (
                SELECT i.id, i.position::integer, ic.id, ic.kind, ic.collection_id,
                       rt.sha256, st.width::integer, st.height::integer,
                       st.byte_size::bigint, st.content_type::text,
                       rf.sha256, sf.width::integer, sf.height::integer,
                       sf.byte_size::bigint, sf.content_type::text
                  FROM image_collection ic
                  JOIN image i
                    ON i.source_id = ic.source_id
                   AND i.image_collection_ref = ic.ref
                  JOIN rendition rt
                    ON rt.image_id = i.id AND rt.kind = 'thumbnail'::rendition_kind
                  JOIN stored_object st ON st.sha256 = rt.sha256
                  JOIN rendition rf
                    ON rf.image_id = i.id AND rf.kind = 'full'::rendition_kind
                  JOIN stored_object sf ON sf.sha256 = rf.sha256
                 WHERE ic.id = $1::bigint
                   AND image_visible(i.id)
                   AND ($2::integer IS NULL
                        OR (i.position, i.id) > ($2::integer, $3::bigint))
                 ORDER BY i.position, i.id
                 LIMIT $4
            ),
            collection_chain (from_id, id, merged_into_id) AS (
                SELECT c.id, c.id, c.merged_into_id
                  FROM collection c
                 WHERE c.id IN (SELECT collection_id FROM page)
                UNION ALL
                SELECT ch.from_id, c.id, c.merged_into_id
                  FROM collection c
                  JOIN collection_chain ch ON c.id = ch.merged_into_id
            ),
            survivors (from_id, collection_id) AS (
                SELECT from_id, id
                  FROM collection_chain
                 WHERE merged_into_id IS NULL
            ),
            designer_chain (from_id, id, name, merged_into_id) AS (
                SELECT s.from_id, d.id, d.name::text, d.merged_into_id
                  FROM survivors s
                  JOIN collection c ON c.id = s.collection_id
                  JOIN designer d ON d.id = c.designer_id
                UNION ALL
                SELECT ch.from_id, d.id, d.name::text, d.merged_into_id
                  FROM designer d
                  JOIN designer_chain ch ON d.id = ch.merged_into_id
            )
            SELECT p.id AS "id!",
                   p.position AS "position!",
                   p.image_collection_id AS "image_collection_id!",
                   p.image_collection_kind AS "image_collection_kind!: ImageCollectionKind",
                   c.id AS "collection_id!",
                   dch.id AS "designer_id!",
                   dch.name AS "designer_name!",
                   c.season_year::smallint AS "season_year!",
                   c.season_term AS "season_term!: SeasonTerm",
                   c.category AS "category!: Category",
                   c.gender AS "gender!: Gender",
                   ct.id AS "city_id?",
                   ct.name::text AS "city_name",
                   ct.country::text AS "city_country",
                   p.thumbnail_sha256 AS "thumbnail_sha256!",
                   p.thumbnail_width AS "thumbnail_width!",
                   p.thumbnail_height AS "thumbnail_height!",
                   p.thumbnail_byte_size AS "thumbnail_byte_size!",
                   p.thumbnail_content_type AS "thumbnail_content_type!",
                   p.full_sha256 AS "full_sha256!",
                   p.full_width AS "full_width!",
                   p.full_height AS "full_height!",
                   p.full_byte_size AS "full_byte_size!",
                   p.full_content_type AS "full_content_type!"
              FROM page p
              JOIN survivors s ON s.from_id = p.collection_id
              JOIN collection c ON c.id = s.collection_id
              JOIN designer_chain dch
                ON dch.from_id = s.from_id AND dch.merged_into_id IS NULL
              LEFT JOIN collection_city cc ON cc.collection_id = c.id
              LEFT JOIN city ct ON ct.id = cc.city_id
             ORDER BY p.position, p.id
            "#,
            image_collection.get(),
            after.map(|position| position.position),
            after.map(|position| position.id.get()),
            limit
        )
        .fetch_all(&mut *self.connection().await?)
        .await
        .map_err(Error::database("reading a page of Images"))
    }
}

/// One Image row with its Collection, resolved through both Merge chains,
/// and both Renditions.
#[derive(Debug, sqlx::FromRow)]
struct ImageRow {
    id: i64,
    position: i32,
    image_collection_id: i64,
    image_collection_kind: ImageCollectionKind,
    collection_id: i64,
    designer_id: i64,
    designer_name: String,
    season_year: i16,
    season_term: SeasonTerm,
    category: Category,
    gender: Gender,
    city_id: Option<i32>,
    city_name: Option<String>,
    city_country: Option<String>,
    thumbnail_sha256: Vec<u8>,
    thumbnail_width: i32,
    thumbnail_height: i32,
    thumbnail_byte_size: i64,
    thumbnail_content_type: String,
    full_sha256: Vec<u8>,
    full_width: i32,
    full_height: i32,
    full_byte_size: i64,
    full_content_type: String,
}

fn image_from_row(row: ImageRow) -> CatalogueImage {
    CatalogueImage {
        id: ImageId::new(row.id),
        position: row.position,
        image_collection: CollectionImageCollection {
            id: ImageCollectionId::new(row.image_collection_id),
            kind: row.image_collection_kind,
        },
        collection: CatalogueCollection {
            id: CollectionId::new(row.collection_id),
            designer: Designer {
                id: DesignerId::new(row.designer_id),
                name: row.designer_name,
            },
            season: Season {
                year: row.season_year,
                term: row.season_term,
            },
            category: row.category,
            gender: row.gender,
            city: city(row.city_id, row.city_name, row.city_country),
            cover: None,
        },
        thumbnail: CatalogueRendition {
            sha256: row
                .thumbnail_sha256
                .try_into()
                .expect("a sha256 digest is 32 bytes"),
            width: row.thumbnail_width,
            height: row.thumbnail_height,
            byte_size: Bytes::new(row.thumbnail_byte_size)
                .expect("a stored object's byte size is positive"),
            content_type: row.thumbnail_content_type,
        },
        full: CatalogueRendition {
            sha256: row
                .full_sha256
                .try_into()
                .expect("a sha256 digest is 32 bytes"),
            width: row.full_width,
            height: row.full_height,
            byte_size: Bytes::new(row.full_byte_size)
                .expect("a stored object's byte size is positive"),
            content_type: row.full_content_type,
        },
    }
}

/// The most rows one shuffled walk reads: the largest page, 100 Images, and
/// one more to tell whether another page follows. The walk's SQL spells it as
/// its `LIMIT 101`.
const SHUFFLE_ROWS_MAX: i64 = 101;

/// 0014's `image_shuffle_key`: the first 8 bytes of the sha256 of the id's
/// big-endian bytes, read as a big-endian signed integer. It gives the seed's
/// start key and a page's last key without a statement to Postgres.
fn image_shuffle_key(id: i64) -> i64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(id.to_be_bytes());
    i64::from_be_bytes(
        digest[..8]
            .try_into()
            .expect("a sha256 digest has 32 bytes"),
    )
}

/// A City row's three columns as one value, or `None` when there is no city.
fn city(id: Option<i32>, name: Option<String>, country: Option<String>) -> Option<CatalogueCity> {
    match (id, name, country) {
        (Some(id), Some(name), Some(country)) => Some(CatalogueCity {
            id: CityId::new(id),
            name,
            country,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shuffle_key_is_0014s_image_shuffle_key() {
        // Values of `SELECT image_shuffle_key(x)` on Postgres 18.
        for (id, key) in [
            (0, -5_812_615_543_772_869_766),
            (1, -3_664_133_403_169_687_886),
            (-1, 1_343_108_722_416_799_325),
            (2026, 7_637_610_887_362_221_506),
            (i64::MAX, -4_168_944_849_395_744_189),
            (i64::MIN, -5_642_800_441_407_207_179),
        ] {
            assert_eq!(image_shuffle_key(id), key, "image_shuffle_key({id})");
        }
    }

    #[test]
    fn a_database_error_names_the_read_and_keeps_its_cause() {
        let error = Error::database("reading a page of the Designers")(sqlx::Error::RowNotFound);
        assert_eq!(error.to_string(), "reading a page of the Designers");
        assert!(std::error::Error::source(&error).is_some());
    }
}

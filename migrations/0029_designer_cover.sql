-- Migration 0029: a Designer's Cover, read from its newest Collection that has
-- one.
--
-- The Catalogue API lists Designers as pictures: for every row of its Designer
-- index or search page it asks the database for the Designer's Cover in one
-- call. This migration adds one function, designer_cover(designer_id bigint)
-- RETURNS bigint, which answers the Cover's Image id, or NULL. Nothing is
-- stored: a Hide, Unhide, Merge, new Image or new Rendition is seen by the next
-- call, inside the same transaction, because the function reads 0028's
-- collection_cover, which 0028's triggers keep equal to the Cover rule. The
-- Cover rule itself is not restated here.
--
-- Function designer_cover(designer_id bigint) -> bigint
--   STABLE LANGUAGE sql. It returns the Cover of the Designer's newest
--   Collection that has one:
--
--     * A merged id resolves to the survivor of its Merge chain.
--     * It ranges over exactly the Collections GET /v1/designers/{id} lists
--       (catalogue_designer, storage/src/catalogue.rs): the survivors of the
--       Collections of the Designer and of every Designer merged into it, at
--       any depth. A Collection of this Designer that was merged into another
--       Designer's Collection is therefore counted through its survivor, which
--       is the row the Designer's page shows. Hidden Collections are not
--       filtered out here: collection_cover is NULL for them (0028's rule
--       gates on collection_visible), so they are skipped by the same test
--       that skips a visible Collection with no Cover.
--     * It walks them newest first, season_year DESC, season_term DESC, id DESC
--       (0021's order), and returns the first non-NULL collection_cover. It
--       computes the Cover of no Collection after that one.
--     * It returns NULL for an unknown id, for a Hidden Designer or one merged
--       into a Hidden one (designer_visible, 0012), and for a Designer none of
--       whose Collections has a Cover.
--
--   The walk. It first follows the id's Merge chain to its survivor and then
--   down again through designer_merged_into_id_idx (0002), which is every
--   Designer merged into the survivor at any depth; the seed of that walk is
--   gated by 0012's designer_visible($1), so a Hidden Designer reads no
--   Collection at all. The Collections of those Designers are read through
--   collection_designer_id_idx, one index probe per Designer, and every
--   Collection merged into one of them is followed through collection_pkey,
--   one probe per link. That recursive set is materialised, and its survivors
--   are sorted newest first while it is still small -- only this Designer's few
--   Collections. collection_cover is then called under LIMIT 1, once per
--   survivor in that order, until one answers; each call is 0028's one
--   primary-key lookup. The OFFSET 0 on that LATERAL keeps it one call per
--   survivor: without it the planner inlines the expression into both the
--   filter and the select list and calls it twice for the answer.
--
--   Two plans this shape exists to avoid, both measured on #226 (comment 4431):
--   in a generic plan the planner walked collection_newest_idx over every
--   Collection in the catalogue and called collection_cover on each one, which
--   took 20 s for a single Designer; and the Merge walk's recursive step chose
--   a hash join that read all of `collection`. Materialising the Designer's
--   Collections and sorting them before the LIMIT 1 keeps the order off
--   collection_newest_idx, and the index below keeps the seed of the walk to
--   an index probe per Designer. collection_identity_key (0003) is partial on
--   merged_into_id IS NULL, so it does not reach a merged Collection and
--   cannot serve that seed.
--
--   Each lookup is a LATERAL with OFFSET 0, the planner fence that keeps the
--   join it expresses from being costed as a hash join over all of
--   `collection`: without it the planner decorrelates the subquery and hashes
--   the whole table for the seed and again for the Merge step, which is the
--   second trap above. Measured on the generated catalogue of #226, one call
--   took 42 ms without the fence and under a millisecond with it.
--
-- Index collection_designer_id_idx
--   ON collection (designer_id). 0003 already serves a surviving Designer's
--   Collections by a backward scan of collection_identity_key, which starts
--   with designer_id but is partial on merged_into_id IS NULL. This walk also
--   needs the merged Collections of those Designers, so it needs the plain
--   index. The index adds no dependency: it is keyed on a column 0003 already
--   declares, so collection's domains, its candidate keys ({id},
--   collection_identity_key) and its join dependencies are unchanged, as is
--   every other relation this migration reads. The function itself adds no
--   relation and writes nothing, so it states no keys or join dependencies of
--   its own.
--
-- Cost
--   One call is one designer_visible call (a handful of primary-key probes),
--   one designer_merged_into_id_idx probe per merged Designer, one
--   collection_designer_id_idx probe per Designer of the chain, one
--   collection_pkey probe per merged Collection link, a sort of the Designer's
--   own handful of surviving Collections, and one collection_cover
--   primary-key probe per Collection in newest-first order until one has a
--   Cover. No step scans or sorts the catalogue. On the generated catalogue of
--   6,000 Designers and 36,000 Collections of #226, a page of 101 Designers
--   with designer_cover(d.id) in its select list is measured in the pull
--   request that adds this migration.

CREATE INDEX collection_designer_id_idx
  ON collection (designer_id);

CREATE FUNCTION designer_cover(designer_id bigint) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  WITH RECURSIVE chain (id, merged_into_id) AS (
    SELECT d.id, d.merged_into_id
      FROM designer d
     WHERE d.id = $1
    UNION
    SELECT d.id, d.merged_into_id
      FROM designer d
      JOIN chain ON d.id = chain.merged_into_id
  ),
  designers (id) AS (
    SELECT ch.id
      FROM chain ch
     WHERE ch.merged_into_id IS NULL
       AND designer_visible($1)
    UNION ALL
    SELECT d.id
      FROM designer d
      JOIN designers s ON d.merged_into_id = s.id
  ),
  collections (id, merged_into_id, season_year, season_term) AS (
    SELECT c.id, c.merged_into_id, c.season_year, c.season_term
      FROM designers x
      CROSS JOIN LATERAL (
        SELECT c.id, c.merged_into_id, c.season_year, c.season_term
          FROM collection c
         WHERE c.designer_id = x.id
         OFFSET 0
      ) c
    UNION
    SELECT c.id, c.merged_into_id, c.season_year, c.season_term
      FROM collections ch
      CROSS JOIN LATERAL (
        SELECT c.id, c.merged_into_id, c.season_year, c.season_term
          FROM collection c
         WHERE c.id = ch.merged_into_id
         OFFSET 0
      ) c
  ),
  designer_collections AS MATERIALIZED (
    SELECT c.id
      FROM collections c
     WHERE c.merged_into_id IS NULL
     ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC
  )
  SELECT cover.image_id
    FROM designer_collections dc
    CROSS JOIN LATERAL (
      SELECT collection_cover(dc.id) AS image_id
      OFFSET 0
    ) cover
   WHERE cover.image_id IS NOT NULL
   LIMIT 1
$$;

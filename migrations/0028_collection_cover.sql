-- Migration 0028: a Collection's Cover, computed when read.
--
-- The Catalogue API lists Collections as pictures, so each row of a page needs
-- the Image that stands for its Collection: the Cover (GLOSSARY.md). This
-- migration states the rule once, in two STABLE LANGUAGE sql functions, on top
-- of 0012's visibility functions. Nothing is stored, so a Hide, Unhide, Merge
-- or a new Image changes a Cover the next time it is read.
--
-- image_servable(image_id bigint) -> boolean
--   True when 0012's image_visible(image_id) holds and the Image has both a
--   full and a thumbnail Rendition. It is the database's only statement of
--   "visible with both Renditions"; storage/src/catalogue.rs wrote the two
--   Rendition checks inline, and the Catalogue API's later Cover reads call
--   this function instead.
--
--   The two Rendition checks come before image_visible, in a CASE so that the
--   order is guaranteed. Each is one rendition_pkey probe, while image_visible
--   walks the Image's Image Collection, Collection and Designer Merge chains
--   and costs about 0.24 ms per call (research on #226). An Image that is
--   missing a Rendition, which is most Images before the Worker has downloaded
--   and resized them, therefore pays for the two primary-key probes and nothing
--   more. It returns false, not NULL, for an unknown or NULL id: no Rendition
--   exists for it, and image_visible likewise returns false for an id that
--   names no record.
--
-- collection_cover(collection_id bigint) -> bigint
--   The id of the Collection's Cover Image, or NULL. A merged id resolves to
--   the survivor of its Merge chain, as the Catalogue API resolves merged ids
--   everywhere. The candidates are the Images of the Image Collections of the
--   survivor and of every Collection merged into it, at any depth, for which
--   image_servable holds. Unlisted Images count, because the Catalogue API
--   serves them; `listed` is not part of "visible" (0005's header).
--
--   The Cover is the first candidate in the order
--
--     (ic.kind <> 'runway', ic.id, i.position, i.id)
--
--   ascending. That is: the lowest-id runway Image Collection that has a
--   candidate, its first candidate by position, with the lowest Image id
--   breaking a tie; when no runway Image Collection has a candidate, the same
--   order applies over the Image Collections of every kind. The position tie is
--   real because an unlisted Image may keep a position a listed Image also
--   holds (0005's image_listed_position_excl is partial on listed).
--
--   It returns NULL for an unknown id, for a Collection with no candidate, and
--   for a Collection that isn't visible: Hidden, under a Hidden Designer, or
--   merged into such. The visibility gate is 0012's collection_visible($1), so
--   the rule is not restated here. It is checked once, in the seed of the
--   survivor walk, and an invisible Collection therefore reads no Image
--   Collection and no Image.
--
--   The walk. The input id's Merge chain is followed to its survivor, then the
--   survivor and every Collection merged into it are read back down through
--   collection_merged_into_id_idx (0003). Each such Collection's Image
--   Collections are read through image_collection_collection_id_idx (0004),
--   and within each Image Collection its Images are walked in position order
--   through image_image_collection_position_idx (0005), stopping at the first
--   image_servable one (a LATERAL ORDER BY … LIMIT 1). The outer sort covers
--   only the Collection's handful of Image Collections, never its Image set:
--   the first candidate of an Image Collection is its lowest-position one, so
--   the order over Image Collections and that per-Image-Collection first
--   candidate is the Cover order above.
--
--   Cost. A call is the Merge-chain walk, one primary-key lookup per link (a
--   handful in practice); one collection_merged_into_id_idx probe per merged
--   Collection; one image_collection_collection_id_idx probe per image
--   Collection; and, for each Image Collection in Cover order until one has a
--   candidate, image_image_collection_position_idx probes in position order
--   plus one image_servable call per Image it reaches. A Collection with a
--   runway Image Collection whose first Image is servable pays one
--   image_servable call; only a Collection with no servable Image walks every
--   Image of every Image Collection. No step scans or sorts the catalogue, so
--   a page of 100 Collections pays one such walk per row and nothing more
--   (measurement on #226).
--
-- This migration adds no relation. It creates no table, so it adds no domain,
-- candidate key or join dependency, and it changes none of 0003–0006's or
-- 0012's: both functions only read the rows those migrations keep. It enforces
-- no new rule either. The domains are bigint ids and boolean.

CREATE FUNCTION image_servable(image_id bigint) RETURNS boolean
  LANGUAGE sql STABLE
AS $$
  SELECT CASE
    WHEN NOT EXISTS (
      SELECT 1 FROM rendition r
       WHERE r.image_id = $1
         AND r.kind = 'full'::rendition_kind
    ) THEN false
    WHEN NOT EXISTS (
      SELECT 1 FROM rendition r
       WHERE r.image_id = $1
         AND r.kind = 'thumbnail'::rendition_kind
    ) THEN false
    ELSE image_visible($1)
  END
$$;

CREATE FUNCTION collection_cover(collection_id bigint) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  WITH RECURSIVE chain (id, merged_into_id) AS (
    SELECT c.id, c.merged_into_id
      FROM collection c
     WHERE c.id = $1
    UNION
    SELECT c.id, c.merged_into_id
      FROM collection c
      JOIN chain ON c.id = chain.merged_into_id
  ),
  subtree (id) AS (
    SELECT ch.id
      FROM chain ch
     WHERE ch.merged_into_id IS NULL
       AND collection_visible($1)
    UNION ALL
    SELECT c.id
      FROM collection c
      JOIN subtree s ON c.merged_into_id = s.id
  )
  SELECT first.id
    FROM subtree s
    JOIN image_collection ic ON ic.collection_id = s.id
    CROSS JOIN LATERAL (
      SELECT i.id
        FROM image i
       WHERE i.source_id = ic.source_id
         AND i.image_collection_ref = ic.ref
         AND image_servable(i.id)
       ORDER BY i.position, i.id
       LIMIT 1
    ) first
   ORDER BY ic.kind <> 'runway'::image_collection_kind, ic.id, first.id
   LIMIT 1
$$;

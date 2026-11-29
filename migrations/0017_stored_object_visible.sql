-- Migration 0017: whether a stored object is visible to the Catalogue API.
--
-- The Catalogue API serves a stored object's bytes at a URL derived from its
-- sha256 (ADR 0007, docs/adr/0007-renditions-served-at-sha256-urls.md), and it
-- refuses them as soon as no visible Image uses the object. The backend asks
-- one function:
--
--   SELECT stored_object_visible($1);
--
-- stored_object_visible(sha256_digest) returns true exactly when some rendition
-- with that sha256 belongs to an Image for which 0012's image_visible is true,
-- and false otherwise: for a sha256 no Rendition uses, and for one whose every
-- Image is Hidden, or lies under a Hidden Image Collection, Collection or
-- Designer. An object shared by several Images stays visible while any one of
-- them is visible. An unknown digest and a Hidden object's alike read false, as
-- an id that names no record does for the visibility functions of 0012.
--
-- Cost. The EXISTS reads rendition_sha256_idx (0016) for the sha256, one lookup
-- whatever the size of the catalogue, and then calls image_visible for each
-- Rendition it finds, stopping at the first visible Image. Each such call is the
-- few index lookups 0012's header states: image_hidden's primary key,
-- image_collection_source_ref_key to find the Image's Image Collection, and one
-- lookup per link of a Merge chain for the records above it. Neither the lookup
-- nor a visibility call scans a table, so an object that several Images share
-- pays one call per Image until one of them is visible and nothing more.
--
-- LANGUAGE sql STABLE, so the planner may inline the query and the function may
-- be called repeatedly within one statement, as image_visible of 0012 is. It is
-- not STRICT: a NULL digest names no Rendition, and the function returns false
-- rather than NULL.
--
-- This migration adds no table, so there are no domains, candidate keys or join
-- dependencies to state, and it enforces no rule: the function reads the rows
-- 0006 and 0012 keep and writes none.

CREATE FUNCTION stored_object_visible(sha256_digest) RETURNS boolean
  LANGUAGE sql STABLE
AS $$
  SELECT EXISTS (
    SELECT 1
      FROM rendition r
     WHERE r.sha256 = $1
       AND image_visible(r.image_id)
  )
$$;

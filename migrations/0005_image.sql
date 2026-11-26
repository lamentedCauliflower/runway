-- Migration 0005: Images, their position in an Image Collection, and whether
-- the Source still lists them.
--
-- An Image is one photograph of an Image Collection at its 0-based position in
-- the Source's order, so a show reads as it walked. The Source's own id and URL
-- name it within that Source, so re-crawling the same firstVIEW image lands on
-- the same row and never makes a duplicate. The Image's Source is part of its
-- own key and of the foreign key to its Image Collection, so the two cannot
-- disagree. An Image the Source no longer lists is kept, with the time it was
-- last seen and its last position, and that position is then free for an Image
-- the Source does list.
--
-- Domain
--   image_position  integer where VALUE >= 0 (image_position_non_negative).
--                   Position 0 is the first Image of the Image Collection.
--
-- Table image
--   Domains
--     id                    bigint, GENERATED ALWAYS AS IDENTITY: 1 or more,
--                           never supplied by the caller.
--     source_id             smallint, source.id.
--     ref                   source_ref, the Source's own id for the Image.
--     url                   http_url, the URL of the full Image.
--     image_collection_ref  source_ref, the Source's own id for the Image
--                           Collection the Image belongs to.
--     position              image_position, the Image's 0-based position in
--                           that Image Collection.
--     listed                boolean, whether the Source still lists the Image.
--     last_seen_at          timestamptz, when the Worker last saw the Image
--                           listed.
--   Candidate keys
--     {id}              PRIMARY KEY (image_pkey).
--     {source_id, ref}  UNIQUE (image_source_ref_key): the Source's id names
--                       one Image within that Source.
--     {source_id, url}  UNIQUE (image_source_url_key): the Source's URL for
--                       the Image names one too, so crawling one Image again
--                       lands on one row. Both are whole UNIQUE constraints,
--                       not partial: the foreign key below references
--                       {source_id, ref}, which a partial index cannot serve,
--                       and an Image has no merged state whose identity would
--                       have to stay free.
--   Functional dependencies
--     The attributes are A = {id, source_id, ref, url, image_collection_ref,
--     position, listed, last_seen_at}. Each candidate key determines every
--     attribute, so id -> A, {source_id, ref} -> A and {source_id, url} -> A,
--     and every left side that contains one of them is a superkey. No other
--     left side determines another attribute. image_collection_ref alone does
--     not determine source_id, because two Sources may use the same Image
--     Collection id, nor any other attribute, because an Image Collection has
--     many Images. The same holds for ref alone, url alone and position alone:
--     the unique keys are per Source, and every Image Collection numbers its
--     Images from 0, where an unlisted Image keeps a position a listed Image
--     may take. listed is not derived from last_seen_at, and last_seen_at is
--     not derived from listed: two Images last seen at the same time need not
--     share the flag, and an Image last seen long ago may still be listed.
--     Both are facts recorded on the Image itself, and neither determines
--     anything else. So no FD has a non-key left side.
--     {source_id, image_collection_ref, position} determines a row among the
--     Images the Source lists, which the exclusion constraint below enforces,
--     but not among all Images: an unlisted Image keeps its last position and
--     a listed Image may take it. It is therefore no candidate key of this
--     table.
--   Join dependencies
--     A component of a JD that lies inside another adds nothing to the join and
--     drops out, so take the components pairwise incomparable. A component
--     that contains a candidate key determines its row completely: the row is
--     unique on that key and its tuple is in the join of the projections, so
--     the JD holds, and it is implied by that key. When no component contains a
--     candidate key the JD does not hold, and this witness refutes it: one row
--     per component, every row listed = false, holding the shared attributes'
--     values on their components' overlaps and fresh values for the attributes
--     outside their own component. The rows are unlisted, so the position rule
--     does not bind them. Fresh ids, and fresh source_id, ref and url values
--     for a row whose component lacks them, chosen away from every value
--     already used, keep the three keys: two rows share a source_id only when
--     both components contain source_id, and then both cannot contain ref, nor
--     both url, because either would put the candidate key {source_id, ref} or
--     {source_id, url} inside both components, which the case excludes. An
--     Image Collection of each row's Source with that row's
--     image_collection_ref, which the schema admits, keeps the foreign key.
--     The JD is nontrivial, so its components are pairwise incomparable and
--     there are at least two; no component holds all of the JD's attributes,
--     or it would contain the other components and they would have dropped
--     out, so each component is a proper subset and each row differs from the
--     joined tuple outside its own component. The joined tuple takes each
--     component's values, so it is no row. So a nontrivial JD holds exactly
--     when one of its components contains a candidate key, and no JD holds
--     that a key does not imply.
--   Rules
--     (source_id, image_collection_ref) references image_collection
--     (source_id, ref) ON DELETE RESTRICT: an Image's Image Collection is one
--     of its own Source, so the right ref under the wrong Source names no Image
--     Collection and is refused, and an Image Collection still named by an
--     Image cannot be deleted. The referenced columns are image_collection's
--     UNIQUE key image_collection_source_ref_key, so no transitive dependency
--     is needed. Referencing image_collection.id instead would put source_id
--     and image_collection_id side by side, where image_collection_id would
--     determine source_id: not BCNF.
--     image_image_collection_position_idx on (source_id,
--     image_collection_ref, position) covers every Image, listed or not, so
--     the Worker can compare a page against everything it knows, and reads a
--     listed show in position order from it without a sort.
--     image_listed_position_excl, EXCLUDE USING btree (source_id WITH =,
--     image_collection_ref WITH =, position WITH =) WHERE (listed), DEFERRABLE
--     INITIALLY IMMEDIATE: at most one listed Image per position in an Image
--     Collection, while an unlisted Image may keep the position it had. A
--     Worker that reorders a show sets the constraint deferred and swaps the
--     positions in one transaction; DEFERRABLE INITIALLY IMMEDIATE keeps every
--     other write checked at once. A partial UNIQUE index expresses the same
--     position rule but cannot be deferred.
--     An unlisted Image keeps its position and its last_seen_at until the
--     Worker next sees it; the two unique keys make the re-crawl an upsert that
--     updates that one row.

CREATE DOMAIN image_position AS integer
  CONSTRAINT image_position_non_negative CHECK (VALUE >= 0);

CREATE TABLE image (
  id bigint GENERATED ALWAYS AS IDENTITY,
  source_id smallint NOT NULL,
  ref source_ref NOT NULL,
  url http_url NOT NULL,
  image_collection_ref source_ref NOT NULL,
  position image_position NOT NULL,
  listed boolean NOT NULL DEFAULT true,
  last_seen_at timestamptz NOT NULL,
  CONSTRAINT image_pkey PRIMARY KEY (id),
  CONSTRAINT image_source_ref_key UNIQUE (source_id, ref),
  CONSTRAINT image_source_url_key UNIQUE (source_id, url),
  CONSTRAINT image_image_collection_ref_fkey
    FOREIGN KEY (source_id, image_collection_ref)
    REFERENCES image_collection (source_id, ref)
    ON DELETE RESTRICT,
  CONSTRAINT image_listed_position_excl
    EXCLUDE USING btree (source_id WITH =, image_collection_ref WITH =, position WITH =)
    WHERE (listed) DEFERRABLE INITIALLY IMMEDIATE
);

CREATE INDEX image_image_collection_position_idx
  ON image (source_id, image_collection_ref, position);

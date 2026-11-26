-- Migration 0004: Image Collections and their recheck state.
--
-- An Image Collection is one Source's set of Images of one Collection, of one
-- kind. Its Source's own id and URL name it within that Source, so a re-crawl
-- of the same firstVIEW collection_images.php?id=N lands on the same row and
-- never makes a duplicate. The Worker also records the picture count the
-- Source last reported and when it last checked, so it can find the Image
-- Collections due for a recheck.
--
-- Enum
--   image_collection_kind  runway, details, atmosphere, backstage, lookbook.
--
-- Domain
--   picture_count  integer where VALUE >= 0 (picture_count_non_negative). A
--                  Source reports how many pictures an Image Collection holds,
--                  which is never negative. Zero is a real report, of a set
--                  with no Images, and the check table's absence of a row, not
--                  a zero, means "never checked".
--
-- Table image_collection
--   Domains
--     id             bigint, GENERATED ALWAYS AS IDENTITY: 1 or more, never
--                    supplied by the caller.
--     source_id      smallint, source.id.
--     ref            source_ref, the Source's own id for the Image Collection.
--     url            http_url, the page the Image Collection is read from.
--     collection_id  bigint, collection.id: the Collection whose Images these
--                    are.
--     kind           image_collection_kind.
--   Candidate keys
--     {id}              PRIMARY KEY (image_collection_pkey).
--     {source_id, ref}  UNIQUE (image_collection_source_ref_key): the Source's
--                       id names one Image Collection within that Source.
--     {source_id, url}  UNIQUE (image_collection_source_url_key): the Source's
--                       URL for it names one too, so crawling one page again
--                       lands on one row. Both are whole UNIQUE constraints,
--                       not partial: there is no merged Image Collection whose
--                       identity must stay free, and 0005's Images reference
--                       {source_id, ref}, which a partial index cannot serve.
--   Functional dependencies
--     The attributes are A = {id, source_id, ref, url, collection_id, kind}.
--     Each candidate key determines every attribute, so id -> A,
--     {source_id, ref} -> A and {source_id, url} -> A, and every left side that
--     contains one of them is a superkey. No other left side determines
--     another attribute, so no FD has a non-key left side.
--     collection_id does not determine source_id, because a Collection has
--     Image Collections from several Sources; source_id does not determine
--     collection_id, because one Source photographs many Collections. A
--     Source's id and URL name an Image Collection only together with their
--     Source, so ref and url determine neither the other nor the Collection.
--     kind is a property of the set, and a Collection can hold two runway sets,
--     one from each of two Sources, so it determines nothing either, and a
--     mixed pair such as {collection_id, kind} is no key for the same reason.
--   Join dependencies
--     A component of a JD that lies inside another adds nothing to the join and
--     drops out, so take the components pairwise incomparable. A component
--     that contains a candidate key determines its row completely: the row is
--     unique on that key and its tuple is in the join of the projections, so
--     the JD holds, and it is implied by that key. When no component contains
--     a candidate key the JD does not hold, and this witness refutes it: one
--     row per non-empty component, holding that component's values and fresh
--     values for the attributes outside it. The JD is nontrivial, so its
--     components are pairwise incomparable and there are at least two; no
--     component holds all of the JD's attributes, or it would contain the
--     other components and they would have dropped out, so each component is a
--     proper subset and each row differs from the joined tuple outside its own
--     component. The joined tuple takes each component's values, so it is no
--     row. The rows satisfy the three keys: ids are fresh; where two rows share
--     a source_id, each takes a fresh ref and url; and where the JD names no
--     source_id, each row takes a fresh one of its own. The Collection has a
--     Source Link to every Source used, which the foreign key below requires.
--     So a nontrivial JD holds exactly when one of its components contains a
--     candidate key, and no JD holds that a key does not imply.
--   Rules
--     (collection_id, source_id) references collection_source_link
--     (collection_id, source_id) ON DELETE RESTRICT: an Image Collection's
--     Source must be one of its Collection's Source Links, so no Source can
--     contribute an Image Collection to a Collection it contributed nothing
--     else to, and a Source Link still named by an Image Collection cannot be
--     deleted. The referenced columns are the link's primary key, so no
--     transitive dependency is needed. image_collection_collection_id_idx
--     serves a Collection's Image Collections.
--
-- Table image_collection_check
--   Domains
--     image_collection_id  bigint, image_collection.id.
--     reported_count       picture_count, the number of Images the Source last
--                          reported for it.
--     checked_at           timestamptz, when the Worker last read its page.
--   Candidate keys
--     {image_collection_id}  PRIMARY KEY (image_collection_check_pkey): at
--                            most one check per Image Collection. An Image
--                            Collection never checked has no row here, so no
--                            column needs a null: absence is the "never", and a
--                            reported count of 0 stays a real check.
--   Join dependencies
--     The attributes are {image_collection_id, reported_count, checked_at},
--     and {image_collection_id} is the only candidate key. A component inside
--     another drops out, so the JDs to check are the six binaries and the two
--     ternaries. {image_collection_id} lies in the intersection of
--     *[{image_collection_id, reported_count}][{image_collection_id,
--     checked_at}], which that key therefore implies. The other five binaries
--     share at most one non-key attribute, so no key implies them and each is
--     refuted. Two checks of different Image Collections give
--     *[{image_collection_id}][{reported_count, checked_at}],
--     *[{reported_count}][{image_collection_id, checked_at}] and
--     *[{checked_at}][{image_collection_id, reported_count}] 4 joined rows for
--     the 2. Two checks that share the pair's common attribute give
--     *[{image_collection_id, reported_count}][{reported_count, checked_at}]
--     and *[{image_collection_id, checked_at}][{reported_count, checked_at}]
--     4 joined rows for the 2: the same count at two different times, or two
--     counts at the same time, cross them. *[{image_collection_id}]
--     [{reported_count}][{checked_at}] implies the refuted
--     *[{image_collection_id}][{reported_count, checked_at}], so it does not
--     hold. *[{image_collection_id, reported_count}][{image_collection_id,
--     checked_at}][{reported_count, checked_at}] is implied by
--     {image_collection_id}, whose component determines the other two
--     attributes. So no nontrivial JD holds that a key does not imply.
--     reported_count and checked_at belong to the one row the check writes,
--     because both are set by the same check: neither determines the other,
--     and neither means anything away from the check that recorded it.
--   Rules
--     image_collection_id references image_collection.id ON DELETE RESTRICT,
--     as for a Collection's City: a check is deleted itself, never by deleting
--     what it is about. image_collection_check_checked_at_idx serves the
--     due-for-recheck lookup checked_at < now() - interval '7 days'.

CREATE TYPE image_collection_kind AS ENUM
  ('runway', 'details', 'atmosphere', 'backstage', 'lookbook');

CREATE DOMAIN picture_count AS integer
  CONSTRAINT picture_count_non_negative CHECK (VALUE >= 0);

CREATE TABLE image_collection (
  id bigint GENERATED ALWAYS AS IDENTITY,
  source_id smallint NOT NULL,
  ref source_ref NOT NULL,
  url http_url NOT NULL,
  collection_id bigint NOT NULL,
  kind image_collection_kind NOT NULL,
  CONSTRAINT image_collection_pkey PRIMARY KEY (id),
  CONSTRAINT image_collection_collection_source_link_fkey
    FOREIGN KEY (collection_id, source_id)
    REFERENCES collection_source_link (collection_id, source_id)
    ON DELETE RESTRICT,
  CONSTRAINT image_collection_source_ref_key UNIQUE (source_id, ref),
  CONSTRAINT image_collection_source_url_key UNIQUE (source_id, url)
);

CREATE INDEX image_collection_collection_id_idx
  ON image_collection (collection_id);

CREATE TABLE image_collection_check (
  image_collection_id bigint NOT NULL,
  reported_count picture_count NOT NULL,
  checked_at timestamptz NOT NULL,
  CONSTRAINT image_collection_check_pkey PRIMARY KEY (image_collection_id),
  CONSTRAINT image_collection_check_image_collection_id_fkey
    FOREIGN KEY (image_collection_id)
    REFERENCES image_collection (id) ON DELETE RESTRICT
);

CREATE INDEX image_collection_check_checked_at_idx
  ON image_collection_check (checked_at);

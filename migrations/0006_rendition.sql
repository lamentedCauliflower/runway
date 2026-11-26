-- Migration 0006: Renditions and the stored objects they point at.
--
-- An Image has at most one full Rendition and at most one thumbnail Rendition.
-- Each Rendition points at a stored object, identified by the sha256 of its
-- bytes, so identical bytes are stored once however many Renditions use them.
-- Width, height and media type are facts about the bytes, not about the
-- Rendition that shows them, so they live on the stored object. The S3 key is
-- derived from the sha256 by the backend and is not stored.
--
-- Enum
--   rendition_kind  full, thumbnail. An Image holds at most one Rendition of
--                   each, which the key of rendition below expresses.
--
-- Domains
--   sha256_digest     bytea where octet_length(VALUE) = 32
--                     (sha256_digest_length): the sha256 of an object's bytes
--                     in its 32-byte form, never its 64-character hex text.
--   byte_count        bigint where VALUE > 0 (byte_count_positive): a stored
--                     object holds at least one byte.
--   pixel_count       integer where VALUE > 0 (pixel_count_positive): a stored
--                     object is at least one pixel wide and one pixel high.
--   image_media_type  text matching ^image/[a-z0-9][a-z0-9.+-]*$ under
--                     pg_c_utf8 (image_media_type_format): an image media type
--                     in lower case, such as image/jpeg or image/svg+xml. The
--                     match under pg_c_utf8 keeps [a-z] ASCII whatever the
--                     cluster's locale.
--
-- Table stored_object
--   Domains
--     sha256        sha256_digest, the object's identity: the sha256 of its
--                   bytes.
--     byte_size     byte_count, the number of bytes the object holds.
--     width         pixel_count, the width of the image those bytes are.
--     height        pixel_count, the height of it.
--     content_type  image_media_type, the media type of those bytes.
--   Candidate keys
--     {sha256}  PRIMARY KEY (stored_object_pkey): one row per distinct object,
--               so the same bytes are stored once and no two rows hold one
--               digest.
--   Functional dependencies
--     The attributes are A = {sha256, byte_size, width, height, content_type}.
--     {sha256} is a candidate key, so sha256 -> A and every left side that
--     contains sha256 is a superkey. No other left side determines another
--     attribute: size, width, height and type are independent facts about the
--     bytes, so two objects of one size need not share a width, a height or a
--     type, and likewise for each of the others. So sha256 -> (byte_size,
--     width, height, content_type) is the only FD.
--   Join dependencies
--     A component of a JD that lies inside another adds nothing to the join and
--     drops out, so take the components pairwise incomparable. A component
--     that contains the candidate key {sha256} determines its row completely:
--     the row is unique on that key and its tuple is in the join of the
--     projections, so the JD holds, and the key implies it. When no component
--     contains sha256 the JD does not hold, and this witness refutes it: one
--     row per component, holding that component's values and fresh values for
--     the attributes outside it, with a fresh sha256 on every row. No two rows
--     share a sha256, so the key holds; the JD is nontrivial, so its components
--     are pairwise incomparable and there are at least two, and no component
--     holds all of the JD's attributes, or it would contain the others and they
--     would have dropped out, so each row differs from the joined tuple outside
--     its own component, and the joined tuple, which takes each component's
--     values, is no row. So a nontrivial JD holds exactly when one of its
--     components contains {sha256}, and no JD holds that the key does not
--     imply.
--   Rules
--     The S3 key is derived from the sha256 by the backend, so no column and no
--     rule about the bucket belongs in this table.
--
-- Table rendition
--   Domains
--     image_id  bigint, image.id: the Image this Rendition shows.
--     kind      rendition_kind: full or thumbnail.
--     sha256    sha256_digest, stored_object.sha256: the stored object that
--               holds the bytes.
--   Candidate keys
--     {image_id, kind}  PRIMARY KEY (rendition_pkey): at most one Rendition of
--                       each kind per Image, so at most one full Rendition and
--                       at most one thumbnail Rendition.
--   Functional dependencies
--     The attributes are A = {image_id, kind, sha256}. {image_id, kind} is a
--     candidate key, so {image_id, kind} -> A and every left side that contains
--     both is a superkey. No other left side determines another attribute. An
--     Image has a full and a thumbnail Rendition, so image_id alone determines
--     neither kind nor object. Two Images may share one stored object, so
--     sha256 alone determines neither Image nor kind. kind is shared by many
--     Images, so it determines nothing. So (image_id, kind) -> sha256 is the
--     only FD, the ticket's "(image, kind) -> object".
--   Join dependencies
--     The attributes are A = {image_id, kind, sha256}, and {image_id, kind} is
--     the only candidate key. A component of a JD that lies inside another
--     drops out, so take the components pairwise incomparable; over three
--     attributes that leaves the six binaries and the two ternaries. Write I, K
--     and S for the three attributes. Every candidate key holds two attributes,
--     so the components of a binary JD share at most one attribute and no key
--     lies in their intersection: none of the six is implied, and each is
--     refuted by one of three two-row instances:
--       (I1, full, S1), (I1, thumbnail, S2)   one Image with both kinds
--         *[IK][IS]  the join on I gives the Image each object under both
--                    kinds, 4 rows for the 2.
--       (I1, full, S1), (I2, full, S2)        two Images, both full
--         *[IK][KS]  the join on K gives each Image both objects, 4 for the 2.
--       (I1, full, S1), (I2, thumbnail, S1)   two Images sharing one object
--         *[IS][KS]  the join on S gives the object both Images and both
--                    kinds, 4 rows for the 2.
--     Two rows that differ in all three attributes refute the three binaries
--     whose components share nothing, *[I][KS], *[K][IS] and *[S][IK]: the
--     cross product of the two projections has 4 rows for the 2. Of the
--     ternaries, *[I][K][S] is refuted by those same two rows, because the
--     product of the three projections has 8 rows for the 2. The other,
--     *[IK][IS][KS], holds and is implied by {image_id, kind}: that component is
--     the table projected on its key, one tuple per row, so the join with the
--     other two projections is the table itself. So no nontrivial JD holds that
--     a key does not imply.
--   Rules
--     image_id references image.id and sha256 references stored_object.sha256,
--     both ON DELETE RESTRICT: a Rendition names one Image and one stored
--     object, and neither row can be deleted while a Rendition points at it.
--     The referenced columns are the keys of their tables, so no transitive
--     dependency arises and no index is needed on the referring side. The key
--     on {image_id, kind} serves reading one Image's Renditions.
--
-- Storage Budget
--   The bytes stored are the sum of the stored objects' byte sizes, each object
--   counted once because each object is one row however many Renditions share
--   it:
--
--     SELECT coalesce(sum(byte_size), 0) FROM stored_object;
--
--   coalesce makes an empty table read 0 bytes rather than no row. It reads
--   every row, so it needs no index.

CREATE TYPE rendition_kind AS ENUM ('full', 'thumbnail');

CREATE DOMAIN sha256_digest AS bytea
  CONSTRAINT sha256_digest_length CHECK (octet_length(VALUE) = 32);

CREATE DOMAIN byte_count AS bigint
  CONSTRAINT byte_count_positive CHECK (VALUE > 0);

CREATE DOMAIN pixel_count AS integer
  CONSTRAINT pixel_count_positive CHECK (VALUE > 0);

CREATE DOMAIN image_media_type AS text
  CONSTRAINT image_media_type_format
  CHECK (VALUE COLLATE pg_c_utf8 ~ '^image/[a-z0-9][a-z0-9.+-]*$');

CREATE TABLE stored_object (
  sha256 sha256_digest,
  byte_size byte_count NOT NULL,
  width pixel_count NOT NULL,
  height pixel_count NOT NULL,
  content_type image_media_type NOT NULL,
  CONSTRAINT stored_object_pkey PRIMARY KEY (sha256)
);

CREATE TABLE rendition (
  image_id bigint NOT NULL,
  kind rendition_kind NOT NULL,
  sha256 sha256_digest NOT NULL,
  CONSTRAINT rendition_pkey PRIMARY KEY (image_id, kind),
  CONSTRAINT rendition_image_id_fkey FOREIGN KEY (image_id)
    REFERENCES image (id) ON DELETE RESTRICT,
  CONSTRAINT rendition_sha256_fkey FOREIGN KEY (sha256)
    REFERENCES stored_object (sha256) ON DELETE RESTRICT
);

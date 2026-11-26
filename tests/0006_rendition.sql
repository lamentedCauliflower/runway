-- Tests for migration 0006: Renditions and the stored objects they point at.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- One Source, one Designer and one Collection linked to it, an Image
-- Collection of that Collection, and two Images of it: a Rendition belongs to
-- one Image and points at one stored object.
INSERT INTO source (name) VALUES ('firstview');
INSERT INTO designer (name) VALUES ('Chanel');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s;
INSERT INTO collection (designer_id, season_year, season_term, category, gender)
SELECT id, 2024, 'spring_summer', 'ready_to_wear', 'women'
  FROM designer WHERE name = 'Chanel';
INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id FROM collection c, source s;
INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
SELECT s.id, '58096', 'https://example.test/collection_images.php?id=58096',
       c.id, 'runway'
  FROM source s, collection c;

INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
SELECT s.id, '9234467', 'https://example.test/files/9234467.jpg', ic.ref, 0,
       '2026-01-02 03:04:05+00'
  FROM source s
  JOIN image_collection ic ON ic.source_id = s.id
 WHERE s.name = 'firstview';
INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
SELECT s.id, '9234468', 'https://example.test/files/9234468.jpg', ic.ref, 1,
       '2026-01-02 03:04:05+00'
  FROM source s
  JOIN image_collection ic ON ic.source_id = s.id
 WHERE s.name = 'firstview';

-- The ids of the Images the file names, so that no assertion has to guess a
-- generated id.
CREATE TEMP TABLE image_ids (ref text PRIMARY KEY, id bigint);
INSERT INTO image_ids SELECT ref, id FROM image WHERE ref IN ('9234467', '9234468');
CREATE FUNCTION pg_temp.iid(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_ids WHERE ref = $1 $$;

-- A deterministic sha256 digest from a seed: md5's 32 hex digits twice are 64
-- hex digits, which decode to 32 bytes, the digest's length.
CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- that refused it. An empty constraint name is how the enum's own type check
-- reports itself.
CREATE FUNCTION pg_temp.refused(
  stmt text,
  expected_sqlstate text,
  expected_constraint text
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  state text;
  came_from text;
BEGIN
  BEGIN
    EXECUTE stmt;
  EXCEPTION WHEN others THEN
    GET STACKED DIAGNOSTICS
      state = RETURNED_SQLSTATE,
      came_from = CONSTRAINT_NAME;
    IF state IS DISTINCT FROM expected_sqlstate THEN
      RAISE EXCEPTION 'refused with SQLSTATE %, expected %: %',
        state, expected_sqlstate, stmt;
    END IF;
    IF coalesce(came_from, '') IS DISTINCT FROM expected_constraint THEN
      RAISE EXCEPTION 'refused by constraint %, expected %: %',
        quote_literal(coalesce(came_from, '')),
        quote_literal(expected_constraint),
        stmt;
    END IF;
    RETURN;
  END;
  RAISE EXCEPTION 'the schema accepted: %', stmt;
END
$$;

-- The header's Storage Budget query reads 0 bytes for no objects, not no row.
DO $$
DECLARE
  budget bigint;
BEGIN
  SELECT coalesce(sum(byte_size), 0) INTO budget FROM stored_object;
  IF budget IS DISTINCT FROM 0 THEN
    RAISE EXCEPTION 'the Storage Budget of no objects reads %, expected 0', budget;
  END IF;
END
$$;

-- A digest is exactly 32 bytes: 31 and 33 are refused by the domain.
SELECT pg_temp.refused(
  format('INSERT INTO stored_object (sha256, byte_size, width, height, content_type)'
         ' VALUES (%L, 10, 10, 10, %L)',
         decode(repeat('ab', 31), 'hex'), 'image/jpeg'),
  '23514', 'sha256_digest_length');

SELECT pg_temp.refused(
  format('INSERT INTO stored_object (sha256, byte_size, width, height, content_type)'
         ' VALUES (%L, 10, 10, 10, %L)',
         decode(repeat('ab', 33), 'hex'), 'image/jpeg'),
  '23514', 'sha256_digest_length');

-- A stored object has at least one byte and at least one pixel each way.
SELECT pg_temp.refused(
  format('INSERT INTO stored_object (sha256, byte_size, width, height, content_type)'
         ' VALUES (%L, 0, 10, 10, %L)', pg_temp.sha('zero bytes'), 'image/jpeg'),
  '23514', 'byte_count_positive');

SELECT pg_temp.refused(
  format('INSERT INTO stored_object (sha256, byte_size, width, height, content_type)'
         ' VALUES (%L, 10, 0, 10, %L)', pg_temp.sha('zero width'), 'image/jpeg'),
  '23514', 'pixel_count_positive');

SELECT pg_temp.refused(
  format('INSERT INTO stored_object (sha256, byte_size, width, height, content_type)'
         ' VALUES (%L, 10, 10, 0, %L)', pg_temp.sha('zero height'), 'image/jpeg'),
  '23514', 'pixel_count_positive');

-- The content type is an image media type: a non-image type is refused, and so
-- is "image/" with no subtype after it.
SELECT pg_temp.refused(
  format('INSERT INTO stored_object (sha256, byte_size, width, height, content_type)'
         ' VALUES (%L, 10, 10, 10, %L)', pg_temp.sha('text type'), 'text/plain'),
  '23514', 'image_media_type_format');

SELECT pg_temp.refused(
  format('INSERT INTO stored_object (sha256, byte_size, width, height, content_type)'
         ' VALUES (%L, 10, 10, 10, %L)', pg_temp.sha('bare image'), 'image/'),
  '23514', 'image_media_type_format');

-- The media type domain accepts a "+" and a ".", and the sizes accept their
-- lower bound of one. The object is removed again before the Storage Budget is
-- measured.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
VALUES (pg_temp.sha('svg'), 1, 1, 1, 'image/svg+xml');
DELETE FROM stored_object WHERE sha256 = pg_temp.sha('svg');

-- The two objects of one Image: the full image and the thumbnail we make.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
VALUES
  (pg_temp.sha('full'), 1000, 1200, 1800, 'image/jpeg'),
  (pg_temp.sha('thumbnail'), 200, 300, 450, 'image/jpeg');

INSERT INTO rendition (image_id, kind, sha256)
VALUES (pg_temp.iid('9234467'), 'full', pg_temp.sha('full'));

-- A second full Rendition of the same Image is refused by the key.
SELECT pg_temp.refused(
  format('INSERT INTO rendition (image_id, kind, sha256) VALUES (%s, %L, %L)',
         pg_temp.iid('9234467'), 'full', pg_temp.sha('thumbnail')),
  '23505', 'rendition_pkey');

-- One full plus one thumbnail is accepted, and a second thumbnail is refused.
INSERT INTO rendition (image_id, kind, sha256)
VALUES (pg_temp.iid('9234467'), 'thumbnail', pg_temp.sha('thumbnail'));

SELECT pg_temp.refused(
  format('INSERT INTO rendition (image_id, kind, sha256) VALUES (%s, %L, %L)',
         pg_temp.iid('9234467'), 'thumbnail', pg_temp.sha('full')),
  '23505', 'rendition_pkey');

-- A kind outside the enum is refused.
SELECT pg_temp.refused(
  format('INSERT INTO rendition (image_id, kind, sha256) VALUES (%s, %L, %L)',
         pg_temp.iid('9234468'), 'medium', pg_temp.sha('full')),
  '22P02', '');

-- A Rendition pointing at a sha256 no stored object has is refused, and so is
-- one pointing at an Image that does not exist.
SELECT pg_temp.refused(
  format('INSERT INTO rendition (image_id, kind, sha256) VALUES (%s, %L, %L)',
         pg_temp.iid('9234468'), 'thumbnail', pg_temp.sha('never stored')),
  '23503', 'rendition_sha256_fkey');

SELECT pg_temp.refused(
  format('INSERT INTO rendition (image_id, kind, sha256) VALUES (%s, %L, %L)',
         999999999, 'full', pg_temp.sha('full')),
  '23503', 'rendition_image_id_fkey');

-- The one Image now has exactly its full Rendition and its thumbnail.
DO $$
DECLARE
  found int;
  kinds text[];
BEGIN
  SELECT count(*), array_agg(kind::text ORDER BY kind) INTO found, kinds
    FROM rendition
   WHERE image_id = pg_temp.iid('9234467');
  IF found <> 2 OR kinds IS DISTINCT FROM ARRAY['full', 'thumbnail'] THEN
    RAISE EXCEPTION 'the Image left % Renditions of kinds %, expected 2 and {full,thumbnail}',
      found, kinds;
  END IF;
END
$$;

-- A second Image's full Rendition may share the first Image's stored object:
-- identical bytes are stored once and both Renditions point at that row.
INSERT INTO rendition (image_id, kind, sha256)
VALUES (pg_temp.iid('9234468'), 'full', pg_temp.sha('full'));

DO $$
DECLARE
  shared int;
  budget bigint;
BEGIN
  SELECT count(*) INTO shared
    FROM rendition
   WHERE sha256 = pg_temp.sha('full');
  IF shared <> 2 THEN
    RAISE EXCEPTION 'the shared stored object is named by % Renditions, expected 2', shared;
  END IF;

  -- 1000 bytes of the full object, counted once though two Renditions share it,
  -- plus 200 bytes of the thumbnail: 1200.
  SELECT coalesce(sum(byte_size), 0) INTO budget FROM stored_object;
  IF budget IS DISTINCT FROM 1200 THEN
    RAISE EXCEPTION 'the Storage Budget reads %, expected 1200', budget;
  END IF;
END
$$;

-- A stored object still named by a Rendition cannot be deleted, and neither can
-- an Image a Rendition belongs to: the foreign keys' ON DELETE RESTRICT raises
-- restrict_violation (23001), not the foreign_key_violation a NO ACTION check
-- raises.
SELECT pg_temp.refused(
  format('DELETE FROM stored_object WHERE sha256 = %L', pg_temp.sha('full')),
  '23001', 'rendition_sha256_fkey');

SELECT pg_temp.refused(
  format('DELETE FROM image WHERE id = %s', pg_temp.iid('9234467')),
  '23001', 'rendition_image_id_fkey');

ROLLBACK;

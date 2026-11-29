-- Tests for migrations 0016 and 0017: finding a stored object's Renditions by
-- its sha256, and whether the Catalogue API may serve it.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.
--
-- The catalogue below has two Designers, each with one Collection, one Image
-- Collection and Images. One Image has a full Rendition of its own object and a
-- thumbnail of an object a second Image also uses as its full Rendition, so
-- that one object is shared by two Images; a third object belongs to the other
-- Designer's Image, a fourth is stored but no Rendition uses it, and a fifth is
-- a digest no stored object has.

BEGIN;

-- A deterministic argon2id PHC string and sha256 digest from a seed, as in
-- tests/0012_hidden.sql and tests/0006_rendition.sql.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

-- The object digests the assertions name, each a label for one sha256. The
-- digest labelled 'never stored' is deliberately absent from stored_object.
CREATE TEMP TABLE object_digests (label text PRIMARY KEY, digest bytea NOT NULL);
INSERT INTO object_digests (label, digest) VALUES
  ('only chanel',   pg_temp.sha('only chanel')),
  ('shared',        pg_temp.sha('shared')),
  ('dior',          pg_temp.sha('dior')),
  ('unused',        pg_temp.sha('unused')),
  ('never stored',  pg_temp.sha('never stored'));
CREATE FUNCTION pg_temp.dig(label text) RETURNS bytea
  LANGUAGE sql STABLE
AS $$ SELECT digest FROM object_digests WHERE label = $1 $$;

-- Assert what stored_object_visible returned for the object with a label, and
-- name the object as the assertion's message should.
CREATE FUNCTION pg_temp.stored(
  what text,
  label text,
  expected boolean
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  got boolean;
BEGIN
  got := stored_object_visible(pg_temp.dig($2));
  IF got IS DISTINCT FROM $3 THEN
    RAISE EXCEPTION 'stored object % is %, expected %', what, got, $3;
  END IF;
END
$$;

INSERT INTO admin (login, password_hash) VALUES ('ada', pg_temp.phc('ada'));
CREATE FUNCTION pg_temp.admin_id() RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin WHERE login = 'ada' $$;

INSERT INTO source (name) VALUES ('firstview');

-- Chanel and Dior, each linked to the Source, with one Collection each in 2024
-- and one Image Collection of it.
CREATE TEMP TABLE designers (name text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO designer (name) VALUES ('Chanel'), ('Dior');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s
 WHERE s.name = 'firstview';
INSERT INTO designers SELECT name, id FROM designer;
CREATE FUNCTION pg_temp.did(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM designers WHERE name = $1 $$;

CREATE TEMP TABLE collections (label text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO collection (designer_id, season_year, season_term, category, gender)
VALUES
  (pg_temp.did('Chanel'), 2024, 'spring_summer', 'ready_to_wear', 'women'),
  (pg_temp.did('Dior'),   2024, 'cruise',        'swim',           'women');

INSERT INTO collections (label, id)
SELECT v.label, c.id
  FROM (VALUES ('chanel_2024', 'Chanel'), ('dior_2024', 'Dior'))
       AS v(label, designer)
  JOIN designer d ON d.name = v.designer
  JOIN collection c ON c.designer_id = d.id
 WHERE c.season_year = 2024;
CREATE FUNCTION pg_temp.cid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM collections WHERE label = $1 $$;

INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id FROM collection c, source s WHERE s.name = 'firstview';

CREATE TEMP TABLE image_collections (
  label text PRIMARY KEY,
  id bigint NOT NULL,
  ref text NOT NULL
);
INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
SELECT s.id, v.ref, 'https://example.test/collection_images.php?id=' || v.ref,
       pg_temp.cid(v.collection), 'runway'
  FROM (VALUES ('chanel_runway', '58096', 'chanel_2024'),
               ('dior_runway',   '58100', 'dior_2024'))
       AS v(label, ref, collection)
  JOIN source s ON s.name = 'firstview';
INSERT INTO image_collections (label, id, ref)
SELECT v.label, ic.id, ic.ref
  FROM (VALUES ('chanel_runway', '58096'), ('dior_runway', '58100'))
       AS v(label, ref)
  JOIN image_collection ic ON ic.ref = v.ref
  JOIN source s ON s.id = ic.source_id AND s.name = 'firstview';
CREATE FUNCTION pg_temp.icid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collections WHERE label = $1 $$;
CREATE FUNCTION pg_temp.icref(label text) RETURNS text
  LANGUAGE sql STABLE
AS $$ SELECT ref FROM image_collections WHERE label = $1 $$;

CREATE TEMP TABLE images (ref text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed,
                   last_seen_at)
SELECT s.id, v.ref, 'https://example.test/image/' || v.ref || '.jpg',
       pg_temp.icref(v.image_collection), v.position, true,
       '2026-01-02 03:04:05+00'
  FROM (VALUES ('9234467', 'chanel_runway', 0),
               ('9234468', 'chanel_runway', 1),
               ('9234600', 'dior_runway',   0))
       AS v(ref, image_collection, position)
  JOIN source s ON s.name = 'firstview';
INSERT INTO images (ref, id) SELECT ref, id FROM image;
CREATE FUNCTION pg_temp.iid(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM images WHERE ref = $1 $$;

-- The four stored objects, of which the unused one no Rendition names.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
VALUES
  (pg_temp.dig('only chanel'), 1000, 1200, 1800, 'image/jpeg'),
  (pg_temp.dig('shared'),       200,  300,  450, 'image/jpeg'),
  (pg_temp.dig('dior'),         800, 1000, 1500, 'image/jpeg'),
  (pg_temp.dig('unused'),       400,  600,  900, 'image/jpeg');

INSERT INTO rendition (image_id, kind, sha256)
VALUES
  (pg_temp.iid('9234467'), 'full',      pg_temp.dig('only chanel')),
  (pg_temp.iid('9234467'), 'thumbnail', pg_temp.dig('shared')),
  (pg_temp.iid('9234468'), 'full',      pg_temp.dig('shared')),
  (pg_temp.iid('9234600'), 'full',      pg_temp.dig('dior'));

-- 0016's index exists, as named, and is valid.
DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_index i ON i.indexrelid = c.oid
   WHERE c.relname = 'rendition_sha256_idx'
     AND n.nspname = current_schema()
     AND c.relkind = 'i'
     AND i.indisvalid;
  IF found <> 1 THEN
    RAISE EXCEPTION 'rendition_sha256_idx is missing or invalid: found % valid index(es)', found;
  END IF;
END
$$;

-- The digest labelled 'never stored' names no stored object at all, and the
-- unused object names none that a Rendition uses.
DO $$
DECLARE
  stored int;
  used int;
BEGIN
  SELECT count(*) INTO stored
    FROM stored_object WHERE sha256 = pg_temp.dig('never stored');
  IF stored <> 0 THEN
    RAISE EXCEPTION 'the test stored the digest it calls never stored';
  END IF;

  SELECT count(*) INTO used
    FROM rendition WHERE sha256 = pg_temp.dig('unused');
  IF used <> 0 THEN
    RAISE EXCEPTION 'the test uses the object it calls unused in % Rendition(s)', used;
  END IF;
END
$$;

-- With nothing Hidden every object a visible Image uses is visible; an object
-- no Rendition uses and a digest no object has are not.
DO $$
BEGIN
  PERFORM pg_temp.stored('only chanel', 'only chanel', true);
  PERFORM pg_temp.stored('shared', 'shared', true);
  PERFORM pg_temp.stored('dior', 'dior', true);
  PERFORM pg_temp.stored('unused', 'unused', false);
  PERFORM pg_temp.stored('never stored', 'never stored', false);
END
$$;

-- An object shared by two Images stays visible while either Image is visible,
-- whichever one is Hidden first, and stops being visible when both are.
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('9234468'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.stored('shared, with its second Image Hidden', 'shared', true);
END
$$;

DELETE FROM image_hidden WHERE image_id = pg_temp.iid('9234468');

INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('9234467'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.stored('shared, with its first Image Hidden', 'shared', true);
  PERFORM pg_temp.stored('only chanel', 'only chanel', false);
  PERFORM pg_temp.stored('dior', 'dior', true);
END
$$;

INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('9234468'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.stored('shared, with both its Images Hidden', 'shared', false);
END
$$;

DELETE FROM image_hidden WHERE image_id IN (pg_temp.iid('9234467'), pg_temp.iid('9234468'));

-- A Hidden Image Collection withholds the Images under it, and so their
-- objects; the other Designer's object stays visible.
INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
VALUES (pg_temp.icid('chanel_runway'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.stored('only chanel, under a Hidden Image Collection',
    'only chanel', false);
  PERFORM pg_temp.stored('shared, under a Hidden Image Collection', 'shared', false);
  PERFORM pg_temp.stored('dior', 'dior', true);
END
$$;

DELETE FROM image_collection_hidden
 WHERE image_collection_id = pg_temp.icid('chanel_runway');

-- A Hidden Collection withholds its Image Collections and Images, and so their
-- objects.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('chanel_2024'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.stored('only chanel, under a Hidden Collection',
    'only chanel', false);
  PERFORM pg_temp.stored('shared, under a Hidden Collection', 'shared', false);
  PERFORM pg_temp.stored('dior', 'dior', true);
END
$$;

DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('chanel_2024');

-- A Hidden Designer withholds everything under it, and so their objects.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Chanel'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.stored('only chanel, under a Hidden Designer',
    'only chanel', false);
  PERFORM pg_temp.stored('shared, under a Hidden Designer', 'shared', false);
  PERFORM pg_temp.stored('dior', 'dior', true);
END
$$;

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Chanel');

-- Unhiding everything brings every used object back.
DO $$
BEGIN
  PERFORM pg_temp.stored('only chanel, after unhiding', 'only chanel', true);
  PERFORM pg_temp.stored('shared, after unhiding', 'shared', true);
  PERFORM pg_temp.stored('dior, after unhiding', 'dior', true);
END
$$;

-- The lookup by sha256 is served by rendition_sha256_idx. Sequential scans are
-- disabled so that the plan has to name the index.
SET LOCAL enable_seqscan = off;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE format(
    'EXPLAIN (FORMAT JSON) SELECT image_id FROM rendition WHERE sha256 = %L',
    pg_temp.dig('shared'))
    INTO plan;
  IF plan::text NOT LIKE '%rendition_sha256_idx%' THEN
    RAISE EXCEPTION 'the lookup by sha256 did not use rendition_sha256_idx: %',
      plan::text;
  END IF;
END
$$;

ROLLBACK;

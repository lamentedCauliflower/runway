-- Tests for migration 0032: the Image feed's Images and Image Collections.
--
-- Each assertion raises an exception when feed_image or feed_image_collection
-- disagrees with the rule functions the migration's header names, or when a
-- row is missing or present that the scenario says it must not be. psql runs
-- with ON_ERROR_STOP=on, so a raise fails the harness. The file runs in one
-- transaction and rolls it back, so it leaves nothing behind for later files.
--
-- The scenario writes every table a trigger of 0032 watches, one kind of write
-- at a time, and compares both relations with their rules after each: Renditions
-- inserted one by one, in one statement, changed and deleted; an Image moved,
-- repositioned, Hidden and unhidden; a stored object changed; an Image
-- Collection added, Hidden, unhidden, retyped and moved; a Collection Hidden,
-- merged, unmerged, re-seasoned and given to another Designer; a Designer
-- Hidden, merged, unmerged and renamed; a Collection's City set, changed and
-- cleared, and a City renamed. A Worker-style rewrite of an Image that changes
-- nothing must leave its row alone.

BEGIN;

CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

INSERT INTO source (name) VALUES ('firstview');
INSERT INTO admin (login, password_hash) VALUES ('ada', pg_temp.phc('ada'));
CREATE FUNCTION pg_temp.admin_id() RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin WHERE login = 'ada' $$;

CREATE TEMP TABLE designers (name text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.did(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM designers WHERE name = $1 $$;

CREATE FUNCTION pg_temp.add_designer(name text) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO designer (name) VALUES ($1) RETURNING id INTO new_id;
  INSERT INTO designer_source_link (designer_id, source_id, name)
  SELECT new_id, s.id, $1 FROM source s;
  INSERT INTO designers (name, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

CREATE TEMP TABLE collections (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.cid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_collection(label text, designer text, season_year int)
  RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  VALUES (pg_temp.did($2), $3::season_year, 'spring_summer', 'ready_to_wear', 'women')
  RETURNING id INTO new_id;
  INSERT INTO collection_source_link (collection_id, source_id)
  SELECT new_id, s.id FROM source s;
  INSERT INTO collections (label, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

CREATE TEMP TABLE image_collections (label text PRIMARY KEY, id bigint NOT NULL, ref text NOT NULL);
CREATE FUNCTION pg_temp.icid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_ic(label text, collection_label text, kind text)
  RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, $1, 'https://example.test/collection_images/' || $1,
         pg_temp.cid($2), $3::image_collection_kind
    FROM source s
  RETURNING id INTO new_id;
  INSERT INTO image_collections (label, id, ref) VALUES ($1, new_id, $1);
  RETURN new_id;
END
$$;

CREATE TEMP TABLE images (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.iid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM images WHERE label = $1 $$;

-- A stored object, then a Rendition of an Image that names it.
CREATE FUNCTION pg_temp.add_rendition(image_label text, kind text, size int)
  RETURNS void
  LANGUAGE sql
AS $$
  INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
  VALUES (pg_temp.sha($1 || ' ' || $2), $3, $3 + 1, $3 + 2, 'image/jpeg')
  ON CONFLICT (sha256) DO NOTHING;
  INSERT INTO rendition (image_id, kind, sha256)
  VALUES (pg_temp.iid($1), $2::rendition_kind, pg_temp.sha($1 || ' ' || $2));
$$;

CREATE FUNCTION pg_temp.add_image(label text, ic_label text, image_position int)
  RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
  SELECT ic.source_id, $1, 'https://example.test/image/' || $1 || '.jpg', ic.ref, $3,
         true, '2026-01-02 03:04:05+00'
    FROM image_collection ic
   WHERE ic.id = pg_temp.icid($2)
  RETURNING id INTO new_id;
  INSERT INTO images (label, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

-- Both relations are exactly what their rules say, in both directions.
CREATE FUNCTION pg_temp.assert_feed(step text) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  extra bigint;
  missing bigint;
BEGIN
  SELECT count(*) INTO extra FROM (
    SELECT * FROM feed_image
    EXCEPT
    SELECT * FROM feed_image_rows(ARRAY(SELECT id FROM image))
  ) s;
  SELECT count(*) INTO missing FROM (
    SELECT * FROM feed_image_rows(ARRAY(SELECT id FROM image))
    EXCEPT
    SELECT * FROM feed_image
  ) s;
  IF extra <> 0 OR missing <> 0 THEN
    RAISE EXCEPTION 'feed_image after %: % stale or wrong rows, % missing', $1, extra, missing;
  END IF;

  SELECT count(*) INTO extra FROM (
    SELECT * FROM feed_image_collection
    EXCEPT
    SELECT * FROM feed_image_collection_rows(ARRAY(SELECT id FROM collection))
  ) s;
  SELECT count(*) INTO missing FROM (
    SELECT * FROM feed_image_collection_rows(ARRAY(SELECT id FROM collection))
    EXCEPT
    SELECT * FROM feed_image_collection
  ) s;
  IF extra <> 0 OR missing <> 0 THEN
    RAISE EXCEPTION 'feed_image_collection after %: % stale or wrong rows, % missing',
      $1, extra, missing;
  END IF;
END
$$;

CREATE FUNCTION pg_temp.assert_image(step text, image_label text, expected boolean)
  RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  IF (SELECT count(*) FROM feed_image WHERE image_id = pg_temp.iid($2)) <> expected::int THEN
    RAISE EXCEPTION 'feed_image row of % after %: expected %', $2, $1,
      CASE WHEN $3 THEN 'a row' ELSE 'no row' END;
  END IF;
END
$$;

-- The survivor Collection the Image Collection's row names, or none.
CREATE FUNCTION pg_temp.assert_ic(step text, ic_label text, expected_survivor text)
  RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  got bigint;
  expected bigint;
BEGIN
  SELECT f.collection_id INTO got
    FROM feed_image_collection f
   WHERE f.image_collection_id = pg_temp.icid($2);
  IF $3 IS NOT NULL THEN
    expected := pg_temp.cid($3);
  END IF;
  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION 'feed_image_collection row of % after %: survivor %, expected %',
      $2, $1, got, coalesce($3, 'no row');
  END IF;
END
$$;

SELECT pg_temp.add_designer('Alpha');
SELECT pg_temp.add_designer('Bravo');
INSERT INTO city (country, name) VALUES ('France', 'Paris'), ('Italy', 'Milan');

SELECT pg_temp.add_collection('a25', 'Alpha', 2025);
SELECT pg_temp.add_collection('a24', 'Alpha', 2024);
SELECT pg_temp.add_collection('b25', 'Bravo', 2025);
SELECT pg_temp.assert_feed('Collections without Image Collections');

-- Image Collections: a visible Collection's has a row at once.
SELECT pg_temp.add_ic('a25_runway', 'a25', 'runway');
SELECT pg_temp.add_ic('a25_details', 'a25', 'details');
SELECT pg_temp.add_ic('a24_runway', 'a24', 'runway');
SELECT pg_temp.add_ic('b25_runway', 'b25', 'runway');
SELECT pg_temp.assert_feed('Image Collections inserted');
SELECT pg_temp.assert_ic('an Image Collection of a visible Collection', 'a25_runway', 'a25');

-- Images: none is servable until it has both Renditions.
SELECT pg_temp.add_image('i0', 'a25_runway', 0);
SELECT pg_temp.add_image('i1', 'a25_runway', 1);
SELECT pg_temp.add_image('i2', 'a25_runway', 2);
SELECT pg_temp.add_image('i3', 'a24_runway', 0);
SELECT pg_temp.assert_image('Images with no Rendition', 'i0', false);
SELECT pg_temp.add_rendition('i0', 'thumbnail', 10);
SELECT pg_temp.assert_image('a thumbnail alone', 'i0', false);
SELECT pg_temp.add_rendition('i0', 'full', 100);
SELECT pg_temp.assert_image('both Renditions, one by one', 'i0', true);
SELECT pg_temp.assert_feed('the first Image completed');

-- Two Renditions written by one statement, and by one statement for several
-- Images.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
SELECT pg_temp.sha(l || ' ' || k), 50, 60, 70, 'image/jpeg'
  FROM unnest(ARRAY['i1', 'i2', 'i3']) AS l, unnest(ARRAY['thumbnail', 'full']) AS k;
INSERT INTO rendition (image_id, kind, sha256)
SELECT pg_temp.iid(l), k::rendition_kind, pg_temp.sha(l || ' ' || k)
  FROM unnest(ARRAY['i1', 'i2', 'i3']) AS l, unnest(ARRAY['thumbnail', 'full']) AS k;
SELECT pg_temp.assert_image('a bulk Rendition insert', 'i1', true);
SELECT pg_temp.assert_image('a bulk Rendition insert', 'i3', true);
SELECT pg_temp.assert_feed('a bulk Rendition insert');

-- A Rendition re-pointed at other bytes, and deleted.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
VALUES (pg_temp.sha('new full'), 7, 8, 9, 'image/webp');
UPDATE rendition SET sha256 = pg_temp.sha('new full')
 WHERE image_id = pg_temp.iid('i1') AND kind = 'full';
SELECT pg_temp.assert_feed('a Rendition re-pointed');
DELETE FROM rendition WHERE image_id = pg_temp.iid('i2') AND kind = 'thumbnail';
SELECT pg_temp.assert_image('a Rendition deleted', 'i2', false);
SELECT pg_temp.assert_feed('a Rendition deleted');
INSERT INTO rendition (image_id, kind, sha256)
VALUES (pg_temp.iid('i2'), 'thumbnail', pg_temp.sha('i2 thumbnail'));
SELECT pg_temp.assert_image('a Rendition written back', 'i2', true);

-- A Worker-style rewrite that changes nothing leaves the row as it is; one that
-- changes the position or the Image Collection moves it.
UPDATE image SET position = position, last_seen_at = now(), listed = true
 WHERE id = pg_temp.iid('i0');
SELECT pg_temp.assert_feed('an Image rewritten unchanged');
UPDATE image SET position = 9 WHERE id = pg_temp.iid('i0');
SELECT pg_temp.assert_feed('an Image repositioned');
UPDATE image SET image_collection_ref = (
  SELECT ic.ref FROM image_collection ic WHERE ic.id = pg_temp.icid('a25_details'))
 WHERE id = pg_temp.iid('i2');
SELECT pg_temp.assert_feed('an Image moved to another Image Collection');

-- A stored object whose metadata changes.
UPDATE stored_object SET width = width + 1, content_type = 'image/png'
 WHERE sha256 = pg_temp.sha('i0 full');
SELECT pg_temp.assert_feed('a stored object changed');

-- A Hidden Image is not in feed_image; unhiding brings it back.
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('i1'), pg_temp.admin_id());
SELECT pg_temp.assert_image('a Hidden Image', 'i1', false);
SELECT pg_temp.assert_feed('an Image Hidden');
DELETE FROM image_hidden WHERE image_id = pg_temp.iid('i1');
SELECT pg_temp.assert_image('an unhidden Image', 'i1', true);
SELECT pg_temp.assert_feed('an Image unhidden');

-- A Hidden Image Collection has no row; its Images keep theirs.
INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
VALUES (pg_temp.icid('a25_runway'), pg_temp.admin_id());
SELECT pg_temp.assert_ic('a Hidden Image Collection', 'a25_runway', NULL);
SELECT pg_temp.assert_image('an Image of a Hidden Image Collection', 'i0', true);
SELECT pg_temp.assert_feed('an Image Collection Hidden');
DELETE FROM image_collection_hidden WHERE image_collection_id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_ic('an unhidden Image Collection', 'a25_runway', 'a25');
SELECT pg_temp.assert_feed('an Image Collection unhidden');

-- A kind change, and an Image Collection given to another Collection.
UPDATE image_collection SET kind = 'lookbook' WHERE id = pg_temp.icid('a25_details');
SELECT pg_temp.assert_feed('an Image Collection retyped');
UPDATE image_collection SET collection_id = pg_temp.cid('b25')
 WHERE id = pg_temp.icid('a25_details');
SELECT pg_temp.assert_ic('an Image Collection moved', 'a25_details', 'b25');
SELECT pg_temp.assert_feed('an Image Collection moved');

-- A Hidden Collection withdraws its Image Collections.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('a24'), pg_temp.admin_id());
SELECT pg_temp.assert_ic('a Hidden Collection', 'a24_runway', NULL);
SELECT pg_temp.assert_feed('a Collection Hidden');
DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('a24');
SELECT pg_temp.assert_ic('an unhidden Collection', 'a24_runway', 'a24');
SELECT pg_temp.assert_feed('a Collection unhidden');

-- A Collection merged into another has its Image Collections under the
-- survivor, which is the survivor's Season, category, gender and City; an
-- Unmerge gives them back.
UPDATE collection SET merged_into_id = pg_temp.cid('a25') WHERE id = pg_temp.cid('a24');
SELECT pg_temp.assert_ic('a merged Collection', 'a24_runway', 'a25');
SELECT pg_temp.assert_feed('a Collection merged');
UPDATE collection SET merged_into_id = NULL WHERE id = pg_temp.cid('a24');
SELECT pg_temp.assert_ic('an unmerged Collection', 'a24_runway', 'a24');
SELECT pg_temp.assert_feed('a Collection unmerged');
UPDATE collection SET merged_into_id = pg_temp.cid('a25') WHERE id = pg_temp.cid('a24');

-- The survivor's own attributes reach the merged tree's rows.
UPDATE collection SET season_year = 2026, season_term = 'fall_winter',
                      category = 'haute_couture', gender = 'men'
 WHERE id = pg_temp.cid('a25');
SELECT pg_temp.assert_feed('a Season, category and gender changed');

-- A Collection's City: set, changed and cleared; a City renamed.
INSERT INTO collection_city (collection_id, city_id)
VALUES (pg_temp.cid('a25'), (SELECT id FROM city WHERE name = 'Paris'));
SELECT pg_temp.assert_feed('a City set');
UPDATE collection_city SET city_id = (SELECT id FROM city WHERE name = 'Milan')
 WHERE collection_id = pg_temp.cid('a25');
SELECT pg_temp.assert_feed('a City changed');
UPDATE city SET name = 'Milano' WHERE name = 'Milan';
SELECT pg_temp.assert_feed('a City renamed');
DELETE FROM collection_city WHERE collection_id = pg_temp.cid('a25');
SELECT pg_temp.assert_feed('a City cleared');

-- A Collection given to another Designer.
UPDATE collection SET designer_id = pg_temp.did('Bravo') WHERE id = pg_temp.cid('a25');
SELECT pg_temp.assert_feed('a Collection given to another Designer');
UPDATE collection SET designer_id = pg_temp.did('Alpha') WHERE id = pg_temp.cid('a25');

-- A Designer merged into another: its Collections show the survivor's name;
-- a rename shows at once; a Hidden Designer withdraws every Collection.
UPDATE designer SET merged_into_id = pg_temp.did('Alpha') WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_feed('a Designer merged');
UPDATE designer SET name = 'Alpha House' WHERE id = pg_temp.did('Alpha');
SELECT pg_temp.assert_feed('a Designer renamed');
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Alpha'), pg_temp.admin_id());
SELECT pg_temp.assert_ic('a Hidden Designer', 'a25_runway', NULL);
SELECT pg_temp.assert_ic('a Designer merged into a Hidden one', 'b25_runway', NULL);
SELECT pg_temp.assert_feed('a Designer Hidden');
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Alpha');
SELECT pg_temp.assert_ic('an unhidden Designer', 'a25_runway', 'a25');
SELECT pg_temp.assert_feed('a Designer unhidden');
UPDATE designer SET merged_into_id = NULL WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_feed('a Designer unmerged');

-- The migration's own fill: both relations rebuilt from the rules equal what
-- the triggers kept.
CREATE TEMP TABLE kept_images AS SELECT * FROM feed_image;
CREATE TEMP TABLE kept_image_collections AS SELECT * FROM feed_image_collection;
DELETE FROM feed_image;
DELETE FROM feed_image_collection;
INSERT INTO feed_image_collection
SELECT * FROM feed_image_collection_rows(ARRAY(SELECT c.id FROM collection c));
INSERT INTO feed_image SELECT * FROM feed_image_rows(ARRAY(SELECT i.id FROM image i));
DO $$
BEGIN
  IF EXISTS (
       (SELECT * FROM feed_image EXCEPT SELECT * FROM kept_images)
       UNION ALL
       (SELECT * FROM kept_images EXCEPT SELECT * FROM feed_image)
     ) THEN
    RAISE EXCEPTION 'a rebuilt feed_image differs from the one the triggers kept';
  END IF;
  IF EXISTS (
       (SELECT * FROM feed_image_collection EXCEPT SELECT * FROM kept_image_collections)
       UNION ALL
       (SELECT * FROM kept_image_collections EXCEPT SELECT * FROM feed_image_collection)
     ) THEN
    RAISE EXCEPTION 'a rebuilt feed_image_collection differs from the one the triggers kept';
  END IF;
  IF (SELECT count(*) FROM feed_image) = 0
     OR (SELECT count(*) FROM feed_image_collection) = 0 THEN
    RAISE EXCEPTION 'the scenario left the relations empty, so it proved nothing';
  END IF;
END
$$;

ROLLBACK;

-- Tests for migration 0039: image_batch_item.
--
-- Each assertion raises an exception when image_batch_item disagrees with its
-- rule, image_batch_item_rows, or with the join of feed_image and
-- feed_image_collection written out here again, in either direction. psql runs
-- with ON_ERROR_STOP=on, so a raise fails the harness. The file runs in one
-- transaction and rolls it back.
--
-- The scenario writes every table whose change reaches a row, one kind of write
-- at a time, and compares the table after each: Images completed one by one
-- and in one statement; a Rendition re-pointed and deleted; a stored object
-- changed; an Image, an Image Collection, a Collection and a Designer Hidden
-- and unhidden; a Collection merged and unmerged; Season, City and Designer
-- changed; a Designer merged, renamed and unmerged; and the feed tables written
-- to directly. It ends with the migration's own fill, which must equal what the
-- triggers kept, and with the table's indexes.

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

-- The table is exactly what its rule says, and the join of the two feed
-- relations, in both directions.
CREATE FUNCTION pg_temp.assert_items(step text) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  extra bigint;
  missing bigint;
BEGIN
  SELECT count(*) INTO extra FROM (
    SELECT * FROM image_batch_item
    EXCEPT
    SELECT * FROM image_batch_item_rows(ARRAY(SELECT image_id FROM feed_image))
  ) s;
  SELECT count(*) INTO missing FROM (
    SELECT * FROM image_batch_item_rows(ARRAY(SELECT image_id FROM feed_image))
    EXCEPT
    SELECT * FROM image_batch_item
  ) s;
  IF extra <> 0 OR missing <> 0 THEN
    RAISE EXCEPTION 'image_batch_item after %: % stale or wrong rows, % missing',
      $1, extra, missing;
  END IF;

  SELECT count(*) INTO extra FROM (
    SELECT i.image_id, i.image_collection_id, i.position, i.thumbnail_sha256,
           i.full_sha256, i.kind, i.collection_id, i.designer_id, i.designer_name,
           i.season_year, i.season_term, i.category, i.gender, i.city_id, i.city_name
      FROM image_batch_item i
    EXCEPT
    SELECT fi.image_id, fic.image_collection_id, fi.position, fi.thumbnail_sha256,
           fi.full_sha256, fic.kind, fic.collection_id, fic.designer_id,
           fic.designer_name, fic.season_year, fic.season_term, fic.category,
           fic.gender, fic.city_id, fic.city_name
      FROM feed_image fi
      JOIN feed_image_collection fic ON fic.image_collection_id = fi.image_collection_id
  ) s;
  SELECT count(*) INTO missing FROM (
    SELECT fi.image_id, fic.image_collection_id, fi.position, fi.thumbnail_sha256,
           fi.full_sha256, fic.kind, fic.collection_id, fic.designer_id,
           fic.designer_name, fic.season_year, fic.season_term, fic.category,
           fic.gender, fic.city_id, fic.city_name
      FROM feed_image fi
      JOIN feed_image_collection fic ON fic.image_collection_id = fi.image_collection_id
    EXCEPT
    SELECT i.image_id, i.image_collection_id, i.position, i.thumbnail_sha256,
           i.full_sha256, i.kind, i.collection_id, i.designer_id, i.designer_name,
           i.season_year, i.season_term, i.category, i.gender, i.city_id, i.city_name
      FROM image_batch_item i
  ) s;
  IF extra <> 0 OR missing <> 0 THEN
    RAISE EXCEPTION 'image_batch_item after %: % rows the feed join does not hold, % it does',
      $1, extra, missing;
  END IF;
END
$$;

-- Whether an Image has a row.
CREATE FUNCTION pg_temp.assert_item(step text, label text, expected boolean)
  RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM image_batch_item WHERE image_id = pg_temp.iid($2)) <> $3 THEN
    RAISE EXCEPTION 'image_batch_item of % after %: %', $2, $1,
      CASE WHEN $3 THEN 'missing' ELSE 'present' END;
  END IF;
END
$$;

SELECT pg_temp.add_designer('Alpha');
SELECT pg_temp.add_designer('Bravo');
INSERT INTO city (country, name) VALUES ('France', 'Paris'), ('Italy', 'Milan');

SELECT pg_temp.add_collection('a25', 'Alpha', 2025);
SELECT pg_temp.add_collection('a24', 'Alpha', 2024);
SELECT pg_temp.add_collection('b25', 'Bravo', 2025);
SELECT pg_temp.add_ic('a25_runway', 'a25', 'runway');
SELECT pg_temp.add_ic('a25_details', 'a25', 'details');
SELECT pg_temp.add_ic('a24_runway', 'a24', 'runway');
SELECT pg_temp.add_ic('b25_runway', 'b25', 'runway');
SELECT pg_temp.add_image('a0', 'a25_runway', 0);
SELECT pg_temp.add_image('a1', 'a25_runway', 1);
SELECT pg_temp.add_image('d0', 'a25_details', 0);
SELECT pg_temp.add_image('o0', 'a24_runway', 0);
SELECT pg_temp.add_image('b0', 'b25_runway', 0);
SELECT pg_temp.assert_items('Collections without a Cover');

-- A Cover appears when its Image has both Renditions, with its item at once.
SELECT pg_temp.add_rendition('a0', 'thumbnail', 10);
SELECT pg_temp.assert_items('a thumbnail alone');
SELECT pg_temp.add_rendition('a0', 'full', 100);
SELECT pg_temp.assert_items('the first Cover');

-- Several Covers in one statement.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
SELECT pg_temp.sha(l || ' ' || k), 50, 60, 70, 'image/jpeg'
  FROM unnest(ARRAY['a1', 'o0', 'b0']) AS l, unnest(ARRAY['thumbnail', 'full']) AS k;
INSERT INTO rendition (image_id, kind, sha256)
SELECT pg_temp.iid(l), k::rendition_kind, pg_temp.sha(l || ' ' || k)
  FROM unnest(ARRAY['a1', 'o0', 'b0']) AS l, unnest(ARRAY['thumbnail', 'full']) AS k;
SELECT pg_temp.assert_items('a bulk Rendition insert');

-- A Rendition re-pointed at other bytes; a stored object changed.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
VALUES (pg_temp.sha('new full'), 7, 8, 9, 'image/webp');
UPDATE rendition SET sha256 = pg_temp.sha('new full')
 WHERE image_id = pg_temp.iid('a0') AND kind = 'full';
SELECT pg_temp.assert_items('a Cover Rendition re-pointed');
UPDATE stored_object SET width = width + 1, content_type = 'image/png'
 WHERE sha256 = pg_temp.sha('a0 thumbnail');
SELECT pg_temp.assert_items('a Cover stored object changed');

-- A Rendition of the Cover deleted: the Cover passes to the next Image, and
-- returns when the Rendition is written back.
DELETE FROM rendition WHERE image_id = pg_temp.iid('a0') AND kind = 'thumbnail';
SELECT pg_temp.assert_items('a Cover Rendition deleted');
INSERT INTO rendition (image_id, kind, sha256)
VALUES (pg_temp.iid('a0'), 'thumbnail', pg_temp.sha('a0 thumbnail'));
SELECT pg_temp.assert_items('a Rendition written back');

-- A Hidden Cover Image gives way; unhiding returns it.
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('a0'), pg_temp.admin_id());
SELECT pg_temp.assert_items('a Cover Image Hidden');
DELETE FROM image_hidden WHERE image_id = pg_temp.iid('a0');
SELECT pg_temp.assert_items('a Cover Image unhidden');

-- An Image repositioned moves the Cover; moved to another Image Collection it
-- carries that Image Collection's kind.
UPDATE image SET position = 5 WHERE id = pg_temp.iid('a0');
SELECT pg_temp.assert_items('a Cover Image repositioned');
UPDATE image SET position = 0 WHERE id = pg_temp.iid('a0');
SELECT pg_temp.assert_items('a Cover Image back');

-- A Hidden Image Collection: the Cover passes on, and the row follows.
INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
VALUES (pg_temp.icid('a25_runway'), pg_temp.admin_id());
SELECT pg_temp.assert_items('an Image Collection Hidden');
DELETE FROM image_collection_hidden WHERE image_collection_id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_items('an Image Collection unhidden');

-- An Image Collection retyped, and given to another Collection.
UPDATE image_collection SET kind = 'lookbook' WHERE id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_items('an Image Collection retyped');
UPDATE image_collection SET kind = 'runway' WHERE id = pg_temp.icid('a25_runway');
UPDATE image_collection SET collection_id = pg_temp.cid('b25')
 WHERE id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_items('an Image Collection moved');
UPDATE image_collection SET collection_id = pg_temp.cid('a25')
 WHERE id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_items('an Image Collection moved back');

-- A Hidden Collection has no Cover and no row; unhidden, it has both.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('a24'), pg_temp.admin_id());
SELECT pg_temp.assert_items('a Collection Hidden');
DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('a24');
SELECT pg_temp.assert_items('a Collection unhidden');

-- A Merge: the merged Collection has no row, and the survivor's item carries
-- the survivor's Season; an Unmerge gives the row back.
UPDATE collection SET merged_into_id = pg_temp.cid('a25') WHERE id = pg_temp.cid('a24');
SELECT pg_temp.assert_items('a Collection merged');
UPDATE collection SET merged_into_id = NULL WHERE id = pg_temp.cid('a24');
SELECT pg_temp.assert_items('a Collection unmerged');
UPDATE collection SET merged_into_id = pg_temp.cid('a25') WHERE id = pg_temp.cid('a24');
SELECT pg_temp.assert_items('a Collection merged again');

-- A Collection of another Designer merged into one: the survivor is listed
-- under both Designers, the merged Collection under neither; an Unmerge
-- restores both.
UPDATE collection SET merged_into_id = pg_temp.cid('a25') WHERE id = pg_temp.cid('b25');
SELECT pg_temp.assert_items('a Collection merged into another Designer''s');
UPDATE collection SET merged_into_id = NULL WHERE id = pg_temp.cid('b25');
SELECT pg_temp.assert_items('a cross-Designer Merge undone');

-- Season, category and gender, City set, changed and cleared, a City renamed.
UPDATE collection SET season_year = 2026, season_term = 'fall_winter',
                      category = 'haute_couture', gender = 'men'
 WHERE id = pg_temp.cid('a25');
SELECT pg_temp.assert_items('a Season, category and gender changed');
INSERT INTO collection_city (collection_id, city_id)
VALUES (pg_temp.cid('a25'), (SELECT id FROM city WHERE name = 'Paris'));
SELECT pg_temp.assert_items('a City set');
UPDATE collection_city SET city_id = (SELECT id FROM city WHERE name = 'Milan')
 WHERE collection_id = pg_temp.cid('a25');
SELECT pg_temp.assert_items('a City changed');
UPDATE city SET name = 'Milano' WHERE name = 'Milan';
SELECT pg_temp.assert_items('a City renamed');
DELETE FROM collection_city WHERE collection_id = pg_temp.cid('a25');
SELECT pg_temp.assert_items('a City cleared');

-- A Collection given to another Designer.
UPDATE collection SET designer_id = pg_temp.did('Bravo') WHERE id = pg_temp.cid('a25');
SELECT pg_temp.assert_items('a Collection given to another Designer');
UPDATE collection SET designer_id = pg_temp.did('Alpha') WHERE id = pg_temp.cid('a25');

-- A Designer merged into another, renamed, Hidden and unhidden.
UPDATE designer SET merged_into_id = pg_temp.did('Alpha') WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_items('a Designer merged');
UPDATE designer SET name = 'Alpha House' WHERE id = pg_temp.did('Alpha');
SELECT pg_temp.assert_items('a Designer renamed');
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Alpha'), pg_temp.admin_id());
SELECT pg_temp.assert_items('a Designer Hidden');
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Alpha');
SELECT pg_temp.assert_items('a Designer unhidden');
UPDATE designer SET merged_into_id = NULL WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_items('a Designer unmerged');

-- A Cover whose Image has no feed_image row keeps its row with no item, and
-- the item comes back with the feed_image row.
CREATE TEMP TABLE lost_feed_image AS
SELECT * FROM feed_image WHERE image_id = pg_temp.iid('a0');
DELETE FROM feed_image WHERE image_id = pg_temp.iid('a0');
SELECT pg_temp.assert_items('a Cover with no feed_image row');
INSERT INTO feed_image SELECT * FROM lost_feed_image;
SELECT pg_temp.assert_items('the feed_image row restored');

-- The same for an Image Collection with no feed_image_collection row.
CREATE TEMP TABLE lost_ic AS
SELECT * FROM feed_image_collection WHERE image_collection_id = pg_temp.icid('a25_runway');
DELETE FROM feed_image_collection WHERE image_collection_id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_items('a Cover with no feed_image_collection row');
INSERT INTO feed_image_collection SELECT * FROM lost_ic;
SELECT pg_temp.assert_items('the feed_image_collection row restored');

-- A bulk update of both feed tables, which the Worker never makes but an
-- operator could.
UPDATE feed_image SET position = position;
UPDATE feed_image_collection SET kind = kind;
SELECT pg_temp.assert_items('a bulk update of the feed tables');

-- Collections with no Image Collection, so no Cover and no feed row: their City
-- is the Collection's own, and each kind of change still reaches the lists.
SELECT pg_temp.add_designer('Charlie');
SELECT pg_temp.add_collection('c24', 'Charlie', 2024);
SELECT pg_temp.assert_items('a Collection with no Cover');
INSERT INTO collection_city (collection_id, city_id)
VALUES (pg_temp.cid('c24'), (SELECT id FROM city WHERE name = 'Paris'));
UPDATE collection_city SET city_id = (SELECT id FROM city WHERE name = 'Milano')
 WHERE collection_id = pg_temp.cid('c24');
UPDATE city SET name = 'Milan' WHERE name = 'Milano';
SELECT pg_temp.assert_items('a City renamed');
UPDATE collection SET season_year = 2023, category = 'haute_couture'
 WHERE id = pg_temp.cid('c24');
SELECT pg_temp.assert_items('a Collection with no Cover re-seasoned');
UPDATE designer SET merged_into_id = pg_temp.did('Alpha') WHERE id = pg_temp.did('Charlie');
SELECT pg_temp.assert_items('a Designer with no Cover merged');
UPDATE designer SET merged_into_id = NULL WHERE id = pg_temp.did('Charlie');
SELECT pg_temp.assert_items('a Designer with no Cover unmerged');
UPDATE collection SET designer_id = pg_temp.did('Bravo') WHERE id = pg_temp.cid('c24');
SELECT pg_temp.assert_items('a Collection given away');
DELETE FROM collection_city WHERE collection_id = pg_temp.cid('c24');
SELECT pg_temp.assert_items('a City cleared');


-- Rows that exist, so the scenario proves something, and each kind of change
-- showed in the item.
SELECT pg_temp.assert_item('the end of the scenario', 'a1', true);
SELECT pg_temp.assert_item('the end of the scenario', 'o0', true);

-- A Hide of the Designer removes the rows of its Images; the unhide writes them
-- back with the same facts.
SELECT pg_temp.add_designer('Delta');
SELECT pg_temp.add_collection('d25', 'Delta', 2025);
SELECT pg_temp.add_ic('d25_runway', 'd25', 'runway');
SELECT pg_temp.add_image('x0', 'd25_runway', 0);
SELECT pg_temp.add_rendition('x0', 'thumbnail', 11);
SELECT pg_temp.add_rendition('x0', 'full', 111);
SELECT pg_temp.assert_item('an Image completed', 'x0', true);
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Delta'), pg_temp.admin_id());
SELECT pg_temp.assert_item('a Designer Hidden', 'x0', false);
SELECT pg_temp.assert_items('a Designer Hidden');
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Delta');
SELECT pg_temp.assert_item('a Designer unhidden', 'x0', true);
SELECT pg_temp.assert_items('a Designer unhidden');
SELECT pg_temp.assert_item('an Image with no Rendition', 'x0', true);
SELECT pg_temp.add_image('x1', 'd25_runway', 1);
SELECT pg_temp.assert_item('an Image with no Rendition', 'x1', false);
SELECT pg_temp.assert_items('an Image with no Rendition');

-- An Image deleted, with its Renditions.
DELETE FROM image WHERE id = pg_temp.iid('x1');
SELECT pg_temp.assert_items('an Image deleted');
DELETE FROM rendition WHERE image_id = pg_temp.iid('x0');
SELECT pg_temp.assert_item('a Rendition deleted', 'x0', false);
SELECT pg_temp.assert_items('Renditions deleted');
DELETE FROM image WHERE id = pg_temp.iid('x0');
SELECT pg_temp.assert_items('another Image deleted');
SELECT pg_temp.assert_item('an Image deleted', 'x0', false);

-- The migration's own fill: the table rebuilt from the rule equals what the
-- triggers kept.
CREATE TEMP TABLE kept_items AS SELECT * FROM image_batch_item;
DELETE FROM image_batch_item;
INSERT INTO image_batch_item
SELECT * FROM image_batch_item_rows(ARRAY(SELECT fi.image_id FROM feed_image fi));
DO $$
BEGIN
  IF EXISTS (
       (SELECT * FROM image_batch_item EXCEPT SELECT * FROM kept_items)
       UNION ALL
       (SELECT * FROM kept_items EXCEPT SELECT * FROM image_batch_item)
     ) THEN
    RAISE EXCEPTION 'a rebuilt image_batch_item differs from the one the triggers kept';
  END IF;
  IF (SELECT count(*) FROM image_batch_item) = 0 THEN
    RAISE EXCEPTION 'the scenario left the table empty, so it proved nothing';
  END IF;
END
$$;

-- The indexes: a primary key on image_id, a hash index on image_id that is valid,
-- and a B-tree on image_collection_id.
DO $$
DECLARE
  method text;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint
                  WHERE conname = 'image_batch_item_pkey' AND contype = 'p'
                    AND conrelid = 'image_batch_item'::regclass) THEN
    RAISE EXCEPTION 'image_batch_item_pkey is gone';
  END IF;
  SELECT am.amname INTO method
    FROM pg_class c JOIN pg_am am ON am.oid = c.relam
   WHERE c.relname = 'image_batch_item_image_id_hash_idx';
  IF method IS DISTINCT FROM 'hash' THEN
    RAISE EXCEPTION 'image_batch_item_image_id_hash_idx is a % index', method;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_index x JOIN pg_class c ON c.oid = x.indexrelid
              WHERE x.indrelid = 'image_batch_item'::regclass AND NOT x.indisvalid) THEN
    RAISE EXCEPTION 'image_batch_item has an invalid index';
  END IF;
  SELECT am.amname INTO method
    FROM pg_class c JOIN pg_am am ON am.oid = c.relam
   WHERE c.relname = 'image_batch_item_image_collection_idx';
  IF method IS DISTINCT FROM 'btree' THEN
    RAISE EXCEPTION 'image_batch_item_image_collection_idx is a % index', method;
  END IF;
END
$$;

ROLLBACK;

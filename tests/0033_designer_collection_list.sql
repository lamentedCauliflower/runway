-- Tests for migration 0033: each Designer's Collection list.
--
-- Each assertion raises an exception when designer_collection_list disagrees
-- with its rule, designer_collection_list_rows, or with a second statement of
-- the list written out here again as the Designer detail's walk (the Designer's
-- Merge tree, the Collections of every Designer in it, their survivors, the
-- visible ones), or when a Collection's row is not what the scenario says.
-- psql runs with ON_ERROR_STOP=on, so a raise fails the harness. The file runs
-- in one transaction and rolls it back.
--
-- The scenario writes every table whose change reaches a list, one kind of
-- write at a time, and compares the table with the rule after each: Images
-- completed one by one and in one statement, so a Cover appears; a Rendition
-- re-pointed and deleted; a stored object changed; an Image, an Image
-- Collection, a Collection and a Designer Hidden and unhidden; a Collection
-- merged into another of its Designer and of another Designer, and unmerged;
-- Season, City and Designer changed; a Designer merged and unmerged; and a
-- Cover whose Image has no feed_image row, which must leave a row with no item.

BEGIN;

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

-- The table is exactly what its rule says, and what the detail's walk says,
-- in both directions.
CREATE FUNCTION pg_temp.assert_lists(step text) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  extra bigint;
  missing bigint;
BEGIN
  SELECT count(*) INTO extra FROM (
    SELECT * FROM designer_collection_list
    EXCEPT
    SELECT * FROM designer_collection_list_rows(
      ARRAY(SELECT id FROM designer WHERE merged_into_id IS NULL))
  ) s;
  SELECT count(*) INTO missing FROM (
    SELECT * FROM designer_collection_list_rows(
      ARRAY(SELECT id FROM designer WHERE merged_into_id IS NULL))
    EXCEPT
    SELECT * FROM designer_collection_list
  ) s;
  IF extra <> 0 OR missing <> 0 THEN
    RAISE EXCEPTION 'designer_collection_list after %: % stale or wrong rows, % missing',
      $1, extra, missing;
  END IF;

  -- The walk, written out again: the pairs of a surviving Designer and a
  -- visible surviving Collection that the detail lists.
  WITH RECURSIVE
    tree (root, id) AS (
      SELECT d.id, d.id FROM designer d WHERE d.merged_into_id IS NULL
      UNION ALL
      SELECT t.root, d.id FROM tree t JOIN designer d ON d.merged_into_id = t.id
    ),
    owned (root, id) AS (
      SELECT t.root, c.id FROM tree t JOIN collection c ON c.designer_id = t.id
    ),
    up (root, id, merged_into_id) AS (
      SELECT o.root, c.id, c.merged_into_id FROM owned o JOIN collection c ON c.id = o.id
      UNION
      SELECT u.root, c.id, c.merged_into_id
        FROM up u JOIN collection c ON c.id = u.merged_into_id
    ),
    pairs AS (
      SELECT u.root, u.id
        FROM up u
       WHERE u.merged_into_id IS NULL
         AND EXISTS (SELECT 1 FROM visible_collection v WHERE v.collection_id = u.id)
    )
  SELECT (SELECT count(*) FROM (
            SELECT root, id FROM pairs
            EXCEPT SELECT designer_id, collection_id FROM designer_collection_list) a),
         (SELECT count(*) FROM (
            SELECT designer_id, collection_id FROM designer_collection_list
            EXCEPT SELECT root, id FROM pairs) b)
    INTO missing, extra;
  IF extra <> 0 OR missing <> 0 THEN
    RAISE EXCEPTION 'designer_collection_list after %: % rows the detail would not list, % it would',
      $1, extra, missing;
  END IF;

  -- Each row's Collection, Cover and item, from the tables it copies.
  SELECT count(*) INTO extra FROM (
    SELECT l.designer_id, l.collection_id, c.season_year, c.season_term, c.category,
           c.gender, cc.image_id, fi.position, fi.thumbnail_sha256, fi.full_sha256,
           fic.image_collection_id, fic.kind, fic.designer_name
      FROM designer_collection_list l
      JOIN collection c ON c.id = l.collection_id
      LEFT JOIN collection_cover cc ON cc.collection_id = c.id
      LEFT JOIN (feed_image fi
                 JOIN feed_image_collection fic
                   ON fic.image_collection_id = fi.image_collection_id)
        ON fi.image_id = cc.image_id
    EXCEPT
    SELECT l.designer_id, l.collection_id, l.season_year, l.season_term, l.category,
           l.gender, l.cover_id, l.position, l.thumbnail_sha256, l.full_sha256,
           l.image_collection_id, l.kind, l.item_designer_name
      FROM designer_collection_list l
  ) s;
  IF extra <> 0 THEN
    RAISE EXCEPTION 'designer_collection_list after %: % rows differ from the tables they copy',
      $1, extra;
  END IF;
END
$$;

-- The Cover Image of a Collection's rows, or none, and whether they carry an item.
CREATE FUNCTION pg_temp.assert_cover_item(step text, label text, expected_image text,
                                          expected_item boolean)
  RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  rows_found int;
  wrong int;
BEGIN
  SELECT count(*), count(*) FILTER (
           WHERE $3 IS NULL
              OR l.cover_id IS DISTINCT FROM pg_temp.iid($3)
              OR (l.image_collection_id IS NOT NULL) <> $4)
    INTO rows_found, wrong
    FROM designer_collection_list l
   WHERE l.collection_id = pg_temp.cid($2);
  IF $3 IS NULL AND rows_found <> 0 THEN
    RAISE EXCEPTION 'designer_collection_list of % after %: % rows, expected none', $2, $1, rows_found;
  END IF;
  IF $3 IS NOT NULL AND (rows_found = 0 OR wrong <> 0) THEN
    RAISE EXCEPTION 'designer_collection_list of % after %: % rows, % with the wrong Cover or item',
      $2, $1, rows_found, wrong;
  END IF;
END
$$;

-- The City name of a Collection's rows.
CREATE FUNCTION pg_temp.assert_city(step text, label text, expected text)
  RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM designer_collection_list l
              WHERE l.collection_id = pg_temp.cid($2)
                AND l.city_name::text IS DISTINCT FROM $3)
     OR NOT EXISTS (SELECT 1 FROM designer_collection_list l
                     WHERE l.collection_id = pg_temp.cid($2)) THEN
    RAISE EXCEPTION 'designer_collection_list City of % after %: expected %', $2, $1,
      coalesce($3, 'none');
  END IF;
END
$$;

-- The Designer's list holds the Collection, or not.
CREATE FUNCTION pg_temp.assert_listed(step text, designer text, label text, expected boolean)
  RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM designer_collection_list l
              WHERE l.designer_id = pg_temp.did($2) AND l.collection_id = pg_temp.cid($3))
     <> $4 THEN
    RAISE EXCEPTION 'the list of % after %: % is %', $2, $1, $3,
      CASE WHEN $4 THEN 'missing' ELSE 'present' END;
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
SELECT pg_temp.assert_lists('Collections without a Cover');

-- A Cover appears when its Image has both Renditions, with its item at once.
SELECT pg_temp.add_rendition('a0', 'thumbnail', 10);
SELECT pg_temp.assert_lists('a thumbnail alone');
SELECT pg_temp.add_rendition('a0', 'full', 100);
SELECT pg_temp.assert_cover_item('the first Cover', 'a25', 'a0', true);
SELECT pg_temp.assert_lists('the first Cover');

-- Several Covers in one statement.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
SELECT pg_temp.sha(l || ' ' || k), 50, 60, 70, 'image/jpeg'
  FROM unnest(ARRAY['a1', 'o0', 'b0']) AS l, unnest(ARRAY['thumbnail', 'full']) AS k;
INSERT INTO rendition (image_id, kind, sha256)
SELECT pg_temp.iid(l), k::rendition_kind, pg_temp.sha(l || ' ' || k)
  FROM unnest(ARRAY['a1', 'o0', 'b0']) AS l, unnest(ARRAY['thumbnail', 'full']) AS k;
SELECT pg_temp.assert_cover_item('a bulk insert', 'a24', 'o0', true);
SELECT pg_temp.assert_cover_item('a bulk insert', 'b25', 'b0', true);
SELECT pg_temp.assert_lists('a bulk Rendition insert');

-- A Rendition re-pointed at other bytes; a stored object changed.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
VALUES (pg_temp.sha('new full'), 7, 8, 9, 'image/webp');
UPDATE rendition SET sha256 = pg_temp.sha('new full')
 WHERE image_id = pg_temp.iid('a0') AND kind = 'full';
SELECT pg_temp.assert_lists('a Cover Rendition re-pointed');
UPDATE stored_object SET width = width + 1, content_type = 'image/png'
 WHERE sha256 = pg_temp.sha('a0 thumbnail');
SELECT pg_temp.assert_lists('a Cover stored object changed');

-- A Rendition of the Cover deleted: the Cover passes to the next Image, and
-- returns when the Rendition is written back.
DELETE FROM rendition WHERE image_id = pg_temp.iid('a0') AND kind = 'thumbnail';
SELECT pg_temp.assert_cover_item('a Cover Rendition deleted', 'a25', 'a1', true);
SELECT pg_temp.assert_lists('a Cover Rendition deleted');
INSERT INTO rendition (image_id, kind, sha256)
VALUES (pg_temp.iid('a0'), 'thumbnail', pg_temp.sha('a0 thumbnail'));
SELECT pg_temp.assert_cover_item('a Rendition written back', 'a25', 'a0', true);
SELECT pg_temp.assert_lists('a Rendition written back');

-- A Hidden Cover Image gives way; unhiding returns it.
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('a0'), pg_temp.admin_id());
SELECT pg_temp.assert_cover_item('a Cover Image Hidden', 'a25', 'a1', true);
SELECT pg_temp.assert_lists('a Cover Image Hidden');
DELETE FROM image_hidden WHERE image_id = pg_temp.iid('a0');
SELECT pg_temp.assert_cover_item('a Cover Image unhidden', 'a25', 'a0', true);
SELECT pg_temp.assert_lists('a Cover Image unhidden');

-- An Image repositioned moves the Cover; moved to another Image Collection it
-- carries that Image Collection's kind.
UPDATE image SET position = 5 WHERE id = pg_temp.iid('a0');
SELECT pg_temp.assert_lists('a Cover Image repositioned');
UPDATE image SET position = 0 WHERE id = pg_temp.iid('a0');
SELECT pg_temp.assert_lists('a Cover Image back');

-- A Hidden Image Collection: the Cover passes on, and the row follows.
INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
VALUES (pg_temp.icid('a25_runway'), pg_temp.admin_id());
SELECT pg_temp.assert_lists('an Image Collection Hidden');
DELETE FROM image_collection_hidden WHERE image_collection_id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_cover_item('an Image Collection unhidden', 'a25', 'a0', true);
SELECT pg_temp.assert_lists('an Image Collection unhidden');

-- An Image Collection retyped, and given to another Collection.
UPDATE image_collection SET kind = 'lookbook' WHERE id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_lists('an Image Collection retyped');
UPDATE image_collection SET kind = 'runway' WHERE id = pg_temp.icid('a25_runway');
UPDATE image_collection SET collection_id = pg_temp.cid('b25')
 WHERE id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_lists('an Image Collection moved');
UPDATE image_collection SET collection_id = pg_temp.cid('a25')
 WHERE id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_lists('an Image Collection moved back');

-- A Hidden Collection has no Cover and no row; unhidden, it has both.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('a24'), pg_temp.admin_id());
SELECT pg_temp.assert_cover_item('a Collection Hidden', 'a24', NULL, false);
SELECT pg_temp.assert_lists('a Collection Hidden');
DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('a24');
SELECT pg_temp.assert_cover_item('a Collection unhidden', 'a24', 'o0', true);
SELECT pg_temp.assert_lists('a Collection unhidden');

-- A Merge: the merged Collection has no row, and the survivor's item carries
-- the survivor's Season; an Unmerge gives the row back.
UPDATE collection SET merged_into_id = pg_temp.cid('a25') WHERE id = pg_temp.cid('a24');
SELECT pg_temp.assert_cover_item('a merged Collection', 'a24', NULL, false);
SELECT pg_temp.assert_lists('a Collection merged');
UPDATE collection SET merged_into_id = NULL WHERE id = pg_temp.cid('a24');
SELECT pg_temp.assert_cover_item('an unmerged Collection', 'a24', 'o0', true);
SELECT pg_temp.assert_lists('a Collection unmerged');
UPDATE collection SET merged_into_id = pg_temp.cid('a25') WHERE id = pg_temp.cid('a24');
SELECT pg_temp.assert_lists('a Collection merged again');

-- A Collection of another Designer merged into one: the survivor is listed
-- under both Designers, the merged Collection under neither; an Unmerge
-- restores both.
SELECT pg_temp.assert_listed('before the cross-Designer Merge', 'Bravo', 'a25', false);
UPDATE collection SET merged_into_id = pg_temp.cid('a25') WHERE id = pg_temp.cid('b25');
SELECT pg_temp.assert_listed('a Collection merged into another Designer''s', 'Bravo', 'a25', true);
SELECT pg_temp.assert_listed('a Collection merged into another Designer''s', 'Alpha', 'a25', true);
SELECT pg_temp.assert_listed('a Collection merged into another Designer''s', 'Bravo', 'b25', false);
SELECT pg_temp.assert_lists('a Collection merged into another Designer''s');
UPDATE collection SET merged_into_id = NULL WHERE id = pg_temp.cid('b25');
SELECT pg_temp.assert_listed('a cross-Designer Merge undone', 'Bravo', 'a25', false);
SELECT pg_temp.assert_listed('a cross-Designer Merge undone', 'Bravo', 'b25', true);
SELECT pg_temp.assert_lists('a cross-Designer Merge undone');

-- Season, category and gender, City set, changed and cleared, a City renamed.
UPDATE collection SET season_year = 2026, season_term = 'fall_winter',
                      category = 'haute_couture', gender = 'men'
 WHERE id = pg_temp.cid('a25');
SELECT pg_temp.assert_lists('a Season, category and gender changed');
INSERT INTO collection_city (collection_id, city_id)
VALUES (pg_temp.cid('a25'), (SELECT id FROM city WHERE name = 'Paris'));
SELECT pg_temp.assert_lists('a City set');
UPDATE collection_city SET city_id = (SELECT id FROM city WHERE name = 'Milan')
 WHERE collection_id = pg_temp.cid('a25');
SELECT pg_temp.assert_lists('a City changed');
UPDATE city SET name = 'Milano' WHERE name = 'Milan';
SELECT pg_temp.assert_lists('a City renamed');
DELETE FROM collection_city WHERE collection_id = pg_temp.cid('a25');
SELECT pg_temp.assert_lists('a City cleared');

-- A Collection given to another Designer.
UPDATE collection SET designer_id = pg_temp.did('Bravo') WHERE id = pg_temp.cid('a25');
SELECT pg_temp.assert_lists('a Collection given to another Designer');
UPDATE collection SET designer_id = pg_temp.did('Alpha') WHERE id = pg_temp.cid('a25');

-- A Designer merged into another, renamed, Hidden and unhidden.
UPDATE designer SET merged_into_id = pg_temp.did('Alpha') WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_listed('a Designer merged', 'Alpha', 'b25', true);
SELECT pg_temp.assert_listed('a Designer merged', 'Bravo', 'b25', false);
SELECT pg_temp.assert_lists('a Designer merged');
UPDATE designer SET name = 'Alpha House' WHERE id = pg_temp.did('Alpha');
SELECT pg_temp.assert_lists('a Designer renamed');
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Alpha'), pg_temp.admin_id());
SELECT pg_temp.assert_cover_item('a Designer Hidden', 'a25', NULL, false);
SELECT pg_temp.assert_cover_item('a Designer merged into a Hidden one', 'b25', NULL, false);
SELECT pg_temp.assert_lists('a Designer Hidden');
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Alpha');
SELECT pg_temp.assert_cover_item('a Designer unhidden', 'a25', 'a0', true);
SELECT pg_temp.assert_lists('a Designer unhidden');
UPDATE designer SET merged_into_id = NULL WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_lists('a Designer unmerged');

-- A Cover whose Image has no feed_image row keeps its row with no item, and
-- the item comes back with the feed_image row.
CREATE TEMP TABLE lost_feed_image AS
SELECT * FROM feed_image WHERE image_id = pg_temp.iid('a0');
DELETE FROM feed_image WHERE image_id = pg_temp.iid('a0');
SELECT pg_temp.assert_cover_item('a Cover with no feed_image row', 'a25', 'a0', false);
SELECT pg_temp.assert_lists('a Cover with no feed_image row');
INSERT INTO feed_image SELECT * FROM lost_feed_image;
SELECT pg_temp.assert_cover_item('the feed_image row restored', 'a25', 'a0', true);
SELECT pg_temp.assert_lists('the feed_image row restored');

-- The same for an Image Collection with no feed_image_collection row.
CREATE TEMP TABLE lost_ic AS
SELECT * FROM feed_image_collection WHERE image_collection_id = pg_temp.icid('a25_runway');
DELETE FROM feed_image_collection WHERE image_collection_id = pg_temp.icid('a25_runway');
SELECT pg_temp.assert_cover_item('a Cover with no feed_image_collection row', 'a25', 'a0', false);
SELECT pg_temp.assert_lists('a Cover with no feed_image_collection row');
INSERT INTO feed_image_collection SELECT * FROM lost_ic;
SELECT pg_temp.assert_cover_item('the feed_image_collection row restored', 'a25', 'a0', true);
SELECT pg_temp.assert_lists('the feed_image_collection row restored');

-- A bulk update of both feed tables, which the Worker never makes but an
-- operator could.
UPDATE feed_image SET position = position;
UPDATE feed_image_collection SET kind = kind;
SELECT pg_temp.assert_lists('a bulk update of the feed tables');

-- Collections with no Image Collection, so no Cover and no feed row: their City
-- is the Collection's own, and each kind of change still reaches the lists.
SELECT pg_temp.add_designer('Charlie');
SELECT pg_temp.add_collection('c24', 'Charlie', 2024);
SELECT pg_temp.assert_lists('a Collection with no Cover');
SELECT pg_temp.assert_listed('a Collection with no Cover', 'Charlie', 'c24', true);
INSERT INTO collection_city (collection_id, city_id)
VALUES (pg_temp.cid('c24'), (SELECT id FROM city WHERE name = 'Paris'));
SELECT pg_temp.assert_city('a City set on a Collection with no Cover', 'c24', 'Paris');
UPDATE collection_city SET city_id = (SELECT id FROM city WHERE name = 'Milano')
 WHERE collection_id = pg_temp.cid('c24');
SELECT pg_temp.assert_city('a City changed', 'c24', 'Milano');
UPDATE city SET name = 'Milan' WHERE name = 'Milano';
SELECT pg_temp.assert_city('a City renamed', 'c24', 'Milan');
SELECT pg_temp.assert_lists('a City renamed');
UPDATE collection SET season_year = 2023, category = 'haute_couture'
 WHERE id = pg_temp.cid('c24');
SELECT pg_temp.assert_lists('a Collection with no Cover re-seasoned');
UPDATE designer SET merged_into_id = pg_temp.did('Alpha') WHERE id = pg_temp.did('Charlie');
SELECT pg_temp.assert_listed('a Designer with no Cover merged', 'Alpha', 'c24', true);
SELECT pg_temp.assert_listed('a Designer with no Cover merged', 'Charlie', 'c24', false);
SELECT pg_temp.assert_lists('a Designer with no Cover merged');
UPDATE designer SET merged_into_id = NULL WHERE id = pg_temp.did('Charlie');
SELECT pg_temp.assert_listed('a Designer with no Cover unmerged', 'Charlie', 'c24', true);
SELECT pg_temp.assert_listed('a Designer with no Cover unmerged', 'Alpha', 'c24', false);
SELECT pg_temp.assert_lists('a Designer with no Cover unmerged');
UPDATE collection SET designer_id = pg_temp.did('Bravo') WHERE id = pg_temp.cid('c24');
SELECT pg_temp.assert_listed('a Collection given away', 'Bravo', 'c24', true);
SELECT pg_temp.assert_listed('a Collection given away', 'Charlie', 'c24', false);
SELECT pg_temp.assert_lists('a Collection given away');
DELETE FROM collection_city WHERE collection_id = pg_temp.cid('c24');
SELECT pg_temp.assert_city('a City cleared', 'c24', NULL);
SELECT pg_temp.assert_lists('a City cleared');

-- A refresh of a Cover that changes nothing writes nothing: no row version is
-- replaced, so no trigger has anything to do.
CREATE TEMP TABLE cover_versions AS
SELECT collection_id, image_id, xmin::text AS version FROM collection_cover;
SELECT refresh_collection_cover(pg_temp.cid('a25'));
SELECT refresh_collection_cover(pg_temp.cid('b25'));
SELECT refresh_collection_cover(pg_temp.cid('a24'));
DO $$
BEGIN
  IF EXISTS (
       (SELECT collection_id, image_id, xmin::text FROM collection_cover
        EXCEPT SELECT * FROM cover_versions)
       UNION ALL
       (SELECT * FROM cover_versions
        EXCEPT SELECT collection_id, image_id, xmin::text FROM collection_cover)
     ) THEN
    RAISE EXCEPTION 'a refresh of an unchanged Cover rewrote collection_cover rows';
  END IF;
END
$$;
SELECT pg_temp.assert_lists('an unchanged Cover refreshed');

-- The migration's own fill: the table rebuilt from the rule equals what the
-- triggers kept.
CREATE TEMP TABLE kept_lists AS SELECT * FROM designer_collection_list;
DELETE FROM designer_collection_list;
INSERT INTO designer_collection_list
SELECT * FROM designer_collection_list_rows(
  ARRAY(SELECT d.id FROM designer d WHERE d.merged_into_id IS NULL));
DO $$
BEGIN
  IF EXISTS (
       (SELECT * FROM designer_collection_list EXCEPT SELECT * FROM kept_lists)
       UNION ALL
       (SELECT * FROM kept_lists EXCEPT SELECT * FROM designer_collection_list)
     ) THEN
    RAISE EXCEPTION 'a rebuilt designer_collection_list differs from the one the triggers kept';
  END IF;
  IF (SELECT count(*) FROM designer_collection_list) = 0 THEN
    RAISE EXCEPTION 'the scenario left the table empty, so it proved nothing';
  END IF;
END
$$;

ROLLBACK;

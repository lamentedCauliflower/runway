-- Tests for migration 0029: a Designer's Cover, read from its newest Collection
-- that has one.
--
-- Each assertion raises an exception when designer_cover does not return the
-- Image the migration's header claims, or an old one when it should be NULL.
-- psql runs with ON_ERROR_STOP=on, so a raise fails the harness. The file runs
-- in one transaction and rolls it back, so it leaves nothing behind for later
-- files.
--
-- The catalogue below has one fixture for each rule the header states: the
-- newest Collection with a Cover beating an older one, a newer Collection with
-- no Cover and one whose only Image is Hidden, the year / term / id order
-- (including a year_only Season and two Collections in one Season), a Hidden
-- newest Collection, a Hidden Designer, a Designer merged two deep whose newest
-- Collection counts, a Collection of the Designer merged into another
-- Designer's Collection counted through its survivor, a merged Designer's id
-- answering its survivor's Cover, a Designer with no Collection and an unknown
-- id. The last assertions PREPARE the function's body and EXPLAIN it, as
-- tests/0021_collection_browse_indexes.sql does, so the walk is shown to use
-- collection_designer_id_idx and designer_merged_into_id_idx, never a
-- sequential scan, and never collection_newest_idx.

BEGIN;

-- A deterministic argon2id PHC string and sha256 digest from a seed, as in
-- tests/0028_collection_cover.sql.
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

-- A Designer, with the Source Link every Designer needs, optionally merged
-- into another.
CREATE TEMP TABLE designers (name text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.did(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM designers WHERE name = $1 $$;

CREATE FUNCTION pg_temp.add_designer(
  name text,
  merged_into text DEFAULT NULL
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO designer (name, merged_into_id)
  VALUES ($1, CASE WHEN $2 IS NULL THEN NULL ELSE pg_temp.did($2) END)
  RETURNING id INTO new_id;
  INSERT INTO designer_source_link (designer_id, source_id, name)
  SELECT new_id, s.id, $1 FROM source s WHERE s.name = 'firstview';
  INSERT INTO designers (name, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

SELECT pg_temp.add_designer('Alpha');
SELECT pg_temp.add_designer('Bravo');
SELECT pg_temp.add_designer('Charlie');
SELECT pg_temp.add_designer('Delta');
SELECT pg_temp.add_designer('Echo');
SELECT pg_temp.add_designer('Foxtrot');
SELECT pg_temp.add_designer('Golf');
SELECT pg_temp.add_designer('Hotel', 'Golf');
SELECT pg_temp.add_designer('India', 'Hotel');
SELECT pg_temp.add_designer('Juliet');
SELECT pg_temp.add_designer('Kilo');
SELECT pg_temp.add_designer('Lima');

-- A Collection, with a Source Link to its Source. The Season, Category and
-- Gender keep each unmerged Collection's identity distinct; a merged one may
-- repeat its survivor's.
CREATE TEMP TABLE collections (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.cid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_collection(
  label text,
  designer text,
  season_year int,
  season_term text,
  category text DEFAULT 'ready_to_wear',
  gender text DEFAULT 'women',
  merged_into text DEFAULT NULL
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO collection
    (designer_id, season_year, season_term, category, gender, merged_into_id)
  VALUES (pg_temp.did($2), $3::season_year, $4::season_term, $5::category,
          $6::gender,
          CASE WHEN $7 IS NULL THEN NULL ELSE pg_temp.cid($7) END)
  RETURNING id INTO new_id;
  INSERT INTO collection_source_link (collection_id, source_id)
  SELECT new_id, s.id FROM source s WHERE s.name = 'firstview';
  INSERT INTO collections (label, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

-- An Image Collection of a Collection.
CREATE TEMP TABLE image_collections (
  label text PRIMARY KEY,
  id bigint NOT NULL,
  source_id smallint NOT NULL,
  ref text NOT NULL
);
CREATE FUNCTION pg_temp.icid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_ic(
  label text,
  collection_label text
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
  new_source smallint;
  new_ref text;
BEGIN
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, $1, 'https://example.test/collection_images/' || $1,
         pg_temp.cid($2), 'runway'
    FROM source s
   WHERE s.name = 'firstview'
  RETURNING id, source_id, ref INTO new_id, new_source, new_ref;
  INSERT INTO image_collections (label, id, source_id, ref)
  VALUES ($1, new_id, new_source, new_ref);
  RETURN new_id;
END
$$;

-- An Image of an Image Collection, with both Renditions unless told otherwise.
CREATE TEMP TABLE images (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.iid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM images WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_image(
  image_label text,
  image_collection_label text,
  image_position int DEFAULT 0
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
  ic_source smallint;
  ic_ref text;
BEGIN
  SELECT source_id, ref INTO ic_source, ic_ref
    FROM image_collections WHERE label = $2;

  INSERT INTO image
    (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
  VALUES (ic_source, $1, 'https://example.test/image/' || $1 || '.jpg',
          ic_ref, $3, true, '2026-01-02 03:04:05+00')
  RETURNING id INTO new_id;

  INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
  VALUES (pg_temp.sha($1 || ' full'), 1000, 1200, 1800, 'image/jpeg');
  INSERT INTO rendition (image_id, kind, sha256)
  VALUES (new_id, 'full', pg_temp.sha($1 || ' full'));

  INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
  VALUES (pg_temp.sha($1 || ' thumbnail'), 200, 300, 450, 'image/jpeg');
  INSERT INTO rendition (image_id, kind, sha256)
  VALUES (new_id, 'thumbnail', pg_temp.sha($1 || ' thumbnail'));

  INSERT INTO images (label, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

-- A: the newest Collection with a Cover wins over an older one that has one.
SELECT pg_temp.add_collection('a_old', 'Alpha', 2018, 'spring_summer');
SELECT pg_temp.add_ic('a_old_ic', 'a_old');
SELECT pg_temp.add_image('a_old_0', 'a_old_ic');

SELECT pg_temp.add_collection('a_new', 'Alpha', 2020, 'spring_summer');
SELECT pg_temp.add_ic('a_new_ic', 'a_new');
SELECT pg_temp.add_image('a_new_0', 'a_new_ic');

-- B: newer Collections are skipped. One has no Image Collection at all, the
-- other's only Image is Hidden, so neither has a Cover.
SELECT pg_temp.add_collection('b_old', 'Bravo', 2017, 'fall_winter');
SELECT pg_temp.add_ic('b_old_ic', 'b_old');
SELECT pg_temp.add_image('b_old_0', 'b_old_ic');

SELECT pg_temp.add_collection('b_empty', 'Bravo', 2023, 'fall_winter');

SELECT pg_temp.add_collection('b_hidden', 'Bravo', 2024, 'spring_summer');
SELECT pg_temp.add_ic('b_hidden_ic', 'b_hidden');
SELECT pg_temp.add_image('b_hidden_0', 'b_hidden_ic');

-- C: within one year, the term decides. A year_only Season sorts before
-- Cruise, so Charlie's Cover is the Cruise Collection's.
SELECT pg_temp.add_collection('c_year_only', 'Charlie', 2024, 'year_only');
SELECT pg_temp.add_ic('c_year_only_ic', 'c_year_only');
SELECT pg_temp.add_image('c_year_only_0', 'c_year_only_ic');

SELECT pg_temp.add_collection('c_cruise', 'Charlie', 2024, 'cruise');
SELECT pg_temp.add_ic('c_cruise_ic', 'c_cruise');
SELECT pg_temp.add_image('c_cruise_0', 'c_cruise_ic');

-- D: two Collections in one Season. The higher id is the newer one, so
-- Delta's Cover is its Image, not the lower id's.
SELECT pg_temp.add_collection('d_first', 'Delta', 2024, 'prefall',
  'ready_to_wear', 'women');
SELECT pg_temp.add_ic('d_first_ic', 'd_first');
SELECT pg_temp.add_image('d_first_0', 'd_first_ic');

SELECT pg_temp.add_collection('d_second', 'Delta', 2024, 'prefall',
  'swim', 'women');
SELECT pg_temp.add_ic('d_second_ic', 'd_second');
SELECT pg_temp.add_image('d_second_0', 'd_second_ic');

-- E: a Hidden newest Collection is skipped for the older visible one.
SELECT pg_temp.add_collection('e_visible', 'Echo', 2019, 'spring_summer');
SELECT pg_temp.add_ic('e_visible_ic', 'e_visible');
SELECT pg_temp.add_image('e_visible_0', 'e_visible_ic');

SELECT pg_temp.add_collection('e_hidden', 'Echo', 2024, 'spring_summer');
SELECT pg_temp.add_ic('e_hidden_ic', 'e_hidden');
SELECT pg_temp.add_image('e_hidden_0', 'e_hidden_ic');

-- F: a Hidden Designer has no Cover, even though its Collection has an Image.
SELECT pg_temp.add_collection('f_collection', 'Foxtrot', 2024, 'fall_winter');
SELECT pg_temp.add_ic('f_collection_ic', 'f_collection');
SELECT pg_temp.add_image('f_collection_0', 'f_collection_ic');

-- G: a Merge chain two Designers deep. India's Collection is the newest of the
-- three, so it is the Cover of Golf, of Hotel and of India itself.
SELECT pg_temp.add_collection('g_old', 'Golf', 2015, 'spring_summer');
SELECT pg_temp.add_ic('g_old_ic', 'g_old');
SELECT pg_temp.add_image('g_old_0', 'g_old_ic');

SELECT pg_temp.add_collection('h_collection', 'Hotel', 2020, 'spring_summer');
SELECT pg_temp.add_ic('h_collection_ic', 'h_collection');
SELECT pg_temp.add_image('h_collection_0', 'h_collection_ic');

SELECT pg_temp.add_collection('i_collection', 'India', 2025, 'spring_summer');
SELECT pg_temp.add_ic('i_collection_ic', 'i_collection');
SELECT pg_temp.add_image('i_collection_0', 'i_collection_ic');

-- J: a Collection of Juliet merged into Kilo's Collection is counted through
-- its survivor, which is the row GET /v1/designers/{Juliet} lists.
SELECT pg_temp.add_collection('k_survivor', 'Kilo', 2024, 'fall_winter');
SELECT pg_temp.add_ic('k_survivor_ic', 'k_survivor');
SELECT pg_temp.add_image('k_survivor_0', 'k_survivor_ic');

SELECT pg_temp.add_collection('j_merged', 'Juliet', 2023, 'fall_winter',
  'ready_to_wear', 'women', 'k_survivor');
SELECT pg_temp.add_ic('j_merged_ic', 'j_merged');
SELECT pg_temp.add_image('j_merged_0', 'j_merged_ic');

-- The Hides, after every Merge: a merged record is never Hidden (0012).
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('b_hidden_0'), pg_temp.admin_id());
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('e_hidden'), pg_temp.admin_id());
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Foxtrot'), pg_temp.admin_id());

-- The planner needs statistics for the plan check below, and a fresh database
-- has none.
ANALYZE designer;
ANALYZE collection;
ANALYZE collection_cover;

-- Assert the Cover of a Designer, named by label, or of a raw id for the
-- unknown case. The expected Image is NULL for "no Cover".
CREATE FUNCTION pg_temp.assert_cover(
  what text,
  designer_id bigint,
  expected_image_label text
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  got bigint;
  expected bigint;
BEGIN
  got := designer_cover(designer_id);
  IF expected_image_label IS NOT NULL THEN
    expected := pg_temp.iid(expected_image_label);
  END IF;
  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION 'the Cover of % is %, expected % (%)',
      what, got, expected, coalesce(expected_image_label, 'no Cover');
  END IF;
END
$$;

-- The named fixtures, each with the Cover the header claims.
DO $$
BEGIN
  PERFORM pg_temp.assert_cover('Alpha, the newest Collection that has a Cover',
    pg_temp.did('Alpha'), 'a_new_0');
  PERFORM pg_temp.assert_cover('Bravo, skipping a Collection with no Cover '
    'and one whose only Image is Hidden', pg_temp.did('Bravo'), 'b_old_0');
  PERFORM pg_temp.assert_cover('Charlie, Cruise after a year_only Season',
    pg_temp.did('Charlie'), 'c_cruise_0');
  PERFORM pg_temp.assert_cover('Delta, the higher id in one Season',
    pg_temp.did('Delta'), 'd_second_0');
  PERFORM pg_temp.assert_cover('Echo, a Hidden newest Collection',
    pg_temp.did('Echo'), 'e_visible_0');
  PERFORM pg_temp.assert_cover('Foxtrot, a Hidden Designer',
    pg_temp.did('Foxtrot'), NULL);
  PERFORM pg_temp.assert_cover('Golf, a Designer merged two deep',
    pg_temp.did('Golf'), 'i_collection_0');
  PERFORM pg_temp.assert_cover('Hotel, a merged id answers its survivor''s Cover',
    pg_temp.did('Hotel'), 'i_collection_0');
  PERFORM pg_temp.assert_cover('India, a merged id two deep',
    pg_temp.did('India'), 'i_collection_0');
  PERFORM pg_temp.assert_cover('Juliet, its Collection counted through '
    'another Designer''s survivor', pg_temp.did('Juliet'), 'k_survivor_0');
  PERFORM pg_temp.assert_cover('Kilo, the survivor of that Merge',
    pg_temp.did('Kilo'), 'k_survivor_0');
  PERFORM pg_temp.assert_cover('Lima, a Designer with no Collection',
    pg_temp.did('Lima'), NULL);
  PERFORM pg_temp.assert_cover('an unknown id', 999999999, NULL);
END
$$;

-- Hiding a Designer takes its Cover away at once, and unhiding it gives the
-- Cover back.
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Foxtrot');
SELECT pg_temp.assert_cover('Foxtrot, after it is unhidden',
  pg_temp.did('Foxtrot'), 'f_collection_0');
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Foxtrot'), pg_temp.admin_id());
SELECT pg_temp.assert_cover('Foxtrot, after it is Hidden again',
  pg_temp.did('Foxtrot'), NULL);

-- A Designer merged into a Hidden one has no Cover either, at any depth of the
-- Merge chain, and gets it back when the survivor is unhidden.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Golf'), pg_temp.admin_id());
SELECT pg_temp.assert_cover('Hotel, merged into a Hidden Designer',
  pg_temp.did('Hotel'), NULL);
SELECT pg_temp.assert_cover('India, merged two deep into a Hidden Designer',
  pg_temp.did('India'), NULL);
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Golf');
SELECT pg_temp.assert_cover('India, after its survivor is unhidden',
  pg_temp.did('India'), 'i_collection_0');

-- The body of designer_cover, prepared once, so EXPLAIN EXECUTE shows the walk
-- the function really makes. It is the function body with $1 in place of the
-- argument.
PREPARE designer_cover_body(bigint) AS
  WITH RECURSIVE chain (id, merged_into_id) AS (
    SELECT d.id, d.merged_into_id
      FROM designer d
     WHERE d.id = $1
    UNION
    SELECT d.id, d.merged_into_id
      FROM designer d
      JOIN chain ON d.id = chain.merged_into_id
  ),
  designers (id) AS (
    SELECT ch.id
      FROM chain ch
     WHERE ch.merged_into_id IS NULL
       AND designer_visible($1)
    UNION ALL
    SELECT d.id
      FROM designer d
      JOIN designers s ON d.merged_into_id = s.id
  ),
  collections (id, merged_into_id, season_year, season_term) AS (
    SELECT c.id, c.merged_into_id, c.season_year, c.season_term
      FROM designers x
      CROSS JOIN LATERAL (
        SELECT c.id, c.merged_into_id, c.season_year, c.season_term
          FROM collection c
         WHERE c.designer_id = x.id
         OFFSET 0
      ) c
    UNION
    SELECT c.id, c.merged_into_id, c.season_year, c.season_term
      FROM collections ch
      CROSS JOIN LATERAL (
        SELECT c.id, c.merged_into_id, c.season_year, c.season_term
          FROM collection c
         WHERE c.id = ch.merged_into_id
         OFFSET 0
      ) c
  ),
  designer_collections AS MATERIALIZED (
    SELECT c.id
      FROM collections c
     WHERE c.merged_into_id IS NULL
     ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC
  )
  SELECT cover.image_id
    FROM designer_collections dc
    CROSS JOIN LATERAL (
      SELECT collection_cover(dc.id) AS image_id
      OFFSET 0
    ) cover
   WHERE cover.image_id IS NOT NULL
   LIMIT 1;

CREATE FUNCTION pg_temp.plan_of(statement text, arguments text) RETURNS text
  LANGUAGE plpgsql
AS $$
DECLARE
  plan json;
BEGIN
  SET LOCAL enable_seqscan = off;
  SET LOCAL enable_bitmapscan = off;
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE ' || statement || '(' || arguments || ')'
    INTO plan;
  RETURN plan::text;
END
$$;

DO $$
DECLARE
  plan text;
BEGIN
  plan := pg_temp.plan_of('designer_cover_body', pg_temp.did('Golf')::text);
  IF plan LIKE '%"Node Type": "Seq Scan"%' THEN
    RAISE EXCEPTION 'the walk is served by a sequential scan: %', plan;
  END IF;
  IF plan NOT LIKE '%collection_designer_id_idx%' THEN
    RAISE EXCEPTION 'the walk does not read the Designer''s Collections '
                    'through collection_designer_id_idx: %', plan;
  END IF;
  IF plan NOT LIKE '%designer_merged_into_id_idx%' THEN
    RAISE EXCEPTION 'the Merge walk does not read designer through '
                    'designer_merged_into_id_idx: %', plan;
  END IF;
  IF plan NOT LIKE '%collection_pkey%' THEN
    RAISE EXCEPTION 'the Merge walk does not read collection through '
                    'collection_pkey: %', plan;
  END IF;
  IF plan LIKE '%collection_newest_idx%' THEN
    RAISE EXCEPTION 'the walk scans collection_newest_idx instead of '
                    'ordering the Designer''s own Collections: %', plan;
  END IF;
END
$$;

DEALLOCATE ALL;
SET LOCAL enable_seqscan = on;
SET LOCAL enable_bitmapscan = on;

ROLLBACK;

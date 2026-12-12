-- Tests for migration 0030: the season_visible view.
--
-- Each assertion raises an exception when the view does not list exactly the
-- Seasons that have a visible Collection, in newest-first order, or when it is
-- not read from collection_newest_idx. psql runs with ON_ERROR_STOP=on, so a
-- raise fails the harness. The file runs in one transaction and rolls it back,
-- so it leaves nothing behind for later files.
--
-- The catalogue here is one Source and one Admin, three Designers and their
-- Collections over ten Seasons: a Designer with one Collection in each of
-- 2026's Spring / Summer and 2025's five Seasons, a second Designer's visible
-- Collection in 2025's Fall / Winter, two Hidden Collections in 2024's Fall /
-- Winter, a Collection under a Hidden Designer, one merged into a Collection of
-- another Season, and one Collection whose Hide and Unhide the last assertions
-- make, all inside this transaction.

BEGIN;

-- A deterministic argon2id PHC string from a seed, as tests/0012_hidden.sql
-- makes it.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

INSERT INTO source (name) VALUES ('firstview');
INSERT INTO admin (login, password_hash) VALUES ('ada', pg_temp.phc('ada'));

-- The Designers, each with the Source Link 0002 requires.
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
  SELECT new_id, s.id, $1 FROM source s WHERE s.name = 'firstview';
  INSERT INTO designers (name, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

SELECT pg_temp.add_designer('Chanel');
SELECT pg_temp.add_designer('Dior');
SELECT pg_temp.add_designer('Maison');

-- The Collections, each with the Source Link 0003 requires. A merged
-- Collection names its survivor here, which the Merge rules of 0002, 0003 and
-- 0012 accept because both are visible.
CREATE TEMP TABLE collections (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.cid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_collection(
  label text,
  designer text,
  season_year int,
  season_term text,
  category text,
  gender text,
  merged_into text DEFAULT NULL
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO collection (designer_id, season_year, season_term, category, gender,
                          merged_into_id)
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

-- Chanel's Collections: one Season each for 2026's Spring / Summer and every
-- one of 2025's five Seasons, so that the newest-first order and year_only's
-- place inside its year are both visible.
SELECT pg_temp.add_collection('chanel_2026ss', 'Chanel', 2026, 'spring_summer',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('chanel_2025fw', 'Chanel', 2025, 'fall_winter',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('chanel_2025pf', 'Chanel', 2025, 'prefall',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('chanel_2025ss', 'Chanel', 2025, 'spring_summer',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('chanel_2025cruise', 'Chanel', 2025, 'cruise',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('chanel_2025yo', 'Chanel', 2025, 'year_only',
  'ready_to_wear', 'women');

-- Dior's visible Collection in 2025's Fall / Winter, beside Chanel's: the view
-- must list the Season once, not once per visible Collection. The identity key
-- allows it, because the Designer differs.
SELECT pg_temp.add_collection('dior_2025fw', 'Dior', 2025, 'fall_winter',
  'swim', 'men');

-- Dior has the only Collections of 2024's Fall / Winter, and both are Hidden,
-- so that Season must have no row.
SELECT pg_temp.add_collection('dior_2024fw', 'Dior', 2024, 'fall_winter',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('dior_2024fw_swim', 'Dior', 2024, 'fall_winter',
  'swim', 'men');
INSERT INTO collection_hidden (collection_id, hidden_by)
SELECT pg_temp.cid('dior_2024fw'), id FROM admin WHERE login = 'ada';
INSERT INTO collection_hidden (collection_id, hidden_by)
SELECT pg_temp.cid('dior_2024fw_swim'), id FROM admin WHERE login = 'ada';

-- Maison has the only Collection of 2023's Spring / Summer, and the Designer is
-- Hidden, so that Season must have no row either.
SELECT pg_temp.add_collection('maison_2023ss', 'Maison', 2023, 'spring_summer',
  'ready_to_wear', 'women');
INSERT INTO designer_hidden (designer_id, hidden_by)
SELECT pg_temp.did('Maison'), id FROM admin WHERE login = 'ada';

-- Dior's only Collection of 2022's Prefall is merged into Chanel's 2026 Spring
-- / Summer Collection. Its Season must have no row, and the survivor's Season
-- stays: no Collection of the merged one is listed.
SELECT pg_temp.add_collection('dior_2022pf', 'Dior', 2022, 'prefall',
  'ready_to_wear', 'women', 'chanel_2026ss');

-- Chanel's only Collection of 2021's Cruise: the assertions below hide it and
-- then unhide it, and the view must lose and regain the Season in one
-- transaction.
SELECT pg_temp.add_collection('chanel_2021cruise', 'Chanel', 2021, 'cruise',
  'ready_to_wear', 'women');

-- The planner needs statistics for the rows above to cost the view's read.
ANALYZE collection;
ANALYZE designer;
ANALYZE collection_hidden;
ANALYZE designer_hidden;

-- The heading's domains are 0003's: season_year and the season_term enum.
DO $$
DECLARE
  year_type oid;
  term_type oid;
BEGIN
  SELECT a.atttypid INTO year_type
    FROM pg_attribute a
    JOIN pg_class c ON c.oid = a.attrelid
   WHERE c.relname = 'season_visible' AND a.attname = 'season_year';
  SELECT a.atttypid INTO term_type
    FROM pg_attribute a
    JOIN pg_class c ON c.oid = a.attrelid
   WHERE c.relname = 'season_visible' AND a.attname = 'season_term';
  IF year_type IS DISTINCT FROM 'season_year'::regtype THEN
    RAISE EXCEPTION 'season_visible.season_year has type %, expected season_year',
      year_type::regtype;
  END IF;
  IF term_type IS DISTINCT FROM 'season_term'::regtype THEN
    RAISE EXCEPTION 'season_visible.season_term has type %, expected season_term',
      term_type::regtype;
  END IF;
END
$$;

-- Assert the whole visible Seasons list: exactly the expected Seasons, each
-- once, newest first. A missing row, an extra one, a repeated one and a wrong
-- order each show up as a difference, because the arrays are compared in the
-- read's own order.
CREATE FUNCTION pg_temp.assert_seasons(
  what text,
  expected_years int[],
  expected_terms text[]
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  got_years int[];
  got_terms text[];
BEGIN
  SELECT coalesce(array_agg(season_year::int
                            ORDER BY season_year DESC, season_term DESC), '{}'),
         coalesce(array_agg(season_term::text
                            ORDER BY season_year DESC, season_term DESC), '{}')
    INTO got_years, got_terms
    FROM season_visible;

  IF got_years IS DISTINCT FROM expected_years
     OR got_terms IS DISTINCT FROM expected_terms THEN
    RAISE EXCEPTION 'the % Seasons are % / %, expected % / %',
      what, got_years, got_terms, expected_years, expected_terms;
  END IF;
END
$$;

-- Assert that one Season is absent, naming it the way the ticket does.
CREATE FUNCTION pg_temp.assert_absent(
  season_year int,
  season_term text
) RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM season_visible
              WHERE season_visible.season_year = $1
                AND season_visible.season_term = $2::season_term) THEN
    RAISE EXCEPTION 'the view lists Season (%, %), expected it absent',
      $1, $2;
  END IF;
END
$$;

-- The visible Seasons, newest first: 2026's Spring / Summer, then 2025's five
-- Seasons in the enum's reverse chronological order, then 2021's Cruise. 2024's
-- Fall / Winter, 2023's Spring / Summer and 2022's Prefall are absent. 2025's
-- Fall / Winter appears once, though Chanel and Dior both have a visible
-- Collection in it.
SELECT pg_temp.assert_seasons(
  'visible',
  ARRAY[2026, 2025, 2025, 2025, 2025, 2025, 2021],
  ARRAY['spring_summer', 'fall_winter', 'prefall', 'spring_summer', 'cruise',
        'year_only', 'cruise']);

SELECT pg_temp.assert_absent(2024, 'fall_winter');
SELECT pg_temp.assert_absent(2023, 'spring_summer');
SELECT pg_temp.assert_absent(2022, 'prefall');

-- year_only is a Season of its own, and in chronological order it sorts before
-- the year's four terms, as 0003 declares the enum.
DO $$
DECLARE
  got text[];
BEGIN
  SELECT array_agg(season_term::text ORDER BY season_year, season_term)
    INTO got
    FROM season_visible
   WHERE season_year = 2025;
  IF got IS DISTINCT FROM
     ARRAY['year_only', 'cruise', 'spring_summer', 'prefall', 'fall_winter'] THEN
    RAISE EXCEPTION '2025''s Seasons sort as %, expected year_only first', got;
  END IF;
END
$$;

-- Hiding the Season's last visible Collection drops its row, and deleting the
-- Hidden row brings it back, both inside this transaction.
INSERT INTO collection_hidden (collection_id, hidden_by)
SELECT pg_temp.cid('chanel_2021cruise'), id FROM admin WHERE login = 'ada';

SELECT pg_temp.assert_absent(2021, 'cruise');

SELECT pg_temp.assert_seasons(
  'visible after hiding 2021 Cruise',
  ARRAY[2026, 2025, 2025, 2025, 2025, 2025],
  ARRAY['spring_summer', 'fall_winter', 'prefall', 'spring_summer', 'cruise',
        'year_only']);

DELETE FROM collection_hidden
 WHERE collection_id = pg_temp.cid('chanel_2021cruise');

SELECT pg_temp.assert_seasons(
  'visible after unhiding 2021 Cruise',
  ARRAY[2026, 2025, 2025, 2025, 2025, 2025, 2021],
  ARRAY['spring_summer', 'fall_winter', 'prefall', 'spring_summer', 'cruise',
        'year_only', 'cruise']);

-- The ordered read is served by collection_newest_idx, and `collection` is
-- never read by a sequential scan. Sequential scans and bitmap scans are made
-- unattractive: a bitmap scan cannot return rows in Season order, which is what
-- the loose index scan needs, so leaving it on would say nothing about whether
-- the index can serve the read.
CREATE FUNCTION pg_temp.plan_of(statement text) RETURNS text
  LANGUAGE plpgsql
AS $$
DECLARE
  plan json;
BEGIN
  SET LOCAL enable_seqscan = off;
  SET LOCAL enable_bitmapscan = off;
  EXECUTE 'EXPLAIN (FORMAT JSON) ' || statement INTO plan;
  RETURN plan::text;
END
$$;

DO $$
DECLARE
  plan text;
BEGIN
  plan := pg_temp.plan_of(
    'SELECT season_year, season_term FROM season_visible '
    'ORDER BY season_year DESC, season_term DESC');

  IF plan NOT LIKE '%collection_newest_idx%' THEN
    RAISE EXCEPTION 'the ordered read is not served by collection_newest_idx: %',
      plan;
  END IF;
  IF plan LIKE '%"Node Type": "Seq Scan"%' THEN
    RAISE EXCEPTION 'the ordered read is served by a sequential scan: %', plan;
  END IF;
END
$$;

SET LOCAL enable_seqscan = on;
SET LOCAL enable_bitmapscan = on;

ROLLBACK;

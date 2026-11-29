-- Tests for migration 0003: Collections, their City, Source Links, and Merge.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.
--
-- The Source Link check is deferred to COMMIT. Performed inside a transaction
-- that is rolled back, it would never run, so the tests below run the same
-- deferred events on demand with SET CONSTRAINTS ALL IMMEDIATE and catch the
-- refusal in a subtransaction. The mode goes back to DEFERRED afterwards.

BEGIN;

-- Two Sources and five Designers, each with a Source Link: the deferred check
-- of 0002 fires for every Designer the moment the deferred events are run.
INSERT INTO source (name) VALUES ('firstview'), ('vogue');
INSERT INTO designer (name) VALUES
  ('Chanel'), ('Dior'), ('Prada'), ('Fendi'), ('Miu Miu');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s
 WHERE s.name = 'firstview';

-- The ids of the Collections the file names, so that no later assertion has to
-- guess a generated id.
CREATE TEMP TABLE ids (name text PRIMARY KEY, id bigint);
CREATE FUNCTION pg_temp.cid(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM ids WHERE name = $1 $$;

-- A Collection with its Source Link, which every Collection needs at commit.
CREATE FUNCTION pg_temp.add_collection(
  designer text,
  year int,
  term text,
  cat text,
  gen text,
  source_name text DEFAULT 'firstview',
  merged bigint DEFAULT NULL
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO collection
    (designer_id, season_year, season_term, category, gender, merged_into_id)
  SELECT d.id, $2, $3::season_term, $4::category, $5::gender, $7
    FROM designer d
   WHERE d.name = $1
  RETURNING id INTO new_id;
  IF new_id IS NULL THEN
    RAISE EXCEPTION 'no designer named %', quote_literal($1);
  END IF;

  INSERT INTO collection_source_link (collection_id, source_id)
  SELECT new_id, s.id FROM source s WHERE s.name = $6;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'no source named %', quote_literal($6);
  END IF;

  RETURN new_id;
END
$$;

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- that refused it. An empty constraint name is how a trigger's own RAISE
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

-- A duplicate identity is refused by the partial unique index, and the index
-- is named.
INSERT INTO ids VALUES ('chanel_2024',
  pg_temp.add_collection('Chanel', 2024, 'spring_summer', 'ready_to_wear', 'women'));

SELECT pg_temp.refused($sql$
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT id, 2024, 'spring_summer', 'ready_to_wear', 'women'
    FROM designer WHERE name = 'Chanel'
$sql$, '23505', 'collection_identity_key');

-- A Season term, Category or Gender outside its enum is refused, and so is a
-- year outside 1900 to 2100.
SELECT pg_temp.refused($sql$
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT id, 2024, 'summer', 'ready_to_wear', 'women'
    FROM designer WHERE name = 'Chanel'
$sql$, '22P02', '');

SELECT pg_temp.refused($sql$
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT id, 2024, 'spring_summer', 'couture', 'women'
    FROM designer WHERE name = 'Chanel'
$sql$, '22P02', '');

SELECT pg_temp.refused($sql$
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT id, 2024, 'spring_summer', 'ready_to_wear', 'unisex'
    FROM designer WHERE name = 'Chanel'
$sql$, '22P02', '');

SELECT pg_temp.refused($sql$
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT id, 1899, 'spring_summer', 'ready_to_wear', 'women'
    FROM designer WHERE name = 'Chanel'
$sql$, '23514', 'season_year_range');

SELECT pg_temp.refused($sql$
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT id, 2101, 'spring_summer', 'ready_to_wear', 'women'
    FROM designer WHERE name = 'Chanel'
$sql$, '23514', 'season_year_range');

-- The ends of the year domain are accepted.
INSERT INTO ids VALUES ('chanel_1900',
  pg_temp.add_collection('Chanel', 1900, 'year_only', 'swim', 'men'));
INSERT INTO ids VALUES ('chanel_2100',
  pg_temp.add_collection('Chanel', 2100, 'year_only', 'bridal', 'men'));

-- A Season the Source gave no term for is `year_only`, and it is a Season of
-- its own: the same Designer, Category and Gender in `spring_summer` 2004 is a
-- different Collection, and the two rows coexist.
INSERT INTO ids VALUES ('chanel_2004_year_only',
  pg_temp.add_collection('Chanel', 2004, 'year_only', 'ready_to_wear', 'women'));
INSERT INTO ids VALUES ('chanel_2004_spring_summer',
  pg_temp.add_collection('Chanel', 2004, 'spring_summer', 'ready_to_wear', 'women'));

DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found
    FROM collection c
    JOIN designer d ON d.id = c.designer_id
   WHERE d.name = 'Chanel'
     AND c.season_year = 2004
     AND c.category = 'ready_to_wear'
     AND c.gender = 'women';
  IF found <> 2 THEN
    RAISE EXCEPTION 'year_only and spring_summer 2004 gave % collections, expected 2', found;
  END IF;
END
$$;

-- ORDER BY season_year, season_term is the Crawl Order: a year-only Season
-- sorts before that year's Cruise, which sorts before Spring / Summer, Prefall
-- and Fall / Winter.
INSERT INTO ids VALUES ('chanel_2004_cruise',
  pg_temp.add_collection('Chanel', 2004, 'cruise', 'ready_to_wear', 'men'));
INSERT INTO ids VALUES ('chanel_2004_prefall',
  pg_temp.add_collection('Chanel', 2004, 'prefall', 'haute_couture', 'women'));
INSERT INTO ids VALUES ('chanel_2004_fall_winter',
  pg_temp.add_collection('Chanel', 2004, 'fall_winter', 'haute_couture', 'men'));

DO $$
DECLARE
  ordered text[];
BEGIN
  SELECT array_agg(season_term::text ORDER BY season_year, season_term)
    INTO ordered
    FROM collection
   WHERE season_year = 2004;
  IF ordered IS DISTINCT FROM
     ARRAY['year_only', 'cruise', 'spring_summer', 'prefall', 'fall_winter'] THEN
    RAISE EXCEPTION 'ORDER BY season_year, season_term gave %', ordered;
  END IF;
  IF array_position(ordered, 'year_only') >= array_position(ordered, 'cruise') THEN
    RAISE EXCEPTION 'year_only 2004 did not sort before cruise 2004: %', ordered;
  END IF;
END
$$;

-- City: country and city name are unique together, and both are place_name.
INSERT INTO city (country, name) VALUES ('France', 'Paris'), ('Italy', 'Milan');

SELECT pg_temp.refused($sql$
  INSERT INTO city (country, name) VALUES ('France', 'Paris')
$sql$, '23505', 'city_country_name_key');

SELECT pg_temp.refused($sql$
  INSERT INTO city (country, name) VALUES (' France', 'Paris')
$sql$, '23514', 'place_name_trimmed');

SELECT pg_temp.refused($sql$
  INSERT INTO city (country, name) VALUES ('France', 'Paris ')
$sql$, '23514', 'place_name_trimmed');

SELECT pg_temp.refused($sql$
  INSERT INTO city (country, name) VALUES ('France', '')
$sql$, '23514', 'place_name_not_blank');

-- A Collection without a City has no collection_city row; one presented in
-- France / Paris has exactly one, and a second City for it is refused.
INSERT INTO ids VALUES ('dior_2025_men',
  pg_temp.add_collection('Dior', 2025, 'cruise', 'swim', 'men'));
INSERT INTO ids VALUES ('dior_2025_women',
  pg_temp.add_collection('Dior', 2025, 'cruise', 'swim', 'women'));

INSERT INTO collection_city (collection_id, city_id)
SELECT pg_temp.cid('dior_2025_women'), id
  FROM city WHERE country = 'France' AND name = 'Paris';

DO $$
DECLARE
  with_city int;
  without_city int;
BEGIN
  SELECT count(*) INTO with_city
    FROM collection_city
   WHERE collection_id = pg_temp.cid('dior_2025_women');
  SELECT count(*) INTO without_city
    FROM collection_city
   WHERE collection_id = pg_temp.cid('dior_2025_men');
  IF with_city <> 1 OR without_city <> 0 THEN
    RAISE EXCEPTION 'the Collections have % and % collection_city rows, expected 1 and 0',
      with_city, without_city;
  END IF;
END
$$;

SELECT pg_temp.refused('INSERT INTO collection_city (collection_id, city_id) SELECT '
  || pg_temp.cid('dior_2025_women') || ', id FROM city WHERE name = ''Milan''',
  '23505', 'collection_city_pkey');

-- The City of a Collection is reached by an index on city_id.
SET LOCAL enable_seqscan = off;
PREPARE collection_by_city(int) AS
  SELECT collection_id FROM collection_city WHERE city_id = $1;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE collection_by_city(1)' INTO plan;
  IF plan::text NOT LIKE '%collection_city_city_id_idx%' THEN
    RAISE EXCEPTION 'the City lookup did not use collection_city_city_id_idx: %', plan::text;
  END IF;
END
$$;

DEALLOCATE collection_by_city;
SET LOCAL enable_seqscan = on;

-- The identity lookup is served by a partial index over the identity, not by a
-- scan of every Collection, merged or not: collection_identity_key, or 0021's
-- collection_category_gender_newest_idx, which carries the same five key
-- columns and which the planner may prefer once it exists.
SET LOCAL enable_seqscan = off;
PREPARE collection_by_identity(bigint, int, season_term, category, gender) AS
  SELECT id
    FROM collection
   WHERE designer_id = $1
     AND season_year = $2
     AND season_term = $3
     AND category = $4
     AND gender = $5
     AND merged_into_id IS NULL;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE collection_by_identity(1, 2024, ''spring_summer'', ''ready_to_wear'', ''women'')'
    INTO plan;
  IF plan::text NOT LIKE '%collection_identity_key%'
     AND plan::text NOT LIKE '%collection_category_gender_newest_idx%' THEN
    RAISE EXCEPTION 'the identity lookup was not served by an index over the identity: %',
      plan::text;
  END IF;
END
$$;

DEALLOCATE collection_by_identity;
SET LOCAL enable_seqscan = on;

-- Two Collections for the Source Link and Merge tests below.
INSERT INTO ids VALUES ('prada_2022_women',
  pg_temp.add_collection('Prada', 2022, 'cruise', 'swim', 'women'));
INSERT INTO ids VALUES ('prada_2022_men',
  pg_temp.add_collection('Prada', 2022, 'cruise', 'swim', 'men'));

-- A second Source Link for that Collection, so that its Source id and URL can
-- repeat under another Source.
INSERT INTO collection_source_link (collection_id, source_id)
SELECT pg_temp.cid('prada_2022_men'), id FROM source WHERE name = 'vogue';

-- A Source's own id names one Collection within that Source, and is free to
-- repeat under another Source; the URL is unique within a Source the same way.
INSERT INTO collection_source_ref (collection_id, source_id, ref)
SELECT pg_temp.cid('prada_2022_women'), id, 'prada-1'
  FROM source WHERE name = 'firstview';

SELECT pg_temp.refused('INSERT INTO collection_source_ref (collection_id, source_id, ref) SELECT '
  || pg_temp.cid('prada_2022_men') || ', id, ''prada-1'' FROM source WHERE name = ''firstview''',
  '23505', 'collection_source_ref_source_ref_key');

INSERT INTO collection_source_ref (collection_id, source_id, ref)
SELECT pg_temp.cid('prada_2022_men'), id, 'prada-1'
  FROM source WHERE name = 'vogue';

INSERT INTO collection_source_url (collection_id, source_id, url)
SELECT pg_temp.cid('prada_2022_women'), id, 'https://firstview.example/prada-1'
  FROM source WHERE name = 'firstview';

SELECT pg_temp.refused('INSERT INTO collection_source_url (collection_id, source_id, url) SELECT '
  || pg_temp.cid('prada_2022_men') || ', id, ''https://firstview.example/prada-1'' FROM source WHERE name = ''firstview''',
  '23505', 'collection_source_url_source_url_key');

INSERT INTO collection_source_url (collection_id, source_id, url)
SELECT pg_temp.cid('prada_2022_men'), id, 'https://firstview.example/prada-1'
  FROM source WHERE name = 'vogue';

-- Deleting a Source Link takes its Source id and URL with it.
DELETE FROM collection_source_link
 WHERE collection_id = pg_temp.cid('prada_2022_men')
   AND source_id = (SELECT id FROM source WHERE name = 'vogue');

DO $$
DECLARE
  left_over int;
BEGIN
  SELECT (SELECT count(*) FROM collection_source_ref
           WHERE collection_id = pg_temp.cid('prada_2022_men')
             AND source_id = (SELECT id FROM source WHERE name = 'vogue'))
       + (SELECT count(*) FROM collection_source_url
           WHERE collection_id = pg_temp.cid('prada_2022_men')
             AND source_id = (SELECT id FROM source WHERE name = 'vogue'))
    INTO left_over;
  IF left_over <> 0 THEN
    RAISE EXCEPTION 'deleting a source link left % source id and URL rows', left_over;
  END IF;
END
$$;

-- A Merge is accepted and the merged Collection keeps its Source Links; once it
-- is merged, its identity is free for a new Collection.
INSERT INTO ids VALUES ('merged_away',
  pg_temp.add_collection('Fendi', 2020, 'prefall', 'swim', 'women'));
INSERT INTO ids VALUES ('survivor',
  pg_temp.add_collection('Miu Miu', 2021, 'prefall', 'swim', 'women'));

INSERT INTO collection_source_ref (collection_id, source_id, ref)
SELECT pg_temp.cid('merged_away'), id, 'fendi-2020'
  FROM source WHERE name = 'firstview';

UPDATE collection SET merged_into_id = pg_temp.cid('survivor')
 WHERE id = pg_temp.cid('merged_away');

DO $$
DECLARE
  links int;
  refs int;
BEGIN
  SELECT count(*) INTO links FROM collection_source_link
   WHERE collection_id = pg_temp.cid('merged_away');
  SELECT count(*) INTO refs FROM collection_source_ref
   WHERE collection_id = pg_temp.cid('merged_away');
  IF links <> 1 OR refs <> 1 THEN
    RAISE EXCEPTION 'the merged Collection kept % links and % source ids, expected 1 and 1',
      links, refs;
  END IF;
END
$$;

INSERT INTO ids VALUES ('new_fendi_2020',
  pg_temp.add_collection('Fendi', 2020, 'prefall', 'swim', 'women'));

DO $$
DECLARE
  rows int;
  merged int;
BEGIN
  SELECT count(*), count(*) FILTER (WHERE c.merged_into_id IS NOT NULL)
    INTO rows, merged
    FROM collection c
    JOIN designer d ON d.id = c.designer_id
   WHERE d.name = 'Fendi'
     AND c.season_year = 2020
     AND c.season_term = 'prefall'
     AND c.category = 'swim'
     AND c.gender = 'women';
  IF rows <> 2 OR merged <> 1 THEN
    RAISE EXCEPTION 'the merged identity gave % rows of which % merged, expected 2 and 1',
      rows, merged;
  END IF;
END
$$;

-- From here the merge rule is pinned to the trigger: a refused Merge must
-- report no constraint name (GET STACKED DIAGNOSTICS gives '' for it), which is
-- how the trigger's own RAISE reports, while a CHECK names itself. A self-merge
-- would otherwise also trip collection_not_merged_into_itself.

-- A self-merge is refused with check_violation.
SELECT pg_temp.refused('UPDATE collection SET merged_into_id = id WHERE id = '
  || pg_temp.cid('merged_away'), '23514', '');

-- A two-record cycle is refused with check_violation.
INSERT INTO ids VALUES ('two_a',
  pg_temp.add_collection('Dior', 2023, 'cruise', 'bridal', 'women'));
INSERT INTO ids VALUES ('two_b',
  pg_temp.add_collection('Miu Miu', 2023, 'cruise', 'bridal', 'women'));

UPDATE collection SET merged_into_id = pg_temp.cid('two_b')
 WHERE id = pg_temp.cid('two_a');

SELECT pg_temp.refused('UPDATE collection SET merged_into_id = ' || pg_temp.cid('two_a')
  || ' WHERE id = ' || pg_temp.cid('two_b'), '23514', '');

-- The deferred "at least one Source Link" triggers are DEFERRABLE INITIALLY
-- DEFERRED.
DO $$
DECLARE
  deferred int;
BEGIN
  SELECT count(*) INTO deferred
    FROM pg_trigger
   WHERE NOT tgisinternal
     AND tgname IN ('collection_source_link_required',
                    'collection_source_link_required_after_link')
     AND tgdeferrable
     AND tginitdeferred
     AND tgconstraint <> 0;
  IF deferred <> 2 THEN
    RAISE EXCEPTION 'expected both source-link constraint triggers deferrable initially deferred, found %',
      deferred;
  END IF;
END
$$;

-- A Collection without any Source Link is refused when the deferred check runs.
INSERT INTO collection (designer_id, season_year, season_term, category, gender)
SELECT id, 1999, 'fall_winter', 'bridal', 'women'
  FROM designer WHERE name = 'Prada';

DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    SET CONSTRAINTS ALL IMMEDIATE;
    RAISE EXCEPTION 'a collection without any source link was accepted';
  EXCEPTION WHEN check_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF coalesce(came_from, '') IS DISTINCT FROM '' THEN
    RAISE EXCEPTION 'the unlinked collection was refused by %, not by a source-link trigger',
      quote_literal(came_from);
  END IF;
  SET CONSTRAINTS ALL DEFERRED;
END
$$;

-- The same Collection, given a Source Link before the check runs, passes: the
-- rule is deferred, so the check reads the state at commit, and the link may
-- arrive later in the same transaction.
INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id
  FROM collection c, source s
 WHERE c.season_year = 1999
   AND c.season_term = 'fall_winter'
   AND s.name = 'firstview';

DO $$
BEGIN
  SET CONSTRAINTS ALL IMMEDIATE;
  SET CONSTRAINTS ALL DEFERRED;
END
$$;

-- Moving a Collection's only Source Link to another Collection is refused by
-- the deferred check too. The two Collections are linked to different Sources,
-- so the move collides with no key. The deferred events of their inserts are run
-- first, so only the move is pending when the check runs, and the move can only
-- be refused by collection_source_link_required_after_link.
INSERT INTO ids VALUES ('moved_from',
  pg_temp.add_collection('Chanel', 1998, 'cruise', 'swim', 'women'));
INSERT INTO ids VALUES ('moved_to',
  pg_temp.add_collection('Chanel', 1998, 'cruise', 'swim', 'men', 'vogue'));

DO $$
DECLARE
  came_from text;
BEGIN
  SET CONSTRAINTS ALL IMMEDIATE;
  SET CONSTRAINTS ALL DEFERRED;

  BEGIN
    UPDATE collection_source_link
       SET collection_id = pg_temp.cid('moved_to')
     WHERE collection_id = pg_temp.cid('moved_from');
    SET CONSTRAINTS ALL IMMEDIATE;
    RAISE EXCEPTION 'moving a collection''s only source link away was accepted';
  EXCEPTION WHEN check_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;

  IF coalesce(came_from, '') IS DISTINCT FROM '' THEN
    RAISE EXCEPTION 'the moved source link was refused by %, not by a source-link trigger',
      quote_literal(came_from);
  END IF;
  SET CONSTRAINTS ALL DEFERRED;
END
$$;

-- Deleting a Collection's only Source Link leaves it without one, and the
-- deferred check refuses that too. The delete is inside the subtransaction
-- whose SET CONSTRAINTS fails, so the refusal rolls it back with it.
INSERT INTO ids VALUES ('unlink_me',
  pg_temp.add_collection('Miu Miu', 1997, 'prefall', 'bridal', 'men'));

DO $$
DECLARE
  came_from text;
BEGIN
  SET CONSTRAINTS ALL IMMEDIATE;
  SET CONSTRAINTS ALL DEFERRED;

  BEGIN
    DELETE FROM collection_source_link
     WHERE collection_id = pg_temp.cid('unlink_me');
    SET CONSTRAINTS ALL IMMEDIATE;
    RAISE EXCEPTION 'a collection left without any source link was accepted';
  EXCEPTION WHEN check_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;

  IF coalesce(came_from, '') IS DISTINCT FROM '' THEN
    RAISE EXCEPTION 'the deleted link was refused by %, not by a source-link trigger',
      quote_literal(came_from);
  END IF;
  SET CONSTRAINTS ALL DEFERRED;
END
$$;

ROLLBACK;

-- Tests for migration 0021: browsing Collections newest Season first, with
-- filters.
--
-- Each assertion raises an exception when a list a client reads does not page
-- newest Season first, repeats or skips a Collection, lists a merged one, or is
-- not served by an index. psql runs with ON_ERROR_STOP=on, so a raise fails the
-- harness. The file runs in one transaction and rolls it back, so it leaves
-- nothing behind for later files.
--
-- The catalogue below is four Designers' Collections over seven Seasons, two
-- Categories, both Genders and three Cities, of which one is merged away. Every
-- list is paged four rows at a time with the keyset the migration's header
-- states, and the pages must add up to exactly the rows the list names, in
-- exactly the order it names. The same lists are then EXPLAINed with sequential
-- scans made unattractive, and each must be served by an index.

BEGIN;

-- Three Designers, each with a Source Link, and two Cities.
INSERT INTO source (name) VALUES ('firstview');
INSERT INTO designer (name) VALUES ('Chanel'), ('Dior'), ('Prada');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s
 WHERE s.name = 'firstview';
INSERT INTO city (country, name) VALUES ('France', 'Paris'), ('Italy', 'Milan');

CREATE TEMP TABLE ids (name text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.cid(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM ids WHERE name = $1 $$;

-- Every Designer, in each of four Seasons, presents both Categories for both
-- Genders: 48 Collections, from 2022's year-only Season to 2024's Fall /
-- Winter.
INSERT INTO collection (designer_id, season_year, season_term, category, gender)
SELECT d.id, v.year, v.term::season_term, c.kind::category, g.kind::gender
  FROM designer d,
       (VALUES (2024, 'fall_winter'), (2024, 'spring_summer'),
               (2023, 'prefall'), (2022, 'year_only')) AS v(year, term),
       (VALUES ('ready_to_wear'), ('swim')) AS c(kind),
       (VALUES ('women'), ('men')) AS g(kind);

INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id FROM collection c, source s WHERE s.name = 'firstview';

-- A City for two Collections in three, so that some are listed by City and some
-- are not: Paris for odd ids, Milan for even ones.
INSERT INTO collection_city (collection_id, city_id)
SELECT c.id, ct.id
  FROM collection c
  JOIN city ct ON ct.name = CASE WHEN c.id % 2 = 1 THEN 'Paris' ELSE 'Milan' END
 WHERE c.id % 3 <> 0;

-- And a third City, London, that only a couple of Collections were presented
-- in, so that the City list is also shown for a City the catalogue holds few
-- rows of.
INSERT INTO city (country, name) VALUES ('United Kingdom', 'London');
INSERT INTO collection (designer_id, season_year, season_term, category, gender)
SELECT d.id, 2021, 'cruise', 'ready_to_wear', 'women'
  FROM designer d
 WHERE d.name IN ('Chanel', 'Prada');
INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id
  FROM collection c, source s
 WHERE s.name = 'firstview'
   AND c.season_year = 2021;
INSERT INTO collection_city (collection_id, city_id)
SELECT c.id, ct.id
  FROM collection c, city ct
 WHERE ct.name = 'London'
   AND c.season_year = 2021;

-- A Designer with only a couple of Collections in this catalogue, so that the
-- Designer list is also shown for a Designer whose rows are a small part of it.
INSERT INTO designer (name) VALUES ('Fendi');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s
 WHERE d.name = 'Fendi' AND s.name = 'firstview';
INSERT INTO collection (designer_id, season_year, season_term, category, gender)
SELECT d.id, v.year, v.term::season_term, v.kind::category, v.gender::gender
  FROM designer d,
       (VALUES (2020, 'fall_winter', 'ready_to_wear', 'women'),
               (2019, 'spring_summer', 'swim', 'men')) AS v(year, term, kind, gender)
 WHERE d.name = 'Fendi';
INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id
  FROM collection c, source s, designer d
 WHERE s.name = 'firstview' AND d.name = 'Fendi' AND c.designer_id = d.id;

-- One Collection is merged away. It repeats a surviving Collection's identity
-- -- a Merge is exactly that -- and its Designer, Season, Category, Gender and
-- City are all ones the lists below filter on, so a list that forgot to exclude
-- merged rows would page it back. Its survivor is a Collection of another
-- Season, so the pair is not adjacent in any list either.
INSERT INTO ids VALUES ('survivor', (
  SELECT c.id
    FROM collection c
    JOIN designer d ON d.id = c.designer_id
   WHERE d.name = 'Prada'
     AND c.season_year = 2024
     AND c.season_term = 'fall_winter'
     AND c.category = 'swim'
     AND c.gender = 'men'));

WITH merged AS (
  INSERT INTO collection
    (designer_id, season_year, season_term, category, gender, merged_into_id)
  SELECT c.designer_id, c.season_year, c.season_term, c.category, c.gender,
         pg_temp.cid('survivor')
    FROM collection c
    JOIN designer d ON d.id = c.designer_id
   WHERE d.name = 'Dior'
     AND c.season_year = 2023
     AND c.season_term = 'prefall'
     AND c.category = 'swim'
     AND c.gender = 'men'
  RETURNING id
)
INSERT INTO ids SELECT 'merged', id FROM merged;

INSERT INTO collection_source_link (collection_id, source_id)
SELECT pg_temp.cid('merged'), id FROM source WHERE name = 'firstview';

INSERT INTO collection_city (collection_id, city_id)
SELECT pg_temp.cid('merged'), id FROM city WHERE name = 'Paris';

-- The planner needs statistics for the rows above to cost the lists below, and
-- a fresh database has none.
ANALYZE collection;
ANALYZE collection_city;

-- The two indexes exist, on `collection`, valid, partial, and keyed as the
-- migration names them.
CREATE FUNCTION pg_temp.assert_index(index_name text, columns text[]) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  keys text[];
  usable boolean;
  partial boolean;
  found int;
BEGIN
  SELECT array_agg(a.attname ORDER BY k.ord),
         bool_and(i.indisvalid AND i.indisready AND i.indislive),
         bool_and(i.indpred IS NOT NULL),
         count(*)
    INTO keys, usable, partial, found
    FROM pg_index i
    JOIN pg_class c ON c.oid = i.indexrelid
    JOIN pg_class t ON t.oid = i.indrelid
    JOIN LATERAL unnest(i.indkey::smallint[]) WITH ORDINALITY AS k(attnum, ord)
      ON true
    JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.attnum
   WHERE c.relname = index_name
     AND t.relname = 'collection';

  IF found IS NULL THEN
    RAISE EXCEPTION 'there is no index % on collection', index_name;
  END IF;
  IF NOT usable THEN
    RAISE EXCEPTION 'index % is not valid and ready for queries', index_name;
  END IF;
  IF NOT partial THEN
    RAISE EXCEPTION 'index % is not partial on merged_into_id IS NULL', index_name;
  END IF;
  IF keys IS DISTINCT FROM columns THEN
    RAISE EXCEPTION 'index % is keyed %, expected %', index_name, keys, columns;
  END IF;
END
$$;

SELECT pg_temp.assert_index('collection_newest_idx',
  ARRAY['season_year', 'season_term', 'id']);
SELECT pg_temp.assert_index('collection_category_gender_newest_idx',
  ARRAY['category', 'gender', 'season_year', 'season_term', 'id']);

-- A list pages in one database round trip per page: read the next page with the
-- keyset condition and the last row of the page before, and repeat until a page
-- comes back short. The rows every page returns, laid end to end, must be the
-- whole list in newest-first order -- which is what the query without a keyset
-- condition returns -- so a repeated row or a skipped one shows up as a
-- difference. The merged Collection must appear on no page.
CREATE FUNCTION pg_temp.assert_pages(list_name text, filter text) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  page_size constant int := 4;
  cursor_year int := 2100;
  cursor_term text := 'fall_winter';
  cursor_id bigint := 9223372036854775807;
  expected bigint[];
  got bigint[] := '{}';
  page_ids bigint[];
  page_years int[];
  page_terms text[];
  rows int;
BEGIN
  EXECUTE format(
    'SELECT array_agg(id ORDER BY season_year DESC, season_term DESC, id DESC)
       FROM collection c
      WHERE c.merged_into_id IS NULL AND (%s)', filter)
    INTO expected;

  IF coalesce(cardinality(expected), 0) <= page_size THEN
    RAISE EXCEPTION 'the % list has % rows, too few to page four at a time',
      list_name, coalesce(cardinality(expected), 0);
  END IF;

  LOOP
    EXECUTE format(
      'SELECT array_agg(id ORDER BY season_year DESC, season_term DESC, id DESC),
              array_agg(season_year::int ORDER BY season_year DESC, season_term DESC, id DESC),
              array_agg(season_term::text ORDER BY season_year DESC, season_term DESC, id DESC)
         FROM (SELECT c.id, c.season_year, c.season_term
                 FROM collection c
                WHERE c.merged_into_id IS NULL
                  AND (%s)
                  AND (c.season_year, c.season_term, c.id) < ($1, $2::season_term, $3)
                ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC
                LIMIT $4) page', filter)
      INTO page_ids, page_years, page_terms
      USING cursor_year, cursor_term, cursor_id, page_size;

    EXIT WHEN page_ids IS NULL;

    rows := cardinality(page_ids);
    got := got || page_ids;
    cursor_id := page_ids[rows];
    cursor_year := page_years[rows];
    cursor_term := page_terms[rows];

    EXIT WHEN rows < page_size;
  END LOOP;

  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION 'the % list paged to %, expected %', list_name, got, expected;
  END IF;

  IF pg_temp.cid('merged') = ANY (got) THEN
    RAISE EXCEPTION 'the % list paged back the merged Collection %',
      list_name, pg_temp.cid('merged');
  END IF;
END
$$;

-- The lists, paged four rows at a time.
SELECT pg_temp.assert_pages('unfiltered', 'true');
SELECT pg_temp.assert_pages('Season, the year alone', 'c.season_year = 2023');
SELECT pg_temp.assert_pages('Season, the year and the term',
  'c.season_year = 2023 AND c.season_term = ''prefall''');
SELECT pg_temp.assert_pages('Category', 'c.category = ''swim''');
SELECT pg_temp.assert_pages('Gender', 'c.gender = ''men''');
SELECT pg_temp.assert_pages('Category and Gender',
  'c.category = ''swim'' AND c.gender = ''men''');
SELECT pg_temp.assert_pages('City',
  'EXISTS (SELECT 1 FROM collection_city cc
            WHERE cc.collection_id = c.id
              AND cc.city_id = (SELECT id FROM city WHERE name = ''Paris''))');
SELECT pg_temp.assert_pages('Designer',
  'c.designer_id = (SELECT id FROM designer WHERE name = ''Dior'')');

-- Every list is served by an index. Sequential scans are made unattractive, as
-- the ticket asks. A bitmap scan returns rows in no useful order, so the lists
-- that must not sort also hide it: on the handful of rows above the planner
-- would otherwise choose a bitmap scan and sort them, which says nothing about
-- whether an index can serve the list in order. The lists that may sort keep it
-- on, so their plan is the one the planner would really choose.
CREATE FUNCTION pg_temp.plan_of(
  statement text,
  arguments text,
  in_order boolean DEFAULT false
) RETURNS text
  LANGUAGE plpgsql
AS $$
DECLARE
  plan json;
BEGIN
  SET LOCAL enable_seqscan = off;
  PERFORM set_config('enable_bitmapscan', (NOT in_order)::text, true);
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE ' || statement || '(' || arguments || ')'
    INTO plan;
  RETURN plan::text;
END
$$;

CREATE FUNCTION pg_temp.assert_plan(
  list_name text,
  plan text,
  index_names text[],
  may_sort boolean
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  found boolean := false;
  name text;
BEGIN
  FOREACH name IN ARRAY index_names LOOP
    found := found OR plan LIKE '%' || name || '%';
  END LOOP;
  IF NOT found THEN
    RAISE EXCEPTION 'the % list is not served by %: %',
      list_name, array_to_string(index_names, ' or '), plan;
  END IF;
  IF plan LIKE '%"Node Type": "Seq Scan"%' THEN
    RAISE EXCEPTION 'the % list is served by a sequential scan: %', list_name, plan;
  END IF;
  IF NOT may_sort AND plan LIKE '%"Node Type": "Sort"%' THEN
    RAISE EXCEPTION 'the % list sorts rows the index already had in order: %',
      list_name, plan;
  END IF;
END
$$;

-- Each list query, prepared once, as the migration's header states it.
PREPARE unfiltered(int, season_term, bigint, int) AS
  SELECT id FROM collection
   WHERE merged_into_id IS NULL
     AND (season_year, season_term, id) < ($1, $2, $3)
   ORDER BY season_year DESC, season_term DESC, id DESC
   LIMIT $4;

PREPARE season_year(int, int, season_term, bigint, int) AS
  SELECT id FROM collection
   WHERE merged_into_id IS NULL
     AND season_year = $1
     AND (season_year, season_term, id) < ($2, $3, $4)
   ORDER BY season_year DESC, season_term DESC, id DESC
   LIMIT $5;

PREPARE season_year_term(int, season_term, int, season_term, bigint, int) AS
  SELECT id FROM collection
   WHERE merged_into_id IS NULL
     AND season_year = $1 AND season_term = $2
     AND (season_year, season_term, id) < ($3, $4, $5)
   ORDER BY season_year DESC, season_term DESC, id DESC
   LIMIT $6;

PREPARE category(category, int, season_term, bigint, int) AS
  SELECT id FROM collection
   WHERE merged_into_id IS NULL
     AND category = $1
     AND (season_year, season_term, id) < ($2, $3, $4)
   ORDER BY season_year DESC, season_term DESC, id DESC
   LIMIT $5;

PREPARE gender(gender, int, season_term, bigint, int) AS
  SELECT id FROM collection
   WHERE merged_into_id IS NULL
     AND gender = $1
     AND (season_year, season_term, id) < ($2, $3, $4)
   ORDER BY season_year DESC, season_term DESC, id DESC
   LIMIT $5;

PREPARE category_gender(category, gender, int, season_term, bigint, int) AS
  SELECT id FROM collection
   WHERE merged_into_id IS NULL
     AND category = $1 AND gender = $2
     AND (season_year, season_term, id) < ($3, $4, $5)
   ORDER BY season_year DESC, season_term DESC, id DESC
   LIMIT $6;

PREPARE designer(bigint, int, season_term, bigint, int) AS
  SELECT id FROM collection
   WHERE merged_into_id IS NULL
     AND designer_id = $1
     AND (season_year, season_term, id) < ($2, $3, $4)
   ORDER BY season_year DESC, season_term DESC, id DESC
   LIMIT $5;

PREPARE city(int, int, season_term, bigint, int) AS
  SELECT c.id
    FROM collection c
    JOIN collection_city cc ON cc.collection_id = c.id
   WHERE c.merged_into_id IS NULL
     AND cc.city_id = $1
     AND (c.season_year, c.season_term, c.id) < ($2, $3, $4)
   ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC
   LIMIT $5;

-- The pages are read from the top of the catalogue down, so the cursor that the
-- plan is built for is the first page's: a Season and id above every row.
-- Unfiltered: collection_newest_idx in list order, no Sort.
SELECT pg_temp.assert_plan('unfiltered',
  pg_temp.plan_of('unfiltered', '2100, ''fall_winter'', 9223372036854775807, 4', true),
  ARRAY['collection_newest_idx'], false);

-- Season, the year alone and the year with the term: collection_newest_idx's
-- leading columns are the Season, so the scan stays inside it and comes back in
-- list order, no Sort.
SELECT pg_temp.assert_plan('Season, the year alone',
  pg_temp.plan_of('season_year', '2023, 2023, ''fall_winter'', 9223372036854775807, 4', true),
  ARRAY['collection_newest_idx'], false);

SELECT pg_temp.assert_plan('Season, the year and the term',
  pg_temp.plan_of('season_year_term',
    '2023, ''prefall'', 2023, ''fall_winter'', 9223372036854775807, 4', true),
  ARRAY['collection_newest_idx'], false);

-- Category and Gender together: collection_category_gender_newest_idx in list
-- order, no Sort.
SELECT pg_temp.assert_plan('Category and Gender',
  pg_temp.plan_of('category_gender',
    '''swim'', ''men'', 2100, ''fall_winter'', 9223372036854775807, 4', true),
  ARRAY['collection_category_gender_newest_idx'], false);

-- Category alone and Gender alone: served by an index too. Either index may
-- serve them -- the Category / Gender index by its leading column or by a skip
-- scan over it, or the newest index with the filter applied -- and, since
-- neither index orders these rows by Season for the planner to rely on, the
-- list may sort them. Only the index is pinned.
SELECT pg_temp.assert_plan('Category',
  pg_temp.plan_of('category', '''swim'', 2100, ''fall_winter'', 9223372036854775807, 4'),
  ARRAY['collection_category_gender_newest_idx', 'collection_newest_idx'], true);

SELECT pg_temp.assert_plan('Gender',
  pg_temp.plan_of('gender', '''men'', 2100, ''fall_winter'', 9223372036854775807, 4'),
  ARRAY['collection_category_gender_newest_idx', 'collection_newest_idx'], true);

-- City: collection_city_city_id_idx finds the City's Collections; sorting them
-- into Season order is the list's own work. London is the City with a couple of
-- Collections, where reading them out of the city index is what the planner
-- does; a City with many Collections is instead read in list order and the city
-- link looked up per row, which 0003 already shows the city index serving.
SELECT pg_temp.assert_plan('City',
  pg_temp.plan_of('city',
    (SELECT id::text FROM city WHERE name = 'London')
    || ', 2100, ''fall_winter'', 9223372036854775807, 4'),
  ARRAY['collection_city_city_id_idx'], true);

-- A Designer's Collections: a backward scan of collection_identity_key, whose
-- keys after designer_id are the Season in list order. Only the id tie-break
-- inside one Season is left to sort, so the plan carries an Incremental Sort
-- (Presorted Key: season_year, season_term) over groups of at most a few rows,
-- never a Sort of the whole list.
DO $$
DECLARE
  plan text;
  who text := (SELECT id::text FROM designer WHERE name = 'Fendi') ||
              ', 2100, ''fall_winter'', 9223372036854775807, 4';
BEGIN
  plan := pg_temp.plan_of('designer', who, true);
  IF plan NOT LIKE '%collection_identity_key%' THEN
    RAISE EXCEPTION 'the Designer list is not served by collection_identity_key: %', plan;
  END IF;
  IF plan LIKE '%"Node Type": "Seq Scan"%' THEN
    RAISE EXCEPTION 'the Designer list is served by a sequential scan: %', plan;
  END IF;
  IF plan NOT LIKE '%"Node Type": "Incremental Sort"%'
     OR plan NOT LIKE '%"Presorted Key": ["season_year", "season_term"]%' THEN
    RAISE EXCEPTION 'the Designer list does not sort only the id tie-break of each Season: %',
      plan;
  END IF;
END
$$;

DEALLOCATE ALL;
SET LOCAL enable_seqscan = on;
SET LOCAL enable_bitmapscan = on;

ROLLBACK;

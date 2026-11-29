-- Upgrade test for migration 0021: browsing Collections newest Season first,
-- with filters.
--
-- The upgrade run loads tests/upgrade/fixture.sql into the deployed schema,
-- applies the remaining migrations, and then runs this file against that
-- catalogue. The fixture's Collections are two Designers', in 2023, 2024 and
-- 2025, one of them merged into another; this file pages them newest Season
-- first, two rows at a time, with the keyset condition the migration's header
-- states, and requires exactly the unmerged ones, in that order, with the
-- merged one left out.
--
-- The fixture's labels, refs and Seasons are fixed, so the file names them: a
-- Source ref is how a Collection is found again without the fixture's temporary
-- ids. The file runs in one transaction and rolls it back, so it leaves the
-- upgraded catalogue as it found it.

BEGIN;

CREATE FUNCTION pg_temp.collection_id(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT collection_id FROM collection_source_ref WHERE ref = $1 $$;

DO $$
DECLARE
  page_size constant int := 2;
  cursor_year int := 2100;
  cursor_term text := 'fall_winter';
  cursor_id bigint := 9223372036854775807;
  expected bigint[] := ARRAY[
    pg_temp.collection_id('saint-laurent-cruise-2025'),
    pg_temp.collection_id('chanel-2024-ss'),
    pg_temp.collection_id('chanel-2023-fw')];
  merged bigint := pg_temp.collection_id('chanel-fw-2023-old');
  got bigint[] := '{}';
  page_ids bigint[];
  page_years int[];
  page_terms text[];
  rows int;
BEGIN
  IF expected[1] IS NULL OR expected[2] IS NULL OR expected[3] IS NULL
     OR merged IS NULL THEN
    RAISE EXCEPTION 'the fixture collections are not the ones this test names: % % % %',
      expected[1], expected[2], expected[3], merged;
  END IF;

  LOOP
    SELECT array_agg(id ORDER BY season_year DESC, season_term DESC, id DESC),
           array_agg(season_year::int ORDER BY season_year DESC, season_term DESC, id DESC),
           array_agg(season_term::text ORDER BY season_year DESC, season_term DESC, id DESC)
      INTO page_ids, page_years, page_terms
      FROM (SELECT id, season_year, season_term
              FROM collection
             WHERE merged_into_id IS NULL
               AND (season_year, season_term, id) < (cursor_year, cursor_term::season_term, cursor_id)
             ORDER BY season_year DESC, season_term DESC, id DESC
             LIMIT page_size) page;

    EXIT WHEN page_ids IS NULL;

    rows := cardinality(page_ids);
    got := got || page_ids;
    cursor_id := page_ids[rows];
    cursor_year := page_years[rows];
    cursor_term := page_terms[rows];

    EXIT WHEN rows < page_size;
  END LOOP;

  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION 'the fixture''s Collections paged to %, expected %', got, expected;
  END IF;

  IF merged = ANY (got) THEN
    RAISE EXCEPTION 'the merged Collection % was listed', merged;
  END IF;
END
$$;

ROLLBACK;

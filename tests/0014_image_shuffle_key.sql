-- Tests for migrations 0014 and 0015: the fixed shuffled order over Images.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- One Source, Designer, Collection and Image Collection to own the Images the
-- walk covers. Three hundred listed Images are enough to make several pages of
-- 25 and to make the wrap visible.
INSERT INTO source (name) VALUES ('firstview');
INSERT INTO designer (name) VALUES ('Chanel');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s;
INSERT INTO collection (designer_id, season_year, season_term, category, gender)
SELECT id, 2024, 'spring_summer', 'ready_to_wear', 'women'
  FROM designer WHERE name = 'Chanel';
INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id
  FROM collection c, source s;
INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
SELECT s.id, '58096', 'https://example.test/collection_images.php?id=58096',
       c.id, 'runway'
  FROM source s, collection c;

INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed,
                   last_seen_at)
SELECT s.id, 'shuffle-' || g,
       'https://example.test/files/shuffle-' || g || '.jpg',
       '58096', g - 1, true, '2026-01-02 03:04:05+00'
  FROM source s, generate_series(1, 300) AS g
 WHERE s.name = 'firstview';

-- The function is IMMUTABLE, STRICT and PARALLEL SAFE, as the migration's
-- header states, and returns these exact values for fixed ids. The values are
-- the first 8 bytes of sha256(int8send(id)), read as a big-endian signed
-- bigint; a change of definition has to change one of them and fail here.
DO $$
DECLARE
  volatility text;
  is_strict boolean;
  parallel text;
  got bigint;
BEGIN
  SELECT p.provolatile::text, p.proisstrict, p.proparallel::text
    INTO volatility, is_strict, parallel
    FROM pg_proc p
   WHERE p.oid = 'image_shuffle_key(bigint)'::regprocedure;

  IF volatility IS DISTINCT FROM 'i' THEN
    RAISE EXCEPTION 'image_shuffle_key is %, expected IMMUTABLE (i)', volatility;
  END IF;
  IF NOT is_strict THEN
    RAISE EXCEPTION 'image_shuffle_key is not STRICT';
  END IF;
  IF parallel IS DISTINCT FROM 's' THEN
    RAISE EXCEPTION 'image_shuffle_key is %, expected PARALLEL SAFE (s)', parallel;
  END IF;

  SELECT image_shuffle_key(1) INTO got;
  IF got IS DISTINCT FROM -3664133403169687886 THEN
    RAISE EXCEPTION 'image_shuffle_key(1) is %, expected -3664133403169687886', got;
  END IF;

  SELECT image_shuffle_key(2) INTO got;
  IF got IS DISTINCT FROM -3673630572458483603 THEN
    RAISE EXCEPTION 'image_shuffle_key(2) is %, expected -3673630572458483603', got;
  END IF;

  SELECT image_shuffle_key(42) INTO got;
  IF got IS DISTINCT FROM -6432526491365186678 THEN
    RAISE EXCEPTION 'image_shuffle_key(42) is %, expected -6432526491365186678', got;
  END IF;

  SELECT image_shuffle_key(123456789) INTO got;
  IF got IS DISTINCT FROM 6738200314241419035 THEN
    RAISE EXCEPTION 'image_shuffle_key(123456789) is %, expected 6738200314241419035', got;
  END IF;
END
$$;

-- Walk the whole order a page at a time from a cursor, wrapping once at the
-- end. The first pass reads above the cursor; after the wrap the second reads
-- below it, so the start's Image is not served twice. The walk returns the ids
-- in the order it served them.
CREATE FUNCTION pg_temp.shuffled_walk(
  start_key bigint,
  start_id bigint,
  page_size int
) RETURNS bigint[]
  LANGUAGE plpgsql
AS $$
DECLARE
  cursor_key bigint := start_key;
  cursor_id bigint := start_id;
  walked bigint[] := ARRAY[]::bigint[];
  page bigint[];
  page_count int;
  wrapped boolean := false;
BEGIN
  LOOP
    SELECT array_agg(id ORDER BY image_shuffle_key(id), id)
      INTO page
      FROM (
        SELECT id
          FROM image
         WHERE (image_shuffle_key(id), id) > (cursor_key, cursor_id)
           AND (NOT wrapped
                OR (image_shuffle_key(id), id) < (start_key, start_id))
         ORDER BY image_shuffle_key(id), id
         LIMIT page_size
      ) AS p;

    page_count := coalesce(array_length(page, 1), 0);

    IF page_count = 0 THEN
      EXIT WHEN wrapped;
      wrapped := true;
      cursor_key := '-9223372036854775808'::bigint;
      cursor_id := '-9223372036854775808'::bigint;
      CONTINUE;
    END IF;

    walked := walked || page;
    SELECT image_shuffle_key(id), id
      INTO cursor_key, cursor_id
      FROM image
     WHERE id = page[page_count];
  END LOOP;

  RETURN walked;
END
$$;

-- A start in the middle of the order makes both the pass to the highest key
-- and the wrapped pass to the lowest non-empty, so every Image is served once
-- and only once.
DO $$
DECLARE
  total int;
  start_key bigint;
  walked bigint[];
  again bigint[];
  distinct_walked int;
  sorted_ids bigint[];
BEGIN
  SELECT count(*) INTO total FROM image;
  IF total < 200 THEN
    RAISE EXCEPTION 'the test has % Images, expected a few hundred', total;
  END IF;

  SELECT image_shuffle_key(id) INTO start_key
    FROM image
   ORDER BY image_shuffle_key(id), id
   OFFSET total / 2
   LIMIT 1;

  IF NOT EXISTS (
       SELECT 1 FROM image
        WHERE (image_shuffle_key(id), id) < (start_key, -1)
     ) OR NOT EXISTS (
       SELECT 1 FROM image
        WHERE (image_shuffle_key(id), id) > (start_key, -1)
     ) THEN
    RAISE EXCEPTION 'the chosen start key does not leave Images on both sides';
  END IF;

  walked := pg_temp.shuffled_walk(start_key, -1, 25);

  IF coalesce(array_length(walked, 1), 0) IS DISTINCT FROM total THEN
    RAISE EXCEPTION 'the walk served % Images, expected %',
      coalesce(array_length(walked, 1), 0), total;
  END IF;

  SELECT count(DISTINCT id) INTO distinct_walked
    FROM unnest(walked) AS w(id);
  IF distinct_walked IS DISTINCT FROM total THEN
    RAISE EXCEPTION 'the walk served % distinct Images, expected %',
      distinct_walked, total;
  END IF;

  SELECT array_agg(id ORDER BY id) INTO sorted_ids FROM image;
  IF (SELECT array_agg(id ORDER BY id) FROM unnest(walked) AS w(id))
     IS DISTINCT FROM sorted_ids THEN
    RAISE EXCEPTION 'the walk did not serve every Image exactly once';
  END IF;

  IF walked = sorted_ids THEN
    RAISE EXCEPTION 'the walk served the Images in id order, not shuffled';
  END IF;

  again := pg_temp.shuffled_walk(start_key, -1, 25);
  IF again IS DISTINCT FROM walked THEN
    RAISE EXCEPTION 'two walks from the same start returned different sequences';
  END IF;
END
$$;

-- The page query must read image_shuffle_idx. With sequential scans disabled
-- the only way to serve the order and the LIMIT is the expression index.
SET LOCAL enable_seqscan = off;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE $explain$
    EXPLAIN (FORMAT JSON)
    SELECT id
      FROM image
     WHERE (image_shuffle_key(id), id) > (0::bigint, 0::bigint)
     ORDER BY image_shuffle_key(id), id
     LIMIT 25
  $explain$ INTO plan;

  IF plan::text NOT LIKE '%image_shuffle_idx%' THEN
    RAISE EXCEPTION 'the page query did not use image_shuffle_idx: %', plan;
  END IF;
END
$$;

ROLLBACK;

-- Tests for migrations 0014 and 0015 on the upgraded catalogue.
--
-- The upgrade run has applied 0001–0007, loaded tests/upgrade/fixture.sql,
-- applied 0014 and 0015, and run the deployed Worker's writes. This file walks
-- the Images that catalogue holds in the new fixed order and checks that the
-- expression index built concurrently is valid there.
--
-- Each assertion raises an exception when the upgraded schema does not do what
-- the migrations' headers claim. psql runs with ON_ERROR_STOP=on, so a raise
-- fails the harness. The file runs in one transaction and rolls it back.

BEGIN;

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

DO $$
DECLARE
  valid boolean;
  total int;
  start_key bigint;
  walked bigint[];
  distinct_walked int;
  sorted_ids bigint[];
BEGIN
  SELECT i.indisvalid INTO valid
    FROM pg_index i
    JOIN pg_class c ON c.oid = i.indexrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace
   WHERE n.nspname = 'public'
     AND c.relname = 'image_shuffle_idx';

  IF valid IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'image_shuffle_idx is missing or invalid on the upgraded catalogue (valid = %)',
      valid;
  END IF;

  SELECT count(*) INTO total FROM image;
  IF total < 2 THEN
    RAISE EXCEPTION 'the upgraded catalogue holds % Images, expected more', total;
  END IF;

  SELECT image_shuffle_key(id) INTO start_key
    FROM image
   ORDER BY image_shuffle_key(id), id
   OFFSET total / 2
   LIMIT 1;

  walked := pg_temp.shuffled_walk(start_key, -1, 4);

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
END
$$;

ROLLBACK;

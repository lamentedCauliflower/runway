-- Tests for migrations 0036 and 0037: feed_image_page_idx replaces
-- feed_image_image_collection_idx.
--
-- Each assertion raises an exception when the index is missing, invalid, has
-- other key columns than (image_collection_id, position, image_id) or other
-- stored columns than the ten Rendition columns of an item, or when the index
-- 0037 drops is still there. psql runs with ON_ERROR_STOP=on, so a raise fails
-- the harness. The file runs in one transaction and rolls it back.

BEGIN;

DO $$
DECLARE
  idx pg_index%ROWTYPE;
  keys text;
  stored text;
BEGIN
  SELECT x.* INTO idx
    FROM pg_index x
    JOIN pg_class c ON c.oid = x.indexrelid
   WHERE c.relname = 'feed_image_page_idx'
     AND x.indrelid = 'feed_image'::regclass;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'feed_image_page_idx does not exist on feed_image';
  END IF;
  IF NOT idx.indisvalid THEN
    RAISE EXCEPTION 'feed_image_page_idx is invalid';
  END IF;
  IF idx.indnkeyatts <> 3 THEN
    RAISE EXCEPTION 'feed_image_page_idx has % key columns, expected 3', idx.indnkeyatts;
  END IF;

  SELECT string_agg(a.attname, ', ' ORDER BY k.ord) INTO keys
    FROM unnest(idx.indkey::int2[]) WITH ORDINALITY AS k (attnum, ord)
    JOIN pg_attribute a ON a.attrelid = idx.indrelid AND a.attnum = k.attnum
   WHERE k.ord <= 3;
  IF keys <> 'image_collection_id, position, image_id' THEN
    RAISE EXCEPTION 'feed_image_page_idx keys are %', keys;
  END IF;

  SELECT string_agg(a.attname, ', ' ORDER BY a.attname) INTO stored
    FROM unnest(idx.indkey::int2[]) WITH ORDINALITY AS k (attnum, ord)
    JOIN pg_attribute a ON a.attrelid = idx.indrelid AND a.attnum = k.attnum
   WHERE k.ord > 3;
  IF stored <> 'full_byte_size, full_content_type, full_height, full_sha256, full_width, '
               'thumbnail_byte_size, thumbnail_content_type, thumbnail_height, '
               'thumbnail_sha256, thumbnail_width' THEN
    RAISE EXCEPTION 'feed_image_page_idx stores %', stored;
  END IF;

  IF to_regclass('feed_image_image_collection_idx') IS NOT NULL THEN
    RAISE EXCEPTION 'feed_image_image_collection_idx is still there after 0037';
  END IF;
END
$$;

ROLLBACK;

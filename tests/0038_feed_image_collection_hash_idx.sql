-- Tests for migration 0038: feed_image_collection_hash_idx.
--
-- Each assertion raises an exception when the index is missing, invalid, not a
-- hash index, or not on image_collection_id alone, or when the primary key it
-- sits beside is gone. psql runs with ON_ERROR_STOP=on, so a raise fails the
-- harness. The file runs in one transaction and rolls it back.

BEGIN;

DO $$
DECLARE
  idx pg_index%ROWTYPE;
  method text;
  keys text;
BEGIN
  SELECT x.* INTO idx
    FROM pg_index x
    JOIN pg_class c ON c.oid = x.indexrelid
   WHERE c.relname = 'feed_image_collection_hash_idx'
     AND x.indrelid = 'feed_image_collection'::regclass;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'feed_image_collection_hash_idx does not exist';
  END IF;
  IF NOT idx.indisvalid THEN
    RAISE EXCEPTION 'feed_image_collection_hash_idx is invalid';
  END IF;

  SELECT am.amname INTO method
    FROM pg_class c JOIN pg_am am ON am.oid = c.relam
   WHERE c.oid = idx.indexrelid;
  IF method <> 'hash' THEN
    RAISE EXCEPTION 'feed_image_collection_hash_idx is a % index', method;
  END IF;

  SELECT string_agg(a.attname, ', ' ORDER BY k.ord) INTO keys
    FROM unnest(idx.indkey::int2[]) WITH ORDINALITY AS k (attnum, ord)
    JOIN pg_attribute a ON a.attrelid = idx.indrelid AND a.attnum = k.attnum;
  IF keys <> 'image_collection_id' THEN
    RAISE EXCEPTION 'feed_image_collection_hash_idx is on %', keys;
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint
     WHERE conname = 'feed_image_collection_pkey' AND contype = 'p'
  ) THEN
    RAISE EXCEPTION 'feed_image_collection_pkey is gone';
  END IF;
END
$$;

ROLLBACK;

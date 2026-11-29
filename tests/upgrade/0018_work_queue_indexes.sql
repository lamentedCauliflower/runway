-- Upgrade test for migrations 0018-0020: the queues' counts and failed lists
-- on the upgraded catalogue.
--
-- The fixture in tests/upgrade/fixture.sql is the data the deployed Worker left
-- in 0001-0007's tables. scripts/schema-test.sh applies the remaining
-- migrations, runs scripts/upgrade/worker-writes.sql, and then this file. The
-- Worker's writes have therefore completed firstview Image 9234469's queued
-- download and enqueued 9234469 and 9234472 again, so image_download_work of
-- firstview holds three queued, one running, two done and one failed unit. The
-- other queues are as the fixture left them.
--
-- This file checks that every new index is valid on those rows, and runs the
-- three queries of 0018, 0019 and 0020 over every queue and Source, expecting
-- the fixture's figures. The file runs in one transaction and rolls it back.

BEGIN;

DO $$
DECLARE
  expected text[] := ARRAY[
    'listing_page_work_pending_state_idx',
    'listing_page_work_failed_idx',
    'image_collection_fetch_work_pending_state_idx',
    'image_collection_fetch_work_failed_idx',
    'image_download_work_pending_state_idx',
    'image_download_work_failed_idx'
  ];
  missing text[];
BEGIN
  SELECT array_agg(idx.name) INTO missing
    FROM unnest(expected) AS idx(name)
   WHERE NOT EXISTS (
     SELECT 1
       FROM pg_class c
       JOIN pg_namespace n ON n.oid = c.relnamespace
       JOIN pg_index i ON i.indexrelid = c.oid
      WHERE c.relname = idx.name
        AND n.nspname = current_schema()
        AND c.relkind = 'i'
        AND i.indisvalid
   );
  IF missing IS NOT NULL THEN
    RAISE EXCEPTION 'missing or invalid index(es) on the upgraded catalogue: %', missing;
  END IF;
END
$$;

DO $$
DECLARE
  q record;
  sid smallint;
  got_states text;
  got_failed bigint;
  got_id bigint;
  got_identity text;
  got_attempts int;
  got_error text;
BEGIN
  FOR q IN
    SELECT * FROM (VALUES
      ('listing_page_work', 'url', 'firstview',
       'queued:1,running:1', 1,
       'https://www.firstview.com/city/2', 3, 'discovery timed out'),
      ('listing_page_work', 'url', 'vogue',
       'queued:1,running:1', 1,
       'https://www.vogue.com/designers/chanel', 3, 'HTTP 500'),
      ('image_collection_fetch_work', 'image_collection_ref', 'firstview',
       'queued:1,running:1', 1,
       '58098', 2, 'HTTP 404'),
      ('image_collection_fetch_work', 'image_collection_ref', 'vogue',
       'queued:1,running:1', 1,
       '58099', 2, 'connection reset'),
      ('image_download_work', 'image_ref', 'firstview',
       'queued:3,running:1', 1,
       '9234468', 3, 'download timed out'),
      ('image_download_work', 'image_ref', 'vogue',
       'queued:1,running:1', 1,
       '9234503', 3, 'HTTP 403')
    ) AS t(tbl, identity_col, source_name, pending_states, failed_count,
           failed_identity, failed_attempts, failed_error)
  LOOP
    SELECT id INTO sid FROM source WHERE name = q.source_name;
    IF sid IS NULL THEN
      RAISE EXCEPTION 'the fixture has no Source %', quote_literal(q.source_name);
    END IF;

    EXECUTE format(
      'SELECT string_agg(state::text || '':'' || c, '','' ORDER BY state)'
      '  FROM (SELECT state, count(*) AS c FROM %I'
      '         WHERE source_id = $1 AND state IN (''queued'', ''running'')'
      '         GROUP BY state) s', q.tbl)
      INTO got_states USING sid;
    IF got_states IS DISTINCT FROM q.pending_states THEN
      RAISE EXCEPTION '% of % reads pending counts %, expected %',
        q.source_name, q.tbl, quote_literal(got_states),
        quote_literal(q.pending_states);
    END IF;

    EXECUTE format(
      'SELECT count(*) FROM %I WHERE source_id = $1 AND state = ''failed''', q.tbl)
      INTO got_failed USING sid;
    IF got_failed <> q.failed_count THEN
      RAISE EXCEPTION '% of % reads % failed unit(s), expected %',
        q.source_name, q.tbl, got_failed, q.failed_count;
    END IF;

    EXECUTE format(
      'SELECT id, %I::text, attempts::integer, last_error FROM %I'
      '  WHERE source_id = $1 AND state = ''failed'' AND id < $2'
      '  ORDER BY id DESC LIMIT $3', q.identity_col, q.tbl)
      INTO got_id, got_identity, got_attempts, got_error
      USING sid, 9223372036854775807::bigint, 10;

    IF got_id IS NULL THEN
      RAISE EXCEPTION '% of % has no failed unit to list', q.source_name, q.tbl;
    END IF;
    IF got_identity IS DISTINCT FROM q.failed_identity
       OR got_attempts IS DISTINCT FROM q.failed_attempts
       OR got_error IS DISTINCT FROM q.failed_error THEN
      RAISE EXCEPTION '% of % lists failed unit % with % attempt(s) and error %,'
                      ' expected %, % and %',
        q.source_name, q.tbl, got_identity, got_attempts,
        quote_literal(got_error), quote_literal(q.failed_identity),
        q.failed_attempts, quote_literal(q.failed_error);
    END IF;
  END LOOP;
END
$$;

ROLLBACK;

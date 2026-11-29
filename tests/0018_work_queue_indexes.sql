-- Tests for migrations 0018-0020: work queue counts and failed work without
-- scanning done rows.
--
-- Each queue gets two Sources and queued, running, done and failed units of
-- each, plus two further failed units of queue_a so that the failed list's
-- newest-first keyset has more than one page. The three queries of 0018's
-- header are run over every queue and Source, and under
-- SET LOCAL enable_seqscan = off their plans must use the queue's new index.
-- The file runs in one transaction and rolls it back.

BEGIN;

-- The six indexes exist, as named, and are valid.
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
    RAISE EXCEPTION 'missing or invalid index(es): %', missing;
  END IF;
END
$$;

-- Two Sources, one Designer with a Source Link to each, one Collection linked
-- to both, four Image Collections per Source and four Images per Source: the
-- queues' foreign keys name the Source, the Image Collection and the Image.
INSERT INTO source (name) VALUES ('queue_a'), ('queue_b');

CREATE TEMP TABLE queue_test_sources (name text PRIMARY KEY, id smallint NOT NULL);
INSERT INTO queue_test_sources
SELECT name, id FROM source WHERE name IN ('queue_a', 'queue_b');
CREATE FUNCTION pg_temp.qsid(n text) RETURNS smallint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM queue_test_sources WHERE name = $1 $$;

INSERT INTO designer (name) VALUES ('Queue Index Test');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d CROSS JOIN source s
 WHERE d.name = 'Queue Index Test'
   AND s.name IN ('queue_a', 'queue_b');

INSERT INTO collection (designer_id, season_year, season_term, category, gender)
SELECT id, 2024, 'spring_summer', 'ready_to_wear', 'women'
  FROM designer
 WHERE name = 'Queue Index Test';

INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id
  FROM collection c CROSS JOIN source s
 WHERE c.designer_id = (SELECT id FROM designer WHERE name = 'Queue Index Test')
   AND s.name IN ('queue_a', 'queue_b');

INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
SELECT s.id, 'queue_collection_' || g,
       'https://' || s.name || '.test/collection/' || g,
       c.id, 'runway'
  FROM source s
 CROSS JOIN generate_series(1, 4) g
 CROSS JOIN collection c
 WHERE s.name IN ('queue_a', 'queue_b')
   AND c.designer_id = (SELECT id FROM designer WHERE name = 'Queue Index Test');

INSERT INTO image
     (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
SELECT s.id, s.name || '-' || g,
       'https://' || s.name || '.test/image/' || g || '.jpg',
       'queue_collection_1', g - 1, true, '2026-01-02 03:04:05+00'
  FROM source s CROSS JOIN generate_series(1, 4) g
 WHERE s.name IN ('queue_a', 'queue_b');

-- Each queue: one queued, one running, one done and one failed unit per
-- Source. The failed unit says why, and the running unit holds a live lease.
INSERT INTO listing_page_work
     (source_id, url, order_key, state, attempts, claimed_at,
      lease_expires_at, last_error)
SELECT s.id,
       'https://' || s.name || '.test/listing/' || st.state || '/' || st.order_key,
       st.order_key, st.state::work_state, st.attempts,
       CASE WHEN st.state = 'running' THEN now() - interval '1 minute' END,
       CASE WHEN st.state = 'running' THEN now() + interval '1 hour' END,
       CASE WHEN st.state = 'failed' THEN 'failure_1' END
  FROM source s
 CROSS JOIN (VALUES
   ('queued', 1, 0),
   ('running', 2, 1),
   ('done', 3, 1),
   ('failed', 4, 3)
 ) AS st(state, order_key, attempts)
 WHERE s.name IN ('queue_a', 'queue_b');

INSERT INTO image_collection_fetch_work
     (source_id, image_collection_ref, order_key, state, attempts, claimed_at,
      lease_expires_at, last_error)
SELECT s.id, 'queue_collection_' || st.position, st.order_key,
       st.state::work_state, st.attempts,
       CASE WHEN st.state = 'running' THEN now() - interval '1 minute' END,
       CASE WHEN st.state = 'running' THEN now() + interval '1 hour' END,
       CASE WHEN st.state = 'failed' THEN 'failure_1' END
  FROM source s
 CROSS JOIN (VALUES
   ('queued', 1, 1, 0),
   ('running', 2, 2, 1),
   ('done', 3, 3, 1),
   ('failed', 4, 4, 3)
 ) AS st(state, position, order_key, attempts)
 WHERE s.name IN ('queue_a', 'queue_b');

INSERT INTO image_download_work
     (source_id, image_ref, order_key, state, attempts, claimed_at,
      lease_expires_at, last_error)
SELECT s.id, s.name || '-' || st.position, st.order_key,
       st.state::work_state, st.attempts,
       CASE WHEN st.state = 'running' THEN now() - interval '1 minute' END,
       CASE WHEN st.state = 'running' THEN now() + interval '1 hour' END,
       CASE WHEN st.state = 'failed' THEN 'failure_1' END
  FROM source s
 CROSS JOIN (VALUES
   ('queued', 1, 1, 0),
   ('running', 2, 2, 1),
   ('done', 3, 3, 1),
   ('failed', 4, 4, 3)
 ) AS st(state, position, order_key, attempts)
 WHERE s.name IN ('queue_a', 'queue_b');

-- Two more failed units of queue_a in every queue, newer than the first, so
-- that the failed list needs its keyset for a second page.
INSERT INTO listing_page_work
     (source_id, url, order_key, state, attempts, last_error)
VALUES
  (pg_temp.qsid('queue_a'), 'https://queue_a.test/listing/failed/5', 5,
   'failed', 4, 'failure_2'),
  (pg_temp.qsid('queue_a'), 'https://queue_a.test/listing/failed/6', 6,
   'failed', 5, 'failure_3');

INSERT INTO image_collection_fetch_work
     (source_id, image_collection_ref, order_key, state, attempts, last_error)
VALUES
  (pg_temp.qsid('queue_a'), 'queue_collection_4', 5, 'failed', 4, 'failure_2'),
  (pg_temp.qsid('queue_a'), 'queue_collection_4', 6, 'failed', 5, 'failure_3');

INSERT INTO image_download_work
     (source_id, image_ref, order_key, state, attempts, last_error)
VALUES
  (pg_temp.qsid('queue_a'), 'queue_a-4', 5, 'failed', 4, 'failure_2'),
  (pg_temp.qsid('queue_a'), 'queue_a-4', 6, 'failed', 5, 'failure_3');

ANALYZE listing_page_work;
ANALYZE image_collection_fetch_work;
ANALYZE image_download_work;

-- The three queries over every queue and Source. queue_a has three failed
-- units, queue_b one, and both have one queued and one running unit: the done
-- units are never counted. The failed list returns the newest two first, then
-- its keyset returns the oldest.
DO $$
DECLARE
  q record;
  sid_a smallint := pg_temp.qsid('queue_a');
  sid_b smallint := pg_temp.qsid('queue_b');
  got_states text;
  got_failed bigint;
  got_ids bigint[];
  got_errors text[];
  page_ids bigint[];
  page_errors text[];
BEGIN
  FOR q IN
    SELECT * FROM (VALUES
      ('listing_page_work', 'url'),
      ('image_collection_fetch_work', 'image_collection_ref'),
      ('image_download_work', 'image_ref')
    ) AS t(tbl, identity_col)
  LOOP
    EXECUTE format(
      'SELECT string_agg(state::text || '':'' || c, '','' ORDER BY state)'
      '  FROM (SELECT state, count(*) AS c FROM %I'
      '         WHERE source_id = $1 AND state IN (''queued'', ''running'')'
      '         GROUP BY state) s', q.tbl)
      INTO got_states USING sid_a;
    IF got_states IS DISTINCT FROM 'queued:1,running:1' THEN
      RAISE EXCEPTION 'queue_a % pending counts are %, expected queued:1,running:1',
        q.tbl, quote_literal(got_states);
    END IF;

    EXECUTE format(
      'SELECT string_agg(state::text || '':'' || c, '','' ORDER BY state)'
      '  FROM (SELECT state, count(*) AS c FROM %I'
      '         WHERE source_id = $1 AND state IN (''queued'', ''running'')'
      '         GROUP BY state) s', q.tbl)
      INTO got_states USING sid_b;
    IF got_states IS DISTINCT FROM 'queued:1,running:1' THEN
      RAISE EXCEPTION 'queue_b % pending counts are %, expected queued:1,running:1',
        q.tbl, quote_literal(got_states);
    END IF;

    EXECUTE format(
      'SELECT count(*) FROM %I WHERE source_id = $1 AND state = ''failed''', q.tbl)
      INTO got_failed USING sid_a;
    IF got_failed <> 3 THEN
      RAISE EXCEPTION 'queue_a % failed count is %, expected 3', q.tbl, got_failed;
    END IF;

    EXECUTE format(
      'SELECT count(*) FROM %I WHERE source_id = $1 AND state = ''failed''', q.tbl)
      INTO got_failed USING sid_b;
    IF got_failed <> 1 THEN
      RAISE EXCEPTION 'queue_b % failed count is %, expected 1', q.tbl, got_failed;
    END IF;

    EXECUTE format(
      'SELECT array_agg(id ORDER BY id DESC),'
      '       array_agg(last_error::text ORDER BY id DESC)'
      '  FROM (SELECT id, last_error FROM %I'
      '         WHERE source_id = $1 AND state = ''failed'' AND id < $2'
      '         ORDER BY id DESC LIMIT $3) s', q.tbl)
      INTO got_ids, got_errors
      USING sid_a, 9223372036854775807::bigint, 2;

    IF got_ids IS NULL OR array_length(got_ids, 1) <> 2 THEN
      RAISE EXCEPTION 'queue_a % first failed page has ids %, expected two',
        q.tbl, got_ids;
    END IF;
    IF got_ids[1] <= got_ids[2] THEN
      RAISE EXCEPTION 'queue_a % first failed page ids are %, expected newest first',
        q.tbl, got_ids;
    END IF;
    IF got_errors IS DISTINCT FROM ARRAY['failure_3', 'failure_2']::text[] THEN
      RAISE EXCEPTION 'queue_a % first failed page errors are %, expected failure_3,failure_2',
        q.tbl, got_errors;
    END IF;

    EXECUTE format(
      'SELECT array_agg(id ORDER BY id DESC),'
      '       array_agg(last_error::text ORDER BY id DESC)'
      '  FROM (SELECT id, last_error FROM %I'
      '         WHERE source_id = $1 AND state = ''failed'' AND id < $2'
      '         ORDER BY id DESC LIMIT $3) s', q.tbl)
      INTO page_ids, page_errors
      USING sid_a, got_ids[2], 2;

    IF page_ids IS NULL OR array_length(page_ids, 1) <> 1
       OR page_ids[1] >= got_ids[2] THEN
      RAISE EXCEPTION 'queue_a % second failed page has ids %, expected one older than %',
        q.tbl, page_ids, got_ids[2];
    END IF;
    IF page_errors IS DISTINCT FROM ARRAY['failure_1']::text[] THEN
      RAISE EXCEPTION 'queue_a % second failed page errors are %, expected failure_1',
        q.tbl, page_errors;
    END IF;
  END LOOP;
END
$$;

-- With a sequential scan of each queue disabled, each query uses the new index
-- of its queue: the pending count its pending-state index, and the failed
-- count and list its failed index.
SET LOCAL enable_seqscan = off;

DO $$
DECLARE
  q record;
  sid_a smallint := pg_temp.qsid('queue_a');
  plan json;
BEGIN
  FOR q IN
    SELECT * FROM (VALUES
      ('listing_page_work',
       'listing_page_work_pending_state_idx',
       'listing_page_work_failed_idx',
       'url'),
      ('image_collection_fetch_work',
       'image_collection_fetch_work_pending_state_idx',
       'image_collection_fetch_work_failed_idx',
       'image_collection_ref'),
      ('image_download_work',
       'image_download_work_pending_state_idx',
       'image_download_work_failed_idx',
       'image_ref')
    ) AS t(tbl, pending_idx, failed_idx, identity_col)
  LOOP
    EXECUTE format(
      'EXPLAIN (FORMAT JSON)'
      ' SELECT state, count(*) FROM %I'
      '  WHERE source_id = %s AND state IN (''queued'', ''running'')'
      '  GROUP BY state', q.tbl, sid_a)
      INTO plan;
    IF plan::text NOT LIKE '%' || q.pending_idx || '%' THEN
      RAISE EXCEPTION 'the pending count on % does not use %: %',
        q.tbl, q.pending_idx, plan::text;
    END IF;

    EXECUTE format(
      'EXPLAIN (FORMAT JSON)'
      ' SELECT count(*) FROM %I'
      '  WHERE source_id = %s AND state = ''failed''', q.tbl, sid_a)
      INTO plan;
    IF plan::text NOT LIKE '%' || q.failed_idx || '%' THEN
      RAISE EXCEPTION 'the failed count on % does not use %: %',
        q.tbl, q.failed_idx, plan::text;
    END IF;

    EXECUTE format(
      'EXPLAIN (FORMAT JSON)'
      ' SELECT id, %I, attempts, last_error FROM %I'
      '  WHERE source_id = %s AND state = ''failed'' AND id < %s'
      '  ORDER BY id DESC LIMIT 2', q.identity_col, q.tbl, sid_a,
      9223372036854775807::bigint)
      INTO plan;
    IF plan::text NOT LIKE '%' || q.failed_idx || '%' THEN
      RAISE EXCEPTION 'the failed list on % does not use %: %',
        q.tbl, q.failed_idx, plan::text;
    END IF;
  END LOOP;
END
$$;

ROLLBACK;

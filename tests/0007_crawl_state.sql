-- Tests for migration 0007: the Worker's work queues and listing walks.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.
--
-- The concurrency case is the exception: two claims must run in two sessions
-- that see each other's committed rows, so it uses dblink and session a
-- commits its fixture. It removes that fixture before it disconnects, and the
-- file's own transaction still rolls back; only what the two dblink sessions
-- commit is ever visible outside this file.

BEGIN;

CREATE EXTENSION IF NOT EXISTS dblink;

-- The claim query the migration's header documents. Both sessions run it in
-- their own transaction, and session a's FOR UPDATE holds its rows, so
-- session b skips them with SKIP LOCKED. A dblink session connects through the
-- server's own socket and port, not libpq's defaults: devenv's Postgres runs
-- its socket outside /run/postgresql and on an allocated port.
CREATE FUNCTION pg_temp.session(cname text) RETURNS void
  LANGUAGE sql
AS $$
  SELECT dblink_connect(cname,
    format('host=%s port=%s dbname=%s user=%s',
           quote_literal(current_setting('unix_socket_directories')),
           quote_literal(current_setting('port')),
           quote_literal(current_database()),
           quote_literal(current_user)))
$$;
SELECT pg_temp.session('a');
SELECT pg_temp.session('b');

-- Session a installs ten pending units of work, order keys 10 to 100, and
-- commits them so that session b can see them. It first removes any fixture a
-- previous, interrupted run left behind.
SELECT dblink_exec('a', $fixture$
  DELETE FROM listing_page_work
   WHERE source_id IN (SELECT id FROM source WHERE name = 'concurrency');
  DELETE FROM source WHERE name = 'concurrency';

  INSERT INTO source (name) VALUES ('concurrency');
  INSERT INTO listing_page_work (source_id, url, order_key)
  SELECT s.id, 'https://example.test/listing/' || g, g * 10
    FROM source s, generate_series(1, 10) g
   WHERE s.name = 'concurrency';
$fixture$);

SELECT dblink_exec('a', 'BEGIN');
SELECT dblink_exec('b', 'BEGIN');

CREATE TEMP TABLE claims (session text, id bigint, order_key bigint);

INSERT INTO claims
SELECT 'a', *
  FROM dblink('a', $claim$
    SELECT id, order_key
      FROM listing_page_work
     WHERE state IN ('queued', 'running')
       AND ((state = 'queued'  AND not_before       <= now())
         OR (state = 'running' AND lease_expires_at <= now()))
     ORDER BY order_key, id
     LIMIT 5
     FOR UPDATE SKIP LOCKED
  $claim$) AS t(id bigint, order_key bigint);

INSERT INTO claims
SELECT 'b', *
  FROM dblink('b', $claim$
    SELECT id, order_key
      FROM listing_page_work
     WHERE state IN ('queued', 'running')
       AND ((state = 'queued'  AND not_before       <= now())
         OR (state = 'running' AND lease_expires_at <= now()))
     ORDER BY order_key, id
     LIMIT 5
     FOR UPDATE SKIP LOCKED
  $claim$) AS t(id bigint, order_key bigint);

-- The two claims never share a unit, and together they take the first ten in
-- order-key order: session a the first five, session b the next five.
DO $$
DECLARE
  keys_a bigint[];
  keys_b bigint[];
  shared int;
  claimed int;
BEGIN
  SELECT array_agg(order_key ORDER BY order_key) INTO keys_a
    FROM claims WHERE session = 'a';
  SELECT array_agg(order_key ORDER BY order_key) INTO keys_b
    FROM claims WHERE session = 'b';

  IF keys_a IS DISTINCT FROM ARRAY[10, 20, 30, 40, 50]::bigint[] THEN
    RAISE EXCEPTION 'session a claimed order keys %, expected {10,20,30,40,50}', keys_a;
  END IF;
  IF keys_b IS DISTINCT FROM ARRAY[60, 70, 80, 90, 100]::bigint[] THEN
    RAISE EXCEPTION 'session b claimed order keys %, expected {60,70,80,90,100}', keys_b;
  END IF;

  SELECT count(*) INTO shared
    FROM (SELECT id FROM claims WHERE session = 'a'
          INTERSECT
          SELECT id FROM claims WHERE session = 'b') shared_ids;
  IF shared <> 0 THEN
    RAISE EXCEPTION 'the two sessions claimed % unit(s) in common, expected none', shared;
  END IF;

  SELECT count(DISTINCT id) INTO claimed FROM claims;
  IF claimed <> 10 THEN
    RAISE EXCEPTION 'the two sessions claimed % distinct units over ten rows, expected 10', claimed;
  END IF;
END
$$;

-- Release the leases and remove the fixture again, in the sessions that made
-- it. The fixture was committed, so the harness's rollback does not remove it.
SELECT dblink_exec('a', 'ROLLBACK');
SELECT dblink_exec('b', 'ROLLBACK');
SELECT dblink_exec('a', $cleanup$
  DELETE FROM listing_page_work
   WHERE source_id = (SELECT id FROM source WHERE name = 'concurrency');
  DELETE FROM source WHERE name = 'concurrency';
$cleanup$);
SELECT dblink_disconnect('a');
SELECT dblink_disconnect('b');

-- One Source, one Designer and one Collection, an Image Collection of it and
-- one Image: the queues name the Source, the Image Collection and the Image.
INSERT INTO source (name) VALUES ('firstview');
INSERT INTO designer (name) VALUES ('Chanel');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s
 WHERE s.name = 'firstview';

CREATE TEMP TABLE fixture_ids (label text PRIMARY KEY, id bigint);
INSERT INTO fixture_ids SELECT 'source', id FROM source WHERE name = 'firstview';
CREATE FUNCTION pg_temp.fid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM fixture_ids WHERE label = $1 $$;

WITH c AS (
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT id, 2024, 'spring_summer', 'ready_to_wear', 'women'
    FROM designer WHERE name = 'Chanel'
  RETURNING id
)
INSERT INTO fixture_ids SELECT 'collection', id FROM c;

INSERT INTO collection_source_link (collection_id, source_id)
SELECT pg_temp.fid('collection'), id FROM source WHERE name = 'firstview';

INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
SELECT s.id, '58096', 'https://example.test/collection_images.php?id=58096',
       pg_temp.fid('collection'), 'runway'
  FROM source s
 WHERE s.name = 'firstview';

INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
SELECT s.id, '9234467', 'https://example.test/files/9234467.jpg', '58096', 0,
       '2026-01-02 03:04:05+00'
  FROM source s
 WHERE s.name = 'firstview';

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- that refused it. An empty constraint name is how the enum's own type check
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

-- The defaults of a unit the Worker enqueues without saying more: queued, no
-- attempts, no lease, no error, and claimable now.
INSERT INTO listing_page_work (source_id, url, order_key)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/claimable', 100);

DO $$
DECLARE
  got_state work_state;
  got_attempts int;
  got_claimed timestamptz;
  got_lease timestamptz;
  got_error text;
  got_not_before timestamptz;
BEGIN
  SELECT state, attempts, claimed_at, lease_expires_at, last_error, not_before
    INTO got_state, got_attempts, got_claimed, got_lease, got_error, got_not_before
    FROM listing_page_work
   WHERE url = 'https://example.test/listing/claimable';

  IF got_state IS DISTINCT FROM 'queued' THEN
    RAISE EXCEPTION 'a new unit reads state %, expected queued', got_state;
  END IF;
  IF got_attempts IS DISTINCT FROM 0 THEN
    RAISE EXCEPTION 'a new unit reads attempts %, expected 0', got_attempts;
  END IF;
  IF got_claimed IS NOT NULL OR got_lease IS NOT NULL THEN
    RAISE EXCEPTION 'a new unit reads claimed_at % and lease_expires_at %, expected both NULL',
      got_claimed, got_lease;
  END IF;
  IF got_error IS NOT NULL THEN
    RAISE EXCEPTION 'a new unit reads last_error %, expected NULL', quote_literal(got_error);
  END IF;
  IF got_not_before IS NULL OR got_not_before > now() THEN
    RAISE EXCEPTION 'a new unit reads not_before %, expected a time not after now()', got_not_before;
  END IF;
END
$$;

-- The claim's other cases: a queued unit before its not_before, a running unit
-- with a live lease, done and failed units, and a queued unit at order key 160.
INSERT INTO listing_page_work (source_id, url, order_key, not_before)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/future', 110,
        now() + interval '1 hour');

INSERT INTO listing_page_work
  (source_id, url, order_key, state, claimed_at, lease_expires_at)
VALUES
  (pg_temp.fid('source'), 'https://example.test/listing/expired-lease', 120,
   'running', now() - interval '2 hours', now() - interval '1 hour'),
  (pg_temp.fid('source'), 'https://example.test/listing/live-lease', 130,
   'running', now() - interval '1 minute', now() + interval '1 hour');

INSERT INTO listing_page_work (source_id, url, order_key, state)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/done', 140, 'done');

INSERT INTO listing_page_work (source_id, url, order_key, state, last_error)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/failed', 150,
        'failed', 'discovery timed out');

INSERT INTO listing_page_work (source_id, url, order_key)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/later', 160);

DO $$
DECLARE
  got bigint[];
BEGIN
  SELECT array_agg(order_key ORDER BY order_key) INTO got
    FROM (
      SELECT order_key
        FROM listing_page_work
       WHERE state IN ('queued', 'running')
         AND ((state = 'queued'  AND not_before       <= now())
           OR (state = 'running' AND lease_expires_at <= now()))
       ORDER BY order_key, id
       LIMIT 100
       FOR UPDATE SKIP LOCKED
    ) claimable;

  -- 100 and 160 are queued and due; 120 is running with an expired lease and
  -- is claimed again. 110 is queued too early, 130's lease is still live, and
  -- 140 and 150 are final.
  IF got IS DISTINCT FROM ARRAY[100, 120, 160]::bigint[] THEN
    RAISE EXCEPTION 'the claim took order keys %, expected {100,120,160}', got;
  END IF;
END
$$;

-- The CHECKs that tie a state to its lease and its error.
SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work (source_id, url, order_key, state)'
         ' VALUES (%s, %L, 200, %L)',
         pg_temp.fid('source'), 'https://example.test/listing/running-no-lease', 'running'),
  '23514', 'listing_page_work_claimed_state_check');

SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work'
         ' (source_id, url, order_key, claimed_at, lease_expires_at)'
         ' VALUES (%s, %L, 210, now(), now() + interval %L)',
         pg_temp.fid('source'), 'https://example.test/listing/queued-with-lease', '1 hour'),
  '23514', 'listing_page_work_claimed_state_check');

SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work'
         ' (source_id, url, order_key, lease_expires_at)'
         ' VALUES (%s, %L, 220, now() + interval %L)',
         pg_temp.fid('source'), 'https://example.test/listing/lease-without-claim', '1 hour'),
  '23514', 'listing_page_work_lease_pair_check');

SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work'
         ' (source_id, url, order_key, state, claimed_at, lease_expires_at)'
         ' VALUES (%s, %L, 230, %L, now(), now() - interval %L)',
         pg_temp.fid('source'), 'https://example.test/listing/lease-before-claim',
         'running', '1 hour'),
  '23514', 'listing_page_work_lease_after_claim_check');

SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work (source_id, url, order_key, state)'
         ' VALUES (%s, %L, 240, %L)',
         pg_temp.fid('source'), 'https://example.test/listing/failed-no-error', 'failed'),
  '23514', 'listing_page_work_failed_error_check');

-- The domains refuse a negative attempt count and an empty error.
SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work (source_id, url, order_key, attempts)'
         ' VALUES (%s, %L, 250, -1)',
         pg_temp.fid('source'), 'https://example.test/listing/negative-attempts'),
  '23514', 'attempt_count_non_negative');

SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work (source_id, url, order_key, last_error)'
         ' VALUES (%s, %L, 260, %L)',
         pg_temp.fid('source'), 'https://example.test/listing/empty-error', ''),
  '23514', 'error_text_not_empty');

-- A state outside the enum is refused.
SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work (source_id, url, order_key, state)'
         ' VALUES (%s, %L, 270, %L)',
         pg_temp.fid('source'), 'https://example.test/listing/bad-state', 'paused'),
  '22P02', '');

-- A failed unit with its error, and a running unit with a live lease, are what
-- the CHECKs require: both are accepted. The running one has attempts too.
INSERT INTO listing_page_work
  (source_id, url, order_key, state, attempts, last_error)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/failed-with-error', 280,
        'failed', 3, 'connection reset');

INSERT INTO listing_page_work
  (source_id, url, order_key, state, attempts, claimed_at, lease_expires_at)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/running-with-lease', 290,
        'running', 1, now(), now() + interval '15 minutes');

-- A second pending unit of one identity is refused by the partial unique index,
-- and ON CONFLICT with the same predicate makes it a no-op instead.
INSERT INTO listing_page_work (source_id, url, order_key)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/identity', 300);

SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work (source_id, url, order_key)'
         ' VALUES (%s, %L, 301)',
         pg_temp.fid('source'), 'https://example.test/listing/identity'),
  '23505', 'listing_page_work_pending_key');

INSERT INTO listing_page_work (source_id, url, order_key)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/identity', 301)
ON CONFLICT (source_id, url) WHERE state IN ('queued', 'running') DO NOTHING;

DO $$
DECLARE
  found int;
  got_order bigint;
BEGIN
  SELECT count(*), min(order_key) INTO found, got_order
    FROM listing_page_work
   WHERE url = 'https://example.test/listing/identity';
  IF found <> 1 OR got_order IS DISTINCT FROM 300 THEN
    RAISE EXCEPTION 'the conflicting enqueue left % row(s) at order key %, expected one at 300',
      found, got_order;
  END IF;
END
$$;

-- A done unit is no longer pending, so its identity may be enqueued again.
UPDATE listing_page_work
   SET state = 'done'
 WHERE source_id = pg_temp.fid('source')
   AND url = 'https://example.test/listing/identity';

INSERT INTO listing_page_work (source_id, url, order_key)
VALUES (pg_temp.fid('source'), 'https://example.test/listing/identity', 302);

DO $$
DECLARE
  found int;
  pending int;
BEGIN
  SELECT count(*), count(*) FILTER (WHERE state IN ('queued', 'running'))
    INTO found, pending
    FROM listing_page_work
   WHERE url = 'https://example.test/listing/identity';
  IF found <> 2 OR pending <> 1 THEN
    RAISE EXCEPTION 'after the done unit and its re-enqueue there are % rows and % pending, expected 2 and 1',
      found, pending;
  END IF;
END
$$;

-- A running unit is still pending: its identity cannot be enqueued again.
UPDATE listing_page_work
   SET state = 'running', claimed_at = now(), lease_expires_at = now() + interval '1 hour'
 WHERE source_id = pg_temp.fid('source')
   AND url = 'https://example.test/listing/identity'
   AND state = 'queued';

SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work (source_id, url, order_key)'
         ' VALUES (%s, %L, 303)',
         pg_temp.fid('source'), 'https://example.test/listing/identity'),
  '23505', 'listing_page_work_pending_key');

-- Work naming a Source that does not exist is refused.
SELECT pg_temp.refused(
  format('INSERT INTO listing_page_work (source_id, url, order_key)'
         ' VALUES (32767, %L, 310)', 'https://example.test/listing/no-source'),
  '23503', 'listing_page_work_source_id_fkey');

-- The Image Collection fetch queue: its identity is the Image Collection's
-- (source_id, ref) key, so the same pending fetch is refused, ON CONFLICT is a
-- no-op, and a fetch of an Image Collection that does not exist is refused.
INSERT INTO image_collection_fetch_work (source_id, image_collection_ref, order_key)
VALUES (pg_temp.fid('source'), '58096', 400);

SELECT pg_temp.refused(
  format('INSERT INTO image_collection_fetch_work'
         ' (source_id, image_collection_ref, order_key) VALUES (%s, %L, 401)',
         pg_temp.fid('source'), '58096'),
  '23505', 'image_collection_fetch_work_pending_key');

INSERT INTO image_collection_fetch_work (source_id, image_collection_ref, order_key)
VALUES (pg_temp.fid('source'), '58096', 401)
ON CONFLICT (source_id, image_collection_ref) WHERE state IN ('queued', 'running') DO NOTHING;

DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found FROM image_collection_fetch_work;
  IF found <> 1 THEN
    RAISE EXCEPTION 'the conflicting Image Collection enqueue left % rows, expected 1', found;
  END IF;
END
$$;

SELECT pg_temp.refused(
  format('INSERT INTO image_collection_fetch_work'
         ' (source_id, image_collection_ref, order_key) VALUES (%s, %L, 402)',
         pg_temp.fid('source'), '99999'),
  '23503', 'image_collection_fetch_work_image_collection_ref_fkey');

-- The Image download queue: the same, through the Image's (source_id, ref) key.
INSERT INTO image_download_work (source_id, image_ref, order_key)
VALUES (pg_temp.fid('source'), '9234467', 500);

SELECT pg_temp.refused(
  format('INSERT INTO image_download_work (source_id, image_ref, order_key)'
         ' VALUES (%s, %L, 501)',
         pg_temp.fid('source'), '9234467'),
  '23505', 'image_download_work_pending_key');

INSERT INTO image_download_work (source_id, image_ref, order_key)
VALUES (pg_temp.fid('source'), '9234467', 501)
ON CONFLICT (source_id, image_ref) WHERE state IN ('queued', 'running') DO NOTHING;

DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found FROM image_download_work;
  IF found <> 1 THEN
    RAISE EXCEPTION 'the conflicting Image enqueue left % rows, expected 1', found;
  END IF;
END
$$;

SELECT pg_temp.refused(
  format('INSERT INTO image_download_work (source_id, image_ref, order_key)'
         ' VALUES (%s, %L, 502)',
         pg_temp.fid('source'), '9999999'),
  '23503', 'image_download_work_image_ref_fkey');

-- A listing walk: one row per listing, updated by upsert, and a listing never
-- walked has none.
INSERT INTO source_listing_walk (source_id, listing, completed_at)
VALUES (pg_temp.fid('source'), 'women', '2026-01-01 00:00:00+00');

DO $$
DECLARE
  found int;
  got timestamptz;
BEGIN
  SELECT count(*), min(completed_at) INTO found, got
    FROM source_listing_walk
   WHERE source_id = pg_temp.fid('source') AND listing = 'women';
  IF found <> 1 OR got IS DISTINCT FROM '2026-01-01 00:00:00+00'::timestamptz THEN
    RAISE EXCEPTION 'the walk left % row(s) at %, expected one at 2026-01-01 00:00:00+00',
      found, got;
  END IF;
END
$$;

SELECT pg_temp.refused(
  format('INSERT INTO source_listing_walk (source_id, listing, completed_at)'
         ' VALUES (%s, %L, now())',
         pg_temp.fid('source'), 'women'),
  '23505', 'source_listing_walk_pkey');

INSERT INTO source_listing_walk (source_id, listing, completed_at)
VALUES (pg_temp.fid('source'), 'women', '2026-02-02 00:00:00+00')
ON CONFLICT (source_id, listing)
DO UPDATE SET completed_at = excluded.completed_at;

DO $$
DECLARE
  found int;
  got timestamptz;
BEGIN
  SELECT count(*), min(completed_at) INTO found, got
    FROM source_listing_walk
   WHERE source_id = pg_temp.fid('source') AND listing = 'women';
  IF found <> 1 OR got IS DISTINCT FROM '2026-02-02 00:00:00+00'::timestamptz THEN
    RAISE EXCEPTION 'the upsert left % row(s) at %, expected one at 2026-02-02 00:00:00+00',
      found, got;
  END IF;
END
$$;

-- The listing_key domain: one to 200 non-whitespace characters.
SELECT pg_temp.refused(
  format('INSERT INTO source_listing_walk (source_id, listing, completed_at)'
         ' VALUES (%s, %L, now())', pg_temp.fid('source'), ''),
  '23514', 'listing_key_format');

SELECT pg_temp.refused(
  format('INSERT INTO source_listing_walk (source_id, listing, completed_at)'
         ' VALUES (%s, %L, now())', pg_temp.fid('source'), 'wo men'),
  '23514', 'listing_key_format');

SELECT pg_temp.refused(
  format('INSERT INTO source_listing_walk (source_id, listing, completed_at)'
         ' VALUES (%s, %L, now())', pg_temp.fid('source'), E'wo\tmen'),
  '23514', 'listing_key_format');

SELECT pg_temp.refused(
  format('INSERT INTO source_listing_walk (source_id, listing, completed_at)'
         ' VALUES (%s, %L, now())', pg_temp.fid('source'), repeat('a', 201)),
  '23514', 'listing_key_format');

INSERT INTO source_listing_walk (source_id, listing, completed_at)
VALUES
  (pg_temp.fid('source'), 'city:1', '2026-03-03 00:00:00+00'),
  (pg_temp.fid('source'), repeat('a', 200), '2026-03-03 00:00:00+00');

SELECT pg_temp.refused(
  format('INSERT INTO source_listing_walk (source_id, listing, completed_at)'
         ' VALUES (32767, %L, now())', 'men'),
  '23503', 'source_listing_walk_source_id_fkey');

-- The claim at scale: one million rows in the queue table, and the claim still
-- reads the claim index in order, under LockRows, with no Sort.
--
-- The load runs with the table unlogged for this transaction only: the
-- Workspace's Postgres volume writes slowly, and one million logged rows would
-- spend minutes in WAL. ALTER TABLE is transactional, the rows, indexes and
-- plan are the ones the logged table has, and ROLLBACK restores the table.
-- 0023's audit target references listing_page_work, so it is made unlogged too
-- for this transaction; ROLLBACK restores both.
ALTER TABLE admin_action_listing_page_work SET UNLOGGED;
ALTER TABLE listing_page_work SET UNLOGGED;

INSERT INTO listing_page_work (source_id, url, order_key)
SELECT s.id, 'http://' || g, 1000000 + g
  FROM source s, generate_series(1, 1000000) g
 WHERE s.name = 'firstview';

ANALYZE listing_page_work;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON)'
          ' SELECT id FROM listing_page_work'
          '  WHERE state IN (''queued'', ''running'')'
          '    AND ((state = ''queued''  AND not_before       <= now())'
          '      OR (state = ''running'' AND lease_expires_at <= now()))'
          '  ORDER BY order_key, id'
          '  LIMIT 10'
          '  FOR UPDATE SKIP LOCKED' INTO plan;

  IF plan::text NOT LIKE '%"Node Type": "Index Scan"%' THEN
    RAISE EXCEPTION 'the claim at one million rows is not an Index Scan: %', plan::text;
  END IF;
  IF plan::text NOT LIKE '%listing_page_work_claim_idx%' THEN
    RAISE EXCEPTION 'the claim at one million rows did not use listing_page_work_claim_idx: %',
      plan::text;
  END IF;
  IF plan::text NOT LIKE '%"Node Type": "LockRows"%' THEN
    RAISE EXCEPTION 'the claim at one million rows is not under LockRows: %', plan::text;
  END IF;
  IF plan::text ~ '"Node Type": "Sort"' THEN
    RAISE EXCEPTION 'the claim at one million rows needed a Sort: %', plan::text;
  END IF;
END
$$;

ROLLBACK;

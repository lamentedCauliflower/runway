-- Tests for migration 0010: Worker Heartbeats and their Storage Budgets.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

INSERT INTO source (name) VALUES ('firstview');

CREATE TEMP TABLE heartbeat_ids (label text PRIMARY KEY, instance_id uuid NOT NULL);
INSERT INTO heartbeat_ids VALUES
  ('worker', '00000000-0000-4000-8000-000000000010'),
  ('restricted', '00000000-0000-4000-8000-000000000013');
CREATE FUNCTION pg_temp.hid(label text) RETURNS uuid
  LANGUAGE sql STABLE
AS $$ SELECT instance_id FROM heartbeat_ids WHERE label = $1 $$;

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

-- One Worker's full report, every figure named as Progress::log names it, and
-- the Storage Budget that instance applies.
INSERT INTO worker_heartbeat (
  instance_id, source_id, started_at, reported_at, state, concurrency,
  image_collections_discovered, image_collections_fetched, images_stored,
  stored_bytes, listing_pages_queued, listing_pages_failed,
  image_collection_fetches_queued, image_collection_fetches_failed,
  image_downloads_queued, image_downloads_failed
)
SELECT pg_temp.hid('worker'), s.id,
       '2026-01-01 00:00:00+00', '2026-01-01 00:00:05+00', 'discovering', 4,
       10, 2, 100, 123456, 7, 1, 6, 0, 20, 2
  FROM source s
 WHERE s.name = 'firstview';

INSERT INTO worker_heartbeat_budget (instance_id, budget)
VALUES (pg_temp.hid('worker'), 1000000);

DO $$
DECLARE
  found int;
  got_state worker_state;
  got_concurrency bigint;
  got_budget bigint;
BEGIN
  SELECT count(*), min(state), min(concurrency)
    INTO found, got_state, got_concurrency
    FROM worker_heartbeat
   WHERE instance_id = pg_temp.hid('worker');
  IF found <> 1 OR got_state IS DISTINCT FROM 'discovering'
     OR got_concurrency IS DISTINCT FROM 4 THEN
    RAISE EXCEPTION 'the Worker report left % row(s) in state % with concurrency %,'
                    ' expected one discovering row with concurrency 4',
      found, got_state, got_concurrency;
  END IF;

  SELECT budget INTO got_budget
    FROM worker_heartbeat_budget
   WHERE instance_id = pg_temp.hid('worker');
  IF got_budget IS DISTINCT FROM 1000000 THEN
    RAISE EXCEPTION 'the Storage Budget reads %, expected 1000000', got_budget;
  END IF;
END
$$;

-- A figure and a Storage Budget cannot be negative. The budget domain accepts
-- zero, because RUNWAY_STORAGE_BUDGET=0 is a valid, exhausted budget.
SELECT pg_temp.refused(
  format('INSERT INTO worker_heartbeat'
         ' (instance_id, source_id, started_at, reported_at, state, concurrency,'
         '  image_collections_discovered, image_collections_fetched, images_stored,'
         '  stored_bytes, listing_pages_queued, listing_pages_failed,'
         '  image_collection_fetches_queued, image_collection_fetches_failed,'
         '  image_downloads_queued, image_downloads_failed)'
         ' SELECT %L::uuid, id, now(), now(), %L, 1,'
         '        0, 0, 0, -1, 0, 0, 0, 0, 0, 0'
         '   FROM source WHERE name = %L',
         '00000000-0000-4000-8000-000000000011', 'starting', 'firstview'),
  '23514', 'tally_non_negative');

SELECT pg_temp.refused(
  format('INSERT INTO worker_heartbeat_budget (instance_id, budget)'
         ' VALUES (%L::uuid, -1)', pg_temp.hid('worker')),
  '23514', 'byte_budget_non_negative');

-- A report cannot predate the start it reports on.
SELECT pg_temp.refused(
  format('INSERT INTO worker_heartbeat'
         ' (instance_id, source_id, started_at, reported_at, state, concurrency,'
         '  image_collections_discovered, image_collections_fetched, images_stored,'
         '  stored_bytes, listing_pages_queued, listing_pages_failed,'
         '  image_collection_fetches_queued, image_collection_fetches_failed,'
         '  image_downloads_queued, image_downloads_failed)'
         ' SELECT %L::uuid, id, %L, %L, %L, 1,'
         '        0, 0, 0, 0, 0, 0, 0, 0, 0, 0'
         '   FROM source WHERE name = %L',
         '00000000-0000-4000-8000-000000000012',
         '2026-01-02 00:00:05+00', '2026-01-02 00:00:00+00', 'starting', 'firstview'),
  '23514', 'worker_heartbeat_reported_after_start');

-- A state outside the enumerated phases is refused; the empty constraint name
-- is the enum's own type check.
SELECT pg_temp.refused(
  format('INSERT INTO worker_heartbeat'
         ' (instance_id, source_id, started_at, reported_at, state, concurrency,'
         '  image_collections_discovered, image_collections_fetched, images_stored,'
         '  stored_bytes, listing_pages_queued, listing_pages_failed,'
         '  image_collection_fetches_queued, image_collection_fetches_failed,'
         '  image_downloads_queued, image_downloads_failed)'
         ' SELECT %L::uuid, id, now(), now(), %L, 1,'
         '        0, 0, 0, 0, 0, 0, 0, 0, 0, 0'
         '   FROM source WHERE name = %L',
         '00000000-0000-4000-8000-000000000014', 'sleeping', 'firstview'),
  '22P02', '');

-- One instance has one row: a second report for the same instance is refused.
SELECT pg_temp.refused(
  format('INSERT INTO worker_heartbeat'
         ' (instance_id, source_id, started_at, reported_at, state, concurrency,'
         '  image_collections_discovered, image_collections_fetched, images_stored,'
         '  stored_bytes, listing_pages_queued, listing_pages_failed,'
         '  image_collection_fetches_queued, image_collection_fetches_failed,'
         '  image_downloads_queued, image_downloads_failed)'
         ' SELECT %L::uuid, id, now(), now(), %L, 1,'
         '        0, 0, 0, 0, 0, 0, 0, 0, 0, 0'
         '   FROM source WHERE name = %L',
         pg_temp.hid('worker'), 'starting', 'firstview'),
  '23505', 'worker_heartbeat_pkey');

-- A Heartbeat must name an existing Source, and that Source cannot be deleted
-- while a Heartbeat still names it.
SELECT pg_temp.refused(
  format('INSERT INTO worker_heartbeat'
         ' (instance_id, source_id, started_at, reported_at, state, concurrency,'
         '  image_collections_discovered, image_collections_fetched, images_stored,'
         '  stored_bytes, listing_pages_queued, listing_pages_failed,'
         '  image_collection_fetches_queued, image_collection_fetches_failed,'
         '  image_downloads_queued, image_downloads_failed)'
         ' VALUES (%L::uuid, 32767, now(), now(), %L, 1,'
         '         0, 0, 0, 0, 0, 0, 0, 0, 0, 0)',
         '00000000-0000-4000-8000-000000000015', 'starting'),
  '23503', 'worker_heartbeat_source_id_fkey');

INSERT INTO source (name) VALUES ('heartbeat-restricted');
INSERT INTO worker_heartbeat (
  instance_id, source_id, started_at, reported_at, state, concurrency,
  image_collections_discovered, image_collections_fetched, images_stored,
  stored_bytes, listing_pages_queued, listing_pages_failed,
  image_collection_fetches_queued, image_collection_fetches_failed,
  image_downloads_queued, image_downloads_failed
)
SELECT pg_temp.hid('restricted'), s.id, now(), now(), 'starting', 1,
       0, 0, 0, 0, 0, 0, 0, 0, 0, 0
  FROM source s
 WHERE s.name = 'heartbeat-restricted';

-- Zero is a valid, exhausted Storage Budget.
INSERT INTO worker_heartbeat_budget (instance_id, budget)
VALUES (pg_temp.hid('restricted'), 0);

SELECT pg_temp.refused(
  $sql$DELETE FROM source WHERE name = 'heartbeat-restricted'$sql$,
  '23001', 'worker_heartbeat_source_id_fkey');

-- A budget names an existing instance.
SELECT pg_temp.refused(
  format('INSERT INTO worker_heartbeat_budget (instance_id, budget)'
         ' VALUES (%L::uuid, 100)', '00000000-0000-4000-8000-000000000016'),
  '23503', 'worker_heartbeat_budget_instance_id_fkey');

-- The Worker's report every few seconds is an upsert of its own row. It moves
-- the figures and the state forward, keeps the start and its Source, and leaves
-- one row.
INSERT INTO worker_heartbeat (
  instance_id, source_id, started_at, reported_at, state, concurrency,
  image_collections_discovered, image_collections_fetched, images_stored,
  stored_bytes, listing_pages_queued, listing_pages_failed,
  image_collection_fetches_queued, image_collection_fetches_failed,
  image_downloads_queued, image_downloads_failed
)
SELECT pg_temp.hid('worker'), s.id,
       '2026-01-01 00:00:00+00', '2026-01-01 00:00:30+00', 'fetching', 8,
       11, 3, 120, 234567, 8, 1, 6, 0, 18, 2
  FROM source s
 WHERE s.name = 'firstview'
ON CONFLICT (instance_id) DO UPDATE
   SET reported_at = excluded.reported_at,
       state = excluded.state,
       concurrency = excluded.concurrency,
       image_collections_discovered = excluded.image_collections_discovered,
       image_collections_fetched = excluded.image_collections_fetched,
       images_stored = excluded.images_stored,
       stored_bytes = excluded.stored_bytes,
       listing_pages_queued = excluded.listing_pages_queued,
       listing_pages_failed = excluded.listing_pages_failed,
       image_collection_fetches_queued = excluded.image_collection_fetches_queued,
       image_collection_fetches_failed = excluded.image_collection_fetches_failed,
       image_downloads_queued = excluded.image_downloads_queued,
       image_downloads_failed = excluded.image_downloads_failed;

DO $$
DECLARE
  found int;
  got_state worker_state;
  got_reported timestamptz;
  got_started timestamptz;
  got_stored bigint;
  got_budget bigint;
BEGIN
  SELECT count(*), min(state), min(reported_at), min(started_at), min(stored_bytes)
    INTO found, got_state, got_reported, got_started, got_stored
    FROM worker_heartbeat
   WHERE instance_id = pg_temp.hid('worker');
  IF found <> 1 THEN
    RAISE EXCEPTION 'the upsert left % rows for one instance, expected 1', found;
  END IF;
  IF got_state IS DISTINCT FROM 'fetching'
     OR got_reported IS DISTINCT FROM '2026-01-01 00:00:30+00'::timestamptz
     OR got_stored IS DISTINCT FROM 234567 THEN
    RAISE EXCEPTION 'the upsert left state %, reported_at % and stored_bytes %,'
                    ' expected fetching, 2026-01-01 00:00:30+00 and 234567',
      got_state, got_reported, got_stored;
  END IF;
  IF got_started IS DISTINCT FROM '2026-01-01 00:00:00+00'::timestamptz THEN
    RAISE EXCEPTION 'the upsert changed started_at to %, expected 2026-01-01 00:00:00+00',
      got_started;
  END IF;

  SELECT budget INTO got_budget
    FROM worker_heartbeat_budget
   WHERE instance_id = pg_temp.hid('worker');
  IF got_budget IS DISTINCT FROM 1000000 THEN
    RAISE EXCEPTION 'the upsert changed the Storage Budget to %, expected 1000000',
      got_budget;
  END IF;
END
$$;

-- Pruning a Heartbeat takes its Storage Budget with it.
INSERT INTO worker_heartbeat_budget (instance_id, budget)
SELECT pg_temp.hid('worker'), 2000000
ON CONFLICT (instance_id) DO UPDATE SET budget = excluded.budget;

DELETE FROM worker_heartbeat WHERE instance_id = pg_temp.hid('worker');

DO $$
DECLARE
  heartbeats int;
  budgets int;
BEGIN
  SELECT count(*) INTO heartbeats
    FROM worker_heartbeat WHERE instance_id = pg_temp.hid('worker');
  SELECT count(*) INTO budgets
    FROM worker_heartbeat_budget WHERE instance_id = pg_temp.hid('worker');
  IF heartbeats <> 0 OR budgets <> 0 THEN
    RAISE EXCEPTION 'deleting the Heartbeat left % Heartbeat row(s) and % budget row(s),'
                    ' expected none',
      heartbeats, budgets;
  END IF;
END
$$;

ROLLBACK;

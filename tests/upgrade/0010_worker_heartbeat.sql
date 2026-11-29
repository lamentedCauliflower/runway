-- Upgrade test for migration 0010: a Heartbeat on the upgraded catalogue.
--
-- The fixture in tests/upgrade/fixture.sql is the data the deployed Worker left
-- in 0001-0007's tables. This file shows that the new tables work beside it: it
-- writes a Heartbeat for the fixture's firstview Source, updates it in place
-- with the Worker's upsert, and prunes it together with its Storage Budget.
-- The file runs in one transaction and rolls it back.

BEGIN;

INSERT INTO worker_heartbeat (
  instance_id, source_id, started_at, reported_at, state, concurrency,
  image_collections_discovered, image_collections_fetched, images_stored,
  stored_bytes, listing_pages_queued, listing_pages_failed,
  image_collection_fetches_queued, image_collection_fetches_failed,
  image_downloads_queued, image_downloads_failed
)
SELECT '00000000-0000-4000-8000-000000001010'::uuid, s.id,
       '2026-11-29 18:00:00+00', '2026-11-29 18:00:05+00', 'discovering', 4,
       4, 1, 0, 0, 3, 0, 2, 0, 0, 0
  FROM source s
 WHERE s.name = 'firstview';

INSERT INTO worker_heartbeat_budget (instance_id, budget)
VALUES ('00000000-0000-4000-8000-000000001010'::uuid, 1000000);

DO $$
DECLARE
  source_name text;
  got_state worker_state;
  got_reported timestamptz;
  got_concurrency bigint;
  got_budget bigint;
BEGIN
  SELECT src.name, hb.state, hb.reported_at, hb.concurrency, bg.budget
    INTO source_name, got_state, got_reported, got_concurrency, got_budget
    FROM worker_heartbeat hb
    JOIN source src ON src.id = hb.source_id
    LEFT JOIN worker_heartbeat_budget bg ON bg.instance_id = hb.instance_id
   WHERE hb.instance_id = '00000000-0000-4000-8000-000000001010'::uuid;

  IF source_name IS DISTINCT FROM 'firstview' OR got_state IS DISTINCT FROM 'discovering'
     OR got_reported IS DISTINCT FROM '2026-11-29 18:00:05+00'::timestamptz
     OR got_concurrency IS DISTINCT FROM 4 OR got_budget IS DISTINCT FROM 1000000 THEN
    RAISE EXCEPTION 'the upgraded Heartbeat reads source %, state %, reported_at %,'
                    ' concurrency % and budget %, expected firstview, discovering,'
                    ' 2026-11-29 18:00:05+00, 4 and 1000000',
      source_name, got_state, got_reported, got_concurrency, got_budget;
  END IF;
END
$$;

INSERT INTO worker_heartbeat (
  instance_id, source_id, started_at, reported_at, state, concurrency,
  image_collections_discovered, image_collections_fetched, images_stored,
  stored_bytes, listing_pages_queued, listing_pages_failed,
  image_collection_fetches_queued, image_collection_fetches_failed,
  image_downloads_queued, image_downloads_failed
)
SELECT '00000000-0000-4000-8000-000000001010'::uuid, s.id,
       '2026-11-29 18:00:00+00', '2026-11-29 18:00:15+00', 'fetching', 6,
       5, 2, 1, 2048, 4, 0, 2, 0, 3, 0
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
  got_images bigint;
BEGIN
  SELECT count(*), min(state), min(reported_at), min(started_at), min(images_stored)
    INTO found, got_state, got_reported, got_started, got_images
    FROM worker_heartbeat
   WHERE instance_id = '00000000-0000-4000-8000-000000001010'::uuid;

  IF found <> 1 THEN
    RAISE EXCEPTION 'the upgraded upsert left % Heartbeat row(s), expected 1', found;
  END IF;
  IF got_state IS DISTINCT FROM 'fetching'
     OR got_reported IS DISTINCT FROM '2026-11-29 18:00:15+00'::timestamptz
     OR got_images IS DISTINCT FROM 1 THEN
    RAISE EXCEPTION 'the upgraded upsert left state %, reported_at % and images_stored %,'
                    ' expected fetching, 2026-11-29 18:00:15+00 and 1',
      got_state, got_reported, got_images;
  END IF;
  IF got_started IS DISTINCT FROM '2026-11-29 18:00:00+00'::timestamptz THEN
    RAISE EXCEPTION 'the upgraded upsert changed started_at to %, expected'
                    ' 2026-11-29 18:00:00+00', got_started;
  END IF;
END
$$;

DELETE FROM worker_heartbeat
 WHERE instance_id = '00000000-0000-4000-8000-000000001010'::uuid;

DO $$
DECLARE
  heartbeats int;
  budgets int;
BEGIN
  SELECT count(*) INTO heartbeats
    FROM worker_heartbeat
   WHERE instance_id = '00000000-0000-4000-8000-000000001010'::uuid;
  SELECT count(*) INTO budgets
    FROM worker_heartbeat_budget
   WHERE instance_id = '00000000-0000-4000-8000-000000001010'::uuid;
  IF heartbeats <> 0 OR budgets <> 0 THEN
    RAISE EXCEPTION 'pruning the upgraded Heartbeat left % Heartbeat row(s) and'
                    ' % budget row(s), expected none',
      heartbeats, budgets;
  END IF;
END
$$;

ROLLBACK;

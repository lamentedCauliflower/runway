-- The deployed Worker's own writes, run against the upgraded database.
--
-- The statements are the ones storage/src/lib.rs runs today, with the fixture's
-- values in place of the Worker's parameters: an Image upsert under
-- SET CONSTRAINTS image_listed_position_excl DEFERRED, the claim of an Image
-- download under its lease, that unit's completion, and the enqueue that hits
-- ON CONFLICT ... WHERE state IN ('queued', 'running') DO NOTHING.
--
-- Each step raises unless it affected the rows it must, so a migration that
-- breaks one of these writes fails the upgrade run. Every step commits, as the
-- Worker does: the deferred position constraint is only checked at commit, and
-- a tests/upgrade/*.sql file that runs afterwards sees the catalogue as the
-- Worker left it.

-- The Image upsert, over two Images of one Image Collection. The swap of their
-- positions passes through the state where both hold one, which only the
-- deferred constraint allows, and a new Image takes the next free position.
BEGIN;
SET CONSTRAINTS image_listed_position_excl DEFERRED;

INSERT INTO image
     (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
SELECT s.id, '9234468', 'https://www.firstview.com/image/9234468.jpg',
       '58096', 0::image_position, true, now()
  FROM source s
 WHERE s.name = 'firstview'
ON CONFLICT (source_id, ref) DO UPDATE
   SET url = EXCLUDED.url,
       image_collection_ref = EXCLUDED.image_collection_ref,
       position = EXCLUDED.position,
       listed = true,
       last_seen_at = now();

INSERT INTO image
     (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
SELECT s.id, '9234467', 'https://www.firstview.com/image/9234467.jpg',
       '58096', 1::image_position, true, now()
  FROM source s
 WHERE s.name = 'firstview'
ON CONFLICT (source_id, ref) DO UPDATE
   SET url = EXCLUDED.url,
       image_collection_ref = EXCLUDED.image_collection_ref,
       position = EXCLUDED.position,
       listed = true,
       last_seen_at = now();

INSERT INTO image
     (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
SELECT s.id, '9234472', 'https://www.firstview.com/image/9234472.jpg',
       '58096', 5::image_position, true, now()
  FROM source s
 WHERE s.name = 'firstview'
ON CONFLICT (source_id, ref) DO UPDATE
   SET url = EXCLUDED.url,
       image_collection_ref = EXCLUDED.image_collection_ref,
       position = EXCLUDED.position,
       listed = true,
       last_seen_at = now();

SET CONSTRAINTS image_listed_position_excl IMMEDIATE;
COMMIT;

DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found
    FROM image
   WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
     AND image_collection_ref = '58096'
     AND listed
     AND ref IN ('9234467', '9234468', '9234472');
  IF found <> 3 THEN
    RAISE EXCEPTION 'the Image upsert left % of its three Images listed, expected 3', found;
  END IF;
END
$$;

-- The claim of one Image download: the FOR UPDATE ... SKIP LOCKED claim with its
-- UPDATE ... SET state = 'running', and then that unit's completion.
DO $$
DECLARE
  claimed_id bigint;
  claimed_ref text;
  claimed_state work_state;
  claimed_attempts int;
BEGIN
  WITH claimed AS (
      SELECT w.id, w.state
        FROM image_download_work w
        JOIN image i
          ON i.source_id = w.source_id AND i.ref = w.image_ref
       WHERE w.source_id = (SELECT id FROM source WHERE name = 'firstview')
         AND w.state IN ('queued', 'running')
         AND ((w.state = 'queued' AND w.not_before <= now())
           OR (w.state = 'running' AND w.lease_expires_at <= now()))
       ORDER BY w.order_key, i.position, w.id
       LIMIT 1
       FOR UPDATE OF w SKIP LOCKED
  )
  UPDATE image_download_work w
     SET state = 'running',
         claimed_at = now(),
         lease_expires_at = now() + make_interval(secs => 60),
         attempts = w.attempts + 1
    FROM claimed
   WHERE w.id = claimed.id
  RETURNING w.id, w.image_ref::text, w.state, w.attempts::integer
    INTO claimed_id, claimed_ref, claimed_state, claimed_attempts;

  IF claimed_id IS NULL THEN
    RAISE EXCEPTION 'the download claim took no unit';
  END IF;
  IF claimed_ref IS DISTINCT FROM '9234469' THEN
    RAISE EXCEPTION 'the download claim took Image %, expected 9234469',
      quote_literal(claimed_ref);
  END IF;
  IF claimed_state IS DISTINCT FROM 'running' OR claimed_attempts <> 1 THEN
    RAISE EXCEPTION 'the claim left state % and attempts %, expected running and 1',
      claimed_state, claimed_attempts;
  END IF;

  UPDATE image_download_work
     SET state = 'done', claimed_at = NULL, lease_expires_at = NULL
   WHERE id = claimed_id;

  IF NOT FOUND THEN
    RAISE EXCEPTION 'completing Image download work % changed no row', claimed_id;
  END IF;
  IF EXISTS (SELECT 1 FROM image_download_work
              WHERE id = claimed_id
                AND (state <> 'done' OR claimed_at IS NOT NULL
                     OR lease_expires_at IS NOT NULL)) THEN
    RAISE EXCEPTION 'the completed Image download work % does not read done without a lease',
      claimed_id;
  END IF;
END
$$;

-- The enqueue, which repeats the pending predicate so that an Image whose
-- download is already pending is a no-op: 9234471 keeps its one pending unit,
-- while the completed Image and the Image the upsert inserted get new ones.
DO $$
DECLARE
  enqueued int;
  pending_9234471 int;
  pending_9234469 int;
  pending_9234472 int;
BEGIN
  WITH inserted AS (
    INSERT INTO image_download_work (source_id, image_ref, order_key)
    SELECT i.source_id, i.ref, 500
      FROM image i
     WHERE i.source_id = (SELECT id FROM source WHERE name = 'firstview')
       AND i.image_collection_ref = '58096'
       AND i.listed
       AND NOT EXISTS (
           SELECT 1 FROM rendition r
            WHERE r.image_id = i.id AND r.kind = 'full'::rendition_kind)
    ON CONFLICT (source_id, image_ref)
        WHERE state IN ('queued', 'running')
    DO NOTHING
    RETURNING 1
  )
  SELECT count(*) INTO enqueued FROM inserted;

  IF enqueued <> 2 THEN
    RAISE EXCEPTION 'the enqueue inserted % units, expected 2: one each for 9234469 and 9234472',
      enqueued;
  END IF;

  SELECT count(*) FILTER (WHERE state IN ('queued', 'running')) INTO pending_9234471
    FROM image_download_work
   WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
     AND image_ref = '9234471';
  SELECT count(*) FILTER (WHERE state IN ('queued', 'running')) INTO pending_9234469
    FROM image_download_work
   WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
     AND image_ref = '9234469';
  SELECT count(*) FILTER (WHERE state IN ('queued', 'running')) INTO pending_9234472
    FROM image_download_work
   WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
     AND image_ref = '9234472';

  IF pending_9234471 <> 1 OR pending_9234469 <> 1 OR pending_9234472 <> 1 THEN
    RAISE EXCEPTION 'the enqueue left % pending units for 9234471, % for 9234469 and % for 9234472, expected 1 each',
      pending_9234471, pending_9234469, pending_9234472;
  END IF;
END
$$;

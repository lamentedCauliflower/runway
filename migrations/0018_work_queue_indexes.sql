-- Migration 0018: Count and list the queues' pending and failed work by Source.
--
-- The Admin Console counts each queue's queued, running and failed units per
-- Source and lists the failed ones, newest first, so that an Admin can retry
-- them. Done rows grow without end, so neither the counts nor the list may
-- scan them. 0007 indexed the queues for the Worker's claim only:
-- <table>_pending_key is (source_id, identity) and <table>_claim_idx is
-- (order_key, id), both WHERE state IN ('queued', 'running'), and neither is
-- ordered by Source and state. This migration adds two partial indexes to each
-- of listing_page_work and image_collection_fetch_work, the two tables that
-- stay in the tens of thousands of rows, so a plain build holds their writes
-- for well under a second. image_download_work grows with image, so 0019 and
-- 0020 add its two indexes with CREATE INDEX CONCURRENTLY, each in its own
-- migration.
--
-- No table, domain, candidate key or join dependency is added or changed.
-- 0007's header states the three queue tables' domains, candidate keys and the
-- join dependencies checked, and those statements still hold, so there is no
-- new key or JD to check here. The rules this migration adds are the index
-- predicates below, which keep every done row out of both indexes.
--
-- Tables listing_page_work and image_collection_fetch_work
--   Domains, candidate keys and join dependencies: unchanged from 0007.
--   Rules
--     <table>_pending_state_idx on (source_id, state)
--       WHERE state IN ('queued', 'running'). It holds only pending units, so
--       the count per Source and state repeats the predicate and the planner
--       can answer it from the index alone, without visiting a done row:
--
--         SELECT state, count(*) FROM <table>
--          WHERE source_id = $1 AND state IN ('queued', 'running')
--          GROUP BY state;
--
--     <table>_failed_idx on (source_id, id) WHERE state = 'failed'. It holds
--       only failed units, so the failed count per Source and the failed list,
--       newest first by the keyset (source_id, id), never read a done row:
--
--         SELECT count(*) FROM <table>
--          WHERE source_id = $1 AND state = 'failed';
--
--         SELECT id, <identity column>, attempts, last_error FROM <table>
--          WHERE source_id = $1 AND state = 'failed' AND id < $2
--          ORDER BY id DESC LIMIT $3;
--
--       The list reads last_error only for the page it returns; the index
--       carries (source_id, id) and the state predicate, and its backward scan
--       gives the newest failed unit first. The identity column is url for
--       listing_page_work and image_collection_ref for
--       image_collection_fetch_work, as 0007 states.
--     Both indexes are built in this migration's transaction, as ADR 0005
--     allows for the two tables that stay small. They are plain CREATE INDEX,
--     never IF NOT EXISTS, so a failed build is not accepted silently; the
--     harness fails on any index left INVALID.

CREATE INDEX listing_page_work_pending_state_idx
  ON listing_page_work (source_id, state)
  WHERE state IN ('queued', 'running');

CREATE INDEX listing_page_work_failed_idx
  ON listing_page_work (source_id, id)
  WHERE state = 'failed';

CREATE INDEX image_collection_fetch_work_pending_state_idx
  ON image_collection_fetch_work (source_id, state)
  WHERE state IN ('queued', 'running');

CREATE INDEX image_collection_fetch_work_failed_idx
  ON image_collection_fetch_work (source_id, id)
  WHERE state = 'failed';

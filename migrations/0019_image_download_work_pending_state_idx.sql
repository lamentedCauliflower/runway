-- no-transaction
-- Migration 0019: image_download_work's pending-state index, built
-- concurrently.
--
-- image_download_work grows with image, so its pending-state index is built
-- with CREATE INDEX CONCURRENTLY and holds the table's writes only briefly
-- (ADR 0005). 0018 adds the four indexes of the two smaller queues in a
-- transaction, and 0020 adds this table's failed index the same way as this
-- one.
--
-- sqlx sends a file that starts with -- no-transaction as one simple query,
-- and PostgreSQL runs more than one statement in one simple query as a single
-- transaction, which CREATE INDEX CONCURRENTLY refuses. So the first line
-- above is sqlx's marker, and this file holds exactly one statement. The
-- statement is plain, never IF NOT EXISTS: an interrupted CREATE INDEX
-- CONCURRENTLY leaves an INVALID index behind, and IF NOT EXISTS would skip it
-- and record success. The harness fails on any INVALID index, and
-- REINDEX INDEX CONCURRENTLY repairs one.
--
-- No table, domain, candidate key or join dependency is added or changed:
-- 0007 states image_download_work's domains, candidate keys and the join
-- dependencies checked, and those statements still hold. There is no new key
-- or JD to check here. The rule this migration adds is the index predicate:
--
--   image_download_work_pending_state_idx on (source_id, state)
--     WHERE state IN ('queued', 'running')
--
-- It keeps every done row out, and the count per Source and state repeats the
-- predicate so that the planner can answer it from the index alone:
--
--   SELECT state, count(*) FROM image_download_work
--    WHERE source_id = $1 AND state IN ('queued', 'running')
--    GROUP BY state;

CREATE INDEX CONCURRENTLY image_download_work_pending_state_idx
  ON image_download_work (source_id, state)
  WHERE state IN ('queued', 'running');

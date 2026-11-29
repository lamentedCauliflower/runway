-- Migration 0010: A Worker's Heartbeat and the Storage Budget it applies.
--
-- Each running Worker writes one row, keyed by the instance id it makes at
-- startup, and updates that row every few seconds. The Admin Console reads the
-- table whole and sees which Workers are alive and what they are doing; one
-- row per running Worker keeps it small, so it needs no index beyond its key,
-- and pruning an instance that has not reported for a long time is a DELETE.
--
-- The figures are the ones worker/src/progress.rs logs on its progress line, so
-- the Console sees the same counts without scanning image or the work queues.
-- A second table holds the Storage Budget an instance applies. No row there
-- means the instance runs with no Storage Budget, which keeps
-- worker_heartbeat free of a nullable budget column.
--
-- Enum
--   worker_state  starting, discovering, fetching, waiting_for_refresh, paused,
--                 at_storage_budget, stopping, in this order.
--
-- Domains
--   tally        bigint where VALUE >= 0 (tally_non_negative): a count or a byte
--                total the Worker reports.
--   byte_budget  bigint where VALUE >= 0 (byte_budget_non_negative): a Storage
--                Budget in bytes. RUNWAY_STORAGE_BUDGET=0 is valid, as
--                worker/src/budget.rs parses it.
--
-- Table worker_heartbeat
--   Domains
--     instance_id   uuid, made by the Worker at startup.
--     source_id     smallint, source.id.
--     started_at    timestamptz, when the instance started.
--     reported_at   timestamptz, when it last reported.
--     state         worker_state, the phase the instance is in.
--     concurrency   tally, the number of tasks it runs at once.
--     image_collections_discovered, image_collections_fetched, images_stored,
--     stored_bytes, listing_pages_queued, listing_pages_failed,
--     image_collection_fetches_queued, image_collection_fetches_failed,
--     image_downloads_queued, image_downloads_failed
--                   tally, named as Progress::log names them. stored_bytes is a
--                   byte total and the rest are counts.
--     Every column is NOT NULL.
--   Candidate keys
--     {instance_id}  PRIMARY KEY (worker_heartbeat_pkey). It is the only
--                    candidate key: one row per Worker instance.
--   Functional dependencies
--     The attributes are A = {instance_id, source_id, started_at, reported_at,
--     state, concurrency, image_collections_discovered,
--     image_collections_fetched, images_stored, stored_bytes,
--     listing_pages_queued, listing_pages_failed,
--     image_collection_fetches_queued, image_collection_fetches_failed,
--     image_downloads_queued, image_downloads_failed}. {instance_id}
--     determines every attribute, so instance_id -> A, and every left side that
--     contains instance_id is a superkey. No other left side determines
--     another attribute: a Source has many instances, one figure value is
--     shared by many instances, and the times, state, concurrency and figures
--     of one instance name no other instance. Two instances of one Source
--     differ in every figure, and no combination of the other attributes names
--     a row. So no FD has a non-key left side.
--   Join dependencies
--     The attributes are A above, and {instance_id} is the only candidate key.
--     A nontrivial JD over A holds exactly when one of its components contains
--     {instance_id}: that component contains the key, determines its row
--     completely, and the row is in the join of the projections. The key
--     implies every such JD.
--     A JD whose components all exclude instance_id is refuted by one row per
--     component, each with a fresh uuid, valid fresh times and fresh figures:
--     joining the projections combines one row's instance_id with another
--     row's attributes, and {instance_id} determines a row, so the table holds
--     no such tuple. Therefore no nontrivial JD holds that {instance_id} does
--     not imply, and the table is in BCNF and 5NF.
--   Rules
--     worker_heartbeat_reported_after_start
--       CHECK (reported_at >= started_at): a report cannot predate the start
--       of the instance that makes it.
--     worker_heartbeat_source_id_fkey
--       FOREIGN KEY (source_id) REFERENCES source (id) ON DELETE RESTRICT: a
--       Heartbeat names an existing Source, and a Source a Heartbeat names
--       cannot be deleted.
--     The key is the only index. The dashboard and the pruning read the table
--     whole, so no other read needs one.
--     The Worker writes and refreshes its row with an upsert every few
--     seconds:
--
--       INSERT INTO worker_heartbeat (instance_id, source_id, started_at,
--                                     reported_at, state, concurrency, ...)
--       VALUES (...)
--       ON CONFLICT (instance_id) DO UPDATE
--          SET reported_at = excluded.reported_at,
--              state = excluded.state,
--              concurrency = excluded.concurrency,
--              image_collections_discovered = excluded.image_collections_discovered,
--              ... each figure ...;
--
--     It keeps started_at and source_id as the instance first reported them.
--     The update changes no indexed column, so PostgreSQL can make it HOT.
--
-- Table worker_heartbeat_budget
--   Domains
--     instance_id  uuid, worker_heartbeat.instance_id, NOT NULL.
--     budget       byte_budget NOT NULL: the Storage Budget the instance
--                  applies.
--   Candidate keys
--     {instance_id}  PRIMARY KEY (worker_heartbeat_budget_pkey): one Storage
--                    Budget per instance.
--   Functional dependencies
--     The attributes are {instance_id, budget}. {instance_id} determines
--     budget, so it -> {budget}, and it is the only left side that determines
--     another attribute: a budget value is shared by many instances and names
--     none, so {budget} determines nothing.
--   Join dependencies
--     The attributes are {instance_id, budget}; the only nontrivial JD is
--     *[{instance_id}][{budget}]. No key implies it: the two components share
--     no attribute and {instance_id} alone does not make the table a join of
--     its projections. It is refuted by two instances with different budgets:
--     the join of the two projections has four rows for the two rows of the
--     table. So no nontrivial JD holds that a key does not imply, and the
--     table is in BCNF and 5NF.
--   Rules
--     worker_heartbeat_budget_instance_id_fkey
--       FOREIGN KEY (instance_id) REFERENCES worker_heartbeat (instance_id)
--       ON DELETE CASCADE: a budget names an existing instance, and pruning a
--       Heartbeat takes its Storage Budget with it.
--     The key is the only index; a budget is read by its instance's key.

CREATE TYPE worker_state AS ENUM (
  'starting',
  'discovering',
  'fetching',
  'waiting_for_refresh',
  'paused',
  'at_storage_budget',
  'stopping'
);

CREATE DOMAIN tally AS bigint
  CONSTRAINT tally_non_negative CHECK (VALUE >= 0);

CREATE DOMAIN byte_budget AS bigint
  CONSTRAINT byte_budget_non_negative CHECK (VALUE >= 0);

CREATE TABLE worker_heartbeat (
  instance_id uuid NOT NULL,
  source_id smallint NOT NULL,
  started_at timestamptz NOT NULL,
  reported_at timestamptz NOT NULL,
  state worker_state NOT NULL,
  concurrency tally NOT NULL,
  image_collections_discovered tally NOT NULL,
  image_collections_fetched tally NOT NULL,
  images_stored tally NOT NULL,
  stored_bytes tally NOT NULL,
  listing_pages_queued tally NOT NULL,
  listing_pages_failed tally NOT NULL,
  image_collection_fetches_queued tally NOT NULL,
  image_collection_fetches_failed tally NOT NULL,
  image_downloads_queued tally NOT NULL,
  image_downloads_failed tally NOT NULL,
  CONSTRAINT worker_heartbeat_pkey PRIMARY KEY (instance_id),
  CONSTRAINT worker_heartbeat_source_id_fkey FOREIGN KEY (source_id)
    REFERENCES source (id) ON DELETE RESTRICT,
  CONSTRAINT worker_heartbeat_reported_after_start
    CHECK (reported_at >= started_at)
);

CREATE TABLE worker_heartbeat_budget (
  instance_id uuid NOT NULL,
  budget byte_budget NOT NULL,
  CONSTRAINT worker_heartbeat_budget_pkey PRIMARY KEY (instance_id),
  CONSTRAINT worker_heartbeat_budget_instance_id_fkey FOREIGN KEY (instance_id)
    REFERENCES worker_heartbeat (instance_id) ON DELETE CASCADE
);

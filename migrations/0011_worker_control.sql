-- Migration 0011: Pausing one Source's crawl, and the Admin-set Storage Budget.
--
-- An Admin pauses one Source's crawl and resumes it. A pause is one row naming
-- the Source, the Admin who paused it and when; it is in Postgres, so it
-- survives a Worker restart. No row means the Source is not paused, so
-- resuming is a DELETE. A second table holds the catalogue-wide Storage Budget
-- an Admin set: one value at most, and no row means the environment's
-- RUNWAY_STORAGE_BUDGET applies again. The Worker reads both tables every few
-- seconds, and a change applies without a restart (ADR 0009).
--
-- Domains
--   byte_budget  from 0010: bigint where VALUE >= 0
--                (byte_budget_non_negative), the Storage Budget in bytes. 0 is
--                valid, an exhausted budget, as RUNWAY_STORAGE_BUDGET=0 is.
--
-- Table source_pause
--   Domains
--     source_id  smallint, source.id: the Source whose crawl is paused.
--     paused_by  bigint, admin.id: the Admin who paused it.
--     paused_at  timestamptz, now() by default: when they paused it.
--     Every column is NOT NULL.
--   Candidate keys
--     {source_id}  PRIMARY KEY (source_pause_pkey): at most one pause per
--                  Source. A row means paused and no row means not paused, so
--                  no column needs a null, as the absence of an
--                  image_collection_check row is "never checked".
--   Functional dependencies
--     The attributes are A = {source_id, paused_by, paused_at}. {source_id}
--     determines paused_by and paused_at, so source_id -> A, and every left
--     side that contains source_id is a superkey. No other left side determines
--     another attribute: an Admin pauses many Sources, so paused_by determines
--     neither the Source nor the time; two pauses share no required time, so
--     paused_at determines neither; and one Admin may pause two Sources in one
--     transaction, which shares the value now() returns, or at one explicit
--     time, so {paused_by, paused_at} determines no Source. Two pauses may even
--     share both an Admin and a time while naming different Sources. So
--     source_id -> A is the only FD whose left side is not a key.
--   Join dependencies
--     The attributes are A above, and {source_id} is the only candidate key.
--     The key implies the nontrivial JD *[{source_id, paused_by}]
--     [{source_id, paused_at}]: both components contain source_id, so the join
--     is on source_id, which determines each row, and the JD holds.
--     Every other nontrivial JD has a component that excludes source_id, and is
--     refuted by rows the key admits:
--       two Sources paused by different Admins at different times, (firstview,
--       ada, t1) and (vogue, grace, t2), refute *[{source_id}][{paused_by,
--       paused_at}] and the disjoint binaries with a lone source_id, a lone
--       paused_by or a lone paused_at: *[{source_id}][{paused_by}],
--       *[{source_id}][{paused_at}], *[{paused_by}][{paused_at}],
--       *[{paused_by}][{source_id, paused_at}], *[{paused_at}][{source_id,
--       paused_by}] and *[{paused_by, paused_at}][{source_id}]. Each join of
--       two projections is their cross product, 4 rows for the 2. The same two
--       rows refute the ternary *[{source_id}][{paused_by}][{paused_at}], whose
--       product has 8 rows for the 2.
--       two Sources paused by one Admin at different times, (firstview, ada, t1)
--       and (vogue, ada, t2), refute *[{source_id, paused_by}][{paused_by,
--       paused_at}]: joining on paused_by gives 4 rows for the 2.
--       two Sources paused by different Admins at one time, (firstview, ada, t)
--       and (vogue, grace, t), refute *[{source_id, paused_at}][{paused_by,
--       paused_at}]: joining on paused_at gives 4 rows for the 2.
--     So no nontrivial JD holds that the key does not imply, and the table is
--     in BCNF and 5NF.
--   Rules
--     source_pause_source_id_fkey
--       FOREIGN KEY (source_id) REFERENCES source (id) ON DELETE RESTRICT: a
--       pause names an existing Source, and a paused Source cannot be deleted
--       until it is resumed.
--     source_pause_paused_by_fkey
--       FOREIGN KEY (paused_by) REFERENCES admin (id) ON DELETE RESTRICT: a
--       pause names an existing Admin. An Admin is never deleted anyway
--       (admin_never_deleted in 0008); RESTRICT keeps the two rules from
--       depending on which fires first.
--     The key is the only index: the Worker reads a Source's pause by its key,
--     and the Console reads the whole table.
--
-- Table storage_budget_override
--   Domains
--     budget  byte_budget, the Storage Budget an Admin set.
--     set_by  bigint, admin.id: the Admin who set it.
--     set_at  timestamptz, now() by default: when they set it.
--     Every column is NOT NULL.
--   Candidate keys
--     The empty set. The Storage Budget is catalogue-wide, so the table holds
--     at most one row and the empty set of attributes determines every
--     attribute. There is no primary key column: the unique index
--     storage_budget_override_singleton ON storage_budget_override ((true))
--     admits one row and refuses a second (tested on PostgreSQL 18,
--     https://ferromancer.luna.monkeymeat.xyz/gitea/ferro/runway/issues/55#issuecomment-1317).
--   Functional dependencies
--     With at most one row, the empty set determines budget, set_by and set_at,
--     so {} -> {budget, set_by, set_at} is the only FD that is not trivial; it
--     has the empty key as its left side, and every other FD is implied by it.
--   Join dependencies
--     With at most one row, the join of any projections of the table is that
--     row, or empty when there is no row. So every JD holds, and the empty key
--     implies every one of them. The table is in BCNF and 5NF.
--   Rules
--     storage_budget_override_set_by_fkey
--       FOREIGN KEY (set_by) REFERENCES admin (id) ON DELETE RESTRICT: an
--       override names an existing Admin. An Admin is never deleted anyway
--       (admin_never_deleted in 0008); RESTRICT keeps the two rules from
--       depending on which fires first.
--     The singleton index is the only index: the Worker reads the table whole,
--     one row at most.
--
-- Reading, pausing, resuming, setting and clearing
--   The Worker reads its Source's pause, and the override, every few seconds:
--
--     SELECT paused_by, paused_at FROM source_pause WHERE source_id = $1;
--     SELECT budget FROM storage_budget_override;
--
--   Pausing records who paused the Source and when. A second pause of the same
--   Source is refused by the key, so the Console shows the pause it already has
--   rather than pausing again:
--
--     INSERT INTO source_pause (source_id, paused_by) VALUES ($1, $2);
--
--   Resuming is a DELETE:
--
--     DELETE FROM source_pause WHERE source_id = $1;
--
--   Setting the Storage Budget keeps exactly one row. The conflict target
--   ((true)) infers the singleton index, and the upsert replaces the value, the
--   Admin and the time together:
--
--     INSERT INTO storage_budget_override (budget, set_by)
--     VALUES ($1, $2)
--     ON CONFLICT ((true)) DO UPDATE
--        SET budget = excluded.budget,
--            set_by = excluded.set_by,
--            set_at = excluded.set_at;
--
--   Clearing it is a DELETE, after which RUNWAY_STORAGE_BUDGET applies again:
--
--     DELETE FROM storage_budget_override;

CREATE TABLE source_pause (
  source_id smallint NOT NULL,
  paused_by bigint NOT NULL,
  paused_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT source_pause_pkey PRIMARY KEY (source_id),
  CONSTRAINT source_pause_source_id_fkey FOREIGN KEY (source_id)
    REFERENCES source (id) ON DELETE RESTRICT,
  CONSTRAINT source_pause_paused_by_fkey FOREIGN KEY (paused_by)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE TABLE storage_budget_override (
  budget byte_budget NOT NULL,
  set_by bigint NOT NULL,
  set_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT storage_budget_override_set_by_fkey FOREIGN KEY (set_by)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE UNIQUE INDEX storage_budget_override_singleton
  ON storage_budget_override ((true));

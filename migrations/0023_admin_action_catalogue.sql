-- Migration 0023: The audit log of catalogue Admin actions.
--
-- 0022 gives the Admin Console its append-only log of Admin actions, with the
-- nine kinds that administer Admins, Clients, API keys, Sources and the Storage
-- Budget. This migration adds the seven catalogue kinds: retrying failed work,
-- hiding and unhiding a catalogue record, approving or rejecting a Merge
-- Candidate, and merging two Designers or two Collections by hand.
--
-- A retry names the Source whose failed units were retried and how many units
-- became pending, and it names the one failed unit when only one was retried.
-- A hide names the one record it hides and, when the Admin gave one, its
-- reason. A Merge names the two records, the survivor and the one folded into
-- it. When a Designer Merge folds Collections that share an identity, the
-- backend writes one collections_merged action per Collection Merge in the same
-- transaction, so every catalogue change and its entries commit together.
--
-- The log's tables are append-only, as in 0022. No row of a table this migration
-- adds is ever updated or deleted, and no such table is truncated.
--
-- Enums
--   action_role   subject, survivor, merged, in this order. subject is a record
--                 the action is about when it is not one side of a Merge;
--                 survivor is the record a Merge keeps; merged is the record it
--                 folds into the survivor. A rejection names two Designers, both
--                 subject, because neither survives the other.
--   work_queue    listing_page, image_collection_fetch, image_download, in this
--                 order. It names which of 0007's three queues was retried.
--
-- Table admin_action_designer
--   One row names one Designer's part in one action. A Merge names two
--   Designers, a rejection names two, and a hide or unhide names one.
--   Domains
--     action_id    bigint, admin_action.id NOT NULL.
--     designer_id  bigint, designer.id NOT NULL.
--     role         action_role NOT NULL.
--   Candidate keys
--     {action_id, designer_id}  PRIMARY KEY (admin_action_designer_pkey): an
--                               action names a Designer once, with one role.
--                               role is not part of the key, so a rejection can
--                               name two Designers both as subject and a Merge
--                               can name one survivor and one merged.
--   Functional dependencies
--     The attributes are A = {action_id, designer_id, role}. The pair {action_id,
--     designer_id} determines role, so the pair -> A and every left side that
--     contains the pair is a superkey. No other left side determines another
--     attribute: an action names several Designers, a Designer appears in many
--     actions, and one role is shared by many rows. So the pair is the only
--     candidate key.
--   Join dependencies
--     Write A, D and R for action_id, designer_id and role. A component of a JD
--     that lies inside another adds nothing to the join and drops out, so take
--     the components pairwise incomparable; over three attributes that leaves
--     the six binary JDs and the two ternaries. A binary JD follows from a set
--     of FDs only when its components' intersection contains a candidate key,
--     and the only candidate key is the pair {A, D}, which lies in neither
--     component of any of the six binaries. So none is implied and each must be
--     refuted:
--       *[A][D, R]   two actions with different Designer-and-role pairs give
--                    π_A × π_DR four rows for the two.
--       *[D][A, R]   one action with a survivor D1 and a merged D2 gives
--                    π_D × π_AR four rows for the two.
--       *[R][A, D]   one action with a survivor D1 and a merged D2 gives
--                    π_R × π_AD four rows for the two.
--       *[A, D][A, R] one action with a survivor D1 and a merged D2: the join
--                    on A gives each Designer both roles, four rows for the two.
--       *[A, D][D, R] one Designer that survives one action and is merged in
--                    another: the join on D crosses the two actions, four rows
--                    for the two.
--       *[A, R][D, R] two actions each with one subject: the join on R gives
--                    each action each Designer, four rows for the two.
--     Of the ternaries, *[A][D][R] implies *[A][D, R], one of the six, so it
--     does not hold either. *[A, D][A, R][D, R] is refuted by three rows: one
--     action with survivor D1 and merged D2, and a further action whose survivor
--     is D2. The join of the three projections has four rows for the three,
--     because D2 carries a survivor in one action and a merged role in another.
--     So no nontrivial JD holds that the key does not imply.
--   Rules
--     action_id references admin_action (id) ON DELETE RESTRICT: a target names
--     an action that exists, and an action is never deleted.
--     designer_id references designer (id) ON DELETE RESTRICT: a Designer named
--     by the log is never deleted while the log names it.
--     admin_action_designer_designer_id_idx serves one Designer's history.
--
-- Table admin_action_collection
--   The same shape as admin_action_designer, with collection_id bigint,
--   collection.id in place of designer_id. Its candidate key is {action_id,
--   collection_id} PRIMARY KEY (admin_action_collection_pkey), and its role,
--   functional dependencies and join dependencies are the same with C for
--   collection_id and the same witnesses:
--       *[A][C, R]   two actions with different Collection-and-role pairs.
--       *[C][A, R]   one action with a survivor C1 and a merged C2.
--       *[R][A, C]   one action with a survivor C1 and a merged C2.
--       *[A, C][A, R] one action with a survivor C1 and a merged C2.
--       *[A, C][C, R] one Collection surviving one action and merged in another.
--       *[A, R][C, R] two actions each with one subject.
--     *[A][C][R] is implied by the refuted *[A][C, R], and
--     *[A, C][A, R][C, R] is refuted by three rows: one action with survivor C1
--     and merged C2, and a further action whose survivor is C2.
--   Rules
--     action_id references admin_action (id) ON DELETE RESTRICT.
--     collection_id references collection (id) ON DELETE RESTRICT.
--     admin_action_collection_collection_id_idx serves one Collection's history.
--
-- Tables admin_action_image_collection, admin_action_image,
--        admin_action_listing_page_work, admin_action_image_collection_fetch_work
--        and admin_action_image_download_work
--   Each names the one record of its kind that the action names, so each is keyed
--   by action_id. A retry of all failed units of a queue names no unit; a retry
--   of one unit names exactly one, in the table of its queue.
--   Domains
--     action_id             bigint, admin_action.id NOT NULL.
--     image_collection_id   admin_action_image_collection: bigint,
--                           image_collection.id NOT NULL.
--     image_id              admin_action_image: bigint, image.id NOT NULL.
--     work_id               each work target table: bigint, the id of its queue,
--                           listing_page_work.id, image_collection_fetch_work.id
--                           or image_download_work.id, NOT NULL.
--   Candidate keys
--     {action_id}  PRIMARY KEY (<table>_pkey) in each table: an action names at
--                  most one record of this kind.
--   Functional dependencies
--     action_id determines the record id. The record id determines nothing: one
--     Image Collection, Image or unit of work may be named by many actions. So
--     {action_id} is the only candidate key.
--   Join dependencies
--     The attributes are {action_id, record_id}, and {action_id} is the only
--     candidate key. The only nontrivial JD is *[action_id][record_id]. Its two
--     components share no attribute, so the key does not imply it, and it does
--     not hold either: two actions on two different records refute it, because
--     the join of the two projections has four rows for the table's two.
--   Rules
--     action_id references admin_action (id) ON DELETE RESTRICT.
--     The record id references its own table (id) ON DELETE RESTRICT.
--     An index on the record id shows one record's history:
--     admin_action_image_collection_image_collection_id_idx,
--     admin_action_image_image_id_idx,
--     admin_action_listing_page_work_work_id_idx,
--     admin_action_image_collection_fetch_work_work_id_idx and
--     admin_action_image_download_work_work_id_idx.
--
-- Table admin_action_hide_reason
--   The optional parameter of record_hidden: the reason the Admin gave. No row
--   means the hide had no reason, as a hide without a reason has no
--   designer_hidden_reason row (0012).
--   Domains
--     action_id  bigint, admin_action.id NOT NULL.
--     reason     hide_reason from 0012 NOT NULL: non-blank and at most 2000
--                characters.
--   Candidate keys
--     {action_id}  PRIMARY KEY (admin_action_hide_reason_pkey): an action hides
--                  one record with at most one reason.
--   Functional dependencies
--     action_id determines reason. reason determines nothing: many hides may
--     give the same reason. So {action_id} is the only candidate key.
--   Join dependencies
--     The attributes are {action_id, reason}, and the only nontrivial JD is
--     *[action_id][reason]. Its components share no attribute, so the key does
--     not imply it, and two hides with different reasons refute it: the join of
--     the two projections has four rows for the table's two.
--   Rules
--     action_id references admin_action (id) ON DELETE RESTRICT.
--
-- Table admin_action_work_retry
--   The parameter of failed_work_retried: which queue was retried and how many
--   of its failed units became pending.
--   Domains
--     action_id  bigint, admin_action.id NOT NULL.
--     queue      work_queue NOT NULL: one of 0007's three queues.
--     enqueued   tally from 0010 NOT NULL: a whole number of at least zero; zero
--                is a retry that found no failed unit to enqueue.
--   Candidate keys
--     {action_id}  PRIMARY KEY (admin_action_work_retry_pkey): an action retries
--                  one queue and records one count.
--   Functional dependencies
--     action_id determines queue and enqueued. Neither queue nor enqueued
--     determines the other: one queue is retried with different counts and one
--     count is shared by retries of different queues. So {action_id} is the only
--     candidate key.
--   Join dependencies
--     The attributes are A = {action_id}, Q = {queue} and N = {enqueued}, and
--     {A} is the only candidate key. A component of a JD that lies inside
--     another adds nothing to the join and drops out, so take the components
--     pairwise incomparable; over three attributes that leaves the six binaries
--     and the two ternaries *[A][Q][N] and *[A, Q][A, N][Q, N]. A JD follows
--     from action_id -> Q, N exactly when two of its components share {A}, so
--     that their intersection contains the candidate key; a component that
--     carries {A} on its own shares it with nothing, so it implies no JD.
--     *[A, Q][A, N] is therefore the one binary JD that holds, and the other
--     five are refuted:
--       *[A][Q, N]     two retries on different queues with different counts:
--                      π_A × π_QN has 4 rows for the 2.
--       *[Q][A, N]     those same two rows: π_Q × π_AN has 4 for the 2.
--       *[N][A, Q]     those same two rows: π_N × π_AQ has 4 for the 2.
--       *[A, Q][Q, N]  two retries on one queue with different counts: the join
--                      on Q gives each action both counts, 4 rows for the 2.
--       *[A, N][Q, N]  two retries with one count on different queues: the join
--                      on N gives each action both queues, 4 rows for the 2.
--     Of the ternaries, *[A][Q][N] implies *[A][Q, N], one of the five, so it
--     does not hold either. *[A, Q][A, N][Q, N] holds: {A, Q} and {A, N} share
--     A, and π_AQ ⋈ π_AN is the table, so joining the three projections adds no
--     row. So no nontrivial JD holds that the key does not imply.
--   Rules
--     action_id references admin_action (id) ON DELETE RESTRICT.
--
-- Rules enforced in the database
--   admin_action_append_only. UPDATE and DELETE of any row of every table this
--   migration adds are refused with SQLSTATE 23514 (check_violation) and
--   CONSTRAINT = 'admin_action_append_only', and so is TRUNCATE, by the
--   BEFORE triggers of that name. They reuse 0022's
--   refuse_admin_action_write and refuse_admin_action_truncate functions.
--   admin_action_shape. 0022's function is replaced with CREATE OR REPLACE, so
--   the constraint triggers already on its tables and the new ones on every
--   table this migration adds call the new function. At commit it checks that
--   the action the inserted row belongs to has exactly the targets and
--   parameters its kind requires and nothing else:
--
--     kind                                    targets and parameters
--     admin_created, admin_disabled           one admin_action_admin
--     client_registered                       one admin_action_client
--     api_key_issued, api_key_revoked         one admin_action_api_key
--     source_paused, source_resumed           one admin_action_source
--     storage_budget_set                      one admin_action_storage_budget
--     storage_budget_cleared                  none
--     failed_work_retried                     one admin_action_source and one
--                                             admin_action_work_retry; at most
--                                             one work-unit target, in the table
--                                             of the retry's queue, whose unit
--                                             has that Source
--     record_hidden                           exactly one target among
--                                             admin_action_designer (role
--                                             subject), admin_action_collection
--                                             (role subject),
--                                             admin_action_image_collection and
--                                             admin_action_image; at most one
--                                             admin_action_hide_reason
--     record_unhidden                         the same single target, and no
--                                             reason
--     merge_candidate_approved,               two admin_action_designer rows,
--     designers_merged                        one survivor and one merged
--     merge_candidate_rejected                two admin_action_designer rows,
--                                             both subject
--     collections_merged                      two admin_action_collection rows,
--                                             one survivor and one merged
--
--   Every kind allows no other target or parameter. The constraint triggers are
--   DEFERRABLE INITIALLY DEFERRED and fire on every target and parameter table,
--   as in 0022, so an action can be written in any order inside its one
--   transaction.

CREATE TYPE action_role AS ENUM ('subject', 'survivor', 'merged');

CREATE TYPE work_queue AS ENUM (
  'listing_page',
  'image_collection_fetch',
  'image_download'
);

CREATE TABLE admin_action_designer (
  action_id bigint NOT NULL,
  designer_id bigint NOT NULL,
  role action_role NOT NULL,
  CONSTRAINT admin_action_designer_pkey PRIMARY KEY (action_id, designer_id),
  CONSTRAINT admin_action_designer_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_designer_designer_id_fkey FOREIGN KEY (designer_id)
    REFERENCES designer (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_designer_designer_id_idx
  ON admin_action_designer (designer_id);

CREATE TABLE admin_action_collection (
  action_id bigint NOT NULL,
  collection_id bigint NOT NULL,
  role action_role NOT NULL,
  CONSTRAINT admin_action_collection_pkey PRIMARY KEY (action_id, collection_id),
  CONSTRAINT admin_action_collection_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_collection_collection_id_fkey FOREIGN KEY (collection_id)
    REFERENCES collection (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_collection_collection_id_idx
  ON admin_action_collection (collection_id);

CREATE TABLE admin_action_image_collection (
  action_id bigint NOT NULL,
  image_collection_id bigint NOT NULL,
  CONSTRAINT admin_action_image_collection_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_image_collection_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_image_collection_image_collection_id_fkey
    FOREIGN KEY (image_collection_id)
    REFERENCES image_collection (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_image_collection_image_collection_id_idx
  ON admin_action_image_collection (image_collection_id);

CREATE TABLE admin_action_image (
  action_id bigint NOT NULL,
  image_id bigint NOT NULL,
  CONSTRAINT admin_action_image_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_image_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_image_image_id_fkey FOREIGN KEY (image_id)
    REFERENCES image (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_image_image_id_idx ON admin_action_image (image_id);

CREATE TABLE admin_action_listing_page_work (
  action_id bigint NOT NULL,
  work_id bigint NOT NULL,
  CONSTRAINT admin_action_listing_page_work_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_listing_page_work_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_listing_page_work_work_id_fkey FOREIGN KEY (work_id)
    REFERENCES listing_page_work (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_listing_page_work_work_id_idx
  ON admin_action_listing_page_work (work_id);

CREATE TABLE admin_action_image_collection_fetch_work (
  action_id bigint NOT NULL,
  work_id bigint NOT NULL,
  CONSTRAINT admin_action_image_collection_fetch_work_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_image_collection_fetch_work_action_id_fkey
    FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_image_collection_fetch_work_work_id_fkey
    FOREIGN KEY (work_id)
    REFERENCES image_collection_fetch_work (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_image_collection_fetch_work_work_id_idx
  ON admin_action_image_collection_fetch_work (work_id);

CREATE TABLE admin_action_image_download_work (
  action_id bigint NOT NULL,
  work_id bigint NOT NULL,
  CONSTRAINT admin_action_image_download_work_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_image_download_work_action_id_fkey
    FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_image_download_work_work_id_fkey
    FOREIGN KEY (work_id)
    REFERENCES image_download_work (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_image_download_work_work_id_idx
  ON admin_action_image_download_work (work_id);

CREATE TABLE admin_action_hide_reason (
  action_id bigint NOT NULL,
  reason hide_reason NOT NULL,
  CONSTRAINT admin_action_hide_reason_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_hide_reason_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT
);

CREATE TABLE admin_action_work_retry (
  action_id bigint NOT NULL,
  queue work_queue NOT NULL,
  enqueued tally NOT NULL,
  CONSTRAINT admin_action_work_retry_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_work_retry_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT
);

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_designer
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_designer
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_collection
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_collection
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_image_collection
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_image_collection
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_image
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_image
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_listing_page_work
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_listing_page_work
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_image_collection_fetch_work
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_image_collection_fetch_work
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_image_download_work
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_image_download_work
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_hide_reason
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_hide_reason
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_work_retry
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_work_retry
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE OR REPLACE FUNCTION admin_action_shape() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  action bigint;
  what admin_action_kind;
  admin_targets int;
  client_targets int;
  api_key_targets int;
  source_targets int;
  budget_targets int;
  designer_targets int;
  designer_subjects int;
  designer_survivors int;
  designer_mergeds int;
  collection_targets int;
  collection_subjects int;
  collection_survivors int;
  collection_mergeds int;
  image_collection_targets int;
  image_targets int;
  listing_page_work_targets int;
  image_collection_fetch_work_targets int;
  image_download_work_targets int;
  hide_reason_targets int;
  work_retry_targets int;
  old_targets int;
  record_targets int;
  work_targets int;
  targets int;
  params int;
  retry_queue work_queue;
  source_target bigint;
  work_source bigint;
  wrong boolean;
BEGIN
  IF TG_TABLE_NAME = 'admin_action' THEN
    action := NEW.id;
  ELSE
    action := NEW.action_id;
  END IF;

  SELECT a.kind INTO what FROM admin_action AS a WHERE a.id = action;

  SELECT count(*) INTO admin_targets
    FROM admin_action_admin WHERE action_id = action;
  SELECT count(*) INTO client_targets
    FROM admin_action_client WHERE action_id = action;
  SELECT count(*) INTO api_key_targets
    FROM admin_action_api_key WHERE action_id = action;
  SELECT count(*) INTO source_targets
    FROM admin_action_source WHERE action_id = action;
  SELECT count(*) INTO budget_targets
    FROM admin_action_storage_budget WHERE action_id = action;

  SELECT count(*),
         count(*) FILTER (WHERE role = 'subject'),
         count(*) FILTER (WHERE role = 'survivor'),
         count(*) FILTER (WHERE role = 'merged')
    INTO designer_targets, designer_subjects, designer_survivors, designer_mergeds
    FROM admin_action_designer WHERE action_id = action;

  SELECT count(*),
         count(*) FILTER (WHERE role = 'subject'),
         count(*) FILTER (WHERE role = 'survivor'),
         count(*) FILTER (WHERE role = 'merged')
    INTO collection_targets, collection_subjects, collection_survivors,
         collection_mergeds
    FROM admin_action_collection WHERE action_id = action;

  SELECT count(*) INTO image_collection_targets
    FROM admin_action_image_collection WHERE action_id = action;
  SELECT count(*) INTO image_targets
    FROM admin_action_image WHERE action_id = action;

  SELECT count(*) INTO listing_page_work_targets
    FROM admin_action_listing_page_work WHERE action_id = action;
  SELECT count(*) INTO image_collection_fetch_work_targets
    FROM admin_action_image_collection_fetch_work WHERE action_id = action;
  SELECT count(*) INTO image_download_work_targets
    FROM admin_action_image_download_work WHERE action_id = action;

  SELECT count(*) INTO hide_reason_targets
    FROM admin_action_hide_reason WHERE action_id = action;
  SELECT count(*) INTO work_retry_targets
    FROM admin_action_work_retry WHERE action_id = action;

  old_targets := admin_targets + client_targets + api_key_targets
               + source_targets + budget_targets;
  record_targets := designer_targets + collection_targets
                  + image_collection_targets + image_targets;
  work_targets := listing_page_work_targets
                + image_collection_fetch_work_targets
                + image_download_work_targets;
  targets := old_targets + record_targets + work_targets;
  params := hide_reason_targets + work_retry_targets;

  SELECT t.source_id INTO source_target
    FROM admin_action_source t WHERE t.action_id = action;

  IF work_retry_targets = 1 THEN
    SELECT r.queue INTO retry_queue
      FROM admin_action_work_retry r WHERE r.action_id = action;

    IF retry_queue = 'listing_page' THEN
      SELECT w.source_id INTO work_source
        FROM admin_action_listing_page_work t
        JOIN listing_page_work w ON w.id = t.work_id
       WHERE t.action_id = action;
    ELSIF retry_queue = 'image_collection_fetch' THEN
      SELECT w.source_id INTO work_source
        FROM admin_action_image_collection_fetch_work t
        JOIN image_collection_fetch_work w ON w.id = t.work_id
       WHERE t.action_id = action;
    ELSIF retry_queue = 'image_download' THEN
      SELECT w.source_id INTO work_source
        FROM admin_action_image_download_work t
        JOIN image_download_work w ON w.id = t.work_id
       WHERE t.action_id = action;
    END IF;
  END IF;

  wrong := CASE
    WHEN what IN ('admin_created', 'admin_disabled') THEN
      admin_targets <> 1 OR targets <> 1 OR params <> 0
    WHEN what = 'client_registered' THEN
      client_targets <> 1 OR targets <> 1 OR params <> 0
    WHEN what IN ('api_key_issued', 'api_key_revoked') THEN
      api_key_targets <> 1 OR targets <> 1 OR params <> 0
    WHEN what IN ('source_paused', 'source_resumed') THEN
      source_targets <> 1 OR targets <> 1 OR params <> 0
    WHEN what = 'storage_budget_set' THEN
      budget_targets <> 1 OR targets <> 1 OR params <> 0
    WHEN what = 'storage_budget_cleared' THEN
      targets <> 0 OR params <> 0
    WHEN what = 'failed_work_retried' THEN
      source_targets <> 1
      OR work_retry_targets <> 1
      OR targets <> source_targets + work_targets
      OR work_targets > 1
      OR hide_reason_targets <> 0
      OR (work_targets = 1
          AND (work_source IS NULL
               OR work_source IS DISTINCT FROM source_target))
    WHEN what = 'record_hidden' THEN
      record_targets <> 1
      OR targets <> record_targets
      OR params > 1
      OR work_retry_targets <> 0
      OR (designer_targets = 1 AND designer_subjects <> 1)
      OR (collection_targets = 1 AND collection_subjects <> 1)
    WHEN what = 'record_unhidden' THEN
      record_targets <> 1
      OR targets <> record_targets
      OR params <> 0
      OR (designer_targets = 1 AND designer_subjects <> 1)
      OR (collection_targets = 1 AND collection_subjects <> 1)
    WHEN what IN ('merge_candidate_approved', 'designers_merged') THEN
      designer_targets <> 2
      OR designer_survivors <> 1
      OR designer_mergeds <> 1
      OR designer_subjects <> 0
      OR targets <> 2
      OR params <> 0
    WHEN what = 'merge_candidate_rejected' THEN
      designer_targets <> 2
      OR designer_subjects <> 2
      OR designer_survivors <> 0
      OR designer_mergeds <> 0
      OR targets <> 2
      OR params <> 0
    WHEN what = 'collections_merged' THEN
      collection_targets <> 2
      OR collection_survivors <> 1
      OR collection_mergeds <> 1
      OR collection_subjects <> 0
      OR targets <> 2
      OR params <> 0
    ELSE
      true
  END;

  IF wrong THEN
    RAISE EXCEPTION
      'admin action % of kind % has % target(s) and % parameter(s), which its'
      ' kind does not allow',
      action, what, targets, params
      USING ERRCODE = '23514', CONSTRAINT = 'admin_action_shape';
  END IF;

  RETURN NULL;
END
$$;

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_designer
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_collection
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_image_collection
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_image
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_listing_page_work
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_image_collection_fetch_work
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_image_download_work
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_hide_reason
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_work_retry
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

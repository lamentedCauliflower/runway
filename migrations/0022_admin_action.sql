-- Migration 0022: An append-only audit log of Admin actions.
--
-- Every Admin action is recorded: which Admin acted, when, what kind of action,
-- which record or records it touched, and its parameters. The backend writes
-- the entry in the same transaction as the action, so the log and the catalogue
-- change together or not at all.
--
-- The log is append-only. No row of it is ever updated or deleted, and none of
-- its tables is truncated, because a log that can be rewritten records nothing.
-- The records it names are named by real foreign keys whose rules are ON DELETE
-- RESTRICT, which is why an Admin (0008) and an API key (0009) are disabled or
-- revoked and never deleted.
--
-- admin_action holds the action itself. One table per kind of record an action
-- names holds that record's id, and one table holds its parameters. Each of
-- these actions names at most one record of each kind, so every target and
-- parameter table is keyed by action_id. What an action names is checked when
-- its transaction commits: admin_action_shape requires exactly the targets and
-- parameters the action's kind requires and no others.
--
-- The first Admin is created by the Command Line, outside the Admin Console, so
-- that creation has no entry: the log always names an acting Admin, and there
-- is none until the first Admin exists. Every action after that has one.
--
-- Enum
--   admin_action_kind  admin_created, admin_disabled; client_registered;
--                      api_key_issued, api_key_revoked; source_paused,
--                      source_resumed; storage_budget_set,
--                      storage_budget_cleared; failed_work_retried;
--                      record_hidden, record_unhidden;
--                      merge_candidate_approved, merge_candidate_rejected;
--                      designers_merged, collections_merged, in this order.
--                      All sixteen kinds are in the enum now, so 0023 adds no
--                      value. This migration's admin_action_shape accepts the
--                      nine kinds above the catalogue ones and refuses the
--                      seven catalogue kinds until 0023 replaces it.
--
-- Table admin_action
--   Domains
--     id        bigint, GENERATED ALWAYS AS IDENTITY: 1 or more, never
--               supplied by the caller.
--     admin_id  bigint, admin.id: the Admin who acted.
--     acted_at  timestamptz, DEFAULT now(): when the action was recorded.
--     kind      admin_action_kind, what the Admin did.
--     All four are NOT NULL.
--   Candidate keys
--     {id}  PRIMARY KEY (admin_action_pkey). The log pages newest first with
--           ORDER BY id DESC and a limit, which the key serves.
--   Functional dependencies
--     The attributes are A = {id, admin_id, acted_at, kind}. {id} determines
--     every attribute, so id -> A, and every left side that contains id is a
--     superkey. No other left side determines an attribute: an Admin acts many
--     times, two actions may share an explicit time or the time now() returns
--     in one transaction, and a kind names many actions. So id -> A is the only
--     FD, and {id} is the only candidate key.
--   Join dependencies
--     The attributes are A above, and {id} is the only candidate key. A
--     component of a JD that lies inside another adds nothing to the join and
--     drops out, so take the components pairwise incomparable. A component that
--     contains {id} determines its row completely, so the JD holds and {id}
--     implies it. A JD whose components all exclude id is refuted by one row
--     per component, each with a fresh id, Admin, time and kind: joining the
--     projections combines one row's id with another row's attributes, and {id}
--     determines a row, so the table holds no such tuple. Therefore a
--     nontrivial JD holds exactly when one of its components contains {id}, and
--     no JD holds that {id} does not imply. The table is in BCNF and 5NF. The
--     binary JDs, whose components are disjoint, are a case of this: the one
--     that holds has {id} in one component and is implied by the key, and all
--     others are refuted by the same witness.
--   Rules
--     admin_id references admin (id) ON DELETE RESTRICT: an action names the
--     Admin who acted, and that Admin is never deleted (0008).
--     admin_action_admin_id_idx serves reading one Admin's actions.
--     admin_action_append_only refuses UPDATE, DELETE and TRUNCATE.
--
-- Tables admin_action_admin, admin_action_client, admin_action_api_key and
-- admin_action_source
--   One row names the one record of its kind that the action touched. An action
--   names at most one record of each kind, so each table is keyed by action_id.
--   A row of admin_action_admin names the Admin the action is about, who need
--   not be the Admin who acted: Ada's admin_disabled action names Grace.
--   Domains
--     action_id   bigint, admin_action.id: the action that names the record.
--                 NOT NULL.
--     admin_id    admin_action_admin: bigint, admin.id, the Admin the action
--                 names. NOT NULL.
--     client_id   admin_action_client: bigint, client.id. NOT NULL.
--     api_key_id  admin_action_api_key: bigint, api_key.id. NOT NULL.
--     source_id   admin_action_source: smallint, source.id. NOT NULL.
--   Candidate keys
--     {action_id}  PRIMARY KEY (<table>_pkey) in each table: each of these
--                  actions names one record of this kind, never two.
--   Functional dependencies
--     action_id determines the record id. The record id determines nothing: one
--     Admin, Client, API key or Source may be named by many actions. So
--     {action_id} is the only candidate key.
--   Join dependencies
--     The attributes are {action_id, record_id}, and {action_id} is the only
--     candidate key. The only nontrivial JD is *[{action_id}][{record_id}]. No
--     key implies it: its two components share no attribute. It does not hold
--     either, and two actions on two different records refute it: the join of
--     the two projections has 4 rows for the table's 2. So no nontrivial JD
--     holds that {action_id} does not imply, and each table is in BCNF and 5NF.
--   Rules
--     action_id references admin_action (id) ON DELETE RESTRICT: a target names
--     an action that exists, and an action is never deleted.
--     The record id references its own table (id) ON DELETE RESTRICT: an Admin,
--     Client, API key or Source named by the log is never deleted while the log
--     names it.
--     An index on the record id shows one record's history:
--     admin_action_admin_admin_id_idx, admin_action_client_client_id_idx,
--     admin_action_api_key_api_key_id_idx and
--     admin_action_source_source_id_idx.
--     admin_action_append_only refuses UPDATE, DELETE and TRUNCATE.
--
-- Table admin_action_storage_budget
--   The parameter of storage_budget_set: the Storage Budget the Admin set.
--   Domains
--     action_id  bigint, admin_action.id NOT NULL.
--     budget     byte_budget from 0010 NOT NULL: a Storage Budget in bytes, a
--                whole number of at least zero. Zero is a valid, exhausted
--                budget.
--   Candidate keys
--     {action_id}  PRIMARY KEY (admin_action_storage_budget_pkey): an action
--                  sets one Storage Budget.
--   Functional dependencies
--     action_id determines budget. budget determines nothing: two actions may
--     set the same budget, so {action_id} is the only candidate key.
--   Join dependencies
--     The attributes are {action_id, budget}, and the only nontrivial JD is
--     *[{action_id}][{budget}]. No key implies it: the components share no
--     attribute. It does not hold either, and two actions with different budgets
--     refute it: the join of the two projections has 4 rows for the table's 2.
--     So no nontrivial JD holds that {action_id} does not imply, and the table
--     is in BCNF and 5NF.
--   Rules
--     action_id references admin_action (id) ON DELETE RESTRICT: a parameter
--     names an action that exists, and an action is never deleted.
--     admin_action_append_only refuses UPDATE, DELETE and TRUNCATE.
--
-- Rules enforced in the database
--   All foreign keys are ON DELETE RESTRICT.
--   admin_action_append_only. UPDATE and DELETE of any row of admin_action and
--   of every admin_action_* table are refused with SQLSTATE 23514
--   (check_violation) and CONSTRAINT = 'admin_action_append_only', and so is
--   TRUNCATE, by a BEFORE TRUNCATE FOR EACH STATEMENT trigger of the same name
--   on every table. A log is written once and read for ever.
--   admin_action_shape. One function, admin_action_shape(), run by the
--   DEFERRABLE INITIALLY DEFERRED constraint trigger admin_action_shape AFTER
--   INSERT on admin_action and on every target and parameter table. At commit it
--   checks that the action the inserted row belongs to (its id for
--   admin_action, its action_id otherwise) has exactly the targets and
--   parameters its kind requires and nothing else:
--
--     kind                                    targets and parameters
--     admin_created, admin_disabled           one admin_action_admin
--     client_registered                       one admin_action_client
--     api_key_issued, api_key_revoked         one admin_action_api_key
--     source_paused, source_resumed           one admin_action_source
--     storage_budget_set                      one admin_action_storage_budget
--     storage_budget_cleared                  none
--     failed_work_retried, record_hidden,     refused until 0023 replaces the
--     record_unhidden, merge_candidate_       function with CREATE OR REPLACE,
--     approved, merge_candidate_rejected,     which also adds the catalogue
--     designers_merged, collections_merged    targets and parameters
--
--   An action whose target is added in a later transaction fails the same check,
--   because a later insert fires the trigger on its own table and the check
--   reads the append-only action again. Every target and parameter table fires
--   it, so an action can be written in any order inside its one transaction.
--   The function is written so that 0023 extends it by replacing it.

CREATE TYPE admin_action_kind AS ENUM (
  'admin_created',
  'admin_disabled',
  'client_registered',
  'api_key_issued',
  'api_key_revoked',
  'source_paused',
  'source_resumed',
  'storage_budget_set',
  'storage_budget_cleared',
  'failed_work_retried',
  'record_hidden',
  'record_unhidden',
  'merge_candidate_approved',
  'merge_candidate_rejected',
  'designers_merged',
  'collections_merged'
);

CREATE TABLE admin_action (
  id bigint GENERATED ALWAYS AS IDENTITY,
  admin_id bigint NOT NULL,
  acted_at timestamptz NOT NULL DEFAULT now(),
  kind admin_action_kind NOT NULL,
  CONSTRAINT admin_action_pkey PRIMARY KEY (id),
  CONSTRAINT admin_action_admin_id_fkey FOREIGN KEY (admin_id)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_admin_id_idx ON admin_action (admin_id);

CREATE TABLE admin_action_admin (
  action_id bigint NOT NULL,
  admin_id bigint NOT NULL,
  CONSTRAINT admin_action_admin_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_admin_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_admin_admin_id_fkey FOREIGN KEY (admin_id)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_admin_admin_id_idx ON admin_action_admin (admin_id);

CREATE TABLE admin_action_client (
  action_id bigint NOT NULL,
  client_id bigint NOT NULL,
  CONSTRAINT admin_action_client_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_client_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_client_client_id_fkey FOREIGN KEY (client_id)
    REFERENCES client (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_client_client_id_idx ON admin_action_client (client_id);

CREATE TABLE admin_action_api_key (
  action_id bigint NOT NULL,
  api_key_id bigint NOT NULL,
  CONSTRAINT admin_action_api_key_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_api_key_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_api_key_api_key_id_fkey FOREIGN KEY (api_key_id)
    REFERENCES api_key (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_api_key_api_key_id_idx
  ON admin_action_api_key (api_key_id);

CREATE TABLE admin_action_source (
  action_id bigint NOT NULL,
  source_id smallint NOT NULL,
  CONSTRAINT admin_action_source_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_source_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT,
  CONSTRAINT admin_action_source_source_id_fkey FOREIGN KEY (source_id)
    REFERENCES source (id) ON DELETE RESTRICT
);

CREATE INDEX admin_action_source_source_id_idx ON admin_action_source (source_id);

CREATE TABLE admin_action_storage_budget (
  action_id bigint NOT NULL,
  budget byte_budget NOT NULL,
  CONSTRAINT admin_action_storage_budget_pkey PRIMARY KEY (action_id),
  CONSTRAINT admin_action_storage_budget_action_id_fkey FOREIGN KEY (action_id)
    REFERENCES admin_action (id) ON DELETE RESTRICT
);

CREATE FUNCTION refuse_admin_action_write() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION '% is append-only: % is refused', TG_TABLE_NAME, TG_OP
    USING ERRCODE = '23514', CONSTRAINT = 'admin_action_append_only';
END
$$;

CREATE FUNCTION refuse_admin_action_truncate() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION '% is append-only: TRUNCATE is refused', TG_TABLE_NAME
    USING ERRCODE = '23514', CONSTRAINT = 'admin_action_append_only';
END
$$;

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_admin
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_admin
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_client
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_client
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_api_key
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_api_key
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_source
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_source
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE TRIGGER admin_action_append_only
  BEFORE UPDATE OR DELETE ON admin_action_storage_budget
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_action_write();

CREATE TRIGGER admin_action_append_only_truncate
  BEFORE TRUNCATE ON admin_action_storage_budget
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_action_truncate();

CREATE FUNCTION admin_action_shape() RETURNS trigger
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
  targets int;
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

  targets := admin_targets + client_targets + api_key_targets
             + source_targets + budget_targets;

  wrong := CASE
    WHEN what IN ('admin_created', 'admin_disabled') THEN
      admin_targets <> 1 OR targets <> 1
    WHEN what = 'client_registered' THEN
      client_targets <> 1 OR targets <> 1
    WHEN what IN ('api_key_issued', 'api_key_revoked') THEN
      api_key_targets <> 1 OR targets <> 1
    WHEN what IN ('source_paused', 'source_resumed') THEN
      source_targets <> 1 OR targets <> 1
    WHEN what = 'storage_budget_set' THEN
      budget_targets <> 1 OR targets <> 1
    WHEN what = 'storage_budget_cleared' THEN
      targets <> 0
    ELSE
      true
  END;

  IF wrong THEN
    RAISE EXCEPTION
      'admin action % of kind % has % admin, % client, % api key, % source and'
      ' % storage budget target(s), which its kind does not allow',
      action, what, admin_targets, client_targets, api_key_targets,
      source_targets, budget_targets
      USING ERRCODE = '23514', CONSTRAINT = 'admin_action_shape';
  END IF;

  RETURN NULL;
END
$$;

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_admin
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_client
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_api_key
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_source
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

CREATE CONSTRAINT TRIGGER admin_action_shape
  AFTER INSERT ON admin_action_storage_budget
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION admin_action_shape();

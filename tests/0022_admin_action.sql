-- Tests for migration 0022: the audit log of Admin actions.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A deterministic argon2id PHC string from a seed, as 0008's tests make one.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

-- A deterministic sha256 digest from a seed, as 0009's tests make one.
CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- or rule that refused it. An empty constraint name is how a NOT NULL violation
-- (23502) and a type error (22P02) report themselves; every trigger here names
-- its rule in its RAISE, so a trigger's refusal pins the rule name.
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

-- Run the statements that build one action, then force the deferred shape check,
-- and require the check to refuse it. The statements run in a subtransaction, so
-- a refusal leaves nothing behind. The check runs at the commit of the
-- transaction that writes an action, and SET CONSTRAINTS ALL IMMEDIATE is how a
-- test fires it early.
CREATE FUNCTION pg_temp.refused_shape(steps text[]) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  state text;
  came_from text;
  step text;
BEGIN
  BEGIN
    FOREACH step IN ARRAY steps LOOP
      EXECUTE step;
    END LOOP;
    SET CONSTRAINTS ALL IMMEDIATE;
  EXCEPTION WHEN others THEN
    GET STACKED DIAGNOSTICS
      state = RETURNED_SQLSTATE,
      came_from = CONSTRAINT_NAME;
    IF state IS DISTINCT FROM '23514' THEN
      RAISE EXCEPTION 'refused with SQLSTATE %, expected 23514: %',
        state, array_to_string(steps, '; ');
    END IF;
    IF coalesce(came_from, '') IS DISTINCT FROM 'admin_action_shape' THEN
      RAISE EXCEPTION 'refused by constraint %, expected admin_action_shape: %',
        quote_literal(coalesce(came_from, '')),
        array_to_string(steps, '; ');
    END IF;
    RETURN;
  END;
  RAISE EXCEPTION 'the shape was accepted: %', array_to_string(steps, '; ');
END
$$;

-- The records the actions of this file name: two Admins, a Client with two API
-- keys, and a Source.
INSERT INTO admin (login, password_hash)
VALUES ('ada', pg_temp.phc('ada')), ('grace', pg_temp.phc('grace'));

INSERT INTO client (name) VALUES ('main-frontend');

INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('key one'), 'rk_live'
  FROM client WHERE name = 'main-frontend';

INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('key two'), 'rk_live'
  FROM client WHERE name = 'main-frontend';

INSERT INTO source (name) VALUES ('firstview');

CREATE TEMP TABLE record_ids (label text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO record_ids
SELECT 'admin:ada', id FROM admin WHERE login = 'ada'
UNION ALL
SELECT 'admin:grace', id FROM admin WHERE login = 'grace'
UNION ALL
SELECT 'client:main-frontend', id FROM client WHERE name = 'main-frontend'
UNION ALL
SELECT 'api_key:key one', id FROM api_key WHERE key_hash = pg_temp.sha('key one')
UNION ALL
SELECT 'api_key:key two', id FROM api_key WHERE key_hash = pg_temp.sha('key two')
UNION ALL
SELECT 'source:firstview', id FROM source WHERE name = 'firstview';

CREATE FUNCTION pg_temp.rid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM record_ids WHERE label = $1 $$;

-- Each kind that names one record is refused at commit with no target at all,
-- with its own target and one more, and with only a target of another kind.
DO $$
DECLARE
  k record;
  actor bigint := pg_temp.rid('admin:ada');
  a_disabled_admin bigint := pg_temp.rid('admin:grace');
  a_client bigint := pg_temp.rid('client:main-frontend');
  a_key bigint := pg_temp.rid('api_key:key one');
  a_revoked_key bigint := pg_temp.rid('api_key:key two');
  a_source bigint := pg_temp.rid('source:firstview');
  action text;
  extra text;
BEGIN
  FOR k IN
    SELECT * FROM (VALUES
      ('admin_created'::admin_action_kind, 'admin_action_admin',
       'admin_id', actor),
      ('admin_disabled', 'admin_action_admin', 'admin_id', a_disabled_admin),
      ('client_registered', 'admin_action_client', 'client_id', a_client),
      ('api_key_issued', 'admin_action_api_key', 'api_key_id', a_key),
      ('api_key_revoked', 'admin_action_api_key', 'api_key_id', a_revoked_key),
      ('source_paused', 'admin_action_source', 'source_id', a_source),
      ('source_resumed', 'admin_action_source', 'source_id', a_source),
      ('storage_budget_set', 'admin_action_storage_budget', 'budget', 1000000)
    ) AS v(kind, target, record_column, record_id)
  LOOP
    action := format(
      'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
      actor, k.kind::text);

    -- a target is missing
    PERFORM pg_temp.refused_shape(ARRAY[action]);

    -- the extra target comes from a different table than the required one
    IF k.target = 'admin_action_client' THEN
      extra := format(
        'INSERT INTO admin_action_source (action_id, source_id)'
        ' SELECT max(id), %s FROM admin_action', a_source);
    ELSE
      extra := format(
        'INSERT INTO admin_action_client (action_id, client_id)'
        ' SELECT max(id), %s FROM admin_action', a_client);
    END IF;

    -- its own target and one more
    PERFORM pg_temp.refused_shape(ARRAY[
      action,
      format('INSERT INTO %I (action_id, %I)'
             ' SELECT max(id), %s FROM admin_action',
             k.target, k.record_column, k.record_id),
      extra]);

    -- only a target of another kind of record
    PERFORM pg_temp.refused_shape(ARRAY[action, extra]);
  END LOOP;
END
$$;

-- storage_budget_cleared takes no target and no parameter, so any target at all
-- is refused.
DO $$
DECLARE
  actor bigint := pg_temp.rid('admin:ada');
  a_source bigint := pg_temp.rid('source:firstview');
  action text;
BEGIN
  action := format(
    'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
    actor, 'storage_budget_cleared');

  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_source (action_id, source_id)'
           ' SELECT max(id), %s FROM admin_action', a_source)]);

  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    'INSERT INTO admin_action_storage_budget (action_id, budget)'
    ' SELECT max(id), 1000000 FROM admin_action']);
END
$$;

-- The seven catalogue kinds are enum values now, so 0023 adds none, but until
-- 0023 replaces admin_action_shape the check refuses them.
DO $$
DECLARE
  k admin_action_kind;
  actor bigint := pg_temp.rid('admin:ada');
BEGIN
  FOREACH k IN ARRAY ARRAY[
    'failed_work_retried', 'record_hidden', 'record_unhidden',
    'merge_candidate_approved', 'merge_candidate_rejected',
    'designers_merged', 'collections_merged'
  ]::admin_action_kind[] LOOP
    PERFORM pg_temp.refused_shape(ARRAY[
      format('INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
             actor, k::text)]);
  END LOOP;
END
$$;

-- An action names an existing Admin, and a target names an existing action and
-- an existing record.
SELECT pg_temp.refused(
  format('INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
         999999999, 'client_registered'),
  '23503', 'admin_action_admin_id_fkey');

SELECT pg_temp.refused(
  format('WITH a AS (INSERT INTO admin_action (admin_id, kind)'
         ' VALUES (%s, %L) RETURNING id)'
         ' INSERT INTO admin_action_source (action_id, source_id)'
         ' SELECT a.id + 1000000, %s FROM a',
         pg_temp.rid('admin:ada'), 'source_paused',
         pg_temp.rid('source:firstview')),
  '23503', 'admin_action_source_action_id_fkey');

SELECT pg_temp.refused(
  format('WITH a AS (INSERT INTO admin_action (admin_id, kind)'
         ' VALUES (%s, %L) RETURNING id)'
         ' INSERT INTO admin_action_source (action_id, source_id)'
         ' SELECT a.id, 9999 FROM a',
         pg_temp.rid('admin:ada'), 'source_paused'),
  '23503', 'admin_action_source_source_id_fkey');

-- Every column of an action and of a target is NOT NULL.
SELECT pg_temp.refused(
  format('INSERT INTO admin_action (admin_id, kind) VALUES (NULL, %L)',
         'client_registered'),
  '23502', '');

SELECT pg_temp.refused(
  format('INSERT INTO admin_action (admin_id, kind, acted_at)'
         ' VALUES (%s, %L, NULL)',
         pg_temp.rid('admin:ada'), 'client_registered'),
  '23502', '');

SELECT pg_temp.refused(
  format('INSERT INTO admin_action (admin_id) VALUES (%s)',
         pg_temp.rid('admin:ada')),
  '23502', '');

SELECT pg_temp.refused(
  format('WITH a AS (INSERT INTO admin_action (admin_id, kind)'
         ' VALUES (%s, %L) RETURNING id)'
         ' INSERT INTO admin_action_source (action_id, source_id)'
         ' SELECT a.id, NULL FROM a',
         pg_temp.rid('admin:ada'), 'source_paused'),
  '23502', '');

-- kind is the enum, so a kind that is not one of its values is refused.
SELECT pg_temp.refused(
  format('INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
         pg_temp.rid('admin:ada'), 'admin_deleted'),
  '22P02', '');

-- The Storage Budget is 0010's byte_budget, so it cannot be negative.
SELECT pg_temp.refused(
  format('WITH a AS (INSERT INTO admin_action (admin_id, kind)'
         ' VALUES (%s, %L) RETURNING id)'
         ' INSERT INTO admin_action_storage_budget (action_id, budget)'
         ' SELECT a.id, -1 FROM a',
         pg_temp.rid('admin:ada'), 'storage_budget_set'),
  '23514', 'byte_budget_non_negative');

-- Every kind this migration accepts commits with exactly the target or
-- parameter its kind requires.
INSERT INTO admin_action (admin_id, kind) VALUES
  (pg_temp.rid('admin:ada'), 'admin_created'),
  (pg_temp.rid('admin:ada'), 'admin_disabled'),
  (pg_temp.rid('admin:ada'), 'client_registered'),
  (pg_temp.rid('admin:ada'), 'api_key_issued'),
  (pg_temp.rid('admin:ada'), 'api_key_revoked'),
  (pg_temp.rid('admin:ada'), 'source_paused'),
  (pg_temp.rid('admin:ada'), 'source_resumed'),
  (pg_temp.rid('admin:ada'), 'storage_budget_set'),
  (pg_temp.rid('admin:ada'), 'storage_budget_cleared');

INSERT INTO admin_action_admin (action_id, admin_id)
SELECT a.id, pg_temp.rid('admin:ada')
  FROM admin_action a WHERE a.kind = 'admin_created';

INSERT INTO admin_action_admin (action_id, admin_id)
SELECT a.id, pg_temp.rid('admin:grace')
  FROM admin_action a WHERE a.kind = 'admin_disabled';

INSERT INTO admin_action_client (action_id, client_id)
SELECT a.id, pg_temp.rid('client:main-frontend')
  FROM admin_action a WHERE a.kind = 'client_registered';

INSERT INTO admin_action_api_key (action_id, api_key_id)
SELECT a.id, pg_temp.rid('api_key:key one')
  FROM admin_action a WHERE a.kind = 'api_key_issued';

INSERT INTO admin_action_api_key (action_id, api_key_id)
SELECT a.id, pg_temp.rid('api_key:key two')
  FROM admin_action a WHERE a.kind = 'api_key_revoked';

INSERT INTO admin_action_source (action_id, source_id)
SELECT a.id, pg_temp.rid('source:firstview')
  FROM admin_action a WHERE a.kind = 'source_paused';

INSERT INTO admin_action_source (action_id, source_id)
SELECT a.id, pg_temp.rid('source:firstview')
  FROM admin_action a WHERE a.kind = 'source_resumed';

INSERT INTO admin_action_storage_budget (action_id, budget)
SELECT a.id, 1000000
  FROM admin_action a WHERE a.kind = 'storage_budget_set';

-- The shape check is deferred, so this is where the nine actions commit.
SET CONSTRAINTS ALL IMMEDIATE;

CREATE TEMP TABLE action_ids AS
SELECT kind, min(id) AS id FROM admin_action GROUP BY kind;

CREATE FUNCTION pg_temp.act(k admin_action_kind) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM action_ids WHERE kind = $1 $$;

-- Each action carries its own target, its parameter where its kind has one, and
-- nothing else; acted_at is recorded by its default.
DO $$
DECLARE
  total bigint;
  acted timestamptz;
  named bigint;
  got_budget bigint;
  leftovers bigint;
BEGIN
  SELECT count(*) INTO total FROM admin_action;
  IF total <> 9 THEN
    RAISE EXCEPTION 'the nine actions left % row(s), expected 9', total;
  END IF;

  SELECT acted_at INTO acted
    FROM admin_action WHERE id = pg_temp.act('admin_created');
  IF acted IS NULL THEN
    RAISE EXCEPTION 'acted_at was not defaulted';
  END IF;

  SELECT admin_id INTO named FROM admin_action_admin
   WHERE action_id = pg_temp.act('admin_created');
  IF named IS DISTINCT FROM pg_temp.rid('admin:ada') THEN
    RAISE EXCEPTION 'admin_created named Admin %, expected ada', named;
  END IF;

  SELECT admin_id INTO named FROM admin_action_admin
   WHERE action_id = pg_temp.act('admin_disabled');
  IF named IS DISTINCT FROM pg_temp.rid('admin:grace') THEN
    RAISE EXCEPTION 'admin_disabled named Admin %, expected grace', named;
  END IF;

  SELECT client_id INTO named FROM admin_action_client
   WHERE action_id = pg_temp.act('client_registered');
  IF named IS DISTINCT FROM pg_temp.rid('client:main-frontend') THEN
    RAISE EXCEPTION 'client_registered named Client %, expected main-frontend',
      named;
  END IF;

  SELECT api_key_id INTO named FROM admin_action_api_key
   WHERE action_id = pg_temp.act('api_key_issued');
  IF named IS DISTINCT FROM pg_temp.rid('api_key:key one') THEN
    RAISE EXCEPTION 'api_key_issued named key %, expected key one', named;
  END IF;

  SELECT api_key_id INTO named FROM admin_action_api_key
   WHERE action_id = pg_temp.act('api_key_revoked');
  IF named IS DISTINCT FROM pg_temp.rid('api_key:key two') THEN
    RAISE EXCEPTION 'api_key_revoked named key %, expected key two', named;
  END IF;

  SELECT source_id INTO named FROM admin_action_source
   WHERE action_id = pg_temp.act('source_paused');
  IF named IS DISTINCT FROM pg_temp.rid('source:firstview') THEN
    RAISE EXCEPTION 'source_paused named Source %, expected firstview', named;
  END IF;

  SELECT source_id INTO named FROM admin_action_source
   WHERE action_id = pg_temp.act('source_resumed');
  IF named IS DISTINCT FROM pg_temp.rid('source:firstview') THEN
    RAISE EXCEPTION 'source_resumed named Source %, expected firstview', named;
  END IF;

  SELECT budget INTO got_budget FROM admin_action_storage_budget
   WHERE action_id = pg_temp.act('storage_budget_set');
  IF got_budget IS DISTINCT FROM 1000000 THEN
    RAISE EXCEPTION 'storage_budget_set recorded %, expected 1000000',
      got_budget;
  END IF;

  SELECT count(*) INTO leftovers
    FROM (SELECT action_id FROM admin_action_admin
          UNION ALL SELECT action_id FROM admin_action_client
          UNION ALL SELECT action_id FROM admin_action_api_key
          UNION ALL SELECT action_id FROM admin_action_source
          UNION ALL SELECT action_id FROM admin_action_storage_budget) t
   WHERE t.action_id = pg_temp.act('storage_budget_cleared');
  IF leftovers <> 0 THEN
    RAISE EXCEPTION 'storage_budget_cleared has % target row(s), expected none',
      leftovers;
  END IF;
END
$$;

-- The log is append-only: no row of the header or of a target table is updated
-- or deleted.
SELECT pg_temp.refused(
  format('UPDATE admin_action SET acted_at = acted_at + interval %L'
         ' WHERE id = %s', '1 hour', pg_temp.act('client_registered')),
  '23514', 'admin_action_append_only');

SELECT pg_temp.refused(
  format('DELETE FROM admin_action WHERE id = %s',
         pg_temp.act('client_registered')),
  '23514', 'admin_action_append_only');

SELECT pg_temp.refused(
  format('UPDATE admin_action_client SET client_id = client_id'
         ' WHERE action_id = %s', pg_temp.act('client_registered')),
  '23514', 'admin_action_append_only');

SELECT pg_temp.refused(
  format('DELETE FROM admin_action_client WHERE action_id = %s',
         pg_temp.act('client_registered')),
  '23514', 'admin_action_append_only');

-- TRUNCATE is refused too, by a statement-level trigger, on the header and on a
-- target table.
SELECT pg_temp.refused(
  'TRUNCATE admin_action CASCADE',
  '23514', 'admin_action_append_only');

SELECT pg_temp.refused(
  'TRUNCATE admin_action_client',
  '23514', 'admin_action_append_only');

SELECT pg_temp.refused(
  'TRUNCATE admin_action_storage_budget',
  '23514', 'admin_action_append_only');

-- An entry may name a disabled Admin and a revoked key: disabling and revoking
-- keep the row, which is why the log can name it.
INSERT INTO admin_disabled (admin_id) VALUES (pg_temp.rid('admin:grace'));
INSERT INTO api_key_revoked (api_key_id) VALUES (pg_temp.rid('api_key:key two'));

CREATE TEMP TABLE later_actions (label text PRIMARY KEY, id bigint NOT NULL);

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin:ada'), 'admin_disabled')
  RETURNING id
), t AS (
  INSERT INTO admin_action_admin (action_id, admin_id)
  SELECT a.id, pg_temp.rid('admin:grace') FROM a
  RETURNING action_id
)
INSERT INTO later_actions
SELECT 'disabled', action_id FROM t;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin:ada'), 'api_key_revoked')
  RETURNING id
), t AS (
  INSERT INTO admin_action_api_key (action_id, api_key_id)
  SELECT a.id, pg_temp.rid('api_key:key two') FROM a
  RETURNING action_id
)
INSERT INTO later_actions
SELECT 'revoked', action_id FROM t;

DO $$
DECLARE
  got text;
  found bigint;
BEGIN
  SELECT d.login INTO got
    FROM admin_action a
    JOIN admin_action_admin t ON t.action_id = a.id
    JOIN admin d ON d.id = t.admin_id
    JOIN admin_disabled dis ON dis.admin_id = d.id
   WHERE a.id = (SELECT id FROM later_actions WHERE label = 'disabled');
  IF got IS DISTINCT FROM 'grace' THEN
    RAISE EXCEPTION 'the entry names Admin %, expected the disabled grace', got;
  END IF;

  SELECT c.name INTO got
    FROM admin_action a
    JOIN admin_action_api_key t ON t.action_id = a.id
    JOIN api_key k ON k.id = t.api_key_id
    JOIN client c ON c.id = k.client_id
    JOIN api_key_revoked r ON r.api_key_id = k.id
   WHERE a.id = (SELECT id FROM later_actions WHERE label = 'revoked');
  IF got IS DISTINCT FROM 'main-frontend' THEN
    RAISE EXCEPTION 'the entry names Client %, expected the revoked key''s'
                    ' main-frontend', got;
  END IF;

  SELECT count(*) INTO found FROM later_actions;
  IF found <> 2 THEN
    RAISE EXCEPTION 'the later actions left % row(s), expected 2', found;
  END IF;
END
$$;

-- The records the entries name are never deleted, and neither are the entries
-- that name them.
SELECT pg_temp.refused(
  format('DELETE FROM admin WHERE id = %s', pg_temp.rid('admin:grace')),
  '23514', 'admin_never_deleted');

SELECT pg_temp.refused(
  format('DELETE FROM api_key WHERE id = %s', pg_temp.rid('api_key:key two')),
  '23514', 'api_key_never_deleted');

SELECT pg_temp.refused(
  format('DELETE FROM admin_action WHERE id = %s',
         (SELECT id FROM later_actions WHERE label = 'disabled')),
  '23514', 'admin_action_append_only');

SELECT pg_temp.refused(
  format('DELETE FROM admin_action_admin WHERE admin_id = %s',
         pg_temp.rid('admin:grace')),
  '23514', 'admin_action_append_only');

SELECT pg_temp.refused(
  format('DELETE FROM admin_action_api_key WHERE api_key_id = %s',
         pg_temp.rid('api_key:key two')),
  '23514', 'admin_action_append_only');

-- The rows are append-only, so a target added after an action's own check has
-- passed fails the same check: storage_budget_cleared accepts no target at all.
SET CONSTRAINTS ALL DEFERRED;

INSERT INTO admin_action (admin_id, kind)
VALUES (pg_temp.rid('admin:ada'), 'storage_budget_cleared');

SET CONSTRAINTS ALL IMMEDIATE;

CREATE TEMP TABLE cleared_action AS
SELECT max(id) AS id FROM admin_action;

SELECT pg_temp.refused(
  format('INSERT INTO admin_action_source (action_id, source_id)'
         ' VALUES (%s, %s)',
         (SELECT id FROM cleared_action),
         pg_temp.rid('source:firstview')),
  '23514', 'admin_action_shape');

-- The refusals changed nothing: every action written above remains, with its
-- target, and the disabled Admin and revoked key remain.
DO $$
DECLARE
  actions bigint;
  admin_targets bigint;
  key_targets bigint;
BEGIN
  SELECT count(*) INTO actions FROM admin_action;
  IF actions <> 12 THEN
    RAISE EXCEPTION 'the refusals left % action(s), expected 12', actions;
  END IF;

  SELECT count(*) INTO admin_targets FROM admin_action_admin;
  IF admin_targets <> 3 THEN
    RAISE EXCEPTION 'the refusals left % Admin target(s), expected 3',
      admin_targets;
  END IF;

  SELECT count(*) INTO key_targets FROM admin_action_api_key;
  IF key_targets <> 3 THEN
    RAISE EXCEPTION 'the refusals left % API key target(s), expected 3',
      key_targets;
  END IF;
END
$$;

ROLLBACK;

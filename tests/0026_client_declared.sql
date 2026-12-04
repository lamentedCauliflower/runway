-- Tests for migration 0026: Declared Clients.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A deterministic sha256 digest from a seed, as tests/0009_client.sql makes it.
CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- that refused it. An empty constraint name is how a NOT NULL violation (23502)
-- and a GENERATED ALWAYS identity violation (428C9) report themselves; every
-- trigger here names its rule in its RAISE, so a trigger's refusal pins the
-- rule name.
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

-- A Client and its API keys as one text value, so an assertion can prove that
-- declaring or undeclaring changed neither the Client's row nor its keys.
CREATE FUNCTION pg_temp.client_snapshot(wanted text) RETURNS text
  LANGUAGE sql STABLE
AS $$
  SELECT c.id || '|' || c.name || '|' || c.created_at::text || '|' ||
         coalesce(string_agg(
           k.id || ':' || encode(k.key_hash, 'hex') || ':' || k.prefix || ':' ||
           k.created_at::text || ':' || coalesce(r.revoked_at::text, ''),
           ',' ORDER BY k.id), '')
    FROM client AS c
    LEFT JOIN api_key AS k ON k.client_id = c.id
    LEFT JOIN api_key_revoked AS r ON r.api_key_id = k.id
   WHERE c.name = wanted
   GROUP BY c.id, c.name, c.created_at
$$;

-- Three Clients registered in the Console, and the ids the file names, so no
-- assertion has to guess a generated id.
INSERT INTO client (name)
VALUES ('main-frontend'), ('admin-console'), ('never-declared');

CREATE TEMP TABLE client_ids (name text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO client_ids SELECT name, id FROM client;
CREATE FUNCTION pg_temp.cid(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM client_ids WHERE name = $1 $$;

-- main-frontend has two keys, one of them already revoked; the other Clients
-- have one live key each.
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('key one'), 'rk_live'
  FROM client WHERE name = 'main-frontend';
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('key two'), 'rk_live'
  FROM client WHERE name = 'main-frontend';
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('key three'), 'ct_live'
  FROM client WHERE name = 'admin-console';
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('key four'), 'ct_live'
  FROM client WHERE name = 'never-declared';

INSERT INTO api_key_revoked (api_key_id)
SELECT id FROM api_key WHERE key_hash = pg_temp.sha('key one');

-- The state before any Client is declared.
CREATE TEMP TABLE snapshots (label text PRIMARY KEY, value text NOT NULL);
INSERT INTO snapshots
VALUES
  ('main-frontend', pg_temp.client_snapshot('main-frontend')),
  ('admin-console', pg_temp.client_snapshot('admin-console')),
  ('never-declared', pg_temp.client_snapshot('never-declared'));

-- No Client is Declared yet, and the Console's Clients are untouched.
DO $$
DECLARE
  marks bigint;
BEGIN
  SELECT count(*) INTO marks FROM client_declared;
  IF marks <> 0 THEN
    RAISE EXCEPTION 'the schema starts with % Declared Clients, expected none',
      marks;
  END IF;
END
$$;

-- Declaring a Client registered in the Console is one INSERT of its row.
INSERT INTO client_declared (client_id) VALUES (pg_temp.cid('main-frontend'));

DO $$
DECLARE
  marks bigint;
  found bigint;
  entries bigint;
BEGIN
  SELECT count(*) INTO marks
    FROM client_declared WHERE client_id = pg_temp.cid('main-frontend');
  IF marks <> 1 THEN
    RAISE EXCEPTION 'declaring main-frontend left % marks, expected 1', marks;
  END IF;

  IF pg_temp.client_snapshot('main-frontend') IS DISTINCT FROM
     (SELECT value FROM snapshots WHERE label = 'main-frontend') THEN
    RAISE EXCEPTION 'declaring main-frontend changed the Client or its keys';
  END IF;

  SELECT api_key_client(pg_temp.sha('key two')) INTO found;
  IF found IS DISTINCT FROM pg_temp.cid('main-frontend') THEN
    RAISE EXCEPTION 'a live key of a Declared Client named Client %, expected %',
      found, pg_temp.cid('main-frontend');
  END IF;

  SELECT api_key_client(pg_temp.sha('key one')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'a revoked key of a Declared Client named Client %',
      found;
  END IF;

  SELECT count(*) INTO entries FROM admin_action;
  IF entries <> 0 THEN
    RAISE EXCEPTION 'declaring a Client wrote % audit entries, expected none',
      entries;
  END IF;
END
$$;

-- Declaring the same Client twice is refused by the primary key.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    format('INSERT INTO client_declared (client_id) VALUES (%s)',
           pg_temp.cid('main-frontend')),
    '23505', 'client_declared_pkey');
END
$$;

-- Undeclaring is one DELETE of the row. The Client stays registered and its
-- keys are exactly as they were.
DELETE FROM client_declared WHERE client_id = pg_temp.cid('main-frontend');

DO $$
DECLARE
  marks bigint;
  found bigint;
BEGIN
  SELECT count(*) INTO marks
    FROM client_declared WHERE client_id = pg_temp.cid('main-frontend');
  IF marks <> 0 THEN
    RAISE EXCEPTION 'undeclaring main-frontend left % marks, expected none',
      marks;
  END IF;

  IF pg_temp.client_snapshot('main-frontend') IS DISTINCT FROM
     (SELECT value FROM snapshots WHERE label = 'main-frontend') THEN
    RAISE EXCEPTION 'undeclaring main-frontend changed the Client or its keys';
  END IF;

  SELECT api_key_client(pg_temp.sha('key two')) INTO found;
  IF found IS DISTINCT FROM pg_temp.cid('main-frontend') THEN
    RAISE EXCEPTION 'undeclaring broke a live key: it named Client %, expected %',
      found, pg_temp.cid('main-frontend');
  END IF;
END
$$;

-- The Console can manage the Client again: issue a key, use it, revoke it.
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('key after undeclare'), 'ct_live'
  FROM client WHERE name = 'main-frontend';

DO $$
DECLARE
  found bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('key after undeclare')) INTO found;
  IF found IS DISTINCT FROM pg_temp.cid('main-frontend') THEN
    RAISE EXCEPTION 'a key issued after undeclaring named Client %, expected %',
      found, pg_temp.cid('main-frontend');
  END IF;
END
$$;

INSERT INTO api_key_revoked (api_key_id)
SELECT id FROM api_key WHERE key_hash = pg_temp.sha('key after undeclare');

DO $$
DECLARE
  found bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('key after undeclare')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'a key revoked after undeclaring still named Client %',
      found;
  END IF;
END
$$;

-- A Client the configuration never declares registers, issues and revokes keys
-- exactly as before 0026, and never gains a Declared mark.
DO $$
DECLARE
  marks bigint;
  found bigint;
BEGIN
  SELECT count(*) INTO marks
    FROM client_declared WHERE client_id = pg_temp.cid('never-declared');
  IF marks <> 0 THEN
    RAISE EXCEPTION 'the Console Client never-declared has % marks, expected none',
      marks;
  END IF;

  SELECT api_key_client(pg_temp.sha('key four')) INTO found;
  IF found IS DISTINCT FROM pg_temp.cid('never-declared') THEN
    RAISE EXCEPTION 'the Console key named Client %, expected %',
      found, pg_temp.cid('never-declared');
  END IF;
END
$$;

INSERT INTO api_key_revoked (api_key_id)
SELECT id FROM api_key WHERE key_hash = pg_temp.sha('key four');

DO $$
DECLARE
  found bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('key four')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'the revoked Console key still named Client %', found;
  END IF;
END
$$;

-- never-declared as it stands after the Console revoked its key, so the end of
-- the file can prove that declaring another Client left it alone.
INSERT INTO snapshots
VALUES ('never-declared settled', pg_temp.client_snapshot('never-declared'));

-- A Declared mark names a Client who exists.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    'INSERT INTO client_declared (client_id) VALUES (999999999)',
    '23503', 'client_declared_client_id_fkey');
END
$$;

-- Declare a Client so that UPDATE, TRUNCATE and DELETE have a mark to act on.
INSERT INTO client_declared (client_id) VALUES (pg_temp.cid('admin-console'));

-- A Declared mark is never updated, not even to the same value.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    format('UPDATE client_declared SET client_id = %s WHERE client_id = %s',
           pg_temp.cid('main-frontend'), pg_temp.cid('admin-console')),
    '23514', 'client_declared_immutable');

  PERFORM pg_temp.refused(
    format('UPDATE client_declared SET client_id = client_id'
           ' WHERE client_id = %s', pg_temp.cid('admin-console')),
    '23514', 'client_declared_immutable');
END
$$;

-- TRUNCATE cannot undeclare every Client at once. Since 0027,
-- api_key_declared_client_id_fkey refers to client_declared, so PostgreSQL
-- refuses the TRUNCATE itself (0A000) before any trigger runs.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    'TRUNCATE client_declared',
    '0A000', '');
END
$$;

-- With nothing referring to client_declared, 0026's statement-level trigger
-- still refuses it. The DROP is rolled back with the rest of this file, and
-- no assertion below writes an api_key_declared row.
ALTER TABLE api_key_declared DROP CONSTRAINT api_key_declared_client_id_fkey;
DO $$
BEGIN
  PERFORM pg_temp.refused(
    'TRUNCATE client_declared',
    '23514', 'client_declared_immutable');
END
$$;

-- A Declared Client still cannot be deleted.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    format('DELETE FROM client WHERE id = %s', pg_temp.cid('admin-console')),
    '23514', 'client_never_deleted');
END
$$;

-- Undeclaring, then deleting, still cannot delete the Client.
DELETE FROM client_declared WHERE client_id = pg_temp.cid('admin-console');

DO $$
BEGIN
  PERFORM pg_temp.refused(
    format('DELETE FROM client WHERE id = %s', pg_temp.cid('admin-console')),
    '23514', 'client_never_deleted');

  IF pg_temp.client_snapshot('admin-console') IS DISTINCT FROM
     (SELECT value FROM snapshots WHERE label = 'admin-console') THEN
    RAISE EXCEPTION 'undeclaring admin-console changed the Client or its keys';
  END IF;
END
$$;

-- The foreign key keeps the mark inside client, and its delete action is
-- RESTRICT, so a Client cannot be removed while a mark names it.
DO $$
DECLARE
  delete_action text;
BEGIN
  SELECT confdeltype::text INTO delete_action
    FROM pg_constraint
   WHERE conrelid = 'client_declared'::regclass
     AND conname = 'client_declared_client_id_fkey'
     AND contype = 'f';
  IF delete_action IS DISTINCT FROM 'r' THEN
    RAISE EXCEPTION
      'client_declared_client_id_fkey has delete action %, expected RESTRICT',
      coalesce(delete_action, 'no such constraint');
  END IF;
END
$$;

-- Nothing above changed a Client or its keys apart from the keys this file
-- issued on purpose, and no declaration wrote an audit entry.
DO $$
DECLARE
  entries bigint;
BEGIN
  SELECT count(*) INTO entries FROM admin_action;
  IF entries <> 0 THEN
    RAISE EXCEPTION 'declaring and undeclaring wrote % audit entries, expected none',
      entries;
  END IF;

  IF pg_temp.client_snapshot('never-declared') IS DISTINCT FROM
     (SELECT value FROM snapshots WHERE label = 'never-declared settled') THEN
    RAISE EXCEPTION 'declaring another Client changed never-declared or its keys';
  END IF;
END
$$;

ROLLBACK;

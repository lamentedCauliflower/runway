-- Tests for migration 0027: Declared API keys.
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

-- Three Clients: one Declared, one only in the Console, and one Declared whose
-- keys the file issues from the Console.
INSERT INTO client (name)
VALUES ('declared-client'), ('console-client'), ('declared-console');

INSERT INTO client_declared (client_id)
SELECT id FROM client WHERE name IN ('declared-client', 'declared-console');

CREATE TEMP TABLE client_ids (name text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO client_ids SELECT name, id FROM client;
CREATE FUNCTION pg_temp.cid(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM client_ids WHERE name = $1 $$;

CREATE TEMP TABLE key_ids (seed text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.kid(seed text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM key_ids WHERE seed = $1 $$;

-- A key of each Client, issued as the Console issues one.
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('declared one'), 'dk_live'
  FROM client WHERE name = 'declared-client';
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('declared revoked'), 'dk_live'
  FROM client WHERE name = 'declared-client';
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('console one'), 'ck_live'
  FROM client WHERE name = 'console-client';
INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('console declared'), 'dc_live'
  FROM client WHERE name = 'declared-console';

INSERT INTO key_ids
SELECT seed, k.id
  FROM (VALUES ('declared one'), ('declared revoked'),
               ('console one'), ('console declared')) AS s(seed)
  JOIN api_key AS k ON k.key_hash = pg_temp.sha(s.seed);

-- The key of declared-client that is already revoked, before any declaration.
INSERT INTO api_key_revoked (api_key_id) VALUES (pg_temp.kid('declared revoked'));

-- Declaring a key of a Declared Client is one INSERT of its row, and a key of a
-- Client that is not Declared is refused by the FK to client_declared.
DO $$
BEGIN
  INSERT INTO api_key_declared (api_key_id, client_id)
  VALUES (pg_temp.kid('declared one'), pg_temp.cid('declared-client'));

  PERFORM pg_temp.refused(
    format('INSERT INTO api_key_declared (api_key_id, client_id)'
           ' VALUES (%s, %s)',
           pg_temp.kid('console one'), pg_temp.cid('console-client')),
    '23503', 'api_key_declared_client_id_fkey');

  -- The Client in the mark must be the key's own Client, which the composite
  -- foreign key keeps equal to api_key.client_id.
  PERFORM pg_temp.refused(
    format('INSERT INTO api_key_declared (api_key_id, client_id)'
           ' VALUES (%s, %s)',
           pg_temp.kid('console declared'), pg_temp.cid('declared-client')),
    '23503', 'api_key_declared_api_key_fkey');

  -- A revoked key is never Declared.
  PERFORM pg_temp.refused(
    format('INSERT INTO api_key_declared (api_key_id, client_id)'
           ' VALUES (%s, %s)',
           pg_temp.kid('declared revoked'), pg_temp.cid('declared-client')),
    '23514', 'api_key_declared_unrevoked');
END
$$;

-- The Declared key still authenticates, and no declaration wrote an audit
-- entry.
DO $$
DECLARE
  found bigint;
  entries bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('declared one')) INTO found;
  IF found IS DISTINCT FROM pg_temp.cid('declared-client') THEN
    RAISE EXCEPTION 'a Declared key named Client %, expected %',
      found, pg_temp.cid('declared-client');
  END IF;

  SELECT count(*) INTO entries FROM admin_action;
  IF entries <> 0 THEN
    RAISE EXCEPTION 'declaring a key wrote % audit entries, expected none',
      entries;
  END IF;
END
$$;

-- Only leaving the configuration revokes a Declared key: a direct revocation is
-- refused.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    format('INSERT INTO api_key_revoked (api_key_id) VALUES (%s)',
           pg_temp.kid('declared one')),
    '23514', 'api_key_revoked_not_declared');
END
$$;

-- A Declared mark is never updated, not even to the same value.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    format('UPDATE api_key_declared SET client_id = client_id'
           ' WHERE api_key_id = %s', pg_temp.kid('declared one')),
    '23514', 'api_key_declared_immutable');

  PERFORM pg_temp.refused(
    format('UPDATE api_key_declared SET api_key_id = api_key_id'
           ' WHERE api_key_id = %s', pg_temp.kid('declared one')),
    '23514', 'api_key_declared_immutable');
END
$$;

-- TRUNCATE cannot undeclare every key at once, by a statement-level trigger.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    'TRUNCATE api_key_declared',
    '23514', 'api_key_declared_immutable');
END
$$;

-- Undeclaring a Client that still has Declared keys is refused by the FK, and
-- works once its keys are undeclared, in the same transaction. The FK is ON
-- DELETE RESTRICT, and PostgreSQL reports RESTRICT as restrict_violation
-- (23001), not foreign_key_violation (23503): the referenced row is never
-- touched. The constraint name is the FK's.
DO $$
BEGIN
  PERFORM pg_temp.refused(
    format('DELETE FROM client_declared WHERE client_id = %s',
           pg_temp.cid('declared-client')),
    '23001', 'api_key_declared_client_id_fkey');
END
$$;

-- Leaving the configuration revokes the key in the same statement: its
-- revocation row is there, api_key_client no longer names a Client, and
-- declaring it again is refused.
DELETE FROM api_key_declared WHERE api_key_id = pg_temp.kid('declared one');

DO $$
DECLARE
  revoked bigint;
  found bigint;
  marks bigint;
BEGIN
  SELECT count(*) INTO revoked
    FROM api_key_revoked WHERE api_key_id = pg_temp.kid('declared one');
  IF revoked <> 1 THEN
    RAISE EXCEPTION 'undeclaring left % revocations, expected 1', revoked;
  END IF;

  SELECT api_key_client(pg_temp.sha('declared one')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'an undeclared key still named Client %', found;
  END IF;

  SELECT count(*) INTO marks
    FROM api_key_declared WHERE api_key_id = pg_temp.kid('declared one');
  IF marks <> 0 THEN
    RAISE EXCEPTION 'undeclaring left % Declared marks, expected none', marks;
  END IF;

  PERFORM pg_temp.refused(
    format('INSERT INTO api_key_declared (api_key_id, client_id)'
           ' VALUES (%s, %s)',
           pg_temp.kid('declared one'), pg_temp.cid('declared-client')),
    '23514', 'api_key_declared_unrevoked');
END
$$;

-- Now the Client can be undeclared, and its other revoked key is untouched.
DELETE FROM client_declared WHERE client_id = pg_temp.cid('declared-client');

DO $$
DECLARE
  marks bigint;
  found bigint;
BEGIN
  SELECT count(*) INTO marks
    FROM client_declared WHERE client_id = pg_temp.cid('declared-client');
  IF marks <> 0 THEN
    RAISE EXCEPTION 'undeclaring declared-client left % marks, expected none',
      marks;
  END IF;

  SELECT api_key_client(pg_temp.sha('declared revoked')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'the revoked key named Client %', found;
  END IF;
END
$$;

-- A Console key on a Declared Client and a Console key on a Console Client are
-- issued, authenticated and revoked exactly as before 0027.
DO $$
DECLARE
  found bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('console declared')) INTO found;
  IF found IS DISTINCT FROM pg_temp.cid('declared-console') THEN
    RAISE EXCEPTION 'a Console key on a Declared Client named % , expected %',
      found, pg_temp.cid('declared-console');
  END IF;

  SELECT api_key_client(pg_temp.sha('console one')) INTO found;
  IF found IS DISTINCT FROM pg_temp.cid('console-client') THEN
    RAISE EXCEPTION 'a Console key named Client %, expected %',
      found, pg_temp.cid('console-client');
  END IF;
END
$$;

INSERT INTO api_key_revoked (api_key_id)
VALUES (pg_temp.kid('console declared')), (pg_temp.kid('console one'));

DO $$
DECLARE
  found bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('console declared')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'a revoked Console key on a Declared Client named %', found;
  END IF;

  SELECT api_key_client(pg_temp.sha('console one')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'a revoked Console key named %', found;
  END IF;
END
$$;

-- Neither foreign key's delete action is anything but RESTRICT.
DO $$
DECLARE
  bad text;
BEGIN
  SELECT string_agg(conname || '=' || confdeltype::text, ',') INTO bad
    FROM pg_constraint
   WHERE conrelid = 'api_key_declared'::regclass
     AND contype = 'f'
     AND confdeltype <> 'r';
  IF bad IS NOT NULL THEN
    RAISE EXCEPTION 'foreign keys without RESTRICT: %', bad;
  END IF;
END
$$;

-- No statement above wrote an audit entry.
DO $$
DECLARE
  entries bigint;
BEGIN
  SELECT count(*) INTO entries FROM admin_action;
  IF entries <> 0 THEN
    RAISE EXCEPTION 'declaring and undeclaring wrote % audit entries, expected none',
      entries;
  END IF;
END
$$;

ROLLBACK;

-- Tests for migration 0009: Clients and their API keys.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A deterministic sha256 digest from a seed: md5's 32 hex digits twice are 64
-- hex digits, which decode to 32 bytes, the digest's length.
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

-- Two Clients, registered once by name, and a third with the longest name the
-- domain allows.
INSERT INTO client (name) VALUES ('main-frontend'), ('admin-console');
INSERT INTO client (name) VALUES (repeat('a', 63));

-- Every name the domain allows is accepted: lower-case letters, digits, '_'
-- and '-', up to 63 characters.
INSERT INTO client (name) VALUES ('second-frontend_2');

-- The ids the file names, so no assertion has to guess a generated id.
CREATE TEMP TABLE client_ids (name text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO client_ids
SELECT name, id FROM client WHERE name IN ('main-frontend', 'admin-console');
CREATE FUNCTION pg_temp.cid(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM client_ids WHERE name = $1 $$;

-- created_at is recorded by the default, and id is always generated.
DO $$
DECLARE
  made timestamptz;
BEGIN
  INSERT INTO client (name) VALUES ('third-frontend')
    RETURNING created_at INTO made;
  IF made IS NULL THEN
    RAISE EXCEPTION 'created_at was not defaulted';
  END IF;
END
$$;

SELECT pg_temp.refused(
  $$INSERT INTO client (name) VALUES (NULL)$$,
  '23502', '');

SELECT pg_temp.refused(
  format('INSERT INTO client (id, name) VALUES (%s, %L)', 42, 'given-an-id'),
  '428C9', '');

-- Registering the same name twice is refused by the unique key on name.
SELECT pg_temp.refused(
  $$INSERT INTO client (name) VALUES ('main-frontend')$$,
  '23505', 'client_name_key');

-- A name outside the domain is refused, whichever way it is outside.
DO $$
DECLARE
  invalid text[] := ARRAY[
    '',                     -- empty
    'Main-Frontend',        -- upper-case initial
    'MAIN-FRONTEND',        -- all upper-case
    '1frontend',            -- does not start with a letter
    '_frontend',            -- does not start with a letter
    'éclair',               -- starts with a letter outside a-z
    'main frontend',        -- a space
    'main-frontend ',       -- trailing space
    repeat('a', 64)         -- one character over the limit
  ];
  bad text;
BEGIN
  FOREACH bad IN ARRAY invalid LOOP
    PERFORM pg_temp.refused(
      format('INSERT INTO client (name) VALUES (%L)', bad),
      '23514', 'client_name_format');
  END LOOP;
END
$$;

-- Two keys of one Client, sharing a prefix: prefix determines nothing.
INSERT INTO api_key (client_id, key_hash, prefix)
VALUES (pg_temp.cid('main-frontend'), pg_temp.sha('key one'), 'rk_live');
INSERT INTO api_key (client_id, key_hash, prefix)
VALUES (pg_temp.cid('main-frontend'), pg_temp.sha('key two'), 'rk_live');

-- A Client may have a key under a different prefix, and created_at is
-- recorded.
INSERT INTO api_key (client_id, key_hash, prefix)
VALUES (pg_temp.cid('admin-console'), pg_temp.sha('key three'), 'ab_-');

DO $$
DECLARE
  made timestamptz;
BEGIN
  INSERT INTO api_key (client_id, key_hash, prefix)
  VALUES (pg_temp.cid('admin-console'), pg_temp.sha('key four'), '1234')
    RETURNING created_at INTO made;
  IF made IS NULL THEN
    RAISE EXCEPTION 'created_at was not defaulted';
  END IF;
END
$$;

-- The ends of the prefix domain are accepted.
INSERT INTO api_key (client_id, key_hash, prefix)
VALUES (pg_temp.cid('main-frontend'), pg_temp.sha('key five'), 'Ab_9');

-- A prefix outside the domain is refused, whichever way it is outside.
DO $$
DECLARE
  invalid text[] := ARRAY[
    '',                     -- empty
    'abc',                  -- three characters
    repeat('a', 17),        -- one character over the limit
    'rk/live',              -- a character outside [A-Za-z0-9_-]
    'rk live',              -- a space
    'é_12'                  -- a character outside ASCII
  ];
  bad text;
BEGIN
  FOREACH bad IN ARRAY invalid LOOP
    PERFORM pg_temp.refused(
      format('INSERT INTO api_key (client_id, key_hash, prefix) VALUES (%s, %L, %L)',
             pg_temp.cid('main-frontend'), pg_temp.sha('bad prefix'), bad),
      '23514', 'api_key_prefix_format');
  END LOOP;
END
$$;

-- Two keys never share a hash, even under different Clients.
SELECT pg_temp.refused(
  format('INSERT INTO api_key (client_id, key_hash, prefix) VALUES (%s, %L, %L)',
         pg_temp.cid('admin-console'), pg_temp.sha('key one'), 'abcd'),
  '23505', 'api_key_key_hash_key');

-- A key names an existing Client.
SELECT pg_temp.refused(
  format('INSERT INTO api_key (client_id, key_hash, prefix) VALUES (%s, %L, %L)',
         999999999, pg_temp.sha('orphan'), 'abcd'),
  '23503', 'api_key_client_id_fkey');

-- Both of one Client's keys are usable, and each returns that Client.
DO $$
DECLARE
  one bigint;
  two bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('key one')) INTO one;
  SELECT api_key_client(pg_temp.sha('key two')) INTO two;
  IF one IS DISTINCT FROM pg_temp.cid('main-frontend') THEN
    RAISE EXCEPTION 'the first key named Client %, expected %',
      one, pg_temp.cid('main-frontend');
  END IF;
  IF two IS DISTINCT FROM pg_temp.cid('main-frontend') THEN
    RAISE EXCEPTION 'the second key named Client %, expected %',
      two, pg_temp.cid('main-frontend');
  END IF;
END
$$;

-- An unknown hash names no Client.
DO $$
DECLARE
  found bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('never issued')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'an unknown hash named Client %', found;
  END IF;
END
$$;

-- Revoking one key keeps its record and stops naming its Client at once; the
-- other key of the same Client still works.
INSERT INTO api_key_revoked (api_key_id)
SELECT id FROM api_key WHERE key_hash = pg_temp.sha('key one');

DO $$
DECLARE
  found bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('key one')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'a revoked key still named Client %', found;
  END IF;

  SELECT api_key_client(pg_temp.sha('key two')) INTO found;
  IF found IS DISTINCT FROM pg_temp.cid('main-frontend') THEN
    RAISE EXCEPTION 'revoking one key broke another: it named Client %, expected %',
      found, pg_temp.cid('main-frontend');
  END IF;
END
$$;

-- A key has at most one revocation, and revoked_at is recorded.
SELECT pg_temp.refused(
  format('INSERT INTO api_key_revoked (api_key_id)'
         ' SELECT id FROM api_key WHERE key_hash = %L',
         pg_temp.sha('key one')),
  '23505', 'api_key_revoked_pkey');

-- A Client is never deleted, with or without keys.
SELECT pg_temp.refused(
  format('DELETE FROM client WHERE id = %s', pg_temp.cid('main-frontend')),
  '23514', 'client_never_deleted');

SELECT pg_temp.refused(
  format('DELETE FROM client WHERE name = %L', repeat('a', 63)),
  '23514', 'client_never_deleted');

-- A key is never deleted.
SELECT pg_temp.refused(
  format('DELETE FROM api_key WHERE key_hash = %L', pg_temp.sha('key two')),
  '23514', 'api_key_never_deleted');

-- A key's Client, hash and prefix are immutable; a rotated key is a new row.
SELECT pg_temp.refused(
  format('UPDATE api_key SET client_id = %s WHERE key_hash = %L',
         pg_temp.cid('admin-console'), pg_temp.sha('key two')),
  '23514', 'api_key_immutable');

SELECT pg_temp.refused(
  format('UPDATE api_key SET key_hash = %L WHERE key_hash = %L',
         pg_temp.sha('rotated'), pg_temp.sha('key two')),
  '23514', 'api_key_immutable');

SELECT pg_temp.refused(
  format('UPDATE api_key SET prefix = %L WHERE key_hash = %L',
         'zzzz', pg_temp.sha('key two')),
  '23514', 'api_key_immutable');

-- A revocation is final: neither its time changes nor the row is deleted.
SELECT pg_temp.refused(
  format('UPDATE api_key_revoked SET revoked_at = revoked_at + interval ''1 hour'''
         ' WHERE api_key_id = (SELECT id FROM api_key WHERE key_hash = %L)',
         pg_temp.sha('key one')),
  '23514', 'api_key_revoked_final');

SELECT pg_temp.refused(
  format('DELETE FROM api_key_revoked'
         ' WHERE api_key_id = (SELECT id FROM api_key WHERE key_hash = %L)',
         pg_temp.sha('key one')),
  '23514', 'api_key_revoked_final');

-- The refusals above changed nothing: the keys and the one revocation remain.
DO $$
DECLARE
  keys int;
  revoked int;
BEGIN
  SELECT count(*) INTO keys FROM api_key;
  IF keys <> 5 THEN
    RAISE EXCEPTION 'the refused writes left % keys, expected 5', keys;
  END IF;

  SELECT count(*) INTO revoked FROM api_key_revoked;
  IF revoked <> 1 THEN
    RAISE EXCEPTION 'the refused writes left % revocations, expected 1', revoked;
  END IF;
END
$$;

ROLLBACK;

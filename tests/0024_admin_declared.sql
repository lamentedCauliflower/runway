-- Tests for migration 0024: Declared Admins.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A deterministic argon2id PHC string and sha256 digest from a seed, as
-- tests/0008_admin.sql makes them.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- or rule that refused it.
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

-- Four Admins, so that an Admin can be disabled once as the Console does it, be
-- declared and undeclared again, and stay untouched for the audit-log check.
INSERT INTO admin (login, password_hash)
VALUES
  ('ada', pg_temp.phc('ada')),
  ('grace', pg_temp.phc('grace')),
  ('console', pg_temp.phc('console')),
  ('olive', pg_temp.phc('olive'));

CREATE TEMP TABLE admin_ids (login text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO admin_ids SELECT login, id FROM admin;
CREATE FUNCTION pg_temp.aid(login text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin_ids WHERE login = $1 $$;

-- A live session for Ada and one for Grace.
INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)
VALUES
  (pg_temp.sha('ada live'), pg_temp.aid('ada'),
   now() - interval '1 minute', now() + interval '1 hour'),
  (pg_temp.sha('grace live'), pg_temp.aid('grace'),
   now() - interval '1 minute', now() + interval '1 hour');

-- Declaring enables. Ada is disabled as the Console does it: the disable ends
-- her session and she can start no new one, exactly as before 0024.
INSERT INTO admin_disabled (admin_id) VALUES (pg_temp.aid('ada'));

DO $$
DECLARE
  sessions int;
  live bigint;
  disabled int;
BEGIN
  SELECT count(*) INTO sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('ada');
  IF sessions <> 0 THEN
    RAISE EXCEPTION 'disabling ada left % of her sessions, expected none',
      sessions;
  END IF;

  live := admin_session_admin(pg_temp.sha('ada live'));
  IF live IS NOT NULL THEN
    RAISE EXCEPTION 'a disabled admin''s old token returned %, expected NULL',
      live;
  END IF;

  SELECT count(*) INTO disabled
    FROM admin_disabled WHERE admin_id = pg_temp.aid('ada');
  IF disabled <> 1 THEN
    RAISE EXCEPTION 'ada has % admin_disabled rows, expected 1', disabled;
  END IF;
END
$$;

SELECT pg_temp.refused(
  format('INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)'
         ' VALUES (%L, %s, now(), now() + interval %L)',
         pg_temp.sha('ada while disabled'), pg_temp.aid('ada'), '1 hour'),
  '23514', 'admin_session_admin_enabled');

-- Declaring Ada deletes her admin_disabled row in the same statement, so she is
-- enabled and a new session names her.
INSERT INTO admin_declared (admin_id) VALUES (pg_temp.aid('ada'));

DO $$
DECLARE
  disabled int;
  declared int;
BEGIN
  SELECT count(*) INTO disabled
    FROM admin_disabled WHERE admin_id = pg_temp.aid('ada');
  IF disabled <> 0 THEN
    RAISE EXCEPTION 'declaring ada left % admin_disabled rows, expected none',
      disabled;
  END IF;

  SELECT count(*) INTO declared
    FROM admin_declared WHERE admin_id = pg_temp.aid('ada');
  IF declared <> 1 THEN
    RAISE EXCEPTION 'ada has % admin_declared rows, expected 1', declared;
  END IF;
END
$$;

INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)
VALUES (pg_temp.sha('ada declared'), pg_temp.aid('ada'),
        now(), now() + interval '1 hour');

DO $$
DECLARE
  live bigint;
BEGIN
  live := admin_session_admin(pg_temp.sha('ada declared'));
  IF live IS DISTINCT FROM pg_temp.aid('ada') THEN
    RAISE EXCEPTION 'a declared admin''s new token returned %, expected %',
      live, pg_temp.aid('ada');
  END IF;
END
$$;

-- A Declared Admin cannot be disabled: the configuration's mark wins while it
-- is there.
SELECT pg_temp.refused(
  format('INSERT INTO admin_disabled (admin_id) VALUES (%s)', pg_temp.aid('ada')),
  '23514', 'admin_disabled_not_declared');

-- One Declared mark per Admin.
SELECT pg_temp.refused(
  format('INSERT INTO admin_declared (admin_id) VALUES (%s)', pg_temp.aid('ada')),
  '23505', 'admin_declared_pkey');

-- A Declared mark is never updated: only INSERT and DELETE change it.
SELECT pg_temp.refused(
  format('UPDATE admin_declared SET admin_id = admin_id WHERE admin_id = %s',
         pg_temp.aid('ada')),
  '23514', 'admin_declared_immutable');

-- Undeclaring Ada disables her, and through 0008's admin_disabled_ends_sessions
-- ends her session in the same transaction.
DELETE FROM admin_declared WHERE admin_id = pg_temp.aid('ada');

DO $$
DECLARE
  declared int;
  disabled_at timestamptz;
  sessions int;
  live bigint;
BEGIN
  SELECT count(*) INTO declared
    FROM admin_declared WHERE admin_id = pg_temp.aid('ada');
  IF declared <> 0 THEN
    RAISE EXCEPTION 'undeclaring ada left % admin_declared rows, expected none',
      declared;
  END IF;

  SELECT d.disabled_at INTO disabled_at
    FROM admin_disabled d WHERE d.admin_id = pg_temp.aid('ada');
  IF disabled_at IS NULL THEN
    RAISE EXCEPTION 'undeclaring ada left no disable with a time';
  END IF;

  SELECT count(*) INTO sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('ada');
  IF sessions <> 0 THEN
    RAISE EXCEPTION 'undeclaring ada left % of her sessions, expected none',
      sessions;
  END IF;

  live := admin_session_admin(pg_temp.sha('ada declared'));
  IF live IS NOT NULL THEN
    RAISE EXCEPTION 'an undeclared admin''s old token returned %, expected NULL',
      live;
  END IF;
END
$$;

SELECT pg_temp.refused(
  format('INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)'
         ' VALUES (%L, %s, now(), now() + interval %L)',
         pg_temp.sha('ada after undeclare'), pg_temp.aid('ada'), '1 hour'),
  '23514', 'admin_session_admin_enabled');

-- A disable lasts until the Admin is declared, and only then ends: no UPDATE, no
-- TRUNCATE, and no DELETE of a row whose Admin is not Declared.
SELECT pg_temp.refused(
  format('UPDATE admin_disabled SET disabled_at = %L WHERE admin_id = %s',
         '2026-02-01 00:00:00+00', pg_temp.aid('ada')),
  '23514', 'admin_disabled_until_declared');

SELECT pg_temp.refused(
  format('DELETE FROM admin_disabled WHERE admin_id = %s', pg_temp.aid('ada')),
  '23514', 'admin_disabled_until_declared');

SELECT pg_temp.refused(
  'TRUNCATE admin_disabled',
  '23514', 'admin_disabled_until_declared');

-- Declaring Ada again after an earlier removal from the configuration enables
-- her again, and her next session names her.
INSERT INTO admin_declared (admin_id) VALUES (pg_temp.aid('ada'));
INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)
VALUES (pg_temp.sha('ada declared again'), pg_temp.aid('ada'),
        now(), now() + interval '1 hour');

DO $$
DECLARE
  disabled int;
  live bigint;
BEGIN
  SELECT count(*) INTO disabled
    FROM admin_disabled WHERE admin_id = pg_temp.aid('ada');
  IF disabled <> 0 THEN
    RAISE EXCEPTION 'declaring ada again left % admin_disabled rows, expected none',
      disabled;
  END IF;

  live := admin_session_admin(pg_temp.sha('ada declared again'));
  IF live IS DISTINCT FROM pg_temp.aid('ada') THEN
    RAISE EXCEPTION 'ada after declaring again returned %, expected %',
      live, pg_temp.aid('ada');
  END IF;
END
$$;

-- A Console Admin who is never declared is disabled exactly as before: the
-- disable is inserted, every session ends, and the Console cannot lift it.
INSERT INTO admin_disabled (admin_id) VALUES (pg_temp.aid('grace'));

DO $$
DECLARE
  sessions int;
  live bigint;
  disabled_at timestamptz;
BEGIN
  SELECT count(*) INTO sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('grace');
  IF sessions <> 0 THEN
    RAISE EXCEPTION 'disabling grace left % of her sessions, expected none',
      sessions;
  END IF;

  live := admin_session_admin(pg_temp.sha('grace live'));
  IF live IS NOT NULL THEN
    RAISE EXCEPTION 'a disabled admin''s old token returned %, expected NULL',
      live;
  END IF;

  SELECT d.disabled_at INTO disabled_at
    FROM admin_disabled d WHERE d.admin_id = pg_temp.aid('grace');
  IF disabled_at IS NULL THEN
    RAISE EXCEPTION 'disabling grace stored no time';
  END IF;
END
$$;

SELECT pg_temp.refused(
  format('INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)'
         ' VALUES (%L, %s, now(), now() + interval %L)',
         pg_temp.sha('grace while disabled'), pg_temp.aid('grace'), '1 hour'),
  '23514', 'admin_session_admin_enabled');

SELECT pg_temp.refused(
  format('DELETE FROM admin_disabled WHERE admin_id = %s', pg_temp.aid('grace')),
  '23514', 'admin_disabled_until_declared');

-- The Console Admin called console was never declared either, and disabling them
-- works the same way.
INSERT INTO admin_disabled (admin_id) VALUES (pg_temp.aid('console'));

DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found
    FROM admin_disabled WHERE admin_id = pg_temp.aid('console');
  IF found <> 1 THEN
    RAISE EXCEPTION 'console has % admin_disabled rows, expected 1', found;
  END IF;
END
$$;

-- A Declared mark names an Admin who exists.
SELECT pg_temp.refused(
  format('INSERT INTO admin_declared (admin_id) VALUES (%s)', 999999999),
  '23503', 'admin_declared_admin_id_fkey');

-- admin_declared is never truncated either: each Admin is undeclared on its own.
SELECT pg_temp.refused(
  'TRUNCATE admin_declared',
  '23514', 'admin_declared_immutable');

-- No trigger here writes to the audit log: declaring and undeclaring leave
-- admin_action as it was, and no entry names the configuration.
DO $$
DECLARE
  before_actions bigint;
  after_actions bigint;
BEGIN
  SELECT count(*) INTO before_actions FROM admin_action;
  INSERT INTO admin_declared (admin_id) VALUES (pg_temp.aid('olive'));
  DELETE FROM admin_declared WHERE admin_id = pg_temp.aid('olive');
  SELECT count(*) INTO after_actions FROM admin_action;
  IF after_actions IS DISTINCT FROM before_actions THEN
    RAISE EXCEPTION 'declaring and undeclaring left % admin_action rows, expected %',
      after_actions, before_actions;
  END IF;
END
$$;

ROLLBACK;

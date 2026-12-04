-- Tests for migration 0008: Admins and their sessions.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A deterministic argon2id PHC string from a seed: the C2SP form, with a 32
-- character salt and a 32 character hash, both B64 without padding, so within
-- the domain's bounds of 11 to 64 and 16 to 86 characters.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

-- A deterministic sha256 digest from a seed, as in 0006's tests: md5's 32 hex
-- digits twice are 64 hex digits, which decode to the digest's 32 bytes.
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

-- Two Admins, and the ids the file names, so that no assertion has to guess a
-- generated id.
INSERT INTO admin (login, password_hash)
VALUES ('ada', pg_temp.phc('ada')), ('grace', pg_temp.phc('grace'));

CREATE TEMP TABLE admin_ids (login text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO admin_ids SELECT login, id FROM admin;
CREATE FUNCTION pg_temp.aid(login text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin_ids WHERE login = $1 $$;

-- The login_name domain accepts a lower-case name with every allowed
-- character, at the maximum length of 63, and refuses upper case, a leading
-- digit, a space, a character outside the set, an empty name and one character
-- too many.
INSERT INTO admin (login, password_hash)
VALUES ('ada.lovelace_1-2', pg_temp.phc('ada.lovelace_1-2'));

INSERT INTO admin (login, password_hash)
VALUES ('a' || repeat('b', 62), pg_temp.phc('long login'));

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'Ada', pg_temp.phc('upper case')),
  '23514', 'login_name_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         '1ada', pg_temp.phc('leading digit')),
  '23514', 'login_name_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'ada lovelace', pg_temp.phc('space')),
  '23514', 'login_name_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'ada!', pg_temp.phc('punctuation')),
  '23514', 'login_name_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         '', pg_temp.phc('empty login')),
  '23514', 'login_name_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'a' || repeat('b', 63), pg_temp.phc('too long login')),
  '23514', 'login_name_format');

-- The argon2id_phc domain accepts the shortest and the longest salt and hash
-- the C2SP spec allows: 8 and 48 salt bytes, 11 and 64 characters; 12 and 64
-- hash bytes, 16 and 86 characters.
INSERT INTO admin (login, password_hash)
VALUES
  ('minimal.hash',
   '$argon2id$v=19$m=1,t=1,p=1$' || repeat('A', 11) || '$' || repeat('B', 16)),
  ('maximal.hash',
   '$argon2id$v=19$m=1,t=1,p=1$' || repeat('A', 64) || '$' || repeat('B', 86));

-- Any other password form is refused: another argon2 variant, a bcrypt string,
-- a PHC string with a keyid, a version other than 19, too short a salt or
-- hash, and padding on the B64.
SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'argon2i', '$argon2i$v=19$m=65536,t=3,p=4$c29tZXNhbHQ$YWJjZGVmZ2hpamtsbW5vcA'),
  '23514', 'argon2id_phc_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'bcrypt', '$2b$12$KIXQJ4l0dJ6z1mY8m0oY0uW4oQ5q1k7n6zB4c3d2e1f0g9h8i7j6'),
  '23514', 'argon2id_phc_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'keyid',
         '$argon2id$v=19$m=65536,t=3,p=4,keyid=x$c29tZXNhbHQ$YWJjZGVmZ2hpamtsbW5vcA'),
  '23514', 'argon2id_phc_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'old-version',
         '$argon2id$v=18$m=65536,t=3,p=4$c29tZXNhbHQ$YWJjZGVmZ2hpamtsbW5vcA'),
  '23514', 'argon2id_phc_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'short-salt',
         '$argon2id$v=19$m=65536,t=3,p=4$' || repeat('A', 10) || '$' || repeat('B', 32)),
  '23514', 'argon2id_phc_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'short-hash',
         '$argon2id$v=19$m=65536,t=3,p=4$' || repeat('A', 22) || '$' || repeat('B', 15)),
  '23514', 'argon2id_phc_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'padded', '$argon2id$v=19$m=65536,t=3,p=4$c29tZXNhbHQ=$YWJjZGVmZ2hpamtsbW5v'),
  '23514', 'argon2id_phc_format');

SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'no-hash', '$argon2id$v=19$m=65536,t=3,p=4$c29tZXNhbHQ$'),
  '23514', 'argon2id_phc_format');

-- A login name is unique, lower case only, so a second Admin with the same
-- login is refused and needs no case folding to find it.
SELECT pg_temp.refused(
  format('INSERT INTO admin (login, password_hash) VALUES (%L, %L)',
         'ada', pg_temp.phc('second ada')),
  '23505', 'admin_login_key');

-- A live session for each Admin, and an expired session for Ada: the schema
-- stores an expired session (the backend deletes it when it likes), and only
-- admin_session_admin treats it as dead.
INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)
VALUES
  (pg_temp.sha('ada live'), pg_temp.aid('ada'),
   now() - interval '1 hour', now() + interval '1 hour'),
  (pg_temp.sha('grace live'), pg_temp.aid('grace'),
   now() - interval '1 hour', now() + interval '1 hour'),
  (pg_temp.sha('ada expired'), pg_temp.aid('ada'),
   now() - interval '2 hours', now() - interval '1 hour');

-- A session must end after it starts: equal times and an earlier end are both
-- refused by the CHECK.
SELECT pg_temp.refused(
  format('INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)'
         ' VALUES (%L, %s, %L, %L)',
         pg_temp.sha('same time'), pg_temp.aid('ada'),
         '2026-01-01 00:00:00+00', '2026-01-01 00:00:00+00'),
  '23514', 'admin_session_expires_after_start');

SELECT pg_temp.refused(
  format('INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)'
         ' VALUES (%L, %s, %L, %L)',
         pg_temp.sha('ends first'), pg_temp.aid('ada'),
         '2026-01-01 00:00:00+00', '2025-12-31 00:00:00+00'),
  '23514', 'admin_session_expires_after_start');

-- A session names an Admin who exists.
SELECT pg_temp.refused(
  format('INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)'
         ' VALUES (%L, %s, now(), now() + interval %L)',
         pg_temp.sha('nobody'), 999999999, '1 hour'),
  '23503', 'admin_session_admin_id_fkey');

-- admin_session_admin returns the Admin of a live session and NULL for an
-- expired one and for a hash no session holds.
DO $$
DECLARE
  live_ada bigint;
  live_grace bigint;
  expired bigint;
  unknown bigint;
BEGIN
  live_ada := admin_session_admin(pg_temp.sha('ada live'));
  live_grace := admin_session_admin(pg_temp.sha('grace live'));
  expired := admin_session_admin(pg_temp.sha('ada expired'));
  unknown := admin_session_admin(pg_temp.sha('no such token'));

  IF live_ada IS DISTINCT FROM pg_temp.aid('ada') THEN
    RAISE EXCEPTION 'the live session of ada returned %, expected %',
      live_ada, pg_temp.aid('ada');
  END IF;
  IF live_grace IS DISTINCT FROM pg_temp.aid('grace') THEN
    RAISE EXCEPTION 'the live session of grace returned %, expected %',
      live_grace, pg_temp.aid('grace');
  END IF;
  IF expired IS NOT NULL THEN
    RAISE EXCEPTION 'the expired session returned %, expected NULL', expired;
  END IF;
  IF unknown IS NOT NULL THEN
    RAISE EXCEPTION 'an unknown token hash returned %, expected NULL', unknown;
  END IF;
END
$$;

-- Disabling Ada deletes each of her sessions in the same transaction, and
-- leaves Grace's alone.
INSERT INTO admin_disabled (admin_id, disabled_at)
VALUES (pg_temp.aid('ada'), '2026-01-01 00:00:00+00');

DO $$
DECLARE
  ada_sessions int;
  grace_sessions int;
  live_ada bigint;
  live_grace bigint;
BEGIN
  SELECT count(*) INTO ada_sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('ada');
  SELECT count(*) INTO grace_sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('grace');

  IF ada_sessions <> 0 THEN
    RAISE EXCEPTION 'disabling ada left % of her sessions, expected none',
      ada_sessions;
  END IF;
  IF grace_sessions <> 1 THEN
    RAISE EXCEPTION 'disabling ada left % of grace''s 1 session, expected 1',
      grace_sessions;
  END IF;

  live_ada := admin_session_admin(pg_temp.sha('ada live'));
  live_grace := admin_session_admin(pg_temp.sha('grace live'));

  IF live_ada IS NOT NULL THEN
    RAISE EXCEPTION 'a disabled admin''s old token returned %, expected NULL',
      live_ada;
  END IF;
  IF live_grace IS DISTINCT FROM pg_temp.aid('grace') THEN
    RAISE EXCEPTION 'grace''s live session returned %, expected %',
      live_grace, pg_temp.aid('grace');
  END IF;
END
$$;

-- A disabled Admin gets no new session, even with a fresh token and valid
-- times.
SELECT pg_temp.refused(
  format('INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)'
         ' VALUES (%L, %s, now(), now() + interval %L)',
         pg_temp.sha('ada after disable'), pg_temp.aid('ada'), '1 hour'),
  '23514', 'admin_session_admin_enabled');

-- A disable lasts until the Admin is declared (0024): a second disable row is
-- refused by the key, and the row is neither updated nor deleted, because no
-- Admin is Declared here.
SELECT pg_temp.refused(
  format('INSERT INTO admin_disabled (admin_id, disabled_at) VALUES (%s, %L)',
         pg_temp.aid('ada'), '2026-02-01 00:00:00+00'),
  '23505', 'admin_disabled_pkey');

SELECT pg_temp.refused(
  format('UPDATE admin_disabled SET disabled_at = %L WHERE admin_id = %s',
         '2026-02-01 00:00:00+00', pg_temp.aid('ada')),
  '23514', 'admin_disabled_until_declared');

SELECT pg_temp.refused(
  format('DELETE FROM admin_disabled WHERE admin_id = %s', pg_temp.aid('ada')),
  '23514', 'admin_disabled_until_declared');

-- A disable names an Admin who exists.
SELECT pg_temp.refused(
  format('INSERT INTO admin_disabled (admin_id) VALUES (%s)', 999999999),
  '23503', 'admin_disabled_admin_id_fkey');

-- An Admin is never deleted, enabled or disabled.
SELECT pg_temp.refused(
  format('DELETE FROM admin WHERE id = %s', pg_temp.aid('ada')),
  '23514', 'admin_never_deleted');

SELECT pg_temp.refused(
  format('DELETE FROM admin WHERE id = %s', pg_temp.aid('grace')),
  '23514', 'admin_never_deleted');

-- Sign-out is deleting the session row, and the token no longer names an
-- Admin afterwards.
DELETE FROM admin_session WHERE token_hash = pg_temp.sha('grace live');

DO $$
DECLARE
  remaining bigint;
BEGIN
  remaining := admin_session_admin(pg_temp.sha('grace live'));
  IF remaining IS NOT NULL THEN
    RAISE EXCEPTION 'a signed-out token returned %, expected NULL', remaining;
  END IF;
END
$$;

-- Grace signs in again and is then disabled with the default disabled_at;
-- her new session ends at once, as Ada's did. The same rules hold for every
-- Admin's row.
INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)
VALUES (pg_temp.sha('grace again'), pg_temp.aid('grace'),
        now(), now() + interval '1 hour');

INSERT INTO admin_disabled (admin_id) VALUES (pg_temp.aid('grace'));

DO $$
DECLARE
  disabled_at timestamptz;
  sessions int;
BEGIN
  SELECT d.disabled_at INTO disabled_at
    FROM admin_disabled d WHERE d.admin_id = pg_temp.aid('grace');
  SELECT count(*) INTO sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('grace');

  IF disabled_at IS NULL THEN
    RAISE EXCEPTION 'a disable with the default time stored NULL';
  END IF;
  IF sessions <> 0 THEN
    RAISE EXCEPTION 'disabling grace left % sessions, expected none', sessions;
  END IF;
END
$$;

ROLLBACK;

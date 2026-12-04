-- Tests for migration 0025: replacing an Admin's password ends their sessions.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A deterministic argon2id PHC string and sha256 digest from a seed, as in
-- tests/0008_admin.sql.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

-- Two Admins, with the ids the file names, so that no assertion has to guess a
-- generated id.
INSERT INTO admin (login, password_hash)
VALUES ('ada', pg_temp.phc('ada')), ('grace', pg_temp.phc('grace'));

CREATE TEMP TABLE admin_ids (login text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO admin_ids SELECT login, id FROM admin;
CREATE FUNCTION pg_temp.aid(login text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin_ids WHERE login = $1 $$;

-- The trigger is the named AFTER UPDATE OF password_hash row trigger on admin.
DO $$
DECLARE
  found boolean;
BEGIN
  SELECT EXISTS (
    SELECT 1
      FROM pg_trigger t
      JOIN pg_class c ON c.oid = t.tgrelid
      JOIN pg_attribute a
        ON a.attrelid = t.tgrelid
       AND a.attnum = ANY (t.tgattr)
     WHERE c.oid = 'admin'::regclass
       AND t.tgname = 'admin_password_replaced_ends_sessions'
       AND NOT t.tgisinternal
       AND (t.tgtype & 1) <> 0
       AND (t.tgtype & 2) = 0
       AND (t.tgtype & 16) <> 0
       AND a.attname = 'password_hash'
  ) INTO found;

  IF NOT found THEN
    RAISE EXCEPTION 'admin_password_replaced_ends_sessions is not an AFTER UPDATE OF password_hash row trigger on admin';
  END IF;
END
$$;

-- Two live sessions and one expired session for Ada, and one live session for
-- Grace. Every Ada row must end when her hash is replaced, whatever its state.
INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)
VALUES
  (pg_temp.sha('ada first'), pg_temp.aid('ada'),
   now() - interval '1 hour', now() + interval '1 hour'),
  (pg_temp.sha('ada second'), pg_temp.aid('ada'),
   now() - interval '2 hours', now() + interval '2 hours'),
  (pg_temp.sha('ada expired'), pg_temp.aid('ada'),
   now() - interval '3 hours', now() - interval '1 hour'),
  (pg_temp.sha('grace live'), pg_temp.aid('grace'),
   now() - interval '1 hour', now() + interval '1 hour');

-- An UPDATE that writes the same hash fires no deletion: every session stays,
-- including Ada's expired row, and her live token still names her.
UPDATE admin SET password_hash = password_hash WHERE id = pg_temp.aid('ada');

DO $$
DECLARE
  ada_sessions bigint;
  grace_sessions bigint;
  live_ada bigint;
BEGIN
  SELECT count(*) INTO ada_sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('ada');
  SELECT count(*) INTO grace_sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('grace');
  live_ada := admin_session_admin(pg_temp.sha('ada first'));

  IF ada_sessions <> 3 THEN
    RAISE EXCEPTION 'writing the same hash left % of ada''s 3 sessions, expected 3',
      ada_sessions;
  END IF;
  IF grace_sessions <> 1 THEN
    RAISE EXCEPTION 'writing the same hash left % of grace''s 1 session, expected 1',
      grace_sessions;
  END IF;
  IF live_ada IS DISTINCT FROM pg_temp.aid('ada') THEN
    RAISE EXCEPTION 'writing the same hash ended ada''s live session: got %, expected %',
      live_ada, pg_temp.aid('ada');
  END IF;
END
$$;

-- Replacing Ada's hash deletes every one of her sessions in the same
-- transaction, and leaves Grace's alone.
UPDATE admin SET password_hash = pg_temp.phc('ada replaced')
 WHERE id = pg_temp.aid('ada');

DO $$
DECLARE
  ada_sessions bigint;
  grace_sessions bigint;
  old_first bigint;
  old_second bigint;
  old_expired bigint;
  live_grace bigint;
  audit_entries bigint;
BEGIN
  SELECT count(*) INTO ada_sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('ada');
  SELECT count(*) INTO grace_sessions
    FROM admin_session WHERE admin_id = pg_temp.aid('grace');
  old_first := admin_session_admin(pg_temp.sha('ada first'));
  old_second := admin_session_admin(pg_temp.sha('ada second'));
  old_expired := admin_session_admin(pg_temp.sha('ada expired'));
  live_grace := admin_session_admin(pg_temp.sha('grace live'));
  SELECT count(*) INTO audit_entries
    FROM admin_action WHERE admin_id = pg_temp.aid('ada');

  IF ada_sessions <> 0 THEN
    RAISE EXCEPTION 'replacing ada''s hash left % of her sessions, expected none',
      ada_sessions;
  END IF;
  IF grace_sessions <> 1 THEN
    RAISE EXCEPTION 'replacing ada''s hash left % of grace''s 1 session, expected 1',
      grace_sessions;
  END IF;
  IF old_first IS NOT NULL OR old_second IS NOT NULL OR old_expired IS NOT NULL THEN
    RAISE EXCEPTION 'an old token of ada returned %, %, %, expected NULL for all',
      old_first, old_second, old_expired;
  END IF;
  IF live_grace IS DISTINCT FROM pg_temp.aid('grace') THEN
    RAISE EXCEPTION 'replacing ada''s hash touched grace''s session: got %, expected %',
      live_grace, pg_temp.aid('grace');
  END IF;
  IF audit_entries <> 0 THEN
    RAISE EXCEPTION 'replacing ada''s hash wrote % audit entries, expected none',
      audit_entries;
  END IF;
END
$$;

-- A session for Ada after the replacement is accepted and live.
INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)
VALUES (pg_temp.sha('ada new'), pg_temp.aid('ada'),
        now() - interval '1 minute', now() + interval '1 hour');

DO $$
DECLARE
  live_ada bigint;
BEGIN
  live_ada := admin_session_admin(pg_temp.sha('ada new'));
  IF live_ada IS DISTINCT FROM pg_temp.aid('ada') THEN
    RAISE EXCEPTION 'the new session of ada returned %, expected %',
      live_ada, pg_temp.aid('ada');
  END IF;
END
$$;

ROLLBACK;

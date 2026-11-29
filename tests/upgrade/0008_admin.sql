-- Upgrade test for migration 0008: Admins and their sessions on the upgraded
-- catalogue.
--
-- scripts/schema-test.sh runs this after applying 0008 to the database that
-- tests/upgrade/fixture.sql loads, so it shows that the new tables work on the
-- catalogue the deployed Worker filled. It runs in one transaction and rolls
-- it back, so it leaves nothing behind for the other upgrade tests.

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

-- An Admin, with the upgraded catalogue still holding every row the fixture
-- put there.
INSERT INTO admin (login, password_hash)
VALUES ('upgraded', pg_temp.phc('upgraded'));

CREATE TEMP TABLE upgraded_admin (id bigint NOT NULL);
INSERT INTO upgraded_admin SELECT id FROM admin WHERE login = 'upgraded';
CREATE FUNCTION pg_temp.aid() RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM upgraded_admin $$;

-- A session for that Admin is live and names them.
INSERT INTO admin_session (token_hash, admin_id, started_at, expires_at)
VALUES (pg_temp.sha('upgraded live'), pg_temp.aid(),
        now() - interval '1 minute', now() + interval '1 hour');

DO $$
DECLARE
  found bigint;
  images bigint;
BEGIN
  found := admin_session_admin(pg_temp.sha('upgraded live'));
  IF found IS DISTINCT FROM pg_temp.aid() THEN
    RAISE EXCEPTION 'the live session returned %, expected %', found, pg_temp.aid();
  END IF;

  -- The catalogue the fixture loaded is still there beside the new tables.
  SELECT count(*) INTO images FROM image;
  IF images = 0 THEN
    RAISE EXCEPTION 'the upgraded catalogue holds no Images';
  END IF;
END
$$;

-- Disabling the Admin removes the session in the same transaction, and the
-- token no longer names an Admin.
INSERT INTO admin_disabled (admin_id) VALUES (pg_temp.aid());

DO $$
DECLARE
  sessions bigint;
  found bigint;
BEGIN
  SELECT count(*) INTO sessions
    FROM admin_session WHERE admin_id = pg_temp.aid();
  IF sessions <> 0 THEN
    RAISE EXCEPTION 'disabling the Admin left % sessions, expected none', sessions;
  END IF;

  found := admin_session_admin(pg_temp.sha('upgraded live'));
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'a disabled Admin''s token returned %, expected NULL', found;
  END IF;
END
$$;

ROLLBACK;

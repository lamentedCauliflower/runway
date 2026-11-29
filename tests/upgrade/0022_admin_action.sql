-- Upgrade test for migration 0022: an entry of the audit log on the upgraded
-- catalogue.
--
-- The harness runs this after the catalogue fixture has been loaded and the
-- remaining migrations applied, so the file shows that an Admin can pause the
-- fixture's Source and record the action beside the catalogue that is already
-- there. The fixture is the deployed Worker's rows and 0008's tables are
-- created empty, so the acting Admin is written here. The file runs in one
-- transaction and rolls it back, so later upgrade tests do not see it.

BEGIN;

-- A deterministic argon2id PHC string from a seed, as 0008's tests make one.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

INSERT INTO admin (login, password_hash)
VALUES ('upgrader-0022', pg_temp.phc('upgrader'));

CREATE TEMP TABLE paused_action (id bigint NOT NULL);

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  SELECT id, 'source_paused' FROM admin WHERE login = 'upgrader-0022'
  RETURNING id
)
INSERT INTO paused_action SELECT id FROM a;

INSERT INTO admin_action_source (action_id, source_id)
SELECT p.id, s.id
  FROM paused_action p, source s
 WHERE s.name = 'firstview';

-- The shape check is deferred, so this is where the pause and its entry commit.
SET CONSTRAINTS ALL IMMEDIATE;

DO $$
DECLARE
  got_kind admin_action_kind;
  got_login text;
  got_source source_name;
  got_at timestamptz;
  entries bigint;
BEGIN
  SELECT a.kind, d.login, s.name, a.acted_at
    INTO got_kind, got_login, got_source, got_at
    FROM admin_action a
    JOIN admin_action_source t ON t.action_id = a.id
    JOIN source s ON s.id = t.source_id
    JOIN admin d ON d.id = a.admin_id
   WHERE a.id = (SELECT id FROM paused_action);

  IF got_kind IS DISTINCT FROM 'source_paused'
     OR got_login IS DISTINCT FROM 'upgrader-0022'
     OR got_source IS DISTINCT FROM 'firstview' THEN
    RAISE EXCEPTION 'the upgraded entry reads kind %, Admin % and Source %,'
                    ' expected source_paused, upgrader-0022 and firstview',
      got_kind, got_login, got_source;
  END IF;

  IF got_at IS NULL THEN
    RAISE EXCEPTION 'the upgraded entry recorded no acted_at';
  END IF;

  SELECT count(*) INTO entries FROM admin_action;
  IF entries <> 1 THEN
    RAISE EXCEPTION 'the upgraded catalogue holds % audit entries, expected 1',
      entries;
  END IF;
END
$$;

ROLLBACK;

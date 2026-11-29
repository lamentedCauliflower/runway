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

-- The pause the entry records, made by the same Admin on the Source the entry
-- names, so both commit together under the deferred shape check.
INSERT INTO source_pause (source_id, paused_by)
SELECT t.source_id, a.admin_id
  FROM paused_action p
  JOIN admin_action a ON a.id = p.id
  JOIN admin_action_source t ON t.action_id = a.id;

-- The shape check is deferred, so this is where the pause and its entry commit.
SET CONSTRAINTS ALL IMMEDIATE;

DO $$
DECLARE
  got_kind admin_action_kind;
  got_admin_id bigint;
  got_login text;
  got_source source_name;
  got_at timestamptz;
  got_paused_by bigint;
  got_paused_at timestamptz;
  pauses bigint;
  entries bigint;
BEGIN
  SELECT a.kind, a.admin_id, d.login, s.name, a.acted_at
    INTO got_kind, got_admin_id, got_login, got_source, got_at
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

  -- The entry records a pause that is really there, made by the same Admin on
  -- the Source the entry names.
  SELECT p.paused_by, p.paused_at
    INTO got_paused_by, got_paused_at
    FROM source_pause p
    JOIN admin_action_source t ON t.source_id = p.source_id
   WHERE t.action_id = (SELECT id FROM paused_action);

  IF got_paused_by IS DISTINCT FROM got_admin_id THEN
    RAISE EXCEPTION 'the upgraded pause names Admin %,'
                    ' expected the entry''s Admin %',
      got_paused_by, got_admin_id;
  END IF;

  IF got_paused_at IS NULL THEN
    RAISE EXCEPTION 'the upgraded pause recorded no paused_at';
  END IF;

  SELECT count(*) INTO pauses
    FROM source_pause p
    JOIN source s ON s.id = p.source_id
   WHERE s.name = 'firstview';
  IF pauses <> 1 THEN
    RAISE EXCEPTION 'the upgraded catalogue holds % pause(s) of firstview, expected 1',
      pauses;
  END IF;

  SELECT count(*) INTO entries FROM admin_action;
  IF entries <> 1 THEN
    RAISE EXCEPTION 'the upgraded catalogue holds % audit entries, expected 1',
      entries;
  END IF;
END
$$;

ROLLBACK;

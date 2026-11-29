-- Upgrade test for migration 0023: catalogue actions on the upgraded catalogue.
--
-- The harness runs this after the catalogue fixture has been loaded and the
-- remaining migrations applied. It records a hide with a reason, a Designer
-- Merge together with the Collection Merge the fixture already holds, and a
-- retry of one of the fixture's failed Image downloads, all on rows the deployed
-- Worker wrote. The file runs in one transaction and rolls it back, so later
-- upgrade tests do not see it.

BEGIN;

-- A deterministic argon2id PHC string from a seed, as 0008's tests make one.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

INSERT INTO admin (login, password_hash)
VALUES ('upgrader-0023', pg_temp.phc('upgrader'));

CREATE TEMP TABLE recorded (label text PRIMARY KEY, id bigint NOT NULL);

-- Hide a Designer, with the reason, in the same transaction as its entry.
INSERT INTO designer_hidden (designer_id, hidden_by)
SELECT d.id, a.id
  FROM designer d, admin a
 WHERE d.name = 'Chanel'
   AND a.login = 'upgrader-0023';

INSERT INTO designer_hidden_reason (designer_id, reason)
SELECT d.id, 'copyright complaint'
  FROM designer d
 WHERE d.name = 'Chanel';

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  SELECT id, 'record_hidden' FROM admin WHERE login = 'upgrader-0023'
  RETURNING id
), t AS (
  INSERT INTO admin_action_designer (action_id, designer_id, role)
  SELECT a.id, d.id, 'subject'
    FROM a, designer d
   WHERE d.name = 'Chanel'
  RETURNING action_id
), r AS (
  INSERT INTO admin_action_hide_reason (action_id, reason)
  SELECT a.id, 'copyright complaint' FROM a
  RETURNING action_id
)
INSERT INTO recorded SELECT 'hidden', id FROM a;

-- The fixture already holds Yves Saint Laurent merged into Saint Laurent, and
-- its merged Collection into the surviving one. The two entries record those
-- Merges against the same rows.
WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  SELECT id, 'designers_merged' FROM admin WHERE login = 'upgrader-0023'
  RETURNING id
), t AS (
  INSERT INTO admin_action_designer (action_id, designer_id, role)
  SELECT a.id, d.id, v.role::action_role
    FROM a,
         (VALUES
           ('survivor', 'Saint Laurent'),
           ('merged', 'Yves Saint Laurent')
         ) AS v(role, name)
    JOIN designer d ON d.name = v.name
  RETURNING action_id
)
INSERT INTO recorded SELECT 'designers merged', id FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  SELECT id, 'collections_merged' FROM admin WHERE login = 'upgrader-0023'
  RETURNING id
), t AS (
  INSERT INTO admin_action_collection (action_id, collection_id, role)
  SELECT a.id, v.id, v.role::action_role
    FROM a,
         (SELECT c.id AS survivor_id, m.id AS merged_id
            FROM collection c
            JOIN collection m ON m.merged_into_id = c.id) AS pair,
         LATERAL (VALUES ('survivor', pair.survivor_id),
                         ('merged', pair.merged_id)) AS v(role, id)
  RETURNING action_id
)
INSERT INTO recorded SELECT 'collections merged', id FROM a;

-- Retry one failed Image download of the fixture: the failed unit, its Source,
-- and the queue's count.
WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  SELECT id, 'failed_work_retried' FROM admin WHERE login = 'upgrader-0023'
  RETURNING id
), s AS (
  INSERT INTO admin_action_source (action_id, source_id)
  SELECT a.id, w.source_id
    FROM a
    JOIN image_download_work w
      ON w.image_ref = '9234468'
     AND w.state = 'failed'
  RETURNING action_id
), r AS (
  INSERT INTO admin_action_work_retry (action_id, queue, enqueued)
  SELECT a.id, 'image_download', 1 FROM a
  RETURNING action_id
), u AS (
  INSERT INTO admin_action_image_download_work (action_id, work_id)
  SELECT a.id, w.id
    FROM a
    JOIN image_download_work w
      ON w.image_ref = '9234468'
     AND w.state = 'failed'
  RETURNING action_id
)
INSERT INTO recorded SELECT 'retry', id FROM a;

-- The shape check is deferred, so this is where the catalogue entries commit.
SET CONSTRAINTS ALL IMMEDIATE;

DO $$
DECLARE
  got_kind admin_action_kind;
  got_login text;
  got_designer display_name;
  got_role action_role;
  got_reason hide_reason;
  got_source source_name;
  got_queue work_queue;
  got_count tally;
  got_state work_state;
  got_ref source_ref;
  survivor bigint;
  merged bigint;
  entries bigint;
  hidden_action bigint;
BEGIN
  SELECT id INTO hidden_action FROM recorded WHERE label = 'hidden';

  SELECT a.kind, d.login, des.name, t.role, r.reason
    INTO got_kind, got_login, got_designer, got_role, got_reason
    FROM admin_action a
    JOIN admin d ON d.id = a.admin_id
    JOIN admin_action_designer t ON t.action_id = a.id
    JOIN designer des ON des.id = t.designer_id
    JOIN admin_action_hide_reason r ON r.action_id = a.id
   WHERE a.id = hidden_action;

  IF got_kind IS DISTINCT FROM 'record_hidden'
     OR got_login IS DISTINCT FROM 'upgrader-0023'
     OR got_designer IS DISTINCT FROM 'Chanel'
     OR got_role IS DISTINCT FROM 'subject'
     OR got_reason IS DISTINCT FROM 'copyright complaint' THEN
    RAISE EXCEPTION 'the upgraded hide reads kind %, Admin %, Designer %,'
                    ' role % and reason %, expected record_hidden,'
                    ' upgrader-0023, Chanel, subject and copyright complaint',
      got_kind, got_login, got_designer, got_role, got_reason;
  END IF;

  -- The entry records a hide that is really there.
  SELECT h.reason INTO got_reason
    FROM designer_hidden_reason h
    JOIN designer d ON d.id = h.designer_id
   WHERE d.name = 'Chanel';
  IF got_reason IS DISTINCT FROM 'copyright complaint' THEN
    RAISE EXCEPTION 'the upgraded Designer has reason %, expected copyright complaint',
      got_reason;
  END IF;

  IF designer_visible((SELECT id FROM designer WHERE name = 'Chanel')) THEN
    RAISE EXCEPTION 'the upgraded Designer is still visible after the hide';
  END IF;

  -- The Designer Merge names the fixture's survivor and merged Designer, and
  -- the latter really points at the former.
  SELECT t.designer_id INTO survivor
    FROM recorded r
    JOIN admin_action_designer t ON t.action_id = r.id
   WHERE r.label = 'designers merged'
     AND t.role = 'survivor';
  SELECT t.designer_id INTO merged
    FROM recorded r
    JOIN admin_action_designer t ON t.action_id = r.id
   WHERE r.label = 'designers merged'
     AND t.role = 'merged';

  IF survivor IS NULL OR merged IS NULL
     OR (SELECT name FROM designer WHERE id = survivor)
        IS DISTINCT FROM 'Saint Laurent'
     OR (SELECT name FROM designer WHERE id = merged)
        IS DISTINCT FROM 'Yves Saint Laurent'
     OR (SELECT merged_into_id FROM designer WHERE id = merged)
        IS DISTINCT FROM survivor THEN
    RAISE EXCEPTION 'the upgraded Designer Merge reads survivor % and merged %,'
                    ' expected the fixture''s Saint Laurent and Yves Saint Laurent',
      survivor, merged;
  END IF;

  -- The Collection Merge names the fixture's surviving and merged Collection,
  -- and the latter really points at the former.
  SELECT t.collection_id INTO survivor
    FROM recorded r
    JOIN admin_action_collection t ON t.action_id = r.id
   WHERE r.label = 'collections merged'
     AND t.role = 'survivor';
  SELECT t.collection_id INTO merged
    FROM recorded r
    JOIN admin_action_collection t ON t.action_id = r.id
   WHERE r.label = 'collections merged'
     AND t.role = 'merged';

  IF survivor IS NULL OR merged IS NULL
     OR (SELECT merged_into_id FROM collection WHERE id = merged)
        IS DISTINCT FROM survivor THEN
    RAISE EXCEPTION 'the upgraded Collection Merge reads survivor % and merged %,'
                    ' expected the fixture''s merged pair',
      survivor, merged;
  END IF;

  -- The retry names the failed download's Source, queue and unit.
  SELECT s.name, r.queue, r.enqueued, w.state, w.image_ref
    INTO got_source, got_queue, got_count, got_state, got_ref
    FROM recorded rec
    JOIN admin_action a ON a.id = rec.id
    JOIN admin_action_source t ON t.action_id = a.id
    JOIN source s ON s.id = t.source_id
    JOIN admin_action_work_retry r ON r.action_id = a.id
    JOIN admin_action_image_download_work u ON u.action_id = a.id
    JOIN image_download_work w ON w.id = u.work_id
   WHERE rec.label = 'retry';

  IF got_source IS DISTINCT FROM 'firstview'
     OR got_queue IS DISTINCT FROM 'image_download'
     OR got_count IS DISTINCT FROM 1
     OR got_state IS DISTINCT FROM 'failed'
     OR got_ref IS DISTINCT FROM '9234468' THEN
    RAISE EXCEPTION 'the upgraded retry reads Source %, queue %, count %,'
                    ' state % and ref %, expected firstview, image_download,'
                    ' 1, failed and 9234468',
      got_source, got_queue, got_count, got_state, got_ref;
  END IF;

  SELECT count(*) INTO entries FROM admin_action;
  IF entries <> 4 THEN
    RAISE EXCEPTION 'the upgraded catalogue holds % audit entries, expected 4',
      entries;
  END IF;
END
$$;

ROLLBACK;

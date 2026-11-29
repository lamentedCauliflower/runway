-- Upgrade test for migration 0011: pausing a Source's crawl and the Admin-set
-- Storage Budget on the upgraded catalogue.
--
-- The fixture in tests/upgrade/fixture.sql is the data the deployed Worker left
-- in 0001-0007's tables. This file shows that the new tables work beside it: it
-- pauses the fixture's firstview Source as an Admin and resumes it, then sets
-- the Storage Budget twice and clears it. The file runs in one transaction and
-- rolls it back.

BEGIN;

-- A deterministic argon2id PHC string from a seed, as in tests/0008_admin.sql.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

-- The Admin who pauses and sets the budget, on the catalogue the fixture
-- loaded.
INSERT INTO admin (login, password_hash)
VALUES ('upgraded', pg_temp.phc('upgraded'));

CREATE TEMP TABLE upgraded_admin (id bigint NOT NULL);
INSERT INTO upgraded_admin SELECT id FROM admin WHERE login = 'upgraded';
CREATE FUNCTION pg_temp.aid() RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM upgraded_admin $$;

-- Pause the fixture's firstview Source, recording who and when.
INSERT INTO source_pause (source_id, paused_by, paused_at)
SELECT s.id, pg_temp.aid(), '2026-11-29 18:00:00+00'
  FROM source s
 WHERE s.name = 'firstview';

DO $$
DECLARE
  source_name text;
  got_paused_by bigint;
  got_paused_at timestamptz;
BEGIN
  SELECT src.name, p.paused_by, p.paused_at
    INTO source_name, got_paused_by, got_paused_at
    FROM source_pause p
    JOIN source src ON src.id = p.source_id
   WHERE src.name = 'firstview';
  IF source_name IS DISTINCT FROM 'firstview'
     OR got_paused_by IS DISTINCT FROM pg_temp.aid()
     OR got_paused_at IS DISTINCT FROM '2026-11-29 18:00:00+00'::timestamptz THEN
    RAISE EXCEPTION 'the upgraded pause names Source %, Admin % at %,'
                    ' expected firstview, Admin % at 2026-11-29 18:00:00+00',
      source_name, got_paused_by, got_paused_at, pg_temp.aid();
  END IF;
END
$$;

-- Resume it, as the Console does, leaving no pause row for the Source.
DELETE FROM source_pause
 WHERE source_id = (SELECT id FROM source WHERE name = 'firstview');

DO $$
DECLARE
  pauses bigint;
BEGIN
  SELECT count(*) INTO pauses
    FROM source_pause p
    JOIN source src ON src.id = p.source_id
   WHERE src.name = 'firstview';
  IF pauses <> 0 THEN
    RAISE EXCEPTION 'resuming the upgraded Source left % pause row(s), expected none',
      pauses;
  END IF;
END
$$;

-- Set the Storage Budget, then set it again with the singleton upsert, and see
-- one row with the latest value.
INSERT INTO storage_budget_override (budget, set_by, set_at)
VALUES (1000000, pg_temp.aid(), '2026-11-29 18:00:00+00');

INSERT INTO storage_budget_override (budget, set_by, set_at)
VALUES (2000000, pg_temp.aid(), '2026-11-29 18:00:30+00')
ON CONFLICT ((true)) DO UPDATE
   SET budget = excluded.budget,
       set_by = excluded.set_by,
       set_at = excluded.set_at;

DO $$
DECLARE
  found bigint;
  got_budget bigint;
  got_set_at timestamptz;
BEGIN
  SELECT count(*), min(budget), min(set_at)
    INTO found, got_budget, got_set_at
    FROM storage_budget_override;
  IF found <> 1 THEN
    RAISE EXCEPTION 'setting the upgraded budget twice left % row(s), expected 1',
      found;
  END IF;
  IF got_budget IS DISTINCT FROM 2000000
     OR got_set_at IS DISTINCT FROM '2026-11-29 18:00:30+00'::timestamptz THEN
    RAISE EXCEPTION 'the upgraded override reads budget % at %,'
                    ' expected 2000000 at 2026-11-29 18:00:30+00',
      got_budget, got_set_at;
  END IF;
END
$$;

-- Clear it, after which the environment's Storage Budget applies again.
DELETE FROM storage_budget_override;

DO $$
DECLARE
  overrides bigint;
BEGIN
  SELECT count(*) INTO overrides FROM storage_budget_override;
  IF overrides <> 0 THEN
    RAISE EXCEPTION 'clearing the upgraded override left % row(s), expected none',
      overrides;
  END IF;
END
$$;

ROLLBACK;

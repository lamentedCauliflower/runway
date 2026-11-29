-- Tests for migration 0011: pausing a Source's crawl, and the Admin-set
-- Storage Budget.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A deterministic argon2id PHC string from a seed, as in tests/0008_admin.sql.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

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

-- Three Sources, so one can be paused, one resumed and one shown to stay
-- undeletable while it is paused. Two Admins, so a pause and the override can
-- be shown to name the one who made it.
INSERT INTO source (name) VALUES ('firstview'), ('vogue'), ('paused-restricted');

CREATE FUNCTION pg_temp.sid(name text) RETURNS smallint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM source WHERE name = $1 $$;

INSERT INTO admin (login, password_hash)
VALUES ('ada', pg_temp.phc('ada')), ('grace', pg_temp.phc('grace'));

CREATE TEMP TABLE admin_ids (login text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO admin_ids SELECT login, id FROM admin;
CREATE FUNCTION pg_temp.aid(login text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin_ids WHERE login = $1 $$;

-- An Admin pauses one Source, and the pause records who and when.
INSERT INTO source_pause (source_id, paused_by)
VALUES (pg_temp.sid('firstview'), pg_temp.aid('ada'));

DO $$
DECLARE
  found int;
  got_paused_by bigint;
  got_paused_at timestamptz;
BEGIN
  SELECT count(*), min(paused_by), min(paused_at)
    INTO found, got_paused_by, got_paused_at
    FROM source_pause
   WHERE source_id = pg_temp.sid('firstview');
  IF found <> 1 OR got_paused_by IS DISTINCT FROM pg_temp.aid('ada')
     OR got_paused_at IS NULL THEN
    RAISE EXCEPTION 'the pause left % row(s) by Admin % at %,'
                    ' expected one row by Admin % at a recorded time',
      found, got_paused_by, got_paused_at, pg_temp.aid('ada');
  END IF;
END
$$;

-- One Source has one pause: a second pause is refused by the key.
SELECT pg_temp.refused(
  format('INSERT INTO source_pause (source_id, paused_by)'
         ' VALUES (%L, %L)',
         pg_temp.sid('firstview'), pg_temp.aid('grace')),
  '23505', 'source_pause_pkey');

-- A pause names an existing Admin and an existing Source.
SELECT pg_temp.refused(
  format('INSERT INTO source_pause (source_id, paused_by)'
         ' VALUES (%L, 999999)',
         pg_temp.sid('vogue')),
  '23503', 'source_pause_paused_by_fkey');

SELECT pg_temp.refused(
  format('INSERT INTO source_pause (source_id, paused_by)'
         ' VALUES (32767, %L)',
         pg_temp.aid('grace')),
  '23503', 'source_pause_source_id_fkey');

-- A paused Source cannot be deleted, and resuming it allows the delete. The
-- pause is what RESTRICT protects, not the Source itself.
INSERT INTO source_pause (source_id, paused_by)
VALUES (pg_temp.sid('paused-restricted'), pg_temp.aid('grace'));

SELECT pg_temp.refused(
  $sql$DELETE FROM source WHERE name = 'paused-restricted'$sql$,
  '23001', 'source_pause_source_id_fkey');

-- Resuming is deleting the pause row.
DELETE FROM source_pause WHERE source_id = pg_temp.sid('paused-restricted');

DO $$
DECLARE
  pauses int;
BEGIN
  SELECT count(*) INTO pauses
    FROM source_pause
   WHERE source_id = pg_temp.sid('paused-restricted');
  IF pauses <> 0 THEN
    RAISE EXCEPTION 'resuming left % pause row(s), expected none', pauses;
  END IF;
END
$$;

DELETE FROM source WHERE name = 'paused-restricted';

DO $$
DECLARE
  sources int;
BEGIN
  SELECT count(*) INTO sources FROM source WHERE name = 'paused-restricted';
  IF sources <> 0 THEN
    RAISE EXCEPTION 'a resumed Source was not deleted';
  END IF;
END
$$;

-- Zero is a valid, exhausted Storage Budget.
INSERT INTO storage_budget_override (budget, set_by)
VALUES (0, pg_temp.aid('ada'));

DO $$
DECLARE
  got_budget bigint;
BEGIN
  SELECT min(budget) INTO got_budget FROM storage_budget_override;
  IF got_budget IS DISTINCT FROM 0 THEN
    RAISE EXCEPTION 'a budget of 0 reads as %, expected 0', got_budget;
  END IF;
END
$$;

-- The override holds at most one row: a second plain INSERT is refused by the
-- singleton index.
SELECT pg_temp.refused(
  format('INSERT INTO storage_budget_override (budget, set_by)'
         ' VALUES (3000, %L)',
         pg_temp.aid('grace')),
  '23505', 'storage_budget_override_singleton');

-- A negative budget is refused by the domain 0010 defines.
DELETE FROM storage_budget_override;

SELECT pg_temp.refused(
  format('INSERT INTO storage_budget_override (budget, set_by)'
         ' VALUES (-1, %L)',
         pg_temp.aid('ada')),
  '23514', 'byte_budget_non_negative');

-- An override names an existing Admin.
SELECT pg_temp.refused(
  $sql$INSERT INTO storage_budget_override (budget, set_by)
       VALUES (1000, 999999)$sql$,
  '23503', 'storage_budget_override_set_by_fkey');

-- Setting the Storage Budget twice, as the Admin Console does, leaves one row
-- with the latest value, Admin and time.
INSERT INTO storage_budget_override (budget, set_by, set_at)
VALUES (1000, pg_temp.aid('ada'), '2026-11-29 18:00:00+00');

INSERT INTO storage_budget_override (budget, set_by, set_at)
VALUES (2000, pg_temp.aid('grace'), '2026-11-29 18:00:30+00')
ON CONFLICT ((true)) DO UPDATE
   SET budget = excluded.budget,
       set_by = excluded.set_by,
       set_at = excluded.set_at;

DO $$
DECLARE
  found int;
  got_budget bigint;
  got_set_by bigint;
  got_set_at timestamptz;
BEGIN
  SELECT count(*), min(budget), min(set_by), min(set_at)
    INTO found, got_budget, got_set_by, got_set_at
    FROM storage_budget_override;
  IF found <> 1 THEN
    RAISE EXCEPTION 'setting the budget twice left % rows, expected 1', found;
  END IF;
  IF got_budget IS DISTINCT FROM 2000
     OR got_set_by IS DISTINCT FROM pg_temp.aid('grace')
     OR got_set_at IS DISTINCT FROM '2026-11-29 18:00:30+00'::timestamptz THEN
    RAISE EXCEPTION 'the override reads budget %, Admin % and set_at %,'
                    ' expected 2000, Admin % and 2026-11-29 18:00:30+00',
      got_budget, got_set_by, got_set_at, pg_temp.aid('grace');
  END IF;
END
$$;

-- Clearing the override leaves no row, and setting it again is then allowed.
DELETE FROM storage_budget_override;

DO $$
DECLARE
  overrides int;
BEGIN
  SELECT count(*) INTO overrides FROM storage_budget_override;
  IF overrides <> 0 THEN
    RAISE EXCEPTION 'clearing the override left % row(s), expected none',
      overrides;
  END IF;
END
$$;

INSERT INTO storage_budget_override (budget, set_by)
VALUES (4000, pg_temp.aid('ada'));

DO $$
DECLARE
  got_budget bigint;
BEGIN
  SELECT min(budget) INTO got_budget FROM storage_budget_override;
  IF got_budget IS DISTINCT FROM 4000 THEN
    RAISE EXCEPTION 'setting the budget after clearing it reads %, expected 4000',
      got_budget;
  END IF;
END
$$;

ROLLBACK;

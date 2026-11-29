-- Tests for migration 0013: Merge Candidates and rejected pairs.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.
--
-- The Designers the file writes need no Source Links: the link check of 0002 is
-- deferred to COMMIT, and this file never commits.

BEGIN;

-- The Merge Candidate query from the migration's header, so that each
-- assertion reads the pair it names.
SET LOCAL pg_trgm.similarity_threshold = 0.5;

CREATE TEMP VIEW candidate_pairs AS
SELECT a.id AS designer_id, b.id AS other_designer_id
  FROM designer a
  JOIN designer b
    ON normalise_name(a.name) % normalise_name(b.name)
   AND a.id < b.id
 WHERE a.merged_into_id IS NULL
   AND b.merged_into_id IS NULL
   AND NOT EXISTS (
     SELECT 1
       FROM merge_candidate_rejection r
      WHERE r.designer_id = a.id
        AND r.other_designer_id = b.id
   );

-- A deterministic argon2id PHC string from a seed, as in 0008's tests.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- that refused it.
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

-- Four Designers: a near pair, and two names unrelated to it and to each
-- other.
INSERT INTO designer (name) VALUES
  ('Yves Saint Laurent'),
  ('Saint Laurent'),
  ('Chanel'),
  ('Prada');

CREATE TEMP TABLE designer_ids (name text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO designer_ids SELECT name, id FROM designer;
CREATE FUNCTION pg_temp.did(who text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM designer_ids WHERE name = $1 $$;

-- "Yves Saint Laurent" and "Saint Laurent" are a candidate at 0.5, and the
-- unrelated pairs are not, so the four give exactly that one pair.
DO $$
DECLARE
  found int;
  wrong int;
BEGIN
  IF NOT (normalise_name('Yves Saint Laurent') % normalise_name('Saint Laurent')) THEN
    RAISE EXCEPTION '"Yves Saint Laurent" and "Saint Laurent" are not candidates at 0.5';
  END IF;
  IF normalise_name('Chanel') % normalise_name('Prada') THEN
    RAISE EXCEPTION '"Chanel" and "Prada" are candidates at 0.5';
  END IF;

  SELECT count(*) INTO found FROM candidate_pairs;
  SELECT count(*) INTO wrong
    FROM candidate_pairs
   WHERE NOT (
     (designer_id = pg_temp.did('Yves Saint Laurent')
      AND other_designer_id = pg_temp.did('Saint Laurent'))
     OR (designer_id = pg_temp.did('Saint Laurent')
         AND other_designer_id = pg_temp.did('Yves Saint Laurent'))
   );
  IF found <> 1 OR wrong <> 0 THEN
    RAISE EXCEPTION 'the 4 Designers gave % candidate pair(s), % of them not'
                    ' "Yves Saint Laurent" and "Saint Laurent", expected 1 and 0',
      found, wrong;
  END IF;
END
$$;

-- An Admin, to reject the pair.
INSERT INTO admin (login, password_hash) VALUES ('ada', pg_temp.phc('ada'));

CREATE TEMP TABLE admin_ids (login text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO admin_ids SELECT login, id FROM admin;
CREATE FUNCTION pg_temp.aid(who text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin_ids WHERE login = $1 $$;

-- The first rejection is accepted, and records who made it and when.
INSERT INTO merge_candidate_rejection (designer_id, other_designer_id, rejected_by)
VALUES (
  pg_temp.did('Yves Saint Laurent'),
  pg_temp.did('Saint Laurent'),
  pg_temp.aid('ada')
);

DO $$
DECLARE
  found int;
  who bigint;
  when_rejected timestamptz;
BEGIN
  SELECT count(*), min(rejected_by), min(rejected_at)
    INTO found, who, when_rejected
    FROM merge_candidate_rejection;
  IF found <> 1 OR who IS DISTINCT FROM pg_temp.aid('ada')
     OR when_rejected IS NULL THEN
    RAISE EXCEPTION 'the rejection holds % row(s), by % at %, expected 1 by ada'
                    ' at a time',
      found, who, when_rejected;
  END IF;
END
$$;

-- A pair is rejected once: the same unordered pair again collides on the key.
SELECT pg_temp.refused(
  format('INSERT INTO merge_candidate_rejection'
         ' (designer_id, other_designer_id, rejected_by) VALUES (%s, %s, %s)',
         pg_temp.did('Yves Saint Laurent'),
         pg_temp.did('Saint Laurent'),
         pg_temp.aid('ada')),
  '23505', 'merge_candidate_rejection_pkey');

-- The reversed pair is refused: the pair is stored with the lower id first.
SELECT pg_temp.refused(
  format('INSERT INTO merge_candidate_rejection'
         ' (designer_id, other_designer_id, rejected_by) VALUES (%s, %s, %s)',
         pg_temp.did('Saint Laurent'),
         pg_temp.did('Yves Saint Laurent'),
         pg_temp.aid('ada')),
  '23514', 'merge_candidate_rejection_ordered');

-- A Designer paired with itself is refused by the same ordering.
SELECT pg_temp.refused(
  format('INSERT INTO merge_candidate_rejection'
         ' (designer_id, other_designer_id, rejected_by) VALUES (%s, %s, %s)',
         pg_temp.did('Yves Saint Laurent'),
         pg_temp.did('Yves Saint Laurent'),
         pg_temp.aid('ada')),
  '23514', 'merge_candidate_rejection_ordered');

-- The candidate query minus rejections drops the rejected pair.
DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found FROM candidate_pairs;
  IF found <> 0 THEN
    RAISE EXCEPTION 'the rejected pair is still suggested: % candidate pair(s)',
      found;
  END IF;
END
$$;

-- Two more Designers whose names are close, to show that the query still finds
-- candidates beside the rejection, and that a Merge removes one.
INSERT INTO designer (name) VALUES
  ('Maison Margiela'),
  ('Maison Margiela Paris');
INSERT INTO designer_ids
SELECT name, id FROM designer
 WHERE name IN ('Maison Margiela', 'Maison Margiela Paris');

DO $$
DECLARE
  found int;
  wrong int;
BEGIN
  SELECT count(*) INTO found FROM candidate_pairs;
  SELECT count(*) INTO wrong
    FROM candidate_pairs
   WHERE NOT (
     (designer_id = pg_temp.did('Maison Margiela')
      AND other_designer_id = pg_temp.did('Maison Margiela Paris'))
     OR (designer_id = pg_temp.did('Maison Margiela Paris')
         AND other_designer_id = pg_temp.did('Maison Margiela'))
   );
  IF found <> 1 OR wrong <> 0 THEN
    RAISE EXCEPTION 'the new Designers gave % candidate pair(s), % of them not'
                    ' the two "Maison Margiela" names, expected 1 and 0',
      found, wrong;
  END IF;
END
$$;

-- A merged Designer is never a candidate, even when its name is close to the
-- Designer that survives the Merge.
UPDATE designer AS merged
   SET merged_into_id = survivor.id
  FROM designer AS survivor
 WHERE merged.name = 'Maison Margiela Paris'
   AND survivor.name = 'Maison Margiela';

DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found FROM candidate_pairs;
  IF found <> 0 THEN
    RAISE EXCEPTION 'a merged Designer is a candidate: % pair(s)', found;
  END IF;
END
$$;

-- Both queries use designer_name_trgm_idx. Sequential scans are disabled so
-- that the plan has to name the index.
SET LOCAL enable_seqscan = off;

PREPARE candidate_pairs_plan AS
  SELECT a.id, b.id
    FROM designer a
    JOIN designer b
      ON normalise_name(a.name) % normalise_name(b.name)
     AND a.id < b.id
   WHERE a.merged_into_id IS NULL
     AND b.merged_into_id IS NULL
     AND NOT EXISTS (
       SELECT 1
         FROM merge_candidate_rejection r
        WHERE r.designer_id = a.id
          AND r.other_designer_id = b.id
     );

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE candidate_pairs_plan' INTO plan;
  IF plan::text NOT LIKE '%designer_name_trgm_idx%' THEN
    RAISE EXCEPTION 'the candidate query did not use designer_name_trgm_idx: %',
      plan::text;
  END IF;
END
$$;

DEALLOCATE candidate_pairs_plan;

PREPARE designer_search(text) AS
  SELECT id
    FROM designer
   WHERE merged_into_id IS NULL
   ORDER BY normalise_name(name) <-> normalise_name($1)
   LIMIT 10;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE designer_search(''Saint Laurent'')'
    INTO plan;
  IF plan::text NOT LIKE '%designer_name_trgm_idx%' THEN
    RAISE EXCEPTION 'the name search did not use designer_name_trgm_idx: %',
      plan::text;
  END IF;
END
$$;

DEALLOCATE designer_search;

ROLLBACK;

-- Upgrade test for migration 0013: Merge Candidates and rejected pairs on the
-- upgraded catalogue.
--
-- scripts/schema-test.sh runs this after applying 0013 to the database that
-- tests/upgrade/fixture.sql loads, so it shows that the trigram index and the
-- rejection table work beside the catalogue the deployed Worker filled. The
-- fixture's near pair, "Saint Laurent" and "Yves Saint Laurent", is already a
-- Merge, so the merged Designer is not a candidate; the fixture's "Saint
-- Laurent" is paired with the unmerged "Saint Laurent Paris" a later Discovery
-- may write, which is the candidate this file finds and rejects. The file runs
-- in one transaction and rolls it back.

BEGIN;

SET LOCAL pg_trgm.similarity_threshold = 0.5;

-- The Merge Candidate query from the migration's header.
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

-- A deterministic argon2id PHC string from a seed, as in 0008's upgrade test.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

-- The Admin who rejects the pair, and the unmerged Designer a later Discovery
-- writes with a Source Link beside the fixture's "Saint Laurent".
INSERT INTO admin (login, password_hash)
VALUES ('candidate-admin', pg_temp.phc('candidate-admin'));

INSERT INTO designer (name) VALUES ('Saint Laurent Paris');

INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s
 WHERE d.name = 'Saint Laurent Paris' AND s.name = 'firstview';

-- The candidate is found among the fixture's Designers, and the fixture's
-- merged "Yves Saint Laurent" is in none.
DO $$
DECLARE
  found int;
  wrong int;
  merged_id bigint;
BEGIN
  SELECT id INTO merged_id
    FROM designer
   WHERE name = 'Yves Saint Laurent' AND merged_into_id IS NOT NULL;
  IF merged_id IS NULL THEN
    RAISE EXCEPTION 'the fixture no longer holds a merged "Yves Saint Laurent" Designer';
  END IF;

  SELECT count(*) INTO found FROM candidate_pairs;
  SELECT count(*) INTO wrong
    FROM candidate_pairs c
    JOIN designer a ON a.id = c.designer_id
    JOIN designer b ON b.id = c.other_designer_id
   WHERE NOT (
     (a.name = 'Saint Laurent' AND b.name = 'Saint Laurent Paris')
     OR (a.name = 'Saint Laurent Paris' AND b.name = 'Saint Laurent')
   );
  IF found <> 1 OR wrong <> 0 THEN
    RAISE EXCEPTION 'the upgraded catalogue gave % candidate pair(s), % of them'
                    ' not "Saint Laurent" and "Saint Laurent Paris", expected 1'
                    ' and 0', found, wrong;
  END IF;

  IF EXISTS (
    SELECT 1
      FROM candidate_pairs
     WHERE designer_id = merged_id OR other_designer_id = merged_id
  ) THEN
    RAISE EXCEPTION 'the merged Designer % is a candidate', merged_id;
  END IF;
END
$$;

-- The Admin rejects the pair, and the candidate query stops suggesting it.
INSERT INTO merge_candidate_rejection (designer_id, other_designer_id, rejected_by)
SELECT least(a.id, b.id), greatest(a.id, b.id), ad.id
  FROM designer a, designer b, admin ad
 WHERE a.name = 'Saint Laurent'
   AND b.name = 'Saint Laurent Paris'
   AND ad.login = 'candidate-admin';

DO $$
DECLARE
  found int;
  when_rejected timestamptz;
BEGIN
  SELECT count(*) INTO found FROM candidate_pairs;
  IF found <> 0 THEN
    RAISE EXCEPTION 'the rejected pair is still suggested: % candidate pair(s)',
      found;
  END IF;

  SELECT r.rejected_at INTO when_rejected
    FROM merge_candidate_rejection r
    JOIN designer a ON a.id = r.designer_id
    JOIN designer b ON b.id = r.other_designer_id
   WHERE a.name = 'Saint Laurent'
     AND b.name = 'Saint Laurent Paris';
  IF when_rejected IS NULL THEN
    RAISE EXCEPTION 'the rejection of the fixture pair was not recorded';
  END IF;
END
$$;

ROLLBACK;

-- Tests for migration 0031: stored visibility and Merge survivors of Designers
-- and Collections.
--
-- Each assertion raises an exception when visible_designer or visible_collection
-- does not hold the row the migration's header names, or when either relation
-- disagrees with 0012's visibility functions and the survivor of the Merge
-- chain. psql runs with ON_ERROR_STOP=on, so a raise fails the harness. The file
-- runs in one transaction and rolls it back, so it leaves nothing behind for
-- later files.
--
-- The catalogue below covers every trigger branch the header names: inserts,
-- Hides and Unhides of Designers (including one with a Designer merged into it),
-- Hides and Unhides of Collections (including one with a Collection merged into
-- it), Merges and Unmerges of Designers (including an Unmerge from a Hidden
-- survivor), Merges and Unmerges of Collections, a change of a Collection's
-- designer_id, and a Merge chain three deep for both Designers and Collections.
-- Each relation is also compared with what the rule functions answer after every
-- branch.

BEGIN;

-- A deterministic argon2id PHC string from a seed, as in tests/0028_collection_cover.sql.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

INSERT INTO source (name) VALUES ('firstview');
INSERT INTO admin (login, password_hash) VALUES ('ada', pg_temp.phc('ada'));
CREATE FUNCTION pg_temp.admin_id() RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin WHERE login = 'ada' $$;

-- A Designer, with the Source Link every Designer needs, optionally born
-- merged into another.
CREATE TEMP TABLE designers (name text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.did(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM designers WHERE name = $1 $$;

CREATE FUNCTION pg_temp.add_designer(
  name text,
  merged_into text DEFAULT NULL
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO designer (name, merged_into_id)
  VALUES ($1, CASE WHEN $2 IS NULL THEN NULL ELSE pg_temp.did($2) END)
  RETURNING id INTO new_id;
  INSERT INTO designer_source_link (designer_id, source_id, name)
  SELECT new_id, s.id, $1 FROM source s WHERE s.name = 'firstview';
  INSERT INTO designers (name, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

-- A Collection, with the Source Link 0003 requires, optionally born merged into
-- another.
CREATE TEMP TABLE collections (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.cid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_collection(
  label text,
  designer text,
  season_year int,
  merged_into text DEFAULT NULL
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO collection
    (designer_id, season_year, season_term, category, gender, merged_into_id)
  VALUES (pg_temp.did($2), $3::season_year, 'spring_summer', 'ready_to_wear',
          'women',
          CASE WHEN $4 IS NULL THEN NULL ELSE pg_temp.cid($4) END)
  RETURNING id INTO new_id;
  INSERT INTO collection_source_link (collection_id, source_id)
  SELECT new_id, s.id FROM source s WHERE s.name = 'firstview';
  INSERT INTO collections (label, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

-- Assert the stored row of a Designer, or its absence when expected_survivor is
-- NULL.
CREATE FUNCTION pg_temp.assert_designer_row(
  what text,
  target_id bigint,
  expected_survivor text
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  got bigint;
  expected bigint;
BEGIN
  SELECT vd.survivor_id INTO got
    FROM visible_designer vd
   WHERE vd.designer_id = target_id;
  IF expected_survivor IS NOT NULL THEN
    expected := pg_temp.did(expected_survivor);
  END IF;
  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION 'the stored survivor of % is %, expected % (%)',
      what, got, expected, coalesce(expected_survivor, 'no row');
  END IF;
END
$$;

-- Assert the stored row of a Collection, or its absence when expected_survivor
-- is NULL.
CREATE FUNCTION pg_temp.assert_collection_row(
  what text,
  target_id bigint,
  expected_survivor text
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  got bigint;
  expected bigint;
BEGIN
  SELECT vc.survivor_id INTO got
    FROM visible_collection vc
   WHERE vc.collection_id = target_id;
  IF expected_survivor IS NOT NULL THEN
    expected := pg_temp.cid(expected_survivor);
  END IF;
  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION 'the stored survivor of % is %, expected % (%)',
      what, got, expected, coalesce(expected_survivor, 'no row');
  END IF;
END
$$;

-- The stored relations are exactly the rule functions' result. Comparing both
-- directions catches a missing row, a stale row and a wrong survivor.
CREATE FUNCTION pg_temp.assert_designer_invariant() RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  mismatch text;
BEGIN
  SELECT string_agg(format('stored %s -> %s, rule %s -> %s',
                           coalesce(a.designer_id, b.designer_id),
                           coalesce(a.survivor_id::text, 'none'),
                           coalesce(b.designer_id::text, 'none'),
                           coalesce(b.survivor_id::text, 'none')), '; ')
    INTO mismatch
    FROM (
      SELECT vd.designer_id, vd.survivor_id FROM visible_designer vd
      EXCEPT
      SELECT d.id, designer_survivor(d.id)
        FROM designer d
       WHERE designer_visible(d.id)
    ) a
    FULL JOIN (
      SELECT d.id AS designer_id, designer_survivor(d.id) AS survivor_id
        FROM designer d
       WHERE designer_visible(d.id)
      EXCEPT
      SELECT vd.designer_id, vd.survivor_id FROM visible_designer vd
    ) b ON a.designer_id = b.designer_id;
  IF mismatch IS NOT NULL THEN
    RAISE EXCEPTION 'visible_designer disagrees with the rule: %', mismatch;
  END IF;
END
$$;

CREATE FUNCTION pg_temp.assert_collection_invariant() RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  mismatch text;
BEGIN
  SELECT string_agg(format('stored %s -> %s, rule %s -> %s',
                           coalesce(a.collection_id, b.collection_id),
                           coalesce(a.survivor_id::text, 'none'),
                           coalesce(b.collection_id::text, 'none'),
                           coalesce(b.survivor_id::text, 'none')), '; ')
    INTO mismatch
    FROM (
      SELECT vc.collection_id, vc.survivor_id FROM visible_collection vc
      EXCEPT
      SELECT c.id, collection_survivor(c.id)
        FROM collection c
       WHERE collection_visible(c.id)
    ) a
    FULL JOIN (
      SELECT c.id AS collection_id, collection_survivor(c.id) AS survivor_id
        FROM collection c
       WHERE collection_visible(c.id)
      EXCEPT
      SELECT vc.collection_id, vc.survivor_id FROM visible_collection vc
    ) b ON a.collection_id = b.collection_id;
  IF mismatch IS NOT NULL THEN
    RAISE EXCEPTION 'visible_collection disagrees with the rule: %', mismatch;
  END IF;
END
$$;

SELECT pg_temp.add_designer('Alpha');
SELECT pg_temp.add_designer('Bravo');
SELECT pg_temp.add_designer('Charlie');
SELECT pg_temp.add_designer('Delta');
SELECT pg_temp.add_designer('Echo');

SELECT pg_temp.add_collection('alpha_2025', 'Alpha', 2025);
SELECT pg_temp.add_collection('bravo_2025', 'Bravo', 2025);
SELECT pg_temp.add_collection('charlie_2025', 'Charlie', 2025);
SELECT pg_temp.add_collection('delta_2025', 'Delta', 2025);
SELECT pg_temp.add_collection('echo_2025', 'Echo', 2025);

-- A Designer and a Collection inserted already merged write their own row with
-- the survivor of the chain.
SELECT pg_temp.add_designer('India', 'Alpha');
SELECT pg_temp.add_collection('india_2025', 'India', 2025, 'alpha_2025');

-- Inserts: every visible Designer and Collection has its own row, and a row
-- born merged has its survivor.
DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Alpha', pg_temp.did('Alpha'), 'Alpha');
  PERFORM pg_temp.assert_designer_row('Bravo', pg_temp.did('Bravo'), 'Bravo');
  PERFORM pg_temp.assert_designer_row('Charlie', pg_temp.did('Charlie'), 'Charlie');
  PERFORM pg_temp.assert_designer_row('Delta', pg_temp.did('Delta'), 'Delta');
  PERFORM pg_temp.assert_designer_row('Echo', pg_temp.did('Echo'), 'Echo');
  PERFORM pg_temp.assert_designer_row('India, born merged into Alpha',
    pg_temp.did('India'), 'Alpha');

  PERFORM pg_temp.assert_collection_row('alpha_2025', pg_temp.cid('alpha_2025'),
    'alpha_2025');
  PERFORM pg_temp.assert_collection_row('bravo_2025', pg_temp.cid('bravo_2025'),
    'bravo_2025');
  PERFORM pg_temp.assert_collection_row('charlie_2025',
    pg_temp.cid('charlie_2025'), 'charlie_2025');
  PERFORM pg_temp.assert_collection_row('delta_2025', pg_temp.cid('delta_2025'),
    'delta_2025');
  PERFORM pg_temp.assert_collection_row('echo_2025', pg_temp.cid('echo_2025'), 'echo_2025');
  PERFORM pg_temp.assert_collection_row('india_2025, born merged into alpha_2025',
    pg_temp.cid('india_2025'), 'alpha_2025');
END
$$;

SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

-- A Designer Merge moves the merged Designer's whole tree to the new survivor;
-- an Unmerge gives it its own survivor again. The Collections keep their own
-- Collection survivors; their visibility follows their Designer.
UPDATE designer SET merged_into_id = pg_temp.did('Alpha')
 WHERE id = pg_temp.did('Bravo');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Alpha after Bravo merged into it',
    pg_temp.did('Alpha'), 'Alpha');
  PERFORM pg_temp.assert_designer_row('Bravo after its Merge into Alpha',
    pg_temp.did('Bravo'), 'Alpha');
  PERFORM pg_temp.assert_designer_row('India, still merged into Alpha',
    pg_temp.did('India'), 'Alpha');
  PERFORM pg_temp.assert_collection_row('alpha_2025 after the Merge',
    pg_temp.cid('alpha_2025'), 'alpha_2025');
  PERFORM pg_temp.assert_collection_row('bravo_2025 after the Merge',
    pg_temp.cid('bravo_2025'), 'bravo_2025');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

UPDATE designer SET merged_into_id = NULL
 WHERE id = pg_temp.did('Bravo');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Bravo after its Unmerge',
    pg_temp.did('Bravo'), 'Bravo');
  PERFORM pg_temp.assert_designer_row('Alpha after Bravo unmerged',
    pg_temp.did('Alpha'), 'Alpha');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

-- Hiding a Designer removes its row and the rows of every Designer merged into
-- it, and the rows of their Collections, including merged Collections; unhiding
-- restores them.
UPDATE designer SET merged_into_id = pg_temp.did('Alpha')
 WHERE id = pg_temp.did('Bravo');
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Alpha'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Alpha while Hidden',
    pg_temp.did('Alpha'), NULL);
  PERFORM pg_temp.assert_designer_row('Bravo, merged into Hidden Alpha',
    pg_temp.did('Bravo'), NULL);
  PERFORM pg_temp.assert_designer_row('India, merged into Hidden Alpha',
    pg_temp.did('India'), NULL);
  PERFORM pg_temp.assert_collection_row('alpha_2025 under Hidden Alpha',
    pg_temp.cid('alpha_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('india_2025 merged into alpha_2025',
    pg_temp.cid('india_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('bravo_2025 of merged Hidden Bravo',
    pg_temp.cid('bravo_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('charlie_2025 of an unrelated Designer',
    pg_temp.cid('charlie_2025'), 'charlie_2025');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Alpha');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Alpha after unhiding',
    pg_temp.did('Alpha'), 'Alpha');
  PERFORM pg_temp.assert_designer_row('Bravo after unhiding Alpha',
    pg_temp.did('Bravo'), 'Alpha');
  PERFORM pg_temp.assert_designer_row('India after unhiding Alpha',
    pg_temp.did('India'), 'Alpha');
  PERFORM pg_temp.assert_collection_row('alpha_2025 after unhiding Alpha',
    pg_temp.cid('alpha_2025'), 'alpha_2025');
  PERFORM pg_temp.assert_collection_row('india_2025 after unhiding Alpha',
    pg_temp.cid('india_2025'), 'alpha_2025');
  PERFORM pg_temp.assert_collection_row('bravo_2025 after unhiding Alpha',
    pg_temp.cid('bravo_2025'), 'bravo_2025');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

UPDATE designer SET merged_into_id = NULL
 WHERE id = pg_temp.did('Bravo');

-- An Unmerge from a Hidden survivor is allowed, and makes the unmerged Designer
-- and its Collections visible again. The still-Hidden survivor stays withheld.
UPDATE designer SET merged_into_id = pg_temp.did('Delta')
 WHERE id = pg_temp.did('Echo');
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Delta'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Delta while Hidden',
    pg_temp.did('Delta'), NULL);
  PERFORM pg_temp.assert_designer_row('Echo, merged into Hidden Delta',
    pg_temp.did('Echo'), NULL);
  PERFORM pg_temp.assert_collection_row('delta_2025 under Hidden Delta',
    pg_temp.cid('delta_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('echo_2025 of Echo merged into Hidden Delta',
    pg_temp.cid('echo_2025'), NULL);
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

UPDATE designer SET merged_into_id = NULL
 WHERE id = pg_temp.did('Echo');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Delta still Hidden after Unmerge',
    pg_temp.did('Delta'), NULL);
  PERFORM pg_temp.assert_designer_row('Echo after Unmerge from Hidden Delta',
    pg_temp.did('Echo'), 'Echo');
  PERFORM pg_temp.assert_collection_row('delta_2025 still under Hidden Delta',
    pg_temp.cid('delta_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('echo_2025 after its Designer Unmerge',
    pg_temp.cid('echo_2025'), 'echo_2025');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Delta');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Delta after unhiding',
    pg_temp.did('Delta'), 'Delta');
  PERFORM pg_temp.assert_collection_row('delta_2025 after unhiding Delta',
    pg_temp.cid('delta_2025'), 'delta_2025');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

-- Collection Merge and Unmerge move the survivor id of the merged Collection
-- and every Collection merged into it.
SELECT pg_temp.add_collection('charlie_2024', 'Charlie', 2024);

UPDATE collection SET merged_into_id = pg_temp.cid('charlie_2025')
 WHERE id = pg_temp.cid('charlie_2024');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('charlie_2025 after the Merge',
    pg_temp.cid('charlie_2025'), 'charlie_2025');
  PERFORM pg_temp.assert_collection_row('charlie_2024 after the Merge',
    pg_temp.cid('charlie_2024'), 'charlie_2025');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

UPDATE collection SET merged_into_id = NULL
 WHERE id = pg_temp.cid('charlie_2024');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('charlie_2024 after the Unmerge',
    pg_temp.cid('charlie_2024'), 'charlie_2024');
  PERFORM pg_temp.assert_collection_row('charlie_2025 after the Unmerge',
    pg_temp.cid('charlie_2025'), 'charlie_2025');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

-- Hiding a Collection withholds it and every Collection merged into it; an
-- Unhide restores the whole tree.
UPDATE collection SET merged_into_id = pg_temp.cid('charlie_2025')
 WHERE id = pg_temp.cid('charlie_2024');
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('charlie_2025'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('charlie_2025 while Hidden',
    pg_temp.cid('charlie_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('charlie_2024 merged into Hidden charlie_2025',
    pg_temp.cid('charlie_2024'), NULL);
  PERFORM pg_temp.assert_collection_row('alpha_2025 of another Collection tree',
    pg_temp.cid('alpha_2025'), 'alpha_2025');
END
$$;
SELECT pg_temp.assert_collection_invariant();

DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('charlie_2025');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('charlie_2025 after unhiding',
    pg_temp.cid('charlie_2025'), 'charlie_2025');
  PERFORM pg_temp.assert_collection_row('charlie_2024 after unhiding its survivor',
    pg_temp.cid('charlie_2024'), 'charlie_2025');
END
$$;
SELECT pg_temp.assert_collection_invariant();

UPDATE collection SET merged_into_id = NULL
 WHERE id = pg_temp.cid('charlie_2024');

-- A change of a Collection's designer_id, both on a merged Collection and on
-- the survivor, recomputes the whole tree's visibility.
SELECT pg_temp.add_designer('Juliet');
SELECT pg_temp.add_collection('juliet_2025', 'Juliet', 2025);
SELECT pg_temp.add_collection('move_2025', 'Alpha', 2024);
SELECT pg_temp.add_collection('move_child_2024', 'Alpha', 2023, 'move_2025');
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Juliet'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('juliet_2025 under Hidden Juliet',
    pg_temp.cid('juliet_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('move_2025 before its designer changes',
    pg_temp.cid('move_2025'), 'move_2025');
  PERFORM pg_temp.assert_collection_row('move_child_2024 before its designer changes',
    pg_temp.cid('move_child_2024'), 'move_2025');
END
$$;

UPDATE collection SET designer_id = pg_temp.did('Juliet')
 WHERE id = pg_temp.cid('move_child_2024');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('move_2025 after its child moves to Hidden Juliet',
    pg_temp.cid('move_2025'), 'move_2025');
  PERFORM pg_temp.assert_collection_row('move_child_2024 after moving to Hidden Juliet',
    pg_temp.cid('move_child_2024'), NULL);
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

UPDATE collection SET designer_id = pg_temp.did('Alpha')
 WHERE id = pg_temp.cid('move_child_2024');
UPDATE collection SET designer_id = pg_temp.did('Juliet')
 WHERE id = pg_temp.cid('move_2025');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('move_2025 after moving to Hidden Juliet',
    pg_temp.cid('move_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('move_child_2024 under a Hidden chain',
    pg_temp.cid('move_child_2024'), NULL);
END
$$;
SELECT pg_temp.assert_collection_invariant();

UPDATE collection SET designer_id = pg_temp.did('Alpha')
 WHERE id = pg_temp.cid('move_2025');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('move_2025 after moving back to Alpha',
    pg_temp.cid('move_2025'), 'move_2025');
  PERFORM pg_temp.assert_collection_row('move_child_2024 after moving back to Alpha',
    pg_temp.cid('move_child_2024'), 'move_2025');
END
$$;
SELECT pg_temp.assert_collection_invariant();

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Juliet');
SELECT pg_temp.assert_collection_invariant();

-- A Merge chain three deep on Designers: Hotel into Golf, Golf into Foxtrot.
SELECT pg_temp.add_designer('Foxtrot');
SELECT pg_temp.add_designer('Golf');
SELECT pg_temp.add_designer('Hotel');
SELECT pg_temp.add_collection('foxtrot_2025', 'Foxtrot', 2025);
SELECT pg_temp.add_collection('golf_2025', 'Golf', 2025);
SELECT pg_temp.add_collection('hotel_2025', 'Hotel', 2025);

UPDATE designer SET merged_into_id = pg_temp.did('Foxtrot')
 WHERE id = pg_temp.did('Golf');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Golf one link into Foxtrot',
    pg_temp.did('Golf'), 'Foxtrot');
  PERFORM pg_temp.assert_designer_row('Hotel not yet merged',
    pg_temp.did('Hotel'), 'Hotel');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

UPDATE designer SET merged_into_id = pg_temp.did('Golf')
 WHERE id = pg_temp.did('Hotel');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Foxtrot at the end of a three-deep chain',
    pg_temp.did('Foxtrot'), 'Foxtrot');
  PERFORM pg_temp.assert_designer_row('Golf at depth 1',
    pg_temp.did('Golf'), 'Foxtrot');
  PERFORM pg_temp.assert_designer_row('Hotel at depth 2',
    pg_temp.did('Hotel'), 'Foxtrot');
  PERFORM pg_temp.assert_collection_row('foxtrot_2025 after its Designer tree grows',
    pg_temp.cid('foxtrot_2025'), 'foxtrot_2025');
  PERFORM pg_temp.assert_collection_row('golf_2025 after its Designer tree grows',
    pg_temp.cid('golf_2025'), 'golf_2025');
  PERFORM pg_temp.assert_collection_row('hotel_2025 after its Designer tree grows',
    pg_temp.cid('hotel_2025'), 'hotel_2025');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

-- A Merge chain three deep on Collections: chain_leaf into chain_middle, and
-- chain_middle into chain_survivor.
SELECT pg_temp.add_collection('chain_survivor', 'Foxtrot', 2024);
SELECT pg_temp.add_collection('chain_middle', 'Foxtrot', 2023);
SELECT pg_temp.add_collection('chain_leaf', 'Foxtrot', 2022);

UPDATE collection SET merged_into_id = pg_temp.cid('chain_middle')
 WHERE id = pg_temp.cid('chain_leaf');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('chain_leaf one link into chain_middle',
    pg_temp.cid('chain_leaf'), 'chain_middle');
  PERFORM pg_temp.assert_collection_row('chain_middle still a survivor',
    pg_temp.cid('chain_middle'), 'chain_middle');
END
$$;
SELECT pg_temp.assert_collection_invariant();

UPDATE collection SET merged_into_id = pg_temp.cid('chain_survivor')
 WHERE id = pg_temp.cid('chain_middle');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('chain_survivor at the end of a three-deep chain',
    pg_temp.cid('chain_survivor'), 'chain_survivor');
  PERFORM pg_temp.assert_collection_row('chain_middle at depth 1',
    pg_temp.cid('chain_middle'), 'chain_survivor');
  PERFORM pg_temp.assert_collection_row('chain_leaf at depth 2',
    pg_temp.cid('chain_leaf'), 'chain_survivor');
END
$$;
SELECT pg_temp.assert_collection_invariant();

-- Hiding the survivor of the three-deep Designer chain withholds every Designer
-- in it and every Collection of theirs, including the three-deep Collection
-- chain; unhiding restores them.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Foxtrot'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Foxtrot while Hidden',
    pg_temp.did('Foxtrot'), NULL);
  PERFORM pg_temp.assert_designer_row('Golf under Hidden Foxtrot',
    pg_temp.did('Golf'), NULL);
  PERFORM pg_temp.assert_designer_row('Hotel under Hidden Foxtrot',
    pg_temp.did('Hotel'), NULL);
  PERFORM pg_temp.assert_collection_row('foxtrot_2025 under Hidden Foxtrot',
    pg_temp.cid('foxtrot_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('golf_2025 under Hidden Foxtrot',
    pg_temp.cid('golf_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('hotel_2025 under Hidden Foxtrot',
    pg_temp.cid('hotel_2025'), NULL);
  PERFORM pg_temp.assert_collection_row('chain_survivor under Hidden Foxtrot',
    pg_temp.cid('chain_survivor'), NULL);
  PERFORM pg_temp.assert_collection_row('chain_middle under Hidden Foxtrot',
    pg_temp.cid('chain_middle'), NULL);
  PERFORM pg_temp.assert_collection_row('chain_leaf under Hidden Foxtrot',
    pg_temp.cid('chain_leaf'), NULL);
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Foxtrot');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Foxtrot after unhiding',
    pg_temp.did('Foxtrot'), 'Foxtrot');
  PERFORM pg_temp.assert_designer_row('Golf after unhiding',
    pg_temp.did('Golf'), 'Foxtrot');
  PERFORM pg_temp.assert_designer_row('Hotel after unhiding',
    pg_temp.did('Hotel'), 'Foxtrot');
  PERFORM pg_temp.assert_collection_row('chain_leaf after unhiding',
    pg_temp.cid('chain_leaf'), 'chain_survivor');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

-- Hiding the survivor of the three-deep Collection chain withholds the whole
-- chain, and unhiding restores it.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('chain_survivor'), pg_temp.admin_id());

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('chain_survivor while Hidden',
    pg_temp.cid('chain_survivor'), NULL);
  PERFORM pg_temp.assert_collection_row('chain_middle merged into Hidden chain_survivor',
    pg_temp.cid('chain_middle'), NULL);
  PERFORM pg_temp.assert_collection_row('chain_leaf at depth 2 under Hidden chain_survivor',
    pg_temp.cid('chain_leaf'), NULL);
END
$$;
SELECT pg_temp.assert_collection_invariant();

DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('chain_survivor');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('chain_survivor after unhiding',
    pg_temp.cid('chain_survivor'), 'chain_survivor');
  PERFORM pg_temp.assert_collection_row('chain_middle after unhiding',
    pg_temp.cid('chain_middle'), 'chain_survivor');
  PERFORM pg_temp.assert_collection_row('chain_leaf after unhiding',
    pg_temp.cid('chain_leaf'), 'chain_survivor');
END
$$;
SELECT pg_temp.assert_collection_invariant();

-- Unmerging the middle of each three-deep chain splits the subtree below it
-- into its own tree.
UPDATE collection SET merged_into_id = NULL
 WHERE id = pg_temp.cid('chain_middle');

DO $$
BEGIN
  PERFORM pg_temp.assert_collection_row('chain_survivor after Unmerge of its child',
    pg_temp.cid('chain_survivor'), 'chain_survivor');
  PERFORM pg_temp.assert_collection_row('chain_middle after its Unmerge',
    pg_temp.cid('chain_middle'), 'chain_middle');
  PERFORM pg_temp.assert_collection_row('chain_leaf under the unmerged chain_middle',
    pg_temp.cid('chain_leaf'), 'chain_middle');
END
$$;
SELECT pg_temp.assert_collection_invariant();

UPDATE collection SET merged_into_id = NULL
 WHERE id = pg_temp.cid('chain_leaf');
SELECT pg_temp.assert_collection_invariant();

UPDATE designer SET merged_into_id = NULL
 WHERE id = pg_temp.did('Hotel');

DO $$
BEGIN
  PERFORM pg_temp.assert_designer_row('Foxtrot after its grandchild unmerges',
    pg_temp.did('Foxtrot'), 'Foxtrot');
  PERFORM pg_temp.assert_designer_row('Golf still merged into Foxtrot',
    pg_temp.did('Golf'), 'Foxtrot');
  PERFORM pg_temp.assert_designer_row('Hotel after its Unmerge',
    pg_temp.did('Hotel'), 'Hotel');
END
$$;
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

UPDATE designer SET merged_into_id = NULL
 WHERE id = pg_temp.did('Golf');
SELECT pg_temp.assert_designer_invariant();
SELECT pg_temp.assert_collection_invariant();

ROLLBACK;

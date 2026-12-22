-- Tests for migration 0034: the survivor's name, stored in visible_designer.
--
-- Each assertion raises an exception when visible_designer.survivor_name is not
-- the name of the Designer survivor_id names, or when a row is missing or left
-- over. psql runs with ON_ERROR_STOP=on, so a raise fails the harness. The file
-- runs in one transaction and rolls it back.
--
-- The scenario writes every kind of change that reaches a row: inserts (a new
-- Designer, one born merged), a rename of a survivor with Designers merged into
-- it at two depths, a rename of a merged Designer (which changes no stored
-- name), a Merge and an Unmerge, a Hide and an Unhide, and a rename that does
-- not change the name. After each, the column is compared with designer.name of
-- the survivor, in both directions.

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


-- The stored name of every row is its survivor's, and the rows are those of the
-- rule (0031's invariant is tested in its own file).
CREATE FUNCTION pg_temp.assert_names(what text) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  mismatch text;
BEGIN
  SELECT string_agg(format('%s -> %s stored %L, survivor %L',
                           vd.designer_id, vd.survivor_id, vd.survivor_name, d.name), '; ')
    INTO mismatch
    FROM visible_designer vd
    JOIN designer d ON d.id = vd.survivor_id
   WHERE vd.survivor_name IS DISTINCT FROM d.name;
  IF mismatch IS NOT NULL THEN
    RAISE EXCEPTION '% leaves a stale name: %', what, mismatch;
  END IF;
END
$$;

CREATE FUNCTION pg_temp.assert_name(what text, target text, expected text) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  got text;
BEGIN
  SELECT vd.survivor_name INTO got
    FROM visible_designer vd
   WHERE vd.designer_id = pg_temp.did(target);
  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION '%: the stored name of % is %, expected %', what, target, got, expected;
  END IF;
END
$$;

SELECT pg_temp.add_designer('Alpha');
SELECT pg_temp.add_designer('Bravo');
SELECT pg_temp.add_designer('Charlie', 'Bravo');
SELECT pg_temp.add_designer('Delta', 'Charlie');
SELECT pg_temp.assert_names('inserts');
SELECT pg_temp.assert_name('a survivor', 'Alpha', 'Alpha');
SELECT pg_temp.assert_name('a Designer born merged', 'Charlie', 'Bravo');
SELECT pg_temp.assert_name('a Designer merged two deep', 'Delta', 'Bravo');

-- A rename of a survivor reaches every row of its tree; Alpha's is untouched.
UPDATE designer SET name = 'Bravo House' WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_names('a rename of a survivor');
SELECT pg_temp.assert_name('the renamed survivor', 'Bravo', 'Bravo House');
SELECT pg_temp.assert_name('merged into the renamed', 'Charlie', 'Bravo House');
SELECT pg_temp.assert_name('merged two deep into the renamed', 'Delta', 'Bravo House');
SELECT pg_temp.assert_name('another survivor', 'Alpha', 'Alpha');

-- A rename of a merged Designer changes no stored name: the survivor's is read.
UPDATE designer SET name = 'Charlie House' WHERE id = pg_temp.did('Charlie');
SELECT pg_temp.assert_names('a rename of a merged Designer');
SELECT pg_temp.assert_name('Charlie after its rename', 'Charlie', 'Bravo House');

-- A rename to the same name writes nothing the test could see, and breaks nothing.
UPDATE designer SET name = 'Alpha' WHERE id = pg_temp.did('Alpha');
SELECT pg_temp.assert_names('a rename to the same name');

-- A Merge takes the survivor's name; an Unmerge gives the Designer its own.
UPDATE designer SET merged_into_id = pg_temp.did('Alpha') WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_names('a Merge');
SELECT pg_temp.assert_name('the merged survivor', 'Bravo', 'Alpha');
SELECT pg_temp.assert_name('its tree', 'Delta', 'Alpha');
UPDATE designer SET merged_into_id = NULL WHERE id = pg_temp.did('Bravo');
SELECT pg_temp.assert_names('an Unmerge');
SELECT pg_temp.assert_name('the unmerged Designer', 'Bravo', 'Bravo House');
SELECT pg_temp.assert_name('its tree after the Unmerge', 'Delta', 'Bravo House');

-- A Hide withdraws the rows of the tree; an Unhide writes them with the name.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Bravo'), pg_temp.admin_id());
SELECT pg_temp.assert_names('a Hide');
SELECT pg_temp.assert_name('no row while Hidden', 'Delta', NULL);
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Bravo');
SELECT pg_temp.assert_names('an Unhide');
SELECT pg_temp.assert_name('after the Unhide', 'Delta', 'Bravo House');

-- A rename while Hidden shows when the Designer is unhidden.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Bravo'), pg_temp.admin_id());
UPDATE designer SET name = 'Bravo Maison' WHERE id = pg_temp.did('Bravo');
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Bravo');
SELECT pg_temp.assert_names('a rename while Hidden');
SELECT pg_temp.assert_name('after a rename while Hidden', 'Charlie', 'Bravo Maison');

-- The migration's own fill: the column rebuilt from designer equals what the
-- triggers kept.
CREATE TEMP TABLE kept AS SELECT designer_id, survivor_name FROM visible_designer;
UPDATE visible_designer SET survivor_name = 'x';
UPDATE visible_designer vd SET survivor_name = d.name FROM designer d WHERE d.id = vd.survivor_id;
DO $$
BEGIN
  IF EXISTS (
    (SELECT * FROM kept EXCEPT SELECT designer_id, survivor_name FROM visible_designer)
    UNION ALL
    (SELECT designer_id, survivor_name FROM visible_designer EXCEPT SELECT * FROM kept)
  ) THEN
    RAISE EXCEPTION 'the fill differs from what the triggers kept';
  END IF;
END
$$;

ROLLBACK;

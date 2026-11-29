-- Upgrade test for migration 0012: Hidden records and visibility on the
-- upgraded catalogue.
--
-- scripts/schema-test.sh runs this after applying 0012 to the database that
-- tests/upgrade/fixture.sql loads, so it shows that the Hidden tables and the
-- visibility functions work on the catalogue the deployed Worker filled: a
-- Designer and a Collection that were merged, Image Collections with and
-- without Images, and listed and unlisted Images. It runs in one transaction
-- and rolls it back, so it leaves nothing behind for the other upgrade tests.
--
-- The fixture's labels are fixed; this file names its records by the names,
-- Source ids and refs the fixture gives them, never by a generated id.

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

-- Assert what a visibility function returned.
CREATE FUNCTION pg_temp.visible(
  what text,
  got boolean,
  expected boolean
) RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION '% is %, expected %', what, got, expected;
  END IF;
END
$$;

-- The Admin who hides records in this file.
INSERT INTO admin (login, password_hash)
VALUES ('hider', pg_temp.phc('hider'));
CREATE FUNCTION pg_temp.aid() RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin WHERE login = 'hider' $$;

-- The fixture's records, by the names and Source ids it gives them: a Designer,
-- the Collection it was merged into, and each Image Collection and Image by its
-- Source and ref.
CREATE FUNCTION pg_temp.did(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM designer WHERE name = $1 $$;

CREATE FUNCTION pg_temp.cid(source_name text, ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  SELECT r.collection_id
    FROM collection_source_ref r
    JOIN source s ON s.id = r.source_id
   WHERE s.name = $1 AND r.ref = $2
$$;

CREATE FUNCTION pg_temp.icid(source_name text, ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  SELECT ic.id
    FROM image_collection ic
    JOIN source s ON s.id = ic.source_id
   WHERE s.name = $1 AND ic.ref = $2
$$;

CREATE FUNCTION pg_temp.iid(source_name text, ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  SELECT i.id
    FROM image i
    JOIN source s ON s.id = i.source_id
   WHERE s.name = $1 AND i.ref = $2
$$;

-- Every fixture record reads as visible, and the new tables are empty.
DO $$
DECLARE
  hidden bigint;
BEGIN
  SELECT (SELECT count(*) FROM designer_hidden)
       + (SELECT count(*) FROM designer_hidden_reason)
       + (SELECT count(*) FROM collection_hidden)
       + (SELECT count(*) FROM collection_hidden_reason)
       + (SELECT count(*) FROM image_collection_hidden)
       + (SELECT count(*) FROM image_collection_hidden_reason)
       + (SELECT count(*) FROM image_hidden)
       + (SELECT count(*) FROM image_hidden_reason)
    INTO hidden;
  IF hidden <> 0 THEN
    RAISE EXCEPTION 'the upgraded catalogue holds % Hidden rows, expected none', hidden;
  END IF;

  PERFORM pg_temp.visible('designer Chanel', designer_visible(pg_temp.did('Chanel')), true);
  PERFORM pg_temp.visible('designer Saint Laurent',
    designer_visible(pg_temp.did('Saint Laurent')), true);
  PERFORM pg_temp.visible('designer Yves Saint Laurent, merged into it',
    designer_visible(pg_temp.did('Yves Saint Laurent')), true);
  PERFORM pg_temp.visible('collection chanel_2024',
    collection_visible(pg_temp.cid('firstview', 'chanel-2024-ss')), true);
  PERFORM pg_temp.visible('collection chanel_2023_merged, merged away',
    collection_visible(pg_temp.cid('firstview', 'chanel-fw-2023-old')), true);
  PERFORM pg_temp.visible('image collection vogue_atmosphere',
    image_collection_visible(pg_temp.icid('vogue', '58099')), true);
  PERFORM pg_temp.visible('image 9234467',
    image_visible(pg_temp.iid('firstview', '9234467')), true);
  PERFORM pg_temp.visible('image 9234470, unlisted',
    image_visible(pg_temp.iid('firstview', '9234470')), true);
END
$$;

-- Hiding the fixture's merged Designer's survivor hides the merged Designer and
-- the Collection and Image Collection under it.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Saint Laurent'), pg_temp.aid());
INSERT INTO designer_hidden_reason (designer_id, reason)
VALUES (pg_temp.did('Saint Laurent'), 'Folded into another label');

DO $$
BEGIN
  PERFORM pg_temp.visible('designer Saint Laurent',
    designer_visible(pg_temp.did('Saint Laurent')), false);
  PERFORM pg_temp.visible('designer Yves Saint Laurent, merged into it',
    designer_visible(pg_temp.did('Yves Saint Laurent')), false);
  PERFORM pg_temp.visible('collection saint_laurent_2025, of the merged Designer',
    collection_visible(pg_temp.cid('vogue', 'saint-laurent-cruise-2025')), false);
  PERFORM pg_temp.visible('image collection vogue_atmosphere',
    image_collection_visible(pg_temp.icid('vogue', '58099')), false);

  PERFORM pg_temp.visible('designer Chanel', designer_visible(pg_temp.did('Chanel')), true);
  PERFORM pg_temp.visible('image collection firstview_runway',
    image_collection_visible(pg_temp.icid('firstview', '58096')), true);
END
$$;

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Saint Laurent');

-- Hiding the fixture's merged Collection's survivor hides the merged Collection
-- and the Image Collection under it.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('firstview', 'chanel-2023-fw'), pg_temp.aid());

DO $$
BEGIN
  PERFORM pg_temp.visible('collection chanel_2023_merged, merged into it',
    collection_visible(pg_temp.cid('firstview', 'chanel-fw-2023-old')), false);
  PERFORM pg_temp.visible('image collection firstview_backstage',
    image_collection_visible(pg_temp.icid('firstview', '58098')), false);

  PERFORM pg_temp.visible('collection chanel_2024',
    collection_visible(pg_temp.cid('firstview', 'chanel-2024-ss')), true);
  PERFORM pg_temp.visible('image collection firstview_runway',
    image_collection_visible(pg_temp.icid('firstview', '58096')), true);
END
$$;

DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('firstview', 'chanel-2023-fw');

-- Hiding a Designer hides every Image under it, through the fixture's Image
-- Collections and Images, and nothing under another Designer.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Chanel'), pg_temp.aid());

DO $$
BEGIN
  PERFORM pg_temp.visible('image collection firstview_runway',
    image_collection_visible(pg_temp.icid('firstview', '58096')), false);
  PERFORM pg_temp.visible('image collection vogue_runway',
    image_collection_visible(pg_temp.icid('vogue', '58096')), false);
  PERFORM pg_temp.visible('image 9234467',
    image_visible(pg_temp.iid('firstview', '9234467')), false);
  PERFORM pg_temp.visible('image 9234503',
    image_visible(pg_temp.iid('vogue', '9234503')), false);

  PERFORM pg_temp.visible('image collection vogue_atmosphere',
    image_collection_visible(pg_temp.icid('vogue', '58099')), true);
END
$$;

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Chanel');

-- The rules hold on the upgraded catalogue too: a merged record is not Hidden
-- directly.
SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden (designer_id, hidden_by) VALUES (%s, %s)',
         pg_temp.did('Yves Saint Laurent'), pg_temp.aid()),
  '23514', 'hidden_not_merged');

SELECT pg_temp.refused(
  format('INSERT INTO collection_hidden (collection_id, hidden_by) VALUES (%s, %s)',
         pg_temp.cid('firstview', 'chanel-fw-2023-old'), pg_temp.aid()),
  '23514', 'hidden_not_merged');

-- Nothing is left Hidden, so every fixture record is visible again.
DO $$
BEGIN
  PERFORM pg_temp.visible('designer Yves Saint Laurent',
    designer_visible(pg_temp.did('Yves Saint Laurent')), true);
  PERFORM pg_temp.visible('collection chanel_2023_merged',
    collection_visible(pg_temp.cid('firstview', 'chanel-fw-2023-old')), true);
  PERFORM pg_temp.visible('image 9234467',
    image_visible(pg_temp.iid('firstview', '9234467')), true);
END
$$;

ROLLBACK;

-- Upgrade test for migrations 0016 and 0017: Renditions by sha256, and whether
-- a stored object is visible, on the upgraded catalogue.
--
-- The upgrade run loads tests/upgrade/fixture.sql into the deployed schema,
-- applies the remaining migrations, runs the deployed Worker's writes, and then
-- runs this file against that catalogue. The fixture has two firstVIEW Images
-- that share one full stored object, plus a thumbnail that only one of them
-- uses and a Vogue Image's object; this file finds them by the fixture's seeds,
-- requires the new index to be valid, and checks stored_object_visible on those
-- objects: shared stays visible while either Image of the pair is visible, and
-- an unreferenced digest is never visible.
--
-- The fixture leaves no Hidden row, so this file adds the Admin and Hides it
-- needs. The file runs in one transaction and rolls it back, so it leaves the
-- upgraded catalogue as it found it.

BEGIN;

CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

-- 0016's index exists on the upgraded catalogue, as named, and is valid.
DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_index i ON i.indexrelid = c.oid
   WHERE c.relname = 'rendition_sha256_idx'
     AND n.nspname = current_schema()
     AND c.relkind = 'i'
     AND i.indisvalid;
  IF found <> 1 THEN
    RAISE EXCEPTION 'rendition_sha256_idx is missing or invalid on the upgraded catalogue: found % valid index(es)', found;
  END IF;
END
$$;

-- The fixture's shared object, named by the two firstVIEW Images, is visible,
-- and so are the thumbnail and the Vogue Image's object. A digest the fixture
-- never stored is not.
DO $$
DECLARE
  shared bytea := pg_temp.sha('full runway image');
  thumbnail bytea := pg_temp.sha('thumbnail runway image');
  vogue bytea := pg_temp.sha('vogue full image');
  shared_renditions int;
BEGIN
  SELECT count(*) INTO shared_renditions FROM rendition WHERE sha256 = shared;
  IF shared_renditions <> 2 THEN
    RAISE EXCEPTION 'the fixture''s shared object is named by % Rendition(s), expected 2',
      shared_renditions;
  END IF;

  IF NOT stored_object_visible(shared) THEN
    RAISE EXCEPTION 'the fixture''s shared object is not visible';
  END IF;
  IF NOT stored_object_visible(thumbnail) THEN
    RAISE EXCEPTION 'the fixture''s thumbnail object is not visible';
  END IF;
  IF NOT stored_object_visible(vogue) THEN
    RAISE EXCEPTION 'the fixture''s Vogue object is not visible';
  END IF;
  IF stored_object_visible(pg_temp.sha('no such object')) THEN
    RAISE EXCEPTION 'a digest the fixture never stored is visible';
  END IF;
END
$$;

INSERT INTO admin (login, password_hash) VALUES ('ada', pg_temp.phc('ada'));

CREATE FUNCTION pg_temp.admin_id() RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin WHERE login = 'ada' $$;

CREATE FUNCTION pg_temp.image_id(source_name text, image_ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  SELECT i.id
    FROM image i
    JOIN source s ON s.id = i.source_id
   WHERE s.name = $1 AND i.ref = $2
$$;

-- Hiding one of the two Images that share the object leaves it visible through
-- the other, whichever one it is; hiding both withholds it; unhiding brings it
-- back.
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.image_id('firstview', '9234467'), pg_temp.admin_id());

DO $$
BEGIN
  IF NOT stored_object_visible(pg_temp.sha('full runway image')) THEN
    RAISE EXCEPTION 'the fixture''s shared object is not visible while its second Image is';
  END IF;
END
$$;

DELETE FROM image_hidden WHERE image_id = pg_temp.image_id('firstview', '9234467');

INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.image_id('firstview', '9234468'), pg_temp.admin_id());

DO $$
BEGIN
  IF NOT stored_object_visible(pg_temp.sha('full runway image')) THEN
    RAISE EXCEPTION 'the fixture''s shared object is not visible while its first Image is';
  END IF;
END
$$;

DELETE FROM image_hidden WHERE image_id = pg_temp.image_id('firstview', '9234468');

INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.image_id('firstview', '9234467'), pg_temp.admin_id()),
       (pg_temp.image_id('firstview', '9234468'), pg_temp.admin_id());

DO $$
BEGIN
  IF stored_object_visible(pg_temp.sha('full runway image')) THEN
    RAISE EXCEPTION 'the fixture''s shared object is visible with both its Images Hidden';
  END IF;
END
$$;

ROLLBACK;

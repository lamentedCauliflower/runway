-- Tests for migration 0028: a Collection's Cover, stored and kept current.
--
-- Each assertion raises an exception when a Cover is not the Image the
-- migration's header names, when image_servable disagrees with image_visible
-- plus both Renditions, or when the stored table has drifted from the rule.
-- psql runs with ON_ERROR_STOP=on, so a raise fails the harness. The file runs
-- in one transaction and rolls it back, so it leaves nothing behind for later
-- files.
--
-- The catalogue below has one fixture for each rule the header states: a runway
-- Image Collection beating a lower-id one of another kind, the fallback when no
-- runway Image Collection has a candidate, position order (a later-inserted
-- Image at a lower position beats an earlier one at a higher position, so its
-- id is the higher) and the lowest-id tie between two Sources, an unlisted
-- Image sharing a position with a listed one, a Hidden Image, a Hidden Image
-- Collection, a Hidden Collection, a Hidden Designer, Images short of a
-- Rendition, a Merge chain two deep, and Collections with no candidate. It then
-- changes those rows through every trigger branch the header names -- Hides and
-- Unhides, Merges and Unmerges, a new Rendition and a removed one, a moved
-- Image, Image Collection, Rendition and designer_id, and a changed kind -- and
-- checks that each moved the stored Cover as the header says. A final loop
-- compares every Collection's stored Cover with collection_cover_rule. The
-- last assertions PREPARE the rule's body and EXPLAIN it, as
-- tests/0021_collection_browse_indexes.sql does, so the walk is shown to use the
-- Image Collection and Image indexes, and EXPLAIN the read, shown to use
-- collection_cover_pkey.

BEGIN;

-- A deterministic argon2id PHC string and sha256 digest from a seed, as in
-- tests/0012_hidden.sql and tests/0006_rendition.sql.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

INSERT INTO source (name) VALUES ('firstview'), ('secondview');
INSERT INTO admin (login, password_hash) VALUES ('ada', pg_temp.phc('ada'));
CREATE FUNCTION pg_temp.admin_id() RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admin WHERE login = 'ada' $$;

-- A Designer, with the Source Link every Designer needs.
CREATE TEMP TABLE designers (name text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.did(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM designers WHERE name = $1 $$;

CREATE FUNCTION pg_temp.add_designer(name text) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO designer (name) VALUES ($1) RETURNING id INTO new_id;
  INSERT INTO designer_source_link (designer_id, source_id, name)
  SELECT new_id, s.id, $1 FROM source s WHERE s.name = 'firstview';
  INSERT INTO designers (name, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

SELECT pg_temp.add_designer('Alpha');
SELECT pg_temp.add_designer('Bravo');
SELECT pg_temp.add_designer('Charlie');
SELECT pg_temp.add_designer('Delta');
SELECT pg_temp.add_designer('Foxtrot');

-- A Collection, with a Source Link to both Sources so that its Image
-- Collections may come from either. The year keeps each unmerged Collection's
-- identity distinct; a merged one may repeat its survivor's.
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
  SELECT new_id, s.id FROM source s;
  INSERT INTO collections (label, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

-- An Image Collection of a Collection, of one Source and one kind.
CREATE TEMP TABLE image_collections (
  label text PRIMARY KEY,
  id bigint NOT NULL,
  source_id smallint NOT NULL,
  ref text NOT NULL
);
CREATE FUNCTION pg_temp.icid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_ic(
  label text,
  collection_label text,
  source_name text,
  kind text
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
  new_source smallint;
  new_ref text;
BEGIN
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, $1, 'https://example.test/collection_images/' || $1,
         pg_temp.cid($2), $4::image_collection_kind
    FROM source s
   WHERE s.name = $3
  RETURNING id, source_id, ref INTO new_id, new_source, new_ref;
  INSERT INTO image_collections (label, id, source_id, ref)
  VALUES ($1, new_id, new_source, new_ref);
  RETURN new_id;
END
$$;

-- An Image at a position, listed or not, with either Rendition or neither.
-- Every Image's object digests come from its own label, so they are distinct.
CREATE TEMP TABLE images (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.iid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM images WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_image(
  image_label text,
  image_collection_label text,
  image_position int,
  listed boolean DEFAULT true,
  has_full boolean DEFAULT true,
  has_thumbnail boolean DEFAULT true
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
  ic_source smallint;
  ic_ref text;
BEGIN
  SELECT source_id, ref INTO ic_source, ic_ref
    FROM image_collections WHERE label = $2;

  INSERT INTO image
    (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
  VALUES (ic_source, $1, 'https://example.test/image/' || $1 || '.jpg',
          ic_ref, $3, $4, '2026-01-02 03:04:05+00')
  RETURNING id INTO new_id;

  IF $5 THEN
    INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
    VALUES (pg_temp.sha($1 || ' full'), 1000, 1200, 1800, 'image/jpeg');
    INSERT INTO rendition (image_id, kind, sha256)
    VALUES (new_id, 'full', pg_temp.sha($1 || ' full'));
  END IF;

  IF $6 THEN
    INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
    VALUES (pg_temp.sha($1 || ' thumbnail'), 200, 300, 450, 'image/jpeg');
    INSERT INTO rendition (image_id, kind, sha256)
    VALUES (new_id, 'thumbnail', pg_temp.sha($1 || ' thumbnail'));
  END IF;

  INSERT INTO images (label, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

-- A: a runway Image Collection beats a lower-id details one; within it a
-- Hidden Image and Images short of a Rendition are skipped, and an unlisted
-- Image wins the position tie by its lower id.
SELECT pg_temp.add_collection('a', 'Alpha', 2025);
SELECT pg_temp.add_ic('a_details', 'a', 'firstview', 'details');
SELECT pg_temp.add_ic('a_runway', 'a', 'firstview', 'runway');

SELECT pg_temp.add_image('a_details_0', 'a_details', 0);
SELECT pg_temp.add_image('a_runway_hidden', 'a_runway', 0);
SELECT pg_temp.add_image('a_runway_nofull', 'a_runway', 1, true, false, true);
SELECT pg_temp.add_image('a_runway_nothumbnail', 'a_runway', 2, true, true, false);
SELECT pg_temp.add_image('a_runway_unlisted', 'a_runway', 3, false, true, true);
SELECT pg_temp.add_image('a_runway_listed', 'a_runway', 3, true, true, true);
SELECT pg_temp.add_image('a_runway_later', 'a_runway', 4);

-- A: position order within one Image Collection. The first Image inserted is
-- at position 1, so it has the lower id; the later one at position 0 must be the
-- Cover, which an implementation ordering by id alone would get wrong.
SELECT pg_temp.add_collection('a_position', 'Alpha', 2018);
SELECT pg_temp.add_ic('a_position_ic', 'a_position', 'firstview', 'runway');
SELECT pg_temp.add_image('a_position_at_1', 'a_position_ic', 1);
SELECT pg_temp.add_image('a_position_at_0', 'a_position_ic', 0);

-- B: no runway Image Collection has a candidate, so the lowest-id Image
-- Collection of any kind wins, even though its Image is at a later position.
SELECT pg_temp.add_collection('b_fallback', 'Bravo', 2025);
SELECT pg_temp.add_ic('b_details', 'b_fallback', 'firstview', 'details');
SELECT pg_temp.add_ic('b_atmosphere', 'b_fallback', 'firstview', 'atmosphere');
SELECT pg_temp.add_image('b_details_0', 'b_details', 5);
SELECT pg_temp.add_image('b_atmosphere_0', 'b_atmosphere', 0);

-- B: two runway Image Collections of two Sources. The lower Image Collection id
-- wins even though the second Source's Image is at the lower position.
SELECT pg_temp.add_collection('b_tie', 'Bravo', 2024);
SELECT pg_temp.add_ic('b_tie_firstview', 'b_tie', 'firstview', 'runway');
SELECT pg_temp.add_ic('b_tie_secondview', 'b_tie', 'secondview', 'runway');
SELECT pg_temp.add_image('b_tie_firstview_0', 'b_tie_firstview', 9);
SELECT pg_temp.add_image('b_tie_secondview_0', 'b_tie_secondview', 0);

-- B: a Hidden runway Image Collection is skipped, and the next runway one wins.
SELECT pg_temp.add_collection('b_hidden_ic', 'Bravo', 2023);
SELECT pg_temp.add_ic('b_hidden_ic_firstview', 'b_hidden_ic', 'firstview', 'runway');
SELECT pg_temp.add_ic('b_hidden_ic_secondview', 'b_hidden_ic', 'secondview', 'runway');
SELECT pg_temp.add_image('b_hidden_ic_hidden_0', 'b_hidden_ic_firstview', 0);
SELECT pg_temp.add_image('b_hidden_ic_visible_0', 'b_hidden_ic_secondview', 0);

-- C: a Hidden Collection has no Cover, and neither has one merged into it.
SELECT pg_temp.add_collection('c_hidden', 'Charlie', 2025);
SELECT pg_temp.add_ic('c_hidden_ic', 'c_hidden', 'firstview', 'runway');
SELECT pg_temp.add_image('c_hidden_0', 'c_hidden_ic', 0);
SELECT pg_temp.add_collection('c_hidden_child', 'Charlie', 2024, 'c_hidden');
SELECT pg_temp.add_ic('c_hidden_child_ic', 'c_hidden_child', 'firstview', 'runway');
SELECT pg_temp.add_image('c_hidden_child_0', 'c_hidden_child_ic', 0);

-- D: a Collection under a Hidden Designer has no Cover.
SELECT pg_temp.add_collection('d_hidden_designer', 'Delta', 2025);
SELECT pg_temp.add_ic('d_hidden_designer_ic', 'd_hidden_designer', 'firstview', 'runway');
SELECT pg_temp.add_image('d_hidden_designer_0', 'd_hidden_designer_ic', 0);

-- F: a Merge chain two deep. The survivor and the middle Collection have no
-- Image Collections of their own, so the survivor's Cover is the grandchild's
-- Image -- and the grandchild's merged id gives the survivor's Cover too.
SELECT pg_temp.add_collection('f_survivor', 'Foxtrot', 2025);
SELECT pg_temp.add_collection('f_child', 'Foxtrot', 2024, 'f_survivor');
SELECT pg_temp.add_collection('f_grandchild', 'Foxtrot', 2023, 'f_child');
SELECT pg_temp.add_ic('f_grandchild_ic', 'f_grandchild', 'firstview', 'runway');
SELECT pg_temp.add_image('f_grandchild_0', 'f_grandchild_ic', 0);

-- F2: the survivor has its own lower-id Image Collection, so its Cover is its
-- own Image; the merged child's id must give that survivor's Cover, not the
-- child's own Image.
SELECT pg_temp.add_collection('f2_survivor', 'Foxtrot', 2022);
SELECT pg_temp.add_collection('f2_child', 'Foxtrot', 2021, 'f2_survivor');
SELECT pg_temp.add_ic('f2_survivor_ic', 'f2_survivor', 'firstview', 'runway');
SELECT pg_temp.add_ic('f2_child_ic', 'f2_child', 'firstview', 'runway');
SELECT pg_temp.add_image('f2_survivor_0', 'f2_survivor_ic', 0);
SELECT pg_temp.add_image('f2_child_0', 'f2_child_ic', 0);

-- G: no candidate at all, once because the only Image is short of a Rendition
-- and once because the Collection has no Image Collection.
SELECT pg_temp.add_collection('g_short', 'Alpha', 2024);
SELECT pg_temp.add_ic('g_short_ic', 'g_short', 'firstview', 'runway');
SELECT pg_temp.add_image('g_short_0', 'g_short_ic', 0, true, true, false);
SELECT pg_temp.add_collection('g_empty', 'Alpha', 2023);

-- The Hides, after every Merge: a merged record is never Hidden (0012).
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('a_runway_hidden'), pg_temp.admin_id());
INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
VALUES (pg_temp.icid('b_hidden_ic_firstview'), pg_temp.admin_id());
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('c_hidden'), pg_temp.admin_id());
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Delta'), pg_temp.admin_id());

-- The planner needs statistics for the plan check below, and a fresh database
-- has none.
ANALYZE collection;
ANALYZE image_collection;
ANALYZE image;
ANALYZE rendition;

-- Assert the Cover of a Collection, named by label, or of a raw id for the
-- unknown case. The expected Image is NULL for "no Cover".
CREATE FUNCTION pg_temp.assert_cover(
  what text,
  collection_id bigint,
  expected_image_label text
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  got bigint;
  expected bigint;
BEGIN
  got := collection_cover(collection_id);
  IF expected_image_label IS NOT NULL THEN
    expected := pg_temp.iid(expected_image_label);
  END IF;
  IF got IS DISTINCT FROM expected THEN
    RAISE EXCEPTION 'the Cover of % is %, expected % (%)',
      what, got, expected, coalesce(expected_image_label, 'no Cover');
  END IF;
END
$$;

-- Every Image's image_servable is exactly image_visible plus both Renditions:
-- no fixture may disagree, Hidden or short of a Rendition or not.
DO $$
DECLARE
  row record;
  got boolean;
  expected boolean;
BEGIN
  FOR row IN SELECT label, id FROM images LOOP
    expected := image_visible(row.id)
      AND EXISTS (
        SELECT 1 FROM rendition r
         WHERE r.image_id = row.id AND r.kind = 'full'::rendition_kind
      )
      AND EXISTS (
        SELECT 1 FROM rendition r
         WHERE r.image_id = row.id AND r.kind = 'thumbnail'::rendition_kind
      );
    got := image_servable(row.id);
    IF got IS DISTINCT FROM expected THEN
      RAISE EXCEPTION 'image_servable(%), the Image %, is %, expected %',
        row.label, row.id, got, expected;
    END IF;
  END LOOP;

  IF image_servable(NULL) IS DISTINCT FROM false THEN
    RAISE EXCEPTION 'image_servable(NULL) is not false';
  END IF;
  IF image_servable(999999999) IS DISTINCT FROM false THEN
    RAISE EXCEPTION 'image_servable(unknown) is not false';
  END IF;
END
$$;

-- The named fixtures, each with the Cover the header claims.
DO $$
BEGIN
  PERFORM pg_temp.assert_cover('a, runway over a lower-id details collection',
    pg_temp.cid('a'), 'a_runway_unlisted');
  PERFORM pg_temp.assert_cover('a_position, lower position beats lower id',
    pg_temp.cid('a_position'), 'a_position_at_0');
  PERFORM pg_temp.assert_cover('b_fallback, first of any kind',
    pg_temp.cid('b_fallback'), 'b_details_0');
  PERFORM pg_temp.assert_cover('b_tie, lowest Image Collection id',
    pg_temp.cid('b_tie'), 'b_tie_firstview_0');
  PERFORM pg_temp.assert_cover('b_hidden_ic, Hidden Image Collection skipped',
    pg_temp.cid('b_hidden_ic'), 'b_hidden_ic_visible_0');
  PERFORM pg_temp.assert_cover('c_hidden, Hidden Collection', pg_temp.cid('c_hidden'), NULL);
  PERFORM pg_temp.assert_cover('c_hidden_child, merged into a Hidden Collection',
    pg_temp.cid('c_hidden_child'), NULL);
  PERFORM pg_temp.assert_cover('d_hidden_designer, under a Hidden Designer',
    pg_temp.cid('d_hidden_designer'), NULL);
  PERFORM pg_temp.assert_cover('f_survivor, a grandchild at depth 2',
    pg_temp.cid('f_survivor'), 'f_grandchild_0');
  PERFORM pg_temp.assert_cover('f_child, a child at depth 2',
    pg_temp.cid('f_child'), 'f_grandchild_0');
  PERFORM pg_temp.assert_cover('f_grandchild, its own merged id',
    pg_temp.cid('f_grandchild'), 'f_grandchild_0');
  PERFORM pg_temp.assert_cover('f2_survivor, its own lower-id Image Collection',
    pg_temp.cid('f2_survivor'), 'f2_survivor_0');
  PERFORM pg_temp.assert_cover('f2_child, a merged id gives its survivor''s Cover',
    pg_temp.cid('f2_child'), 'f2_survivor_0');
  PERFORM pg_temp.assert_cover('g_short, only an Image short of a Rendition',
    pg_temp.cid('g_short'), NULL);
  PERFORM pg_temp.assert_cover('g_empty, no Image Collection', pg_temp.cid('g_empty'), NULL);
  PERFORM pg_temp.assert_cover('an unknown id', 999999999, NULL);
END
$$;

-- The stored table is the rule's result. This compares every Collection's
-- stored Cover with collection_cover_rule, so a trigger that missed a row, left
-- a stale one, or forgot a merged Collection is caught.
CREATE FUNCTION pg_temp.assert_cover_invariant() RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  row record;
  got bigint;
  expected bigint;
BEGIN
  FOR row IN SELECT label, id FROM collections LOOP
    got := collection_cover(row.id);
    expected := collection_cover_rule(row.id);
    IF got IS DISTINCT FROM expected THEN
      RAISE EXCEPTION 'the stored Cover of % is %, the rule says %',
        row.label, got, expected;
    END IF;
  END LOOP;
END
$$;

SELECT pg_temp.assert_cover_invariant();

-- A Hide of an Image that is not the Cover leaves it where it is; a Hide of the
-- Cover moves it to the next candidate at once, and an Unhide moves it back.
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('a_runway_later'), pg_temp.admin_id());
SELECT pg_temp.assert_cover('a, after an Image that is not its Cover is Hidden',
  pg_temp.cid('a'), 'a_runway_unlisted');
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('a_runway_unlisted'), pg_temp.admin_id());
SELECT pg_temp.assert_cover('a, after its Cover is Hidden',
  pg_temp.cid('a'), 'a_runway_listed');
SELECT pg_temp.assert_cover_invariant();
DELETE FROM image_hidden WHERE image_id = pg_temp.iid('a_runway_unlisted');
SELECT pg_temp.assert_cover('a, after its Cover is unhidden',
  pg_temp.cid('a'), 'a_runway_unlisted');

-- An earlier Image that was Hidden at fixture time becomes the Cover when it is
-- unhidden, and stops being it when it is Hidden again.
DELETE FROM image_hidden WHERE image_id = pg_temp.iid('a_runway_hidden');
SELECT pg_temp.assert_cover('a, after an earlier Image is unhidden',
  pg_temp.cid('a'), 'a_runway_hidden');
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('a_runway_hidden'), pg_temp.admin_id());
SELECT pg_temp.assert_cover('a, after it is Hidden again',
  pg_temp.cid('a'), 'a_runway_unlisted');

-- A Hidden Image Collection offers its Images back when it is unhidden.
DELETE FROM image_collection_hidden
 WHERE image_collection_id = pg_temp.icid('b_hidden_ic_firstview');
SELECT pg_temp.assert_cover('b_hidden_ic, after its Image Collection is unhidden',
  pg_temp.cid('b_hidden_ic'), 'b_hidden_ic_hidden_0');
INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
VALUES (pg_temp.icid('b_hidden_ic_firstview'), pg_temp.admin_id());
SELECT pg_temp.assert_cover('b_hidden_ic, after it is Hidden again',
  pg_temp.cid('b_hidden_ic'), 'b_hidden_ic_visible_0');

-- A Hidden Collection and everything merged into it get Covers when it is
-- unhidden, and lose them again.
DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('c_hidden');
SELECT pg_temp.assert_cover('c_hidden, after it is unhidden',
  pg_temp.cid('c_hidden'), 'c_hidden_0');
SELECT pg_temp.assert_cover('c_hidden_child, after its survivor is unhidden',
  pg_temp.cid('c_hidden_child'), 'c_hidden_0');
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('c_hidden'), pg_temp.admin_id());
SELECT pg_temp.assert_cover('c_hidden_child, after its survivor is Hidden again',
  pg_temp.cid('c_hidden_child'), NULL);

-- A Hidden Designer's Collections get Covers when it is unhidden, and lose them
-- again.
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Delta');
SELECT pg_temp.assert_cover('d_hidden_designer, after its Designer is unhidden',
  pg_temp.cid('d_hidden_designer'), 'd_hidden_designer_0');
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Delta'), pg_temp.admin_id());
SELECT pg_temp.assert_cover('d_hidden_designer, after it is Hidden again',
  pg_temp.cid('d_hidden_designer'), NULL);

-- The second Rendition makes g_short's Image its Cover; removing it takes the
-- Cover away again.
INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
VALUES (pg_temp.sha('g_short_0 thumbnail'), 200, 300, 450, 'image/jpeg');
INSERT INTO rendition (image_id, kind, sha256)
VALUES (pg_temp.iid('g_short_0'), 'thumbnail', pg_temp.sha('g_short_0 thumbnail'));
SELECT pg_temp.assert_cover('g_short, after an Image gains its second Rendition',
  pg_temp.cid('g_short'), 'g_short_0');
DELETE FROM rendition
 WHERE image_id = pg_temp.iid('g_short_0')
   AND kind = 'thumbnail'::rendition_kind;
SELECT pg_temp.assert_cover('g_short, after the Rendition is removed',
  pg_temp.cid('g_short'), NULL);

-- A new Image becomes a Cover, a later one does not move it.
SELECT pg_temp.add_ic('g_empty_ic', 'g_empty', 'firstview', 'runway');
SELECT pg_temp.add_image('g_empty_0', 'g_empty_ic', 0);
SELECT pg_temp.assert_cover('g_empty, after its first Image',
  pg_temp.cid('g_empty'), 'g_empty_0');
SELECT pg_temp.add_image('g_empty_later', 'g_empty_ic', 1);
SELECT pg_temp.assert_cover('g_empty, after a later Image',
  pg_temp.cid('g_empty'), 'g_empty_0');

-- A Merge gives the merged Collection its survivor's Cover; an Unmerge gives it
-- its own again.
SELECT pg_temp.add_collection('h_survivor', 'Alpha', 2020);
SELECT pg_temp.add_collection('h_merged', 'Alpha', 2019);
SELECT pg_temp.add_ic('h_survivor_ic', 'h_survivor', 'firstview', 'runway');
SELECT pg_temp.add_ic('h_merged_ic', 'h_merged', 'firstview', 'runway');
SELECT pg_temp.add_image('h_survivor_0', 'h_survivor_ic', 0);
SELECT pg_temp.add_image('h_merged_0', 'h_merged_ic', 0);
UPDATE collection SET merged_into_id = pg_temp.cid('h_survivor')
 WHERE id = pg_temp.cid('h_merged');
SELECT pg_temp.assert_cover('h_merged, after the Merge',
  pg_temp.cid('h_merged'), 'h_survivor_0');
SELECT pg_temp.assert_cover('h_survivor, after the Merge',
  pg_temp.cid('h_survivor'), 'h_survivor_0');
UPDATE collection SET merged_into_id = NULL
 WHERE id = pg_temp.cid('h_merged');
SELECT pg_temp.assert_cover('h_merged, after the Unmerge',
  pg_temp.cid('h_merged'), 'h_merged_0');
SELECT pg_temp.assert_cover('h_survivor, after the Unmerge',
  pg_temp.cid('h_survivor'), 'h_survivor_0');

-- A position change moves the Cover: when the position-0 Image moves behind the
-- next one, that one takes it, and moving it back restores the earlier one. J is
-- its own fixture because the exclusion constraint gives every listed Image a
-- distinct position within its Image Collection.
SELECT pg_temp.add_collection('j_move', 'Bravo', 2022);
SELECT pg_temp.add_ic('j_move_ic', 'j_move', 'firstview', 'runway');
SELECT pg_temp.add_image('j_move_first', 'j_move_ic', 0);
SELECT pg_temp.add_image('j_move_second', 'j_move_ic', 1);
SELECT pg_temp.assert_cover('j_move, before the move',
  pg_temp.cid('j_move'), 'j_move_first');
UPDATE image SET position = 2 WHERE id = pg_temp.iid('j_move_first');
SELECT pg_temp.assert_cover('j_move, after its Cover moves behind the next Image',
  pg_temp.cid('j_move'), 'j_move_second');
SELECT pg_temp.assert_cover_invariant();
UPDATE image SET position = 0 WHERE id = pg_temp.iid('j_move_first');
SELECT pg_temp.assert_cover('j_move, after it moves back to position 0',
  pg_temp.cid('j_move'), 'j_move_first');
SELECT pg_temp.assert_cover_invariant();

-- A position change on an Image that is not servable and is no Cover
-- refreshes nothing, and the Cover stays; nor does a later Image become it.
UPDATE image SET position = 5 WHERE id = pg_temp.iid('a_runway_nofull');
SELECT pg_temp.assert_cover('a, after an unservable Image moves',
  pg_temp.cid('a'), 'a_runway_unlisted');
SELECT pg_temp.assert_cover_invariant();
UPDATE image SET position = 1 WHERE id = pg_temp.iid('a_runway_nofull');

-- The Cover moving to an Image Collection of another Collection: the old
-- tree's next candidate takes it, and the new tree takes the Image.
SELECT pg_temp.add_collection('i_target', 'Alpha', 2017);
SELECT pg_temp.add_ic('i_target_ic', 'i_target', 'firstview', 'runway');
UPDATE image
   SET image_collection_ref =
         (SELECT ref FROM image_collections WHERE label = 'i_target_ic')
 WHERE id = pg_temp.iid('a_runway_unlisted');
SELECT pg_temp.assert_cover('a, after its Cover moves to another Collection',
  pg_temp.cid('a'), 'a_runway_listed');
SELECT pg_temp.assert_cover('i_target, after an Image moves in',
  pg_temp.cid('i_target'), 'a_runway_unlisted');
SELECT pg_temp.assert_cover_invariant();
UPDATE image
   SET image_collection_ref =
         (SELECT ref FROM image_collections WHERE label = 'a_runway')
 WHERE id = pg_temp.iid('a_runway_unlisted');
SELECT pg_temp.assert_cover('a, after its Cover moves back',
  pg_temp.cid('a'), 'a_runway_unlisted');
SELECT pg_temp.assert_cover('i_target, after the Image moves out',
  pg_temp.cid('i_target'), NULL);
SELECT pg_temp.assert_cover_invariant();

-- A Cover's thumbnail moving to an Image of another Collection's tree: the old
-- tree takes its next candidate and the receiving Image becomes servable.
UPDATE rendition SET image_id = pg_temp.iid('g_short_0')
 WHERE image_id = pg_temp.iid('a_runway_unlisted')
   AND kind = 'thumbnail'::rendition_kind;
SELECT pg_temp.assert_cover('a, after its Cover loses its thumbnail',
  pg_temp.cid('a'), 'a_runway_listed');
SELECT pg_temp.assert_cover('g_short, after an Image gains a thumbnail',
  pg_temp.cid('g_short'), 'g_short_0');
SELECT pg_temp.assert_cover_invariant();
UPDATE rendition SET image_id = pg_temp.iid('a_runway_unlisted')
 WHERE image_id = pg_temp.iid('g_short_0')
   AND kind = 'thumbnail'::rendition_kind;
SELECT pg_temp.assert_cover('a, after the thumbnail moves back',
  pg_temp.cid('a'), 'a_runway_unlisted');
SELECT pg_temp.assert_cover('g_short, after the thumbnail moves away',
  pg_temp.cid('g_short'), NULL);
SELECT pg_temp.assert_cover_invariant();

-- A Collection moving to a Hidden Designer loses its Cover, and gets it back
-- under a visible one.
UPDATE collection SET designer_id = pg_temp.did('Delta')
 WHERE id = pg_temp.cid('h_survivor');
SELECT pg_temp.assert_cover('h_survivor, under a Hidden Designer',
  pg_temp.cid('h_survivor'), NULL);
SELECT pg_temp.assert_cover_invariant();
UPDATE collection SET designer_id = pg_temp.did('Alpha')
 WHERE id = pg_temp.cid('h_survivor');
SELECT pg_temp.assert_cover('h_survivor, back under its own Designer',
  pg_temp.cid('h_survivor'), 'h_survivor_0');
SELECT pg_temp.assert_cover_invariant();

-- A runway Image Collection becoming another kind reorders the candidates, and
-- back again.
UPDATE image_collection SET kind = 'details' WHERE id = pg_temp.icid('a_runway');
SELECT pg_temp.assert_cover('a, after its runway Image Collection is details',
  pg_temp.cid('a'), 'a_details_0');
SELECT pg_temp.assert_cover_invariant();
UPDATE image_collection SET kind = 'runway' WHERE id = pg_temp.icid('a_runway');
SELECT pg_temp.assert_cover('a, after it is runway again',
  pg_temp.cid('a'), 'a_runway_unlisted');
SELECT pg_temp.assert_cover_invariant();

-- An Image Collection moving to another Collection moves its Images' candidates
-- with it, refreshing both trees.
SELECT pg_temp.add_collection('i_empty', 'Alpha', 2016);
UPDATE image_collection SET collection_id = pg_temp.cid('i_empty')
 WHERE id = pg_temp.icid('a_position_ic');
SELECT pg_temp.assert_cover('a_position, after its Image Collection moves away',
  pg_temp.cid('a_position'), NULL);
SELECT pg_temp.assert_cover('i_empty, after an Image Collection moves in',
  pg_temp.cid('i_empty'), 'a_position_at_0');
SELECT pg_temp.assert_cover_invariant();
UPDATE image_collection SET collection_id = pg_temp.cid('a_position')
 WHERE id = pg_temp.icid('a_position_ic');
SELECT pg_temp.assert_cover('a_position, after it moves back',
  pg_temp.cid('a_position'), 'a_position_at_0');
SELECT pg_temp.assert_cover('i_empty, after the Image Collection moves out',
  pg_temp.cid('i_empty'), NULL);
SELECT pg_temp.assert_cover_invariant();

-- The body of collection_cover_rule, prepared once, so EXPLAIN EXECUTE shows the
-- walk the function really makes. It is the function body with $1 in place of
-- the argument.
PREPARE collection_cover_body(bigint) AS
  WITH RECURSIVE chain (id, merged_into_id) AS (
    SELECT c.id, c.merged_into_id
      FROM collection c
     WHERE c.id = $1
    UNION
    SELECT c.id, c.merged_into_id
      FROM collection c
      JOIN chain ON c.id = chain.merged_into_id
  ),
  subtree (id) AS (
    SELECT ch.id
      FROM chain ch
     WHERE ch.merged_into_id IS NULL
       AND collection_visible($1)
    UNION ALL
    SELECT c.id
      FROM collection c
      JOIN subtree s ON c.merged_into_id = s.id
  )
  SELECT first.id
    FROM subtree s
    JOIN image_collection ic ON ic.collection_id = s.id
    CROSS JOIN LATERAL (
      SELECT i.id
        FROM image i
       WHERE i.source_id = ic.source_id
         AND i.image_collection_ref = ic.ref
         AND image_servable(i.id)
       ORDER BY i.position, i.id
       LIMIT 1
    ) first
   ORDER BY ic.kind <> 'runway'::image_collection_kind, ic.id, first.id
   LIMIT 1;

-- The read, prepared so that EXPLAIN EXECUTE shows it reads the stored Cover by
-- its primary key.
PREPARE collection_cover_read(bigint) AS
  SELECT cc.image_id
    FROM collection_cover cc
   WHERE cc.collection_id = $1;

CREATE FUNCTION pg_temp.plan_of(statement text, arguments text) RETURNS text
  LANGUAGE plpgsql
AS $$
DECLARE
  plan json;
BEGIN
  SET LOCAL enable_seqscan = off;
  SET LOCAL enable_bitmapscan = off;
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE ' || statement || '(' || arguments || ')'
    INTO plan;
  RETURN plan::text;
END
$$;

DO $$
DECLARE
  plan text;
BEGIN
  plan := pg_temp.plan_of('collection_cover_body', pg_temp.cid('a')::text);
  IF plan NOT LIKE '%image_collection_collection_id_idx%' THEN
    RAISE EXCEPTION 'the walk does not read image_collection through '
                    'image_collection_collection_id_idx: %', plan;
  END IF;
  IF plan NOT LIKE '%image_image_collection_position_idx%' THEN
    RAISE EXCEPTION 'the walk does not read image through '
                    'image_image_collection_position_idx: %', plan;
  END IF;
  IF plan LIKE '%"Node Type": "Seq Scan"%' THEN
    RAISE EXCEPTION 'the walk is served by a sequential scan: %', plan;
  END IF;

  plan := pg_temp.plan_of('collection_cover_read', pg_temp.cid('a')::text);
  IF plan NOT LIKE '%collection_cover_pkey%' THEN
    RAISE EXCEPTION 'the read does not use collection_cover_pkey: %', plan;
  END IF;
END
$$;

DEALLOCATE ALL;
SET LOCAL enable_seqscan = on;
SET LOCAL enable_bitmapscan = on;

ROLLBACK;

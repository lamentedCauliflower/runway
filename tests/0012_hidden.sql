-- Tests for migration 0012: Hidden records and visibility.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.
--
-- The catalogue here is one Source, firstVIEW, with Designers, Collections,
-- Image Collections and Images: a Designer with two Collections, a second
-- Designer as a sibling, a Designer and a Collection that were merged, and a
-- chain of two Merges on each. Every label a later assertion names is in a temp
-- table, so no assertion guesses a generated id.

BEGIN;

-- A deterministic argon2id PHC string and sha256 digest from a seed, as in
-- tests/0008_admin.sql.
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

-- Two Admins, so that two Hides can differ in who hid the record.
INSERT INTO admin (login, password_hash)
VALUES ('ada', pg_temp.phc('ada')), ('grace', pg_temp.phc('grace'));

CREATE TEMP TABLE admins (login text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO admins SELECT login, id FROM admin;
CREATE FUNCTION pg_temp.aid(login text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM admins WHERE login = $1 $$;

INSERT INTO source (name) VALUES ('firstview');

-- The catalogue's records, each added under the label later assertions use.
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

SELECT pg_temp.add_designer('Chanel');
SELECT pg_temp.add_designer('Dior');
SELECT pg_temp.add_designer('Fendi');
SELECT pg_temp.add_designer('Saint Laurent');
SELECT pg_temp.add_designer('Yves Saint Laurent');
SELECT pg_temp.add_designer('Prada');
SELECT pg_temp.add_designer('Miu Miu');
SELECT pg_temp.add_designer('Margiela');
SELECT pg_temp.add_designer('Martin');
SELECT pg_temp.add_designer('Maison');

CREATE TEMP TABLE collections (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.cid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_collection(
  label text,
  designer text,
  season_year int,
  season_term text,
  category text,
  gender text,
  merged_into text DEFAULT NULL
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO collection (designer_id, season_year, season_term, category, gender,
                          merged_into_id)
  VALUES (pg_temp.did($2), $3::season_year, $4::season_term, $5::category,
          $6::gender,
          CASE WHEN $7 IS NULL THEN NULL ELSE pg_temp.cid($7) END)
  RETURNING id INTO new_id;
  INSERT INTO collection_source_link (collection_id, source_id)
  SELECT new_id, s.id FROM source s WHERE s.name = 'firstview';
  INSERT INTO collections (label, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

-- Chanel has two Collections, so one can be hidden while its sibling stays
-- visible. Dior is the sibling Designer.
SELECT pg_temp.add_collection('chanel_2024', 'Chanel', 2024, 'spring_summer',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('chanel_2023', 'Chanel', 2023, 'fall_winter',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('dior_2024', 'Dior', 2024, 'cruise', 'swim', 'women');

-- A Collection of the Designer that was merged, and three Collections that form
-- a chain of two Merges.
SELECT pg_temp.add_collection('sl_2025', 'Saint Laurent', 2025, 'cruise',
  'haute_couture', 'women');
SELECT pg_temp.add_collection('ysl_2024', 'Yves Saint Laurent', 2024, 'prefall',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('prada_2025', 'Prada', 2025, 'spring_summer',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('prada_2024_merged', 'Prada', 2025, 'spring_summer',
  'ready_to_wear', 'women', 'prada_2025');
SELECT pg_temp.add_collection('margiela_2025', 'Margiela', 2025, 'spring_summer',
  'ready_to_wear', 'women');
SELECT pg_temp.add_collection('margiela_2024', 'Margiela', 2025, 'spring_summer',
  'ready_to_wear', 'women', 'margiela_2025');
SELECT pg_temp.add_collection('margiela_2023', 'Margiela', 2025, 'spring_summer',
  'ready_to_wear', 'women', 'margiela_2024');

-- The Merges the visibility assertions read through: a Designer merged into a
-- survivor, and a chain of two, Martin into Margiela and Maison into Martin.
UPDATE designer SET merged_into_id = pg_temp.did('Saint Laurent')
 WHERE id = pg_temp.did('Yves Saint Laurent');
UPDATE designer SET merged_into_id = pg_temp.did('Prada')
 WHERE id = pg_temp.did('Miu Miu');

UPDATE designer SET merged_into_id = pg_temp.did('Margiela')
 WHERE id = pg_temp.did('Martin');
UPDATE designer SET merged_into_id = pg_temp.did('Martin')
 WHERE id = pg_temp.did('Maison');

CREATE TEMP TABLE image_collections (
  label text PRIMARY KEY,
  id bigint NOT NULL,
  ref text NOT NULL
);
CREATE FUNCTION pg_temp.icid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collections WHERE label = $1 $$;
CREATE FUNCTION pg_temp.icref(label text) RETURNS text
  LANGUAGE sql STABLE
AS $$ SELECT ref FROM image_collections WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_image_collection(
  label text,
  collection_label text,
  ref text,
  kind text
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, $3,
         'https://firstview.example/collection_images.php?id=' || $3,
         pg_temp.cid($2), $4::image_collection_kind
    FROM source s
   WHERE s.name = 'firstview'
  RETURNING id INTO new_id;
  INSERT INTO image_collections (label, id, ref) VALUES ($1, new_id, $3);
  RETURN new_id;
END
$$;

SELECT pg_temp.add_image_collection('ic_chanel_runway', 'chanel_2024', '58096', 'runway');
SELECT pg_temp.add_image_collection('ic_chanel_details', 'chanel_2024', '58097', 'details');
SELECT pg_temp.add_image_collection('ic_chanel_2023', 'chanel_2023', '58098', 'runway');
SELECT pg_temp.add_image_collection('ic_dior', 'dior_2024', '58100', 'runway');
SELECT pg_temp.add_image_collection('ic_sl', 'sl_2025', '58101', 'runway');
SELECT pg_temp.add_image_collection('ic_ysl', 'ysl_2024', '58102', 'runway');
SELECT pg_temp.add_image_collection('ic_prada', 'prada_2025', '58103', 'runway');
SELECT pg_temp.add_image_collection('ic_prada_merged', 'prada_2024_merged', '58104', 'runway');
SELECT pg_temp.add_image_collection('ic_margiela', 'margiela_2025', '58105', 'runway');
SELECT pg_temp.add_image_collection('ic_margiela_2023', 'margiela_2023', '58106', 'runway');

CREATE TEMP TABLE images (ref text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.iid(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM images WHERE ref = $1 $$;

CREATE FUNCTION pg_temp.add_image(
  image_ref text,
  image_collection_label text,
  image_position int
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed,
                     last_seen_at)
  SELECT s.id, $1,
         'https://firstview.example/image/' || $1 || '.jpg',
         pg_temp.icref($2), $3, true, '2026-01-02 03:04:05+00'
    FROM source s
   WHERE s.name = 'firstview'
  RETURNING id INTO new_id;
  INSERT INTO images (ref, id) VALUES ($1, new_id);
  RETURN new_id;
END
$$;

SELECT pg_temp.add_image('9234467', 'ic_chanel_runway', 0);
SELECT pg_temp.add_image('9234468', 'ic_chanel_runway', 1);
SELECT pg_temp.add_image('9234469', 'ic_chanel_details', 0);
SELECT pg_temp.add_image('9234500', 'ic_chanel_2023', 0);
SELECT pg_temp.add_image('9234600', 'ic_dior', 0);
SELECT pg_temp.add_image('9234700', 'ic_sl', 0);
SELECT pg_temp.add_image('9234701', 'ic_ysl', 0);
SELECT pg_temp.add_image('9234800', 'ic_prada', 0);
SELECT pg_temp.add_image('9234801', 'ic_prada_merged', 0);
SELECT pg_temp.add_image('9234900', 'ic_margiela', 0);
SELECT pg_temp.add_image('9234901', 'ic_margiela_2023', 0);

-- Before anything is Hidden, every record is visible, and so nothing is
-- withheld from the Catalogue API.
DO $$
BEGIN
  PERFORM pg_temp.visible('designer Chanel', designer_visible(pg_temp.did('Chanel')), true);
  PERFORM pg_temp.visible('designer Dior', designer_visible(pg_temp.did('Dior')), true);
  PERFORM pg_temp.visible('collection chanel_2024',
    collection_visible(pg_temp.cid('chanel_2024')), true);
  PERFORM pg_temp.visible('image collection ic_chanel_runway',
    image_collection_visible(pg_temp.icid('ic_chanel_runway')), true);
  PERFORM pg_temp.visible('image 9234467',
    image_visible(pg_temp.iid('9234467')), true);
END
$$;

-- Hiding records who hid the record, when, and optionally why. A second hide of
-- the same record is refused by the Hidden table's primary key.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Fendi'), pg_temp.aid('ada'));

SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden (designer_id, hidden_by) VALUES (%s, %s)',
         pg_temp.did('Fendi'), pg_temp.aid('grace')),
  '23505', 'designer_hidden_pkey');

-- A blank reason is refused, whether it is empty or only whitespace.
SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden_reason (designer_id, reason) VALUES (%s, %L)',
         pg_temp.did('Fendi'), ''),
  '23514', 'hide_reason_not_blank');

SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden_reason (designer_id, reason) VALUES (%s, %L)',
         pg_temp.did('Fendi'), '   '),
  '23514', 'hide_reason_not_blank');

-- A reason of 2001 characters is refused; 2000 is the most that is recorded.
SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden_reason (designer_id, reason) VALUES (%s, %L)',
         pg_temp.did('Fendi'), repeat('x', 2001)),
  '23514', 'hide_reason_length');

-- A reason belongs to a Hide: beside no Hidden row it is refused.
SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden_reason (designer_id, reason) VALUES (%s, %L)',
         pg_temp.did('Dior'), 'no Hide to attach to'),
  '23503', 'designer_hidden_reason_designer_id_fkey');

-- A hide that names no record is refused: a Hidden row names an existing one.
SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden (designer_id, hidden_by) VALUES (%s, %s)',
         999999, pg_temp.aid('ada')),
  '23503', 'designer_hidden_designer_id_fkey');

INSERT INTO designer_hidden_reason (designer_id, reason)
VALUES (pg_temp.did('Fendi'), repeat('x', 2000));

DO $$
DECLARE
  hidden_at timestamptz;
  who bigint;
  reason text;
BEGIN
  SELECT h.hidden_at, h.hidden_by, r.reason
    INTO hidden_at, who, reason
    FROM designer_hidden h
    JOIN designer_hidden_reason r ON r.designer_id = h.designer_id
   WHERE h.designer_id = pg_temp.did('Fendi');
  IF who IS DISTINCT FROM pg_temp.aid('ada') THEN
    RAISE EXCEPTION 'the Hidden row records Admin %, expected %', who, pg_temp.aid('ada');
  END IF;
  IF hidden_at IS NULL THEN
    RAISE EXCEPTION 'the Hidden row records no time';
  END IF;
  IF reason IS DISTINCT FROM repeat('x', 2000) THEN
    RAISE EXCEPTION 'the reason is % characters, expected 2000',
      coalesce(char_length(reason)::text, 'no');
  END IF;

  PERFORM pg_temp.visible('designer Fendi while hidden',
    designer_visible(pg_temp.did('Fendi')), false);
END
$$;

-- Unhiding deletes the Hidden row, and the reason goes with it: nothing is
-- kept of the hide.
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Fendi');

DO $$
DECLARE
  hidden bigint;
  reasons bigint;
BEGIN
  SELECT count(*) INTO hidden
    FROM designer_hidden WHERE designer_id = pg_temp.did('Fendi');
  SELECT count(*) INTO reasons
    FROM designer_hidden_reason WHERE designer_id = pg_temp.did('Fendi');
  IF hidden <> 0 OR reasons <> 0 THEN
    RAISE EXCEPTION 'unhiding left % Hidden rows and % reasons, expected none',
      hidden, reasons;
  END IF;

  PERFORM pg_temp.visible('designer Fendi after unhiding',
    designer_visible(pg_temp.did('Fendi')), true);
END
$$;

-- A hide without a reason has no reason row, and that is a real hide.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Fendi'), pg_temp.aid('grace'));

DO $$
DECLARE
  reasons bigint;
BEGIN
  SELECT count(*) INTO reasons
    FROM designer_hidden_reason WHERE designer_id = pg_temp.did('Fendi');
  IF reasons <> 0 THEN
    RAISE EXCEPTION 'a hide without a reason holds % reasons, expected none', reasons;
  END IF;

  PERFORM pg_temp.visible('designer Fendi while hidden without a reason',
    designer_visible(pg_temp.did('Fendi')), false);
END
$$;

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Fendi');

-- A Hidden Designer withholds its Collections and everything under them, and
-- whatever is under another Designer stays visible.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Chanel'), pg_temp.aid('ada'));
INSERT INTO designer_hidden_reason (designer_id, reason)
VALUES (pg_temp.did('Chanel'), 'Label retired');

DO $$
BEGIN
  PERFORM pg_temp.visible('designer Chanel', designer_visible(pg_temp.did('Chanel')), false);
  PERFORM pg_temp.visible('collection chanel_2024',
    collection_visible(pg_temp.cid('chanel_2024')), false);
  PERFORM pg_temp.visible('collection chanel_2023',
    collection_visible(pg_temp.cid('chanel_2023')), false);
  PERFORM pg_temp.visible('image collection ic_chanel_runway',
    image_collection_visible(pg_temp.icid('ic_chanel_runway')), false);
  PERFORM pg_temp.visible('image collection ic_chanel_details',
    image_collection_visible(pg_temp.icid('ic_chanel_details')), false);
  PERFORM pg_temp.visible('image collection ic_chanel_2023',
    image_collection_visible(pg_temp.icid('ic_chanel_2023')), false);
  PERFORM pg_temp.visible('image 9234467', image_visible(pg_temp.iid('9234467')), false);
  PERFORM pg_temp.visible('image 9234468', image_visible(pg_temp.iid('9234468')), false);
  PERFORM pg_temp.visible('image 9234469', image_visible(pg_temp.iid('9234469')), false);
  PERFORM pg_temp.visible('image 9234500', image_visible(pg_temp.iid('9234500')), false);

  PERFORM pg_temp.visible('designer Dior', designer_visible(pg_temp.did('Dior')), true);
  PERFORM pg_temp.visible('collection dior_2024',
    collection_visible(pg_temp.cid('dior_2024')), true);
  PERFORM pg_temp.visible('image collection ic_dior',
    image_collection_visible(pg_temp.icid('ic_dior')), true);
  PERFORM pg_temp.visible('image 9234600', image_visible(pg_temp.iid('9234600')), true);
END
$$;

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Chanel');

-- A Hidden Collection withholds its Image Collections and Images, and not its
-- Designer; its sibling Collection stays visible.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('chanel_2024'), pg_temp.aid('ada'));

DO $$
BEGIN
  PERFORM pg_temp.visible('collection chanel_2024',
    collection_visible(pg_temp.cid('chanel_2024')), false);
  PERFORM pg_temp.visible('image collection ic_chanel_runway',
    image_collection_visible(pg_temp.icid('ic_chanel_runway')), false);
  PERFORM pg_temp.visible('image collection ic_chanel_details',
    image_collection_visible(pg_temp.icid('ic_chanel_details')), false);
  PERFORM pg_temp.visible('image 9234467', image_visible(pg_temp.iid('9234467')), false);
  PERFORM pg_temp.visible('image 9234469', image_visible(pg_temp.iid('9234469')), false);

  PERFORM pg_temp.visible('designer Chanel', designer_visible(pg_temp.did('Chanel')), true);
  PERFORM pg_temp.visible('collection chanel_2023',
    collection_visible(pg_temp.cid('chanel_2023')), true);
  PERFORM pg_temp.visible('image collection ic_chanel_2023',
    image_collection_visible(pg_temp.icid('ic_chanel_2023')), true);
  PERFORM pg_temp.visible('image 9234500', image_visible(pg_temp.iid('9234500')), true);
END
$$;

DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('chanel_2024');

-- A Hidden Image Collection withholds its Images and nothing above it.
INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
VALUES (pg_temp.icid('ic_chanel_details'), pg_temp.aid('ada'));

DO $$
BEGIN
  PERFORM pg_temp.visible('image collection ic_chanel_details',
    image_collection_visible(pg_temp.icid('ic_chanel_details')), false);
  PERFORM pg_temp.visible('image 9234469', image_visible(pg_temp.iid('9234469')), false);

  PERFORM pg_temp.visible('image collection ic_chanel_runway',
    image_collection_visible(pg_temp.icid('ic_chanel_runway')), true);
  PERFORM pg_temp.visible('image 9234467', image_visible(pg_temp.iid('9234467')), true);
  PERFORM pg_temp.visible('collection chanel_2024',
    collection_visible(pg_temp.cid('chanel_2024')), true);
  PERFORM pg_temp.visible('designer Chanel', designer_visible(pg_temp.did('Chanel')), true);
END
$$;

DELETE FROM image_collection_hidden
 WHERE image_collection_id = pg_temp.icid('ic_chanel_details');

-- A Hidden Image withholds itself alone.
INSERT INTO image_hidden (image_id, hidden_by)
VALUES (pg_temp.iid('9234467'), pg_temp.aid('ada'));

DO $$
BEGIN
  PERFORM pg_temp.visible('image 9234467', image_visible(pg_temp.iid('9234467')), false);
  PERFORM pg_temp.visible('image 9234468', image_visible(pg_temp.iid('9234468')), true);
  PERFORM pg_temp.visible('image collection ic_chanel_runway',
    image_collection_visible(pg_temp.icid('ic_chanel_runway')), true);
  PERFORM pg_temp.visible('collection chanel_2024',
    collection_visible(pg_temp.cid('chanel_2024')), true);
END
$$;

DELETE FROM image_hidden WHERE image_id = pg_temp.iid('9234467');

-- A Merged Designer is not Hidden directly: the record it was merged into is
-- the one to hide. Miu Miu was merged into Prada, and Yves Saint Laurent into
-- Saint Laurent.
SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden (designer_id, hidden_by) VALUES (%s, %s)',
         pg_temp.did('Miu Miu'), pg_temp.aid('ada')),
  '23514', 'hidden_not_merged');

SELECT pg_temp.refused(
  format('INSERT INTO designer_hidden (designer_id, hidden_by) VALUES (%s, %s)',
         pg_temp.did('Yves Saint Laurent'), pg_temp.aid('ada')),
  '23514', 'hidden_not_merged');

-- A Merged Collection is not Hidden directly either.
SELECT pg_temp.refused(
  format('INSERT INTO collection_hidden (collection_id, hidden_by) VALUES (%s, %s)',
         pg_temp.cid('prada_2024_merged'), pg_temp.aid('ada')),
  '23514', 'hidden_not_merged');

-- Hiding the Designer a record was merged into hides the merged record, its
-- Collections and their Images.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Saint Laurent'), pg_temp.aid('ada'));

DO $$
BEGIN
  PERFORM pg_temp.visible('designer Saint Laurent',
    designer_visible(pg_temp.did('Saint Laurent')), false);
  PERFORM pg_temp.visible('designer Yves Saint Laurent, merged into it',
    designer_visible(pg_temp.did('Yves Saint Laurent')), false);
  PERFORM pg_temp.visible('collection sl_2025',
    collection_visible(pg_temp.cid('sl_2025')), false);
  PERFORM pg_temp.visible('collection ysl_2024, of the merged Designer',
    collection_visible(pg_temp.cid('ysl_2024')), false);
  PERFORM pg_temp.visible('image collection ic_ysl',
    image_collection_visible(pg_temp.icid('ic_ysl')), false);
  PERFORM pg_temp.visible('image 9234701', image_visible(pg_temp.iid('9234701')), false);
  PERFORM pg_temp.visible('image 9234700', image_visible(pg_temp.iid('9234700')), false);
END
$$;

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Saint Laurent');

-- Hiding the Collection a record was merged into hides the merged Collection's
-- Image Collections and Images.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('prada_2025'), pg_temp.aid('ada'));

DO $$
BEGIN
  PERFORM pg_temp.visible('collection prada_2025',
    collection_visible(pg_temp.cid('prada_2025')), false);
  PERFORM pg_temp.visible('collection prada_2024_merged, merged into it',
    collection_visible(pg_temp.cid('prada_2024_merged')), false);
  PERFORM pg_temp.visible('image collection ic_prada_merged',
    image_collection_visible(pg_temp.icid('ic_prada_merged')), false);
  PERFORM pg_temp.visible('image 9234801', image_visible(pg_temp.iid('9234801')), false);
  PERFORM pg_temp.visible('image 9234800', image_visible(pg_temp.iid('9234800')), false);

  PERFORM pg_temp.visible('designer Prada', designer_visible(pg_temp.did('Prada')), true);
END
$$;

DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('prada_2025');

-- A chain of two Merges is read to its survivor: Maison was merged into Martin,
-- and Martin into Margiela. Hiding Margiela hides both, their Collections and
-- the Images under them, and the Collections' own chain is read the same way:
-- margiela_2023 was merged into margiela_2024, and that into margiela_2025.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Margiela'), pg_temp.aid('grace'));

DO $$
BEGIN
  PERFORM pg_temp.visible('designer Margiela', designer_visible(pg_temp.did('Margiela')), false);
  PERFORM pg_temp.visible('designer Martin, merged into Margiela',
    designer_visible(pg_temp.did('Martin')), false);
  PERFORM pg_temp.visible('designer Maison, merged into Martin',
    designer_visible(pg_temp.did('Maison')), false);
  PERFORM pg_temp.visible('collection margiela_2025',
    collection_visible(pg_temp.cid('margiela_2025')), false);
  PERFORM pg_temp.visible('collection margiela_2023, two Merges away',
    collection_visible(pg_temp.cid('margiela_2023')), false);
  PERFORM pg_temp.visible('image collection ic_margiela_2023',
    image_collection_visible(pg_temp.icid('ic_margiela_2023')), false);
  PERFORM pg_temp.visible('image 9234901', image_visible(pg_temp.iid('9234901')), false);
END
$$;

DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Margiela');

-- A chain of two Merges on the Collections alone, with every Designer visible.
INSERT INTO collection_hidden (collection_id, hidden_by)
VALUES (pg_temp.cid('margiela_2025'), pg_temp.aid('grace'));

DO $$
BEGIN
  PERFORM pg_temp.visible('collection margiela_2023, two Merges away',
    collection_visible(pg_temp.cid('margiela_2023')), false);
  PERFORM pg_temp.visible('image collection ic_margiela_2023',
    image_collection_visible(pg_temp.icid('ic_margiela_2023')), false);
  PERFORM pg_temp.visible('image 9234901', image_visible(pg_temp.iid('9234901')), false);
  PERFORM pg_temp.visible('designer Maison', designer_visible(pg_temp.did('Maison')), true);
END
$$;

DELETE FROM collection_hidden WHERE collection_id = pg_temp.cid('margiela_2025');

-- A Hidden record is not merged, and nothing under a Hidden record is: Dior is
-- Hidden, so neither Dior nor Chanel can be merged, nor a Collection of Dior's
-- nor one into it.
INSERT INTO designer_hidden (designer_id, hidden_by)
VALUES (pg_temp.did('Dior'), pg_temp.aid('ada'));

SELECT pg_temp.refused(
  format('UPDATE designer SET merged_into_id = %s WHERE id = %s',
         pg_temp.did('Chanel'), pg_temp.did('Dior')),
  '23514', 'merge_not_hidden');

SELECT pg_temp.refused(
  format('UPDATE designer SET merged_into_id = %s WHERE id = %s',
         pg_temp.did('Dior'), pg_temp.did('Chanel')),
  '23514', 'merge_not_hidden');

-- A Merge that both this rule and 0002's cycle rule refuse reports this one:
-- the trigger names sort before the cycle triggers, which fire in name order.
SELECT pg_temp.refused(
  format('UPDATE designer SET merged_into_id = %s WHERE id = %s',
         pg_temp.did('Dior'), pg_temp.did('Dior')),
  '23514', 'merge_not_hidden');

-- The same two refusals on INSERT: a row born merged into a Hidden Designer,
-- and one born Hidden-by-chain into a visible one, which the record's own
-- Designer check refuses.
SELECT pg_temp.refused(
  format('INSERT INTO designer (name, merged_into_id) VALUES (%L, %s)',
         'Ghost', pg_temp.did('Dior')),
  '23514', 'merge_not_hidden');

SELECT pg_temp.refused(
  format('INSERT INTO collection (designer_id, season_year, season_term, category, gender, merged_into_id) VALUES (%s, 2025, %L, %L, %L, %s)',
         pg_temp.did('Dior'), 'cruise', 'swim', 'men', pg_temp.cid('chanel_2024')),
  '23514', 'merge_not_hidden');

SELECT pg_temp.refused(
  format('UPDATE collection SET merged_into_id = %s WHERE id = %s',
         pg_temp.cid('chanel_2024'), pg_temp.cid('dior_2024')),
  '23514', 'merge_not_hidden');

SELECT pg_temp.refused(
  format('UPDATE collection SET merged_into_id = %s WHERE id = %s',
         pg_temp.cid('dior_2024'), pg_temp.cid('chanel_2024')),
  '23514', 'merge_not_hidden');

-- Unhiding Dior lets the Merge through: the rule is about Hidden, not about
-- Merging.
DELETE FROM designer_hidden WHERE designer_id = pg_temp.did('Dior');

UPDATE collection SET merged_into_id = pg_temp.cid('chanel_2024')
 WHERE id = pg_temp.cid('dior_2024');

DO $$
BEGIN
  PERFORM pg_temp.visible('collection dior_2024, now merged into chanel_2024',
    collection_visible(pg_temp.cid('dior_2024')), true);
END
$$;

-- An id that names no record is not visible: the API treats unknown and Hidden
-- alike.
DO $$
BEGIN
  PERFORM pg_temp.visible('an unknown Designer', designer_visible(999999), false);
  PERFORM pg_temp.visible('an unknown Collection', collection_visible(999999), false);
  PERFORM pg_temp.visible('an unknown Image Collection',
    image_collection_visible(999999), false);
  PERFORM pg_temp.visible('an unknown Image', image_visible(999999), false);
END
$$;

ROLLBACK;

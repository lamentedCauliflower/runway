-- Tests for migration 0004: Image Collections and their recheck state.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- Two Sources, three Designers, and three Collections. chanel_2024 is linked
-- to both Sources, so Image Collections from either may belong to it;
-- dior_2024 and prada_2024 are linked to firstVIEW alone.
INSERT INTO source (name) VALUES ('firstview'), ('vogue');
INSERT INTO designer (name) VALUES ('Chanel'), ('Dior'), ('Prada');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s
 WHERE s.name = 'firstview';

-- The ids of the Collections and Image Collections the file names, so that no
-- later assertion has to guess a generated id.
CREATE TEMP TABLE ids (name text PRIMARY KEY, id bigint);
CREATE FUNCTION pg_temp.cid(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM ids WHERE name = $1 $$;

-- A Collection with its Source Link, which every Collection needs at commit.
CREATE FUNCTION pg_temp.add_collection(
  designer text,
  year int,
  term text,
  cat text,
  gen text,
  source_name text DEFAULT 'firstview'
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT d.id, $2, $3::season_term, $4::category, $5::gender
    FROM designer d
   WHERE d.name = $1
  RETURNING id INTO new_id;
  IF new_id IS NULL THEN
    RAISE EXCEPTION 'no designer named %', quote_literal($1);
  END IF;

  INSERT INTO collection_source_link (collection_id, source_id)
  SELECT new_id, s.id FROM source s WHERE s.name = $6;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'no source named %', quote_literal($6);
  END IF;

  RETURN new_id;
END
$$;

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- that refused it. An empty constraint name is how the enum's own type check
-- reports itself.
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

INSERT INTO ids VALUES ('chanel_2024',
  pg_temp.add_collection('Chanel', 2024, 'spring_summer', 'ready_to_wear', 'women'));
INSERT INTO collection_source_link (collection_id, source_id)
SELECT pg_temp.cid('chanel_2024'), id FROM source WHERE name = 'vogue';

INSERT INTO ids VALUES ('dior_2024',
  pg_temp.add_collection('Dior', 2024, 'cruise', 'swim', 'women'));
INSERT INTO ids VALUES ('prada_2024',
  pg_temp.add_collection('Prada', 2024, 'prefall', 'bridal', 'men'));

CREATE TEMP TABLE image_collection_ids (name text PRIMARY KEY, id bigint);
CREATE FUNCTION pg_temp.icid(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collection_ids WHERE name = $1 $$;

-- An Image Collection of a Collection under one of its Source Links.
CREATE FUNCTION pg_temp.add_image_collection(
  collection_name text,
  source_name text,
  ref text,
  url text,
  kind text
) RETURNS bigint
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, $3, $4, pg_temp.cid($1), $5::image_collection_kind
    FROM source s
   WHERE s.name = $2
  RETURNING id INTO new_id;
  IF new_id IS NULL THEN
    RAISE EXCEPTION 'could not add image collection % for source %',
      quote_literal($4), quote_literal($2);
  END IF;
  RETURN new_id;
END
$$;

-- Every label of image_collection_kind is accepted.
INSERT INTO image_collection_ids VALUES ('chanel_runway',
  pg_temp.add_image_collection('chanel_2024', 'firstview', '58096',
    'https://firstview.example/collection_images.php?id=58096', 'runway'));
INSERT INTO image_collection_ids VALUES ('chanel_details',
  pg_temp.add_image_collection('chanel_2024', 'firstview', '58097',
    'https://firstview.example/collection_images.php?id=58097', 'details'));
INSERT INTO image_collection_ids VALUES ('chanel_atmosphere',
  pg_temp.add_image_collection('chanel_2024', 'firstview', '58098',
    'https://firstview.example/collection_images.php?id=58098', 'atmosphere'));
INSERT INTO image_collection_ids VALUES ('chanel_backstage',
  pg_temp.add_image_collection('chanel_2024', 'firstview', '58099',
    'https://firstview.example/collection_images.php?id=58099', 'backstage'));
INSERT INTO image_collection_ids VALUES ('chanel_lookbook',
  pg_temp.add_image_collection('chanel_2024', 'firstview', '58100',
    'https://firstview.example/collection_images.php?id=58100', 'lookbook'));

-- A kind outside the enum is refused.
SELECT pg_temp.refused($sql$
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, '58101', 'https://firstview.example/collection_images.php?id=58101',
         pg_temp.cid('chanel_2024'), 'catwalk'
    FROM source s WHERE s.name = 'firstview'
$sql$, '22P02', '');

-- A second Image Collection with the same Source id under one Source is
-- refused; so is one with the same URL. The refusal names the constraint.
SELECT pg_temp.refused($sql$
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, '58096',
         'https://firstview.example/collection_images.php?id=58096&kind=details',
         pg_temp.cid('chanel_2024'), 'details'
    FROM source s WHERE s.name = 'firstview'
$sql$, '23505', 'image_collection_source_ref_key');

SELECT pg_temp.refused($sql$
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, '58102',
         'https://firstview.example/collection_images.php?id=58096',
         pg_temp.cid('chanel_2024'), 'details'
    FROM source s WHERE s.name = 'firstview'
$sql$, '23505', 'image_collection_source_url_key');

-- The same Source id and URL are accepted under another Source: both keys are
-- per Source.
INSERT INTO image_collection_ids VALUES ('vogue_runway',
  pg_temp.add_image_collection('chanel_2024', 'vogue', '58096',
    'https://firstview.example/collection_images.php?id=58096', 'runway'));

-- Re-crawling the firstVIEW row, with the same Source id and the same URL,
-- leaves exactly one row under ON CONFLICT (source_id, ref) DO NOTHING.
INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
SELECT s.id, '58096',
       'https://firstview.example/collection_images.php?id=58096',
       pg_temp.cid('chanel_2024'), 'runway'
  FROM source s WHERE s.name = 'firstview'
ON CONFLICT (source_id, ref) DO NOTHING;

DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found
    FROM image_collection ic
    JOIN source s ON s.id = ic.source_id
   WHERE s.name = 'firstview' AND ic.ref = '58096';
  IF found <> 1 THEN
    RAISE EXCEPTION 'the re-insert left % firstview rows for Source id 58096, expected 1', found;
  END IF;
END
$$;

-- DO UPDATE keeps the one row too, and takes the values it sets.
INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
SELECT s.id, '58096',
       'https://firstview.example/collection_images.php?id=58096&rechecked=1',
       pg_temp.cid('chanel_2024'), 'details'
  FROM source s WHERE s.name = 'firstview'
ON CONFLICT (source_id, ref) DO UPDATE
  SET url = EXCLUDED.url,
      kind = EXCLUDED.kind;

DO $$
DECLARE
  found int;
  got_kind text;
  got_url text;
BEGIN
  SELECT count(*), max(kind::text), max(url)
    INTO found, got_kind, got_url
    FROM image_collection ic
    JOIN source s ON s.id = ic.source_id
   WHERE s.name = 'firstview' AND ic.ref = '58096';
  IF found <> 1
     OR got_kind IS DISTINCT FROM 'details'
     OR got_url IS DISTINCT FROM 'https://firstview.example/collection_images.php?id=58096&rechecked=1' THEN
    RAISE EXCEPTION 'the upsert left % rows, kind % and url %, expected 1, details and the new URL',
      found, quote_literal(got_kind), quote_literal(got_url);
  END IF;
END
$$;

-- An Image Collection's Source must be one of its Collection's Source Links.
-- Dior's Collection is linked to firstVIEW only, so a firstVIEW Image
-- Collection is accepted and a vogue one is refused by the foreign key.
INSERT INTO image_collection_ids VALUES ('dior_runway',
  pg_temp.add_image_collection('dior_2024', 'firstview', '9234467',
    'https://firstview.example/collection_images.php?id=9234467', 'runway'));

SELECT pg_temp.refused($sql$
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, 'dior-vogue-1', 'https://vogue.example/collection/1',
         pg_temp.cid('dior_2024'), 'runway'
    FROM source s WHERE s.name = 'vogue'
$sql$, '23503', 'image_collection_collection_source_link_fkey');

-- A Source Link still named by an Image Collection cannot be deleted: the
-- foreign key's ON DELETE RESTRICT raises restrict_violation (23001), not the
-- foreign_key_violation a NO ACTION check raises.
SELECT pg_temp.refused('DELETE FROM collection_source_link WHERE collection_id = '
  || pg_temp.cid('chanel_2024') || ' AND source_id = (SELECT id FROM source WHERE name = ''firstview'')',
  '23001', 'image_collection_collection_source_link_fkey');

-- A check records the count the Source reported and when it was read. A
-- second check of the same Image Collection updates the one row.
INSERT INTO image_collection_check (image_collection_id, reported_count, checked_at)
VALUES (pg_temp.icid('chanel_runway'), 42, now() - interval '8 days');

INSERT INTO image_collection_check (image_collection_id, reported_count, checked_at)
VALUES (pg_temp.icid('chanel_runway'), 45, now() - interval '1 day')
ON CONFLICT (image_collection_id) DO UPDATE
  SET reported_count = EXCLUDED.reported_count,
      checked_at = EXCLUDED.checked_at;

DO $$
DECLARE
  rows int;
  counted int;
BEGIN
  SELECT count(*), max(reported_count) INTO rows, counted
    FROM image_collection_check
   WHERE image_collection_id = pg_temp.icid('chanel_runway');
  IF rows <> 1 OR counted <> 45 THEN
    RAISE EXCEPTION 'the second check left % rows and count %, expected 1 and 45', rows, counted;
  END IF;
END
$$;

-- A negative count is refused; zero is a real report and is accepted.
SELECT pg_temp.refused('INSERT INTO image_collection_check (image_collection_id, reported_count, checked_at) VALUES ('
  || pg_temp.icid('chanel_details') || ', -1, now())',
  '23514', 'picture_count_non_negative');

INSERT INTO image_collection_check (image_collection_id, reported_count, checked_at)
VALUES (pg_temp.icid('chanel_details'), 0, now() - interval '8 days');

-- The checks used by the due-for-recheck assertion below: one just past seven
-- days, one exactly seven days old, one inside the window, and one Image
-- Collection (chanel_backstage) never checked.
INSERT INTO image_collection_check (image_collection_id, reported_count, checked_at)
VALUES
  (pg_temp.icid('dior_runway'), 3, now() - interval '7 days 1 second'),
  (pg_temp.icid('chanel_atmosphere'), 12, now() - interval '6 days'),
  (pg_temp.icid('chanel_lookbook'), 7, now() - interval '7 days');

-- Due for recheck is checked_at < now() - interval '7 days': more than seven
-- days old, so exactly seven days does not count, and a never-checked Image
-- Collection has no row to match.
DO $$
DECLARE
  due bigint[];
  expected bigint[];
BEGIN
  SELECT array_agg(image_collection_id ORDER BY image_collection_id) INTO due
    FROM image_collection_check
   WHERE checked_at < now() - interval '7 days';

  SELECT array_agg(x ORDER BY x) INTO expected
    FROM unnest(ARRAY[pg_temp.icid('chanel_details'),
                      pg_temp.icid('dior_runway')]) AS x;

  IF due IS DISTINCT FROM expected THEN
    RAISE EXCEPTION 'the due-for-recheck query returned %, expected %', due, expected;
  END IF;
END
$$;

-- The due-for-recheck lookup is served by the checked_at index.
SET LOCAL enable_seqscan = off;
PREPARE due_for_recheck AS
  SELECT image_collection_id
    FROM image_collection_check
   WHERE checked_at < now() - interval '7 days';

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE due_for_recheck' INTO plan;
  IF plan::text NOT LIKE '%image_collection_check_checked_at_idx%' THEN
    RAISE EXCEPTION 'the due-for-recheck lookup did not use image_collection_check_checked_at_idx: %',
      plan::text;
  END IF;
END
$$;

DEALLOCATE due_for_recheck;
SET LOCAL enable_seqscan = on;

-- A Collection's Image Collections are reached by an index on collection_id.
SET LOCAL enable_seqscan = off;
PREPARE image_collections_of(bigint) AS
  SELECT id FROM image_collection WHERE collection_id = $1;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE image_collections_of(1)' INTO plan;
  IF plan::text NOT LIKE '%image_collection_collection_id_idx%' THEN
    RAISE EXCEPTION 'the Image Collection lookup did not use image_collection_collection_id_idx: %',
      plan::text;
  END IF;
END
$$;

DEALLOCATE image_collections_of;
SET LOCAL enable_seqscan = on;

ROLLBACK;

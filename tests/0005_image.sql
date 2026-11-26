-- Tests for migration 0005: Images, their position in an Image Collection, and
-- whether the Source still lists them.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- Two Sources, one Designer and one Collection linked to both Sources, so an
-- Image Collection may come from either. The two 58096 Image Collections, one
-- per Source, show that an Image Collection's Source id is only unique within
-- its Source.
INSERT INTO source (name) VALUES ('firstview'), ('vogue');
INSERT INTO designer (name) VALUES ('Chanel');
INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s;

CREATE TEMP TABLE fixture_ids (name text PRIMARY KEY, id bigint);
CREATE FUNCTION pg_temp.fid(name text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM fixture_ids WHERE name = $1 $$;

INSERT INTO collection (designer_id, season_year, season_term, category, gender)
SELECT id, 2024, 'spring_summer', 'ready_to_wear', 'women'
  FROM designer WHERE name = 'Chanel';
INSERT INTO fixture_ids SELECT 'chanel_2024', id FROM collection;
INSERT INTO collection_source_link (collection_id, source_id)
SELECT pg_temp.fid('chanel_2024'), id FROM source;

-- An Image Collection of the Collection under one of its Source Links, named
-- after the label later assertions use for it.
CREATE FUNCTION pg_temp.add_image_collection(
  label text,
  source_name text,
  ref text,
  kind text
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, $3,
         'https://example.test/collection_images.php?id=' || $3,
         pg_temp.fid('chanel_2024'), $4::image_collection_kind
    FROM source s
   WHERE s.name = $2
  RETURNING id INTO new_id;
  IF new_id IS NULL THEN
    RAISE EXCEPTION 'no source named %', quote_literal($2);
  END IF;
  INSERT INTO fixture_ids VALUES ($1, new_id);
END
$$;

SELECT pg_temp.add_image_collection('firstview_runway', 'firstview', '58096', 'runway');
SELECT pg_temp.add_image_collection('firstview_details', 'firstview', '58097', 'details');
SELECT pg_temp.add_image_collection('vogue_runway', 'vogue', '58096', 'runway');

-- An Image of an Image Collection, with the Source and Image Collection ref
-- taken from the named Image Collection so that the foreign key is satisfied.
-- The URL defaults to one derived from the Image's own ref, and last_seen_at
-- defaults to a fixed time so that a test can read it back unchanged.
CREATE FUNCTION pg_temp.add_image(
  source_name text,
  ref text,
  image_collection_label text,
  image_pos int,
  listed boolean DEFAULT true,
  last_seen timestamptz DEFAULT '2026-01-02 03:04:05+00',
  url text DEFAULT NULL
) RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
  SELECT s.id, $2,
         coalesce($7, 'https://example.test/files/' || $2 || '.jpg'),
         ic.ref, $4, $5, $6
    FROM source s
    JOIN image_collection ic
      ON ic.source_id = s.id AND ic.id = pg_temp.fid($3)
   WHERE s.name = $1;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'could not add image % under % in %',
      quote_literal($2), quote_literal($1), quote_literal($3);
  END IF;
END
$$;

-- Run a statement that must be refused, and pin the SQLSTATE and the constraint
-- that refused it. An empty constraint name is how a type's own check reports
-- itself.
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

-- A position is 0-based, so 0 is accepted and -1 is refused by the domain.
SELECT pg_temp.add_image('firstview', '9234467', 'firstview_runway', 0,
  true, '2026-01-02 03:04:05+00');
SELECT pg_temp.add_image('firstview', '9234468', 'firstview_runway', 1);
SELECT pg_temp.add_image('firstview', '9234469', 'firstview_runway', 2);

SELECT pg_temp.refused($sql$
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
  SELECT s.id, '9234500', 'https://example.test/files/9234500.jpg', ic.ref, -1, now()
    FROM source s
    JOIN image_collection ic ON ic.source_id = s.id AND ic.ref = '58096'
   WHERE s.name = 'firstview'
$sql$, '23514', 'image_position_non_negative');

-- The same Source id names one Image within a Source: a second one is refused,
-- while the same id under another Source is a different Image.
SELECT pg_temp.refused($sql$
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
  SELECT s.id, '9234467', 'https://example.test/other/9234467.jpg', ic.ref, 3, now()
    FROM source s
    JOIN image_collection ic ON ic.source_id = s.id AND ic.ref = '58096'
   WHERE s.name = 'firstview'
$sql$, '23505', 'image_source_ref_key');

-- The same holds for the Source's URL for the Image.
SELECT pg_temp.refused($sql$
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
  SELECT s.id, '9234501', 'https://example.test/files/9234467.jpg', ic.ref, 3, now()
    FROM source s
    JOIN image_collection ic ON ic.source_id = s.id AND ic.ref = '58096'
   WHERE s.name = 'firstview'
$sql$, '23505', 'image_source_url_key');

SELECT pg_temp.add_image('vogue', '9234467', 'vogue_runway', 0);

DO $$
DECLARE
  found int;
BEGIN
  SELECT count(*) INTO found
    FROM image i
    JOIN source s ON s.id = i.source_id
   WHERE i.ref = '9234467';
  IF found <> 2 THEN
    RAISE EXCEPTION 'Source id 9234467 under two Sources left % Images, expected 2', found;
  END IF;
END
$$;

-- Two listed Images may not share a position in one Image Collection.
SELECT pg_temp.refused($sql$
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
  SELECT s.id, '9234502', 'https://example.test/files/9234502.jpg', ic.ref, 0, true, now()
    FROM source s
    JOIN image_collection ic ON ic.source_id = s.id AND ic.ref = '58096'
   WHERE s.name = 'firstview'
$sql$, '23P01', 'image_listed_position_excl');

-- An Image the Source no longer lists keeps its position and last_seen_at, and
-- frees the position for a listed Image.
UPDATE image
   SET listed = false
 WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
   AND ref = '9234467';

SELECT pg_temp.add_image('firstview', '9234503', 'firstview_runway', 0);

DO $$
DECLARE
  still_position image_position;
  still_listed boolean;
  still_seen timestamptz;
  taken_by text;
BEGIN
  SELECT position, listed, last_seen_at
    INTO still_position, still_listed, still_seen
    FROM image i
    JOIN source s ON s.id = i.source_id
   WHERE s.name = 'firstview' AND i.ref = '9234467';

  IF still_position IS DISTINCT FROM 0 OR still_listed
     OR still_seen IS DISTINCT FROM '2026-01-02 03:04:05+00'::timestamptz THEN
    RAISE EXCEPTION 'the unlisted Image reads position %, listed % and last_seen_at %, expected 0, false and 2026-01-02 03:04:05+00',
      still_position, still_listed, still_seen;
  END IF;

  SELECT i.ref INTO taken_by
    FROM image i
    JOIN source s ON s.id = i.source_id
   WHERE s.name = 'firstview' AND i.image_collection_ref = '58096'
     AND i.position = 0 AND i.listed;
  IF taken_by IS DISTINCT FROM '9234503' THEN
    RAISE EXCEPTION 'position 0 is listed by %, expected 9234503', quote_literal(taken_by);
  END IF;
END
$$;

-- Reordering a show swaps two listed positions in one transaction once the
-- constraint is deferred. The swap is two updates, as the Worker writes the new
-- position of each Image; the middle state has both at one position.
SET CONSTRAINTS image_listed_position_excl DEFERRED;

UPDATE image
   SET position = 2
 WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
   AND image_collection_ref = '58096'
   AND ref = '9234468';

UPDATE image
   SET position = 1
 WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
   AND image_collection_ref = '58096'
   AND ref = '9234469';

SET CONSTRAINTS image_listed_position_excl IMMEDIATE;

DO $$
DECLARE
  got image_position[];
BEGIN
  SELECT array_agg(position ORDER BY ref) INTO got
    FROM image i
    JOIN source s ON s.id = i.source_id
   WHERE s.name = 'firstview' AND i.image_collection_ref = '58096'
     AND i.ref IN ('9234468', '9234469');
  IF got IS DISTINCT FROM ARRAY[2, 1]::image_position[] THEN
    RAISE EXCEPTION 'the deferred swap left positions %, expected 9234468 at 2 and 9234469 at 1', got;
  END IF;
END
$$;

-- The same swap without deferring the constraint is refused at its first
-- update, because the other Image still holds the position it moves to.
DO $$
DECLARE
  state text;
  came_from text;
BEGIN
  BEGIN
    UPDATE image
       SET position = 1
     WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
       AND image_collection_ref = '58096'
       AND ref = '9234468';

    UPDATE image
       SET position = 2
     WHERE source_id = (SELECT id FROM source WHERE name = 'firstview')
       AND image_collection_ref = '58096'
       AND ref = '9234469';

    RAISE EXCEPTION 'the schema accepted a swap without deferring the position constraint';
  EXCEPTION WHEN exclusion_violation THEN
    GET STACKED DIAGNOSTICS
      state = RETURNED_SQLSTATE,
      came_from = CONSTRAINT_NAME;
  END;

  IF state IS DISTINCT FROM '23P01' THEN
    RAISE EXCEPTION 'the undeferred swap was refused with SQLSTATE %, expected 23P01', state;
  END IF;
  IF came_from IS DISTINCT FROM 'image_listed_position_excl' THEN
    RAISE EXCEPTION 'the undeferred swap was refused by %, expected image_listed_position_excl',
      quote_literal(came_from);
  END IF;
END
$$;

-- An Image's Image Collection must be one of its own Source: a ref that names
-- no Image Collection of that Source is refused, including the right ref under
-- the wrong Source.
SELECT pg_temp.refused($sql$
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
  SELECT s.id, '9234504', 'https://example.test/files/9234504.jpg', '99999', 0, now()
    FROM source s WHERE s.name = 'firstview'
$sql$, '23503', 'image_image_collection_ref_fkey');

SELECT pg_temp.refused($sql$
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
  SELECT s.id, '9234505', 'https://example.test/files/9234505.jpg', '58097', 0, now()
    FROM source s WHERE s.name = 'vogue'
$sql$, '23503', 'image_image_collection_ref_fkey');

-- A re-crawl of the same Source id lands on the one row, and takes the values
-- the upsert sets: here the Image the Source lists again, at a free position.
INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
SELECT s.id, '9234467', 'https://example.test/files/9234467.jpg', ic.ref, 3, true,
       '2026-02-03 04:05:06+00'
  FROM source s
  JOIN image_collection ic ON ic.source_id = s.id AND ic.ref = '58096'
 WHERE s.name = 'firstview'
ON CONFLICT (source_id, ref) DO UPDATE
  SET url = EXCLUDED.url,
      image_collection_ref = EXCLUDED.image_collection_ref,
      position = EXCLUDED.position,
      listed = EXCLUDED.listed,
      last_seen_at = EXCLUDED.last_seen_at;

DO $$
DECLARE
  rows int;
  got_position image_position;
  got_listed boolean;
  got_seen timestamptz;
BEGIN
  SELECT count(*), max(position), bool_and(listed), max(last_seen_at)
    INTO rows, got_position, got_listed, got_seen
    FROM image i
    JOIN source s ON s.id = i.source_id
   WHERE s.name = 'firstview' AND i.ref = '9234467';
  IF rows <> 1 OR got_position IS DISTINCT FROM 3 OR NOT got_listed
     OR got_seen IS DISTINCT FROM '2026-02-03 04:05:06+00'::timestamptz THEN
    RAISE EXCEPTION 'the re-crawl left % rows, position %, listed % and last_seen_at %, expected 1, 3, true and 2026-02-03 04:05:06+00',
      rows, got_position, got_listed, got_seen;
  END IF;
END
$$;

-- listed defaults to true when the caller does not say.
INSERT INTO image (source_id, ref, url, image_collection_ref, position, last_seen_at)
SELECT s.id, '9234506', 'https://example.test/files/9234506.jpg', ic.ref, 4, now()
  FROM source s
  JOIN image_collection ic ON ic.source_id = s.id AND ic.ref = '58096'
 WHERE s.name = 'firstview';

DO $$
DECLARE
  got boolean;
BEGIN
  SELECT listed INTO got
    FROM image i
    JOIN source s ON s.id = i.source_id
   WHERE s.name = 'firstview' AND i.ref = '9234506';
  IF got IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'an Image inserted without listed reads %, expected true', got;
  END IF;
END
$$;

-- An Image Collection still named by an Image cannot be deleted: the foreign
-- key's ON DELETE RESTRICT raises restrict_violation (23001), not the
-- foreign_key_violation a NO ACTION check raises.
SELECT pg_temp.refused('DELETE FROM image_collection WHERE id = ' || pg_temp.fid('firstview_runway'),
  '23001', 'image_image_collection_ref_fkey');

-- Listed Images of an Image Collection in position order are read from an
-- index, with no Sort node.
SET LOCAL enable_seqscan = off;
PREPARE listed_in_position_order(smallint, text) AS
  SELECT id
    FROM image
   WHERE source_id = $1 AND image_collection_ref = $2 AND listed
   ORDER BY position;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE listed_in_position_order(1, ''58096'')' INTO plan;
  IF plan::text !~ '"Index Name": "(image_image_collection_position_idx|image_listed_position_excl)"' THEN
    RAISE EXCEPTION 'the listed Images in position order did not use an index on the Image Collection and position: %',
      plan::text;
  END IF;
  IF plan::text ~ '"Node Type": "Sort"' THEN
    RAISE EXCEPTION 'the listed Images in position order needed a Sort: %', plan::text;
  END IF;
END
$$;

DEALLOCATE listed_in_position_order;

-- Every Image of an Image Collection, listed or not, in position order: only
-- the full index can serve this, because the position rule's index is partial.
PREPARE all_in_position_order(smallint, text) AS
  SELECT id
    FROM image
   WHERE source_id = $1 AND image_collection_ref = $2
   ORDER BY position;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE all_in_position_order(1, ''58096'')' INTO plan;
  IF plan::text NOT LIKE '%image_image_collection_position_idx%' THEN
    RAISE EXCEPTION 'all Images in position order did not use image_image_collection_position_idx: %',
      plan::text;
  END IF;
  IF plan::text ~ '"Node Type": "Sort"' THEN
    RAISE EXCEPTION 'all Images in position order needed a Sort: %', plan::text;
  END IF;
END
$$;

DEALLOCATE all_in_position_order;
SET LOCAL enable_seqscan = on;

ROLLBACK;

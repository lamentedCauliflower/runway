-- The catalogue the upgrade run starts from.
--
-- It is the data the deployed Worker leaves in 0001-0007's tables: two Sources,
-- Designers and Collections with Source Links, refs and URLs, one Designer and
-- one Collection merged into another, Cities, Image Collections with their
-- checks, listed and unlisted Images, stored objects with full and thumbnail
-- Renditions that two Images share, units in every state of all three queues,
-- and listing walks.
--
-- scripts/schema-test.sh applies migrations 0001-0007 only, loads this file in
-- one transaction, fingerprints every table, applies the remaining migrations,
-- and requires every row here to be unchanged. The tests/upgrade/*.sql files
-- that later migrations add then read these rows, so the names, refs and
-- figures here are fixed: change one and those tests must change with it.

BEGIN;

-- Two Sources: a First Source and a second one, so a key that is unique only
-- within its Source can be shown to be.
INSERT INTO source (name) VALUES ('firstview'), ('vogue');

CREATE FUNCTION pg_temp.source_id(name text) RETURNS smallint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM source WHERE name = $1 $$;

-- Designers, and the Source Links that attach them. One older Designer is
-- merged into the surviving one, and both keep their links, as a Merge leaves
-- them: a merged record is never deleted.
INSERT INTO designer (name) VALUES ('Chanel'), ('Saint Laurent'), ('Yves Saint Laurent');

CREATE TEMP TABLE designer_ids (name text PRIMARY KEY, id bigint NOT NULL);
INSERT INTO designer_ids SELECT name, id FROM designer;
CREATE FUNCTION pg_temp.designer_id(who text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM designer_ids WHERE name = $1 $$;

INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT pg_temp.designer_id(v.designer), s.id, v.link_name
  FROM (VALUES
    ('Chanel',             'firstview', 'Chanel'),
    ('Chanel',             'vogue',     'Chanel'),
    ('Saint Laurent',      'firstview', 'Saint Laurent'),
    ('Yves Saint Laurent', 'firstview', 'Yves Saint Laurent')
  ) AS v(designer, source, link_name)
  JOIN source s ON s.name = v.source;

-- A ref and a URL are independent optional facts, each in its own table. Chanel
-- has both under firstVIEW, its Vogue link has neither, and the merged Designer
-- has a ref only.
INSERT INTO designer_source_ref (designer_id, source_id, ref)
SELECT pg_temp.designer_id(v.designer), s.id, v.ref
  FROM (VALUES
    ('Chanel',             'firstview', 'chanel'),
    ('Saint Laurent',      'firstview', 'saint-laurent'),
    ('Yves Saint Laurent', 'firstview', 'yves-saint-laurent')
  ) AS v(designer, source, ref)
  JOIN source s ON s.name = v.source;

INSERT INTO designer_source_url (designer_id, source_id, url)
SELECT pg_temp.designer_id(v.designer), s.id, v.url
  FROM (VALUES
    ('Chanel',        'firstview', 'https://www.firstview.com/designer/chanel'),
    ('Saint Laurent', 'firstview', 'https://www.firstview.com/designer/saint-laurent')
  ) AS v(designer, source, url)
  JOIN source s ON s.name = v.source;

UPDATE designer
   SET merged_into_id = pg_temp.designer_id('Saint Laurent')
 WHERE id = pg_temp.designer_id('Yves Saint Laurent');

-- Cities, and Collections with their Cities, Source Links, refs and URLs. The
-- merged Collection repeats the surviving Collection's identity (designer,
-- season, category, gender), which the partial unique index
-- collection_identity_key allows among unmerged rows only: a Merge is exactly a
-- duplicate identity that was folded away.
INSERT INTO city (country, name) VALUES ('France', 'Paris'), ('Italy', 'Milan');

CREATE TEMP TABLE collection_ids (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.collection_id(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM collection_ids WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_collection(
  label text,
  designer text,
  year int,
  term text,
  category text,
  gender text,
  merged_into text DEFAULT NULL
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO collection (designer_id, season_year, season_term, category, gender,
                          merged_into_id)
  VALUES (pg_temp.designer_id($2), $3::season_year, $4::season_term,
          $5::category, $6::gender,
          CASE WHEN $7 IS NULL THEN NULL ELSE pg_temp.collection_id($7) END)
  RETURNING id INTO new_id;
  INSERT INTO collection_ids (label, id) VALUES ($1, new_id);
END
$$;

SELECT pg_temp.add_collection('saint_laurent_2025', 'Saint Laurent', 2025,
  'cruise', 'haute_couture', 'women');
SELECT pg_temp.add_collection('chanel_2024', 'Chanel', 2024,
  'spring_summer', 'ready_to_wear', 'women');
SELECT pg_temp.add_collection('chanel_2023', 'Chanel', 2023,
  'fall_winter', 'ready_to_wear', 'women');
SELECT pg_temp.add_collection('chanel_2023_merged', 'Chanel', 2023,
  'fall_winter', 'ready_to_wear', 'women', 'chanel_2023');

INSERT INTO collection_city (collection_id, city_id)
SELECT pg_temp.collection_id(v.label), c.id
  FROM (VALUES
    ('saint_laurent_2025', 'France', 'Paris'),
    ('chanel_2024',        'France', 'Paris'),
    ('chanel_2023',        'Italy',  'Milan'),
    ('chanel_2023_merged', 'France', 'Paris')
  ) AS v(label, country, city)
  JOIN city c ON c.country = v.country AND c.name = v.city;

INSERT INTO collection_source_link (collection_id, source_id)
SELECT pg_temp.collection_id(v.label), s.id
  FROM (VALUES
    ('saint_laurent_2025', 'vogue'),
    ('chanel_2024',        'firstview'),
    ('chanel_2024',        'vogue'),
    ('chanel_2023',        'firstview'),
    ('chanel_2023_merged', 'firstview')
  ) AS v(label, source)
  JOIN source s ON s.name = v.source;

INSERT INTO collection_source_ref (collection_id, source_id, ref)
SELECT pg_temp.collection_id(v.label), s.id, v.ref
  FROM (VALUES
    ('saint_laurent_2025', 'vogue',     'saint-laurent-cruise-2025'),
    ('chanel_2024',        'firstview', 'chanel-2024-ss'),
    ('chanel_2024',        'vogue',     'chanel-ss-2024'),
    ('chanel_2023',        'firstview', 'chanel-2023-fw'),
    ('chanel_2023_merged', 'firstview', 'chanel-fw-2023-old')
  ) AS v(label, source, ref)
  JOIN source s ON s.name = v.source;

INSERT INTO collection_source_url (collection_id, source_id, url)
SELECT pg_temp.collection_id(v.label), s.id, v.url
  FROM (VALUES
    ('chanel_2024', 'firstview', 'https://www.firstview.com/collection/chanel-2024-ss'),
    ('chanel_2024', 'vogue',     'https://www.vogue.com/fashion-shows/chanel-spring-2024')
  ) AS v(label, source, url)
  JOIN source s ON s.name = v.source;

-- Image Collections of those Collections, each from one of its Source Links,
-- two of them checked and the rest never checked: the absence of a check row is
-- the "never", not a zero.
CREATE TEMP TABLE image_collection_ids (label text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.image_collection_id(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collection_ids WHERE label = $1 $$;

CREATE FUNCTION pg_temp.add_image_collection(
  label text,
  source_name text,
  ref text,
  collection_label text,
  kind text
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
  SELECT s.id, $3,
         CASE s.name
           WHEN 'firstview' THEN 'https://www.firstview.com/collection_images.php?id='
           ELSE 'https://www.vogue.com/collection_images.php?id='
         END || $3,
         pg_temp.collection_id($4), $5::image_collection_kind
    FROM source s
   WHERE s.name = $2
  RETURNING id INTO new_id;
  IF new_id IS NULL THEN
    RAISE EXCEPTION 'no source named %', quote_literal($2);
  END IF;
  INSERT INTO image_collection_ids (label, id) VALUES ($1, new_id);
END
$$;

SELECT pg_temp.add_image_collection('firstview_runway', 'firstview', '58096',
  'chanel_2024', 'runway');
SELECT pg_temp.add_image_collection('firstview_details', 'firstview', '58097',
  'chanel_2024', 'details');
SELECT pg_temp.add_image_collection('firstview_backstage', 'firstview', '58098',
  'chanel_2023', 'backstage');
SELECT pg_temp.add_image_collection('vogue_runway', 'vogue', '58096',
  'chanel_2024', 'runway');
SELECT pg_temp.add_image_collection('vogue_atmosphere', 'vogue', '58099',
  'saint_laurent_2025', 'atmosphere');

INSERT INTO image_collection_check (image_collection_id, reported_count, checked_at)
VALUES
  (pg_temp.image_collection_id('firstview_runway'), 5, now() - interval '1 day'),
  (pg_temp.image_collection_id('vogue_runway'), 4, now() - interval '8 days');

-- Images of the firstVIEW and Vogue Image Collections, listed and unlisted, and
-- every Image Collection numbers its Images from 0.
CREATE TEMP TABLE image_ids (ref text PRIMARY KEY, id bigint NOT NULL);
CREATE FUNCTION pg_temp.image_id(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_ids WHERE ref = $1 $$;

CREATE FUNCTION pg_temp.add_image(
  source_name text,
  image_ref text,
  image_collection_ref text,
  image_pos int,
  listed boolean,
  last_seen timestamptz DEFAULT '2026-01-02 03:04:05+00'
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  new_id bigint;
BEGIN
  INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed,
                     last_seen_at)
  SELECT s.id, $2,
         CASE s.name
           WHEN 'firstview' THEN 'https://www.firstview.com/image/' || $2 || '.jpg'
           ELSE 'https://www.vogue.com/image/' || $2 || '.jpg'
         END,
         $3, $4, $5, $6
    FROM source s
   WHERE s.name = $1
  RETURNING id INTO new_id;
  IF new_id IS NULL THEN
    RAISE EXCEPTION 'no source named %', quote_literal($1);
  END IF;
  INSERT INTO image_ids (ref, id) VALUES ($2, new_id);
END
$$;

SELECT pg_temp.add_image('firstview', '9234467', '58096', 0, true);
SELECT pg_temp.add_image('firstview', '9234468', '58096', 1, true);
SELECT pg_temp.add_image('firstview', '9234469', '58096', 2, true);
SELECT pg_temp.add_image('firstview', '9234470', '58096', 3, false,
  '2025-12-15 00:00:00+00');
SELECT pg_temp.add_image('firstview', '9234471', '58096', 4, true);

SELECT pg_temp.add_image('vogue', '9234500', '58096', 0, true);
SELECT pg_temp.add_image('vogue', '9234501', '58096', 1, true);
SELECT pg_temp.add_image('vogue', '9234502', '58096', 2, true);
SELECT pg_temp.add_image('vogue', '9234503', '58096', 3, true);

-- Stored objects and their Renditions: the two firstVIEW Images share one full
-- object, so identical bytes are stored once however many Renditions name them.
CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
VALUES
  (pg_temp.sha('full runway image'), 1048576, 2400, 3600, 'image/jpeg'),
  (pg_temp.sha('thumbnail runway image'), 20480, 300, 450, 'image/jpeg'),
  (pg_temp.sha('vogue full image'), 524288, 1600, 2400, 'image/jpeg');

INSERT INTO rendition (image_id, kind, sha256)
VALUES
  (pg_temp.image_id('9234467'), 'full', pg_temp.sha('full runway image')),
  (pg_temp.image_id('9234467'), 'thumbnail', pg_temp.sha('thumbnail runway image')),
  (pg_temp.image_id('9234468'), 'full', pg_temp.sha('full runway image')),
  (pg_temp.image_id('9234500'), 'full', pg_temp.sha('vogue full image'));

-- The three queues, each with queued, running, done and failed units from both
-- Sources. A running unit holds a live lease, a failed unit says why, and the
-- queued Image downloads are the ones the Worker's own claim and enqueue act on
-- in scripts/upgrade/worker-writes.sql.
INSERT INTO listing_page_work (source_id, url, order_key, state, attempts,
                               claimed_at, lease_expires_at, last_error)
VALUES
  (pg_temp.source_id('firstview'), 'https://www.firstview.com/women', 10,
   'queued', 0, NULL, NULL, NULL),
  (pg_temp.source_id('firstview'), 'https://www.firstview.com/men', 20,
   'running', 1, now() - interval '1 minute', now() + interval '1 hour', NULL),
  (pg_temp.source_id('firstview'), 'https://www.firstview.com/city/1', 30,
   'done', 1, NULL, NULL, NULL),
  (pg_temp.source_id('firstview'), 'https://www.firstview.com/city/2', 40,
   'failed', 3, NULL, NULL, 'discovery timed out'),
  (pg_temp.source_id('vogue'), 'https://www.vogue.com/fashion-shows', 50,
   'queued', 0, NULL, NULL, NULL),
  (pg_temp.source_id('vogue'), 'https://www.vogue.com/fashion-shows/women', 60,
   'running', 1, now() - interval '1 minute', now() + interval '1 hour', NULL),
  (pg_temp.source_id('vogue'), 'https://www.vogue.com/designers', 70,
   'done', 2, NULL, NULL, NULL),
  (pg_temp.source_id('vogue'), 'https://www.vogue.com/designers/chanel', 80,
   'failed', 3, NULL, NULL, 'HTTP 500');

INSERT INTO image_collection_fetch_work (source_id, image_collection_ref, order_key,
                                         state, attempts, claimed_at,
                                         lease_expires_at, last_error)
VALUES
  (pg_temp.source_id('firstview'), '58096', 100, 'queued', 0, NULL, NULL, NULL),
  (pg_temp.source_id('firstview'), '58097', 110, 'running', 1,
   now() - interval '1 minute', now() + interval '1 hour', NULL),
  (pg_temp.source_id('firstview'), '58096', 120, 'done', 1, NULL, NULL, NULL),
  (pg_temp.source_id('firstview'), '58098', 130, 'failed', 2, NULL, NULL,
   'HTTP 404'),
  (pg_temp.source_id('vogue'), '58096', 140, 'queued', 0, NULL, NULL, NULL),
  (pg_temp.source_id('vogue'), '58099', 150, 'running', 1,
   now() - interval '1 minute', now() + interval '1 hour', NULL),
  (pg_temp.source_id('vogue'), '58096', 160, 'done', 1, NULL, NULL, NULL),
  (pg_temp.source_id('vogue'), '58099', 170, 'failed', 2, NULL, NULL,
   'connection reset');

INSERT INTO image_download_work (source_id, image_ref, order_key, state, attempts,
                                 claimed_at, lease_expires_at, last_error)
VALUES
  (pg_temp.source_id('firstview'), '9234469', 10, 'queued', 0, NULL, NULL, NULL),
  (pg_temp.source_id('firstview'), '9234467', 20, 'running', 1,
   now() - interval '1 minute', now() + interval '1 hour', NULL),
  (pg_temp.source_id('firstview'), '9234471', 30, 'queued', 0, NULL, NULL, NULL),
  (pg_temp.source_id('firstview'), '9234470', 40, 'done', 1, NULL, NULL, NULL),
  (pg_temp.source_id('firstview'), '9234468', 50, 'failed', 3, NULL, NULL,
   'download timed out'),
  (pg_temp.source_id('vogue'), '9234500', 60, 'queued', 0, NULL, NULL, NULL),
  (pg_temp.source_id('vogue'), '9234501', 70, 'running', 1,
   now() - interval '1 minute', now() + interval '1 hour', NULL),
  (pg_temp.source_id('vogue'), '9234502', 80, 'done', 1, NULL, NULL, NULL),
  (pg_temp.source_id('vogue'), '9234503', 90, 'failed', 3, NULL, NULL,
   'HTTP 403');

INSERT INTO source_listing_walk (source_id, listing, completed_at)
VALUES
  (pg_temp.source_id('firstview'), 'women', '2026-01-01 00:00:00+00'),
  (pg_temp.source_id('firstview'), 'men', '2026-01-02 00:00:00+00'),
  (pg_temp.source_id('vogue'), 'women', '2026-01-03 00:00:00+00');

COMMIT;

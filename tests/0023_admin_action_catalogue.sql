-- Tests for migration 0023: the audit log of catalogue Admin actions.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A deterministic argon2id PHC string from a seed, as 0008's tests make one.
CREATE FUNCTION pg_temp.phc(seed text) RETURNS text
  LANGUAGE sql IMMUTABLE
AS $$
  SELECT '$argon2id$v=19$m=65536,t=3,p=4$' || md5('salt' || seed) || '$' || md5(seed)
$$;

-- A deterministic sha256 digest from a seed, as 0009's tests make one.
CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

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

-- Run the statements that build one action, then force the deferred shape check,
-- and require the check to refuse it. The statements run in a subtransaction, so
-- a refusal leaves nothing behind. The check starts deferred so that an action
-- and its targets can be built in any order.
CREATE FUNCTION pg_temp.refused_shape(steps text[]) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  state text;
  came_from text;
  step text;
BEGIN
  BEGIN
    SET CONSTRAINTS ALL DEFERRED;
    FOREACH step IN ARRAY steps LOOP
      EXECUTE step;
    END LOOP;
    SET CONSTRAINTS ALL IMMEDIATE;
  EXCEPTION WHEN others THEN
    GET STACKED DIAGNOSTICS
      state = RETURNED_SQLSTATE,
      came_from = CONSTRAINT_NAME;
    IF state IS DISTINCT FROM '23514' THEN
      RAISE EXCEPTION 'refused with SQLSTATE %, expected 23514: %',
        state, array_to_string(steps, '; ');
    END IF;
    IF coalesce(came_from, '') IS DISTINCT FROM 'admin_action_shape' THEN
      RAISE EXCEPTION 'refused by constraint %, expected admin_action_shape: %',
        quote_literal(coalesce(came_from, '')),
        array_to_string(steps, '; ');
    END IF;
    RETURN;
  END;
  RAISE EXCEPTION 'the shape was accepted: %', array_to_string(steps, '; ');
END
$$;

-- The records these actions name: an Admin, two Sources, four Designers and
-- their Collections, two Image Collections, two Images, and one failed unit of
-- each work queue of the first Source.
INSERT INTO admin (login, password_hash)
VALUES ('auditor', pg_temp.phc('auditor'));

INSERT INTO client (name) VALUES ('main-frontend');

INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('audit key'), 'rk_live'
  FROM client WHERE name = 'main-frontend';

INSERT INTO source (name) VALUES ('firstview'), ('vogue');

INSERT INTO designer (name)
VALUES ('Alpha'), ('Beta'), ('Gamma'), ('Delta');

INSERT INTO designer_source_link (designer_id, source_id, name)
SELECT d.id, s.id, d.name
  FROM designer d, source s
 WHERE s.name = 'firstview';

CREATE TEMP TABLE collection_ids (label text PRIMARY KEY, id bigint NOT NULL);

WITH c AS (
  INSERT INTO collection (designer_id, season_year, season_term, category, gender)
  SELECT d.id, 2025, 'year_only', 'ready_to_wear', 'women'
    FROM designer d
  RETURNING id, designer_id
)
INSERT INTO collection_ids
SELECT d.name, c.id
  FROM c
  JOIN designer d ON d.id = c.designer_id;

INSERT INTO collection_source_link (collection_id, source_id)
SELECT c.id, s.id
  FROM collection_ids c, source s
 WHERE s.name = 'firstview';

INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
SELECT s.id, v.ref, v.url, c.id, 'runway'
  FROM (VALUES
    ('ic-a', 'https://firstview.test/image-collections/a', 'Alpha'),
    ('ic-b', 'https://firstview.test/image-collections/b', 'Beta')
  ) AS v(ref, url, label)
  JOIN source s ON s.name = 'firstview'
  JOIN collection_ids c ON c.label = v.label;

INSERT INTO image (source_id, ref, url, image_collection_ref, position, listed,
                   last_seen_at)
SELECT s.id, v.ref, v.url, 'ic-a', v.position, true, '2026-01-02 03:04:05+00'
  FROM (VALUES
    ('img-a', 'https://firstview.test/images/a', 0),
    ('img-b', 'https://firstview.test/images/b', 1)
  ) AS v(ref, url, position)
  JOIN source s ON s.name = 'firstview';

INSERT INTO listing_page_work (source_id, url, order_key, state, attempts,
                               last_error)
SELECT s.id, v.url, v.order_key, 'failed', 3, 'timed out'
  FROM (VALUES
    ('https://firstview.test/listing/a', 10, 'firstview'),
    ('https://vogue.test/listing/b', 20, 'vogue')
  ) AS v(url, order_key, source)
  JOIN source s ON s.name = v.source;

INSERT INTO image_collection_fetch_work (source_id, image_collection_ref,
                                         order_key, state, attempts, last_error)
VALUES ((SELECT id FROM source WHERE name = 'firstview'), 'ic-a', 30, 'failed',
        2, 'HTTP 404');

INSERT INTO image_download_work (source_id, image_ref, order_key, state,
                                 attempts, last_error)
VALUES ((SELECT id FROM source WHERE name = 'firstview'), 'img-a', 40, 'failed',
        3, 'HTTP 403');

CREATE TEMP TABLE ids (label text PRIMARY KEY, id bigint NOT NULL);

INSERT INTO ids
SELECT 'admin', id FROM admin WHERE login = 'auditor'
UNION ALL
SELECT 'client', id FROM client WHERE name = 'main-frontend'
UNION ALL
SELECT 'api_key', id FROM api_key WHERE key_hash = pg_temp.sha('audit key')
UNION ALL
SELECT 'source:firstview', id FROM source WHERE name = 'firstview'
UNION ALL
SELECT 'source:vogue', id FROM source WHERE name = 'vogue'
UNION ALL
SELECT 'designer:Alpha', id FROM designer WHERE name = 'Alpha'
UNION ALL
SELECT 'designer:Beta', id FROM designer WHERE name = 'Beta'
UNION ALL
SELECT 'designer:Gamma', id FROM designer WHERE name = 'Gamma'
UNION ALL
SELECT 'designer:Delta', id FROM designer WHERE name = 'Delta';

CREATE FUNCTION pg_temp.rid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM ids WHERE label = $1 $$;

CREATE FUNCTION pg_temp.cid(label text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM collection_ids WHERE label = $1 $$;

CREATE FUNCTION pg_temp.icid(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collection WHERE ref = $1 $$;

CREATE FUNCTION pg_temp.iid(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image WHERE ref = $1 $$;

CREATE FUNCTION pg_temp.lpw(url text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM listing_page_work WHERE url = $1 $$;

CREATE FUNCTION pg_temp.fw(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_collection_fetch_work WHERE image_collection_ref = $1 $$;

CREATE FUNCTION pg_temp.dw(ref text) RETURNS bigint
  LANGUAGE sql STABLE
AS $$ SELECT id FROM image_download_work WHERE image_ref = $1 $$;

CREATE TEMP TABLE done_actions (
  label text PRIMARY KEY,
  id bigint NOT NULL,
  kind admin_action_kind NOT NULL
);

-- Every new kind commits with exactly the targets and parameters it requires.
-- The failed-work kind is written both with one failed unit and with all failed
-- units of a queue, and each record type is hidden once.

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'failed_work_retried')
  RETURNING id
), s AS (
  INSERT INTO admin_action_source (action_id, source_id)
  SELECT a.id, pg_temp.rid('source:firstview') FROM a
  RETURNING action_id
), r AS (
  INSERT INTO admin_action_work_retry (action_id, queue, enqueued)
  SELECT a.id, 'listing_page', 1 FROM a
  RETURNING action_id
), w AS (
  INSERT INTO admin_action_listing_page_work (action_id, work_id)
  SELECT a.id, pg_temp.lpw('https://firstview.test/listing/a') FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'retry one listing page', id, 'failed_work_retried' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'failed_work_retried')
  RETURNING id
), s AS (
  INSERT INTO admin_action_source (action_id, source_id)
  SELECT a.id, pg_temp.rid('source:firstview') FROM a
  RETURNING action_id
), r AS (
  INSERT INTO admin_action_work_retry (action_id, queue, enqueued)
  SELECT a.id, 'image_collection_fetch', 2 FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'retry all failed fetch work', id, 'failed_work_retried' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'failed_work_retried')
  RETURNING id
), s AS (
  INSERT INTO admin_action_source (action_id, source_id)
  SELECT a.id, pg_temp.rid('source:firstview') FROM a
  RETURNING action_id
), r AS (
  INSERT INTO admin_action_work_retry (action_id, queue, enqueued)
  SELECT a.id, 'image_collection_fetch', 1 FROM a
  RETURNING action_id
), w AS (
  INSERT INTO admin_action_image_collection_fetch_work (action_id, work_id)
  SELECT a.id, pg_temp.fw('ic-a') FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'retry one fetch', id, 'failed_work_retried' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'failed_work_retried')
  RETURNING id
), s AS (
  INSERT INTO admin_action_source (action_id, source_id)
  SELECT a.id, pg_temp.rid('source:firstview') FROM a
  RETURNING action_id
), r AS (
  INSERT INTO admin_action_work_retry (action_id, queue, enqueued)
  SELECT a.id, 'image_download', 1 FROM a
  RETURNING action_id
), w AS (
  INSERT INTO admin_action_image_download_work (action_id, work_id)
  SELECT a.id, pg_temp.dw('img-a') FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'retry one download', id, 'failed_work_retried' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'record_hidden')
  RETURNING id
), t AS (
  INSERT INTO admin_action_designer (action_id, designer_id, role)
  SELECT a.id, pg_temp.rid('designer:Alpha'), 'subject' FROM a
  RETURNING action_id
), r AS (
  INSERT INTO admin_action_hide_reason (action_id, reason)
  SELECT a.id, 'copyright complaint' FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'hide a Designer with a reason', id, 'record_hidden' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'record_hidden')
  RETURNING id
), t AS (
  INSERT INTO admin_action_collection (action_id, collection_id, role)
  SELECT a.id, pg_temp.cid('Beta'), 'subject' FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'hide a Collection', id, 'record_hidden' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'record_hidden')
  RETURNING id
), t AS (
  INSERT INTO admin_action_image_collection (action_id, image_collection_id)
  SELECT a.id, pg_temp.icid('ic-a') FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'hide an Image Collection', id, 'record_hidden' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'record_hidden')
  RETURNING id
), t AS (
  INSERT INTO admin_action_image (action_id, image_id)
  SELECT a.id, pg_temp.iid('img-a') FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'hide an Image', id, 'record_hidden' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'record_unhidden')
  RETURNING id
), t AS (
  INSERT INTO admin_action_designer (action_id, designer_id, role)
  SELECT a.id, pg_temp.rid('designer:Alpha'), 'subject' FROM a
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'unhide a Designer', id, 'record_unhidden' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'merge_candidate_approved')
  RETURNING id
), t AS (
  INSERT INTO admin_action_designer (action_id, designer_id, role)
  SELECT a.id, d.id, v.role::action_role
    FROM a,
         (VALUES
           ('survivor', pg_temp.rid('designer:Alpha')),
           ('merged', pg_temp.rid('designer:Beta'))
         ) AS v(role, id)
    JOIN designer d ON d.id = v.id
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'approve a Merge Candidate', id, 'merge_candidate_approved' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'merge_candidate_rejected')
  RETURNING id
), t AS (
  INSERT INTO admin_action_designer (action_id, designer_id, role)
  SELECT a.id, v.id, 'subject'
    FROM a,
         (VALUES
           (pg_temp.rid('designer:Gamma')),
           (pg_temp.rid('designer:Delta'))
         ) AS v(id)
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'reject a Merge Candidate', id, 'merge_candidate_rejected' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'designers_merged')
  RETURNING id
), t AS (
  INSERT INTO admin_action_designer (action_id, designer_id, role)
  SELECT a.id, v.id, v.role::action_role
    FROM a,
         (VALUES
           ('survivor', pg_temp.rid('designer:Alpha')),
           ('merged', pg_temp.rid('designer:Beta'))
         ) AS v(role, id)
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'merge two Designers by hand', id, 'designers_merged' FROM a;

WITH a AS (
  INSERT INTO admin_action (admin_id, kind)
  VALUES (pg_temp.rid('admin'), 'collections_merged')
  RETURNING id
), t AS (
  INSERT INTO admin_action_collection (action_id, collection_id, role)
  SELECT a.id, v.id, v.role::action_role
    FROM a,
         (VALUES
           ('survivor', pg_temp.cid('Alpha')),
           ('merged', pg_temp.cid('Beta'))
         ) AS v(role, id)
  RETURNING action_id
)
INSERT INTO done_actions
SELECT 'merge two Collections by hand', id, 'collections_merged' FROM a;

-- The shape check is deferred, so this is where every new kind commits.
SET CONSTRAINTS ALL IMMEDIATE;

DO $$
DECLARE
  got bigint;
  got_role action_role;
  got_reason hide_reason;
  got_queue work_queue;
  got_count tally;
  leftovers bigint;
BEGIN
  SELECT count(*) INTO got FROM admin_action
   WHERE kind = 'failed_work_retried';
  IF got <> 4 THEN
    RAISE EXCEPTION 'the failed-work retries left % action(s), expected 4', got;
  END IF;

  SELECT count(*) INTO got FROM admin_action WHERE kind = 'record_hidden';
  IF got <> 4 THEN
    RAISE EXCEPTION 'the hides left % action(s), expected 4', got;
  END IF;

  SELECT count(*) INTO got FROM admin_action WHERE kind = 'record_unhidden';
  IF got <> 1 THEN
    RAISE EXCEPTION 'the unhides left % action(s), expected 1', got;
  END IF;

  SELECT count(*) INTO got FROM admin_action
   WHERE kind = 'merge_candidate_approved';
  IF got <> 1 THEN
    RAISE EXCEPTION 'the approved candidates left % action(s), expected 1', got;
  END IF;

  SELECT count(*) INTO got FROM admin_action
   WHERE kind = 'merge_candidate_rejected';
  IF got <> 1 THEN
    RAISE EXCEPTION 'the rejected candidates left % action(s), expected 1', got;
  END IF;

  SELECT count(*) INTO got FROM admin_action WHERE kind = 'designers_merged';
  IF got <> 1 THEN
    RAISE EXCEPTION 'the Designer Merges left % action(s), expected 1', got;
  END IF;

  SELECT count(*) INTO got FROM admin_action WHERE kind = 'collections_merged';
  IF got <> 1 THEN
    RAISE EXCEPTION 'the Collection Merges left % action(s), expected 1', got;
  END IF;

  -- A retry of all failed units names no unit; a retry of one names exactly the
  -- unit of its queue.
  SELECT count(*) INTO leftovers
    FROM done_actions d
   WHERE d.label = 'retry all failed fetch work'
     AND (EXISTS (SELECT 1 FROM admin_action_listing_page_work t
                   WHERE t.action_id = d.id)
          OR EXISTS (SELECT 1 FROM admin_action_image_collection_fetch_work t
                      WHERE t.action_id = d.id)
          OR EXISTS (SELECT 1 FROM admin_action_image_download_work t
                      WHERE t.action_id = d.id));
  IF leftovers <> 0 THEN
    RAISE EXCEPTION 'the retry of all failed units named % unit(s), expected none',
      leftovers;
  END IF;

  SELECT r.queue, r.enqueued INTO got_queue, got_count
    FROM done_actions d
    JOIN admin_action_work_retry r ON r.action_id = d.id
   WHERE d.label = 'retry one download';
  IF got_queue IS DISTINCT FROM 'image_download' OR got_count IS DISTINCT FROM 1 THEN
    RAISE EXCEPTION 'the one-download retry recorded queue % and count %',
      got_queue, got_count;
  END IF;

  SELECT t.work_id INTO got
    FROM done_actions d
    JOIN admin_action_image_download_work t ON t.action_id = d.id
   WHERE d.label = 'retry one download';
  IF got IS DISTINCT FROM pg_temp.dw('img-a') THEN
    RAISE EXCEPTION 'the one-download retry named unit %, expected %',
      got, pg_temp.dw('img-a');
  END IF;

  SELECT r.reason INTO got_reason
    FROM done_actions d
    JOIN admin_action_hide_reason r ON r.action_id = d.id
   WHERE d.label = 'hide a Designer with a reason';
  IF got_reason IS DISTINCT FROM 'copyright complaint' THEN
    RAISE EXCEPTION 'the hide recorded reason %, expected copyright complaint',
      got_reason;
  END IF;

  SELECT count(*) INTO leftovers
    FROM done_actions d
    JOIN admin_action_hide_reason r ON r.action_id = d.id
   WHERE d.label = 'hide a Collection';
  IF leftovers <> 0 THEN
    RAISE EXCEPTION 'the reasonless hide recorded % reason(s), expected none',
      leftovers;
  END IF;

  SELECT t.role INTO got_role
    FROM done_actions d
    JOIN admin_action_designer t ON t.action_id = d.id
   WHERE d.label = 'merge two Designers by hand'
     AND t.designer_id = pg_temp.rid('designer:Beta');
  IF got_role IS DISTINCT FROM 'merged' THEN
    RAISE EXCEPTION 'the Designer Merge gave the merged Designer role %',
      got_role;
  END IF;

  SELECT count(*) INTO leftovers
    FROM done_actions d
    JOIN admin_action_designer t ON t.action_id = d.id
   WHERE d.label = 'reject a Merge Candidate'
     AND t.role <> 'subject';
  IF leftovers <> 0 THEN
    RAISE EXCEPTION 'the candidate rejection gave % row(s) another role',
      leftovers;
  END IF;
END
$$;

-- Every new kind is refused when a required target or parameter is missing, and
-- when it carries one too many.

DO $$
DECLARE
  actor bigint := pg_temp.rid('admin');
  source_firstview bigint := pg_temp.rid('source:firstview');
  source_vogue bigint := pg_temp.rid('source:vogue');
  designer_alpha bigint := pg_temp.rid('designer:Alpha');
  designer_beta bigint := pg_temp.rid('designer:Beta');
  designer_gamma bigint := pg_temp.rid('designer:Gamma');
  designer_delta bigint := pg_temp.rid('designer:Delta');
  collection_alpha bigint := pg_temp.cid('Alpha');
  collection_beta bigint := pg_temp.cid('Beta');
  image_collection_a bigint := pg_temp.icid('ic-a');
  image_a bigint := pg_temp.iid('img-a');
  listing_firstview bigint := pg_temp.lpw('https://firstview.test/listing/a');
  fetch_a bigint := pg_temp.fw('ic-a');
  download_a bigint := pg_temp.dw('img-a');
  action text;
BEGIN
  -- failed_work_retried: both the Source and the retry are required, and at most
  -- one unit of the retry's queue and that Source may be named.
  action := format(
    'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
    actor, 'failed_work_retried');
  PERFORM pg_temp.refused_shape(ARRAY[action]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_source (action_id, source_id)'
           ' SELECT max(id), %s FROM admin_action', source_firstview)]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_work_retry (action_id, queue, enqueued)'
           ' SELECT max(id), %L, 1 FROM admin_action', 'listing_page')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_source (action_id, source_id)'
           ' SELECT max(id), %s FROM admin_action', source_firstview),
    format('INSERT INTO admin_action_work_retry (action_id, queue, enqueued)'
           ' SELECT max(id), %L, 1 FROM admin_action', 'listing_page'),
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'subject')]);
  -- a unit of another queue
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_source (action_id, source_id)'
           ' SELECT max(id), %s FROM admin_action', source_firstview),
    format('INSERT INTO admin_action_work_retry (action_id, queue, enqueued)'
           ' SELECT max(id), %L, 1 FROM admin_action', 'listing_page'),
    format('INSERT INTO admin_action_image_download_work (action_id, work_id)'
           ' SELECT max(id), %s FROM admin_action', download_a)]);
  -- a unit of another Source
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_source (action_id, source_id)'
           ' SELECT max(id), %s FROM admin_action', source_vogue),
    format('INSERT INTO admin_action_work_retry (action_id, queue, enqueued)'
           ' SELECT max(id), %L, 1 FROM admin_action', 'listing_page'),
    format('INSERT INTO admin_action_listing_page_work (action_id, work_id)'
           ' SELECT max(id), %s FROM admin_action', listing_firstview)]);
  -- two units
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_source (action_id, source_id)'
           ' SELECT max(id), %s FROM admin_action', source_firstview),
    format('INSERT INTO admin_action_work_retry (action_id, queue, enqueued)'
           ' SELECT max(id), %L, 1 FROM admin_action', 'listing_page'),
    format('INSERT INTO admin_action_listing_page_work (action_id, work_id)'
           ' SELECT max(id), %s FROM admin_action', listing_firstview),
    format('INSERT INTO admin_action_image_download_work (action_id, work_id)'
           ' SELECT max(id), %s FROM admin_action', download_a)]);

  -- record_hidden: exactly one record target, with role subject where the table
  -- has a role, and at most one reason.
  action := format(
    'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
    actor, 'record_hidden');
  PERFORM pg_temp.refused_shape(ARRAY[action]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_hide_reason (action_id, reason)'
           ' SELECT max(id), %L FROM admin_action', 'no target')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'subject'),
    format('INSERT INTO admin_action_collection (action_id, collection_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', collection_alpha, 'subject')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'survivor')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_collection (action_id, collection_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', collection_alpha, 'merged')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_image_collection (action_id, image_collection_id)'
           ' SELECT max(id), %s FROM admin_action', image_collection_a),
    format('INSERT INTO admin_action_image (action_id, image_id)'
           ' SELECT max(id), %s FROM admin_action', image_a)]);

  -- record_unhidden: the same single target and no reason.
  action := format(
    'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
    actor, 'record_unhidden');
  PERFORM pg_temp.refused_shape(ARRAY[action]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'subject'),
    format('INSERT INTO admin_action_hide_reason (action_id, reason)'
           ' SELECT max(id), %L FROM admin_action', 'unhide has no reason')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'subject'),
    format('INSERT INTO admin_action_image (action_id, image_id)'
           ' SELECT max(id), %s FROM admin_action', image_a)]);

  -- merge_candidate_approved: two Designers, one survivor and one merged.
  action := format(
    'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
    actor, 'merge_candidate_approved');
  PERFORM pg_temp.refused_shape(ARRAY[action]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'survivor')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'survivor'),
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_beta, 'survivor')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'survivor'),
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_beta, 'merged'),
    format('INSERT INTO admin_action_source (action_id, source_id)'
           ' SELECT max(id), %s FROM admin_action', source_firstview)]);

  -- designers_merged: the same shape, with no extra target of another kind.
  action := format(
    'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
    actor, 'designers_merged');
  PERFORM pg_temp.refused_shape(ARRAY[action]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'merged')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'survivor'),
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_beta, 'merged'),
    format('INSERT INTO admin_action_collection (action_id, collection_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', collection_alpha, 'survivor')]);

  -- merge_candidate_rejected: two Designers, both subject.
  action := format(
    'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
    actor, 'merge_candidate_rejected');
  PERFORM pg_temp.refused_shape(ARRAY[action]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'subject')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'survivor'),
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_beta, 'subject')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'subject'),
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_beta, 'merged')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_gamma, 'subject'),
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_delta, 'subject'),
    format('INSERT INTO admin_action_source (action_id, source_id)'
           ' SELECT max(id), %s FROM admin_action', source_firstview)]);

  -- collections_merged: two Collections, one survivor and one merged.
  action := format(
    'INSERT INTO admin_action (admin_id, kind) VALUES (%s, %L)',
    actor, 'collections_merged');
  PERFORM pg_temp.refused_shape(ARRAY[action]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_collection (action_id, collection_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', collection_alpha, 'survivor')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_collection (action_id, collection_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', collection_alpha, 'survivor'),
    format('INSERT INTO admin_action_collection (action_id, collection_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', collection_beta, 'survivor')]);
  PERFORM pg_temp.refused_shape(ARRAY[
    action,
    format('INSERT INTO admin_action_collection (action_id, collection_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', collection_alpha, 'survivor'),
    format('INSERT INTO admin_action_collection (action_id, collection_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', collection_beta, 'merged'),
    format('INSERT INTO admin_action_designer (action_id, designer_id, role)'
           ' SELECT max(id), %s, %L FROM admin_action', designer_alpha, 'survivor')]);
END
$$;

-- The audit log is append-only on every table this migration adds.
DO $$
DECLARE
  tbl text;
BEGIN
  FOREACH tbl IN ARRAY ARRAY[
    'admin_action_designer', 'admin_action_collection',
    'admin_action_image_collection', 'admin_action_image',
    'admin_action_listing_page_work', 'admin_action_image_collection_fetch_work',
    'admin_action_image_download_work', 'admin_action_hide_reason',
    'admin_action_work_retry'
  ]::text[] LOOP
    PERFORM pg_temp.refused(
      format('UPDATE %I SET action_id = action_id', tbl),
      '23514', 'admin_action_append_only');
    PERFORM pg_temp.refused(
      format('DELETE FROM %I', tbl),
      '23514', 'admin_action_append_only');
    PERFORM pg_temp.refused(
      format('TRUNCATE %I', tbl),
      '23514', 'admin_action_append_only');
  END LOOP;
END
$$;

-- The nine kinds 0022 added still commit with their own shapes.
SET CONSTRAINTS ALL DEFERRED;

INSERT INTO admin_action (admin_id, kind)
SELECT pg_temp.rid('admin'), k
  FROM unnest(ARRAY[
    'admin_created', 'admin_disabled', 'client_registered',
    'api_key_issued', 'api_key_revoked', 'source_paused', 'source_resumed',
    'storage_budget_set', 'storage_budget_cleared'
  ]::admin_action_kind[]) AS k;

INSERT INTO admin_action_admin (action_id, admin_id)
SELECT a.id, pg_temp.rid('admin')
  FROM admin_action a
 WHERE a.kind IN ('admin_created', 'admin_disabled');

INSERT INTO admin_action_client (action_id, client_id)
SELECT a.id, pg_temp.rid('client')
  FROM admin_action a
 WHERE a.kind = 'client_registered';

INSERT INTO admin_action_api_key (action_id, api_key_id)
SELECT a.id, pg_temp.rid('api_key')
  FROM admin_action a
 WHERE a.kind IN ('api_key_issued', 'api_key_revoked');

INSERT INTO admin_action_source (action_id, source_id)
SELECT a.id, pg_temp.rid('source:firstview')
  FROM admin_action a
 WHERE a.kind IN ('source_paused', 'source_resumed');

INSERT INTO admin_action_storage_budget (action_id, budget)
SELECT a.id, 1000000
  FROM admin_action a
 WHERE a.kind = 'storage_budget_set';

SET CONSTRAINTS ALL IMMEDIATE;

DO $$
DECLARE
  kinds bigint;
  targets bigint;
  params bigint;
BEGIN
  SELECT count(DISTINCT kind) INTO kinds
    FROM admin_action
   WHERE kind IN ('admin_created', 'admin_disabled', 'client_registered',
                  'api_key_issued', 'api_key_revoked', 'source_paused',
                  'source_resumed', 'storage_budget_set',
                  'storage_budget_cleared');
  IF kinds <> 9 THEN
    RAISE EXCEPTION 'only % of the nine 0022 kinds committed, expected 9', kinds;
  END IF;

  SELECT count(*) INTO targets
    FROM admin_action a
   WHERE a.kind = 'storage_budget_cleared'
     AND (EXISTS (SELECT 1 FROM admin_action_admin t WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_client t WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_api_key t WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_source t WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_storage_budget t
                      WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_designer t WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_collection t
                      WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_image_collection t
                      WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_image t WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_listing_page_work t
                      WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_image_collection_fetch_work t
                      WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_image_download_work t
                      WHERE t.action_id = a.id));
  IF targets <> 0 THEN
    RAISE EXCEPTION 'storage_budget_cleared has % target row(s), expected none',
      targets;
  END IF;

  SELECT count(*) INTO params
    FROM admin_action a
   WHERE a.kind = 'storage_budget_cleared'
     AND (EXISTS (SELECT 1 FROM admin_action_hide_reason t
                   WHERE t.action_id = a.id)
          OR EXISTS (SELECT 1 FROM admin_action_work_retry t
                      WHERE t.action_id = a.id));
  IF params <> 0 THEN
    RAISE EXCEPTION 'storage_budget_cleared has % parameter row(s), expected none',
      params;
  END IF;
END
$$;

ROLLBACK;

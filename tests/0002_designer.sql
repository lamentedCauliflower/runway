-- Tests for migration 0002: designers, their Source Links, and Merge.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.
--
-- The Source Link check is deferred to COMMIT. Performed inside a transaction
-- that is rolled back, it would never run, so the tests below run the same
-- deferred events on demand with SET CONSTRAINTS ALL IMMEDIATE and catch the
-- refusal in a subtransaction. The mode goes back to DEFERRED afterwards.

BEGIN;

-- Two Sources, so that a Source's own id and URL can be shown unique within
-- one Source and free to repeat under another.
INSERT INTO source (name) VALUES ('firstview'), ('vogue');

-- The normalised name folds case, surrounding and inner whitespace, and NFC
-- composes an accent; it keeps the accent itself, so "Chloé" and "Chloe" stay
-- different names.
DO $$
BEGIN
  IF normalise_name(E' \tChlo\u00e9  \u00a0 ') IS DISTINCT FROM E'chlo\u00e9' THEN
    RAISE EXCEPTION 'normalise_name did not trim, collapse whitespace and keep the accent: %',
      quote_literal(normalise_name(E' \tChlo\u00e9  \u00a0 '));
  END IF;
  IF normalise_name(E'Chloe\u0301') IS DISTINCT FROM normalise_name(E'Chlo\u00e9') THEN
    RAISE EXCEPTION 'normalise_name did not compose a decomposed accent';
  END IF;
  IF normalise_name(E'Chlo\u00e9') = normalise_name('Chloe') THEN
    RAISE EXCEPTION 'normalise_name folded an accent away';
  END IF;
END
$$;

-- "Chanel" then " CHANEL ", a tab variant and a no-break-space variant all sit
-- on the same normalised name and collide on the unique index.
INSERT INTO designer (name) VALUES ('Chanel');

DO $$
DECLARE
  bad text;
  came_from text;
BEGIN
  FOREACH bad IN ARRAY ARRAY[' CHANEL ', E'CHANEL\t', E'CHANEL\u00a0'] LOOP
    came_from := NULL;
    BEGIN
      INSERT INTO designer (name) VALUES (bad);
      RAISE EXCEPTION 'a second designer named % was accepted', quote_literal(bad);
    EXCEPTION WHEN unique_violation THEN
      GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
    END;
    IF came_from IS DISTINCT FROM 'designer_normalised_name_key' THEN
      RAISE EXCEPTION '% was refused by %, not by designer_normalised_name_key',
        quote_literal(bad), came_from;
    END IF;
  END LOOP;
END
$$;

-- "Chloé" and "Chloe" are different names, but a precomposed and a decomposed
-- "Chloé" are the same one.
INSERT INTO designer (name) VALUES (E'Chlo\u00e9'), ('Chloe');

DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    INSERT INTO designer (name) VALUES (E'Chloe\u0301');
    RAISE EXCEPTION 'a decomposed and a precomposed "Chloé" were accepted as two designers';
  EXCEPTION WHEN unique_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM 'designer_normalised_name_key' THEN
    RAISE EXCEPTION 'the decomposed name was refused by %, not by designer_normalised_name_key', came_from;
  END IF;
END
$$;

-- A designer's name keeps the spelling, case and spacing it was written with.
DO $$
DECLARE
  stored text;
BEGIN
  INSERT INTO designer (name) VALUES ('  Maison   Margiela ')
    RETURNING name INTO stored;
  IF stored IS DISTINCT FROM '  Maison   Margiela ' THEN
    RAISE EXCEPTION 'the designer name was stored as %, not as written', quote_literal(stored);
  END IF;
END
$$;

-- display_name refuses a name that normalises to nothing, and one over 500
-- characters.
DO $$
DECLARE
  bad text;
  came_from text;
BEGIN
  FOREACH bad IN ARRAY ARRAY['', '   ', E'\t', repeat(' ', 3) || E'\u00a0'] LOOP
    came_from := NULL;
    BEGIN
      INSERT INTO designer (name) VALUES (bad);
      RAISE EXCEPTION 'display_name accepted the blank name %', quote_literal(bad);
    EXCEPTION WHEN check_violation THEN
      GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
    END;
    IF came_from IS DISTINCT FROM 'display_name_not_blank' THEN
      RAISE EXCEPTION 'the blank name % was refused by %, not by display_name_not_blank',
        quote_literal(bad), came_from;
    END IF;
  END LOOP;

  came_from := NULL;
  BEGIN
    INSERT INTO designer (name) VALUES (repeat('a', 501));
    RAISE EXCEPTION 'display_name accepted a 501-character name';
  EXCEPTION WHEN check_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM 'display_name_length' THEN
    RAISE EXCEPTION 'the 501-character name was refused by %, not by display_name_length', came_from;
  END IF;
END
$$;

-- The backend's lookup by normalised name is served by an index on the
-- normalised name, not by a scan of every designer. 0013 adds
-- designer_name_trgm_idx on the same expression, so the planner may choose
-- either index.
SET LOCAL enable_seqscan = off;

PREPARE designer_by_normalised_name(text) AS
  SELECT id, name
    FROM designer
   WHERE normalise_name(name) = normalise_name($1)
     AND merged_into_id IS NULL;

DO $$
DECLARE
  plan json;
BEGIN
  EXECUTE 'EXPLAIN (FORMAT JSON) EXECUTE designer_by_normalised_name(''Chanel'')' INTO plan;
  IF plan::text NOT LIKE '%designer_normalised_name_key%'
     AND plan::text NOT LIKE '%designer_name_trgm_idx%' THEN
    RAISE EXCEPTION 'the normalised-name lookup used no index on the normalised name: %', plan::text;
  END IF;
END
$$;

DEALLOCATE designer_by_normalised_name;

-- A designer and a source link, for the link and ref/url tests.
INSERT INTO designer (name) VALUES ('Prada'), ('Miu Miu');
INSERT INTO designer_source_link (designer_id, source_id, name)
  SELECT d.id, s.id, d.name
    FROM designer d, source s
   WHERE d.name IN ('Prada', 'Miu Miu') AND s.name = 'firstview';
INSERT INTO designer_source_link (designer_id, source_id, name)
  SELECT d.id, s.id, d.name
    FROM designer d, source s
   WHERE d.name = 'Miu Miu' AND s.name = 'vogue';

-- A second link for the same Designer and Source is refused.
DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    INSERT INTO designer_source_link (designer_id, source_id, name)
      SELECT d.id, s.id, d.name
        FROM designer d, source s
       WHERE d.name = 'Prada' AND s.name = 'firstview';
    RAISE EXCEPTION 'a second source link for the same designer and source was accepted';
  EXCEPTION WHEN unique_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM 'designer_source_link_pkey' THEN
    RAISE EXCEPTION 'the second link was refused by %, not by designer_source_link_pkey', came_from;
  END IF;
END
$$;

-- A Source's own id names one Designer within that Source: the same id under
-- firstview is refused, and the same id under vogue is accepted.
INSERT INTO designer_source_ref (designer_id, source_id, ref)
  SELECT d.id, s.id, 'prada-1'
    FROM designer d, source s
   WHERE d.name = 'Prada' AND s.name = 'firstview';

DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    INSERT INTO designer_source_ref (designer_id, source_id, ref)
      SELECT d.id, s.id, 'prada-1'
        FROM designer d, source s
       WHERE d.name = 'Miu Miu' AND s.name = 'firstview';
    RAISE EXCEPTION 'the same source id under one source was accepted for two designers';
  EXCEPTION WHEN unique_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM 'designer_source_ref_source_ref_key' THEN
    RAISE EXCEPTION 'the repeated source id was refused by %, not by designer_source_ref_source_ref_key',
      came_from;
  END IF;
END
$$;

INSERT INTO designer_source_ref (designer_id, source_id, ref)
  SELECT d.id, s.id, 'prada-1'
    FROM designer d, source s
   WHERE d.name = 'Miu Miu' AND s.name = 'vogue';

-- A URL is unique within a Source the same way.
INSERT INTO designer_source_url (designer_id, source_id, url)
  SELECT d.id, s.id, 'https://firstview.example/prada-1'
    FROM designer d, source s
   WHERE d.name = 'Prada' AND s.name = 'firstview';

DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    INSERT INTO designer_source_url (designer_id, source_id, url)
      SELECT d.id, s.id, 'https://firstview.example/prada-1'
        FROM designer d, source s
       WHERE d.name = 'Miu Miu' AND s.name = 'firstview';
    RAISE EXCEPTION 'the same source URL under one source was accepted for two designers';
  EXCEPTION WHEN unique_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM 'designer_source_url_source_url_key' THEN
    RAISE EXCEPTION 'the repeated source URL was refused by %, not by designer_source_url_source_url_key',
      came_from;
  END IF;
END
$$;

INSERT INTO designer_source_url (designer_id, source_id, url)
  SELECT d.id, s.id, 'https://firstview.example/prada-1'
    FROM designer d, source s
   WHERE d.name = 'Miu Miu' AND s.name = 'vogue';

-- source_ref is one to 200 non-whitespace characters.
DO $$
DECLARE
  bad text;
  came_from text;
BEGIN
  FOREACH bad IN ARRAY ARRAY['', 'has space', repeat('a', 201)] LOOP
    came_from := NULL;
    BEGIN
      INSERT INTO designer_source_ref (designer_id, source_id, ref)
        SELECT d.id, s.id, bad
          FROM designer d, source s
         WHERE d.name = 'Miu Miu' AND s.name = 'firstview';
      RAISE EXCEPTION 'source_ref accepted %', quote_literal(bad);
    EXCEPTION WHEN check_violation THEN
      GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
    END;
    IF came_from IS DISTINCT FROM 'source_ref_format' THEN
      RAISE EXCEPTION 'the source ref % was refused by %, not by source_ref_format',
        quote_literal(bad), came_from;
    END IF;
  END LOOP;
END
$$;

-- http_url is an http or https URL of at most 2048 characters.
DO $$
DECLARE
  bad text;
  came_from text;
  expected text;
BEGIN
  FOREACH bad IN ARRAY ARRAY['ftp://example.com/x', 'https://' || repeat('a', 2042)] LOOP
    came_from := NULL;
    expected := CASE WHEN bad LIKE 'ftp:%' THEN 'http_url_format' ELSE 'http_url_length' END;
    BEGIN
      INSERT INTO designer_source_url (designer_id, source_id, url)
        SELECT d.id, s.id, bad
          FROM designer d, source s
         WHERE d.name = 'Miu Miu' AND s.name = 'firstview';
      RAISE EXCEPTION 'http_url accepted %', quote_literal(bad);
    EXCEPTION WHEN check_violation THEN
      GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
    END;
    IF came_from IS DISTINCT FROM expected THEN
      RAISE EXCEPTION 'the URL % was refused by %, not by %', quote_literal(bad), came_from, expected;
    END IF;
  END LOOP;
END
$$;

-- Deleting a Source Link takes its Source id and URL with it.
DELETE FROM designer_source_link
 WHERE designer_id = (SELECT id FROM designer WHERE name = 'Miu Miu')
   AND source_id = (SELECT id FROM source WHERE name = 'vogue');

DO $$
BEGIN
  IF EXISTS (
    SELECT 1
      FROM designer_source_ref r
      JOIN designer d ON d.id = r.designer_id
     WHERE d.name = 'Miu Miu'
       AND r.source_id = (SELECT id FROM source WHERE name = 'vogue')
  ) OR EXISTS (
    SELECT 1
      FROM designer_source_url u
      JOIN designer d ON d.id = u.designer_id
     WHERE d.name = 'Miu Miu'
       AND u.source_id = (SELECT id FROM source WHERE name = 'vogue')
  ) THEN
    RAISE EXCEPTION 'deleting a source link did not delete its source id and URL';
  END IF;
END
$$;

-- The deferred "at least one Source Link" triggers are DEFERRABLE INITIALLY
-- DEFERRED.
DO $$
DECLARE
  deferred int;
BEGIN
  SELECT count(*) INTO deferred
    FROM pg_trigger
   WHERE NOT tgisinternal
     AND tgname IN ('designer_source_link_required', 'designer_source_link_required_after_link')
     AND tgdeferrable
     AND tginitdeferred
     AND tgconstraint <> 0;
  IF deferred <> 2 THEN
    RAISE EXCEPTION 'expected both source-link constraint triggers deferrable initially deferred, found %', deferred;
  END IF;
END
$$;

-- A merge into a second designer is accepted, and the merged designer keeps
-- its Source Links.
INSERT INTO designer (name) VALUES ('Saint Laurent'), ('Yves Saint Laurent');
INSERT INTO designer_source_link (designer_id, source_id, name)
  SELECT d.id, s.id, d.name
    FROM designer d, source s
   WHERE d.name IN ('Saint Laurent', 'Yves Saint Laurent') AND s.name = 'firstview';

UPDATE designer AS merged
   SET merged_into_id = survivor.id
  FROM designer AS survivor
 WHERE merged.name = 'Saint Laurent'
   AND survivor.name = 'Yves Saint Laurent';

DO $$
DECLARE
  links int;
BEGIN
  SELECT count(*) INTO links
    FROM designer_source_link l
    JOIN designer d ON d.id = l.designer_id
   WHERE d.name = 'Saint Laurent';
  IF links <> 1 THEN
    RAISE EXCEPTION 'the merged designer kept % of its 1 source links', links;
  END IF;
END
$$;

-- Once a designer is merged, its normalised name is free for a new designer.
INSERT INTO designer (name) VALUES ('  SAINT   LAURENT ');

-- A chain A -> B -> C is accepted.
INSERT INTO designer (name) VALUES ('Chain A'), ('Chain B'), ('Chain C');

UPDATE designer AS a SET merged_into_id = b.id
  FROM designer AS b
 WHERE a.name = 'Chain A' AND b.name = 'Chain B';
UPDATE designer AS b SET merged_into_id = c.id
  FROM designer AS c
 WHERE b.name = 'Chain B' AND c.name = 'Chain C';

DO $$
DECLARE
  merged int;
BEGIN
  SELECT count(*) INTO merged FROM designer WHERE name LIKE 'Chain %' AND merged_into_id IS NOT NULL;
  IF merged <> 2 THEN
    RAISE EXCEPTION 'the chain A -> B -> C left % merged designers, expected 2', merged;
  END IF;
END
$$;

-- An INSERT that already carries the merge pointer is accepted and stored.
INSERT INTO designer (name) VALUES ('Insert Parent');
INSERT INTO designer (name, merged_into_id)
  SELECT 'Insert Child', id FROM designer WHERE name = 'Insert Parent';

DO $$
DECLARE
  merged boolean;
BEGIN
  SELECT d.merged_into_id = p.id INTO merged
    FROM designer d, designer p
   WHERE d.name = 'Insert Child' AND p.name = 'Insert Parent';
  IF merged IS DISTINCT FROM true THEN
    RAISE EXCEPTION 'an INSERT carrying merged_into_id did not record the merge';
  END IF;
END
$$;

-- From here the merge rule is pinned to the trigger: a refused Merge must
-- report no constraint name (GET STACKED DIAGNOSTICS gives '' for it), which is
-- how the trigger's own RAISE reports, while a CHECK names itself. A self-merge
-- would otherwise also trip designer_not_merged_into_itself.

-- A two-record cycle is refused.
INSERT INTO designer (name) VALUES ('Two A'), ('Two B');

UPDATE designer AS a SET merged_into_id = b.id
  FROM designer AS b
 WHERE a.name = 'Two A' AND b.name = 'Two B';

DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    UPDATE designer AS b SET merged_into_id = a.id
      FROM designer AS a
     WHERE b.name = 'Two B' AND a.name = 'Two A';
    RAISE EXCEPTION 'a two-record merge cycle was accepted';
  EXCEPTION WHEN check_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM '' THEN
    RAISE EXCEPTION 'the two-record cycle was refused by %, not by the merge trigger', came_from;
  END IF;
END
$$;

-- A three-record cycle is refused.
INSERT INTO designer (name) VALUES ('Three A'), ('Three B'), ('Three C');

UPDATE designer AS a SET merged_into_id = b.id
  FROM designer AS b
 WHERE a.name = 'Three A' AND b.name = 'Three B';
UPDATE designer AS b SET merged_into_id = c.id
  FROM designer AS c
 WHERE b.name = 'Three B' AND c.name = 'Three C';

DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    UPDATE designer AS c SET merged_into_id = a.id
      FROM designer AS a
     WHERE c.name = 'Three C' AND a.name = 'Three A';
    RAISE EXCEPTION 'a three-record merge cycle was accepted';
  EXCEPTION WHEN check_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM '' THEN
    RAISE EXCEPTION 'the three-record cycle was refused by %, not by the merge trigger', came_from;
  END IF;
END
$$;

-- A self-merge is refused.
INSERT INTO designer (name) VALUES ('Self Merge');

DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    UPDATE designer SET merged_into_id = id WHERE name = 'Self Merge';
    RAISE EXCEPTION 'a self-merge was accepted';
  EXCEPTION WHEN check_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM '' THEN
    RAISE EXCEPTION 'the self-merge was refused by %, not by the merge trigger', came_from;
  END IF;
END
$$;

-- The "at least one Source Link" checks, on rows of their own. Delete the
-- designers above first: they deliberately have no link, and the deferred
-- check fires for every pending designer. Deleting both the links and the
-- designers in single statements leaves no link or merge pointer behind.
DELETE FROM designer_source_link;
-- The stored visibility relation holds a RESTRICT reference to every visible
-- Designer (0031), so clearing the catalogue clears it first.
DELETE FROM visible_designer;
DELETE FROM designer;

-- Moving a Designer's only Source Link to another Designer is refused by the
-- deferred check too, so a Source Link cannot be taken away from its Designer.
-- The two Designers are linked to different Sources, so the move collides with
-- no key. The deferred events of their inserts are run first, so only the move
-- is pending when the check runs, and the move can only be refused by
-- designer_source_link_required_after_link.
DO $$
DECLARE
  came_from text;
BEGIN
  INSERT INTO designer (name) VALUES ('Moved From'), ('Moved To');
  INSERT INTO designer_source_link (designer_id, source_id, name)
    SELECT d.id, s.id, d.name
      FROM designer d, source s
     WHERE d.name = 'Moved From' AND s.name = 'firstview'
    UNION ALL
    SELECT d.id, s.id, d.name
      FROM designer d, source s
     WHERE d.name = 'Moved To' AND s.name = 'vogue';
  SET CONSTRAINTS ALL IMMEDIATE;
  SET CONSTRAINTS ALL DEFERRED;

  BEGIN
    UPDATE designer_source_link
       SET designer_id = (SELECT id FROM designer WHERE name = 'Moved To')
     WHERE designer_id = (SELECT id FROM designer WHERE name = 'Moved From');
    SET CONSTRAINTS ALL IMMEDIATE;
    RAISE EXCEPTION 'moving a designer''s only source link away was accepted';
  EXCEPTION WHEN check_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;

  IF came_from IS DISTINCT FROM '' THEN
    RAISE EXCEPTION 'the moved source link was refused by %, not by a source-link trigger',
      came_from;
  END IF;
  SET CONSTRAINTS ALL DEFERRED;
END
$$;

-- A designer without any Source Link is refused when the deferred check runs.
INSERT INTO designer (name) VALUES ('Unlinked');

DO $$
BEGIN
  BEGIN
    SET CONSTRAINTS ALL IMMEDIATE;
    RAISE EXCEPTION 'a designer without any source link was accepted';
  EXCEPTION WHEN check_violation THEN
    NULL;
  END;
  SET CONSTRAINTS ALL DEFERRED;
END
$$;

-- The same designer, given a Source Link before the check runs, passes: the
-- rule is deferred, so the check reads the state at commit and the link may
-- arrive later in the same transaction. The reverse order is impossible, since
-- the link's foreign key needs its Designer first.
INSERT INTO designer_source_link (designer_id, source_id, name)
  SELECT d.id, s.id, d.name
    FROM designer d, source s
   WHERE d.name = 'Unlinked' AND s.name = 'firstview';

DO $$
BEGIN
  SET CONSTRAINTS ALL IMMEDIATE;
  SET CONSTRAINTS ALL DEFERRED;
END
$$;

-- Deleting the only Source Link leaves the designer without one, and the
-- deferred check refuses that too.
DO $$
BEGIN
  DELETE FROM designer_source_link
   WHERE designer_id = (SELECT id FROM designer WHERE name = 'Unlinked');
  BEGIN
    SET CONSTRAINTS ALL IMMEDIATE;
    RAISE EXCEPTION 'a designer left without any source link was accepted';
  EXCEPTION WHEN check_violation THEN
    NULL;
  END;
  SET CONSTRAINTS ALL DEFERRED;
END
$$;

ROLLBACK;

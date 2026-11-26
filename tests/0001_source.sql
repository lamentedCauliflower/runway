-- Tests for migration 0001: the source table and the source_name domain.
--
-- Each assertion raises an exception when the schema accepts something it must
-- refuse, or refuses something it must accept. psql runs with ON_ERROR_STOP=on,
-- so a raise fails the harness. The file runs in one transaction and rolls it
-- back, so it leaves nothing behind for later files.

BEGIN;

-- A Source is registered once, by name.
INSERT INTO source (name) VALUES ('firstview');

DO $$
DECLARE
  registered text;
  ids smallint[];
BEGIN
  SELECT string_agg(name, ','), array_agg(id) INTO registered, ids FROM source;
  IF registered IS DISTINCT FROM 'firstview' THEN
    RAISE EXCEPTION 'expected the source to read back as firstview, got %', quote_literal(registered);
  END IF;
  IF ids IS DISTINCT FROM ARRAY[1]::smallint[] THEN
    RAISE EXCEPTION 'expected the first source to be given id 1, got %', ids;
  END IF;
END
$$;

-- Every name the domain allows is accepted: lower-case letters, digits, '_'
-- and '-', up to 63 characters.
INSERT INTO source (name) VALUES ('first-view_2');
INSERT INTO source (name) VALUES (repeat('a', 63));

-- Registering the same name twice is refused by the unique key on name.
DO $$
DECLARE
  came_from text;
BEGIN
  BEGIN
    INSERT INTO source (name) VALUES ('firstview');
    RAISE EXCEPTION 'a duplicate source name was accepted';
  EXCEPTION WHEN unique_violation THEN
    GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
  END;
  IF came_from IS DISTINCT FROM 'source_name_key' THEN
    RAISE EXCEPTION 'the duplicate was refused by %, not by the unique key source_name_key', came_from;
  END IF;
END
$$;

-- A name outside the domain is refused, whichever way it is outside.
DO $$
DECLARE
  invalid text[] := ARRAY[
    '',                     -- empty
    'First View',           -- upper-case initial and a space
    'FIRSTVIEW',            -- all upper-case
    '1firstview',           -- does not start with a letter
    '_firstview',           -- does not start with a letter
    'éclair',               -- starts with a letter outside a-z
    'firstview ',           -- trailing space
    repeat('a', 64)         -- one character over the limit
  ];
  bad text;
  came_from text;
BEGIN
  FOREACH bad IN ARRAY invalid LOOP
    came_from := NULL;
    BEGIN
      INSERT INTO source (name) VALUES (bad);
      RAISE EXCEPTION 'the domain accepted the invalid source name %', quote_literal(bad);
    EXCEPTION WHEN check_violation THEN
      GET STACKED DIAGNOSTICS came_from = CONSTRAINT_NAME;
    END;
    IF came_from IS DISTINCT FROM 'source_name_format' THEN
      RAISE EXCEPTION 'the name % was refused by %, not by the domain constraint source_name_format',
        quote_literal(bad), came_from;
    END IF;
  END LOOP;
END
$$;

-- Name is required, and id is always generated.
DO $$
BEGIN
  BEGIN
    INSERT INTO source (name) VALUES (NULL);
    RAISE EXCEPTION 'a source without a name was accepted';
  EXCEPTION WHEN not_null_violation THEN
    NULL;
  END;

  BEGIN
    INSERT INTO source (id, name) VALUES (42, 'given-an-id');
    RAISE EXCEPTION 'a source with a caller-supplied id was accepted';
  EXCEPTION WHEN generated_always THEN
    NULL;
  END;
END
$$;

ROLLBACK;

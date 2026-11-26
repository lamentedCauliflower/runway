-- Migration 0002: Designers, their Source Links, and Merge.
--
-- A Designer is a fashion house or label as a Source names it. The backend
-- finds it again by its normalised name, attaches one Source Link per Source,
-- and may later merge it into another Designer without losing anything.
--
-- Function normalise_name(text) RETURNS text
--   btrim(regexp_replace(lower(normalize($1, NFC) COLLATE pg_c_utf8), '\s+', ' ', 'g'))
--   LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE.
--   NFC makes a precomposed and a decomposed accent one name. pg_c_utf8 makes
--   lower() use Unicode simple case mapping and '\s' follow Unicode whitespace
--   whatever the cluster's locale, so the result is stable across clusters.
--   Every run of whitespace collapses to one space, then the ends are trimmed.
--   Accents are kept: "Chloé" and "Chloe" stay different names.
--
-- Domains
--   display_name  text where normalise_name(VALUE) <> '' and
--                 char_length(VALUE) <= 500.
--   source_ref    text matching ^\S{1,200}$ under pg_c_utf8: one to 200
--                 characters, no whitespace.
--   http_url      text matching ^https?://\S+$ under pg_c_utf8, at most 2048
--                 characters.
--
-- Table designer
--   Domains
--     id             bigint, GENERATED ALWAYS AS IDENTITY: 1 or more, never
--                    supplied by the caller.
--     name           display_name.
--     merged_into_id bigint, a designer.id. NULL means "not merged"; otherwise
--                    the Designer this one was merged into.
--   Candidate keys
--     {id}  PRIMARY KEY (designer_pkey).
--     Among the rows where merged_into_id IS NULL, {name} under
--     normalise_name is a key: the unique expression index
--     designer_normalised_name_key. It is an expression index, not a stored
--     column, because storing the normalised name would add the non-key
--     dependency name -> normalise_name(name).
--   Join dependencies
--     The attributes are {id, name, merged_into_id}, and {id} is a candidate
--     key. A component of a JD that lies inside another adds nothing to the
--     join and can be dropped, so take the components pairwise incomparable;
--     over three attributes that leaves the six binary JDs and two ternaries.
--     A nontrivial binary JD with a component that omits {id} would relate
--     names to ids or merge pointers independently of the rows, and does not
--     hold. Of the six the only one with {id} in both components is
--     *[{id, name}][{id, merged_into_id}], and {id} implies it: id determines
--     the other two attributes, so the join of the two key-bearing projections
--     on {id} is the table itself. Of the two ternaries *[{id}][{name}]
--     [{merged_into_id}] does not hold: π_id × π_name × π_merged_into_id is 8
--     rows for two rows that differ in all three attributes. The other,
--     *[{id, name}][{id, merged_into_id}][{name, merged_into_id}], is implied
--     by {id} too, by the same join on {id}. So no nontrivial JD holds that a
--     key does not imply.
--   Rule
--     merged_into_id references designer.id ON DELETE RESTRICT, and
--     designer_not_merged_into_itself refuses a row merged into itself.
--
-- Table designer_source_link
--   Domains
--     designer_id  bigint, designer.id.
--     source_id    smallint, source.id.
--     name         display_name, the Designer's name as that Source wrote it.
--   Candidate keys
--     {designer_id, source_id}  PRIMARY KEY (designer_source_link_pkey), so a
--                               Designer has at most one link per Source.
--   Join dependencies
--     The attributes are {designer_id, source_id, name} and the only candidate
--     key is {designer_id, source_id}. A component inside another adds nothing
--     to the join and drops out, so the components are pairwise incomparable,
--     and with three attributes that makes every nontrivial JD one of the six
--     binaries or one of the two ternaries *[D][S][N] and *[DS][DN][SN]. Write
--     D, S and N for the three attributes. Each binary splits them into two
--     components of at most two attributes, which share at most one; a binary
--     JD follows from a set of FDs only when X ∩ Y contains a candidate key,
--     which 0001 states as the two components sharing an attribute that
--     determines one of them, and every candidate key here holds two
--     attributes, so no key implies any of the six and each must be refuted:
--       *[DS][N]     two Designers on one Source with different names: π_DS ×
--                    π_N has 4 rows for the 2.
--       *[DS][DN]    one Designer on two Sources with different names: the join
--                    on D gives it each name under both Sources, 4 rows for 2.
--       *[DS][SN]    two Designers on one Source with different names: the join
--                    on S gives each Designer both names, 4 rows for the 2.
--       *[DN][SN]    two Designers on different Sources whose links carry the
--                    same name: the join on N crosses them, 4 rows for the 2.
--       *[D][SN]     two Designers on one Source with different names: π_D ×
--                    π_SN has 4 rows for the 2.
--       *[S][DN]     one Designer on two Sources with different names: π_S ×
--                    π_DN has 4 rows for the 2.
--     Three two-row instances refute all six, and they show that the name
--     depends on the whole key, the pair, and not on either part alone. Of the
--     ternaries, *[D][S][N] implies *[D][SN], one of the six, so it does not
--     hold either. *[DS][DN][SN] holds on the two-row instance that refutes
--     *[DS][DN] (one Designer on two Sources with different names is joined
--     back from its own projections) but not in general: three links, (D1,
--     firstview, 'Chanel'), (D1, vogue, 'Chanel Paris') and (D2, firstview,
--     'Chanel Paris'), give 4 joined rows for the 3. So none of the eight
--     holds, and no nontrivial JD holds that a key does not imply.
--   Rules
--     designer_id references designer.id and source_id references source.id,
--     both ON DELETE RESTRICT.
--
-- Table designer_source_ref
--   Domains
--     designer_id  bigint, designer.id.
--     source_id    smallint, source.id.
--     ref          source_ref, the Source's own id for this Designer.
--   Candidate keys
--     {designer_id, source_id}  PRIMARY KEY (designer_source_ref_pkey): at
--                               most one Source id per Source Link.
--     {source_id, ref}          UNIQUE (designer_source_ref_source_ref_key):
--                               the Source's id names one Designer within that
--                               Source.
--   Join dependencies
--     The attributes are {designer_id, source_id, ref}, with {designer_id,
--     source_id} and {source_id, ref} both candidate keys. As for
--     designer_source_link, a component inside another drops out, so the
--     components are pairwise incomparable and the JDs to check are the six
--     binaries and the ternaries *[D][S][R] and *[DS][DR][SR], with D, S and R
--     for the three attributes. Each binary puts at most one attribute in
--     X ∩ Y, so no candidate key lies there and no key implies any of them, and
--     each must be refuted:
--       *[DS][R]     one Designer with two different Source ids under two
--                    Sources: π_DS × π_R has 4 rows for the 2.
--       *[DS][DR]    that Designer: the join on D gives it each id under both
--                    Sources, 4 rows for the 2.
--       *[DS][SR]    two Designers with different Source ids under one Source:
--                    the join on S gives each Designer both ids, 4 rows for 2.
--       *[DR][SR]    two Designers with the same Source id under different
--                    Sources: the join on R crosses them, 4 rows for the 2.
--       *[D][SR]     those two rows: π_D × π_SR has 4 rows for the 2.
--       *[S][DR]     one Designer with two different Source ids under two
--                    Sources: π_S × π_DR has 4 rows for the 2.
--     "Two different Source ids" is what refutes the first, second and sixth:
--     with one id under both Sources π_R and π_DR have one row and those three
--     hold. Three two-row instances refute all six, so the Source's id is a
--     fact about the Source Link, unique within its Source. *[D][S][R] implies
--     *[D][SR], one of the six, so it does not hold. *[DS][DR][SR] holds on the
--     two-row instance that refutes *[DS][DR] but not in general: three refs,
--     (D1, firstview, 'x'), (D1, vogue, 'y') and (D2, firstview, 'y'), are
--     accepted by both keys and give 4 joined rows for the 3. So no nontrivial
--     JD holds that a key does not imply.
--   Rules
--     (designer_id, source_id) references designer_source_link, ON DELETE
--     CASCADE, so a Source id exists only beside its Source Link.
--
-- Table designer_source_url
--   Same shape as designer_source_ref with url http_url in place of ref:
--   domains designer_id, source_id and url; candidate keys {designer_id,
--   source_id} PRIMARY KEY (designer_source_url_pkey) and {source_id, url}
--   UNIQUE (designer_source_url_source_url_key). The composite foreign key to
--   designer_source_link is likewise ON DELETE CASCADE.
--   Join dependencies
--     As designer_source_ref, with url in place of ref: the six binary JDs and
--     the ternaries *[D][S][U] and *[DS][DU][SU], none implied by a key, and
--     the same witnesses with a URL where the ref was:
--       *[DS][U]     one Designer with two different URLs under two Sources:
--                    π_DS × π_U has 4 rows for the 2.
--       *[DS][DU]    that Designer: the join on D gives it each URL under both
--                    Sources, 4 rows for the 2.
--       *[DS][SU]    two Designers with different URLs under one Source: the
--                    join on S gives each Designer both URLs, 4 rows for 2.
--       *[DU][SU]    two Designers with the same URL under different Sources:
--                    the join on U crosses them, 4 rows for the 2.
--       *[D][SU]     those two rows: π_D × π_SU has 4 rows for the 2.
--       *[S][DU]     one Designer with two different URLs under two Sources:
--                    π_S × π_DU has 4 rows for the 2.
--     "Two different URLs" is what refutes the first, second and sixth: with
--     one URL under both Sources π_U and π_DU have one row and those three
--     hold. Three two-row instances refute all six. *[D][S][U] implies
--     *[D][SU], one of the six, so it does not hold. *[DS][DU][SU] holds on
--     the two-row instance that refutes *[DS][DU] but not in general: three
--     URLs, (D1, firstview, https://a.example/1), (D1, vogue,
--     https://b.example/2) and (D2, firstview, https://b.example/2), are
--     accepted by both keys and give 4 joined rows for the 3. So no nontrivial
--     JD holds that a key does not imply.
--
-- ref and url are independent optional facts, each in its own table, so a
-- Source Link may have one, both or neither and no table needs a null.
-- firstVIEW has neither for a Designer, so its link is a designer_source_link
-- row alone.
--
-- Rules enforced in the database
--   Merge cycles. The trigger designer_refuse_merge_cycle, BEFORE INSERT OR
--   UPDATE OF merged_into_id on designer, calls refuse_merge_cycle and refuses
--   a Merge that makes merged_into_id reach the row itself, a self-merge or
--   any cycle, with SQLSTATE 23514 (check_violation). The function first takes
--   pg_advisory_xact_lock keyed on the table, so concurrent Merges are
--   serialised; it then walks the chain with a recursive query, which in a
--   VOLATILE function takes a fresh snapshot after the lock. Merges must
--   therefore run under READ COMMITTED: under REPEATABLE READ the walk would
--   keep the transaction's older snapshot and could miss a Merge committed
--   while it waited for the lock. The function takes its table from
--   TG_TABLE_SCHEMA and TG_TABLE_NAME, so any later table with id and
--   merged_into_id reuses it.
--   At least one Source Link. The DEFERRABLE INITIALLY DEFERRED constraint
--   triggers designer_source_link_required, AFTER INSERT ON designer, and
--   designer_source_link_required_after_link, AFTER DELETE OR UPDATE ON
--   designer_source_link, refuse at commit a Designer left with no Source
--   Link.

CREATE FUNCTION normalise_name(text) RETURNS text
  LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
  AS $$
    SELECT btrim(regexp_replace(lower(normalize($1, NFC) COLLATE pg_c_utf8), '\s+', ' ', 'g'))
  $$;

CREATE DOMAIN display_name AS text
  CONSTRAINT display_name_not_blank CHECK (normalise_name(VALUE) <> '')
  CONSTRAINT display_name_length CHECK (char_length(VALUE) <= 500);

CREATE DOMAIN source_ref AS text
  CONSTRAINT source_ref_format CHECK (VALUE COLLATE pg_c_utf8 ~ '^\S{1,200}$');

CREATE DOMAIN http_url AS text
  CONSTRAINT http_url_format CHECK (VALUE COLLATE pg_c_utf8 ~ '^https?://\S+$')
  CONSTRAINT http_url_length CHECK (char_length(VALUE) <= 2048);

CREATE TABLE designer (
  id bigint GENERATED ALWAYS AS IDENTITY,
  name display_name NOT NULL,
  merged_into_id bigint,
  CONSTRAINT designer_pkey PRIMARY KEY (id),
  CONSTRAINT designer_merged_into_id_fkey FOREIGN KEY (merged_into_id)
    REFERENCES designer (id) ON DELETE RESTRICT,
  CONSTRAINT designer_not_merged_into_itself CHECK (merged_into_id <> id)
);

CREATE UNIQUE INDEX designer_normalised_name_key
  ON designer (normalise_name(name))
  WHERE merged_into_id IS NULL;

CREATE INDEX designer_merged_into_id_idx
  ON designer (merged_into_id)
  WHERE merged_into_id IS NOT NULL;

CREATE TABLE designer_source_link (
  designer_id bigint NOT NULL,
  source_id smallint NOT NULL,
  name display_name NOT NULL,
  CONSTRAINT designer_source_link_pkey PRIMARY KEY (designer_id, source_id),
  CONSTRAINT designer_source_link_designer_id_fkey FOREIGN KEY (designer_id)
    REFERENCES designer (id) ON DELETE RESTRICT,
  CONSTRAINT designer_source_link_source_id_fkey FOREIGN KEY (source_id)
    REFERENCES source (id) ON DELETE RESTRICT
);

CREATE TABLE designer_source_ref (
  designer_id bigint NOT NULL,
  source_id smallint NOT NULL,
  ref source_ref NOT NULL,
  CONSTRAINT designer_source_ref_pkey PRIMARY KEY (designer_id, source_id),
  CONSTRAINT designer_source_ref_link_fkey FOREIGN KEY (designer_id, source_id)
    REFERENCES designer_source_link (designer_id, source_id) ON DELETE CASCADE,
  CONSTRAINT designer_source_ref_source_ref_key UNIQUE (source_id, ref)
);

CREATE TABLE designer_source_url (
  designer_id bigint NOT NULL,
  source_id smallint NOT NULL,
  url http_url NOT NULL,
  CONSTRAINT designer_source_url_pkey PRIMARY KEY (designer_id, source_id),
  CONSTRAINT designer_source_url_link_fkey FOREIGN KEY (designer_id, source_id)
    REFERENCES designer_source_link (designer_id, source_id) ON DELETE CASCADE,
  CONSTRAINT designer_source_url_source_url_key UNIQUE (source_id, url)
);

CREATE FUNCTION refuse_merge_cycle() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  reaches_self boolean;
BEGIN
  IF NEW.merged_into_id IS NULL THEN
    RETURN NEW;
  END IF;

  -- Serialise Merges of this table, so that two transactions cannot each walk
  -- a chain that does not yet include the other's Merge.
  PERFORM pg_advisory_xact_lock(
    hashtextextended(TG_TABLE_SCHEMA || '.' || TG_TABLE_NAME, 0));

  EXECUTE format(
    'WITH RECURSIVE chain (id) AS (
       SELECT $1::bigint
       UNION
       SELECT v.merged_into_id
         FROM %I.%I AS v
         JOIN chain ON v.id = chain.id
        WHERE v.merged_into_id IS NOT NULL
     )
     SELECT bool_or(id = $2::bigint) FROM chain',
    TG_TABLE_SCHEMA, TG_TABLE_NAME)
  INTO reaches_self
  USING NEW.merged_into_id, NEW.id;

  IF reaches_self THEN
    RAISE EXCEPTION
      'merging % % into % would make merged_into_id reach itself',
      TG_TABLE_NAME, NEW.id, NEW.merged_into_id
      USING ERRCODE = '23514';
  END IF;

  RETURN NEW;
END
$$;

CREATE TRIGGER designer_refuse_merge_cycle
  BEFORE INSERT OR UPDATE OF merged_into_id ON designer
  FOR EACH ROW EXECUTE FUNCTION refuse_merge_cycle();

-- A Designer row is checked when it is inserted, a Source Link row when it is
-- deleted or moved away from its Designer. The check reads the state at commit,
-- so the order within the transaction does not matter: a Designer written
-- before its link still passes.
CREATE FUNCTION designer_source_link_required() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM designer d WHERE d.id = NEW.id)
     AND NOT EXISTS (
       SELECT 1 FROM designer_source_link l WHERE l.designer_id = NEW.id
     ) THEN
    RAISE EXCEPTION 'designer % has no source link', NEW.id
      USING ERRCODE = '23514';
  END IF;
  RETURN NULL;
END
$$;

CREATE FUNCTION designer_source_link_required_after_link() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM designer d WHERE d.id = OLD.designer_id)
     AND NOT EXISTS (
       SELECT 1 FROM designer_source_link l WHERE l.designer_id = OLD.designer_id
     ) THEN
    RAISE EXCEPTION 'designer % has no source link', OLD.designer_id
      USING ERRCODE = '23514';
  END IF;

  IF TG_OP = 'UPDATE'
     AND NEW.designer_id IS DISTINCT FROM OLD.designer_id
     AND EXISTS (SELECT 1 FROM designer d WHERE d.id = NEW.designer_id)
     AND NOT EXISTS (
       SELECT 1 FROM designer_source_link l WHERE l.designer_id = NEW.designer_id
     ) THEN
    RAISE EXCEPTION 'designer % has no source link', NEW.designer_id
      USING ERRCODE = '23514';
  END IF;

  RETURN NULL;
END
$$;

CREATE CONSTRAINT TRIGGER designer_source_link_required
  AFTER INSERT ON designer
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION designer_source_link_required();

CREATE CONSTRAINT TRIGGER designer_source_link_required_after_link
  AFTER DELETE OR UPDATE ON designer_source_link
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION designer_source_link_required_after_link();

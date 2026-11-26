-- Migration 0003: Collections, their City, Source Links, and Merge.
--
-- A Collection is one Designer's presentation for one Season, Category and
-- Gender. A Source names it, and the backend finds it again by that identity
-- among the Collections that are not merged. It may record the City it was
-- shown in, it has at least one Source Link, and it may later be merged into
-- another Collection without losing anything.
--
-- Enums
--   season_term  year_only, cruise, spring_summer, prefall, fall_winter,
--                declared in that order. An enum sorts by declaration, so
--                ORDER BY season_year, season_term is the Crawl Order:
--                chronological, and within a year year only, Cruise, Spring /
--                Summer, Prefall, Fall / Winter. year_only means the Source
--                gave no term for the Season (firstVIEW writes " 2004", about
--                0.4% of its Image Collections). It is a value of the domain,
--                not a null: season_term stays NOT NULL and the identity's
--                unique index is the same as it would be without it.
--   category     ready_to_wear, haute_couture, swim, bridal.
--   gender       women, men.
--
-- Domains
--   season_year  smallint between 1900 and 2100 (season_year_range).
--   place_name   text where VALUE = btrim(VALUE) (place_name_trimmed) and
--                VALUE <> '' (place_name_not_blank).
--
-- Table city
--   Domains
--     id       integer, GENERATED ALWAYS AS IDENTITY: 1 or more, never
--              supplied by the caller.
--     country  place_name.
--     name     place_name.
--   Candidate keys
--     {id}             PRIMARY KEY (city_pkey).
--     {country, name}  UNIQUE (city_country_name_key).
--   Join dependencies
--     The attributes are {id, country, name}. A component of a JD that lies
--     inside another adds nothing to the join and can be dropped, so take the
--     components pairwise incomparable; over three attributes that leaves the
--     six binary JDs and the two ternaries. A binary JD *[X][Y] is implied by
--     a set of FDs only when X ∩ Y contains a candidate key, and the candidate
--     keys are {id} and {country, name}. So of the six only
--     *[{id, country}][{id, name}] is implied, by {id}. Each of the other five
--     must be refuted, and the four rows below refute them, each JD computed
--     as the natural join of its projections read as sets:
--       A = (1, France, Paris),  B = (2, USA, New York),
--       C = (3, France, Lyon),   D = (4, USA, Paris)
--       *[{id}][{country, name}]          A, B: π_id × π_country,name, 4 for 2.
--       *[{id, country}][{country, name}]  A, C: join on country, 4 for 2.
--       *[{id, name}][{country, name}]    A, D: join on name, 4 for 2.
--       *[{id, country}][{name}]          A, C: π_id,country × π_name, 4 for 2.
--       *[{id, name}][{country}]          A, D: π_id,name × π_country, 4 for 2.
--     Of the ternaries, *[{id}][{country}][{name}] is refuted by A and B:
--     π_id × π_country × π_name has 8 rows for the 2. The other,
--     *[{id, country}][{id, name}][{country, name}], holds and is implied by
--     {id}: the chase merges its first two rows, which share id, into one row
--     that {id} determines completely. So no nontrivial JD holds that a key
--     does not imply, and the table is in 5NF.
--
-- Table collection
--   Domains
--     id             bigint, GENERATED ALWAYS AS IDENTITY.
--     designer_id    bigint, designer.id.
--     season_year    season_year.
--     season_term    season_term.
--     category       category.
--     gender         gender.
--     merged_into_id bigint, a collection.id. NULL means "not merged";
--                    otherwise the Collection this one was merged into.
--   Candidate keys
--     {id}  PRIMARY KEY (collection_pkey).
--     Among the rows where merged_into_id IS NULL,
--     {designer_id, season_year, season_term, category, gender} is a key: the
--     partial unique index collection_identity_key. It is partial because a
--     merged Collection may repeat the identity of the one it was merged into,
--     which is how a Merge never violates a key and how a re-crawl of a merged
--     Collection lands on a new row. The identity is a key of that
--     subrelation, not of the table.
--   Join dependencies
--     The attributes are A = {id, designer_id, season_year, season_term,
--     category, gender, merged_into_id}. {id} is the only candidate key, so
--     id -> A is the only FD the keys state. The identity is a key of a
--     subrelation only and cannot imply a JD of the table: the witnesses below
--     are all merged rows, to which it does not apply. A component of a JD that
--     lies inside another drops out, so take the components pairwise
--     incomparable. Write S for the union of the components, so S = A for a JD
--     of the table and S a proper subset of A for an embedded one, and write U
--     for the union of the components that contain id, empty when id is not in
--     S. The chase decides every case at once: the rows of a JD's tableau agree
--     on the attributes their components share, and id -> A equates every row
--     that shares id, so a row becomes fully determined exactly when the
--     id-bearing components cover S, that is when U = S. A nontrivial JD
--     therefore holds exactly when U = S, and every other one fails. The
--     witness puts the values of every id-bearing component on one row, since
--     id can come from only one row, and the values of each other component on
--     a row of its own; every remaining attribute of S takes a valid value
--     different from those, and all the rows are merged, into one survivor or
--     into a second one when merged_into_id is otherwise the only attribute a
--     row differs on, so that repeating an identity is legal. The join then
--     holds the tuple built from the components, which no row is. For two
--     components that is two rows agreeing on X ∩ Y and differing on X \ Y and
--     on Y \ X. Two examples:
--       *[{id, designer_id, season_year, season_term}]
--        [{id, category, gender, merged_into_id}] has U = A and is implied by
--        {id}, which is in both components: every joined tuple agrees on id and
--        so comes from one row.
--       *[{designer_id, season_year, season_term}]
--        [{season_year, season_term, category, gender}], the example the
--        ticket names, has U empty. It is an embedded JD over the five
--        identity attributes S = {designer_id, season_year, season_term,
--        category, gender}, and it does not hold: two unmerged Collections of
--        different Designers in the same Season, with a different Category and
--        Gender, give 4 joined rows for the 2. They are legal because their
--        identities differ, and that is the shape of the witness above.
--     So Designer, Season, Category and Gender are independent facts about one
--     presentation: no JD such as *{(designer, season), (season, category,
--     gender)} holds, because a Designer need not present every Category in
--     every Season. They meet only through the row's id.
--   Rules
--     designer_id references designer.id and merged_into_id references
--     collection.id, both ON DELETE RESTRICT, and
--     collection_not_merged_into_itself refuses a row merged into itself.
--     collection_identity_key serves the identity lookup, and
--     collection_merged_into_id_idx serves the rows that point at a survivor.
--
-- Table collection_city
--   Domains
--     collection_id  bigint, collection.id.
--     city_id        integer, city.id.
--   Candidate keys
--     {collection_id}  PRIMARY KEY (collection_city_pkey): a Collection is
--                      presented in at most one City. A Collection without a
--                      City has no row here, so no column needs a null; this
--                      is the only reason City is a table of its own.
--   Join dependencies
--     The attributes are {collection_id, city_id}, so the only nontrivial JD
--     is *[{collection_id}][{city_id}]. Its components share no attribute, so
--     no candidate key lies in the intersection and it is not implied; it does
--     not hold either: two Collections presented in two different Cities give
--     π_collection_id × π_city_id, 4 rows for the 2.
--   Rules
--     collection_id references collection.id and city_id references city.id,
--     both ON DELETE RESTRICT. collection_city_city_id_idx serves browsing by
--     City.
--
-- Table collection_source_link
--   Domains
--     collection_id  bigint, collection.id.
--     source_id      smallint, source.id.
--   Candidate keys
--     {collection_id, source_id}  PRIMARY KEY (collection_source_link_pkey),
--                                 so a Collection has at most one link per
--                                 Source.
--   Join dependencies
--     The attributes are {collection_id, source_id}, so the only nontrivial JD
--     is *[{collection_id}][{source_id}]. Its components share no attribute,
--     so no key lies in the intersection and it is not implied; it does not
--     hold either: two Links with a different Collection and a different
--     Source give π_collection_id × π_source_id, 4 rows for the 2.
--   Rules
--     collection_id references collection.id and source_id references source.id,
--     both ON DELETE RESTRICT. firstVIEW has no id or URL for a Collection, so
--     its link is this row alone.
--
-- Table collection_source_ref
--   Domains
--     collection_id  bigint, collection.id.
--     source_id      smallint, source.id.
--     ref            source_ref, the Source's own id for this Collection.
--   Candidate keys
--     {collection_id, source_id}  PRIMARY KEY (collection_source_ref_pkey): at
--                                 most one Source id per Source Link.
--     {source_id, ref}            UNIQUE (collection_source_ref_source_ref_key):
--                                 the Source's id names one Collection within
--                                 that Source.
--   Join dependencies
--     Write C, S and R for the three attributes. A component inside another
--     drops out, so the components are pairwise incomparable and the JDs to
--     check are the six binaries and the ternaries *[C][S][R] and
--     *[CS][CR][SR]. Every candidate key holds two attributes, so X ∩ Y of a
--     binary holds at most one and no key lies in it: none of the six is
--     implied, and each is refuted by one of four two-row instances:
--       (C1, S1, 'x'), (C2, S2, 'y')
--         *[CS][R]    π_CS × π_R has 4 rows for the 2.
--         *[C][SR]    π_C × π_SR has 4 rows for the 2.
--         *[S][CR]    π_S × π_CR has 4 rows for the 2.
--       (C1, S1, 'x'), (C1, S2, 'y')
--         *[CS][CR]   the join on C gives the Collection each ref under both
--                     Sources, 4 for the 2.
--       (C1, S1, 'x'), (C2, S1, 'y')
--         *[CS][SR]   the join on S gives each Collection both refs, 4 for 2.
--       (C1, S1, 'x'), (C2, S2, 'x')
--         *[CR][SR]   the join on R crosses them, 4 for the 2.
--     *[C][S][R] implies *[C][SR], one of the six, so it does not hold.
--     *[CS][CR][SR] has an empty intersection and is not implied; it holds on
--     the two-row instance that refutes *[CS][CR] but not in general: three
--     refs, (C1, S1, 'x'), (C1, S2, 'y') and (C2, S1, 'y'), are accepted by
--     both keys and give 4 joined rows for the 3. So no nontrivial JD holds
--     that a key does not imply.
--   Rules
--     collection_id references collection_source_link ON DELETE CASCADE, so a
--     Source id exists only beside its Source Link.
--
-- Table collection_source_url
--   Same shape as collection_source_ref with url http_url in place of ref:
--   domains collection_id, source_id and url; candidate keys {collection_id,
--   source_id} PRIMARY KEY (collection_source_url_pkey) and {source_id, url}
--   UNIQUE (collection_source_url_source_url_key). The composite foreign key to
--   collection_source_link is likewise ON DELETE CASCADE.
--   Join dependencies
--     As collection_source_ref, with U for url and the same six binaries and
--     two ternaries. None of the six is implied, and the same four two-row
--     instances refute them with a URL where the ref was, *[CS][U], *[C][SU]
--     and *[S][CU] by two different URLs; *[C][S][U] implies the refuted
--     *[C][SU]; and *[CS][CU][SU] is refuted by (C1, S1, https://a.example/1),
--     (C1, S2, https://b.example/2) and (C2, S1, https://b.example/2), 4 joined
--     rows for the 3, which both keys accept. So no nontrivial JD holds that a
--     key does not imply.
--
-- ref and url are independent optional facts, each in its own table, so a
-- Collection's Source Link may have one, both or neither and no table needs a
-- null, as for Designers.
--
-- Rules enforced in the database
--   Merge cycles. The trigger collection_refuse_merge_cycle, BEFORE INSERT OR
--   UPDATE OF merged_into_id on collection, calls 0002's generic
--   refuse_merge_cycle and refuses a self-merge or any cycle with SQLSTATE
--   23514 (check_violation), under the advisory lock and the READ COMMITTED
--   requirement that 0002's header states.
--   At least one Source Link. The DEFERRABLE INITIALLY DEFERRED constraint
--   triggers collection_source_link_required, AFTER INSERT ON collection, and
--   collection_source_link_required_after_link, AFTER DELETE OR UPDATE ON
--   collection_source_link, refuse at commit a Collection left with no Source
--   Link, as for Designers.

CREATE TYPE season_term AS ENUM
  ('year_only', 'cruise', 'spring_summer', 'prefall', 'fall_winter');

CREATE TYPE category AS ENUM
  ('ready_to_wear', 'haute_couture', 'swim', 'bridal');

CREATE TYPE gender AS ENUM ('women', 'men');

CREATE DOMAIN season_year AS smallint
  CONSTRAINT season_year_range CHECK (VALUE BETWEEN 1900 AND 2100);

CREATE DOMAIN place_name AS text
  CONSTRAINT place_name_trimmed CHECK (VALUE = btrim(VALUE))
  CONSTRAINT place_name_not_blank CHECK (VALUE <> '');

CREATE TABLE city (
  id integer GENERATED ALWAYS AS IDENTITY,
  country place_name NOT NULL,
  name place_name NOT NULL,
  CONSTRAINT city_pkey PRIMARY KEY (id),
  CONSTRAINT city_country_name_key UNIQUE (country, name)
);

CREATE TABLE collection (
  id bigint GENERATED ALWAYS AS IDENTITY,
  designer_id bigint NOT NULL,
  season_year season_year NOT NULL,
  season_term season_term NOT NULL,
  category category NOT NULL,
  gender gender NOT NULL,
  merged_into_id bigint,
  CONSTRAINT collection_pkey PRIMARY KEY (id),
  CONSTRAINT collection_designer_id_fkey FOREIGN KEY (designer_id)
    REFERENCES designer (id) ON DELETE RESTRICT,
  CONSTRAINT collection_merged_into_id_fkey FOREIGN KEY (merged_into_id)
    REFERENCES collection (id) ON DELETE RESTRICT,
  CONSTRAINT collection_not_merged_into_itself CHECK (merged_into_id <> id)
);

CREATE UNIQUE INDEX collection_identity_key
  ON collection (designer_id, season_year, season_term, category, gender)
  WHERE merged_into_id IS NULL;

CREATE INDEX collection_merged_into_id_idx
  ON collection (merged_into_id)
  WHERE merged_into_id IS NOT NULL;

CREATE TABLE collection_city (
  collection_id bigint NOT NULL,
  city_id integer NOT NULL,
  CONSTRAINT collection_city_pkey PRIMARY KEY (collection_id),
  CONSTRAINT collection_city_collection_id_fkey FOREIGN KEY (collection_id)
    REFERENCES collection (id) ON DELETE RESTRICT,
  CONSTRAINT collection_city_city_id_fkey FOREIGN KEY (city_id)
    REFERENCES city (id) ON DELETE RESTRICT
);

CREATE INDEX collection_city_city_id_idx ON collection_city (city_id);

CREATE TABLE collection_source_link (
  collection_id bigint NOT NULL,
  source_id smallint NOT NULL,
  CONSTRAINT collection_source_link_pkey PRIMARY KEY (collection_id, source_id),
  CONSTRAINT collection_source_link_collection_id_fkey FOREIGN KEY (collection_id)
    REFERENCES collection (id) ON DELETE RESTRICT,
  CONSTRAINT collection_source_link_source_id_fkey FOREIGN KEY (source_id)
    REFERENCES source (id) ON DELETE RESTRICT
);

CREATE TABLE collection_source_ref (
  collection_id bigint NOT NULL,
  source_id smallint NOT NULL,
  ref source_ref NOT NULL,
  CONSTRAINT collection_source_ref_pkey PRIMARY KEY (collection_id, source_id),
  CONSTRAINT collection_source_ref_link_fkey FOREIGN KEY (collection_id, source_id)
    REFERENCES collection_source_link (collection_id, source_id) ON DELETE CASCADE,
  CONSTRAINT collection_source_ref_source_ref_key UNIQUE (source_id, ref)
);

CREATE TABLE collection_source_url (
  collection_id bigint NOT NULL,
  source_id smallint NOT NULL,
  url http_url NOT NULL,
  CONSTRAINT collection_source_url_pkey PRIMARY KEY (collection_id, source_id),
  CONSTRAINT collection_source_url_link_fkey FOREIGN KEY (collection_id, source_id)
    REFERENCES collection_source_link (collection_id, source_id) ON DELETE CASCADE,
  CONSTRAINT collection_source_url_source_url_key UNIQUE (source_id, url)
);

CREATE TRIGGER collection_refuse_merge_cycle
  BEFORE INSERT OR UPDATE OF merged_into_id ON collection
  FOR EACH ROW EXECUTE FUNCTION refuse_merge_cycle();

-- A Collection row is checked when it is inserted, a Source Link row when it
-- is deleted or moved away from its Collection. The check reads the state at
-- commit, so the order within the transaction does not matter: a Collection
-- written before its link still passes, and the link's foreign key makes the
-- reverse order impossible anyway.
CREATE FUNCTION collection_source_link_required() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM collection c WHERE c.id = NEW.id)
     AND NOT EXISTS (
       SELECT 1 FROM collection_source_link l WHERE l.collection_id = NEW.id
     ) THEN
    RAISE EXCEPTION 'collection % has no source link', NEW.id
      USING ERRCODE = '23514';
  END IF;
  RETURN NULL;
END
$$;

CREATE FUNCTION collection_source_link_required_after_link() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM collection c WHERE c.id = OLD.collection_id)
     AND NOT EXISTS (
       SELECT 1 FROM collection_source_link l
        WHERE l.collection_id = OLD.collection_id
     ) THEN
    RAISE EXCEPTION 'collection % has no source link', OLD.collection_id
      USING ERRCODE = '23514';
  END IF;

  IF TG_OP = 'UPDATE'
     AND NEW.collection_id IS DISTINCT FROM OLD.collection_id
     AND EXISTS (SELECT 1 FROM collection c WHERE c.id = NEW.collection_id)
     AND NOT EXISTS (
       SELECT 1 FROM collection_source_link l
        WHERE l.collection_id = NEW.collection_id
     ) THEN
    RAISE EXCEPTION 'collection % has no source link', NEW.collection_id
      USING ERRCODE = '23514';
  END IF;

  RETURN NULL;
END
$$;

CREATE CONSTRAINT TRIGGER collection_source_link_required
  AFTER INSERT ON collection
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION collection_source_link_required();

CREATE CONSTRAINT TRIGGER collection_source_link_required_after_link
  AFTER DELETE OR UPDATE ON collection_source_link
  DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION collection_source_link_required_after_link();

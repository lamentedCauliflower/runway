-- Migration 0012: Hidden records, and the visibility the Catalogue API reads.
--
-- An Admin marks a Designer, a Collection, an Image Collection or an Image
-- Hidden. The record stays in the catalogue, and the Catalogue API withholds it
-- together with everything under it. A Hidden row records who hid the record
-- and when, and a reason of its own records why. Nothing is deleted: unhiding
-- deletes the Hidden row, and the reason goes with it. The backend decides
-- whether a record may be read with one of the four functions below, each a few
-- index lookups.
--
-- Hidden is read through Merge pointers, because Discovery and the backend
-- resolve Merge chains of any length: a Collection's designer_id may name a
-- merged Designer and an Image Collection's collection_id a merged Collection
-- (docs/research/api-and-admin.md, section 7). Hiding a surviving Designer
-- therefore hides the Collections of every Designer merged into it. The
-- database keeps Hidden rows off merged records and keeps Merges off Hidden
-- ones, so a Hidden row sits only on a record whose merged_into_id IS NULL, and
-- a Merge never folds a Hidden record into a visible one or the reverse.
--
-- Domain
--   hide_reason  text where btrim(VALUE) <> '' (hide_reason_not_blank) and
--                char_length(VALUE) <= 2000 (hide_reason_length). Blank means
--                no reason: a hide without one has no reason row, so a reason
--                is never an empty or whitespace string.
--
-- Tables
--   For each record type R in {designer, collection, image_collection, image},
--   this migration creates two tables, R_hidden and R_hidden_reason:
--
--     designer_hidden           designer_hidden_reason
--     collection_hidden         collection_hidden_reason
--     image_collection_hidden   image_collection_hidden_reason
--     image_hidden              image_hidden_reason
--
--   R_hidden's R_id is R's own id, bigint: designer_id, collection_id,
--   image_collection_id and image_id, each referencing R (id). Its hidden_by is
--   admin.id, and its hidden_at is the timestamptz the Admin hid the record.
--
-- Table R_hidden
--   Domains
--     R_id       bigint, R.id: the record the row hides.
--     hidden_by  bigint, admin.id: the Admin who hid it.
--     hidden_at  timestamptz, default now(): when they did.
--     All three are NOT NULL.
--   Candidate keys
--     {R_id}  PRIMARY KEY (R_hidden_pkey). At most one Hidden row per record,
--             so hiding a record twice raises unique_violation. No row here
--             means the record itself is not Hidden: absence is the "not", as
--             the absence of an image_collection_check row is "never checked",
--             and unhiding deletes the row.
--   Join dependencies
--     The attributes are A = {R_id, hidden_by, hidden_at}, and {R_id} is the
--     only candidate key, so R_id -> A is the only FD the key states. Write I,
--     H and T for the three attributes. A component of a JD that lies inside
--     another adds nothing to the join and can be dropped, so take the
--     components pairwise incomparable; over three attributes that leaves the
--     six binary JDs and the two ternaries. A binary JD *[X][Y] follows from a
--     set of FDs only when X ∩ Y contains a candidate key, so of the six only
--     *[I, H][I, T] is implied, by {I}, and the other five are refuted:
--       *[I][H, T]     two records hidden by different Admins at different
--                      times: π_I × π_HT has 4 rows for the 2.
--       *[H][I, T]     the same two rows: π_H × π_IT has 4 rows for the 2.
--       *[T][I, H]     the same two rows: π_T × π_IH has 4 rows for the 2.
--       *[I, H][H, T]  two records hidden by one Admin at different times: the
--                      join on hidden_by gives each record both times, 4 rows
--                      for the 2, and the rows differ on the other attributes
--                      because their records do.
--       *[I, T][H, T]  two records hidden by different Admins at one time: the
--                      join on hidden_at crosses them, 4 rows for the 2.
--     *[I, H][I, T] holds: the join on I is the table itself, because I
--     determines the other two attributes. Of the ternaries,
--     *[I][H][T] implies the refuted *[I][H, T], so it does not hold either, and
--     *[I, H][I, T][H, T] is implied by {I}, whose attribute I lies in the
--     first two components. So a nontrivial JD holds exactly when one of its
--     components contains {R_id}, and no JD holds that the key does not imply:
--     who hid a record and when are facts about the one row, and neither
--     determines the other.
--   Rules
--     R_id references R (id) ON DELETE RESTRICT: a Hidden record cannot be
--     deleted, so a Hidden row never names a record that is gone. hidden_by
--     references admin (id) ON DELETE RESTRICT, as every foreign key of this
--     migration is except the reason's; an Admin is never deleted in any case
--     (0008). The primary key is the only index the visibility functions need,
--     because each Hidden row is read by its R_id.
--
-- Table R_hidden_reason
--   Domains
--     R_id    bigint, R_hidden.R_id: the hide the reason belongs to.
--     reason  hide_reason.
--   Candidate keys
--     {R_id}  PRIMARY KEY (R_hidden_reason_pkey): at most one reason per hide.
--             A hide with no reason has no row here, so no column needs a
--             null, as 0002's designer_source_ref holds a Source id without
--             one.
--   Join dependencies
--     The attributes are {R_id, reason}, so the only nontrivial JD is
--     *[R_id][reason]. Its components share no attribute, so no candidate key
--     lies in their intersection and it is not implied; it does not hold
--     either: two hides with different reasons give π_R_id × π_reason, 4 rows
--     for the 2.
--   Rules
--     R_id references R_hidden (R_id) ON DELETE CASCADE, so unhiding removes
--     the reason with the hide: deleting the R_hidden row is the whole of
--     unhiding, and a reason exists only beside its hide.
--
-- Rules enforced in the database
--   hidden_not_merged. A Merged record is never Hidden: the record it was
--   merged into, ultimately the survivor of its chain, is the one to hide. The
--   BEFORE INSERT triggers designer_hidden_not_merged and
--   collection_hidden_not_merged call refuse_hidden_merged and refuse a Hidden
--   row for a Designer or Collection whose merged_into_id IS NOT NULL, with
--   SQLSTATE 23514 (check_violation) and CONSTRAINT = 'hidden_not_merged'. An
--   Image Collection and an Image have no merged state, so they need no such
--   rule.
--   merge_not_hidden. A Merge never touches a Hidden record, in either
--   direction: the BEFORE INSERT OR UPDATE OF merged_into_id triggers
--   designer_merge_not_hidden and collection_merge_not_hidden call
--   refuse_merge_hidden and refuse a Merge when either the record or the one it
--   is merged into is not visible by the functions below. For a Collection that
--   includes its Designer, so a Collection under a Hidden Designer is refused,
--   as is one merged into such a Collection. The refusal is SQLSTATE 23514 with
--   CONSTRAINT = 'merge_not_hidden'. On UPDATE the record itself is read
--   through its visibility function, and so through the chain it belongs to
--   now, so re-pointing a record that is Hidden under its current survivor is
--   refused too. On INSERT the row is not there yet and a fresh id holds no
--   Hidden row, so what is above the new row is checked instead: its Designer
--   for a Collection, and nothing for a Designer, which has none.
--   The lock. Both rules take one transaction-level advisory lock before they
--   check, pg_advisory_xact_lock(hashtextextended('runway.merge_or_hide', 0)),
--   so a Hide and a Merge cannot pass their checks concurrently: the second
--   waits, and the check it then makes sees the first's commit. The check reads
--   the catalogue with a query, so these rules, like 0002's
--   refuse_merge_cycle, must run under READ COMMITTED: under REPEATABLE READ the
--   walk keeps the transaction's older snapshot and could miss a Hide or a Merge
--   committed while it waited for the lock.
--   The trigger names sort before 0002's and 0003's *_refuse_merge_cycle, which
--   fire in name order, so a Merge that both rules refuse reports
--   merge_not_hidden. Both rules take the same lock before their walk, so a Hide
--   and a Merge, or two Merges, cannot deadlock each other.
--
-- Visibility
--   Four functions decide what the Catalogue API may read. Each is LANGUAGE sql
--   STABLE and returns boolean, and each returns false for an id that names no
--   record, so unknown and Hidden are alike to the API. Each follows
--   merged_into_id from the record to the survivor of its chain: 0002's and
--   0003's cycle rules refuse a cycle, so the walk ends, and the UNION in the
--   recursive query keeps it finite even on one.
--   designer_visible(id): true when the id names a Designer and no Designer in
--   its chain, itself included, has a designer_hidden row.
--   collection_visible(id): true when the id names a Collection, no Collection
--   in its chain has a collection_hidden row, and the Designer of every
--   Collection in that chain is designer_visible.
--   image_collection_visible(id): true when the id names an Image Collection
--   with no image_collection_hidden row whose Collection is
--   collection_visible.
--   image_visible(id): true when the id names an Image with no image_hidden row
--   whose Image Collection, found by its (source_id, image_collection_ref), is
--   image_collection_visible.
--   Cost. Each call is a few index lookups whatever the size of the catalogue:
--   a Hidden table's primary key; image_collection_source_ref_key to find an
--   Image's Image Collection; and the primary keys of the records of a Merge
--   chain, one lookup per link, and a handful of links in practice. No
--   visibility call scans a table, so a list of records pays one such lookup
--   per record and nothing more.

CREATE DOMAIN hide_reason AS text
  CONSTRAINT hide_reason_not_blank CHECK (btrim(VALUE) <> '')
  CONSTRAINT hide_reason_length CHECK (char_length(VALUE) <= 2000);

CREATE TABLE designer_hidden (
  designer_id bigint NOT NULL,
  hidden_by bigint NOT NULL,
  hidden_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT designer_hidden_pkey PRIMARY KEY (designer_id),
  CONSTRAINT designer_hidden_designer_id_fkey FOREIGN KEY (designer_id)
    REFERENCES designer (id) ON DELETE RESTRICT,
  CONSTRAINT designer_hidden_hidden_by_fkey FOREIGN KEY (hidden_by)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE TABLE designer_hidden_reason (
  designer_id bigint NOT NULL,
  reason hide_reason NOT NULL,
  CONSTRAINT designer_hidden_reason_pkey PRIMARY KEY (designer_id),
  CONSTRAINT designer_hidden_reason_designer_id_fkey FOREIGN KEY (designer_id)
    REFERENCES designer_hidden (designer_id) ON DELETE CASCADE
);

CREATE TABLE collection_hidden (
  collection_id bigint NOT NULL,
  hidden_by bigint NOT NULL,
  hidden_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT collection_hidden_pkey PRIMARY KEY (collection_id),
  CONSTRAINT collection_hidden_collection_id_fkey FOREIGN KEY (collection_id)
    REFERENCES collection (id) ON DELETE RESTRICT,
  CONSTRAINT collection_hidden_hidden_by_fkey FOREIGN KEY (hidden_by)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE TABLE collection_hidden_reason (
  collection_id bigint NOT NULL,
  reason hide_reason NOT NULL,
  CONSTRAINT collection_hidden_reason_pkey PRIMARY KEY (collection_id),
  CONSTRAINT collection_hidden_reason_collection_id_fkey FOREIGN KEY (collection_id)
    REFERENCES collection_hidden (collection_id) ON DELETE CASCADE
);

CREATE TABLE image_collection_hidden (
  image_collection_id bigint NOT NULL,
  hidden_by bigint NOT NULL,
  hidden_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT image_collection_hidden_pkey PRIMARY KEY (image_collection_id),
  CONSTRAINT image_collection_hidden_image_collection_id_fkey FOREIGN KEY (image_collection_id)
    REFERENCES image_collection (id) ON DELETE RESTRICT,
  CONSTRAINT image_collection_hidden_hidden_by_fkey FOREIGN KEY (hidden_by)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE TABLE image_collection_hidden_reason (
  image_collection_id bigint NOT NULL,
  reason hide_reason NOT NULL,
  CONSTRAINT image_collection_hidden_reason_pkey PRIMARY KEY (image_collection_id),
  CONSTRAINT image_collection_hidden_reason_image_collection_id_fkey
    FOREIGN KEY (image_collection_id)
    REFERENCES image_collection_hidden (image_collection_id) ON DELETE CASCADE
);

CREATE TABLE image_hidden (
  image_id bigint NOT NULL,
  hidden_by bigint NOT NULL,
  hidden_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT image_hidden_pkey PRIMARY KEY (image_id),
  CONSTRAINT image_hidden_image_id_fkey FOREIGN KEY (image_id)
    REFERENCES image (id) ON DELETE RESTRICT,
  CONSTRAINT image_hidden_hidden_by_fkey FOREIGN KEY (hidden_by)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE TABLE image_hidden_reason (
  image_id bigint NOT NULL,
  reason hide_reason NOT NULL,
  CONSTRAINT image_hidden_reason_pkey PRIMARY KEY (image_id),
  CONSTRAINT image_hidden_reason_image_id_fkey FOREIGN KEY (image_id)
    REFERENCES image_hidden (image_id) ON DELETE CASCADE
);

-- A Designer is visible when it exists and no Designer in its Merge chain is
-- Hidden. The chain is followed from the Designer towards its survivor.
CREATE FUNCTION designer_visible(designer_id bigint) RETURNS boolean
  LANGUAGE sql STABLE
AS $$
  WITH RECURSIVE chain (id, merged_into_id) AS (
    SELECT d.id, d.merged_into_id
      FROM designer d
     WHERE d.id = $1
    UNION
    SELECT d.id, d.merged_into_id
      FROM designer d
      JOIN chain ON d.id = chain.merged_into_id
  )
  SELECT EXISTS (SELECT 1 FROM chain)
     AND NOT EXISTS (
       SELECT 1
         FROM chain
         JOIN designer_hidden h ON h.designer_id = chain.id
     )
$$;

-- A Collection is visible when it exists, no Collection in its Merge chain is
-- Hidden, and the Designer of every Collection in that chain is visible. So a
-- Collection of a merged Designer is hidden with the Designer it was merged
-- into, and so is one of a Designer whose survivor is Hidden.
CREATE FUNCTION collection_visible(collection_id bigint) RETURNS boolean
  LANGUAGE sql STABLE
AS $$
  WITH RECURSIVE chain (id, merged_into_id, designer_id) AS (
    SELECT c.id, c.merged_into_id, c.designer_id
      FROM collection c
     WHERE c.id = $1
    UNION
    SELECT c.id, c.merged_into_id, c.designer_id
      FROM collection c
      JOIN chain ON c.id = chain.merged_into_id
  )
  SELECT EXISTS (SELECT 1 FROM chain)
     AND NOT EXISTS (
       SELECT 1
         FROM chain
         JOIN collection_hidden h ON h.collection_id = chain.id
     )
     AND NOT EXISTS (
       SELECT 1
         FROM chain
        WHERE NOT designer_visible(chain.designer_id)
     )
$$;

-- An Image Collection is visible when it exists, it is not Hidden itself, and
-- its Collection is visible. An Image Collection has no merged state, so its
-- identity is its own id.
CREATE FUNCTION image_collection_visible(image_collection_id bigint) RETURNS boolean
  LANGUAGE sql STABLE
AS $$
  SELECT EXISTS (
           SELECT 1 FROM image_collection ic WHERE ic.id = $1
         )
     AND NOT EXISTS (
           SELECT 1
             FROM image_collection_hidden h
            WHERE h.image_collection_id = $1
         )
     AND collection_visible((
           SELECT ic.collection_id
             FROM image_collection ic
            WHERE ic.id = $1
         ))
$$;

-- An Image is visible when it exists, it is not Hidden itself, and its Image
-- Collection is visible. The Image Collection is found by the Image's own
-- (source_id, image_collection_ref), which is image_collection's
-- image_collection_source_ref_key, as 0005's foreign key names it.
CREATE FUNCTION image_visible(image_id bigint) RETURNS boolean
  LANGUAGE sql STABLE
AS $$
  SELECT EXISTS (
           SELECT 1 FROM image i WHERE i.id = $1
         )
     AND NOT EXISTS (
           SELECT 1 FROM image_hidden h WHERE h.image_id = $1
         )
     AND image_collection_visible((
           SELECT ic.id
             FROM image i
             JOIN image_collection ic
               ON ic.source_id = i.source_id
              AND ic.ref = i.image_collection_ref
            WHERE i.id = $1
         ))
$$;

-- Hiding a merged Designer or Collection is refused: the record it was merged
-- into is the one to hide. The target table is the Hidden table's name without
-- _hidden, and the new row's column is that name and _id.
CREATE FUNCTION refuse_hidden_merged() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  -- designer_hidden names the designer it hides through designer_id.
  target_table text := left(TG_TABLE_NAME, -length('_hidden'));
  target_id bigint;
  merged boolean;
BEGIN
  target_id := (to_jsonb(NEW) ->> (target_table || '_id'))::bigint;

  -- A Hide and a Merge of the same record cannot both pass their checks.
  PERFORM pg_advisory_xact_lock(
    hashtextextended('runway.merge_or_hide', 0));

  EXECUTE format('SELECT merged_into_id IS NOT NULL FROM %I WHERE id = $1',
                 target_table)
  INTO merged
  USING target_id;

  IF merged THEN
    RAISE EXCEPTION '% % is merged into another record, so it is that one '
                    'which is hidden', target_table, target_id
      USING ERRCODE = '23514', CONSTRAINT = 'hidden_not_merged';
  END IF;

  RETURN NEW;
END
$$;

CREATE TRIGGER designer_hidden_not_merged
  BEFORE INSERT ON designer_hidden
  FOR EACH ROW EXECUTE FUNCTION refuse_hidden_merged();

CREATE TRIGGER collection_hidden_not_merged
  BEFORE INSERT ON collection_hidden
  FOR EACH ROW EXECUTE FUNCTION refuse_hidden_merged();

-- A Merge of a Hidden record, or into one, is refused, and so is a Collection
-- Merge under a Hidden Designer. The visibility function is the target table's
-- own: designer_visible for designer, collection_visible for collection.
CREATE FUNCTION refuse_merge_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  target_visible boolean;
  record_visible boolean;
BEGIN
  IF NEW.merged_into_id IS NULL THEN
    RETURN NEW;
  END IF;

  -- A Hide and a Merge of the same record cannot both pass their checks.
  PERFORM pg_advisory_xact_lock(
    hashtextextended('runway.merge_or_hide', 0));

  -- The record it is merged into, read through the visibility function so that
  -- a Hidden survivor, or one under a Hidden record, is refused.
  EXECUTE format('SELECT %I($1)', TG_TABLE_NAME || '_visible')
  INTO target_visible
  USING NEW.merged_into_id;

  -- The record itself: an existing row through its visibility function, and so
  -- through the chain it belongs to now; a row being inserted, which has no
  -- row yet and a fresh id with no Hidden row, through what is above it.
  IF TG_OP = 'UPDATE' THEN
    EXECUTE format('SELECT %I($1)', TG_TABLE_NAME || '_visible')
    INTO record_visible
    USING NEW.id;
  ELSIF TG_TABLE_NAME = 'collection' THEN
    record_visible := designer_visible(NEW.designer_id);
  ELSE
    record_visible := true;
  END IF;

  IF NOT (target_visible AND record_visible) THEN
    RAISE EXCEPTION
      'merging % % into % is refused: a Hidden record is never merged',
      TG_TABLE_NAME, NEW.id, NEW.merged_into_id
      USING ERRCODE = '23514', CONSTRAINT = 'merge_not_hidden';
  END IF;

  RETURN NEW;
END
$$;

CREATE TRIGGER designer_merge_not_hidden
  BEFORE INSERT OR UPDATE OF merged_into_id ON designer
  FOR EACH ROW EXECUTE FUNCTION refuse_merge_hidden();

CREATE TRIGGER collection_merge_not_hidden
  BEFORE INSERT OR UPDATE OF merged_into_id ON collection
  FOR EACH ROW EXECUTE FUNCTION refuse_merge_hidden();

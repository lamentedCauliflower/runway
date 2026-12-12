-- Migration 0028: a Collection's Cover, stored and kept current by triggers.
--
-- The Catalogue API lists Collections as pictures, so each row of a page needs
-- the Image that stands for its Collection: the Cover (GLOSSARY.md). This
-- migration states the rule once, in image_servable and collection_cover_rule,
-- and stores its result in collection_cover: one row per visible Collection
-- that has a Cover. The Catalogue API then reads a page's Covers as primary-key
-- lookups instead of walking 100 Collections' Images.
--
-- Why stored. The Cover was first built computed when read, as #228 asked, and
-- measured on a generated catalogue of 36,000 Collections and 1,260,000 Images:
-- a Collections page of 101 rows with collection_cover(p.id) took 126.9 ms
-- against 112.2 ms for today's newest-first Images feed page, which fails the
-- ticket's measurement gate. The Operator chose the stored relation on #228, so
-- the rule is computed when a row that determines it changes, in the same
-- transaction, and read when the Catalogue API asks. The measurement of this
-- form is on #226.
--
-- The rule is not stated twice. The triggers below, whatever changed, call
-- refresh_collection_cover, which calls collection_cover_rule, so a Hide,
-- Unhide, Merge or a new Image changes a Cover in the transaction that makes
-- the change, and no rebuild step exists. collection_cover_rule is the only
-- statement of the order; the table only holds its result.
--
-- image_servable(image_id bigint) -> boolean
--   True when 0012's image_visible(image_id) holds and the Image has both a
--   full and a thumbnail Rendition. It is the database's only statement of
--   "visible with both Renditions"; storage/src/catalogue.rs wrote the two
--   Rendition checks inline, and the Catalogue API's later Cover reads call
--   this function instead.
--
--   The two Rendition checks come before image_visible, in a CASE so that the
--   order is guaranteed. Each is one rendition_pkey probe, while image_visible
--   walks the Image's Image Collection, Collection and Designer Merge chains
--   and costs about 0.24 ms per call (research on #226). An Image that is
--   missing a Rendition, which is most Images before the Worker has downloaded
--   and resized them, therefore pays for the two primary-key probes and nothing
--   more. It returns false, not NULL, for an unknown or NULL id: no Rendition
--   exists for it, and image_visible likewise returns false for an id that
--   names no record.
--
-- Table collection_cover
--   Domains
--     collection_id  bigint, collection.id: the Collection the row is the
--                    Cover of.
--     image_id       bigint, image.id: the Image that is its Cover.
--     Both are NOT NULL.
--   Candidate keys
--     {collection_id} PRIMARY KEY (collection_cover_pkey): at most one Cover
--     per Collection. {image_id} is not a key: a survivor and every Collection
--     merged into it share the same Cover, so one Image names many rows.
--   Join dependencies
--     The attributes are A = {collection_id, image_id}, so the only nontrivial
--     JD is *[{collection_id}][{image_id}]. Its components do not intersect, so
--     no candidate key lies in their intersection and it is not implied; it
--     does not hold either: the rows (C1, I1) and (C2, I2), two Collections
--     with different Covers, give π_collection_id × π_image_id 4 rows for the
--     2. So no nontrivial JD holds that the key does not imply, and the table is
--     in 5NF.
--   Domain-key normal form
--     The table adds no constraint of its own beyond its two domains and the
--     key above: a Cover is a fact about one Collection and one Image, and
--     nothing else about either determines it. So it is in DKNF.
--   Rules
--     collection_id references collection (id) ON DELETE RESTRICT and image_id
--     references image (id) ON DELETE RESTRICT, as the catalogue's other
--     references do: nothing in the catalogue is deleted, and a Cover row
--     cannot outlive the record it names. collection_cover_image_id_idx serves
--     image_is_cover, the two foreign keys' checks, and a hypothetical delete
--     of an Image that is a Cover.
--
--     A row exists exactly when the Collection is visible by 0012's
--     collection_visible and collection_cover_rule(collection_id) is not NULL,
--     and then its image_id is that function's value. So a Collection that is
--     Hidden, under a Hidden Designer, merged into such a Collection, or has no
--     servable Image has no row. This is enforced by the triggers below, not by
--     a declarative constraint: the schema has no way to state "this table is
--     the result of that function". The triggers are the only writers.
--
-- collection_cover(collection_id bigint) -> bigint
--   The id of the Collection's Cover Image, or NULL, read as one
--   collection_cover_pkey lookup. A merged id resolves to the survivor of its
--   Merge chain, as the Catalogue API resolves merged ids everywhere, because
--   every visible Collection in a merged tree has a row with the tree's Cover.
--   It returns NULL for an unknown id, for a Collection with no candidate, and
--   for a Collection that isn't visible: Hidden, under a Hidden Designer, or
--   merged into such. LANGUAGE sql STABLE, as image_servable is, so it may be
--   called repeatedly within one statement and the planner may inline it.
--
-- collection_cover_rule(collection_id bigint) -> bigint
--   The rule, computed when the rows that determine it change. A merged id
--   resolves to the survivor of its Merge chain. The candidates are the Images
--   of the Image Collections of the survivor and of every Collection merged
--   into it, at any depth, for which image_servable holds. Unlisted Images
--   count, because the Catalogue API serves them; `listed` is not part of
--   "visible" (0005's header).
--
--   The Cover is the first candidate in the order
--
--     (ic.kind <> 'runway', ic.id, i.position, i.id)
--
--   ascending. That is: the lowest-id runway Image Collection that has a
--   candidate, its first candidate by position, with the lowest Image id
--   breaking a tie; when no runway Image Collection has a candidate, the same
--   order applies over the Image Collections of every kind. The position tie is
--   real because an unlisted Image may keep a position a listed Image also
--   holds (0005's image_listed_position_excl is partial on listed).
--
--   It returns NULL for an unknown id, for a Collection with no candidate, and
--   for a Collection that isn't visible: Hidden, under a Hidden Designer, or
--   merged into such. The visibility gate is 0012's collection_visible($1), so
--   the rule is not restated here. It is checked once, in the seed of the
--   survivor walk, and an invisible Collection therefore reads no Image
--   Collection and no Image.
--
--   The walk. The input id's Merge chain is followed to its survivor, then the
--   survivor and every Collection merged into it are read back down through
--   collection_merged_into_id_idx (0003). Each such Collection's Image
--   Collections are read through image_collection_collection_id_idx (0004),
--   and within each Image Collection its Images are walked in position order
--   through image_image_collection_position_idx (0005), stopping at the first
--   image_servable one (a LATERAL ORDER BY … LIMIT 1). The outer sort covers
--   only the Collection's handful of Image Collections, never its Image set:
--   the first candidate of an Image Collection is its lowest-position one, so
--   the order over Image Collections and that per-Image-Collection first
--   candidate is the Cover order above.
--
--   Cost. One call is the Merge-chain walk, one primary-key lookup per link (a
--   handful in practice); one collection_merged_into_id_idx probe per merged
--   Collection; one image_collection_collection_id_idx probe per Image
--   Collection; and, for each Image Collection in Cover order until one has a
--   candidate, image_image_collection_position_idx probes in position order
--   plus one image_servable call per Image it reaches. A Collection with a
--   runway Image Collection whose first Image is servable pays one
--   image_servable call; only a Collection with no servable Image walks every
--   Image of every Image Collection. No step scans or sorts the catalogue.
--
-- collection_survivor(collection_id bigint) -> bigint
--   The survivor of the id's Merge chain, or NULL for an unknown id. It is the
--   walk collection_cover_rule makes, in the one place the maintenance needs it
--   on its own, so that a refresh of a merged id refreshes the tree it belongs
--   to.
--
-- collection_merged_tree(survivor_id bigint) -> setof bigint
--   The survivor and every Collection merged into it at any depth, read
--   through collection_merged_into_id_idx (0003). Its argument must be a
--   survivor (merged_into_id IS NULL); for any other id it returns no rows, so
--   callers pass collection_survivor's result.
--
-- Maintenance
--   refresh_collection_cover(collection_id) recomputes the merged tree the id
--   belongs to: it finds the survivor, computes collection_cover_rule once for
--   it, deletes the tree's rows and inserts a row for each tree member that is
--   visible, all with the survivor's Cover. The rule is computed once per tree,
--   not once per member. It takes a transaction-level advisory lock on the
--   survivor, pg_advisory_xact_lock(hashtextextended(
--   'runway.collection_cover:<survivor>', 0)), before it reads: two
--   transactions that change the same tree's candidates then cannot both
--   compute a Cover from a state that misses the other's commit and overwrite
--   each other. As with 0012's Merge and Hide rules, refresh must run under
--   READ COMMITTED, so that a refresh that waited for the lock reads the state
--   the other transaction committed. The lock is per survivor, so writes to
--   different Collections' Covers do not serialize.
--
--   The triggers, and what each refreshes. Each changes only what its event can
--   change: a change to an Image that is neither servable after it nor the
--   stored Cover before it cannot change a Cover, and is not refreshed, so the
--   Worker's bulk writes pay for one refresh only when an Image becomes
--   servable or a Cover is removed.
--     image, AFTER INSERT OR UPDATE OF position, source_id,
--     image_collection_ref: an Image that is servable after the change
--     refreshes its Image Collection's tree; an Image that was its tree's Cover
--     before an UPDATE that moves it to another Image Collection refreshes the
--     old tree too. A new Image that is not yet servable changes nothing.
--     rendition, AFTER INSERT OR UPDATE OF kind, image_id OR DELETE: an Image
--     that is servable after the change refreshes its tree; the Image that was
--     the tree's Cover and whose kind or image changed, or whose Rendition was
--     deleted, refreshes its tree again so that the next candidate replaces
--     it. image_hidden, AFTER INSERT OR DELETE: hiding a Collection's current
--     Cover refreshes its tree; unhiding an Image that is servable refreshes
--     its tree, because it may now be the first candidate. Hiding any other
--     Image changes no Cover.
--     image_collection_hidden, AFTER INSERT OR DELETE: the Image Collection's
--     Collection's tree is refreshed, because every Image of the Collection
--     changes visibility together.
--     collection_hidden, AFTER INSERT OR DELETE: the Collection is a survivor
--     (0012 keeps Hidden rows off merged records), so its whole tree is
--     refreshed: the tree together with the Collections merged into it becomes
--     invisible, or visible again.
--     designer_hidden, AFTER INSERT OR DELETE: the trees of every Collection of
--     the Designer and of every Designer merged into it, in Collection id order
--     so that two such Hides take their locks in the same order. Every
--     Collection whose designer_id names one of them changes visibility
--     together, including the Collections merged into any of those trees.
--     collection, AFTER INSERT OR UPDATE OF merged_into_id, designer_id: a
--     Merge or Unmerge refreshes the tree of the old survivor (when the
--     Collection was merged) and of the new survivor, which now holds the moved
--     and everything merged into it; a change of designer_id refreshes the
--     Collection's tree, because its visibility may differ under the new
--     Designer.
--     image_collection, AFTER UPDATE OF kind, collection_id OR DELETE: the old
--     Collection's tree is refreshed, and the new Collection's when the Image
--     Collection moved. A kind change reorders the candidates; an INSERT is not
--     refreshed because a new Image Collection has no Images yet, and a DELETE
--     only succeeds for one with no Images (0005's foreign key).
--     A Designer's Merge is not refreshed: 0012's merge_not_hidden refuses a
--     Merge of or into a Hidden Designer, and a visible Designer merged into a
--     visible one leaves every Collection's visibility the same.
--
-- Cost
--   A read is one collection_cover_pkey probe per Collection: a page of 100
--   Collections reads 100 index rows and no catalogue table, so the page with
--   Covers costs what the page without them costs (measurement on #226).
--   A write that changes a Cover is one refresh: the candidate walk above, once
--   per merged tree, then a delete and an insert of one row per Collection in
--   that tree (a handful in practice). An Image becoming servable in a
--   Collection that already has a Cover pays one image_servable call, because
--   the walk stops at the first Image that is already servable; only the first
--   servable Image of a Collection with no Cover, and a Hide of a Cover, walk
--   past the first created Image, and only a Collection with no servable Image
--   at all walks every Image of its Image Collections. No trigger scans or
--   sorts the catalogue.
--
-- This migration adds one relation, collection_cover, whose domains, candidate
-- key and join dependencies are stated above. It changes none of the tables it
-- reads: 0003's, 0004's, 0005's, 0006's and 0012's domains, keys, join
-- dependencies and rules stay as they are, and image_servable,
-- collection_cover_rule and the maintenance functions only read the rows those
-- migrations keep. Its one new rule is internal to the derived table: the
-- triggers keep collection_cover equal to collection_cover_rule.

CREATE FUNCTION image_servable(image_id bigint) RETURNS boolean
  LANGUAGE sql STABLE
AS $$
  SELECT CASE
    WHEN NOT EXISTS (
      SELECT 1 FROM rendition r
       WHERE r.image_id = $1
         AND r.kind = 'full'::rendition_kind
    ) THEN false
    WHEN NOT EXISTS (
      SELECT 1 FROM rendition r
       WHERE r.image_id = $1
         AND r.kind = 'thumbnail'::rendition_kind
    ) THEN false
    ELSE image_visible($1)
  END
$$;

CREATE TABLE collection_cover (
  collection_id bigint NOT NULL,
  image_id bigint NOT NULL,
  CONSTRAINT collection_cover_pkey PRIMARY KEY (collection_id),
  CONSTRAINT collection_cover_collection_id_fkey FOREIGN KEY (collection_id)
    REFERENCES collection (id) ON DELETE RESTRICT,
  CONSTRAINT collection_cover_image_id_fkey FOREIGN KEY (image_id)
    REFERENCES image (id) ON DELETE RESTRICT
);

CREATE INDEX collection_cover_image_id_idx
  ON collection_cover (image_id);

-- The survivor of a Collection's Merge chain, or NULL for an unknown id.
CREATE FUNCTION collection_survivor(collection_id bigint) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  WITH RECURSIVE chain (id, merged_into_id) AS (
    SELECT c.id, c.merged_into_id
      FROM collection c
     WHERE c.id = $1
    UNION
    SELECT c.id, c.merged_into_id
      FROM collection c
      JOIN chain ON c.id = chain.merged_into_id
  )
  SELECT ch.id
    FROM chain ch
   WHERE ch.merged_into_id IS NULL
$$;

-- The survivor and every Collection merged into it, at any depth. For an id
-- that is not a survivor it returns no rows.
CREATE FUNCTION collection_merged_tree(survivor_id bigint)
  RETURNS TABLE (collection_id bigint)
  LANGUAGE sql STABLE
AS $$
  WITH RECURSIVE tree (id) AS (
    SELECT c.id
      FROM collection c
     WHERE c.id = $1
       AND c.merged_into_id IS NULL
    UNION ALL
    SELECT c.id
      FROM collection c
      JOIN tree t ON c.merged_into_id = t.id
  )
  SELECT t.id FROM tree t
$$;

-- The rule: the first servable Image, in Cover order, of the survivor and of
-- every Collection merged into it.
CREATE FUNCTION collection_cover_rule(collection_id bigint) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  WITH RECURSIVE chain (id, merged_into_id) AS (
    SELECT c.id, c.merged_into_id
      FROM collection c
     WHERE c.id = $1
    UNION
    SELECT c.id, c.merged_into_id
      FROM collection c
      JOIN chain ON c.id = chain.merged_into_id
  ),
  subtree (id) AS (
    SELECT ch.id
      FROM chain ch
     WHERE ch.merged_into_id IS NULL
       AND collection_visible($1)
    UNION ALL
    SELECT c.id
      FROM collection c
      JOIN subtree s ON c.merged_into_id = s.id
  )
  SELECT first.id
    FROM subtree s
    JOIN image_collection ic ON ic.collection_id = s.id
    CROSS JOIN LATERAL (
      SELECT i.id
        FROM image i
       WHERE i.source_id = ic.source_id
         AND i.image_collection_ref = ic.ref
         AND image_servable(i.id)
       ORDER BY i.position, i.id
       LIMIT 1
    ) first
   ORDER BY ic.kind <> 'runway'::image_collection_kind, ic.id, first.id
   LIMIT 1
$$;

-- The stored Cover, read as one primary-key lookup.
CREATE FUNCTION collection_cover(collection_id bigint) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  SELECT cc.image_id
    FROM collection_cover cc
   WHERE cc.collection_id = $1
$$;

-- True when the Image is the stored Cover of a Collection.
CREATE FUNCTION image_is_cover(image_id bigint) RETURNS boolean
  LANGUAGE sql STABLE
AS $$
  SELECT EXISTS (
    SELECT 1
      FROM collection_cover cc
     WHERE cc.image_id = $1
  )
$$;

-- Recompute the Cover of the merged tree the id belongs to. The rule is
-- computed once, for the survivor, and every visible Collection in the tree
-- takes that Cover.
CREATE FUNCTION refresh_collection_cover(collection_id bigint) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  survivor bigint;
  cover bigint;
BEGIN
  survivor := collection_survivor($1);
  IF survivor IS NULL THEN
    RETURN;
  END IF;

  -- Two refreshes of one tree must not compute from state that misses each
  -- other's commit. A Hide must also be seen by a refresh that waited for it,
  -- so these triggers, like 0012's, run under READ COMMITTED.
  PERFORM pg_advisory_xact_lock(
    hashtextextended('runway.collection_cover:' || survivor::text, 0));

  cover := collection_cover_rule(survivor);

  DELETE FROM collection_cover cc
   USING collection_merged_tree(survivor) t
   WHERE cc.collection_id = t.collection_id;

  IF cover IS NOT NULL THEN
    INSERT INTO collection_cover (collection_id, image_id)
    SELECT t.collection_id, cover
      FROM collection_merged_tree(survivor) t
     WHERE collection_visible(t.collection_id);
  END IF;
END
$$;

-- Refresh the tree the Image's Image Collection belongs to.
CREATE FUNCTION refresh_collection_cover_of_image(image_id bigint) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  SELECT ic.collection_id INTO target
    FROM image i
    JOIN image_collection ic
      ON ic.source_id = i.source_id
     AND ic.ref = i.image_collection_ref
   WHERE i.id = $1;
  IF target IS NOT NULL THEN
    PERFORM refresh_collection_cover(target);
  END IF;
END
$$;

-- Refresh the tree an Image Collection's Collection belongs to, for a trigger
-- whose Image has moved away from that Image Collection.
CREATE FUNCTION refresh_collection_cover_of_image_collection(
  image_source_id smallint,
  image_collection_ref source_ref
) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  SELECT ic.collection_id INTO target
    FROM image_collection ic
   WHERE ic.source_id = $1
     AND ic.ref = $2;
  IF target IS NOT NULL THEN
    PERFORM refresh_collection_cover(target);
  END IF;
END
$$;

-- An Image that is servable after the change may be the first candidate; one
-- that was its tree's Cover and moved to another Image Collection must have its
-- old tree's Cover replaced.
CREATE FUNCTION refresh_cover_on_image() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF image_servable(NEW.id) THEN
    PERFORM refresh_collection_cover_of_image_collection(
      NEW.source_id, NEW.image_collection_ref);
  END IF;
  IF TG_OP = 'UPDATE'
     AND (OLD.source_id, OLD.image_collection_ref)
         IS DISTINCT FROM (NEW.source_id, NEW.image_collection_ref)
     AND image_is_cover(OLD.id) THEN
    PERFORM refresh_collection_cover_of_image_collection(
      OLD.source_id, OLD.image_collection_ref);
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER collection_cover_image
  AFTER INSERT OR UPDATE OF position, source_id, image_collection_ref ON image
  FOR EACH ROW EXECUTE FUNCTION refresh_cover_on_image();

-- A Rendition that completes or removes an Image's servability changes its
-- tree's Cover when that Image is servable after the change or was the Cover
-- before it.
CREATE FUNCTION refresh_cover_on_rendition() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP <> 'DELETE' AND image_servable(NEW.image_id) THEN
    PERFORM refresh_collection_cover_of_image(NEW.image_id);
  END IF;
  IF TG_OP <> 'INSERT' AND image_is_cover(OLD.image_id) THEN
    PERFORM refresh_collection_cover_of_image(OLD.image_id);
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER collection_cover_rendition
  AFTER INSERT OR UPDATE OF kind, image_id OR DELETE ON rendition
  FOR EACH ROW EXECUTE FUNCTION refresh_cover_on_rendition();

-- Hiding the Cover refreshes its tree; unhiding an Image that is servable may
-- make it the first candidate. Hiding any other Image changes no Cover.
CREATE FUNCTION refresh_cover_on_image_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF image_is_cover(NEW.image_id) THEN
      PERFORM refresh_collection_cover_of_image(NEW.image_id);
    END IF;
  ELSIF image_servable(OLD.image_id) THEN
    PERFORM refresh_collection_cover_of_image(OLD.image_id);
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER collection_cover_image_hidden
  AFTER INSERT OR DELETE ON image_hidden
  FOR EACH ROW EXECUTE FUNCTION refresh_cover_on_image_hidden();

-- Hiding an Image Collection withdraws every one of its Images together, so the
-- Collection's tree is refreshed; unhiding offers them back.
CREATE FUNCTION refresh_cover_on_image_collection_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  SELECT ic.collection_id INTO target
    FROM image_collection ic
   WHERE ic.id = COALESCE(NEW.image_collection_id, OLD.image_collection_id);
  IF target IS NOT NULL THEN
    PERFORM refresh_collection_cover(target);
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER collection_cover_image_collection_hidden
  AFTER INSERT OR DELETE ON image_collection_hidden
  FOR EACH ROW EXECUTE FUNCTION refresh_cover_on_image_collection_hidden();

-- A Hidden Collection is a survivor (0012), so its tree and the Collections
-- merged into it change visibility together.
CREATE FUNCTION refresh_cover_on_collection_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_collection_cover(
    COALESCE(NEW.collection_id, OLD.collection_id));
  RETURN NULL;
END
$$;

CREATE TRIGGER collection_cover_collection_hidden
  AFTER INSERT OR DELETE ON collection_hidden
  FOR EACH ROW EXECUTE FUNCTION refresh_cover_on_collection_hidden();

-- Hiding a Designer withdraws the Collections of it and of every Designer
-- merged into it, together with the Collections merged into those Collections.
CREATE FUNCTION refresh_cover_on_designer_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  target := COALESCE(NEW.designer_id, OLD.designer_id);

  PERFORM refresh_collection_cover(c.id)
    FROM collection c
    JOIN (WITH RECURSIVE tree (id) AS (
            SELECT d.id
              FROM designer d
             WHERE d.id = target
            UNION ALL
            SELECT d.id
              FROM designer d
              JOIN tree t ON d.merged_into_id = t.id
          )
          SELECT t.id FROM tree t) dt ON dt.id = c.designer_id
   ORDER BY c.id;
  RETURN NULL;
END
$$;

CREATE TRIGGER collection_cover_designer_hidden
  AFTER INSERT OR DELETE ON designer_hidden
  FOR EACH ROW EXECUTE FUNCTION refresh_cover_on_designer_hidden();

-- A Merge or Unmerge moves a Collection and everything merged into it from one
-- tree to another; a new designer_id may change its visibility.
CREATE FUNCTION refresh_cover_on_collection() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NEW.merged_into_id IS NOT NULL THEN
      PERFORM refresh_collection_cover(NEW.merged_into_id);
    END IF;
  ELSIF TG_OP = 'UPDATE' THEN
    IF OLD.merged_into_id IS DISTINCT FROM NEW.merged_into_id THEN
      IF OLD.merged_into_id IS NOT NULL THEN
        PERFORM refresh_collection_cover(OLD.merged_into_id);
      END IF;
      PERFORM refresh_collection_cover(
        COALESCE(NEW.merged_into_id, NEW.id));
    END IF;
    IF OLD.designer_id IS DISTINCT FROM NEW.designer_id THEN
      PERFORM refresh_collection_cover(NEW.id);
    END IF;
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER collection_cover_collection
  AFTER INSERT OR UPDATE OF merged_into_id, designer_id ON collection
  FOR EACH ROW EXECUTE FUNCTION refresh_cover_on_collection();

-- A kind change reorders a Collection's Image Collections; moving one moves its
-- Images' candidates to another Collection's tree.
CREATE FUNCTION refresh_cover_on_image_collection() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP <> 'INSERT' THEN
    PERFORM refresh_collection_cover(OLD.collection_id);
  END IF;
  IF TG_OP = 'UPDATE' AND NEW.collection_id <> OLD.collection_id THEN
    PERFORM refresh_collection_cover(NEW.collection_id);
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER collection_cover_image_collection
  AFTER UPDATE OF kind, collection_id OR DELETE ON image_collection
  FOR EACH ROW EXECUTE FUNCTION refresh_cover_on_image_collection();

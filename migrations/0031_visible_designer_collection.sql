-- Migration 0031: stored visibility and Merge survivors of Designers and
-- Collections.
--
-- The Catalogue API resolves merged ids and withholds Hidden records through
-- 0012's recursive visibility functions, which walk a Merge chain with one
-- probe per link on every row of every list and search. This migration stores
-- the survivor of each visible Designer's and each visible Collection's Merge
-- chain in two narrow derived relations, visible_designer and
-- visible_collection, so later reads of #242 resolve a record's survivor and
-- visibility by key without calling the recursive functions or walking the
-- chain per row. It changes no catalogue table and no /v1 statement. The rule
-- remains 0012's designer_visible and collection_visible; the triggers below
-- compute each row from those functions and the base tables, never from these
-- relations, and a migration-time fill seeds them from the existing rows.
--
-- Table visible_designer
--   Domains
--     designer_id  bigint NOT NULL, designer.id: the Designer the row is for.
--     survivor_id  bigint NOT NULL, designer.id: the survivor at the end of its
--                  Merge chain, its own id when it is a survivor.
--   Candidate keys
--     {designer_id}  PRIMARY KEY (visible_designer_pkey). At most one row per
--                    Designer. {survivor_id} is not a key: a survivor and every
--                    Designer merged into it at any depth share it.
--   Join dependencies
--     The relation has two attributes, so the only nontrivial JD is
--     *[{designer_id}][{survivor_id}]. Its components do not intersect, so no
--     candidate key lies in their intersection and the key does not imply it.
--     Two unmerged visible records, (1, 1) and (2, 2), refute it: they give
--     π_designer_id × π_survivor_id 4 joined rows for the 2. So no nontrivial
--     JD holds that the key does not imply, and the relation is in 5NF.
--   Domain-key normal form
--     The only constraints are the two domains, the key above and the
--     references below. The table equals designer_visible plus the survivor
--     rule, which the schema cannot declare; the triggers are the only writers
--     and keep it equal to the rule, as 0028 states for collection_cover. So
--     it is in DKNF.
--   Rules
--     designer_id references designer (id) ON DELETE RESTRICT and survivor_id
--     references designer (id) ON DELETE RESTRICT: nothing in the catalogue is
--     deleted, and a row cannot outlive either Designer it names. A row exists
--     exactly when 0012's designer_visible(designer_id) holds, and its
--     survivor_id is the end of that Designer's Merge chain (its own id for a
--     survivor). Merged Designers have rows too, because the API resolves
--     merged ids. visible_designer_survivor_id_idx serves reading a survivor's
--     whole merged tree.
--
-- Table visible_collection
--   Domains
--     collection_id  bigint NOT NULL, collection.id: the Collection the row is
--                    for.
--     survivor_id    bigint NOT NULL, collection.id: 0028's
--                    collection_survivor(collection_id).
--   Candidate keys
--     {collection_id}  PRIMARY KEY (visible_collection_pkey). At most one row
--                      per Collection. {survivor_id} is not a key: a survivor
--                      and every Collection merged into it at any depth share
--                      it.
--   Join dependencies
--     The relation has two attributes, so the only nontrivial JD is
--     *[{collection_id}][{survivor_id}]. Its components do not intersect, so no
--     candidate key lies in their intersection and the key does not imply it.
--     Two unmerged visible records, (1, 1) and (2, 2), refute it: they give
--     π_collection_id × π_survivor_id 4 joined rows for the 2. So no
--     nontrivial JD holds that the key does not imply, and the relation is in
--     5NF.
--   Domain-key normal form
--     The only constraints are the two domains, the key above and the
--     references below. The table equals collection_visible plus
--     collection_survivor, which the schema cannot declare; the triggers are
--     the only writers and keep it equal to the rule, as 0028 states for
--     collection_cover. So it is in DKNF.
--   Rules
--     collection_id references collection (id) ON DELETE RESTRICT and
--     survivor_id references collection (id) ON DELETE RESTRICT. A row exists
--     exactly when 0012's collection_visible(collection_id) holds, and its
--     survivor_id is 0028's collection_survivor(collection_id).
--     visible_collection_survivor_id_idx serves reading a survivor's whole
--     merged tree.
--
-- Neither table is widened: no Collection's Designer survivor, Season or other
-- attribute is stored here. survivor_id would then determine those attributes
-- without being a key, which would break BCNF. Reads join the narrow relations
-- instead.
--
-- Rules read, not restated
--   0012's designer_visible, collection_visible, image_collection_visible and
--   image_visible stay as they are: they are the rule. 0012's write-side guards
--   and 0028's Cover maintenance keep calling them, so no trigger depends on
--   another trigger having fired first. Maintenance reads these functions and
--   the base tables only, never visible_designer or visible_collection.
--
-- Maintenance
--   Each refresh recomputes a whole merged tree at a time, as 0028 does: it
--   finds the survivor, takes a transaction-level advisory lock on it,
--   pg_advisory_xact_lock(hashtextextended(
--   'runway.visible_designer:<survivor>', 0)) or
--   'runway.visible_collection:<survivor>', deletes the tree's rows and
--   re-inserts one row for each member that the rule says is visible. As with
--   0028's refresh and 0012's Merge and Hide rules, refresh must run under READ
--   COMMITTED so that a refresh that waited for the lock reads the state the
--   other transaction committed. A trigger that affects several trees takes
--   their survivor ids in ascending order, so concurrent writes take the locks
--   in the same order.
--
--   The triggers, and what each refreshes:
--     designer, AFTER INSERT: its own row, one designer_visible evaluation and
--     one insert.
--     designer, AFTER UPDATE OF merged_into_id: the Designer's old tree (when
--     it was merged) and its new tree, together with the Collection trees of
--     every Collection of the Designers in those trees. A Merge moves the
--     moved Designer's whole subtree to the new survivor; an Unmerge separates
--     it again, and can make it visible again when the old survivor is Hidden,
--     because 0012's merge_not_hidden does not guard an Unmerge.
--     designer_hidden, AFTER INSERT OR DELETE: the Designer's tree, and the
--     Collection trees of every Collection of the Designer or of every Designer
--     merged into it, as 0028's refresh_cover_on_designer_hidden walks them.
--     collection, AFTER INSERT: its own row, one collection_visible evaluation
--     and one insert.
--     collection, AFTER UPDATE OF merged_into_id, designer_id: for a Merge or
--     Unmerge, the old tree and the new tree; for a designer_id change, the
--     Collection's tree, because the visibility of it and everything merged
--     into it may differ under the new Designer.
--     collection_hidden, AFTER INSERT OR DELETE: the Collection's tree, because
--     a Hidden Collection withholds or offers back its whole tree.
--     Image Collections and Images change neither relation, so the Worker's
--     bulk writes of Images and Renditions pay nothing.
--
--   The migration fills both relations from the existing rows, so a kept
--   Benchmark catalogue is correct after migrating.
--
-- Cost
--   A Designer or Collection insert is one rule evaluation and one row insert.
--   A Hide or a Merge is one refresh per affected tree: one delete and one
--   insert per visible member of each tree, plus the rule evaluation per member.
--   A designer Hidden insert or delete refreshes its Designer tree and one
--   Collection tree per distinct Collection tree of the Designers in it; a
--   Designer Merge or Unmerge refreshes the old and new Designer trees and
--   their distinct Collection trees. A Collection Hide, Merge, Unmerge or
--   designer_id change refreshes its one affected tree, or the old and new
--   trees for a Merge or Unmerge. Image Collections, Images and Renditions
--   cost nothing.
--
-- This migration adds two relations, visible_designer and visible_collection,
-- whose domains, candidate keys, join dependencies and rules are stated above.
-- It changes none of the tables it reads: 0002's, 0003's and 0012's domains,
-- keys, join dependencies and rules stay as they are. Its one new rule is
-- internal to the derived tables: the triggers keep them equal to the rule.

CREATE TABLE visible_designer (
  designer_id bigint NOT NULL,
  survivor_id bigint NOT NULL,
  CONSTRAINT visible_designer_pkey PRIMARY KEY (designer_id),
  CONSTRAINT visible_designer_designer_id_fkey FOREIGN KEY (designer_id)
    REFERENCES designer (id) ON DELETE RESTRICT,
  CONSTRAINT visible_designer_survivor_id_fkey FOREIGN KEY (survivor_id)
    REFERENCES designer (id) ON DELETE RESTRICT
);

CREATE INDEX visible_designer_survivor_id_idx
  ON visible_designer (survivor_id);

CREATE TABLE visible_collection (
  collection_id bigint NOT NULL,
  survivor_id bigint NOT NULL,
  CONSTRAINT visible_collection_pkey PRIMARY KEY (collection_id),
  CONSTRAINT visible_collection_collection_id_fkey FOREIGN KEY (collection_id)
    REFERENCES collection (id) ON DELETE RESTRICT,
  CONSTRAINT visible_collection_survivor_id_fkey FOREIGN KEY (survivor_id)
    REFERENCES collection (id) ON DELETE RESTRICT
);

CREATE INDEX visible_collection_survivor_id_idx
  ON visible_collection (survivor_id);

-- The survivor of a Designer's Merge chain, or NULL for an unknown id.
CREATE FUNCTION designer_survivor(designer_id bigint) RETURNS bigint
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
  SELECT ch.id
    FROM chain ch
   WHERE ch.merged_into_id IS NULL
$$;

-- The survivor and every Designer merged into it, at any depth. For an id that
-- is not a survivor it returns no rows.
CREATE FUNCTION designer_merged_tree(survivor_id bigint)
  RETURNS TABLE (designer_id bigint)
  LANGUAGE sql STABLE
AS $$
  WITH RECURSIVE tree (id) AS (
    SELECT d.id
      FROM designer d
     WHERE d.id = $1
       AND d.merged_into_id IS NULL
    UNION ALL
    SELECT d.id
      FROM designer d
      JOIN tree t ON d.merged_into_id = t.id
  )
  SELECT t.id FROM tree t
$$;

-- Recompute visible_designer for the whole merged tree the id belongs to.
CREATE FUNCTION refresh_visible_designer(designer_id bigint) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  survivor bigint;
BEGIN
  survivor := designer_survivor($1);
  IF survivor IS NULL THEN
    RETURN;
  END IF;

  PERFORM pg_advisory_xact_lock(
    hashtextextended('runway.visible_designer:' || survivor::text, 0));

  DELETE FROM visible_designer vd
   USING designer_merged_tree(survivor) t
   WHERE vd.designer_id = t.designer_id;

  INSERT INTO visible_designer (designer_id, survivor_id)
  SELECT t.designer_id, survivor
    FROM designer_merged_tree(survivor) t
   WHERE designer_visible(t.designer_id);
END
$$;

-- Recompute visible_collection for the whole merged tree the id belongs to.
CREATE FUNCTION refresh_visible_collection(collection_id bigint) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  survivor bigint;
BEGIN
  survivor := collection_survivor($1);
  IF survivor IS NULL THEN
    RETURN;
  END IF;

  PERFORM pg_advisory_xact_lock(
    hashtextextended('runway.visible_collection:' || survivor::text, 0));

  DELETE FROM visible_collection vc
   USING collection_merged_tree(survivor) t
   WHERE vc.collection_id = t.collection_id;

  INSERT INTO visible_collection (collection_id, survivor_id)
  SELECT t.collection_id, survivor
    FROM collection_merged_tree(survivor) t
   WHERE collection_visible(t.collection_id);
END
$$;

-- Refresh several Designer trees in ascending survivor id order.
CREATE FUNCTION refresh_visible_designer_trees(roots bigint[]) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  FOR target IN
    WITH survivors AS (
      SELECT DISTINCT designer_survivor(r) AS id
        FROM unnest(roots) AS r
    )
    SELECT id FROM survivors
     WHERE id IS NOT NULL
     ORDER BY id
  LOOP
    PERFORM refresh_visible_designer(target);
  END LOOP;
END
$$;

-- Refresh several Collection trees in ascending survivor id order.
CREATE FUNCTION refresh_visible_collection_trees(roots bigint[]) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  FOR target IN
    WITH survivors AS (
      SELECT DISTINCT collection_survivor(r) AS id
        FROM unnest(roots) AS r
    )
    SELECT id FROM survivors
     WHERE id IS NOT NULL
     ORDER BY id
  LOOP
    PERFORM refresh_visible_collection(target);
  END LOOP;
END
$$;

-- Refresh the Collection trees of every Collection of the Designers in the
-- given Designer trees, in ascending survivor id order.
CREATE FUNCTION refresh_visible_collection_trees_of_designers(roots bigint[])
  RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  FOR target IN
    WITH designer_trees AS (
      SELECT dt.designer_id
        FROM unnest(roots) AS r
        CROSS JOIN LATERAL designer_merged_tree(designer_survivor(r)) AS dt
    )
    SELECT DISTINCT collection_survivor(c.id) AS id
      FROM designer_trees dt
      JOIN collection c ON c.designer_id = dt.designer_id
     ORDER BY id
  LOOP
    IF target IS NOT NULL THEN
      PERFORM refresh_visible_collection(target);
    END IF;
  END LOOP;
END
$$;

-- A new Designer writes its own row.
CREATE FUNCTION write_visible_designer_on_designer_insert() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  INSERT INTO visible_designer (designer_id, survivor_id)
  SELECT NEW.id, designer_survivor(NEW.id)
   WHERE designer_visible(NEW.id);
  RETURN NULL;
END
$$;

CREATE TRIGGER visible_designer_designer_insert
  AFTER INSERT ON designer
  FOR EACH ROW EXECUTE FUNCTION write_visible_designer_on_designer_insert();

-- A new Collection writes its own row.
CREATE FUNCTION write_visible_collection_on_collection_insert() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  INSERT INTO visible_collection (collection_id, survivor_id)
  SELECT NEW.id, collection_survivor(NEW.id)
   WHERE collection_visible(NEW.id);
  RETURN NULL;
END
$$;

CREATE TRIGGER visible_collection_collection_insert
  AFTER INSERT ON collection
  FOR EACH ROW EXECUTE FUNCTION write_visible_collection_on_collection_insert();


-- A Designer Merge or Unmerge refreshes its old and new Designer trees and the
-- Collection trees of the Designers in them.
CREATE FUNCTION maintain_visible_on_designer_merge() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  roots bigint[];
BEGIN
  IF OLD.merged_into_id IS NOT DISTINCT FROM NEW.merged_into_id THEN
    RETURN NULL;
  END IF;

  roots := ARRAY[]::bigint[];
  IF OLD.merged_into_id IS NOT NULL THEN
    roots := array_append(roots, OLD.merged_into_id);
  END IF;
  roots := array_append(roots, COALESCE(NEW.merged_into_id, NEW.id));

  PERFORM refresh_visible_designer_trees(roots);
  PERFORM refresh_visible_collection_trees_of_designers(roots);
  RETURN NULL;
END
$$;

CREATE TRIGGER visible_designer_designer_merge
  AFTER UPDATE OF merged_into_id ON designer
  FOR EACH ROW EXECUTE FUNCTION maintain_visible_on_designer_merge();

-- Hiding or unhiding a Designer changes its whole Designer tree and the
-- Collection trees of every Designer in it.
CREATE FUNCTION maintain_visible_on_designer_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  target := COALESCE(NEW.designer_id, OLD.designer_id);
  PERFORM refresh_visible_designer_trees(ARRAY[target]);
  PERFORM refresh_visible_collection_trees_of_designers(ARRAY[target]);
  RETURN NULL;
END
$$;

CREATE TRIGGER visible_designer_designer_hidden
  AFTER INSERT OR DELETE ON designer_hidden
  FOR EACH ROW EXECUTE FUNCTION maintain_visible_on_designer_hidden();

-- A Collection Merge or Unmerge refreshes its old and new trees; a changed
-- designer_id refreshes its tree.
CREATE FUNCTION maintain_visible_on_collection_change() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  roots bigint[];
BEGIN
  roots := ARRAY[]::bigint[];

  IF OLD.merged_into_id IS DISTINCT FROM NEW.merged_into_id THEN
    IF OLD.merged_into_id IS NOT NULL THEN
      roots := array_append(roots, OLD.merged_into_id);
    END IF;
    roots := array_append(roots, COALESCE(NEW.merged_into_id, NEW.id));
  END IF;

  IF OLD.designer_id IS DISTINCT FROM NEW.designer_id THEN
    roots := array_append(roots, NEW.id);
  END IF;

  IF array_length(roots, 1) IS NOT NULL THEN
    PERFORM refresh_visible_collection_trees(roots);
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER visible_collection_collection_change
  AFTER UPDATE OF merged_into_id, designer_id ON collection
  FOR EACH ROW EXECUTE FUNCTION maintain_visible_on_collection_change();

-- Hiding or unhiding a Collection changes its whole Collection tree.
CREATE FUNCTION maintain_visible_on_collection_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  target := COALESCE(NEW.collection_id, OLD.collection_id);
  PERFORM refresh_visible_collection_trees(ARRAY[target]);
  RETURN NULL;
END
$$;

CREATE TRIGGER visible_collection_collection_hidden
  AFTER INSERT OR DELETE ON collection_hidden
  FOR EACH ROW EXECUTE FUNCTION maintain_visible_on_collection_hidden();

-- The existing rows, so a kept Benchmark catalogue is correct after migrating.
INSERT INTO visible_designer (designer_id, survivor_id)
SELECT d.id, designer_survivor(d.id)
  FROM designer d
 WHERE designer_visible(d.id);

INSERT INTO visible_collection (collection_id, survivor_id)
SELECT c.id, collection_survivor(c.id)
  FROM collection c
 WHERE collection_visible(c.id);

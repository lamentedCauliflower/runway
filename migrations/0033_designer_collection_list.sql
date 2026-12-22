-- Migration 0033: each Designer's Collection list, with the item of each
-- Collection's Cover, stored and kept current by triggers.
--
-- GET /v1/designers/{id} lists the visible Collections of a Designer and of
-- every Designer merged into it, newest Season first, each with its Cover's
-- item (the Image's position, its two Renditions' metadata and the Image
-- Collection's kind and Designer name) and its City. Read from 0028's, 0031's
-- and 0032's tables, the list is a walk of the Designer's Merge tree and, for
-- each Collection, probes of collection_cover, feed_image,
-- feed_image_collection, visible_collection and collection_city: about 14
-- blocks for each Collection and 6 for the Designer. On the Benchmark's
-- catalogue at scale 0.05 that is 59, 259 and 339 blocks for the Designers of
-- 4, 24 and 30 Collections. This migration stores the answer, so the list is
-- one index range read of the Designer's rows.
--
-- Table designer_collection_list: the list of each surviving Designer
--   One row for each pair of a surviving Designer and a surviving Collection
--   that the Designer's detail lists: the Collection is a survivor, it is
--   visible, and it is the survivor of a Collection whose Designer is the
--   Designer or a Designer merged into it, at any depth. A Collection merged
--   into one of another Designer is therefore listed under the Designers of
--   both, as the detail lists it. The row holds the Collection's own columns,
--   its City, its Cover's Image id and what an item of that Cover shows,
--   copied from collection, collection_city, city, collection_cover,
--   feed_image and feed_image_collection.
--   Domains
--     designer_id      bigint NOT NULL, designer.id of the surviving Designer
--                      whose list it is. Visibility of the Designer is not
--                      stored here: a reader finds the Designer in
--                      visible_designer first, so a Hide of a Designer touches
--                      nothing here.
--     collection_id    bigint NOT NULL, collection.id of the listed survivor.
--     season_year, season_term, category, gender
--                      the Collection's, in 0003's domains.
--     city_id, city_name, city_country
--                      the Collection's City, from collection_city, or null.
--                      When the Cover has an item, the item's City, which is
--                      the same value.
--     cover_id         bigint, the Cover Image's id as collection_cover holds
--                      it, null for a Collection with no Cover.
--     position, thumbnail_*, full_*, image_collection_id, kind,
--     item_designer_id, item_designer_name
--                      feed_image's and feed_image_collection's columns of the
--                      Cover Image, in 0032's domains, or null when the Cover
--                      has no row in feed_image or its Image Collection none in
--                      feed_image_collection. The item's Season, category,
--                      gender, City and Collection are the row's: the Image
--                      Collection of a Cover belongs to the survivor's tree.
--   Candidate keys
--     {designer_id, collection_id}  PRIMARY KEY
--                                   (designer_collection_list_pkey).
--   Rules
--     The rows for a surviving Designer are exactly those that
--     designer_collection_list_rows(ARRAY[designer_id]) returns. A Designer
--     that is not a survivor has no rows. A check constraint says the fifteen
--     item columns that are never null in an item are null together, and that
--     only a Collection with a Cover has an item.
--   Normal form
--     Derived and not normalised: collection_id determines the Season, City
--     and item columns without being the whole key, and every Designer that
--     lists a Collection repeats them. It repeats the columns on purpose, so a
--     Designer's detail reads its rows in order and nothing else. A Hide
--     changes no row here; a Merge or a Cover change rewrites the rows of the
--     Designers the Collection is listed under.
--   Indexes
--     designer_collection_list_order_idx (designer_id, season_year DESC,
--     season_term DESC, collection_id DESC) is the order of the detail, so the
--     read needs no sort; designer_collection_list_collection_id_idx serves
--     finding the Designers a Collection is listed under.
--
-- Maintenance
--   Every refresh recomputes the lists of the Designers a change can affect
--   from designer_collection_list_rows, in the transaction of the change, after
--   it locks those Designers' rows in ascending id order (a row lock, because a
--   bulk write can reach thousands of Designers). Under READ COMMITTED the
--   later statements of a refresh that waited for the lock read what the other
--   transaction committed, as 0028's, 0031's and 0032's refreshes do. A change
--   reaches the Designers that list the Collection it concerns now, found by
--   designer_collection_list_collection_id_idx, and the Designers of the
--   Collection's tree after it (designer_collection_list_roots), so a Merge
--   removes a Collection from the lists that no longer reach it and adds it to
--   the ones that now do.
--     collection_cover, feed_image, feed_image_collection, visible_collection:
--     statement triggers with transition tables, on the derived relations that
--     hold what the rule reads, so a bulk write of 400,000 Images refreshes
--     once. A feed_image row reaches the Collections whose Cover it is, through
--     collection_cover_image_id_idx; a feed_image_collection row, its
--     collection_id.
--     collection: a Merge, an Unmerge, or a change of Designer, Season,
--     category or gender, for the Collection's old and new trees.
--     designer: a Merge or an Unmerge, for the old and new trees' Designers.
--     collection_city and city: the Collections whose City changes.
--   The designer trigger is redundant while 0031 rewrites visible_collection on
--   a Designer Merge, and the collection trigger while 0028, 0031 and 0032 do on
--   a Collection change; they stay so that this table does not depend on how
--   those migrations write. Two transactions that refresh overlapping lists lock
--   the Designers in ascending id order within one refresh, but not across the
--   refreshes of one transaction, so a deadlock is possible, as it is for the
--   advisory locks of 0028, 0031 and 0032; Postgres aborts one of them.
--   A Hide of a Designer, Collection, Image Collection or Image reaches this
--   table through the derived relations it already changes, which already
--   hold the rule of visibility.
--
-- Cost
--   A write path pays for the read. The rewrites 0028, 0031 and 0032 make of a
--   Merge tree (a delete and an insert of its rows in each of three tables)
--   each fire a refresh here, about 0.7 ms for a Designer of 24 Collections, so
--   on the Benchmark's catalogue at scale 0.05 an Admin's Hide of a Collection
--   takes 4.9 ms instead of 1.3, a Hide of a Designer of 30 Collections 294 ms
--   instead of 131, and a Merge of two Designers 507 ms instead of 26. A write
--   to feed_image of an Image that is not a Cover adds one probe of
--   collection_cover_image_id_idx; the Worker's writes and a bulk insert of
--   Renditions refresh once per statement. The table holds one row for each
--   Designer that lists a Collection, 1,618 at scale 0.05, about 350 bytes each.
--   A Designer's detail reads 9, 10 and 10 blocks for the Designers of 4, 24
--   and 30 Collections, from 59, 259 and 339.
--
-- Replaced function
--   refresh_collection_cover (0028) deleted every row of a Merge tree and wrote
--   the visible ones back on each call, and its triggers call it for every
--   Rendition of a servable Image and every rewrite the Worker makes of an Image
--   it lists, so the statements of every call fire the triggers of this
--   migration. It is replaced by a function with the same rule and the same
--   locks that writes only the rows that differ: a call that changes nothing
--   writes nothing, and its statements carry empty transition tables, which
--   the triggers below return from at once. Without it the Benchmark's seeding
--   at scale 0.05 took 621 s instead of 83 s.
--
-- This migration adds one derived relation and the functions that state and
-- keep its rule. It changes none of the tables it reads: the domains, keys and
-- rules of 0003, 0028, 0031 and 0032 stay as they are.

CREATE TABLE designer_collection_list (
  designer_id bigint NOT NULL,
  collection_id bigint NOT NULL,
  season_year season_year NOT NULL,
  season_term season_term NOT NULL,
  category category NOT NULL,
  gender gender NOT NULL,
  city_id integer,
  city_name place_name,
  city_country place_name,
  cover_id bigint,
  position image_position,
  thumbnail_sha256 sha256_digest,
  thumbnail_byte_size byte_count,
  thumbnail_width pixel_count,
  thumbnail_height pixel_count,
  thumbnail_content_type image_media_type,
  full_sha256 sha256_digest,
  full_byte_size byte_count,
  full_width pixel_count,
  full_height pixel_count,
  full_content_type image_media_type,
  image_collection_id bigint,
  kind image_collection_kind,
  item_designer_id bigint,
  item_designer_name display_name,
  CONSTRAINT designer_collection_list_pkey PRIMARY KEY (designer_id, collection_id),
  CONSTRAINT designer_collection_list_designer_id_fkey FOREIGN KEY (designer_id)
    REFERENCES designer (id) ON DELETE CASCADE,
  CONSTRAINT designer_collection_list_collection_id_fkey FOREIGN KEY (collection_id)
    REFERENCES collection (id) ON DELETE CASCADE,
  CONSTRAINT designer_collection_list_item_check CHECK (
    num_nulls(position, thumbnail_sha256, thumbnail_byte_size, thumbnail_width,
              thumbnail_height, thumbnail_content_type, full_sha256,
              full_byte_size, full_width, full_height, full_content_type,
              image_collection_id, kind, item_designer_id, item_designer_name)
    IN (0, 15)
    AND (cover_id IS NOT NULL OR image_collection_id IS NULL)
  )
);

CREATE INDEX designer_collection_list_order_idx
  ON designer_collection_list
     (designer_id, season_year DESC, season_term DESC, collection_id DESC);

CREATE INDEX designer_collection_list_collection_id_idx
  ON designer_collection_list (collection_id);

-- The rule of designer_collection_list for the given Designers: the rows the
-- table must hold. An id that is not a surviving Designer has no rows.
CREATE FUNCTION designer_collection_list_rows(designer_ids bigint[])
  RETURNS SETOF designer_collection_list
  LANGUAGE plpgsql STABLE
  -- Planned once for a session, not for each call: the planning of this
  -- statement costs about 1 ms, as much as running it, and a Hide of a Designer
  -- with 30 Collections refreshes dozens of times. The fences below give the
  -- generic plan the probes the custom plans would choose.
  SET plan_cache_mode = force_generic_plan
AS $$
BEGIN
  -- Every probe is a LATERAL with OFFSET 0, the fence 0029 uses: the row counts
  -- of a recursive CTE are guesses, and without the fence the planner hashes
  -- whole tables, 300 blocks for one Designer, instead of probing the indexes.
  RETURN QUERY
  WITH RECURSIVE
    designers (root_id, id) AS (
      SELECT d.id, d.id
        FROM unnest(designer_ids) AS u (id)
       CROSS JOIN LATERAL (
         SELECT d.id
           FROM designer d
          WHERE d.id = u.id AND d.merged_into_id IS NULL
          OFFSET 0
       ) d
      UNION ALL
      SELECT s.root_id, d.id
        FROM designers s
       CROSS JOIN LATERAL (
         SELECT d.id
           FROM designer d
          WHERE d.merged_into_id = s.id
          OFFSET 0
       ) d
    ),
    collections (root_id, id, merged_into_id) AS (
      SELECT s.root_id, c.id, c.merged_into_id
        FROM designers s
       CROSS JOIN LATERAL (
         SELECT c.id, c.merged_into_id
           FROM collection c
          WHERE c.designer_id = s.id
          OFFSET 0
       ) c
      UNION
      SELECT ch.root_id, c.id, c.merged_into_id
        FROM collections ch
       CROSS JOIN LATERAL (
         SELECT c.id, c.merged_into_id
           FROM collection c
          WHERE c.id = ch.merged_into_id
          OFFSET 0
       ) c
    )
  SELECT l.root_id, c.id, c.season_year, c.season_term, c.category, c.gender,
         CASE WHEN it.image_collection_id IS NULL THEN ct.id ELSE it.city_id END,
         CASE WHEN it.image_collection_id IS NULL THEN ct.name ELSE it.city_name END,
         CASE WHEN it.image_collection_id IS NULL THEN ct.country ELSE it.city_country END,
         cc.image_id,
         it.position,
         it.thumbnail_sha256, it.thumbnail_byte_size, it.thumbnail_width,
         it.thumbnail_height, it.thumbnail_content_type,
         it.full_sha256, it.full_byte_size, it.full_width, it.full_height,
         it.full_content_type,
         it.image_collection_id, it.kind, it.designer_id, it.designer_name
    FROM (SELECT DISTINCT ch.root_id, ch.id
            FROM collections ch
           WHERE ch.merged_into_id IS NULL) l
   CROSS JOIN LATERAL (
     SELECT c.id, c.season_year, c.season_term, c.category, c.gender
       FROM collection c
      WHERE c.id = l.id
      OFFSET 0
   ) c
    LEFT JOIN LATERAL (
      SELECT cc.image_id
        FROM collection_cover cc
       WHERE cc.collection_id = l.id
       OFFSET 0
    ) cc ON true
    LEFT JOIN LATERAL (
      SELECT fi.position,
             fi.thumbnail_sha256, fi.thumbnail_byte_size, fi.thumbnail_width,
             fi.thumbnail_height, fi.thumbnail_content_type,
             fi.full_sha256, fi.full_byte_size, fi.full_width, fi.full_height,
             fi.full_content_type,
             fic.image_collection_id, fic.kind, fic.designer_id,
             fic.designer_name, fic.city_id, fic.city_name, fic.city_country
        FROM feed_image fi
        JOIN feed_image_collection fic
          ON fic.image_collection_id = fi.image_collection_id
       WHERE fi.image_id = cc.image_id
       OFFSET 0
    ) it ON true
    LEFT JOIN LATERAL (
      SELECT true AS visible
        FROM visible_collection vc
       WHERE vc.collection_id = l.id
       OFFSET 0
    ) vc ON true
    LEFT JOIN LATERAL (
      SELECT ct.id, ct.name, ct.country
        FROM collection_city cy
        JOIN city ct ON ct.id = cy.city_id
       WHERE cy.collection_id = l.id
       OFFSET 0
    ) ct ON true
   WHERE cc.image_id IS NOT NULL OR vc.visible;
END
$$;

-- The Designers whose list a change to the given Collections can change: the
-- Designers that list one of them now, and the Designers of the members of the
-- tree each belongs to. Both are needed, because a Merge removes a Collection
-- from some lists and adds it to others.
CREATE FUNCTION designer_collection_list_roots(collection_ids bigint[])
  RETURNS SETOF bigint
  LANGUAGE plpgsql STABLE
  SET plan_cache_mode = force_generic_plan
AS $$
BEGIN
  RETURN QUERY
  SELECT l.designer_id
    FROM designer_collection_list l
   WHERE l.collection_id = ANY (collection_ids)
  UNION
  SELECT designer_survivor(c.designer_id)
    FROM (SELECT DISTINCT collection_survivor(u.id) AS id
            FROM unnest(collection_ids) AS u (id)) s
    CROSS JOIN LATERAL collection_merged_tree(s.id) t
    JOIN collection c ON c.id = t.collection_id;
END
$$;

-- Recompute designer_collection_list for the given Designers, which may be
-- ids that are no longer survivors: their rows go and none come back. The row
-- locks on designer, in ascending id order, serialise two writers of one
-- list: the later one reads the other's committed rows.
CREATE FUNCTION refresh_designer_collection_lists(designer_ids bigint[])
  RETURNS void
  LANGUAGE plpgsql
  SET plan_cache_mode = force_generic_plan
AS $$
DECLARE
  ids bigint[];
BEGIN
  ids := ARRAY(SELECT DISTINCT u.id FROM unnest(designer_ids) AS u (id) WHERE u.id IS NOT NULL);
  IF cardinality(ids) = 0 THEN
    RETURN;
  END IF;

  PERFORM 1
     FROM designer d
    WHERE d.id = ANY (ids)
    ORDER BY d.id
      FOR NO KEY UPDATE OF d;

  DELETE FROM designer_collection_list l
   WHERE l.designer_id = ANY (ids);

  INSERT INTO designer_collection_list
  SELECT *
    FROM designer_collection_list_rows(ids)
   ORDER BY designer_id, season_year DESC, season_term DESC, collection_id DESC;
END
$$;

CREATE FUNCTION refresh_designer_collection_lists_of_collections(collection_ids bigint[])
  RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  IF cardinality($1) = 0 THEN
    RETURN;
  END IF;
  PERFORM refresh_designer_collection_lists(
    ARRAY(SELECT r FROM designer_collection_list_roots($1) AS r));
END
$$;

-- 0028's refresh_collection_cover, writing only what differs.
CREATE OR REPLACE FUNCTION refresh_collection_cover(collection_id bigint) RETURNS void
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
   WHERE cc.collection_id = t.collection_id
     AND (cover IS NULL
          OR cc.image_id <> cover
          OR NOT collection_visible(t.collection_id));

  IF cover IS NOT NULL THEN
    INSERT INTO collection_cover (collection_id, image_id)
    SELECT t.collection_id, cover
      FROM collection_merged_tree(survivor) t
     WHERE collection_visible(t.collection_id)
       AND NOT EXISTS (
         SELECT 1 FROM collection_cover x WHERE x.collection_id = t.collection_id
       );
  END IF;
END
$$;

-- collection_cover ---------------------------------------------------------

CREATE FUNCTION refresh_designer_collection_list_on_collection_cover() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM refresh_designer_collection_lists_of_collections(
      ARRAY(SELECT n.collection_id FROM new_rows n));
  ELSIF TG_OP = 'DELETE' THEN
    PERFORM refresh_designer_collection_lists_of_collections(
      ARRAY(SELECT o.collection_id FROM old_rows o));
  ELSE
    PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
      SELECT n.collection_id FROM new_rows n
      UNION
      SELECT o.collection_id FROM old_rows o));
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER designer_collection_list_collection_cover_insert
  AFTER INSERT ON collection_cover
  REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_collection_cover();

CREATE TRIGGER designer_collection_list_collection_cover_update
  AFTER UPDATE ON collection_cover
  REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_collection_cover();

CREATE TRIGGER designer_collection_list_collection_cover_delete
  AFTER DELETE ON collection_cover
  REFERENCING OLD TABLE AS old_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_collection_cover();

-- visible_collection -------------------------------------------------------

CREATE FUNCTION refresh_designer_collection_list_on_visible_collection() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
      SELECT n.collection_id FROM new_rows n
      UNION
      SELECT n.survivor_id FROM new_rows n));
  ELSIF TG_OP = 'DELETE' THEN
    PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
      SELECT o.collection_id FROM old_rows o
      UNION
      SELECT o.survivor_id FROM old_rows o));
  ELSE
    PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
      SELECT n.collection_id FROM new_rows n
      UNION
      SELECT n.survivor_id FROM new_rows n
      UNION
      SELECT o.collection_id FROM old_rows o
      UNION
      SELECT o.survivor_id FROM old_rows o));
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER designer_collection_list_visible_collection_insert
  AFTER INSERT ON visible_collection
  REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_visible_collection();

CREATE TRIGGER designer_collection_list_visible_collection_update
  AFTER UPDATE ON visible_collection
  REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_visible_collection();

CREATE TRIGGER designer_collection_list_visible_collection_delete
  AFTER DELETE ON visible_collection
  REFERENCING OLD TABLE AS old_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_visible_collection();

-- feed_image ---------------------------------------------------------------

CREATE FUNCTION refresh_designer_collection_list_on_feed_image() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
      SELECT cc.collection_id
        FROM new_rows n
        JOIN collection_cover cc ON cc.image_id = n.image_id));
  ELSIF TG_OP = 'DELETE' THEN
    PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
      SELECT cc.collection_id
        FROM old_rows o
        JOIN collection_cover cc ON cc.image_id = o.image_id));
  ELSE
    PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
      SELECT cc.collection_id
        FROM new_rows n
        JOIN collection_cover cc ON cc.image_id = n.image_id
      UNION
      SELECT cc.collection_id
        FROM old_rows o
        JOIN collection_cover cc ON cc.image_id = o.image_id));
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER designer_collection_list_feed_image_insert
  AFTER INSERT ON feed_image
  REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_feed_image();

CREATE TRIGGER designer_collection_list_feed_image_update
  AFTER UPDATE ON feed_image
  REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_feed_image();

CREATE TRIGGER designer_collection_list_feed_image_delete
  AFTER DELETE ON feed_image
  REFERENCING OLD TABLE AS old_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_feed_image();

-- feed_image_collection ----------------------------------------------------

-- A row's collection_id is the survivor whose Cover item reads it.
CREATE FUNCTION refresh_designer_collection_list_on_feed_image_collection()
  RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM refresh_designer_collection_lists_of_collections(
      ARRAY(SELECT n.collection_id FROM new_rows n));
  ELSIF TG_OP = 'DELETE' THEN
    PERFORM refresh_designer_collection_lists_of_collections(
      ARRAY(SELECT o.collection_id FROM old_rows o));
  ELSE
    PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
      SELECT n.collection_id FROM new_rows n
      UNION
      SELECT o.collection_id FROM old_rows o));
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER designer_collection_list_feed_image_collection_insert
  AFTER INSERT ON feed_image_collection
  REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_feed_image_collection();

CREATE TRIGGER designer_collection_list_feed_image_collection_update
  AFTER UPDATE ON feed_image_collection
  REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_feed_image_collection();

CREATE TRIGGER designer_collection_list_feed_image_collection_delete
  AFTER DELETE ON feed_image_collection
  REFERENCING OLD TABLE AS old_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_designer_collection_list_on_feed_image_collection();

-- collection ---------------------------------------------------------------

-- A Collection that is merged, unmerged, given to another Designer, or whose
-- Season, category or gender changes: the Designers of its old and new trees
-- and of its old and new Designers.
CREATE FUNCTION refresh_designer_collection_list_on_collection() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_designer_collection_lists(ARRAY(
    SELECT r FROM designer_collection_list_roots(
      array_remove(ARRAY[OLD.id, NEW.id, OLD.merged_into_id, NEW.merged_into_id], NULL)) AS r
    UNION
    SELECT designer_survivor(OLD.designer_id)
    UNION
    SELECT designer_survivor(NEW.designer_id)));
  RETURN NULL;
END
$$;

CREATE TRIGGER designer_collection_list_collection
  AFTER UPDATE OF merged_into_id, designer_id, season_year, season_term, category, gender
  ON collection
  FOR EACH ROW
  WHEN ((OLD.merged_into_id, OLD.designer_id, OLD.season_year, OLD.season_term,
         OLD.category, OLD.gender)
        IS DISTINCT FROM
        (NEW.merged_into_id, NEW.designer_id, NEW.season_year, NEW.season_term,
         NEW.category, NEW.gender))
  EXECUTE FUNCTION refresh_designer_collection_list_on_collection();

-- designer -----------------------------------------------------------------

-- A Designer merged or unmerged: the Designers of its old and new trees, the
-- Designer itself, which may stop or start to be a survivor, and the survivors
-- on both sides.
CREATE FUNCTION refresh_designer_collection_list_on_designer() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_designer_collection_lists(ARRAY(
    SELECT x FROM unnest(array_remove(
      ARRAY[OLD.id, OLD.merged_into_id, NEW.merged_into_id,
            designer_survivor(OLD.id), designer_survivor(NEW.id),
            designer_survivor(OLD.merged_into_id),
            designer_survivor(NEW.merged_into_id)], NULL)) AS x));
  RETURN NULL;
END
$$;

CREATE TRIGGER designer_collection_list_designer
  AFTER UPDATE OF merged_into_id ON designer
  FOR EACH ROW
  WHEN (OLD.merged_into_id IS DISTINCT FROM NEW.merged_into_id)
  EXECUTE FUNCTION refresh_designer_collection_list_on_designer();

-- collection_city and city -------------------------------------------------

CREATE FUNCTION refresh_designer_collection_list_on_collection_city() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_designer_collection_lists_of_collections(
    array_remove(ARRAY[OLD.collection_id, NEW.collection_id], NULL));
  RETURN NULL;
END
$$;

CREATE TRIGGER designer_collection_list_collection_city
  AFTER INSERT OR UPDATE OR DELETE ON collection_city
  FOR EACH ROW EXECUTE FUNCTION refresh_designer_collection_list_on_collection_city();

CREATE FUNCTION refresh_designer_collection_list_on_city() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_designer_collection_lists_of_collections(ARRAY(
    SELECT cc.collection_id FROM collection_city cc WHERE cc.city_id = NEW.id));
  RETURN NULL;
END
$$;

CREATE TRIGGER designer_collection_list_city
  AFTER UPDATE OF name, country ON city
  FOR EACH ROW
  WHEN ((OLD.name, OLD.country) IS DISTINCT FROM (NEW.name, NEW.country))
  EXECUTE FUNCTION refresh_designer_collection_list_on_city();

-- The existing rows, so a kept Benchmark catalogue is correct after migrating.
INSERT INTO designer_collection_list
SELECT *
  FROM designer_collection_list_rows(
         ARRAY(SELECT d.id FROM designer d WHERE d.merged_into_id IS NULL))
 ORDER BY designer_id, season_year DESC, season_term DESC, collection_id DESC;

ANALYZE designer_collection_list;

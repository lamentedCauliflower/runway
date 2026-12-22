-- Migration 0032: the Image feed's Images and Image Collections, stored and
-- kept current by triggers.
--
-- A page of GET /v1/images is a walk over Image Collections in feed order
-- (newest Season first, then Collection, then Image Collection id) and, inside
-- an Image Collection, over its Images by position. Read from the base tables,
-- each Image of a page costs a probe of image_hidden, two of rendition and two
-- of stored_object, and each Image Collection of the walk the joins of its
-- Collection, Designer and City: about 20 blocks per Image on the newest feed
-- and about 40 on the shuffle, 512 and 1,105 blocks for a page of 25 on the
-- Benchmark's catalogue at scale 0.05. This migration stores what a page reads,
-- so a page is an ordered index range of each table and nothing else.
--
-- Two relations, because the facts they hold have different keys and change at
-- different rates. A single wide row per Image would repeat a Collection's
-- Season, Designer name and City in each of its hundreds of Images, so a rename
-- or a Merge would rewrite them all and a selective filter such as one City
-- would scan Images instead of the few Image Collections that have it.
--
-- Table feed_image: the servable Images
--   One row for each Image that has both a thumbnail and a full Rendition and
--   no row in image_hidden, with what an item of the feed shows of it.
--   Domains
--     image_id              bigint NOT NULL, image.id.
--     image_collection_id   bigint NOT NULL, the id of the Image Collection that
--                           (image.source_id, image.image_collection_ref) names.
--     position              image_position (0005's domain), image.position.
--     thumbnail_*, full_*   the Rendition's sha256 (0006's sha256_digest) and
--                           its stored_object's byte_size, width, height and
--                           content_type, each in 0006's own domain.
--   Candidate keys
--     {image_id}  PRIMARY KEY (feed_image_pkey).
--   Rules
--     A row exists exactly when feed_image_rows(ARRAY[image_id]) returns it:
--     both Renditions, no Hidden Image. Whether the Image Collection and the
--     Collection above it are visible is not stored here: it belongs to
--     feed_image_collection, which a reader joins or walks first. That keeps a
--     Hide of a Collection or Designer from touching a row per Image.
--   Normal form
--     This is a derived relation and it is not normalised: the metadata of a
--     Rendition is a function of its sha256, which is not the key. It repeats
--     stored_object's columns on purpose, so a page reads one row per Image
--     instead of five. stored_object rows are written once and never updated by
--     the Worker, and the trigger below refreshes the rows if one is.
--   Indexes
--     feed_image_image_collection_idx (image_collection_id, position, image_id)
--     serves an Image Collection's Images in order and after a cursor.
--     feed_image_shuffle_idx (image_shuffle_key(image_id), image_id) is 0015's
--     index for the shuffled feed, on this relation.
--
-- Table feed_image_collection: the visible Image Collections
--   One row for each Image Collection that 0012's image_collection_visible
--   admits (its Collection visible, itself not Hidden) and whose Collection's
--   survivor has a visible Designer, with the survivor's facts the feed shows
--   or filters by.
--   Domains
--     image_collection_id  bigint NOT NULL, image_collection.id.
--     kind                 image_collection_kind, image_collection.kind.
--     collection_id        bigint NOT NULL, the survivor of the Image
--                          Collection's Collection (0028's collection_survivor).
--     season_year, season_term, category, gender
--                          the survivor Collection's, in 0003's domains.
--     designer_id          bigint NOT NULL, the survivor of the survivor
--                          Collection's Designer (0031's designer_survivor).
--     designer_name        display_name, that Designer's name.
--     city_id, city_name, city_country
--                          the survivor Collection's City, or null with none.
--   Candidate keys
--     {image_collection_id}  PRIMARY KEY (feed_image_collection_pkey).
--   Rules
--     A row exists exactly when feed_image_collection_rows(collection_ids) with
--     the Image Collection's Collection among the ids returns it, and the rule
--     is the one 0031 stores for visible_collection and visible_designer,
--     computed here from 0012's functions and the base tables, never from
--     those relations or from feed_image, so no trigger depends on another
--     having fired first.
--   Normal form
--     Derived and not normalised: collection_id determines the Season, Designer
--     and City columns without being the key. A Merge or a rename rewrites the
--     rows of one merged tree, a few Image Collections, not their Images.
--   Indexes
--     feed_image_collection_newest_idx in feed order, with -image_collection_id
--     as the last key so that every column is descending and a cursor is one
--     row comparison the index can bound; feed_image_collection_designer_idx
--     is the same order inside one Designer.
--
-- Maintenance
--   Every refresh recomputes what the changed row can affect from the rule
--   functions below, in the transaction of the change. A refresh runs under
--   READ COMMITTED and takes a lock first, so one that waited for it reads what
--   the other committed: a row lock on the Image rows for feed_image (an
--   advisory lock per Image would run out of lock slots in a bulk insert), and
--   a transaction-level advisory lock on the survivor, as 0031 takes, for
--   feed_image_collection. Locks are taken in ascending id order.
--     feed_image: AFTER INSERT on rendition (once per statement, from its
--     transition table, so the Benchmark's seed of 800,000 Renditions is two
--     statements); AFTER UPDATE and DELETE on rendition; AFTER UPDATE of
--     position, source_id or image_collection_ref on image, only when one
--     changed, because the Worker re-writes every listed Image on every crawl;
--     AFTER INSERT and DELETE on image_hidden; AFTER UPDATE on stored_object.
--     An image_collection's (source_id, ref) cannot change while an Image names
--     it (0005's foreign key), so no trigger on image_collection is needed.
--     feed_image_collection: image_collection insert, kind or Collection
--     change; image_collection_hidden; collection Merge, Unmerge, Designer,
--     Season, category or gender change; collection_hidden; collection_city;
--     city name or country; designer Merge, Unmerge or name change;
--     designer_hidden. Each refreshes the merged trees of the Collections it
--     affects, as 0031 does.
--   A Hide of one Image is one row; of an Image Collection, the rows of one
--   tree; of a Collection or Designer, its trees' few Image Collection rows and
--   not their Images.
--
-- Cost
--   A Rendition write adds one lock, one delete and one insert on feed_image:
--   0.12 ms per Image, 2 s for 50,000 Images in one statement.
--   The Worker's Image rewrites add nothing when position and Image Collection
--   are unchanged. Hides and Merges refresh a handful of Image Collection rows
--   per tree. On the Benchmark's catalogue at scale 0.05 a page of 25 Images
--   is 11 blocks from the two relations on the newest feed and 113 on the
--   shuffled feed.
--
-- This migration adds two derived relations and the functions that state their
-- rules. It changes none of the tables it reads: the domains, keys and rules of
-- 0003 to 0006, 0012, 0028 and 0031 stay as they are.

CREATE TABLE feed_image (
  image_id bigint NOT NULL,
  image_collection_id bigint NOT NULL,
  position image_position NOT NULL,
  thumbnail_sha256 sha256_digest NOT NULL,
  thumbnail_byte_size byte_count NOT NULL,
  thumbnail_width pixel_count NOT NULL,
  thumbnail_height pixel_count NOT NULL,
  thumbnail_content_type image_media_type NOT NULL,
  full_sha256 sha256_digest NOT NULL,
  full_byte_size byte_count NOT NULL,
  full_width pixel_count NOT NULL,
  full_height pixel_count NOT NULL,
  full_content_type image_media_type NOT NULL,
  CONSTRAINT feed_image_pkey PRIMARY KEY (image_id),
  CONSTRAINT feed_image_image_id_fkey FOREIGN KEY (image_id)
    REFERENCES image (id) ON DELETE CASCADE,
  CONSTRAINT feed_image_image_collection_id_fkey FOREIGN KEY (image_collection_id)
    REFERENCES image_collection (id) ON DELETE CASCADE
);

CREATE INDEX feed_image_image_collection_idx
  ON feed_image (image_collection_id, position, image_id);

CREATE INDEX feed_image_shuffle_idx
  ON feed_image (image_shuffle_key(image_id), image_id);

CREATE TABLE feed_image_collection (
  image_collection_id bigint NOT NULL,
  kind image_collection_kind NOT NULL,
  collection_id bigint NOT NULL,
  season_year season_year NOT NULL,
  season_term season_term NOT NULL,
  category category NOT NULL,
  gender gender NOT NULL,
  designer_id bigint NOT NULL,
  designer_name display_name NOT NULL,
  city_id integer,
  city_name place_name,
  city_country place_name,
  CONSTRAINT feed_image_collection_pkey PRIMARY KEY (image_collection_id),
  CONSTRAINT feed_image_collection_image_collection_id_fkey
    FOREIGN KEY (image_collection_id)
    REFERENCES image_collection (id) ON DELETE CASCADE
);

CREATE INDEX feed_image_collection_newest_idx
  ON feed_image_collection
     (season_year DESC, season_term DESC, collection_id DESC,
      (-image_collection_id) DESC);

CREATE INDEX feed_image_collection_designer_idx
  ON feed_image_collection
     (designer_id, season_year DESC, season_term DESC, collection_id DESC,
      (-image_collection_id) DESC);

-- The rule of feed_image for the given Images: the rows the table must hold.
CREATE FUNCTION feed_image_rows(image_ids bigint[]) RETURNS SETOF feed_image
  LANGUAGE sql STABLE
AS $$
  SELECT i.id, ic.id, i.position,
         rt.sha256, st.byte_size, st.width, st.height, st.content_type,
         rf.sha256, sf.byte_size, sf.width, sf.height, sf.content_type
    FROM unnest($1) AS u (id)
    JOIN image i ON i.id = u.id
    JOIN image_collection ic
      ON ic.source_id = i.source_id AND ic.ref = i.image_collection_ref
    JOIN rendition rt
      ON rt.image_id = i.id AND rt.kind = 'thumbnail'::rendition_kind
    JOIN stored_object st ON st.sha256 = rt.sha256
    JOIN rendition rf
      ON rf.image_id = i.id AND rf.kind = 'full'::rendition_kind
    JOIN stored_object sf ON sf.sha256 = rf.sha256
   WHERE NOT EXISTS (SELECT 1 FROM image_hidden h WHERE h.image_id = i.id)
$$;

-- The rule of feed_image_collection for the Image Collections of the given
-- Collections, each Collection taken as a member of its Merge tree.
CREATE FUNCTION feed_image_collection_rows(collection_ids bigint[])
  RETURNS SETOF feed_image_collection
  LANGUAGE sql STABLE
AS $$
  SELECT ic.id, ic.kind, s.id, s.season_year, s.season_term, s.category, s.gender,
         d.id, d.name, ct.id, ct.name, ct.country
    FROM unnest($1) AS u (id)
    JOIN image_collection ic ON ic.collection_id = u.id
    JOIN collection s ON s.id = collection_survivor(u.id)
    JOIN designer d ON d.id = designer_survivor(s.designer_id)
    LEFT JOIN collection_city cc ON cc.collection_id = s.id
    LEFT JOIN city ct ON ct.id = cc.city_id
   WHERE collection_visible(u.id)
     AND designer_visible(s.designer_id)
     AND NOT EXISTS (
       SELECT 1 FROM image_collection_hidden h WHERE h.image_collection_id = ic.id
     )
$$;

-- Recompute feed_image for the given Images. The row locks serialise two
-- writers of one Image, such as the two Renditions of an Image written by two
-- Worker transactions: the later one reads the other's committed Rendition.
CREATE FUNCTION refresh_feed_images(image_ids bigint[]) RETURNS void
  LANGUAGE plpgsql
  -- Planned once, not per call: the custom plans of this INSERT cost 2 ms of
  -- planning each, the generic plan 0.1 ms for one Image.
  SET plan_cache_mode = force_generic_plan
AS $$
DECLARE
  ids bigint[];
BEGIN
  ids := ARRAY(SELECT DISTINCT u.id FROM unnest($1) AS u (id));

  PERFORM 1
     FROM unnest(ids) AS u (id)
     JOIN image i ON i.id = u.id
    ORDER BY i.id
      FOR NO KEY UPDATE OF i;

  DELETE FROM feed_image f
   USING unnest(ids) AS u (id)
   WHERE f.image_id = u.id;

  -- The rule of feed_image_rows, written out so that the generic plan probes
  -- the indexes.
  INSERT INTO feed_image
  SELECT i.id, ic.id, i.position,
         rt.sha256, st.byte_size, st.width, st.height, st.content_type,
         rf.sha256, sf.byte_size, sf.width, sf.height, sf.content_type
    FROM unnest(ids) AS u (id)
    JOIN image i ON i.id = u.id
    JOIN image_collection ic
      ON ic.source_id = i.source_id AND ic.ref = i.image_collection_ref
    JOIN rendition rt
      ON rt.image_id = i.id AND rt.kind = 'thumbnail'::rendition_kind
    JOIN stored_object st ON st.sha256 = rt.sha256
    JOIN rendition rf
      ON rf.image_id = i.id AND rf.kind = 'full'::rendition_kind
    JOIN stored_object sf ON sf.sha256 = rf.sha256
   WHERE NOT EXISTS (SELECT 1 FROM image_hidden h WHERE h.image_id = i.id);
END
$$;

-- Recompute feed_image_collection for the whole merged tree the Collection
-- belongs to.
CREATE FUNCTION refresh_feed_image_collection(root bigint) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  survivor bigint;
  members bigint[];
BEGIN
  survivor := collection_survivor($1);
  IF survivor IS NULL THEN
    RETURN;
  END IF;

  PERFORM pg_advisory_xact_lock(
    hashtextextended('runway.feed_image_collection:' || survivor::text, 0));

  members := ARRAY(SELECT t.collection_id FROM collection_merged_tree(survivor) t);

  DELETE FROM feed_image_collection f
   USING image_collection ic
   WHERE ic.id = f.image_collection_id
     AND ic.collection_id = ANY (members);

  INSERT INTO feed_image_collection
  SELECT * FROM feed_image_collection_rows(members);
END
$$;

-- Refresh several Collection trees in ascending survivor id order.
CREATE FUNCTION refresh_feed_image_collection_trees(roots bigint[]) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  FOR target IN
    SELECT DISTINCT collection_survivor(r) AS id
      FROM unnest(roots) AS r
     ORDER BY id
  LOOP
    IF target IS NOT NULL THEN
      PERFORM refresh_feed_image_collection(target);
    END IF;
  END LOOP;
END
$$;

-- Refresh the Collection trees of every Collection of the Designers in the
-- given Designers' merged trees, in ascending survivor id order.
CREATE FUNCTION refresh_feed_image_collection_trees_of_designers(roots bigint[])
  RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  target bigint;
BEGIN
  FOR target IN
    SELECT DISTINCT collection_survivor(c.id) AS id
      FROM unnest(roots) AS r
      CROSS JOIN LATERAL designer_merged_tree(designer_survivor(r)) AS dt
      JOIN collection c ON c.designer_id = dt.designer_id
     ORDER BY id
  LOOP
    IF target IS NOT NULL THEN
      PERFORM refresh_feed_image_collection(target);
    END IF;
  END LOOP;
END
$$;

-- feed_image ---------------------------------------------------------------

-- Renditions written together, once per statement.
CREATE FUNCTION refresh_feed_image_on_rendition_insert() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_images(ARRAY(SELECT DISTINCT n.image_id FROM new_renditions n));
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_rendition_insert
  AFTER INSERT ON rendition
  REFERENCING NEW TABLE AS new_renditions
  FOR EACH STATEMENT EXECUTE FUNCTION refresh_feed_image_on_rendition_insert();

CREATE FUNCTION refresh_feed_image_on_rendition_change() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    PERFORM refresh_feed_images(ARRAY[OLD.image_id]);
  ELSE
    PERFORM refresh_feed_images(ARRAY[OLD.image_id, NEW.image_id]);
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_rendition_update
  AFTER UPDATE ON rendition
  FOR EACH ROW
  WHEN ((OLD.image_id, OLD.kind, OLD.sha256) IS DISTINCT FROM (NEW.image_id, NEW.kind, NEW.sha256))
  EXECUTE FUNCTION refresh_feed_image_on_rendition_change();

CREATE TRIGGER feed_image_rendition_delete
  AFTER DELETE ON rendition
  FOR EACH ROW EXECUTE FUNCTION refresh_feed_image_on_rendition_change();

-- An Image that moves, or whose position changes.
CREATE FUNCTION refresh_feed_image_on_image() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_images(ARRAY[NEW.id]);
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_image
  AFTER UPDATE OF position, source_id, image_collection_ref ON image
  FOR EACH ROW
  WHEN ((OLD.position, OLD.source_id, OLD.image_collection_ref)
        IS DISTINCT FROM (NEW.position, NEW.source_id, NEW.image_collection_ref))
  EXECUTE FUNCTION refresh_feed_image_on_image();

CREATE FUNCTION refresh_feed_image_on_image_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_images(ARRAY[COALESCE(NEW.image_id, OLD.image_id)]);
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_image_hidden
  AFTER INSERT OR DELETE ON image_hidden
  FOR EACH ROW EXECUTE FUNCTION refresh_feed_image_on_image_hidden();

-- A stored object whose metadata changes changes every Rendition that names it.
CREATE FUNCTION refresh_feed_image_on_stored_object() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_images(ARRAY(
    SELECT r.image_id FROM rendition r WHERE r.sha256 IN (OLD.sha256, NEW.sha256)
  ));
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_stored_object
  AFTER UPDATE ON stored_object
  FOR EACH ROW
  WHEN (OLD IS DISTINCT FROM NEW)
  EXECUTE FUNCTION refresh_feed_image_on_stored_object();

-- feed_image_collection ----------------------------------------------------

CREATE FUNCTION refresh_feed_image_collection_on_image_collection() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM refresh_feed_image_collection_trees(ARRAY[NEW.collection_id]);
  ELSE
    PERFORM refresh_feed_image_collection_trees(
      ARRAY[OLD.collection_id, NEW.collection_id]);
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_collection_image_collection_insert
  AFTER INSERT ON image_collection
  FOR EACH ROW EXECUTE FUNCTION refresh_feed_image_collection_on_image_collection();

CREATE TRIGGER feed_image_collection_image_collection_update
  AFTER UPDATE OF kind, collection_id ON image_collection
  FOR EACH ROW
  WHEN ((OLD.kind, OLD.collection_id) IS DISTINCT FROM (NEW.kind, NEW.collection_id))
  EXECUTE FUNCTION refresh_feed_image_collection_on_image_collection();

CREATE FUNCTION refresh_feed_image_collection_on_image_collection_hidden()
  RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_image_collection_trees(ARRAY(
    SELECT ic.collection_id
      FROM image_collection ic
     WHERE ic.id = COALESCE(NEW.image_collection_id, OLD.image_collection_id)
  ));
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_collection_image_collection_hidden
  AFTER INSERT OR DELETE ON image_collection_hidden
  FOR EACH ROW
  EXECUTE FUNCTION refresh_feed_image_collection_on_image_collection_hidden();

-- A Collection that is merged, unmerged, given to another Designer, or whose
-- Season, category or gender changes refreshes its old and new trees.
CREATE FUNCTION refresh_feed_image_collection_on_collection() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_image_collection_trees(
    array_remove(ARRAY[OLD.merged_into_id, NEW.id], NULL));
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_collection_collection
  AFTER UPDATE OF merged_into_id, designer_id, season_year, season_term, category, gender
  ON collection
  FOR EACH ROW
  WHEN ((OLD.merged_into_id, OLD.designer_id, OLD.season_year, OLD.season_term,
         OLD.category, OLD.gender)
        IS DISTINCT FROM
        (NEW.merged_into_id, NEW.designer_id, NEW.season_year, NEW.season_term,
         NEW.category, NEW.gender))
  EXECUTE FUNCTION refresh_feed_image_collection_on_collection();

CREATE FUNCTION refresh_feed_image_collection_on_collection_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_image_collection_trees(
    ARRAY[COALESCE(NEW.collection_id, OLD.collection_id)]);
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_collection_collection_hidden
  AFTER INSERT OR DELETE ON collection_hidden
  FOR EACH ROW EXECUTE FUNCTION refresh_feed_image_collection_on_collection_hidden();

CREATE FUNCTION refresh_feed_image_collection_on_collection_city() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_image_collection_trees(
    array_remove(ARRAY[OLD.collection_id, NEW.collection_id], NULL));
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_collection_collection_city
  AFTER INSERT OR UPDATE OR DELETE ON collection_city
  FOR EACH ROW EXECUTE FUNCTION refresh_feed_image_collection_on_collection_city();

CREATE FUNCTION refresh_feed_image_collection_on_city() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_image_collection_trees(ARRAY(
    SELECT cc.collection_id FROM collection_city cc WHERE cc.city_id = NEW.id
  ));
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_collection_city
  AFTER UPDATE OF name, country ON city
  FOR EACH ROW
  WHEN ((OLD.name, OLD.country) IS DISTINCT FROM (NEW.name, NEW.country))
  EXECUTE FUNCTION refresh_feed_image_collection_on_city();

-- A Designer Merge, Unmerge or rename changes the survivor and name of the
-- Collections of its old and new Designer trees.
CREATE FUNCTION refresh_feed_image_collection_on_designer() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_image_collection_trees_of_designers(
    array_remove(ARRAY[OLD.merged_into_id, NEW.id], NULL));
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_collection_designer
  AFTER UPDATE OF merged_into_id, name ON designer
  FOR EACH ROW
  WHEN ((OLD.merged_into_id, OLD.name) IS DISTINCT FROM (NEW.merged_into_id, NEW.name))
  EXECUTE FUNCTION refresh_feed_image_collection_on_designer();

CREATE FUNCTION refresh_feed_image_collection_on_designer_hidden() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM refresh_feed_image_collection_trees_of_designers(
    ARRAY[COALESCE(NEW.designer_id, OLD.designer_id)]);
  RETURN NULL;
END
$$;

CREATE TRIGGER feed_image_collection_designer_hidden
  AFTER INSERT OR DELETE ON designer_hidden
  FOR EACH ROW EXECUTE FUNCTION refresh_feed_image_collection_on_designer_hidden();

-- The existing rows, so a kept Benchmark catalogue is correct after migrating.
-- The Images go in by Image Collection and position, as a page reads them.
INSERT INTO feed_image_collection
SELECT * FROM feed_image_collection_rows(ARRAY(SELECT c.id FROM collection c));

INSERT INTO feed_image
SELECT *
  FROM feed_image_rows(ARRAY(SELECT i.id FROM image i))
 ORDER BY image_collection_id, position, image_id;

ANALYZE feed_image, feed_image_collection;

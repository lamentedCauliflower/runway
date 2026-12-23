-- Migration 0039: the Image batch's items, stored whole and kept current by
-- triggers.
--
-- GET /v1/images/batch reads up to 100 Images by id. Through 0032's two
-- relations each Image is two probes: its feed_image row and its Image
-- Collection's feed_image_collection row: 4 blocks with a hash index on each (a
-- bucket page and a heap page), 384 blocks for the Benchmark's 100 ids at scale
-- 0.05 and about 100 microseconds of execution. This migration stores the join,
-- so an Image is one probe of one row: 2 blocks, 190 for the 100 ids and about
-- 50 microseconds. The base tables read 7,092 blocks for the same ids.
--
-- Table image_batch_item: the servable Images with what their item shows
--   One row for each Image that has a feed_image row whose Image Collection has
--   a feed_image_collection row: both Renditions, not Hidden, and an Image
--   Collection, Collection and Designer that are visible. It is the join of
--   the two relations, so the batch reads exactly the Images it returned
--   before.
--   Domains
--     image_id, position, thumbnail_*, full_*  feed_image's, in its domains.
--     image_collection_id                       feed_image's.
--     kind, collection_id, designer_id, designer_name, season_year,
--     season_term, category, gender, city_id, city_name, city_country
--                                               feed_image_collection's, in its
--                                               domains.
--   Candidate keys
--     {image_id}  PRIMARY KEY (image_batch_item_pkey).
--   Rules
--     A row exists exactly when image_batch_item_rows(ARRAY[image_id]) returns
--     it: the feed_image row of the Image joined to the feed_image_collection
--     row of its Image Collection.
--   Normal form
--     Derived and not normalised, on purpose: image_collection_id determines
--     the columns of feed_image_collection without being the key, so a Designer
--     rename, a Hide or a Merge rewrites every row of the Images under it, 855
--     on average and 6,927 for the largest Designer at scale 0.05. That is the
--     write cost of reading one row instead of two: see Cost.
--   Indexes
--     image_batch_item_image_id_hash_idx, a hash index on image_id, which the
--     batch reads in 2 blocks (a bucket page and the heap page) where the
--     primary key's B-tree, three levels deep at 400,000 rows, reads 4;
--     image_batch_item_image_collection_idx on image_collection_id finds the
--     rows to rewrite when an Image Collection's facts change. The primary key
--     stays: it is the candidate key.
--
-- Maintenance
--   Every refresh recomputes what the changed row can affect from
--   image_batch_item_rows, in the transaction of the change, under a lock that
--   serialises it with every other refresh that can touch the same rows, so a
--   refresh that waited reads what the other committed, as 0031's and 0032's
--   refreshes do (READ COMMITTED). The lock is an advisory lock on the Image
--   Collection's bucket, image_collection_id modulo 1,024, so a bulk write that
--   reaches 56,000 Image Collections takes at most 1,024 of them, and they are
--   taken in ascending bucket order. Two transactions that write the same
--   bucket therefore never interleave: if a Rendition insert and a Hide of the
--   Image Collection's Designer overlap, the later one waits for the lock and
--   then reads the other's committed rows, so the row ends up with the new
--   facts whichever came first. The row writes of a refresh are all made under
--   the lock; no foreign key is declared, because a cascade would delete a row
--   outside it.
--     feed_image: statement triggers with transition tables for INSERT, UPDATE
--     and DELETE, so a bulk insert of 400,000 Images refreshes once. They
--     rewrite the rows of the Images changed.
--     feed_image_collection: the same, for the rows of every Image of the Image
--     Collections changed, found through feed_image_page_idx. 0032's refresh of
--     a Merge tree deletes its rows and inserts them again, so this refresh runs
--     twice for each Image Collection of the tree, once removing the rows and
--     once writing them back.
--   The triggers read only feed_image and feed_image_collection, which hold the
--   rules of Hide, Merge and Rendition completeness, so none of those rules is
--   written again here.
--
-- Cost
--   Reading one row instead of two makes writes pay: see the README for the
--   measured times. Every Rendition write and every Hide, Unhide, Merge,
--   Unmerge or rename of a Designer, Collection or Image Collection rewrites
--   one row for each Image it reaches, besides the rows of 0032, 0033 and the
--   others, and the table holds about 250 bytes for each servable Image: 86 MB
--   of heap and 22 MB of indexes for 349,673 rows at scale 0.05. Deadlocks
--   follow the pattern of the advisory locks of 0028, 0031 and 0032: two
--   transactions that take buckets in ascending order within one refresh but not
--   across the refreshes of one transaction can deadlock, and Postgres aborts
--   one of them.
--
-- This migration adds one derived relation and the functions that state its
-- rule. It changes none of the tables it reads.

CREATE TABLE image_batch_item (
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
  kind image_collection_kind NOT NULL,
  collection_id bigint NOT NULL,
  designer_id bigint NOT NULL,
  designer_name display_name NOT NULL,
  season_year season_year NOT NULL,
  season_term season_term NOT NULL,
  category category NOT NULL,
  gender gender NOT NULL,
  city_id integer,
  city_name place_name,
  city_country place_name,
  CONSTRAINT image_batch_item_pkey PRIMARY KEY (image_id)
);

CREATE INDEX image_batch_item_image_id_hash_idx
  ON image_batch_item USING hash (image_id);

CREATE INDEX image_batch_item_image_collection_idx
  ON image_batch_item (image_collection_id);

-- The rule of image_batch_item for the given Images: the rows the table must
-- hold.
CREATE FUNCTION image_batch_item_rows(image_ids bigint[])
  RETURNS SETOF image_batch_item
  LANGUAGE sql STABLE
AS $$
  SELECT fi.image_id, fi.image_collection_id, fi.position,
         fi.thumbnail_sha256, fi.thumbnail_byte_size, fi.thumbnail_width,
         fi.thumbnail_height, fi.thumbnail_content_type,
         fi.full_sha256, fi.full_byte_size, fi.full_width, fi.full_height,
         fi.full_content_type,
         fic.kind, fic.collection_id, fic.designer_id, fic.designer_name,
         fic.season_year, fic.season_term, fic.category, fic.gender,
         fic.city_id, fic.city_name, fic.city_country
    FROM unnest($1) AS u (id)
    JOIN feed_image fi ON fi.image_id = u.id
    JOIN feed_image_collection fic
      ON fic.image_collection_id = fi.image_collection_id
$$;

-- Take the locks of the given Image Collections' buckets, in ascending order.
CREATE FUNCTION lock_image_batch_items(image_collection_ids bigint[]) RETURNS void
  LANGUAGE plpgsql
AS $$
DECLARE
  bucket bigint;
BEGIN
  FOR bucket IN
    SELECT DISTINCT u.id % 1024 AS bucket
      FROM unnest($1) AS u (id)
     ORDER BY bucket
  LOOP
    PERFORM pg_advisory_xact_lock(
      hashtextextended('runway.image_batch_item:' || bucket::text, 0));
  END LOOP;
END
$$;

-- Rewrite the rows of the given Images, under the lock of their Image
-- Collections. The lock comes first and the writes after it, as separate
-- statements, so that the statements that read feed_image_collection take
-- their snapshot after a refresh that held the lock has committed.
CREATE FUNCTION refresh_image_batch_items(image_ids bigint[],
                                          image_collection_ids bigint[])
  RETURNS void
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM lock_image_batch_items($2);

  DELETE FROM image_batch_item b WHERE b.image_id = ANY ($1);

  INSERT INTO image_batch_item
  SELECT * FROM image_batch_item_rows($1);
END
$$;

-- feed_image ---------------------------------------------------------------

CREATE FUNCTION refresh_image_batch_item_on_feed_image() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    PERFORM refresh_image_batch_items(
      ARRAY(SELECT n.image_id FROM new_rows n),
      ARRAY(SELECT DISTINCT n.image_collection_id FROM new_rows n));
  ELSIF TG_OP = 'DELETE' THEN
    PERFORM refresh_image_batch_items(
      ARRAY(SELECT o.image_id FROM old_rows o),
      ARRAY(SELECT DISTINCT o.image_collection_id FROM old_rows o));
  ELSE
    PERFORM refresh_image_batch_items(
      ARRAY(SELECT n.image_id FROM new_rows n
            UNION SELECT o.image_id FROM old_rows o),
      ARRAY(SELECT n.image_collection_id FROM new_rows n
            UNION SELECT o.image_collection_id FROM old_rows o));
  END IF;
  RETURN NULL;
END
$$;

CREATE TRIGGER image_batch_item_feed_image_insert
  AFTER INSERT ON feed_image
  REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_image_batch_item_on_feed_image();

CREATE TRIGGER image_batch_item_feed_image_update
  AFTER UPDATE ON feed_image
  REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_image_batch_item_on_feed_image();

CREATE TRIGGER image_batch_item_feed_image_delete
  AFTER DELETE ON feed_image
  REFERENCING OLD TABLE AS old_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_image_batch_item_on_feed_image();

-- feed_image_collection ----------------------------------------------------

-- Every Image of the Image Collections whose row changed: the rows are removed
-- when the row is gone and written again when it is back or has other facts.
CREATE FUNCTION refresh_image_batch_item_on_feed_image_collection() RETURNS trigger
  LANGUAGE plpgsql
AS $$
DECLARE
  collections bigint[];
BEGIN
  IF TG_OP = 'INSERT' THEN
    collections := ARRAY(SELECT n.image_collection_id FROM new_rows n);
  ELSIF TG_OP = 'DELETE' THEN
    collections := ARRAY(SELECT o.image_collection_id FROM old_rows o);
  ELSE
    collections := ARRAY(SELECT n.image_collection_id FROM new_rows n
                         UNION SELECT o.image_collection_id FROM old_rows o);
  END IF;

  PERFORM lock_image_batch_items(collections);

  DELETE FROM image_batch_item b WHERE b.image_collection_id = ANY (collections);

  INSERT INTO image_batch_item
  SELECT * FROM image_batch_item_rows(ARRAY(
    SELECT fi.image_id
      FROM feed_image fi
     WHERE fi.image_collection_id = ANY (collections)));
  RETURN NULL;
END
$$;

CREATE TRIGGER image_batch_item_feed_image_collection_insert
  AFTER INSERT ON feed_image_collection
  REFERENCING NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_image_batch_item_on_feed_image_collection();

CREATE TRIGGER image_batch_item_feed_image_collection_update
  AFTER UPDATE ON feed_image_collection
  REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_image_batch_item_on_feed_image_collection();

CREATE TRIGGER image_batch_item_feed_image_collection_delete
  AFTER DELETE ON feed_image_collection
  REFERENCING OLD TABLE AS old_rows
  FOR EACH STATEMENT
  EXECUTE FUNCTION refresh_image_batch_item_on_feed_image_collection();

-- The existing rows, so a kept Benchmark catalogue is correct after migrating.
INSERT INTO image_batch_item
SELECT *
  FROM image_batch_item_rows(ARRAY(SELECT fi.image_id FROM feed_image fi))
 ORDER BY image_id;

ANALYZE image_batch_item;

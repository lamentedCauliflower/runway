-- Migration 0038: the index that serves the Image Collection probe of an Image
-- Collection's Images in two blocks.
--
-- GET /v1/image-collections/{id}/images reads the Image Collection's one
-- feed_image_collection row, by image_collection_id, besides its range of
-- feed_image. Through feed_image_collection_pkey (a B-tree) the probe reads a
-- root page, a leaf page and the heap page: 3 blocks. A hash index reads the
-- bucket page and the heap page: 2 blocks, and its metapage, which stays in
-- shared buffers. The planner prefers it for this equality lookup, so a page of
-- 25 Images is 7 blocks, 5 for the range of feed_image_page_idx (0036) and 2
-- for the probe, where it was 8 (the Benchmark's catalogue at scale 0.05). The
-- tree is one level deeper at the default scale, and the hash stays at 2.
--
-- feed_image_collection_pkey stays: it is the table's candidate key, and the
-- cascade from image_collection and the refreshes of 0032 use it. The hash
-- index is only a second way to read the same key, so no key, domain or rule
-- changes. A hash index is WAL-logged since PostgreSQL 10 and is rebuilt, never
-- left stale, by a restore or a replica. The table has one row for each visible
-- Image Collection, 56,000 at the default scale, so a plain CREATE INDEX holds
-- its writes only briefly, as 0032's own indexes did when it created it, and
-- the cost of keeping the index is one more entry in the delete and insert that
-- each refresh of an Image Collection already makes.
--
-- This migration adds no table, so there are no domains, candidate keys or join
-- dependencies to state, and it enforces no rule: it only makes a read path
-- fast.

CREATE INDEX feed_image_collection_hash_idx
  ON feed_image_collection USING hash (image_collection_id);

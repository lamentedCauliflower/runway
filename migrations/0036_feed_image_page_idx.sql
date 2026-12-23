-- no-transaction
-- Migration 0036: the index that serves an Image Collection's Images from the
-- index alone.
--
-- GET /v1/image-collections/{id}/images reads one range of feed_image: the rows
-- of one Image Collection in (position, image_id) order after a cursor, 26 for
-- a page of 25. With 0032's feed_image_image_collection_idx the range is read
-- from the index and then 26 heap rows, one block each, because the Worker
-- writes an Image Collection's Images in no order that clusters them: 32 blocks
-- for a page, 26 of them heap. feed_image_page_idx has the same three key
-- columns and also stores the ten columns an item shows of its Renditions, so
-- the range is an index-only scan: 8 blocks for the same page, none of them
-- heap (the Benchmark's catalogue at scale 0.05, on a vacuumed table), and 8
-- reads against 32 when the blocks are not in shared_buffers.
--
-- The index serves every read the old one served, since its leading columns are
-- the same, so migration 0037 drops feed_image_image_collection_idx and the
-- table keeps one index of that shape, not two.
--
-- The cost is in size and in writes: the index holds each row's Rendition
-- columns again, 73 MB against 19 MB at scale 0.05 (about 4x), and an insert
-- into feed_image writes a 4x wider entry. A row of feed_image is never updated
-- in place (0032's refresh deletes and inserts it), so no update that was
-- HOT before stops being HOT. An index-only scan reads the heap for a page that
-- is not marked all-visible in the visibility map, so a row written since the
-- last vacuum costs one heap fetch until autovacuum visits its page; the answer
-- is the same.
--
-- feed_image holds millions of rows, so the index is built CONCURRENTLY, which
-- does not lock out the deployed Worker's writes. sqlx sends a file as one
-- simple query, and two statements in that message would run in one
-- transaction, which CREATE INDEX CONCURRENTLY refuses, so this file holds
-- exactly one statement and its first line is -- no-transaction. The index is
-- plain, never IF NOT EXISTS: a skipped invalid index would let the migration
-- record success while leaving the route reading the heap. The harness fails on
-- any invalid index.
--
-- This migration adds no table, so there are no domains, candidate keys or join
-- dependencies to state, and it enforces no rule: it only makes a read path
-- fast. The columns it stores are 0032's feed_image columns, in their domains.

CREATE INDEX CONCURRENTLY feed_image_page_idx
  ON feed_image (image_collection_id, position, image_id)
  INCLUDE (thumbnail_sha256, thumbnail_byte_size, thumbnail_width,
           thumbnail_height, thumbnail_content_type,
           full_sha256, full_byte_size, full_width, full_height,
           full_content_type);

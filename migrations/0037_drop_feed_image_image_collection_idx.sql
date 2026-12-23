-- Migration 0037: drop the index 0036's feed_image_page_idx replaces.
--
-- feed_image_image_collection_idx (0032) is on (image_collection_id, position,
-- image_id). feed_image_page_idx has the same three key columns, in the same
-- order, and stores ten more, so every range the old index served is served by
-- the new one, as an index-only scan. Keeping both would make every write to
-- feed_image maintain two indexes of one order for nothing.
--
-- This migration adds no table, so there are no domains, candidate keys or join
-- dependencies to state, and it enforces no rule. Dropping an index takes a
-- short lock on feed_image; it is its own migration because 0036's CREATE INDEX
-- CONCURRENTLY must be the only statement of its file.

DROP INDEX feed_image_image_collection_idx;

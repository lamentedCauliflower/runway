-- Migration 0014: a fixed pseudo-random order over Images, from their ids.
--
-- The Catalogue API's shuffled home feed needs one varied order over all
-- Images that keyset pagination can walk stably: the same walk returns the same
-- pages, and no Image repeats across them. The order is the sha256 of an
-- Image's id, its first 8 bytes read as a big-endian signed 64-bit integer, so
-- it needs no stored column and no backfill, and it writes nothing to image.
--
-- image_shuffle_key(bigint) returns bigint: the first 8 bytes of
-- sha256(int8send(id)) as the bit pattern of a bigint. int8send gives the id's
-- big-endian bytes, and every function it calls (int8send, sha256, substr,
-- encode) is IMMUTABLE, so the key is the same on every platform and
-- PostgreSQL version. It is STRICT, so a NULL id has a NULL key, and PARALLEL
-- SAFE, so a parallel plan may compute it.
--
-- The order is by (image_shuffle_key(id), id). It is total: two distinct
-- Images have distinct ids, and id breaks the tie when two keys collide, which
-- a 64-bit digest may. The page query walks it from a cursor:
--
--   -- first page from the seed's start key $1; later pages from the last (key, id) seen
--   SELECT id FROM image
--    WHERE (image_shuffle_key(id), id) > ($1, $2)
--    ORDER BY image_shuffle_key(id), id
--    LIMIT $3
--
-- The walk wraps to the lowest key after the highest, and stops on reaching the
-- start again. How a seed maps to a start key is the backend's choice.
-- Visibility and "both Renditions stored" are filters the backend applies
-- while walking.
--
-- This migration adds no table, so there are no domains, candidate keys or join
-- dependencies to state. It enforces no rule beyond the function's own
-- definition: the order is a computation over ids, not a constraint.

CREATE FUNCTION image_shuffle_key(bigint) RETURNS bigint
  LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE
  AS $$ SELECT ('x' || encode(substr(sha256(int8send($1)), 1, 8), 'hex'))::bit(64)::bigint $$;

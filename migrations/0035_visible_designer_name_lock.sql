-- Migration 0035: a rename takes the lock of the Merge tree it renames in.
--
-- 0034 rewrites visible_designer.survivor_name on a rename (an AFTER trigger
-- on designer) and fills it on every insert (a BEFORE trigger), both without a
-- lock. Take a rename of survivor S under READ COMMITTED while a Merge of X
-- into S is open: the Merge has deleted X's row and inserted a new one, whose
-- BEFORE trigger read S's old name; the rename's UPDATE waits on the rows it
-- found, skips the old row once the Merge commits and never sees the new one,
-- so X keeps the old name until S is renamed again.
--
-- 0031's refresh takes the advisory lock 'runway.visible_designer:<survivor>'
-- before it deletes and inserts the rows of a tree, and holds it to the end of
-- its transaction. The rename now takes the same lock before its UPDATE:
--   rename first   the Merge's refresh waits, then reads the new name in its
--                  BEFORE trigger (a statement started after the wait sees the
--                  committed rename);
--   Merge first    the rename waits, then its UPDATE (a new statement) sees the
--                  Merge's committed rows.
-- A rename of a Designer that is not a survivor has no row to rewrite; it takes
-- the lock too, which costs nothing. This migration changes no table.

CREATE OR REPLACE FUNCTION rename_visible_designer_survivor() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM pg_advisory_xact_lock(
    hashtextextended('runway.visible_designer:' || NEW.id::text, 0));
  UPDATE visible_designer vd
     SET survivor_name = NEW.name
   WHERE vd.survivor_id = NEW.id;
  RETURN NULL;
END
$$;

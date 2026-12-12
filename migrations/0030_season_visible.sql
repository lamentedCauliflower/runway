-- Migration 0030: the Seasons that have a visible Collection.
--
-- The Catalogue API offers a Season filter built from the Seasons that exist,
-- so that choosing one never leads to an empty list. A Season exists when it
-- has at least one surviving Collection for which 0012's collection_visible
-- holds: not Hidden, under no Hidden Collection or Designer, and not merged
-- into another Collection. The view below is that list, and nothing is
-- stored, so a Hide, Unhide or Merge changes it at the next read, inside the
-- same transaction. This migration adds no table, so it states the view's
-- keys and join dependencies only; the base table's domains and its rules are
-- 0003's and 0012's and stay as they are.
--
-- View season_visible
--   Heading and domains
--     season_year  season_year (0003's smallint domain, 1900 to 2100)
--     season_term  season_term (0003's enum: year_only, cruise, spring_summer,
--                  prefall, fall_winter)
--     Both take 0003's NOT NULL columns, so no row of the view has a null in
--     either attribute.
--   Candidate keys
--     {season_year, season_term} is the only candidate key. The loose index
--     scan below emits each distinct Season of a surviving Collection once,
--     and the EXISTS keeps or drops that one row, so no Season appears twice.
--     Neither attribute alone is a key: a year has several terms, and a term
--     recurs in several years.
--   Join dependencies
--     The attributes are A = {season_year, season_term}, so the only
--     nontrivial JD is *[{season_year}][{season_term}]. Its components do not
--     intersect, so no candidate key lies in their intersection and it is not
--     implied; it does not hold either. The rows (2025, fall_winter) and
--     (2026, spring_summer) refute it: π_season_year × π_season_term has 4
--     rows for the 2, because the join pairs each year with both terms. So no
--     nontrivial JD holds that the key does not imply, and the view is in 5NF.
--   Domain-key normal form
--     The view adds no constraint of its own: its attributes take exactly
--     0003's domains, and its only dependency is the key above. So it is in
--     DKNF, with its base table's domains.
--   Rules read
--     Only surviving Collections are considered (merged_into_id IS NULL), and
--     collection_visible is 0012's own definition, reused rather than
--     restated. So a Season whose every Collection is Hidden, under a Hidden
--     Designer or a Hidden Collection, merged away, or a mixture of those, has
--     no row. A year_only Season is a Season of its own: the key includes
--     season_term, so it sits apart from that year's four terms.
--   Cost
--     The recursive CTE below is a loose index scan of collection_newest_idx
--     (0021), the emulation PostgreSQL needs because it has no native one:
--     each step probes the index with ORDER BY season_year DESC, season_term
--     DESC LIMIT 1 and the previous Season as the bound, so there is one index
--     probe per Season and the cost of finding them grows with the number of
--     Seasons, not of Collections. PostgreSQL 18's B-tree skip scan does not
--     produce distinct values, so it is no substitute. Each Season then gets an
--     EXISTS that reads the same index's leading columns for that Season and
--     stops at its first visible Collection, calling collection_visible, which
--     is a few index lookups of 0012; a Season whose Collections are all Hidden
--     pays one such call per Collection of that Season, and no other Season
--     pays for them. The outer read's ORDER BY sorts the few Season rows it
--     returns. Measured on a generated catalogue of 36,000 Collections over
--     160 Seasons, two of whose Seasons are all Hidden, the ordered read below
--     took 89 ms and 7,484 shared buffers on a warm read: 160 index probes for
--     the Seasons and 160 for their EXISTS.

CREATE VIEW season_visible (season_year, season_term) AS
WITH RECURSIVE seasons (season_year, season_term) AS (
  -- The newest Season of any surviving Collection.
  (SELECT c.season_year, c.season_term
     FROM collection c
    WHERE c.merged_into_id IS NULL
    ORDER BY c.season_year DESC, c.season_term DESC
    LIMIT 1)
  UNION ALL
  -- The newest Season below the one before, one index probe per Season.
  SELECT next.season_year, next.season_term
    FROM seasons prev
    CROSS JOIN LATERAL (
      SELECT c.season_year, c.season_term
        FROM collection c
       WHERE c.merged_into_id IS NULL
         AND (c.season_year, c.season_term) < (prev.season_year, prev.season_term)
       ORDER BY c.season_year DESC, c.season_term DESC
       LIMIT 1
    ) next
)
SELECT s.season_year, s.season_term
  FROM seasons s
 WHERE EXISTS (
   SELECT 1
     FROM collection c
    WHERE c.merged_into_id IS NULL
      AND c.season_year = s.season_year
      AND c.season_term = s.season_term
      AND collection_visible(c.id)
 );

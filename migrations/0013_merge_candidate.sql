-- Migration 0013: Merge Candidates from Designer names, and rejected pairs.
--
-- A Merge Candidate is two Designers whose normalised names are close enough
-- that they may be one. Candidates are computed when an Admin asks, not
-- stored: the trigram index below makes the similarity self-join cheap, and
-- approving a candidate is an ordinary Merge through designer.merged_into_id
-- (0002), so no table holds a candidate. Only the Admin's rejection is stored,
-- once per unordered pair, with who rejected it and when, so the pair is never
-- suggested again.
--
-- One GiST trigram index on the normalised names of unmerged Designers serves
-- both the candidate self-join and the Catalogue API's ranked Designer name
-- search.
--
-- Extension
--   pg_trgm, the trigram functions and operators. It is trusted in PostgreSQL
--   18, so the database owner can create it here, in the migration's
--   transaction (https://www.postgresql.org/docs/18/pgtrgm.html). The backend
--   sets pg_trgm.similarity_threshold to 0.5 in each transaction, which is the
--   threshold the two queries below are planned around.
--
-- Index designer_name_trgm_idx
--   ON designer USING gist (normalise_name(name) gist_trgm_ops)
--   WHERE merged_into_id IS NULL.
--   GiST, not GIN: it serves both the similarity operator % of the candidate
--   self-join and the distance ordering <-> of the ranked search, which GIN
--   cannot serve (research: issue #55, comment 1317). normalise_name is
--   IMMUTABLE and inlined, so the planner matches the expression. The partial
--   predicate keeps merged Designers out, which is what both queries want.
--   designer is small (about 8.7 thousand rows), so a plain CREATE INDEX in
--   this migration's transaction holds Discovery's Designer inserts for well
--   under a second, which is safe on the live database.
--
--   The two queries the index serves. Merge Candidates: the pairs of unmerged
--   Designers whose normalised names are similar enough, lower id first, minus
--   the pairs an Admin has rejected:
--
--     SET LOCAL pg_trgm.similarity_threshold = 0.5;
--
--     SELECT a.id, b.id
--       FROM designer a
--       JOIN designer b
--         ON normalise_name(a.name) % normalise_name(b.name)
--        AND a.id < b.id
--      WHERE a.merged_into_id IS NULL
--        AND b.merged_into_id IS NULL
--        AND NOT EXISTS (
--          SELECT 1
--            FROM merge_candidate_rejection r
--           WHERE r.designer_id = a.id
--             AND r.other_designer_id = b.id
--        );
--
--   Designer name search, nearest first:
--
--     SELECT id
--       FROM designer
--      WHERE merged_into_id IS NULL
--      ORDER BY normalise_name(name) <-> normalise_name($1)
--      LIMIT $2;
--
--   The candidate query's a.id < b.id and the rejection's
--   merge_candidate_rejection_ordered agree on which id comes first, so the
--   NOT EXISTS names each unordered pair one way.
--
-- Table merge_candidate_rejection
--   Domains
--     designer_id        bigint, designer.id: the Designer with the lower id
--                        of the pair.
--     other_designer_id  bigint, designer.id: the Designer with the higher id.
--     rejected_by        bigint, admin.id: the Admin who rejected the pair.
--     rejected_at        timestamptz, when the Admin rejected it; DEFAULT
--                        now().
--     Every column is NOT NULL.
--   Candidate keys
--     {designer_id, other_designer_id}
--       PRIMARY KEY (merge_candidate_rejection_pkey). With
--       merge_candidate_rejection_ordered below, which stores each unordered
--       pair one way only, this is one key per unordered pair. So a pair is
--       rejected once, and a second rejection of it collides on the key.
--   Functional dependencies
--     The attributes are A = {designer_id, other_designer_id, rejected_by,
--     rejected_at}. {designer_id, other_designer_id} determines every
--     attribute, so the pair -> A, and every left side that contains both is a
--     superkey. No other left side determines another attribute. A Designer is
--     in many rejected pairs, so neither designer_id nor other_designer_id
--     names a pair on its own; an Admin rejects many pairs, so rejected_by
--     names neither a pair nor a time, and two Admins may reject in one
--     transaction; a time is shared by rejections written together, so
--     rejected_at names nothing. So the pair is the only candidate key.
--   Join dependencies
--     The attributes are A and {designer_id, other_designer_id} is the only
--     candidate key. A component of a JD that lies inside another adds nothing
--     to the join and drops out, so take the components pairwise incomparable.
--     5NF asks that every nontrivial JD that holds have a component containing
--     both designer_id and other_designer_id. Such a component contains the
--     candidate key and is a superkey, and the key implies that JD, so the JD
--     holds.
--     Every JD none of whose components contains both attributes is refuted by
--     the witness of 0004 and 0005. One row per component is given fresh
--     values for the attributes outside its component: a fresh Designer id for
--     whichever of the pair the component omits, a fresh Admin and a fresh
--     rejected_at, chosen so the row satisfies the ordering. Each row then
--     satisfies merge_candidate_rejection_ordered, and every row's pair
--     differs, so the key holds. The join of the projections takes
--     designer_id from the row of a component that holds it and
--     other_designer_id from the row of another component, since no component
--     holds both. A joined tuple's pair is therefore a combination no row
--     holds, and by the key it is no row; if the rows disagree on a shared
--     attribute the join is empty instead, and then the table, which is not
--     empty, is not the join either.
--     The binaries that split the pair are of that shape, such as
--     *[{designer_id, rejected_by, rejected_at}]
--     [{other_designer_id, rejected_by, rejected_at}]: its two rows carry each
--     Designer's id with the other's fresh, and the joined tuple pairs one
--     row's designer_id with the other row's other_designer_id, a pair neither
--     row holds. So does every partition of A that puts designer_id and
--     other_designer_id in different components -- *[{designer_id}]
--     [{other_designer_id, rejected_by, rejected_at}], *[{other_designer_id}]
--     [{designer_id, rejected_by, rejected_at}], *[{designer_id, rejected_by}]
--     [{other_designer_id, rejected_at}], *[{designer_id, rejected_at}]
--     [{other_designer_id, rejected_by}], and *[{designer_id, rejected_by,
--     rejected_at}][{other_designer_id}] -- as do the ternaries that split
--     them, and the four-way *[{designer_id}][{other_designer_id}]
--     [{rejected_by}][{rejected_at}], which two rows differing in all four
--     attributes refute at once: each join of projections is a cross product
--     of 2, 4, 8 or 16 rows for the 2. So no nontrivial JD holds that the key
--     does not imply, and the table is in BCNF and 5NF.
--   Rules
--     merge_candidate_rejection_ordered
--       CHECK (designer_id < other_designer_id), with SQLSTATE 23514
--       (check_violation): a pair is stored with the lower Designer id first,
--       so the reversed pair and a Designer paired with itself are both
--       refused.
--     All three foreign keys are ON DELETE RESTRICT: a rejection names two
--     Designers and an Admin that exist, and none of them may be deleted while
--     it does.
--     designer_id needs no index of its own: it is the leading column of the
--     key. merge_candidate_rejection_other_designer_id_idx serves the
--     rejections that name a Designer as the second of a pair.
--
-- Rules enforced in the database
--   merge_candidate_rejection_pkey refuses a second rejection of the same
--   unordered pair with SQLSTATE 23505 (unique_violation).
--   merge_candidate_rejection_ordered refuses the reversed pair and a Designer
--   paired with itself with SQLSTATE 23514 (check_violation) and
--   CONSTRAINT = 'merge_candidate_rejection_ordered'.
--   The three foreign keys are ON DELETE RESTRICT.
--   The trigram index is the only index this migration adds to an existing
--   table, and it changes no row.

CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE INDEX designer_name_trgm_idx
  ON designer USING gist (normalise_name(name) gist_trgm_ops)
  WHERE merged_into_id IS NULL;

CREATE TABLE merge_candidate_rejection (
  designer_id bigint NOT NULL,
  other_designer_id bigint NOT NULL,
  rejected_by bigint NOT NULL,
  rejected_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT merge_candidate_rejection_pkey
    PRIMARY KEY (designer_id, other_designer_id),
  CONSTRAINT merge_candidate_rejection_ordered
    CHECK (designer_id < other_designer_id),
  CONSTRAINT merge_candidate_rejection_designer_id_fkey
    FOREIGN KEY (designer_id) REFERENCES designer (id) ON DELETE RESTRICT,
  CONSTRAINT merge_candidate_rejection_other_designer_id_fkey
    FOREIGN KEY (other_designer_id) REFERENCES designer (id) ON DELETE RESTRICT,
  CONSTRAINT merge_candidate_rejection_rejected_by_fkey
    FOREIGN KEY (rejected_by) REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE INDEX merge_candidate_rejection_other_designer_id_idx
  ON merge_candidate_rejection (other_designer_id);

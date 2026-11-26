-- Migration 0007: The Worker's durable work queues and its record of completed
-- listing walks.
--
-- A crash or restart resumes where the Worker stopped: every unit of work is a
-- row, and several Worker tasks claim work with FOR UPDATE SKIP LOCKED under a
-- lease, so a task that dies leaves work that another task claims again once
-- the lease expires. The kinds of work are three, each claimed by its own task
-- pool, and each has its own identity: a listing page is (source, URL), an
-- Image Collection fetch is (source, Image Collection ref) and an Image
-- download is (source, Image ref). The three are separate tables because those
-- identities differ; one table with all three identities would need a nullable
-- column for each, and a CHECK could not express which identity belongs to
-- which kind. A unit's identity is unique among pending units only, so a done
-- or failed unit may be enqueued again later.
--
-- The work names its Source through each entity's own (source_id, ref) key,
-- never through image_collection.id or image.id, so the Source is a column of
-- the work row without a transitive dependency, as in image.
--
-- Enum
--   work_state  queued, running, done, failed. A unit is pending while it is
--               queued or running; done and failed are final, and the Worker
--               enqueues a new row to try the work again.
--
-- Domains
--   attempt_count  integer where VALUE >= 0 (attempt_count_non_negative): how
--                  many times the Worker has tried a unit.
--   listing_key    text matching ^\S{1,200}$ under pg_c_utf8
--                  (listing_key_format): one Source listing, such as women,
--                  men or city:1, with no whitespace. Matching under pg_c_utf8
--                  keeps \S independent of the cluster's locale.
--   error_text     text where VALUE <> '' (error_text_not_empty): a failure
--                  message is recorded only when there is one to record.
--
-- The three queue tables: listing_page_work, image_collection_fetch_work and
-- image_download_work
--   Domains
--     id                bigint, GENERATED ALWAYS AS IDENTITY: 1 or more, never
--                       supplied by the caller.
--     order_key         bigint: the order the Worker enqueued the unit in. The
--                       backend computes it from the Crawl Order; the schema
--                       only compares it.
--     state             work_state, queued unless the caller says otherwise.
--     attempts          attempt_count, 0 until the Worker tries the unit.
--     not_before        timestamptz, when a queued unit becomes claimable; now()
--                       unless the Worker is backing off.
--     claimed_at        timestamptz NULL, when a task took the lease; NULL
--                       unless the unit is running.
--     lease_expires_at  timestamptz NULL, when that lease ends; NULL unless the
--                       unit is running.
--     last_error        error_text NULL, why the last attempt failed; never NULL
--                       on a failed unit.
--     listing_page_work adds
--       source_id  smallint, source.id.
--       url        http_url, the listing page to walk.
--       Its identity is (source_id, url): one Source's page is one unit of
--       work, and the pair is a key among pending rows.
--     image_collection_fetch_work adds
--       source_id              smallint, image_collection.source_id.
--       image_collection_ref   source_ref, the Source's own id for the Image
--                              Collection.
--       Its identity is (source_id, image_collection_ref), the key of
--       image_collection, and it is a key among pending rows.
--     image_download_work adds
--       source_id  smallint, image.source_id.
--       image_ref  source_ref, the Source's own id for the Image.
--       Its identity is (source_id, image_ref), the key of image, and it is a
--       key among pending rows.
--   Candidate keys
--     {id}  PRIMARY KEY (<table>_pkey). It is each table's only candidate key.
--     The identity is a key among pending rows only, through the partial
--     unique index <table>_pending_key, which covers state IN ('queued',
--     'running'). It is not a candidate key of the table: a done or failed row
--     stays, and the next unit with that identity is a new row.
--   Functional dependencies
--     The attributes are A = {id, the identity's columns, order_key, state,
--     attempts, not_before, claimed_at, lease_expires_at, last_error}. {id}
--     determines every attribute, so id -> A, and every left side that
--     contains id is a superkey. No other left side determines another
--     attribute, so no FD has a non-key left side. The identity determines a
--     row among pending units only; done and failed rows of one identity
--     accumulate, so (source_id, url), (source_id, image_collection_ref) and
--     (source_id, image_ref) each determine nothing over the whole table.
--     order_key is the caller's choice: two units may share it and it may be
--     changed, so it determines nothing. state, attempts, not_before,
--     claimed_at, lease_expires_at and last_error describe one unit's
--     progress: rows in one state differ in all of them, so none determines
--     another, and no combination of them names a row.
--   Join dependencies
--     The attributes are A = {id, the identity's columns, order_key, state,
--     attempts, not_before, claimed_at, lease_expires_at, last_error}, and {id}
--     is the only candidate key. The components of a JD over A are non-empty
--     and their union is A, so id lies in at least one component. That
--     component contains the candidate key {id} and determines its row
--     completely: the row is unique on {id} and its tuple is in the join of
--     the projections, so the JD holds. Every nontrivial JD over A is therefore
--     implied by {id}, and no JD holds that a key does not imply. The identity
--     is not a candidate key of the table, so it implies no JD over A; the
--     pending rows alone are not a relation, and done and failed rows of one
--     identity accumulate.
--   Rules
--     The CHECKs tie the nullable columns to the state, so a state and its
--     lease cannot disagree:
--       <table>_claimed_state_check  (state = 'running') =
--                                    (claimed_at IS NOT NULL): only a running
--                                    unit holds a lease, and every running
--                                    unit holds one;
--       <table>_lease_pair_check     (claimed_at IS NULL) =
--                                    (lease_expires_at IS NULL): the two lease
--                                    columns are set and cleared together;
--       <table>_lease_after_claim_check  lease_expires_at > claimed_at: a lease
--                                    ends after it begins;
--       <table>_failed_error_check   state <> 'failed' OR last_error IS NOT
--                                    NULL: a failed unit says why.
--     listing_page_work's source_id references source (id) ON DELETE RESTRICT:
--     a Source named by queued work cannot be deleted.
--     image_collection_fetch_work's (source_id, image_collection_ref)
--     references image_collection (source_id, ref) ON DELETE RESTRICT: the
--     Image Collection is one of that Source, and an Image Collection still
--     named by queued work cannot be deleted. Referencing
--     image_collection.id would put source_id and that id side by side, where
--     the id would determine source_id: not BCNF. The same holds for
--     image_download_work, whose (source_id, image_ref) references image
--     (source_id, ref) ON DELETE RESTRICT.
--     The referenced columns are the keys named above, so no transitive
--     dependency is needed. The partial unique index <table>_pending_key
--     refuses a second pending unit of the same identity. The partial index
--     <table>_claim_idx on (order_key, id) WHERE state IN ('queued',
--     'running') serves the claim, which must repeat the index predicate:
--
--       SELECT id FROM <table>
--       WHERE state IN ('queued', 'running')
--         AND ((state = 'queued'  AND not_before       <= now())
--           OR (state = 'running' AND lease_expires_at <= now()))
--       ORDER BY order_key, id
--       LIMIT $1
--       FOR UPDATE SKIP LOCKED
--
--     The task then updates the claimed rows to state = 'running' with
--     claimed_at and lease_expires_at, in the same transaction, so a claim is
--     never left pending and unleased. Marking a unit done or failed clears
--     claimed_at and lease_expires_at in the same UPDATE, because the CHECKs
--     leave a final row no lease. Enqueuing repeats the identity and the
--     same predicate, which infers <table>_pending_key and makes overlapping
--     Discovery or Fetch runs a no-op:
--
--       INSERT INTO <table> (<identity columns>, order_key, ...)
--       VALUES (...)
--       ON CONFLICT (<identity columns>) WHERE state IN ('queued', 'running')
--       DO NOTHING
--
--     A plain INSERT of a second pending unit of the same identity raises
--     unique_violation instead.
--
-- Table source_listing_walk
--   Domains
--     source_id     smallint, source.id.
--     listing       listing_key, which of the Source's listings was walked.
--     completed_at  timestamptz, when its last full walk completed.
--   Candidate keys
--     {source_id, listing}  PRIMARY KEY (source_listing_walk_pkey): one row per
--                           listing of a Source, holding when its last full walk
--                           completed. A listing never fully walked has no row,
--                           so no column needs a null and the absence is the
--                           "never", as for image_collection_check.
--   Functional dependencies
--     The attributes are {source_id, listing, completed_at}. {source_id,
--     listing} determines every attribute, so it -> the others, and any left
--     side that contains both is a superkey. No other left side determines
--     another attribute: completed_at alone names no listing, and neither
--     source_id nor listing alone does, because a Source has several listings
--     and one listing is walked for several Sources. So no FD has a non-key
--     left side.
--   Join dependencies
--     The attributes are A = {source_id, listing, completed_at}, and {source_id,
--     listing} is the only candidate key. A component of a JD that lies inside
--     another adds nothing to the join and drops out, so take the components
--     pairwise incomparable. A component that contains both source_id and
--     listing contains the key, determines its row, and so makes the JD hold.
--     The JDs with no such component are *[{source_id}][{listing,
--     completed_at}], *[{listing}][{source_id, completed_at}], *[{source_id,
--     completed_at}][{listing, completed_at}] and *[{source_id}][{listing}]
--     [{completed_at}], and each is refuted:
--       (firstview, women, t1) and (vogue, men, t2)   two Sources, two listings
--         and two times refute *[{source_id}][{listing, completed_at}]: the
--         join of its two projections has four rows for the two.
--       the same two rows refute *[{listing}][{source_id, completed_at}] the
--         same way.
--       (firstview, women, t) and (vogue, men, t)    two Sources and two
--         listings completed at one time refute *[{source_id, completed_at}]
--         [{listing, completed_at}]: the join on completed_at gives four rows
--         for the two.
--       (firstview, women, t1) and (vogue, men, t2) refute *[{source_id}]
--         [{listing}][{completed_at}]: the product of its three projections
--         has eight rows for the two.
--     So no nontrivial JD holds that a key does not imply.
--   Rules
--     source_id references source (id) ON DELETE RESTRICT. Recording a walk
--     again is an upsert that updates completed_at:
--
--       INSERT INTO source_listing_walk (source_id, listing, completed_at)
--       VALUES (...)
--       ON CONFLICT (source_id, listing)
--       DO UPDATE SET completed_at = excluded.completed_at
--
--     The key serves that update and the read of one listing's walk.

CREATE TYPE work_state AS ENUM ('queued', 'running', 'done', 'failed');

CREATE DOMAIN attempt_count AS integer
  CONSTRAINT attempt_count_non_negative CHECK (VALUE >= 0);

CREATE DOMAIN listing_key AS text
  CONSTRAINT listing_key_format
  CHECK (VALUE COLLATE pg_c_utf8 ~ '^\S{1,200}$');

CREATE DOMAIN error_text AS text
  CONSTRAINT error_text_not_empty CHECK (VALUE <> '');

CREATE TABLE listing_page_work (
  id bigint GENERATED ALWAYS AS IDENTITY,
  source_id smallint NOT NULL,
  url http_url NOT NULL,
  order_key bigint NOT NULL,
  state work_state NOT NULL DEFAULT 'queued',
  attempts attempt_count NOT NULL DEFAULT 0,
  not_before timestamptz NOT NULL DEFAULT now(),
  claimed_at timestamptz,
  lease_expires_at timestamptz,
  last_error error_text,
  CONSTRAINT listing_page_work_pkey PRIMARY KEY (id),
  CONSTRAINT listing_page_work_source_id_fkey FOREIGN KEY (source_id)
    REFERENCES source (id) ON DELETE RESTRICT,
  CONSTRAINT listing_page_work_claimed_state_check
    CHECK ((state = 'running') = (claimed_at IS NOT NULL)),
  CONSTRAINT listing_page_work_lease_pair_check
    CHECK ((claimed_at IS NULL) = (lease_expires_at IS NULL)),
  CONSTRAINT listing_page_work_lease_after_claim_check
    CHECK (lease_expires_at > claimed_at),
  CONSTRAINT listing_page_work_failed_error_check
    CHECK (state <> 'failed' OR last_error IS NOT NULL)
);

CREATE UNIQUE INDEX listing_page_work_pending_key
  ON listing_page_work (source_id, url)
  WHERE state IN ('queued', 'running');

CREATE INDEX listing_page_work_claim_idx
  ON listing_page_work (order_key, id)
  WHERE state IN ('queued', 'running');

CREATE TABLE image_collection_fetch_work (
  id bigint GENERATED ALWAYS AS IDENTITY,
  source_id smallint NOT NULL,
  image_collection_ref source_ref NOT NULL,
  order_key bigint NOT NULL,
  state work_state NOT NULL DEFAULT 'queued',
  attempts attempt_count NOT NULL DEFAULT 0,
  not_before timestamptz NOT NULL DEFAULT now(),
  claimed_at timestamptz,
  lease_expires_at timestamptz,
  last_error error_text,
  CONSTRAINT image_collection_fetch_work_pkey PRIMARY KEY (id),
  CONSTRAINT image_collection_fetch_work_image_collection_ref_fkey
    FOREIGN KEY (source_id, image_collection_ref)
    REFERENCES image_collection (source_id, ref) ON DELETE RESTRICT,
  CONSTRAINT image_collection_fetch_work_claimed_state_check
    CHECK ((state = 'running') = (claimed_at IS NOT NULL)),
  CONSTRAINT image_collection_fetch_work_lease_pair_check
    CHECK ((claimed_at IS NULL) = (lease_expires_at IS NULL)),
  CONSTRAINT image_collection_fetch_work_lease_after_claim_check
    CHECK (lease_expires_at > claimed_at),
  CONSTRAINT image_collection_fetch_work_failed_error_check
    CHECK (state <> 'failed' OR last_error IS NOT NULL)
);

CREATE UNIQUE INDEX image_collection_fetch_work_pending_key
  ON image_collection_fetch_work (source_id, image_collection_ref)
  WHERE state IN ('queued', 'running');

CREATE INDEX image_collection_fetch_work_claim_idx
  ON image_collection_fetch_work (order_key, id)
  WHERE state IN ('queued', 'running');

CREATE TABLE image_download_work (
  id bigint GENERATED ALWAYS AS IDENTITY,
  source_id smallint NOT NULL,
  image_ref source_ref NOT NULL,
  order_key bigint NOT NULL,
  state work_state NOT NULL DEFAULT 'queued',
  attempts attempt_count NOT NULL DEFAULT 0,
  not_before timestamptz NOT NULL DEFAULT now(),
  claimed_at timestamptz,
  lease_expires_at timestamptz,
  last_error error_text,
  CONSTRAINT image_download_work_pkey PRIMARY KEY (id),
  CONSTRAINT image_download_work_image_ref_fkey
    FOREIGN KEY (source_id, image_ref)
    REFERENCES image (source_id, ref) ON DELETE RESTRICT,
  CONSTRAINT image_download_work_claimed_state_check
    CHECK ((state = 'running') = (claimed_at IS NOT NULL)),
  CONSTRAINT image_download_work_lease_pair_check
    CHECK ((claimed_at IS NULL) = (lease_expires_at IS NULL)),
  CONSTRAINT image_download_work_lease_after_claim_check
    CHECK (lease_expires_at > claimed_at),
  CONSTRAINT image_download_work_failed_error_check
    CHECK (state <> 'failed' OR last_error IS NOT NULL)
);

CREATE UNIQUE INDEX image_download_work_pending_key
  ON image_download_work (source_id, image_ref)
  WHERE state IN ('queued', 'running');

CREATE INDEX image_download_work_claim_idx
  ON image_download_work (order_key, id)
  WHERE state IN ('queued', 'running');

CREATE TABLE source_listing_walk (
  source_id smallint NOT NULL,
  listing listing_key NOT NULL,
  completed_at timestamptz NOT NULL,
  CONSTRAINT source_listing_walk_pkey PRIMARY KEY (source_id, listing),
  CONSTRAINT source_listing_walk_source_id_fkey FOREIGN KEY (source_id)
    REFERENCES source (id) ON DELETE RESTRICT
);

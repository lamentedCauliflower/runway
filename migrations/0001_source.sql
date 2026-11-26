-- Migration 0001: Sources.
--
-- A Source is where Images and metadata come from, for example firstVIEW. The
-- backend registers each Source once, by name, and every later table refers to
-- it by id.
--
-- Table source
--   Domain
--     source_name  text matching ^[a-z][a-z0-9_-]{0,62}$: a lower-case ASCII
--                  letter, then up to 62 of [a-z0-9_-]; 1 to 63 characters,
--                  no upper case, no spaces. The pattern is matched under the
--                  pg_c_utf8 collation, so which characters count as [a-z] does
--                  not depend on the cluster's locale.
--   Columns
--     id    smallint, GENERATED ALWAYS AS IDENTITY: 1 to 32767, never supplied
--           by the caller.
--     name  source_name NOT NULL.
--   Candidate keys
--     {id}    PRIMARY KEY (source_pkey)
--     {name}  UNIQUE (source_name_key)
--   Join dependencies
--     The attributes are {id, name}, so a nontrivial join dependency splits
--     them into two non-empty proper subsets, and the only candidate is
--     *[{id}][{name}]. No key implies it: a binary JD follows from a set of
--     FDs only when the two components share an attribute that determines one
--     of them, and these share none. Nor does it hold: it holds only when the
--     table equals the cross product of its two columns, which has 4 rows for
--     two Sources. So no nontrivial JD holds, and the table is in BCNF and
--     5NF.
--
-- Every later migration states the same three things, candidate keys, column
-- domains and the join dependencies checked, in its header.

CREATE DOMAIN source_name AS text
  CONSTRAINT source_name_format
  CHECK (VALUE COLLATE pg_c_utf8 ~ '^[a-z][a-z0-9_-]{0,62}$');

CREATE TABLE source (
  id smallint GENERATED ALWAYS AS IDENTITY,
  name source_name NOT NULL,
  CONSTRAINT source_pkey PRIMARY KEY (id),
  CONSTRAINT source_name_key UNIQUE (name)
);

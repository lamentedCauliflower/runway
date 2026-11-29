-- Migration 0009: Clients and their API keys.
--
-- A Client is an application that calls the Catalogue API, such as the main
-- frontend. The backend registers it once, by name, and issues it one or more
-- API keys. A key is random, so the database stores only its sha256 and keeps
-- a short prefix in clear, which lets an Admin recognise a key in a list. A
-- revoked key keeps its row, because the audit log refers to it, and stops
-- working at once: api_key_client is how the backend authenticates, and it
-- ignores a revoked key.
--
-- Domains
--   client_name      text matching ^[a-z][a-z0-9_-]{0,62}$ under pg_c_utf8
--                    (client_name_format): a lower-case ASCII letter, then up
--                    to 62 of [a-z0-9_-]; 1 to 63 characters, no upper case,
--                    no spaces. As for 0001's source_name, the match under
--                    pg_c_utf8 keeps [a-z] ASCII whatever the cluster's
--                    locale.
--   api_key_prefix   text matching ^[A-Za-z0-9_-]{4,16}$ under pg_c_utf8
--                    (api_key_prefix_format): 4 to 16 characters of
--                    [A-Za-z0-9_-], the first characters of a key, which the
--                    backend chooses. It is kept in clear only so that a key
--                    can be recognised in a list.
--   key hashes reuse 0006's sha256_digest: a bytea of exactly 32 bytes
--                    (sha256_digest_length). A key is random, so its sha256 is
--                    enough to identify it and the database never holds a
--                    usable key.
--
-- Table client
--   Domains
--     id          bigint, GENERATED ALWAYS AS IDENTITY: 1 or more, never
--                 supplied by the caller.
--     name        client_name, the Client's unique name.
--     created_at  timestamptz, default now(): when the Client was registered.
--   Candidate keys
--     {id}    PRIMARY KEY (client_pkey).
--     {name}  UNIQUE (client_name_key): a Client is registered once by name.
--   Join dependencies
--     The attributes are {id, name, created_at} and both {id} and {name} are
--     candidate keys, so either determines every attribute. A component of a
--     JD that lies inside another adds nothing to the join and drops out, so
--     take the components pairwise incomparable. A component that contains a
--     candidate key determines its row completely: the row is unique on that
--     key and its tuple is in the join of the projections, so the JD holds and
--     that key implies it. For a nontrivial JD whose components cover the
--     three attributes, the component that holds id contains {id} and the one
--     that holds name contains {name}, so the JD is implied by a key.
--     Conversely, a component that contains neither the id nor the name holds
--     at most created_at, so components that all omit the two keys cover
--     neither of them. The witness of 0004 and 0005 therefore cannot arise
--     here: refuting a JD with no key-bearing component needs one row per
--     component, with fresh ids and names and created_at values outside each
--     component, and no such components cover the relation. So a nontrivial JD
--     holds exactly when one of its components contains {id} or {name}, and no
--     JD holds that a key does not imply.
--   Rules
--     A Client is never deleted, because the audit log and its API keys refer
--     to it: the trigger client_never_deleted refuses DELETE with
--     check_violation (23514).
--
-- Table api_key
--   Domains
--     id          bigint, GENERATED ALWAYS AS IDENTITY: 1 or more, never
--                 supplied by the caller.
--     client_id   bigint, client.id: the Client this key belongs to.
--     key_hash    sha256_digest, the sha256 of the key's bytes.
--     prefix      api_key_prefix, the key's first characters, in clear.
--     created_at  timestamptz, default now(): when the key was issued.
--   Candidate keys
--     {id}        PRIMARY KEY (api_key_pkey).
--     {key_hash}  UNIQUE (api_key_key_hash_key): one row per distinct key, so
--                 two keys never share a hash.
--   Functional dependencies
--     {id} and {key_hash} each determine every attribute, so every left side
--     that contains one of them is a superkey. No other left side determines
--     another attribute. client_id determines nothing: a Client has many keys.
--     prefix determines nothing: it is only a display prefix, so two keys may
--     share one, and a prefix does not determine its key, its hash, its Client
--     or its creation time.
--   Join dependencies
--     The attributes are A = {id, client_id, key_hash, prefix, created_at}.
--     A component of a JD that lies inside another adds nothing to the join
--     and drops out, so take the components pairwise incomparable. A component
--     that contains {id} or {key_hash} determines its row completely, so the
--     JD holds and that key implies it. A JD with no such component is refuted
--     by the witness of 0004 and 0005: one row per component, with a fresh id
--     and a fresh hash on every row and with fresh prefixes and Clients
--     outside each component, so no two rows share an id or a hash, and each
--     row differs from the joined tuple outside its own component, which is no
--     row. Such a JD cannot cover A either, because id and key_hash then
--     appear in no component, so this case does not arise for a JD over all
--     five attributes. So a nontrivial JD holds exactly when one of its
--     components contains {id} or {key_hash}, and no JD holds that a key does
--     not imply.
--   Rules
--     client_id references client.id ON DELETE RESTRICT: a key names one
--     Client and that Client cannot be deleted while a key names it.
--     api_key_client_id_idx serves reading a Client's keys.
--     A key is never deleted, because the audit log refers to it: the trigger
--     api_key_never_deleted refuses DELETE with check_violation (23514).
--     A key is immutable: the trigger api_key_immutable refuses UPDATE of
--     client_id, key_hash or prefix with check_violation (23514), because a
--     rotated key is a new row.
--
-- Table api_key_revoked
--   Domains
--     api_key_id  bigint, api_key.id: the key that was revoked.
--     revoked_at  timestamptz, default now(): when it was revoked.
--   Candidate keys
--     {api_key_id}  PRIMARY KEY (api_key_revoked_pkey): at most one revocation
--                   per key. A usable key has no row here, so absence of a row
--                   means "not revoked", never a null.
--   Join dependencies
--     The attributes are {api_key_id, revoked_at}, and {api_key_id} is the
--     only candidate key. The only nontrivial JD is
--     *[{api_key_id}][{revoked_at}]. No key implies it: a binary JD follows
--     from a set of FDs only when its two components share an attribute that
--     determines one of them, and these share none. It does not hold either:
--     two keys revoked at different times give the cross product of the two
--     projections, 4 rows for the 2 the table has. So no nontrivial JD holds,
--     and the table is in BCNF and 5NF.
--   Rules
--     api_key_id references api_key.id ON DELETE RESTRICT: a revocation names
--     one key and cannot outlive it. The trigger api_key_revoked_final
--     refuses UPDATE or DELETE with check_violation (23514): a revocation is
--     final and the audit log refers to it.
--
-- Function api_key_client(sha256_digest) RETURNS bigint
--   LANGUAGE sql STABLE. Returns the Client id of the unrevoked key with that
--   hash, or NULL when no key has the hash or the key is revoked. The backend
--   authenticates with this function only, so a revoked key stops working at
--   once and an unknown hash names no Client. Its one lookup is the unique key
--   api_key_key_hash_key; the primary key of api_key_revoked answers whether
--   the key is revoked.

CREATE DOMAIN client_name AS text
  CONSTRAINT client_name_format
  CHECK (VALUE COLLATE pg_c_utf8 ~ '^[a-z][a-z0-9_-]{0,62}$');

CREATE DOMAIN api_key_prefix AS text
  CONSTRAINT api_key_prefix_format
  CHECK (VALUE COLLATE pg_c_utf8 ~ '^[A-Za-z0-9_-]{4,16}$');

CREATE TABLE client (
  id bigint GENERATED ALWAYS AS IDENTITY,
  name client_name NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT client_pkey PRIMARY KEY (id),
  CONSTRAINT client_name_key UNIQUE (name)
);

CREATE TABLE api_key (
  id bigint GENERATED ALWAYS AS IDENTITY,
  client_id bigint NOT NULL,
  key_hash sha256_digest NOT NULL,
  prefix api_key_prefix NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT api_key_pkey PRIMARY KEY (id),
  CONSTRAINT api_key_key_hash_key UNIQUE (key_hash),
  CONSTRAINT api_key_client_id_fkey FOREIGN KEY (client_id)
    REFERENCES client (id) ON DELETE RESTRICT
);

CREATE INDEX api_key_client_id_idx ON api_key (client_id);

CREATE TABLE api_key_revoked (
  api_key_id bigint NOT NULL,
  revoked_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT api_key_revoked_pkey PRIMARY KEY (api_key_id),
  CONSTRAINT api_key_revoked_api_key_id_fkey FOREIGN KEY (api_key_id)
    REFERENCES api_key (id) ON DELETE RESTRICT
);

CREATE FUNCTION refuse_client_delete() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION 'client % is never deleted', OLD.id
    USING ERRCODE = '23514', CONSTRAINT = 'client_never_deleted';
END
$$;

CREATE TRIGGER client_never_deleted
  BEFORE DELETE ON client
  FOR EACH ROW EXECUTE FUNCTION refuse_client_delete();

CREATE FUNCTION refuse_api_key_delete() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION 'api key % is never deleted', OLD.id
    USING ERRCODE = '23514', CONSTRAINT = 'api_key_never_deleted';
END
$$;

CREATE TRIGGER api_key_never_deleted
  BEFORE DELETE ON api_key
  FOR EACH ROW EXECUTE FUNCTION refuse_api_key_delete();

CREATE FUNCTION refuse_api_key_update() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION
    'api key % is immutable: client_id, key_hash and prefix never change',
    OLD.id
    USING ERRCODE = '23514', CONSTRAINT = 'api_key_immutable';
END
$$;

CREATE TRIGGER api_key_immutable
  BEFORE UPDATE OF client_id, key_hash, prefix ON api_key
  FOR EACH ROW EXECUTE FUNCTION refuse_api_key_update();

CREATE FUNCTION refuse_api_key_revoked_change() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION 'api key revocation % is final', OLD.api_key_id
    USING ERRCODE = '23514', CONSTRAINT = 'api_key_revoked_final';
END
$$;

CREATE TRIGGER api_key_revoked_final
  BEFORE UPDATE OR DELETE ON api_key_revoked
  FOR EACH ROW EXECUTE FUNCTION refuse_api_key_revoked_change();

CREATE FUNCTION api_key_client(sha256_digest) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  SELECT k.client_id
    FROM api_key AS k
    LEFT JOIN api_key_revoked AS r ON r.api_key_id = k.id
   WHERE k.key_hash = $1
     AND r.api_key_id IS NULL
$$;

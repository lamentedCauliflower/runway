-- Migration 0027: Declared API keys.
--
-- The Operator declares the API keys in the host's Nix configuration, and the
-- backend reconciles that declaration with the catalogue at every start
-- (ADR 0013). A Declared key is one the Operator generated; it belongs to a
-- Declared Client, and only leaving the configuration revokes it. Clearing the
-- Declared mark revokes the key in the same statement, and a direct revocation
-- of a Declared key is refused. A revoked key is never Declared again, however
-- often the configuration names it, so a leaked key stays dead. A Client cannot
-- leave the configuration while it still has Declared keys: the foreign key
-- refuses, so one reconciliation transaction undeclares the keys first and then
-- the Client. Keys issued in the Console behave exactly as before, including on
-- a Declared Client. A Declared mark is a current state, so it is a row that
-- means "Declared now", as an api_key_revoked row means revoked and a
-- client_declared row means Declared; no column needs a null.
--
-- Changed keys of api_key
--   api_key gains the superkey {id, client_id} (api_key_id_client_id_key), so
--   the composite foreign key below can name a key together with its Client.
--   {id} is still the primary key and {key_hash} is still unique; no attribute
--   and no join dependency of 0009 changes, so its BCNF, 5NF and DKNF analysis
--   stands.
--
-- Table api_key_declared
--   Domains
--     api_key_id  bigint, api_key.id: the key the configuration declares, NOT
--                 NULL.
--     client_id   bigint, client.id: the Client the key belongs to, NOT NULL.
--                 The composite foreign key keeps it equal to
--                 api_key.client_id, which is immutable (0009's
--                 api_key_immutable), so the copy cannot drift.
--   Candidate keys
--     {api_key_id}  PRIMARY KEY (api_key_declared_pkey): at most one Declared
--                   mark per key.
--   Functional dependencies
--     The attributes are {api_key_id, client_id}. The only nontrivial FD is
--     api_key_id -> client_id, whose left side is the key, so every FD that
--     holds is implied by a key and the table is in BCNF. client_id
--     determines nothing: a Client has many keys.
--   Join dependencies
--     The attributes are A = {api_key_id, client_id}. The only nontrivial JD
--     is *[{api_key_id}][{client_id}]. Its two components share no attribute,
--     so no key implies it: a binary JD follows from a set of FDs only when
--     its components share an attribute that determines one of them. It does
--     not hold either: two Declared keys of two different Clients give the
--     cross product of the two projections, 4 rows for the 2 the table has. A
--     JD with a component holding {api_key_id} is implied by the key, and a
--     component holding only {client_id} is the case above. So no nontrivial
--     JD holds and the table is in 5NF.
--   Domain-key normal form
--     The table's own constraints are its domains and its key, and DKNF admits
--     exactly those: every attribute is constrained to its domain and every
--     nontrivial dependency is implied by a key. The rules that cross tables
--     are inclusion dependencies, stated by the foreign keys and the triggers
--     below, as in 0008 and 0009. So the table is in DKNF.
--   Rules
--     api_key_id, client_id reference api_key (id, client_id) ON DELETE
--     RESTRICT (api_key_declared_api_key_fkey): a Declared key names a key who
--     exists and is that key's own Client, and a key is never deleted (0009).
--     client_id references client_declared (client_id) ON DELETE RESTRICT
--     (api_key_declared_client_id_fkey): a Declared key's Client is Declared,
--     and a Client cannot be undeclared while it still has Declared keys. The
--     index api_key_declared_client_id_idx serves that RESTRICT check.
--     A revoked key is never Declared: the BEFORE INSERT trigger
--     api_key_declared_unrevoked refuses an INSERT while an api_key_revoked row
--     exists with SQLSTATE 23514 (check_violation).
--     Only leaving the configuration revokes a Declared key: the BEFORE INSERT
--     trigger api_key_revoked_not_declared on api_key_revoked refuses an INSERT
--     while an api_key_declared row exists with SQLSTATE 23514.
--     Leaving revokes: the AFTER DELETE trigger api_key_declared_revokes inserts
--     the key's api_key_revoked row in the same statement, so api_key_client
--     returns NULL for it at once. Declaring it again is then refused by
--     api_key_declared_unrevoked, because a revocation is final (0009).
--     api_key_declared_immutable refuses every UPDATE and every TRUNCATE with
--     SQLSTATE 23514. Only INSERT and DELETE change the mark, declaring and
--     undeclaring: it is never updated, so it has exactly two transitions.
--     Every guard that reads the other table takes SELECT ... FOR NO KEY UPDATE
--     on the key's api_key row before it reads, so a concurrent declare and
--     revoke cannot both pass: the second waits at the lock and then sees what
--     the first committed. The trigger functions are VOLATILE (plpgsql's
--     default), so each read takes a fresh snapshot. FOR NO KEY UPDATE does not
--     conflict with the FOR KEY SHARE a foreign-key check takes, so ordinary
--     inserts that reference the same key are not serialised.
--
-- The audit log
--   No trigger here writes an admin_action row, and admin_action and its tables
--   are unchanged: the configuration's history records what it declared, and
--   every audit entry still names an acting Admin (ADR 0013).
--
-- Rules enforced in the database
--   All refusals raise with USING CONSTRAINT = the rule's name, so the caller
--   reads the rule from the error's constraint name.
--   api_key_declared_unrevoked. The BEFORE INSERT trigger of that name locks the
--   key's api_key row and refuses a Declared mark for a revoked key with
--   SQLSTATE 23514 and CONSTRAINT = 'api_key_declared_unrevoked'.
--   api_key_revoked_not_declared. The BEFORE INSERT trigger of that name on
--   api_key_revoked locks the key's api_key row and refuses a revoke of a
--   Declared key with SQLSTATE 23514 and CONSTRAINT =
--   'api_key_revoked_not_declared'.
--   api_key_declared_immutable. The BEFORE UPDATE trigger of that name refuses
--   every UPDATE, and the BEFORE TRUNCATE FOR EACH STATEMENT trigger
--   api_key_declared_immutable_truncate refuses TRUNCATE, both with SQLSTATE
--   23514 and CONSTRAINT = 'api_key_declared_immutable'.
--   api_key_declared_revokes. The AFTER DELETE trigger of that name inserts the
--   revocation in the transaction of the statement that removed the mark.
--   All foreign keys are ON DELETE RESTRICT.

ALTER TABLE api_key
  ADD CONSTRAINT api_key_id_client_id_key UNIQUE (id, client_id);

CREATE TABLE api_key_declared (
  api_key_id bigint NOT NULL,
  client_id bigint NOT NULL,
  CONSTRAINT api_key_declared_pkey PRIMARY KEY (api_key_id),
  CONSTRAINT api_key_declared_api_key_fkey FOREIGN KEY (api_key_id, client_id)
    REFERENCES api_key (id, client_id) ON DELETE RESTRICT,
  CONSTRAINT api_key_declared_client_id_fkey FOREIGN KEY (client_id)
    REFERENCES client_declared (client_id) ON DELETE RESTRICT
);

CREATE INDEX api_key_declared_client_id_idx ON api_key_declared (client_id);

-- A revoked key is never Declared. The lock comes before the read, so a
-- concurrent revoke either commits before this check or waits for the declare
-- it refuses.
CREATE FUNCTION refuse_declared_revoked_key() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM 1 FROM api_key k WHERE k.id = NEW.api_key_id FOR NO KEY UPDATE;
  IF EXISTS (
    SELECT 1 FROM api_key_revoked r WHERE r.api_key_id = NEW.api_key_id
  ) THEN
    RAISE EXCEPTION 'api key % is revoked and is never Declared',
      NEW.api_key_id
      USING ERRCODE = '23514', CONSTRAINT = 'api_key_declared_unrevoked';
  END IF;
  RETURN NEW;
END
$$;

CREATE TRIGGER api_key_declared_unrevoked
  BEFORE INSERT ON api_key_declared
  FOR EACH ROW EXECUTE FUNCTION refuse_declared_revoked_key();

-- Leaving the configuration revokes the key in the same statement.
CREATE FUNCTION revoke_undeclared_key() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  INSERT INTO api_key_revoked (api_key_id) VALUES (OLD.api_key_id);
  RETURN NULL;
END
$$;

CREATE TRIGGER api_key_declared_revokes
  AFTER DELETE ON api_key_declared
  FOR EACH ROW EXECUTE FUNCTION revoke_undeclared_key();

CREATE FUNCTION refuse_api_key_declared_change() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION 'api key % is Declared or not: the mark is never updated',
    OLD.api_key_id
    USING ERRCODE = '23514', CONSTRAINT = 'api_key_declared_immutable';
END
$$;

CREATE TRIGGER api_key_declared_immutable
  BEFORE UPDATE ON api_key_declared
  FOR EACH ROW EXECUTE FUNCTION refuse_api_key_declared_change();

CREATE FUNCTION refuse_api_key_declared_truncate() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION
    'api_key_declared is never truncated: each key is undeclared on its own'
    USING ERRCODE = '23514', CONSTRAINT = 'api_key_declared_immutable';
END
$$;

CREATE TRIGGER api_key_declared_immutable_truncate
  BEFORE TRUNCATE ON api_key_declared
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_api_key_declared_truncate();

-- Only leaving the configuration revokes a Declared key. The lock comes before
-- the read, so a concurrent declare either commits before this check or waits
-- for the revoke it refuses. The revocation inserted by
-- api_key_declared_revokes runs after the mark's DELETE, so it sees no mark and
-- is accepted.
CREATE FUNCTION refuse_declared_key_revoke() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM 1 FROM api_key k WHERE k.id = NEW.api_key_id FOR NO KEY UPDATE;
  IF EXISTS (
    SELECT 1 FROM api_key_declared d WHERE d.api_key_id = NEW.api_key_id
  ) THEN
    RAISE EXCEPTION
      'api key % is Declared: only leaving the configuration revokes it',
      NEW.api_key_id
      USING ERRCODE = '23514', CONSTRAINT = 'api_key_revoked_not_declared';
  END IF;
  RETURN NEW;
END
$$;

CREATE TRIGGER api_key_revoked_not_declared
  BEFORE INSERT ON api_key_revoked
  FOR EACH ROW EXECUTE FUNCTION refuse_declared_key_revoke();

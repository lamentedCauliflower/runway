-- Migration 0026: Declared Clients.
--
-- The Operator declares the Clients in the host's Nix configuration, and the
-- backend reconciles that declaration with the catalogue at every start
-- (ADR 0013). A Declared Client is one the configuration names. Declaring the
-- name of a Client registered in the Console makes it Declared; undeclaring it
-- leaves the Client registered, because a Client is never deleted (0009), and
-- the Console can manage it again. A Declared mark is a current state, so it is
-- a row that means "Declared now", as an admin_disabled row means disabled and
-- an api_key_revoked row means revoked; no column needs a null.
--
-- Table client_declared
--   Domains
--     client_id  bigint, client.id: the Client the configuration declares, NOT
--                NULL.
--   Candidate keys
--     {client_id}  PRIMARY KEY (client_declared_pkey): at most one Declared
--                  mark per Client.
--   Functional dependencies
--     The attributes are {client_id}, so the only FD is the trivial
--     client_id -> client_id: a superkey determines itself, and there is no
--     other left side over one attribute. Every FD that holds is therefore
--     trivial, and the table is in BCNF.
--   Join dependencies
--     The attributes are {client_id}, so the only JD is the trivial
--     *[{client_id}], whose sole component is a superkey. No nontrivial JD
--     exists over one attribute, so the table is in 5NF.
--   Domain-key normal form
--     The table's own constraints are its domain (client_id is a bigint naming
--     a client.id) and its key, and DKNF admits exactly those: every attribute
--     is constrained to its domain and every nontrivial dependency is implied
--     by a key. The rule that crosses tables is the inclusion dependency stated
--     by the foreign key below, as in 0008 and 0009. So the table is in DKNF.
--   Rules
--     client_id references client (id) ON DELETE RESTRICT: a Declared mark
--     names a Client who exists, and a Client is never deleted (0009).
--     INSERT declares and DELETE undeclares; nothing else changes the mark.
--     client_declared_immutable refuses every UPDATE and every TRUNCATE with
--     SQLSTATE 23514 (check_violation). Only INSERT and DELETE change the
--     mark, declaring and undeclaring: it is never updated, so it has exactly
--     two transitions.
--
-- Changed rules of client
--   None. 0009's client_never_deleted still refuses every DELETE of a Client,
--   Declared or not, and api_key and api_key_revoked are unchanged, so a
--   Client's keys behave exactly as before whether it is Declared or not.
--
-- The audit log
--   No trigger here writes an admin_action row, and admin_action and its tables
--   are unchanged: the configuration's history records what it declared, and
--   every audit entry still names an acting Admin (ADR 0013).
--
-- Rules enforced in the database
--   All refusals raise with USING CONSTRAINT = the rule's name, so the caller
--   reads the rule from the error's constraint name.
--   client_declared_immutable. The BEFORE UPDATE trigger of that name refuses
--   every UPDATE, and the BEFORE TRUNCATE FOR EACH STATEMENT trigger
--   client_declared_immutable_truncate refuses TRUNCATE, both with SQLSTATE
--   23514 and CONSTRAINT = 'client_declared_immutable'.
--   The foreign key client_declared_client_id_fkey is ON DELETE RESTRICT.

CREATE TABLE client_declared (
  client_id bigint NOT NULL,
  CONSTRAINT client_declared_pkey PRIMARY KEY (client_id),
  CONSTRAINT client_declared_client_id_fkey FOREIGN KEY (client_id)
    REFERENCES client (id) ON DELETE RESTRICT
);

CREATE FUNCTION refuse_client_declared_change() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION 'client % is Declared or not: the mark is never updated',
    OLD.client_id
    USING ERRCODE = '23514', CONSTRAINT = 'client_declared_immutable';
END
$$;

CREATE TRIGGER client_declared_immutable
  BEFORE UPDATE ON client_declared
  FOR EACH ROW EXECUTE FUNCTION refuse_client_declared_change();

CREATE FUNCTION refuse_client_declared_truncate() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION
    'client_declared is never truncated: each Client is undeclared on its own'
    USING ERRCODE = '23514', CONSTRAINT = 'client_declared_immutable';
END
$$;

CREATE TRIGGER client_declared_immutable_truncate
  BEFORE TRUNCATE ON client_declared
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_client_declared_truncate();

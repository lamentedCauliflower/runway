-- Migration 0024: Declared Admins.
--
-- The Operator declares the Admins in the host's Nix configuration, and the
-- backend reconciles that declaration with the catalogue at every start
-- (ADR 0013). A Declared Admin is enabled. Declaring the login of a disabled
-- Admin enables them again, whether the Console disabled them or an earlier
-- reconciliation did when they left the configuration. An Admin who leaves the
-- configuration loses the Declared mark, and that disables them and ends every
-- session of theirs in the same transaction. A Console-disabled Admin who is
-- never declared stays disabled: the Console still has no enable action, and
-- only declaring the login ends a disable. A Declared mark is a current state,
-- so it is a row that means "Declared now", as an admin_disabled row means
-- disabled and an api_key_revoked row means revoked; no column needs a null.
--
-- Table admin_declared
--   Domains
--     admin_id  bigint, admin.id: the Admin the configuration declares, NOT
--               NULL.
--   Candidate keys
--     {admin_id}  PRIMARY KEY (admin_declared_pkey): at most one Declared mark
--                 per Admin.
--   Functional dependencies
--     The attributes are {admin_id}. A one-attribute relation has exactly one
--     FD, the trivial admin_id -> admin_id: the key determines itself and no
--     other left side exists, so every FD is trivial and every nontrivial FD
--     holds only in the empty relation. Every left side of a nontrivial FD is
--     then a superkey, so the table is in BCNF.
--   Join dependencies
--     The attributes are {admin_id}, so the only JD is the trivial
--     *[{admin_id}], whose sole component is a superkey; no nontrivial JD
--     exists over one attribute. The table is in 5NF.
--   Domain-key normal form
--     The table's own constraints are its domain (admin_id is a bigint naming
--     an admin.id) and its key, and DKNF admits exactly those: every attribute
--     is constrained to its domain and every nontrivial dependency is implied
--     by a key. The rules that cross tables are inclusion dependencies, stated
--     by the foreign key and the triggers below, as in 0008 and 0009. So the
--     table is in DKNF.
--   Rules
--     admin_id references admin (id) ON DELETE RESTRICT: a Declared mark names
--     an Admin who exists, and an Admin is never deleted (0008).
--     Declaring enables. The AFTER INSERT trigger admin_declared_enables
--     deletes that Admin's admin_disabled row in the same statement, so
--     declaring a disabled Admin leaves them enabled, and their next session
--     starts as any enabled Admin's does.
--     Leaving disables. The AFTER DELETE trigger admin_declared_disables
--     inserts an admin_disabled row, which fires 0008's
--     admin_disabled_ends_sessions and so ends every session of that Admin in
--     the same transaction.
--     admin_declared_immutable refuses every UPDATE and every TRUNCATE with
--     SQLSTATE 23514 (check_violation). Only INSERT and DELETE change the
--     mark, declaring and undeclaring: it is never updated, so it has exactly
--     two transitions.
--
-- Changed rules of admin_disabled
--   The table keeps 0008's columns, keys and JD analysis: the attributes are
--   {admin_id, disabled_at}, {admin_id} is the only candidate key, and the only
--   nontrivial JD is *[{admin_id}][{disabled_at}], which does not hold because
--   two Admins disabled at different times give the cross product of the two
--   projections, 4 rows for the 2. Only its rules change.
--   admin_disabled_final is dropped: a disable is no longer final. It is
--   replaced by admin_disabled_until_declared, which refuses every UPDATE and
--   every TRUNCATE with SQLSTATE 23514 and CONSTRAINT =
--   'admin_disabled_until_declared', and refuses a DELETE of a row whose Admin
--   is not Declared with the same SQLSTATE and constraint. So a
--   Console-disabled Admin stays disabled until someone declares the login, the
--   Console still has no enable action, and the only way back is the
--   configuration.
--   admin_disabled_not_declared refuses, on INSERT, a disable of a Declared
--   Admin with SQLSTATE 23514 and CONSTRAINT = 'admin_disabled_not_declared':
--   the configuration's mark is authoritative while it is there, so a Declared
--   Admin is never disabled.
--   Every guard that reads the other table takes SELECT ... FOR NO KEY UPDATE
--   on the Admin's admin row before it reads, so a concurrent declare and
--   disable cannot both pass: the second waits at the lock and then sees what
--   the first committed. The trigger functions are VOLATILE (plpgsql's default),
--   so each read takes a fresh snapshot. FOR NO KEY UPDATE does not conflict
--   with the FOR KEY SHARE a foreign-key check takes, so ordinary inserts that
--   reference the same Admin are not serialised.
--   admin_disabled_ends_sessions (0008) is unchanged: an inserted disable still
--   ends every session of its Admin.
--
-- The audit log
--   No trigger here writes an admin_action row, and admin_action and its tables
--   are unchanged: the configuration's history records what it declared, and
--   every audit entry still names an acting Admin (ADR 0013).
--
-- Rules enforced in the database
--   All refusals raise with USING CONSTRAINT = the rule's name, so the caller
--   reads the rule from the error's constraint name.
--   admin_declared_immutable. The BEFORE UPDATE trigger of that name refuses
--   every UPDATE, and the BEFORE TRUNCATE FOR EACH STATEMENT trigger
--   admin_declared_immutable_truncate refuses TRUNCATE, both with SQLSTATE
--   23514 and CONSTRAINT = 'admin_declared_immutable'.
--   admin_disabled_not_declared. The BEFORE INSERT trigger of that name locks
--   the Admin's admin row and refuses a disable of a Declared Admin with
--   SQLSTATE 23514 and CONSTRAINT = 'admin_disabled_not_declared'.
--   admin_disabled_until_declared. The BEFORE UPDATE OR DELETE trigger of that
--   name refuses every UPDATE with SQLSTATE 23514 and CONSTRAINT =
--   'admin_disabled_until_declared', and, after locking the Admin's admin row,
--   a DELETE whose Admin is not Declared with the same SQLSTATE and constraint.
--   The BEFORE TRUNCATE FOR EACH STATEMENT trigger
--   admin_disabled_until_declared_truncate refuses TRUNCATE with that SQLSTATE
--   and constraint too.
--   Declaring enables and leaving disables. The AFTER INSERT trigger
--   admin_declared_enables locks the Admin's admin row FOR NO KEY UPDATE and
--   then deletes that Admin's admin_disabled row, and the AFTER DELETE trigger
--   admin_declared_disables inserts one, so the mark and the disable can never
--   both be present and can never both be absent after an Admin has disabled.
--   Both run in the transaction of the statement that changed the mark.
--   All foreign keys are ON DELETE RESTRICT.

CREATE TABLE admin_declared (
  admin_id bigint NOT NULL,
  CONSTRAINT admin_declared_pkey PRIMARY KEY (admin_id),
  CONSTRAINT admin_declared_admin_id_fkey FOREIGN KEY (admin_id)
    REFERENCES admin (id) ON DELETE RESTRICT
);

-- Declaring an Admin deletes the row that disabled them, in the same statement.
-- It locks the Admin first so that a concurrent disable of the same Admin waits
-- here and then sees this Declared row, rather than passing beside it.
CREATE FUNCTION enable_declared_admin() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM 1 FROM admin a WHERE a.id = NEW.admin_id FOR NO KEY UPDATE;
  DELETE FROM admin_disabled d WHERE d.admin_id = NEW.admin_id;
  RETURN NULL;
END
$$;

CREATE TRIGGER admin_declared_enables
  AFTER INSERT ON admin_declared
  FOR EACH ROW EXECUTE FUNCTION enable_declared_admin();

-- Leaving the configuration disables the Admin: the inserted row fires 0008's
-- admin_disabled_ends_sessions, which ends every session in the same
-- transaction. The INSERT guard below locks the Admin before it reads
-- admin_declared, and the mark is already gone from this transaction's view.
CREATE FUNCTION disable_undeclared_admin() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  INSERT INTO admin_disabled (admin_id) VALUES (OLD.admin_id);
  RETURN NULL;
END
$$;

CREATE TRIGGER admin_declared_disables
  AFTER DELETE ON admin_declared
  FOR EACH ROW EXECUTE FUNCTION disable_undeclared_admin();

CREATE FUNCTION refuse_admin_declared_change() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION 'admin % is Declared or not: the mark is never updated',
    OLD.admin_id
    USING ERRCODE = '23514', CONSTRAINT = 'admin_declared_immutable';
END
$$;

CREATE TRIGGER admin_declared_immutable
  BEFORE UPDATE ON admin_declared
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_declared_change();

CREATE FUNCTION refuse_admin_declared_truncate() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION
    'admin_declared is never truncated: each Admin is undeclared on its own'
    USING ERRCODE = '23514', CONSTRAINT = 'admin_declared_immutable';
END
$$;

CREATE TRIGGER admin_declared_immutable_truncate
  BEFORE TRUNCATE ON admin_declared
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_declared_truncate();

DROP TRIGGER admin_disabled_final ON admin_disabled;

DROP FUNCTION refuse_admin_disabled_change();

-- A disable lasts until the Admin is declared. It can be neither updated nor
-- truncated, and it is deleted only for a Declared Admin, which is exactly what
-- declaring does.
CREATE FUNCTION refuse_admin_disabled_change() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF TG_OP = 'UPDATE' THEN
    RAISE EXCEPTION
      'the disable of admin % lasts until the Admin is declared: UPDATE is'
      ' refused', OLD.admin_id
      USING ERRCODE = '23514', CONSTRAINT = 'admin_disabled_until_declared';
  END IF;
  PERFORM 1 FROM admin a WHERE a.id = OLD.admin_id FOR NO KEY UPDATE;
  IF NOT EXISTS (
    SELECT 1 FROM admin_declared d WHERE d.admin_id = OLD.admin_id
  ) THEN
    RAISE EXCEPTION
      'the disable of admin % is not final: only declaring the Admin ends it',
      OLD.admin_id
      USING ERRCODE = '23514', CONSTRAINT = 'admin_disabled_until_declared';
  END IF;
  RETURN OLD;
END
$$;

CREATE TRIGGER admin_disabled_until_declared
  BEFORE UPDATE OR DELETE ON admin_disabled
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_disabled_change();

CREATE FUNCTION refuse_admin_disabled_truncate() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION
    'admin_disabled is never truncated: a disable is ended by declaring its'
    ' Admin'
    USING ERRCODE = '23514', CONSTRAINT = 'admin_disabled_until_declared';
END
$$;

CREATE TRIGGER admin_disabled_until_declared_truncate
  BEFORE TRUNCATE ON admin_disabled
  FOR EACH STATEMENT EXECUTE FUNCTION refuse_admin_disabled_truncate();

-- A Declared Admin is never disabled. The lock comes before the read, so a
-- concurrent declare either commits before this check or waits for the disable
-- it refuses.
CREATE FUNCTION refuse_declared_admin_disable() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  PERFORM 1 FROM admin a WHERE a.id = NEW.admin_id FOR NO KEY UPDATE;
  IF EXISTS (
    SELECT 1 FROM admin_declared d WHERE d.admin_id = NEW.admin_id
  ) THEN
    RAISE EXCEPTION 'admin % is Declared and cannot be disabled', NEW.admin_id
      USING ERRCODE = '23514', CONSTRAINT = 'admin_disabled_not_declared';
  END IF;
  RETURN NEW;
END
$$;

CREATE TRIGGER admin_disabled_not_declared
  BEFORE INSERT ON admin_disabled
  FOR EACH ROW EXECUTE FUNCTION refuse_declared_admin_disable();

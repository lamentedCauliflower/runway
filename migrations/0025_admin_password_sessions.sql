-- Migration 0025: Replacing an Admin's password ends their sessions.
--
-- The backend replaces a Declared Admin's argon2id hash when the configured
-- password no longer verifies (issue #137). A session that signed in with the
-- old password must not outlive its replacement, so replacing the hash ends
-- every session of that Admin in the same transaction, as disabling does in
-- 0008.
--
-- This migration adds no table, domain, candidate key or join dependency. The
-- attributes of admin and admin_session are unchanged, so the normal-form
-- analysis of 0008 stands.
--
-- Rules enforced in the database
--   admin_password_replaced_ends_sessions. The AFTER UPDATE OF password_hash
--   trigger of that name on admin runs only when
--   OLD.password_hash IS DISTINCT FROM NEW.password_hash, and calls
--   end_password_replaced_admin_sessions, which deletes every admin_session
--   row of that Admin. Writing the same hash again fires no trigger, so no
--   session ends. A later statement in the same transaction therefore sees no
--   live session of that Admin either. The rule applies to every Admin: the
--   Console has no password change, so only Declared reconciliation replaces a
--   hash.
--   The trigger writes no audit entry. Replacing a hash is not an Admin action,
--   and the trigger only deletes session rows.

CREATE FUNCTION end_password_replaced_admin_sessions() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  DELETE FROM admin_session s WHERE s.admin_id = NEW.id;
  RETURN NULL;
END
$$;

CREATE TRIGGER admin_password_replaced_ends_sessions
  AFTER UPDATE OF password_hash ON admin
  FOR EACH ROW
  WHEN (OLD.password_hash IS DISTINCT FROM NEW.password_hash)
  EXECUTE FUNCTION end_password_replaced_admin_sessions();

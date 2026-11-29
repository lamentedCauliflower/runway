-- Migration 0008: Admins and their sessions.
--
-- An Admin signs in to the Admin Console with a unique login name and a
-- password stored only as an argon2id PHC string. Each sign-in is a session:
-- the backend hands out an opaque token and Postgres holds only its sha256, so
-- a stolen row cannot be replayed. An Admin is never deleted, because the
-- audit log names them; an Admin is disabled instead, and disabling ends every
-- session of that Admin at once.
--
-- Domains
--   login_name    text matching ^[a-z][a-z0-9._-]{0,62}$ under pg_c_utf8
--                 (login_name_format): one ASCII lower-case letter, then up to
--                 62 of [a-z0-9._-], 1 to 63 characters. Lower case only, so a
--                 login needs no case folding to be unique, and matching under
--                 pg_c_utf8 keeps [a-z] ASCII whatever the cluster's locale, as
--                 source_name in 0001 does.
--   argon2id_phc  text matching
--                 ^\$argon2id\$v=19\$m=[0-9]{1,10},t=[0-9]{1,10},p=[0-9]{1,3}\$[A-Za-z0-9+/]{11,64}\$[A-Za-z0-9+/]{16,86}$
--                 under pg_c_utf8 (argon2id_phc_format): a PHC string of the
--                 C2SP spec,
--                 https://github.com/C2SP/C2SP/blob/main/phc-strings.md.
--                 The salt is B64 without padding of 8 to 48 bytes, which is 11
--                 to 64 characters, and the hash is of 12 to 64 bytes, which is
--                 16 to 86 characters. Neither keyid nor data is admitted: both
--                 add fields the pattern does not allow. m, t and p are the
--                 memory, iterations and parallelism, each a whole number of at
--                 most ten, ten and three digits. Matching under pg_c_utf8 keeps
--                 [A-Za-z0-9+/] ASCII.
--   sha256_digest  from 0006, reused for the sha256 of a session token.
--
-- Table admin
--   Domains
--     id             bigint, GENERATED ALWAYS AS IDENTITY: 1 or more, never
--                    supplied by the caller.
--     login          login_name, the Admin's login name.
--     password_hash  argon2id_phc, the Admin's password as an argon2id PHC
--                    string; the password itself is never stored.
--     created_at     timestamptz, when the Admin's row was written.
--   Candidate keys
--     {id}     PRIMARY KEY (admin_pkey).
--     {login}  UNIQUE (admin_login_key): one login name names one Admin.
--   Functional dependencies
--     The attributes are A = {id, login, password_hash, created_at}. Each
--     candidate key determines every attribute, so id -> A and login -> A, and
--     every left side that contains one of them is a superkey. No other left
--     side determines another attribute. A password hash need not be unique:
--     two Admins may choose one password. A creation time need not be either:
--     two rows written in one transaction share the value now() returns, and
--     two rows written apart may hold the same explicit time. So two Admins may
--     even share a hash and a time, and neither attribute determines anything.
--   Join dependencies
--     The attributes are A, and {id} and {login} are both candidate keys, each
--     a single attribute. A component of a JD that lies inside another adds
--     nothing to the join and drops out, so take the components pairwise
--     incomparable. 5NF asks that every nontrivial JD that holds have a
--     component containing a candidate key. Every component set covers A, so
--     id lies in some component and login in some component; a component that
--     holds id contains {id} and one that holds login contains {login}, so each
--     of those components contains a candidate key and is a superkey. So every
--     nontrivial JD has such a component, and every JD that holds is implied by
--     {id} or {login}. The witness of 0004 and 0005 refutes a JD none of whose
--     components contains a key: one row per component, with fresh ids and
--     logins on every row and a different valid PHC string and creation time
--     per row; the two keys hold, and the joined tuple, which takes each
--     component's values, is no row. No JD over these attributes is of that
--     shape, so there is none to refute. The binary JDs, whose components are
--     disjoint, do not hold in any case: two Admins that differ in all four
--     attributes refute all seven at once, because each join of two projections
--     is their cross product, 4 rows for the 2, and they refute the four-way
--     *[{id}][{login}][{password_hash}][{created_at}] too, 16 rows for the 2.
--     So the table is in BCNF and 5NF: no nontrivial JD holds that a candidate
--     key does not imply.
--   Rules
--     admin_never_deleted refuses every DELETE, with SQLSTATE 23514
--     (check_violation): an Admin is disabled, never deleted, because the audit
--     log names them.
--
-- Table admin_disabled
--   Domains
--     admin_id     bigint, admin.id: the Admin who is disabled.
--     disabled_at  timestamptz, when the Admin was disabled.
--   Candidate keys
--     {admin_id}  PRIMARY KEY (admin_disabled_pkey): at most one disable per
--                 Admin. A row means disabled and the absence of one means
--                 enabled, so no column needs a null, as the absence of an
--                 image_collection_check row is "never checked".
--   Functional dependencies
--     The attributes are {admin_id, disabled_at}. {admin_id} determines
--     disabled_at, the only FD. disabled_at does not determine admin_id: two
--     Admins disabled in one transaction share the value now() returns, and two
--     may be given the same explicit time.
--   Join dependencies
--     The attributes are {admin_id, disabled_at}, so the only nontrivial JD is
--     *[{admin_id}][{disabled_at}]. Its components share no attribute, so no
--     candidate key lies in their intersection and it is not implied; it does
--     not hold either: two Admins disabled at different times give
--     π_admin_id × π_disabled_at, 4 rows for the 2.
--   Rules
--     admin_id references admin (id) ON DELETE RESTRICT: a disabled Admin still
--     exists, and an Admin is never deleted.
--     admin_disabled_final refuses every UPDATE and every DELETE with SQLSTATE
--     23514 (check_violation): a disable is final, so nothing silently
--     re-enables an Admin and the audit log keeps its record.
--     The AFTER INSERT trigger admin_disabled_ends_sessions deletes every
--     admin_session row of that Admin in the same transaction, so disabling an
--     Admin and ending their access commit together.
--
-- Table admin_session
--   Domains
--     token_hash  sha256_digest, the sha256 of the opaque session token. The
--                 token itself is never stored, so a stolen row cannot be
--                 replayed as a sign-in.
--     admin_id    bigint, admin.id: the Admin whose sign-in this is.
--     started_at  timestamptz, when the session began.
--     expires_at  timestamptz, when it stops being live; it is after
--                 started_at.
--   Candidate keys
--     {token_hash}  PRIMARY KEY (admin_session_pkey): one session per token
--                   hash. The hashed token is all the backend presents, so it
--                   names the row.
--   Functional dependencies
--     The attributes are A = {token_hash, admin_id, started_at, expires_at}.
--     {token_hash} determines every attribute, so token_hash -> A, and every
--     left side that contains it is a superkey. No other left side determines
--     another attribute: an Admin has many sessions, so admin_id determines
--     neither the token nor the times; a time determines neither the session
--     nor its Admin, because sessions begin and end at any instant and two may
--     share one. So token_hash -> A is the only FD.
--   Join dependencies
--     The attributes are A and {token_hash} is the only candidate key. A
--     component inside another drops out, so take the components pairwise
--     incomparable. 5NF asks that every nontrivial JD that holds have a
--     component containing {token_hash}. Every component set covers A, so
--     token_hash lies in some component, and that component contains the
--     candidate key and is a superkey; so every nontrivial JD has such a
--     component, and every JD that holds is implied by {token_hash}. The
--     witness for a JD none of whose components contains a key is one row per
--     component, with a fresh token hash on every row and fresh, valid time
--     pairs that keep admin_session_expires_after_start; the key holds, and the
--     joined tuple, which takes each component's values, is no row. No JD over
--     these attributes is of that shape, so there is none to refute. The binary
--     JDs, whose components are disjoint, do not hold in any case: two
--     sessions that differ in all four attributes refute all seven at once,
--     each join of two projections being their cross product, 4 rows for the 2,
--     and they refute the four-way
--     *[{token_hash}][{admin_id}][{started_at}][{expires_at}] too, 16 for 2.
--     So the table is in BCNF and 5NF.
--   Rules
--     CHECK admin_session_expires_after_start refuses a session whose
--     expires_at is not after its started_at, with SQLSTATE 23514
--     (check_violation).
--     admin_id references admin (id) ON DELETE RESTRICT: a session belongs to
--     an Admin who exists, and an Admin is never deleted.
--     admin_session_admin_enabled refuses, on INSERT, a session whose Admin has
--     a row in admin_disabled, with SQLSTATE 23514 (check_violation).
--     Sign-out is deleting the row, and the backend may delete rows whose
--     expires_at has passed.
--     admin_session_admin_id_idx serves ending one Admin's sessions, which
--     disabling does, and admin_session_expires_at_idx serves deleting expired
--     rows.
--
-- Function admin_session_admin(sha256_digest) RETURNS bigint
--   LANGUAGE sql STABLE. It returns the Admin id of the session whose token
--   hash it is given, when that session has not expired at the statement's
--   now() and its Admin is not disabled, and NULL otherwise: for an expired
--   session, a hash no session holds, and a disabled Admin's. STABLE lets now()
--   be the statement's time, so one query reads one clock. The backend
--   authenticates with this function only, never by reading admin_session
--   itself.
--
-- Rules enforced in the database
--   All three refusals raise with USING CONSTRAINT = the rule's name, so the
--   caller reads the rule from the error's constraint name.
--   admin_never_deleted. The BEFORE DELETE trigger admin_never_deleted calls
--   refuse_admin_delete and refuses every DELETE on admin with SQLSTATE 23514
--   (check_violation) and CONSTRAINT = 'admin_never_deleted'.
--   admin_disabled_final. The BEFORE UPDATE OR DELETE trigger
--   admin_disabled_final calls refuse_admin_disabled_change and refuses both
--   with SQLSTATE 23514 and CONSTRAINT = 'admin_disabled_final'.
--   admin_session_admin_enabled. The BEFORE INSERT trigger of that name calls
--   refuse_disabled_admin_session and refuses a session for a disabled Admin
--   with SQLSTATE 23514 and CONSTRAINT = 'admin_session_admin_enabled'.
--   Ending a disabled Admin's sessions. The AFTER INSERT trigger
--   admin_disabled_ends_sessions calls end_disabled_admin_sessions and deletes
--   every admin_session row of the Admin in the transaction that disables them.
--   A later statement in the same transaction therefore sees no live session of
--   that Admin either.
--   All foreign keys are ON DELETE RESTRICT, and admin_session's and
--   admin_disabled's are also what make a session and a disable name a real
--   Admin.

CREATE DOMAIN login_name AS text
  CONSTRAINT login_name_format
  CHECK (VALUE COLLATE pg_c_utf8 ~ '^[a-z][a-z0-9._-]{0,62}$');

CREATE DOMAIN argon2id_phc AS text
  CONSTRAINT argon2id_phc_format
  CHECK (VALUE COLLATE pg_c_utf8 ~
    '^\$argon2id\$v=19\$m=[0-9]{1,10},t=[0-9]{1,10},p=[0-9]{1,3}\$[A-Za-z0-9+/]{11,64}\$[A-Za-z0-9+/]{16,86}$');

CREATE TABLE admin (
  id bigint GENERATED ALWAYS AS IDENTITY,
  login login_name NOT NULL,
  password_hash argon2id_phc NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT admin_pkey PRIMARY KEY (id),
  CONSTRAINT admin_login_key UNIQUE (login)
);

CREATE TABLE admin_disabled (
  admin_id bigint NOT NULL,
  disabled_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT admin_disabled_pkey PRIMARY KEY (admin_id),
  CONSTRAINT admin_disabled_admin_id_fkey FOREIGN KEY (admin_id)
    REFERENCES admin (id) ON DELETE RESTRICT
);

CREATE TABLE admin_session (
  token_hash sha256_digest NOT NULL,
  admin_id bigint NOT NULL,
  started_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz NOT NULL,
  CONSTRAINT admin_session_pkey PRIMARY KEY (token_hash),
  CONSTRAINT admin_session_admin_id_fkey FOREIGN KEY (admin_id)
    REFERENCES admin (id) ON DELETE RESTRICT,
  CONSTRAINT admin_session_expires_after_start CHECK (expires_at > started_at)
);

CREATE INDEX admin_session_admin_id_idx ON admin_session (admin_id);

CREATE INDEX admin_session_expires_at_idx ON admin_session (expires_at);

CREATE FUNCTION refuse_admin_delete() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION 'admin % is never deleted', OLD.id
    USING ERRCODE = '23514', CONSTRAINT = 'admin_never_deleted';
  RETURN NULL;
END
$$;

CREATE TRIGGER admin_never_deleted
  BEFORE DELETE ON admin
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_delete();

CREATE FUNCTION refuse_admin_disabled_change() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  RAISE EXCEPTION 'the disable of admin % is final', OLD.admin_id
    USING ERRCODE = '23514', CONSTRAINT = 'admin_disabled_final';
  RETURN NULL;
END
$$;

CREATE TRIGGER admin_disabled_final
  BEFORE UPDATE OR DELETE ON admin_disabled
  FOR EACH ROW EXECUTE FUNCTION refuse_admin_disabled_change();

CREATE FUNCTION refuse_disabled_admin_session() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM admin_disabled d WHERE d.admin_id = NEW.admin_id
  ) THEN
    RAISE EXCEPTION 'admin % is disabled', NEW.admin_id
      USING ERRCODE = '23514', CONSTRAINT = 'admin_session_admin_enabled';
  END IF;
  RETURN NEW;
END
$$;

CREATE TRIGGER admin_session_admin_enabled
  BEFORE INSERT ON admin_session
  FOR EACH ROW EXECUTE FUNCTION refuse_disabled_admin_session();

CREATE FUNCTION end_disabled_admin_sessions() RETURNS trigger
  LANGUAGE plpgsql
AS $$
BEGIN
  DELETE FROM admin_session s WHERE s.admin_id = NEW.admin_id;
  RETURN NULL;
END
$$;

CREATE TRIGGER admin_disabled_ends_sessions
  AFTER INSERT ON admin_disabled
  FOR EACH ROW EXECUTE FUNCTION end_disabled_admin_sessions();

CREATE FUNCTION admin_session_admin(token sha256_digest) RETURNS bigint
  LANGUAGE sql STABLE
AS $$
  SELECT s.admin_id
    FROM admin_session s
   WHERE s.token_hash = token
     AND s.expires_at > now()
     AND NOT EXISTS (
       SELECT 1 FROM admin_disabled d WHERE d.admin_id = s.admin_id
     )
$$;

-- Upgrade test for migration 0009: Clients and their API keys.
--
-- The harness runs this after the catalogue fixture has been loaded and the
-- remaining migrations applied, so the file shows that a Client and its key
-- can be registered on the catalogue that is already there. The file runs in
-- one transaction and rolls it back, so later upgrade tests do not see it.

BEGIN;

CREATE FUNCTION pg_temp.sha(seed text) RETURNS bytea
  LANGUAGE sql IMMUTABLE
AS $$ SELECT decode(md5($1) || md5($1), 'hex') $$;

INSERT INTO client (name) VALUES ('main-frontend-0009');

INSERT INTO api_key (client_id, key_hash, prefix)
SELECT id, pg_temp.sha('upgrade key'), 'rk_live'
  FROM client
 WHERE name = 'main-frontend-0009';

DO $$
DECLARE
  client_id bigint;
  found bigint;
BEGIN
  SELECT id INTO client_id FROM client WHERE name = 'main-frontend-0009';
  IF client_id IS NULL THEN
    RAISE EXCEPTION 'the Client was not registered on the upgraded catalogue';
  END IF;

  SELECT api_key_client(pg_temp.sha('upgrade key')) INTO found;
  IF found IS DISTINCT FROM client_id THEN
    RAISE EXCEPTION 'the key named Client %, expected %', found, client_id;
  END IF;
END
$$;

-- Revoking the key keeps it and stops it naming the Client.
INSERT INTO api_key_revoked (api_key_id)
SELECT k.id
  FROM api_key AS k
  JOIN client AS c ON c.id = k.client_id
 WHERE c.name = 'main-frontend-0009';

DO $$
DECLARE
  found bigint;
BEGIN
  SELECT api_key_client(pg_temp.sha('upgrade key')) INTO found;
  IF found IS NOT NULL THEN
    RAISE EXCEPTION 'the revoked key still named Client %', found;
  END IF;
END
$$;

ROLLBACK;

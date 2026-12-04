#!/usr/bin/env bash
# The schema test harness.
#
#   nix run .#schema-test  (from the repository root; supplies sqlx-cli)
#   ./scripts/schema-test.sh  (with sqlx and docker already on PATH)
#
# It starts a fresh postgres:18 container and runs two databases in it.
#
# The fresh database applies every migration in migrations/ with
# `sqlx migrate run`, applies them a second time and checks _sqlx_migrations did
# not change, and runs every tests/*.sql file through psql.
#
# The upgrade database applies migrations up to and including the deployed
# version (0007, the schema of 2026-11-29) with `sqlx migrate run
# --target-version`, loads the catalogue fixture in tests/upgrade/fixture.sql,
# fingerprints every table, applies the remaining migrations, checks the
# fingerprints did not change, runs the deployed Worker's own writes from
# scripts/upgrade/worker-writes.sql, and runs every tests/upgrade/*.sql file
# other than the fixture.
#
# In both databases it fails if a migration left an index with
# pg_index.indisvalid = false, as an interrupted CREATE INDEX CONCURRENTLY does.
# It removes the container in every case.

set -euo pipefail
shopt -s nullglob

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." && pwd)

MIGRATIONS_DIR=${RUNWAY_MIGRATIONS:-$REPO_ROOT/migrations}
TESTS_DIR=${RUNWAY_TESTS:-$REPO_ROOT/tests}
UPGRADE_DIR=${RUNWAY_UPGRADE:-$REPO_ROOT/scripts/upgrade}
UPGRADE_TESTS_DIR=$TESTS_DIR/upgrade
FIXTURE=$UPGRADE_TESTS_DIR/fixture.sql
FINGERPRINT_QUERIES=$UPGRADE_DIR/table-fingerprint.sql
WORKER_WRITES=$UPGRADE_DIR/worker-writes.sql

# The version deployed on 2026-11-29 (ADR 0005). The upgrade database stops here,
# and every later migration is what the upgrade run proves safe on those rows.
DEPLOYED_VERSION=${RUNWAY_DEPLOYED_VERSION:-7}

POSTGRES_IMAGE=${POSTGRES_IMAGE:-docker.io/library/postgres:18}
DB_USER=runway
DB_PASSWORD=runway
DB_NAME=runway
UPGRADE_DB_NAME=${DB_NAME}_upgrade

CONTAINER="runway-schema-test-$$-$RANDOM"
WORK_DIR=$(mktemp -d)

log() { printf '==> %s\n' "$*" >&2; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

cleanup() {
  docker rm --force "$CONTAINER" >/dev/null 2>&1 || true
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

command -v docker >/dev/null || fail "docker is not on PATH"
command -v sqlx >/dev/null || fail "sqlx is not on PATH; run 'nix run .#schema-test' from the repository root instead"

migration_files=("$MIGRATIONS_DIR"/*.sql)
[ "${#migration_files[@]}" -gt 0 ] || fail "no migrations in $MIGRATIONS_DIR"
[ -f "$FIXTURE" ] || fail "no upgrade fixture at $FIXTURE"
[ -f "$FINGERPRINT_QUERIES" ] || fail "no fingerprint queries at $FINGERPRINT_QUERIES"
[ -f "$WORKER_WRITES" ] || fail "no Worker writes at $WORKER_WRITES"

log "starting $POSTGRES_IMAGE as $CONTAINER"
docker run --detach --name "$CONTAINER" \
  --env POSTGRES_USER="$DB_USER" \
  --env POSTGRES_PASSWORD="$DB_PASSWORD" \
  --env POSTGRES_DB="$DB_NAME" \
  --publish 127.0.0.1::5432 \
  "$POSTGRES_IMAGE" >/dev/null ||
  fail "could not start $POSTGRES_IMAGE"

# The image's first start runs a temporary server that listens only on the Unix
# socket, so wait for the real one over TCP.
log "waiting for $CONTAINER to accept TCP connections"
ready=false
for _ in $(seq 1 120); do
  if docker exec "$CONTAINER" pg_isready -h 127.0.0.1 -p 5432 -U "$DB_USER" -d "$DB_NAME" >/dev/null 2>&1; then
    ready=true
    break
  fi
  sleep 1
done
if [ "$ready" != true ]; then
  fail "$CONTAINER did not become ready"
fi

PORT=$(docker port "$CONTAINER" 5432/tcp | head -n 1 | sed 's/.*://') ||
  fail "could not read the published port of $CONTAINER"
[ -n "$PORT" ] || fail "$CONTAINER published no port"
DATABASE_URL="postgres://$DB_USER:$DB_PASSWORD@127.0.0.1:$PORT/$DB_NAME?sslmode=disable"
UPGRADE_DATABASE_URL="postgres://$DB_USER:$DB_PASSWORD@127.0.0.1:$PORT/$UPGRADE_DB_NAME?sslmode=disable"
log "postgres is listening on 127.0.0.1:$PORT"

# psql in one database, unaligned and tuples-only so that a query's rows are the
# lines its caller reads.
psql_db() {
  local db=$1
  shift
  docker exec --interactive "$CONTAINER" \
    psql --no-psqlrc --quiet --no-align --tuples-only \
    --username "$DB_USER" --dbname "$db" \
    --set ON_ERROR_STOP=on "$@"
}

psql_run() { psql_db "$DB_NAME" "$@"; }
psql_upgrade() { psql_db "$UPGRADE_DB_NAME" "$@"; }

apply_migrations() {
  sqlx migrate run --source "$MIGRATIONS_DIR" --database-url "$DATABASE_URL"
}

apply_deployed_migrations() {
  sqlx migrate run --source "$MIGRATIONS_DIR" --database-url "$UPGRADE_DATABASE_URL" \
    --target-version "$DEPLOYED_VERSION"
}

apply_upgrade_migrations() {
  sqlx migrate run --source "$MIGRATIONS_DIR" --database-url "$UPGRADE_DATABASE_URL"
}

migration_state() {
  psql_run --command 'SELECT version, description, installed_on, success, checksum FROM _sqlx_migrations ORDER BY version'
}

# An interrupted CREATE INDEX CONCURRENTLY leaves the index behind with
# pg_index.indisvalid = false, and sqlx then records the migration as failed or
# refuses to run it again (research: issue #55, comment 1317). Fail on any.
check_indexes() {
  local db=$1
  local invalid
  invalid=$(psql_db "$db" --command "
    SELECT c.relname
      FROM pg_index i
      JOIN pg_class c ON c.oid = i.indexrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE NOT i.indisvalid
       AND n.nspname NOT IN ('pg_catalog', 'information_schema')
     ORDER BY c.relname") ||
    fail "could not read pg_index in $db"
  if [ -n "$invalid" ]; then
    fail "$db has INVALID index(es): $(printf '%s' "$invalid" | paste -sd' ' -)"
  fi
}

log "applying $((${#migration_files[@]})) migration(s) with $(sqlx --version)"
apply_migrations || fail "sqlx migrate run failed"

log "applying the migrations again; _sqlx_migrations must not change"
before=$(migration_state) || fail "could not read _sqlx_migrations"
apply_migrations || fail "the second sqlx migrate run failed"
after=$(migration_state) || fail "could not read _sqlx_migrations"
[ "$before" = "$after" ] || fail "the second sqlx migrate run changed _sqlx_migrations"

log "checking every index in $DB_NAME is valid"
check_indexes "$DB_NAME"

test_files=("$TESTS_DIR"/*.sql)
[ "${#test_files[@]}" -gt 0 ] || fail "no test files in $TESTS_DIR"

for file in "${test_files[@]}"; do
  log "testing $(basename "$file")"
  psql_run --file - <"$file" || fail "$(basename "$file") failed"
done

# The upgrade run. A second database in the same container, so the fresh
# database's tests and this fixture never meet.
log "creating $UPGRADE_DB_NAME for the upgrade run"
psql_run --command "CREATE DATABASE \"$UPGRADE_DB_NAME\"" ||
  fail "could not create $UPGRADE_DB_NAME"

log "applying migrations up to and including $DEPLOYED_VERSION to $UPGRADE_DB_NAME"
apply_deployed_migrations ||
  fail "sqlx migrate run --target-version $DEPLOYED_VERSION failed"

deployed_state=$(psql_upgrade --command \
  'SELECT coalesce(max(version), 0) FROM _sqlx_migrations WHERE success') ||
  fail "could not read _sqlx_migrations in $UPGRADE_DB_NAME"
[ "$deployed_state" = "$DEPLOYED_VERSION" ] ||
  fail "$UPGRADE_DB_NAME is at migration $deployed_state, expected $DEPLOYED_VERSION"

log "loading $(basename "$FIXTURE")"
psql_upgrade --file - <"$FIXTURE" || fail "$(basename "$FIXTURE") failed"

# The fingerprint statements name the tables and columns that exist at the
# deployed version, so the same statements can run again after the remaining
# migrations. The first run also proves the fixture leaves no table empty.
psql_upgrade --file - <"$FINGERPRINT_QUERIES" >"$WORK_DIR/fingerprint.sql" ||
  fail "could not write the fingerprint queries"
[ -s "$WORK_DIR/fingerprint.sql" ] || fail "the fingerprint queries are empty"

fingerprint_before=$WORK_DIR/fingerprint-before
fingerprint_after=$WORK_DIR/fingerprint-after

psql_upgrade --file - <"$WORK_DIR/fingerprint.sql" >"$fingerprint_before" ||
  fail "the fingerprint of the deployed schema failed"
[ -s "$fingerprint_before" ] || fail "the fingerprint of the deployed schema is empty"

while IFS='|' read -r table rows _digest; do
  case "$rows" in
    0 | '') fail "the fixture leaves $table empty" ;;
  esac
done <"$fingerprint_before"

log "applying the remaining migrations to $UPGRADE_DB_NAME"
apply_upgrade_migrations || fail "the remaining sqlx migrate run failed"

log "checking every index in $UPGRADE_DB_NAME is valid"
check_indexes "$UPGRADE_DB_NAME"

psql_upgrade --file - <"$WORK_DIR/fingerprint.sql" >"$fingerprint_after" ||
  fail "the fingerprint of the upgraded schema failed"

if ! diff -u "$fingerprint_before" "$fingerprint_after" >"$WORK_DIR/fingerprint.diff"; then
  sed 's/^/    /' "$WORK_DIR/fingerprint.diff" >&2
  fail "a migration changed a deployed row: the fingerprint differs"
fi

log "running the deployed Worker's writes in $UPGRADE_DB_NAME"
psql_upgrade --file - <"$WORKER_WRITES" || fail "the deployed Worker's writes failed"

upgrade_test_files=("$UPGRADE_TESTS_DIR"/*.sql)

for file in "${upgrade_test_files[@]}"; do
  [ "$(basename "$file")" != "$(basename "$FIXTURE")" ] || continue
  log "upgrade-testing $(basename "$file")"
  psql_upgrade --file - <"$file" || fail "upgrade test $(basename "$file") failed"
done

log "all schema tests passed"

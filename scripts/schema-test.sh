#!/usr/bin/env bash
# The schema test harness.
#
#   nix run .            (from the repository root; supplies sqlx-cli)
#   ./scripts/schema-test.sh  (with sqlx and docker already on PATH)
#
# It starts a fresh postgres:18 container, applies every migration in
# migrations/ with `sqlx migrate run`, applies them a second time and checks
# _sqlx_migrations did not change, runs every tests/*.sql file through psql,
# and removes the container in every case.

set -euo pipefail
shopt -s nullglob

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." && pwd)

MIGRATIONS_DIR=${RUNWAY_MIGRATIONS:-$REPO_ROOT/migrations}
TESTS_DIR=${RUNWAY_TESTS:-$REPO_ROOT/tests}

POSTGRES_IMAGE=${POSTGRES_IMAGE:-docker.io/library/postgres:18}
DB_USER=runway
DB_PASSWORD=runway
DB_NAME=runway

CONTAINER="runway-schema-test-$$-$RANDOM"

log() { printf '==> %s\n' "$*" >&2; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

cleanup() {
  docker rm --force "$CONTAINER" >/dev/null 2>&1 || true
}
trap cleanup EXIT
trap 'exit 130' INT TERM

command -v docker >/dev/null || fail "docker is not on PATH"
command -v sqlx >/dev/null || fail "sqlx is not on PATH; run 'nix run .' from the repository root instead"

migration_files=("$MIGRATIONS_DIR"/*.sql)
[ "${#migration_files[@]}" -gt 0 ] || fail "no migrations in $MIGRATIONS_DIR"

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
log "postgres is listening on 127.0.0.1:$PORT"

psql_run() {
  docker exec --interactive "$CONTAINER" \
    psql --no-psqlrc --quiet --no-align --tuples-only \
    --username "$DB_USER" --dbname "$DB_NAME" \
    --set ON_ERROR_STOP=on "$@"
}

apply_migrations() {
  sqlx migrate run --source "$MIGRATIONS_DIR" --database-url "$DATABASE_URL"
}

migration_state() {
  psql_run --command 'SELECT version, description, installed_on, success, checksum FROM _sqlx_migrations ORDER BY version'
}

log "applying $((${#migration_files[@]})) migration(s) with $(sqlx --version)"
apply_migrations || fail "sqlx migrate run failed"

log "applying the migrations again; _sqlx_migrations must not change"
before=$(migration_state) || fail "could not read _sqlx_migrations"
apply_migrations || fail "the second sqlx migrate run failed"
after=$(migration_state) || fail "could not read _sqlx_migrations"
[ "$before" = "$after" ] || fail "the second sqlx migrate run changed _sqlx_migrations"

test_files=("$TESTS_DIR"/*.sql)
[ "${#test_files[@]}" -gt 0 ] || fail "no test files in $TESTS_DIR"

for file in "${test_files[@]}"; do
  log "testing $(basename "$file")"
  psql_run --file - <"$file" || fail "$(basename "$file") failed"
done

log "all schema tests passed"

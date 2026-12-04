#!/usr/bin/env bash
# The schema test harness.
#
#   devenv shell -- nix run .#schema-test   (from the repository root)
#   ./scripts/schema-test.sh                (with sqlx and psql on PATH)
#
# It creates a fresh database on the Postgres that devenv runs, reached through
# the PGHOST and PGPORT that devenv exports. Two runs never share a database,
# and it drops its database when it ends, in every case.
#
# The database applies every migration in migrations/ with `sqlx migrate run`,
# applies them a second time and checks _sqlx_migrations did not change, fails
# if a migration left an index with pg_index.indisvalid = false, and runs every
# tests/*.sql file through psql.

set -euo pipefail
shopt -s nullglob

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/.." && pwd)

MIGRATIONS_DIR=${RUNWAY_MIGRATIONS:-$REPO_ROOT/migrations}
TESTS_DIR=${RUNWAY_TESTS:-$REPO_ROOT/tests}

# This run's own database, dropped in every case. The PID and $RANDOM keep two
# runs, even of the same script, apart.
DB_NAME=runway_schema_test_$$_$RANDOM
DB_USER=${PGUSER:-$(id -un)}

log() { printf '==> %s\n' "$*" >&2; }
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

cleanup() {
  dropdb --if-exists --force "$DB_NAME" >/dev/null 2>&1 || true
}
trap cleanup EXIT
trap 'exit 130' INT TERM

command -v sqlx >/dev/null || fail "sqlx is not on PATH; run 'nix run .#schema-test' from the repository root instead"
command -v psql >/dev/null || fail "psql is not on PATH"
[ -n "${PGHOST:-}" ] || fail "PGHOST is not set; run in 'devenv shell' with the Postgres process up"
[ -n "${PGPORT:-}" ] || fail "PGPORT is not set; run in 'devenv shell' with the Postgres process up"

migration_files=("$MIGRATIONS_DIR"/*.sql)
[ "${#migration_files[@]}" -gt 0 ] || fail "no migrations in $MIGRATIONS_DIR"

DATABASE_URL="postgres:///$DB_NAME?host=$PGHOST&port=$PGPORT&user=$DB_USER"

# psql in one database, unaligned and tuples-only so that a query's rows are the
# lines its caller reads.
psql_db() {
  local db=$1
  shift
  psql --no-psqlrc --quiet --no-align --tuples-only \
    --username "$DB_USER" --dbname "$db" \
    --set ON_ERROR_STOP=on "$@"
}

psql_run() { psql_db "$DB_NAME" "$@"; }

apply_migrations() {
  sqlx migrate run --source "$MIGRATIONS_DIR" --database-url "$DATABASE_URL"
}

migration_state() {
  psql_run --command 'SELECT version, description, installed_on, success, checksum FROM _sqlx_migrations ORDER BY version'
}

# An interrupted CREATE INDEX CONCURRENTLY leaves the index behind with
# pg_index.indisvalid = false, and sqlx then records the migration as failed or
# refuses to run it again (research: issue #55, comment 1317). Fail on any.
check_indexes() {
  local invalid
  invalid=$(psql_run --command "
    SELECT c.relname
      FROM pg_index i
      JOIN pg_class c ON c.oid = i.indexrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE NOT i.indisvalid
       AND n.nspname NOT IN ('pg_catalog', 'information_schema')
     ORDER BY c.relname") ||
    fail "could not read pg_index in $DB_NAME"
  if [ -n "$invalid" ]; then
    fail "$DB_NAME has INVALID index(es): $(printf '%s' "$invalid" | paste -sd' ' -)"
  fi
}

log "creating $DB_NAME on the Postgres at $PGHOST:$PGPORT"
createdb --username "$DB_USER" --maintenance-db postgres "$DB_NAME" ||
  fail "could not create $DB_NAME"

log "applying $((${#migration_files[@]})) migration(s) with $(sqlx --version)"
apply_migrations || fail "sqlx migrate run failed"

log "applying the migrations again; _sqlx_migrations must not change"
before=$(migration_state) || fail "could not read _sqlx_migrations"
apply_migrations || fail "the second sqlx migrate run failed"
after=$(migration_state) || fail "could not read _sqlx_migrations"
[ "$before" = "$after" ] || fail "the second sqlx migrate run changed _sqlx_migrations"

log "checking every index in $DB_NAME is valid"
check_indexes

test_files=("$TESTS_DIR"/*.sql)
[ "${#test_files[@]}" -gt 0 ] || fail "no test files in $TESTS_DIR"

for file in "${test_files[@]}"; do
  log "testing ${file##*/}"
  psql_run --file - <"$file" || fail "${file##*/} failed"
done

log "all schema tests passed"

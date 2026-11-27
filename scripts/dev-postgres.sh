#!/usr/bin/env bash
# Starts a dev Postgres 18, applies the migrations, and prints its DATABASE_URL.
#
#   ./scripts/dev-postgres.sh
#   DATABASE_URL=$(./scripts/dev-postgres.sh) cargo sqlx prepare --workspace
#
# Needs docker and sqlx on PATH; `nix develop` provides sqlx-cli. The container
# and its data stay for the next run; `docker rm --force runway-dev-postgres`
# starts over.

set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
CONTAINER=${RUNWAY_DEV_POSTGRES_CONTAINER:-runway-dev-postgres}
IMAGE=${POSTGRES_IMAGE:-docker.io/library/postgres:18}
DB_USER=runway
DB_PASSWORD=runway
DB_NAME=runway

log() { printf '==> %s\n' "$*" >&2; }

command -v docker >/dev/null || { log "docker is not on PATH"; exit 1; }
command -v sqlx >/dev/null || { log "sqlx is not on PATH; run 'nix develop' first"; exit 1; }

if ! docker start "$CONTAINER" >/dev/null 2>&1; then
  log "starting $IMAGE as $CONTAINER"
  docker run --detach --name "$CONTAINER" \
    --env POSTGRES_USER="$DB_USER" \
    --env POSTGRES_PASSWORD="$DB_PASSWORD" \
    --env POSTGRES_DB="$DB_NAME" \
    --publish 127.0.0.1::5432 \
    "$IMAGE" >/dev/null
fi

PORT=$(docker port "$CONTAINER" 5432/tcp | head -n 1 | sed 's/.*://')
[ -n "$PORT" ] || { log "$CONTAINER published no port"; exit 1; }

# The image's first start runs a socket-only temporary server, so wait for TCP.
for _ in $(seq 1 120); do
  if docker exec "$CONTAINER" pg_isready -h 127.0.0.1 -p 5432 -U "$DB_USER" -d "$DB_NAME" >/dev/null 2>&1; then
    break
  fi
  sleep 1
done

DATABASE_URL="postgres://$DB_USER:$DB_PASSWORD@127.0.0.1:$PORT/$DB_NAME?sslmode=disable"
log "applying the migrations"
sqlx migrate run --source "$ROOT/migrations" --database-url "$DATABASE_URL" >&2
echo "$DATABASE_URL"

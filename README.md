# runway

Runway photography catalogue for fashion designers, and the Workers that fill it from Sources such as firstVIEW. See [GLOSSARY.md](GLOSSARY.md) for the terms.

## Schema

The catalogue's Postgres schema is the migrations in `migrations/`, in sqlx's simple format: `migrations/<NNNN>_<name>.sql`, a 4-digit version from `0001`, applied in that order, not reversible. The Worker embeds them with `sqlx::migrate!` and applies them at startup.

sqlx records a checksum of each file in `_sqlx_migrations`, so an applied migration is never edited: add a new one. `.gitattributes` forces LF line endings on `*.sql`, because a CRLF file would change the checksum.

Every migration opens with a comment stating, for each table it creates, the candidate keys, the domain of every column, and the join dependencies checked. The schema is the backend's contract, so those comments are part of it.

## Testing the schema

One command runs the whole harness, from the repository root:

```sh
nix run .
```

It:

1. starts a fresh `docker.io/library/postgres:18` container, published on a free loopback port;
2. waits for it over TCP with `pg_isready -h 127.0.0.1`, because the image's first start runs a socket-only temporary server;
3. applies every migration with `sqlx migrate run`, using sqlx-cli 0.9.x from nix, pinned by `flake.lock`;
4. runs `sqlx migrate run` a second time, and fails if `_sqlx_migrations` changed;
5. runs every `tests/*.sql` file through `psql` with `ON_ERROR_STOP=on`;
6. exits non-zero on the first failure, and removes the container in every case.

It needs `nix` with flakes, and rootless Docker (or Podman behind a `docker` shim). The first run pulls the image. `POSTGRES_IMAGE` overrides the image, and `RUNWAY_MIGRATIONS` / `RUNWAY_TESTS` the directories.

`nix run .` tests the tree that git tracks, so `git add` a new file before running it. To run it without nix, put `sqlx` 0.9.x on `PATH` and run `./scripts/schema-test.sh`, which reads the working tree.

## Adding a test

Each migration `<NNNN>_<name>.sql` gets its own `tests/<NNNN>_<name>.sql`; the harness runs every `tests/*.sql` in name order, in one `psql` session each. A test file runs in a transaction that it rolls back, so files do not see each other's rows.

Assertions are `DO` blocks that raise unless the schema does what the migration's header claims. Test query results, and constraint failures: name the SQLSTATE (`unique_violation`, `check_violation`, …) and the constraint that must raise it, never the text of the DDL. `tests/0001_source.sql` is the model.

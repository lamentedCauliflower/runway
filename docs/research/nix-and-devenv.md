# Research: runway as a Nix flake, with devenv instead of Docker

Gathered on 2026-12-04 for [ADR 0012](../adr/0012-nix-flake-and-devenv-no-docker.md) and [ADR 0013](../adr/0013-declared-admins-clients-and-keys.md). nixpkgs is the revision `flake.lock` pins, [`2786a2a`](https://github.com/NixOS/nixpkgs/tree/2786a2a72088ecf32aea5b3ec52099e6a7cff78f) (26.11, 2026-11-21); devenv is 2.4.1 on `main`, read at [`a025877`](https://github.com/cachix/devenv/tree/a025877) (2026-12-02); its latest release is `v2.4.0` (2026-09-24).

## What nixpkgs has

| Need | nixpkgs | Version |
| --- | --- | --- |
| Rust toolchain (`rust-version = "1.99"`) | `rustc`, `cargo` | 1.99.1 |
| sqlx-cli for the schema harness | `sqlx-cli` | 0.9.0 |
| Postgres 18 | `postgresql_18` | 18.7 |
| S3 store | `rustfs` | 1.0.6 (docker-compose ran 1.0.7) |
| MinIO | removed: "abandoned upstream. Use alternatives such as Garage, SeaweedFS, or Ceph" | none |

- NixOS has a RustFS module, [`nixos/modules/services/web-servers/rustfs.nix`](https://github.com/NixOS/nixpkgs/blob/2786a2a72088ecf32aea5b3ec52099e6a7cff78f/nixos/modules/services/web-servers/rustfs.nix): `services.rustfs.enable`, `settings` (environment, data in `RUSTFS_VOLUMES`, default `/var/lib/rustfs`), and `environmentFile` for `RUSTFS_ACCESS_KEY` and `RUSTFS_SECRET_KEY`. Its assertions refuse those keys in `settings`, so they never reach the store. It has a NixOS test, `nixosTests.rustfs`.
- NixOS's Postgres module, [`nixos/modules/services/databases/postgresql.nix`](https://github.com/NixOS/nixpkgs/blob/2786a2a72088ecf32aea5b3ec52099e6a7cff78f/nixos/modules/services/databases/postgresql.nix), creates a role and a database it owns with `ensureDatabases` and `ensureUsers.*.ensureDBOwnership`. A service whose system user has the role's name then connects over the Unix socket with peer authentication, with no password.

## What devenv has

- [`services.postgres`](https://github.com/cachix/devenv/blob/a025877/src/modules/services/postgres.nix): `package` (so `pkgs.postgresql_18`), `initialDatabases`, `initialScript`, and `listen_addresses` (empty by default: Unix socket only). It exports `PGHOST` and `PGPORT`.
- [`services.rustfs`](https://github.com/cachix/devenv/blob/a025877/src/modules/services/rustfs.nix): `package` (default `pkgs.rustfs`), `bind` (`127.0.0.1`), `port` (9000, allocated with `ports.api.allocate`), `accessKey` and `secretKey`, and an HTTP readiness probe. Its keys are development values and land in the store, which is fine for a dev stack only.
- `devenv test` starts the processes, runs `enterTest`, and stops them, which is what the end-to-end tests need in place of testcontainers.

## The Workspace

- Agents' Workspaces have `/dev/kvm`, and nix's `system-features` include `kvm` and `nixos-test`, so a `pkgs.testers.runNixOSTest` check of the module builds and runs there.
- The Ferro's coding standards (`nix.md`, in the `coding-standards` skill) package a Rust workspace with `rustPlatform.buildRustPackage` and `cargoLock.lockFile`, and takes secrets in a NixOS service through `LoadCredential`.

## Today's Docker footprint (to remove)

Every place the repository names Docker, Compose or a container, as of `main` at `91ddf46`; line numbers are that revision's. A `container` in the HTML fixtures under `worker/tests/fixtures/` is firstVIEW's markup, not Docker.

Files and dependencies:

- `Dockerfile` and `.dockerignore`: the one image with both binaries.
- `docker-compose.yml`: Postgres 18, RustFS 1.0.7, the Worker and `runway-api`, with the test defaults (`RUNWAY_STORAGE_BUDGET=10GB`, `RUNWAY_CRAWL_ORDER=random`, `RUNWAY_CRAWL_SEED=2026`) and the API on `127.0.0.1:8080`, the Console on `127.0.0.1:8081`.
- `testcontainers`: the workspace dependency in `Cargo.toml:34` (`testcontainers = "0.28"`), the dev-dependency in `api/Cargo.toml:38` and `worker/Cargo.toml:30`, and its entries in `Cargo.lock` (with `docker_credential`, which it pulls in).
- `worker/tests/worker.rs` and `api/tests/harness/mod.rs` start `postgres:18` and `rustfs/rustfs:1.0.7` through testcontainers: the imports (`worker.rs:21-23`, `mod.rs:19-21`), the `Containers` struct and its `containers()` (`worker.rs:37-44` and `524-560`, `mod.rs:34-80`), and the module docs that say "in containers" (`worker.rs:1-3`, `mod.rs:1-3`).
- `scripts/schema-test.sh` starts a fresh `postgres:18` container (its header at `:5-8`, `POSTGRES_IMAGE` at `:43`, the container from `:49`), and `scripts/dev-postgres.sh` a kept one, `runway-dev-postgres` (its header at `:7-9`, `RUNWAY_DEV_POSTGRES_CONTAINER` and `POSTGRES_IMAGE` at `:14-15`).

Comments whose reason is Docker or Compose (the behaviour stays, the reason must not name them):

- `worker/src/shutdown.rs:12`, the `GRACE` doc comment: "The whole stop, release included, must fit Docker's 10 second grace." Its reason becomes the stop timeout the NixOS module gives the service (systemd's `TimeoutStopSec`).
- `worker/src/main.rs:73-75` and `api/src/main.rs:72-73`: "Compose starts the Worker [the API] alongside Postgres and RustFS", the reason each waits for both instead of exiting.
- `worker/tests/worker.rs:1230-1232`, the doc of `a_worker_started_before_postgres_waits_and_stops_cleanly`: "docker-compose starts the Worker …" and its `service_healthy` gate.

The README:

- `:5`, the contents: the links to "getting started with docker-compose", "production settings", "for `runway-api`" and "the upgrade".
- `:32`, the clean stop: "inside Docker's 10 second grace".
- `:49`, `runway-api`: "It is in the same image as the Worker, at `/usr/local/bin/runway-api`", and its link to `#running-with-docker-compose`.
- `:99`, `RUNWAY_ADMIN_LISTEN`: "in a container set `0.0.0.0:8081` … as `docker-compose.yml` does".
- `:104-141`, "Running with docker-compose", with "First Admin, first Client key" (`docker compose run … create-admin` at `:123`).
- `:143-192`, "Production settings" and "Production: `runway-api`": the image, `docker run`, and `docker-compose.production.yml`.
- `:194-200`, "Upgrading the deployed stack" (ADR 0012 drops the upgrade as well).
- `:218`, the end-to-end tests "need Docker (or Podman behind a Docker socket)", and "need no Docker" for `cargo test --bins`.
- `:222`, "as the `Dockerfile` does".
- `:229`, "The dev Postgres is a container named `runway-dev-postgres`".
- `:245-251`, the schema harness's steps: a fresh `docker.io/library/postgres:18` container, the image's first start, and the container removed in every case.
- `:257`, the harness "needs … rootless Docker (or Podman behind a `docker` shim)", "The first run pulls the image", and `POSTGRES_IMAGE`.

The ADRs: [ADR 0001](../adr/0001-images-in-s3-metadata-in-postgres.md) said docker-compose runs RustFS from a pinned `rustfs/rustfs` image for development and tests. Its decision stands, and ADR 0012 amends that clause in its text, so nothing is left there to remove. ADR 0005's production compose override is superseded with the rest of ADR 0005, and ADR 0001's rejection of MinIO for no longer publishing Docker images is history, not footprint.

# Research: runway as a Nix flake, with devenv instead of Docker

Gathered on 2026-12-04 for [ADR 0012](../adr/0012-nix-flake-and-devenv-no-docker.md) and [ADR 0013](../adr/0013-declared-admins-clients-and-keys.md). nixpkgs is the revision `flake.lock` pins, [`2786a2a`](https://github.com/NixOS/nixpkgs/tree/2786a2a72088ecf32aea5b3ec52099e6a7cff78f) (26.11, 2026-11-21); devenv is 2.4.0, read at [`a025877`](https://github.com/cachix/devenv/tree/a025877) (2026-12-02).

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

- `Dockerfile` and `.dockerignore`: the one image with both binaries.
- `docker-compose.yml`: Postgres 18, RustFS 1.0.7, the Worker and `runway-api`, with the test defaults (`RUNWAY_STORAGE_BUDGET=10GB`, `RUNWAY_CRAWL_ORDER=random`, `RUNWAY_CRAWL_SEED=2026`) and the API on `127.0.0.1:8080`, the Console on `127.0.0.1:8081`.
- `testcontainers` in the dev-dependencies of `api` and `worker`: `worker/tests/worker.rs` and `api/tests/harness/mod.rs` start `postgres:18` and `rustfs/rustfs:1.0.7`.
- `scripts/schema-test.sh` and `scripts/dev-postgres.sh` start a `postgres:18` container.
- The README's sections on docker-compose, the production compose override and the upgrade.

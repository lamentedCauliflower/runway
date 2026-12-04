---
status: accepted
---

# Runway ships as a Nix flake, devenv runs it for development, and Docker is gone

Production is a NixOS host, and nothing is deployed yet (Operator, 2026-12-04). So runway ships as a Nix flake: the `runway` package (the Worker and `runway-api`, built offline from `.sqlx`), a NixOS module that runs both as hardened systemd services and by default sets up Postgres 18 and RustFS on the same host, an overlay, and checks that include a NixOS VM test of the module. devenv replaces `docker-compose.yml` and the flake's dev shell: `devenv up` runs Postgres 18, RustFS, the Worker and `runway-api`, the end-to-end tests and the schema harness use its Postgres and RustFS, and `devenv test` is the one check command. Docker leaves the repository entirely: the `Dockerfile`, the compose file, testcontainers, the scripts' containers, and every mention in the README and the code's comments ([the inventory](../research/nix-and-devenv.md#todays-docker-footprint-to-remove)). It amends [ADR 0001](0001-images-in-s3-metadata-in-postgres.md), whose RustFS for development and tests was a pinned image run by docker-compose.

This supersedes [ADR 0005](0005-upgrade-the-deployed-stack-in-place.md). With no deployed stack, a change may break the schema, the settings or `/v1`, and the schema harness drops its upgrade run. The first deploy brings a new ADR that restores upgrading in place.

## Considered Options

- Keep the Docker image beside the flake: rejected, two distributions to keep working for one NixOS host.
- Keep Postgres and RustFS in containers on the host: rejected, the Operator wants no Docker; nixpkgs has a module for each.
- Keep testcontainers for the end-to-end tests: rejected, devenv already runs the same services, and each test isolates itself in its own database and bucket.

## Consequences

- `flake.lock` and `devenv.lock` both pin `nixos-unstable`. They are updated together, so the tests and the package build against the same nixpkgs.
- RustFS is nixpkgs' version, not a pinned image.

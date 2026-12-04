# Images in S3-compatible storage, metadata in Postgres, RustFS for local runs

firstVIEW alone holds about 8 million photographs: about 2 TB of full images, about 2.5 TB once our thumbnails are included. So image bytes live in S3-compatible object storage and Postgres holds only metadata (object key, sha256, byte size, width, height). Objects are keyed by the sha256 of their bytes, so identical bytes are stored once. The code speaks only the S3 API, so production can use any S3 provider; RustFS (Apache-2.0) runs for development and tests. Amended by [ADR 0012](0012-nix-flake-and-devenv-no-docker.md): devenv runs nixpkgs' RustFS for them, in place of the pinned `rustfs/rustfs` image docker-compose ran.

## Considered Options

- Postgres `bytea`: rejected; terabytes of blobs bloat the database, its backups and its replication.
- A local filesystem volume: rejected; it ties the catalogue to one host.
- MinIO: rejected; its community edition was archived and stopped publishing Docker images in October 2025.
- SeaweedFS and Garage: workable; the Operator chose RustFS.

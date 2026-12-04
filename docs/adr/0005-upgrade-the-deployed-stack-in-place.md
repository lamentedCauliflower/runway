---
status: superseded by ADR-0012
---

# Every change upgrades the deployed stack in place

The Worker, its Postgres and its S3 bucket are deployed and hold the live catalogue (Operator, 2026-11-29), so no change may break them.

- Migrations are additive and safe to run on the live, populated database. Never edit an applied migration, and never drop or rename what the deployed code reads. Add columns as nullable, or in new tables. Backfill a large table (`image` holds millions of rows) in batches, and build its indexes concurrently, never with one statement that rewrites or locks the table.
- Every binary that applies the migrations ignores applied migrations newer than itself (sqlx's `ignore_missing`). The previous release then keeps running and restarting on the new schema, so the Worker and the API can be upgraded in either order. The Worker deployed on 2026-11-29 predates this: it refuses to start on a database holding a migration it does not know. So the first release that adds a migration must upgrade the Worker together with everything else.
- Environment variables keep their names, meanings and defaults, and the README's production compose override keeps working.
- Once a Client depends on the Catalogue API, `/v1` changes only by addition. A breaking change becomes `/v2`, served beside it.

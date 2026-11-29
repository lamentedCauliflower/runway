# Research: a Catalogue API for any UI, and an admin interface

Gathered on 2026-11-29 for the API and admin PRD. Sources are linked inline; crate and package versions are the latest stable on crates.io and npm that day.

## What exists today (this repository)

- The catalogue is in Postgres (migrations 0001–0007), the Rendition bytes in S3 under `objects/<first 2 hex>/<sha256>` (README, ADR 0001). Nothing serves either over HTTP yet.
- `stored_object` holds `width`, `height`, `byte_size` and `content_type` of every Rendition, so an API can give a masonry layout each tile's aspect ratio without opening the image.
- The Worker reports its state only in its JSON log lines (`step: "progress"`). Its queues (`listing_page_work`, `image_collection_fetch_work`, `image_download_work`) and listing walks are rows in Postgres, so queued, running and failed work, with `last_error`, can be read from the database. Its current concurrency, whether it is paused at the Storage Budget, and whether it is alive at all are in its memory only.
- The Worker reads every setting once, at startup (README, Configuration). Changing the Storage Budget means a restart.
- Merge is in the schema (`merged_into_id` on `designer` and `collection`, cycle trigger) and Discovery already follows Merge pointers (`upsert_designer`, `upsert_collection` in `storage/src/lib.rs`), but no command performs a Merge (ADR 0002).
- Discovery finds a Designer by the normalised form of `designer.name` (`upsert_designer`). Renaming a Designer would therefore make the next crawl create a new one unless matching moves to the Source Link's name.
- Scale (docs/research/firstview.md): about 8.7 thousand Designers, about 50 thousand Image Collections in the Women's listing alone, and more than 8 million photographs.

## What a Pinterest-like UI needs from an API

From Pinterest's own REST API, OpenAPI description v5.32.0 (https://github.com/pinterest/api-description, `v5/openapi.json`):

- Lists are paginated by an opaque cursor, `bookmark`, with `page_size` from 1 to 250, default 25 (`Pinterest.Lib.BookmarkParams`). Each response returns `items` and the next `bookmark`.
- A Pin's image comes in several fixed sizes, each with its URL, width and height (`ImageSize`: `150x150`, `400x300`, `600x`, `1200x`; `ImageDetails`: `url`, `width`, `height`).
- Boards, saves and follows belong to the user's account (`boards/{board_id}/pins`), so they live with the app's users, not with the images. For runway that is the main frontend's own user database: it only needs stable Image ids it can store, and a way to fetch many Images by id at once to draw a board.

## API style: REST with OpenAPI, or GraphQL

- GraphQL lets each client choose its fields, which suits "any shape of UI". Its own best-practice pages list what that costs the server: there is no URL per object, so HTTP caching does not apply and clients cache by a global id instead (https://graphql.org/learn/caching/); a public GraphQL API needs paginated list fields, depth limits, breadth and alias limits, batch limits and query complexity analysis to resist denial of service, because the server cannot know a request's cost in advance (https://graphql.org/learn/security/).
- REST keeps a URL per resource, so standard HTTP caching (`Cache-Control`, `ETag`) works, and an OpenAPI 3.1 description lets any client generate a typed client in its own language.
- Rust: `axum` 0.8.9; `utoipa` 6.0.0 generates OpenAPI 3.1 from the handlers' types and has axum bindings (https://github.com/juhaku/utoipa, README: "OpenAPI 3.1", `utoipa-axum` 0.3.0); `utoipa-scalar` 0.4.0 serves browsable docs; `aide` 0.15.1 is an alternative. GraphQL: `async-graphql` 7.2.1 with `async-graphql-axum` 7.2.1.
- TypeScript clients from OpenAPI: `@hey-api/openapi-ts` 0.99.0, `openapi-typescript`.

## Serving the images

- **Presigned S3 URLs** (https://docs.aws.amazon.com/AmazonS3/latest/userguide/using-presigned-url.html): valid at most 7 days with SigV4, less with temporary credentials; they are bearer tokens; each signing gives a different URL, so a browser or CDN cache keyed on the URL misses whenever the URL is re-signed.
- **The API serves the bytes** at a URL derived from the object's sha256. The bytes behind a sha256 never change, so the response can be `Cache-Control: max-age=31536000, immutable`, which tells clients and proxies never to revalidate it during that time (RFC 8246, https://www.rfc-editor.org/rfc/rfc8246). A CDN or caching proxy in front then serves almost every request, and the bucket stays private.
- **A public bucket**: no code, but it exposes the whole bucket and ties every client to the S3 layout and host.

## The admin interface

- The Ferro's Agents (config `AGENTS.md`) include backend (ferris, juno) and data (orion, jory) planners and implementers, and no frontend one.
- **Server-rendered HTML from the Rust API**: `askama` 0.16.1 templates checked at compile time, and `htmx` 2.0.11 (one script, no build step) for partial page updates. It stays in ferris's and juno's domain and needs no Node toolchain.
- **A single-page app on the admin API**: `react-admin` 5.15.7 or `@refinedev/core` 5.0.12. Richer widgets, but it needs a Node build and a frontend Agent the Ferro does not have.
- **A generic database tool** (pgAdmin, Adminer): edits rows, not domain actions. It cannot perform a Merge with its cascade, or see the Worker.

## Authentication

- Admin sign-in: `argon2` 0.6.0 for password hashes, `tower-sessions` 0.15.0 with `tower-sessions-sqlx-store` 0.16.0 for server-side sessions in Postgres, `axum-login` 0.19.0 tying them together. `openidconnect` 4.1.0 if sign-in should go through an external identity provider instead.
- Applications calling the Catalogue API: a bearer API key per application, stored as a hash, is the usual server-to-server scheme.

## Merge candidates and search

- Postgres's `pg_trgm` (https://www.postgresql.org/docs/18/pgtrgm.html) is a trusted extension: a non-superuser with CREATE on the database can install it, so a migration can. `similarity(a, b)` and the `%` operator (default threshold 0.3; `word_similarity` 0.6, `strict_word_similarity` 0.5) find near-identical names, and GIN or GiST trigram indexes serve both those operators and `ILIKE` searches. One index on Designer names serves Merge candidates ("Yves Saint Laurent" / "Saint Laurent") and the API's Designer search.

## Worker status

- **A heartbeat row in Postgres**, written by each Worker every progress interval: the API reads it like any other table; a Worker whose row is older than a few intervals is down. Postgres is already the Worker's only shared state.
- **An HTTP status endpoint on the Worker**: the API would have to know every Worker's address.
- **Prometheus metrics**: suits dashboards and alerting, and does not show failed work or let an admin act on it.

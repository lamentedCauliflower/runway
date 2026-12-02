# runway

Runway photography catalogue for fashion designers: the Workers that fill it from Sources such as firstVIEW, and `runway-api`, which serves it to Clients and to Admins. See [GLOSSARY.md](GLOSSARY.md) for the terms.

Contents: [what the Worker does](#what-the-worker-does), [what `runway-api` is](#what-runway-api-is), [configuration](#configuration) and [`runway-api`'s settings](#runway-api-settings), [getting started with docker-compose](#running-with-docker-compose), [production settings](#production-settings) and [for `runway-api`](#production-runway-api), [the upgrade](#upgrading-the-deployed-stack), [developing and testing](#developing-and-testing), [the schema](#schema) and its [test harness](#testing-the-schema).

## What the Worker does

The Worker (`runway-worker`) is the long-running process that crawls a Source, today firstVIEW, and fills the catalogue. Its terms are in [GLOSSARY.md](GLOSSARY.md), the decisions behind it are in `docs/adr/`, and what is known of firstVIEW's pages is in [docs/research/firstview.md](docs/research/firstview.md).

At startup it connects to Postgres and S3 (waiting for them if they do not answer yet), applies the migrations, creates the bucket and registers the Source. Then it loops: Discovery, then Fetch and Renditions together until the next Refresh is due.

- **Discovery** walks firstVIEW's two listings, Women and Men, page by page. It stores the Designers, Collections and Image Collections it finds, and enqueues a Fetch for each new Image Collection.
- **Fetch** starts once every listing has a completed walk. It reads each Image Collection's page, stores its Images at their positions in firstVIEW's order, and queues each Image's download. It runs beside the Renditions, so downloads start while Fetch is still reading pages.
- **Renditions:** each queued Image is downloaded in full, and the Worker makes its own thumbnail: a JPEG of at most 512 px on its longest side, aspect kept, never upscaled. Each Rendition is stored in S3 as `objects/<first 2 hex>/<sha256>`, so the same bytes are stored once, however many Renditions share them.
- **Refresh:** when Discovery has finished a walk, the Worker sets one deadline, `RUNWAY_REFRESH_INTERVAL` from then. Fetch and the Image downloads run together until both queues are empty or the deadline arrives, whichever is first. At the deadline they claim no more units, a unit in flight finishes, and the Worker walks a listing again if its last completed walk is older than the interval. So a Refresh is on schedule even while a Fetch or download backlog is still draining. The backlog stays queued in Postgres, and Fetch and the downloads carry on where they stopped once the walk is done. If both queues empty before the deadline, the Worker waits until the deadline, not for a fresh interval. The age of a walk is read from Postgres, so a restart does not reset the schedule. At the start of each round of Fetch and downloads, which is each Refresh, the Worker also enqueues every Fetch and Image download that ended failed, for another round of attempts, even when other downloads are still queued.
- **Recheck:** part of Fetch. At the start of each round of Fetch, which is each Refresh, every Image Collection last read more than `RUNWAY_RECHECK_AGE` ago is enqueued to be read again, even when downloads are still queued. A Recheck is queued with the Fetches, in Crawl Order, so it is read when the Fetch pool reaches it. If the image count is unchanged, only the time of the check is updated. If it changed, new Images are added and their downloads queued, and Images that vanished are kept, marked unlisted, with their last position and their Renditions.
- **Retries:** a failed unit goes back to its queue after a random wait of up to `min(RUNWAY_BACKOFF_CAP, RUNWAY_BACKOFF_BASE × 2^attempts)`. After `RUNWAY_MAX_ATTEMPTS` tries it is marked failed with its last error, and the crawl carries on.

**Crawl Order.** Fetch, and the Image downloads that follow it, run in the order of a key set when the work is enqueued. `oldest` takes the oldest Season first. `random` is a fixed order that `RUNWAY_CRAWL_SEED` determines: the same seed gives the same order on every run.

**Storage Budget.** `RUNWAY_STORAGE_BUDGET` caps the bytes of Renditions, full and thumbnail alike. The Worker reads the stored total at startup and adds each new object to it. Before it claims an Image download it compares the total with the budget. At the budget it claims no more downloads and logs one warning with `stored_bytes` and `budget`. Downloads already in flight finish, so the total can pass the budget by those. Discovery, Fetch and the Refresh schedule go on, and the downloads stay queued.

An Admin-set Storage Budget overrides `RUNWAY_STORAGE_BUDGET` ([ADR 0009](docs/adr/0009-worker-control-in-postgres.md)). It is a row in Postgres (`storage_budget_override`) that the Worker reads with each Heartbeat, so a change applies within `RUNWAY_HEARTBEAT_INTERVAL` (5 seconds by default), with no restart: raise it and the downloads resume, lower it and they stop. The override wins over the environment until it is cleared, and then `RUNWAY_STORAGE_BUDGET` applies again; to change the environment's value you still restart the Worker. The Heartbeat and the Console's Workers table show the budget in force. The Console shows the override but has no control to set or clear it yet.

**Pause.** A Source's pause is a row in Postgres (`source_pause`) that the Worker reads in the same way. A paused Source starts no walk and claims no new listing page, Fetch or download; units in flight finish, and the Worker's state reads `paused`. The pause survives a restart, and deleting the row resumes the crawl within `RUNWAY_HEARTBEAT_INTERVAL`. The Console shows it on its Workers page but has no control for it yet.

**Politeness** ([ADR 0004](docs/adr/0004-crawling-firstview.md)). The Operator has firstVIEW's permission to crawl it, so the Worker does not obey firstVIEW's `robots.txt`; do not "fix" this. It has no fixed rate. One limit, at most `RUNWAY_CONCURRENCY` requests in flight, covers every request to the Source: listing pages, Image Collection pages and images. When the Source pushes back, with a 429, a 5xx, a timeout or a listing page with no count, the Worker halves the limit (down to 1) and pauses every request. The pause is random and grows exponentially from `RUNWAY_BACKOFF_BASE` up to `RUNWAY_BACKOFF_CAP`, and is never shorter than the response's `Retry-After`. After 20 successful requests in a row the limit grows by one, up to `RUNWAY_CONCURRENCY`. Requests send a common browser's User-Agent, not one that names the project.

**Resume after a crash.** The work queues, the listing walks and the checks live in Postgres, so a restart repeats nothing that finished and resumes a listing walk that was pending. Work the dead process left running is claimed again once its lease, `RUNWAY_LEASE_DURATION`, expires, so after a crash the Worker may wait up to that long before it carries on.

**Clean stop.** On SIGTERM or SIGINT the Worker claims no new work and gives each unit in flight 3 seconds to finish. A unit that does not is released back to its queue with the attempt given back, never counted as a failure. The Worker logs a last progress line and exits 0, inside Docker's 10 second grace.

**Logs** are one JSON line per event on stdout, each with its fields, including a `step`, under `fields` (`connect`, `migrate`, `discovery`, `progress`, `stop`, ...). Every `RUNWAY_PROGRESS_INTERVAL` a `step: "progress"` line carries the counts: Image Collections discovered and fetched, Images and bytes stored, the budget when one is set, the Source's current concurrency, and the queued and failed units of each queue.

**Heartbeat.** Each start makes an instance id and writes one `worker_heartbeat` row, which it refreshes every `RUNWAY_HEARTBEAT_INTERVAL` with the state it is in (`starting`, `discovering`, `fetching`, `waiting_for_refresh`, `paused` or `at_storage_budget`), the current concurrency and the figures of its progress line. It counts no large table for it: the running figures are in memory, and the counts of the small tables are those of the last progress line. A clean stop writes a final `stopping` row. Each write also reads the pause and the Storage Budget override, which is why they apply within one interval. The Storage Budget the Worker applies is in `worker_heartbeat_budget`, and no row means no budget. A failed write is logged and does not stop the crawl. The Admin Console reads these rows ([ADR 0009](docs/adr/0009-worker-control-in-postgres.md)).

**Migrations on a newer database.** The Worker, like `runway-api`, ignores applied migrations that are newer than itself, so it starts on a database that a later release has migrated. That holds from this release on; the Worker deployed before it refuses such a database ([the upgrade](#upgrading-the-deployed-stack)).

A setting the Worker cannot parse makes it exit non-zero, naming the setting. A wrong `DATABASE_URL` or S3 setting does not: the Worker retries every second and logs `step: "storage"` with the error until the services answer.

## What `runway-api` is

`runway-api` is one process that serves two things, each on its own port:

- **The Catalogue API** on `RUNWAY_API_LISTEN` (`0.0.0.0:8080`): the HTTP API under `/v1` that Clients call to list Designers, Collections and Images ([ADR 0006](docs/adr/0006-catalogue-api-is-rest-with-openapi.md)). Every `/v1` endpoint takes an API key, `Authorization: Bearer <key>`, except three: `/v1/renditions/<sha256>`, which serves Rendition bytes so a plain `<img>` tag works ([ADR 0007](docs/adr/0007-renditions-served-at-sha256-urls.md)), the OpenAPI document at `/v1/openapi.json` and its docs page at `/v1/docs`. The docs page loads its viewer from jsDelivr, so the browser needs internet access to it.
- **The Admin Console** on `RUNWAY_ADMIN_LISTEN` (`127.0.0.1:8081`): the server-rendered pages where an Admin signs in ([ADR 0008](docs/adr/0008-admin-console-is-server-rendered.md)), watches the Workers, browses the catalogue, registers Clients, issues and revokes API keys, creates and disables Admins and reads the audit log. It also answers the same actions as JSON under `/api`, documented at `/api/openapi.json` on the Console's port.

It connects to Postgres and S3 as the Worker does, waiting for them if they do not answer yet, applies the migrations and creates the bucket, then serves until SIGTERM or SIGINT, when it stops cleanly and exits 0. Logs are one JSON line per event on stdout, with a `step` (`connect`, `migrate`, `bucket`, `ready`, `stop`, ...). `runway-api create-admin <login>` creates an Admin from the command line ([getting started](#running-with-docker-compose)). It is in the same image as the Worker, at `/usr/local/bin/runway-api`.

## Configuration

These are all the environment variables the Worker reads. A duration is [humantime](https://docs.rs/humantime) syntax, such as `500ms`, `30s`, `5m`, `6h`, `7d` or `1h 30m`, and must be longer than zero.

| Variable | Default | Meaning |
| --- | --- | --- |
| `DATABASE_URL` | required | Postgres connection URL. |
| `RUNWAY_S3_ENDPOINT` | required | URL of the S3 service, such as `http://rustfs:9000`. |
| `RUNWAY_S3_ACCESS_KEY_ID` | required | S3 access key. |
| `RUNWAY_S3_SECRET_ACCESS_KEY` | required | S3 secret key. |
| `RUNWAY_S3_REGION` | `us-east-1` | S3 region. |
| `RUNWAY_S3_BUCKET` | `runway` | Bucket for the Renditions; the Worker creates it when it is missing. |
| `RUNWAY_STORAGE_BUDGET` | unset: no limit | The Storage Budget: a whole number of bytes, or a whole number with a suffix. `KB`, `MB`, `GB` and `TB` are powers of 1000; `KiB`, `MiB`, `GiB` and `TiB` are powers of 1024. Suffixes are case-sensitive and there are no fractions: `10GB` and `500GiB` are valid, `1.5TB` and `10gb` are not. |
| `RUNWAY_CRAWL_ORDER` | `oldest` | The Crawl Order: `oldest` (oldest Season first) or `random`. |
| `RUNWAY_CRAWL_SEED` | `0` | The seed of `random`: a whole number from 0 to 2^64 − 1. `oldest` ignores it. |
| `RUNWAY_CONCURRENCY` | `8` | Most requests in flight to the Source, and the tasks each of the Fetch and download pools runs. The two pools together never exceed it in requests. At least 1. |
| `RUNWAY_REQUEST_TIMEOUT` | `30s` | How long one request to the Source may take. A timeout counts as push-back. |
| `RUNWAY_USER_AGENT` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36` | The User-Agent of every request to the Source. |
| `RUNWAY_FIRSTVIEW_BASE_URL` | `https://www.firstview.com` | firstVIEW's address. The tests point it at the fake firstVIEW. |
| `RUNWAY_MAX_ATTEMPTS` | `5` | Tries of one unit before it is marked failed. At least 1. |
| `RUNWAY_BACKOFF_BASE` | `1s` | Base of the retry backoff and of the pause after push-back. |
| `RUNWAY_BACKOFF_CAP` | `5m` | The most the retry backoff or the pause after push-back may grow to. |
| `RUNWAY_LEASE_DURATION` | `5m` | How long a claimed unit stays leased before another claim may take it; this is how work left by a crash resumes. Keep it longer than a unit takes. |
| `RUNWAY_REFRESH_INTERVAL` | `6h` | How long Fetch and the Image downloads run before the next Refresh, and how old a listing's last completed walk must be for that Refresh to walk it again. A backlog does not delay it. |
| `RUNWAY_RECHECK_AGE` | `7d` | How old an Image Collection's last check must be for a Refresh to enqueue a Recheck of it. |
| `RUNWAY_PROGRESS_INTERVAL` | `60s` | How often the Worker logs a progress line. |
| `RUNWAY_HEARTBEAT_INTERVAL` | `5s` | How often the Worker writes its Heartbeat to Postgres. |
| `RUST_LOG` | `info` | The log filter, in [`EnvFilter` syntax](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html), such as `warn` or `runway_worker=debug`. |

Changing `RUNWAY_CRAWL_ORDER` or `RUNWAY_CRAWL_SEED` applies only to work enqueued afterwards. Work already queued keeps the key it was given, so a running crawl does not re-order what it has already discovered, fetched or queued to download.

The Worker reads every setting once, at startup: restart it to change one. The exceptions are the pause and the Admin-set Storage Budget, which live in Postgres and apply within `RUNWAY_HEARTBEAT_INTERVAL`, with no restart (see Storage Budget and Pause above).

### `runway-api` settings

These are all the environment variables `runway-api` reads. The first six are the Worker's, with the same meaning and defaults. Durations are as above. A setting it cannot parse makes `runway-api` exit non-zero and name the setting, and so does an address that is already in use. A wrong `DATABASE_URL` or S3 setting does not: it retries every second and logs `step: "storage"` with the error.

| Variable | Default | Meaning |
| --- | --- | --- |
| `DATABASE_URL` | required | Postgres connection URL. |
| `RUNWAY_S3_ENDPOINT` | required | URL of the S3 service. |
| `RUNWAY_S3_ACCESS_KEY_ID` | required | S3 access key. |
| `RUNWAY_S3_SECRET_ACCESS_KEY` | required | S3 secret key. |
| `RUNWAY_S3_REGION` | `us-east-1` | S3 region. |
| `RUNWAY_S3_BUCKET` | `runway` | The bucket the Rendition bytes are read from; `runway-api` creates it when it is missing. |
| `RUNWAY_API_LISTEN` | `0.0.0.0:8080` | `host:port` the Catalogue API listens on. |
| `RUNWAY_API_PUBLIC_URL` | `http://127.0.0.1:8080` | The absolute URL Clients reach the Catalogue API at. The `url` of every Rendition in a response is this, without a trailing slash, followed by `/v1/renditions/<sha256>`. The default works only on the machine that runs it: set it in production. |
| `RUNWAY_API_CORS_ORIGINS` | empty: no CORS | Comma-separated `http` or `https` origins, such as `https://app.example.com,https://admin.example.com`, that a browser may call the Catalogue API from. The API answers them with CORS headers for `GET` and the `Authorization` header, with no credentials. |
| `RUNWAY_ADMIN_LISTEN` | `127.0.0.1:8081` | `host:port` the Admin Console listens on. The default is loopback only; in a container set `0.0.0.0:8081` so that a published port reaches it, as `docker-compose.yml` does. |
| `RUNWAY_ADMIN_SESSION_LIFETIME` | `12h` | How long an Admin's session stays live after sign-in. |
| `RUNWAY_WORKER_DOWN_AFTER` | `30s` | How old a Worker's last Heartbeat may be before the Console marks it down. Keep it longer than `RUNWAY_HEARTBEAT_INTERVAL`. |
| `RUST_LOG` | `info` | The log filter, as for the Worker. |

## Running with docker-compose

```sh
docker compose up
```

This builds the image from the `Dockerfile` (the first build compiles the Rust workspace and takes a few minutes) and starts Postgres 18, RustFS 1.0.7, the Worker and `runway-api` (the `api` service, which runs `/usr/local/bin/runway-api` from the same image). There is no manual step: the Worker and `runway-api` wait for Postgres and RustFS, apply the migrations and create the bucket, and the Worker starts walking firstVIEW. Add `-d` to run in the background, and follow either with `docker compose logs -f worker` or `docker compose logs -f api`.

`docker-compose.yml` gives the Worker its **test defaults**, which are not the Worker's own: a 10 GB Storage Budget (`RUNWAY_STORAGE_BUDGET=10GB`) and a random Crawl Order from a fixed seed (`RUNWAY_CRAWL_ORDER=random`, `RUNWAY_CRAWL_SEED=2026`), so a test crawl is bounded and repeatable. Each value is `${NAME:-default}`, so an environment variable of that name overrides it, for example `RUNWAY_STORAGE_BUDGET=50GB docker compose up`. Compose, not the Worker, reads `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DB`, `RUSTFS_ACCESS_KEY` and `RUSTFS_SECRET_KEY`, which default to `runway`, `runway`, `runway`, `runway` and `runway-secret`.

Compose publishes two ports, both on loopback only: **`127.0.0.1:8080`** is the Catalogue API and **`127.0.0.1:8081`** is the Admin Console. Postgres and RustFS publish none: the services reach each other on the compose network. The `api` service listens on `0.0.0.0` inside its container so that the published ports reach it, and sets `RUNWAY_API_PUBLIC_URL=http://127.0.0.1:8080`. It sets no `RUNWAY_API_CORS_ORIGINS`, so a browser on another origin cannot call it.

### First Admin, first Client key

With the stack up on a fresh checkout:

1. **Create the first Admin.** The password is read from stdin, not from an argument, and stored as an argon2id hash. A login is a lower-case ASCII letter, then up to 62 lower-case letters, digits, `.`, `_` or `-`.

   ```sh
   printf '%s' 'a-long-password' | docker compose run --rm -T api create-admin alice
   ```

   It prints `created Admin alice (id 1)`, and exits non-zero with the reason when the login is taken or invalid or the password is empty. Once one Admin exists, create more in the Console.
2. **Sign in.** Open <http://127.0.0.1:8081/sign-in> and sign in as `alice`. The home page shows the Workers table.
3. **Register a Client and issue its key.** Open **Clients**, register a Client (a lower-case ASCII letter, then up to 62 lower-case letters, digits, `_` or `-`), then issue it a key. **The full key is shown once**, in the response that issues it; afterwards only its first 8 characters, the prefix, are listed. A lost key cannot be recovered: revoke it and issue another. Revoking a key stops it at once.
4. **Call the API** with the key:

   ```sh
   curl -H "Authorization: Bearer $KEY" http://127.0.0.1:8080/v1/designers
   ```

   A missing, unknown or revoked key answers 401. The endpoints, their parameters and responses are in the OpenAPI document, <http://127.0.0.1:8080/v1/openapi.json>, and its docs page, <http://127.0.0.1:8080/v1/docs>. The list is empty until the Worker has discovered Designers.

Data lives in two named volumes: `runway_postgres-data` (the catalogue, the Admins, the Clients and their keys) and `runway_rustfs-data` (the Renditions). They survive `docker compose down`, and the next `docker compose up` resumes the crawl.

**To stop cleanly,** run `docker compose stop` or `docker compose down`. Compose sends SIGTERM, the Worker stops as described above, `runway-api` stops serving, and each exits 0. `docker compose down --volumes` also deletes the data, for a fresh start.

`depends_on` only waits for Postgres and RustFS to start, not to be healthy, because a container engine without systemd never runs health checks. The Worker and `runway-api` wait for both themselves.

## Production settings

Production is the same image with the Worker's own crawl defaults: **no Storage Budget** and the **oldest Season first**. Set the order explicitly, and leave the budget unset. With `docker run` or any other runner, the environment is:

```sh
DATABASE_URL=postgres://runway:<password>@<postgres-host>:5432/runway
RUNWAY_S3_ENDPOINT=https://<s3-host>
RUNWAY_S3_ACCESS_KEY_ID=<access key>
RUNWAY_S3_SECRET_ACCESS_KEY=<secret key>
RUNWAY_CRAWL_ORDER=oldest
# RUNWAY_STORAGE_BUDGET is not set: no limit.
```

With `docker-compose.yml`, an override file removes the test defaults. Compose's `${NAME:-default}` also falls back to its default for an empty value, so `RUNWAY_STORAGE_BUDGET=` would still give 10 GB; the override unsets the variable instead (`!reset` needs Docker Compose 2.24.4 or later). Save it as `docker-compose.production.yml`:

```yaml
services:
  worker:
    environment:
      RUNWAY_STORAGE_BUDGET: !reset null
      RUNWAY_CRAWL_ORDER: oldest
```

```sh
docker compose -f docker-compose.yml -f docker-compose.production.yml up -d
```

Set `POSTGRES_PASSWORD`, `RUSTFS_ACCESS_KEY` and `RUSTFS_SECRET_KEY` to real secrets before the first start: Postgres and RustFS keep the credentials they first started with in their volumes.

### Production: `runway-api`

`runway-api` is the same image with another entrypoint (`/usr/local/bin/runway-api`), and it needs the Worker's `DATABASE_URL` and S3 settings. In production:

- **Put a reverse proxy with TLS in front of both ports.** The Catalogue API carries API keys and the Console carries sessions, and neither speaks TLS itself. The proxy must set `X-Forwarded-Proto: https`: the Console then marks its session cookie `Secure` (it is always `HttpOnly` and `SameSite=Strict`), and without the header the cookie is not `Secure`. Pass the `Sec-Fetch-Site` request header through unchanged: the Console uses it to refuse a sign-in from another site.
- **Keep the Console's port on a private network.** Only Admins need it, and it is not behind the proxy's public name. Do not publish it to the internet: bind it to a loopback or private address, or reach it over a VPN or SSH tunnel. Anyone who reaches the port can try to sign in.
- **Set `RUNWAY_API_PUBLIC_URL`** to the public `https://` URL of the Catalogue API, because Clients load Renditions from the `url` it builds. **Set `RUNWAY_API_CORS_ORIGINS`** to the origins of the browser apps that call the API; leave it empty when only servers call it.
- **Optionally put a CDN in front of `/v1/renditions/`.** A Rendition's URL holds its sha256, so its bytes never change: the API answers with `Cache-Control: public, max-age=31536000, immutable` and a strong `ETag`, and the URL needs no key. Everything else under `/v1` needs a key and must not be cached for other Clients, so route only `/v1/renditions/` through the CDN, on the host `RUNWAY_API_PUBLIC_URL` names. **A Hidden Rendition stays in the CDN until you purge it** ([ADR 0007](docs/adr/0007-renditions-served-at-sha256-urls.md)): the API refuses it at once, with a 404 that is `no-store`, but copies in a CDN or a browser outlive that until they expire. Purge its `/v1/renditions/<sha256>` URL by hand.

With `docker-compose.yml`, an override file sets them and replaces the published ports (`!override` needs Docker Compose 2.24.4 or later, like `!reset`). Add it to `docker-compose.production.yml` beside the Worker's entry:

```yaml
services:
  api:
    ports: !override
      - "127.0.0.1:8080:8080"          # the proxy's upstream
      - "<private-address>:8081:8081"  # the Console, on a private network only
    environment:
      RUNWAY_API_PUBLIC_URL: https://api.example.com
      RUNWAY_API_CORS_ORIGINS: https://app.example.com
```

## Upgrading the deployed stack

The Worker, Postgres and the bucket are deployed and hold the live catalogue, so a release upgrades them in place ([ADR 0005](docs/adr/0005-upgrade-the-deployed-stack-in-place.md)). Setting names, meanings and defaults do not change, so the production override above keeps working.

- **The first deploy of this release must upgrade the Worker together with adding `runway-api`.** This release adds migrations, and the Worker deployed before it refuses to start on a database that holds a migration it does not know. If `runway-api` migrated the database first, that Worker would run on until its next restart, which, on a crash, a stop or a host reboot, would not come back. So build the new image and replace the Worker in the same step that starts `runway-api`: `docker compose -f docker-compose.yml -f docker-compose.production.yml up -d --build` stops the old Worker with a clean stop, starts the new one and adds `api`. Do not start `runway-api` alone.
- **From this release on, the Worker and `runway-api` upgrade in either order.** Each ignores applied migrations that are newer than itself, so the one still on the previous release keeps running, and restarting, on the new schema; migrations only add to it and never change what the previous release reads. A release that adds a migration needs no other order.
- **The migrations build their large indexes concurrently** (`CREATE INDEX CONCURRENTLY`), so they do not block the Worker's writes while it runs; on the live `image` table, with millions of rows, this takes a while. The first process to start applies them under a Postgres advisory lock and logs `step: "migrate"`; the other waits for the lock, so the two never migrate at once. If a build is interrupted, the next start drops the invalid index it left and builds it again. The upgrade test, `nix run .`, [runs the migrations over a copy of the deployed schema](#testing-the-schema).

## Schema

The catalogue's Postgres schema is the migrations in `migrations/`, in sqlx's simple format: `migrations/<NNNN>_<name>.sql`, a 4-digit version from `0001`, applied in that order, not reversible. The Worker embeds them with `sqlx::migrate!` and applies them at startup.

sqlx records a checksum of each file in `_sqlx_migrations`, so an applied migration is never edited: add a new one. `.gitattributes` forces LF line endings on `*.sql`, because a CRLF file would change the checksum.

Every migration opens with a comment stating, for each table it creates, the candidate keys, the domain of every column, and the join dependencies checked. The schema is the backend's contract, so those comments are part of it.

## Developing and testing

`nix develop` gives the dev shell: Rust 1.99 with clippy and rustfmt, and sqlx-cli 0.9. The workspace is at the repository root: `storage/` is the only crate that talks to Postgres or S3, `worker/` builds the `runway-worker` binary, and `api/` builds the `runway-api` binary.

```sh
nix develop --command cargo test
```

`cargo test` runs the unit tests, the Worker's end-to-end tests in `worker/tests/worker.rs` and `runway-api`'s in `api/tests/*.rs`, one file per feature. The end-to-end tests start `postgres:18` and `rustfs/rustfs:1.0.7` in containers, so they need Docker (or Podman behind a Docker socket) and nothing else running. Each test runs the real `runway-worker` or `runway-api` binary with its settings in the environment. A Worker test asserts through the storage crate and S3. An API test, with the shared harness in `api/tests/harness/mod.rs`, seeds the catalogue through SQL and asserts only through HTTP on the two ports. `cargo test --bins` runs only the unit tests, which need no Docker.

**The fake firstVIEW.** The end-to-end tests crawl a fake firstVIEW: a small HTTP server in `worker/tests/worker.rs` on a loopback port, serving the trimmed, saved pages in `worker/tests/fixtures/firstview/` and JPEGs it generates. The tests point the Worker at it with `RUNWAY_FIRSTVIEW_BASE_URL`. It can answer slowly, answer 429 or 500, or serve a changed page, and it records every request. **Tests never contact the real firstVIEW.** A test that needs another page or behaviour adds it to the fake.

`.sqlx/` holds the offline query data, so the workspace builds with no database (`SQLX_OFFLINE=true cargo build --workspace`), as the `Dockerfile` does. After adding or changing a `query!`, apply the migrations to a dev Postgres and regenerate it, then commit the changed files in `.sqlx/` with the query:

```sh
DATABASE_URL=$(./scripts/dev-postgres.sh) cargo sqlx prepare --workspace
cargo sqlx prepare --workspace --check   # what CI and reviewers run
```

The dev Postgres is a container named `runway-dev-postgres`; remove it to start over. `scripts/dev-postgres.sh` prints its `DATABASE_URL`.

Before a pull request, also run `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`.

The schema has its own harness, `nix run .`, below.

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
6. runs the upgrade run, below, in a second database of the same container;
7. exits non-zero on the first failure, and removes the container in every case.

**The upgrade run** proves that the migrations upgrade the database that is deployed in place (ADR 0005). In a second database, `runway_upgrade`, it applies migrations up to and including the deployed 0007 (`sqlx migrate run --target-version 7`), loads the catalogue fixture `tests/upgrade/fixture.sql`: two Sources, Designers and Collections with Source Links, refs and URLs, a merged Designer and a merged Collection, Cities, Image Collections with and without checks, listed and unlisted Images, stored objects with full and thumbnail Renditions that two Images share, queued, running, done and failed units in all three queues, and listing walks. It then fingerprints every table, applies the remaining migrations, and fails if a fingerprint changed, so no row the deployed Worker wrote may change or disappear. It runs the deployed Worker's own writes from `scripts/upgrade/worker-writes.sql` against the upgraded schema: the Image upsert under the deferred position constraint, the claim and completion of an Image download, and the enqueue that stops at `ON CONFLICT … DO NOTHING`. Finally it runs every `tests/upgrade/*.sql` file except the fixture, in name order, where later migrations show their new tables work on this catalogue.

Both databases fail the harness if a migration left an index with `pg_index.indisvalid = false`, which an interrupted `CREATE INDEX CONCURRENTLY` does (research in issue #55). The upgrade fixture is loaded once and its keys are fixed: a change to it changes the `tests/upgrade/*.sql` files that read it.

It needs `nix` with flakes, and rootless Docker (or Podman behind a `docker` shim). The first run pulls the image. `POSTGRES_IMAGE` overrides the image, `RUNWAY_MIGRATIONS` the migration directory, `RUNWAY_TESTS` the test directory (so `tests/upgrade/fixture.sql` and the `tests/upgrade/*.sql` files follow it), `RUNWAY_UPGRADE` the upgrade helper SQL in `scripts/upgrade` (`table-fingerprint.sql` and `worker-writes.sql`), and `RUNWAY_DEPLOYED_VERSION` the version the upgrade run starts from (0007).

`nix run .` tests the tree that git tracks, so `git add` a new file before running it. To run it without nix, put `sqlx` 0.9.x on `PATH` and run `./scripts/schema-test.sh`, which reads the working tree.

## Adding a test

Each migration `<NNNN>_<name>.sql` gets its own `tests/<NNNN>_<name>.sql`; the harness runs every `tests/*.sql` in name order, in one `psql` session each. A test file runs in a transaction that it rolls back, so files do not see each other's rows.

A migration that changes the schema the deployed Worker runs against also gets a `tests/upgrade/<NNNN>_<name>.sql`, which the upgrade run executes against the upgraded fixture, so it shows the new tables work on the catalogue that is already there. `tests/upgrade/fixture.sql` is the fixture itself, not a test, and the `tests/*.sql` glob does not reach into `tests/upgrade/`.

Assertions are `DO` blocks that raise unless the schema does what the migration's header claims. Test query results, and constraint failures: name the SQLSTATE (`unique_violation`, `check_violation`, …) and the constraint that must raise it, never the text of the DDL. `tests/0001_source.sql` is the model.

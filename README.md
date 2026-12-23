# runway

Runway photography catalogue for fashion designers: the Workers that fill it from Sources such as firstVIEW, and `runway-api`, which serves it to Clients and to Admins. See [GLOSSARY.md](GLOSSARY.md) for the terms.

Contents: [what the Worker does](#what-the-worker-does), [what `runway-api` is](#what-runway-api-is), [request cost](#request-cost) and [the Benchmark](#the-benchmark-agent), [configuration](#configuration) and [`runway-api`'s settings](#runway-api-settings), [developing with devenv](#developing-with-devenv), [testing](#testing), [deploying with the NixOS module](#deploying-with-the-nixos-module), [declaring Admins and Clients](#declaring-admins-and-clients), [the first Admin](#first-admin-first-client-key), [the schema](#schema) and its [test harness](#testing-the-schema).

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

**Clean stop.** On SIGTERM or SIGINT the Worker claims no new work and gives each unit in flight 3 seconds to finish. A unit that does not is released back to its queue with the attempt given back, never counted as a failure. The Worker logs a last progress line and exits 0, well inside systemd's default `TimeoutStopSec` (90 seconds) on a deployed host, and under `devenv down`.

**Logs** are one JSON line per event on stdout, each with its fields, including a `step`, under `fields` (`connect`, `migrate`, `discovery`, `progress`, `stop`, ...). Every `RUNWAY_PROGRESS_INTERVAL` a `step: "progress"` line carries the counts: Image Collections discovered and fetched, Images and bytes stored, the budget when one is set, the Source's current concurrency, and the queued and failed units of each queue.

**Heartbeat.** Each start makes an instance id and writes one `worker_heartbeat` row, which it refreshes every `RUNWAY_HEARTBEAT_INTERVAL` with the state it is in (`starting`, `discovering`, `fetching`, `waiting_for_refresh`, `paused` or `at_storage_budget`), the current concurrency and the figures of its progress line. It counts no large table for it: the running figures are in memory, and the counts of the small tables are those of the last progress line. A clean stop writes a final `stopping` row. Each write also reads the pause and the Storage Budget override, which is why they apply within one interval. The Storage Budget the Worker applies is in `worker_heartbeat_budget`, and no row means no budget. A failed write is logged and does not stop the crawl. The Admin Console reads these rows ([ADR 0009](docs/adr/0009-worker-control-in-postgres.md)).

**Migrations on a newer database.** The Worker, like `runway-api`, ignores applied migrations that are newer than itself, so it starts on a database that a later release has migrated. That holds from this release on; the Worker deployed before it refuses such a database. There is no upgrade run to prove it ([testing the schema](#testing-the-schema)).

A setting the Worker cannot parse makes it exit non-zero, naming the setting. A wrong `DATABASE_URL` or S3 setting does not: the Worker retries every second and logs `step: "storage"` with the error until the services answer.

## What `runway-api` is

`runway-api` is one process that serves two things, each on its own port:

- **The Catalogue API** on `RUNWAY_API_LISTEN` (`0.0.0.0:8080`): the HTTP API under `/v1` that Clients call to list Designers, Collections, Seasons and Images ([ADR 0006](docs/adr/0006-catalogue-api-is-rest-with-openapi.md)). Every `/v1` endpoint takes an API key, `Authorization: Bearer <key>`, except three: `/v1/renditions/<sha256>`, which serves Rendition bytes so a plain `<img>` tag works ([ADR 0007](docs/adr/0007-renditions-served-at-sha256-urls.md)), the OpenAPI document at `/v1/openapi.json` and its docs page at `/v1/docs`. The docs page loads its viewer from jsDelivr, so the browser needs internet access to it.
- **The Admin Console** on `RUNWAY_ADMIN_LISTEN` (`127.0.0.1:8081`): the server-rendered pages where an Admin signs in ([ADR 0008](docs/adr/0008-admin-console-is-server-rendered.md)), watches the Workers, browses the catalogue, registers Clients, issues and revokes API keys, creates and disables Admins and reads the audit log. It also answers the same actions as JSON under `/api`, documented at `/api/openapi.json` on the Console's port.

It connects to Postgres and S3 as the Worker does, waiting for them if they do not answer yet, applies the migrations and creates the bucket, then serves until SIGTERM or SIGINT, when it stops cleanly and exits 0. Logs are one JSON line per event on stdout, with a `step` (`connect`, `migrate`, `bucket`, `ready`, `stop`, ...). `runway-api create-admin <login>` creates an Admin from the command line ([first Admin](#first-admin-first-client-key)), and `runway-api generate-key` prints a fresh API key in the Console's format without needing the settings or the stack. Both binaries come from the flake's `runway` package: `result/bin/runway-worker` and `result/bin/runway-api`.

## Request cost

`runway-api` measures what each request costs, in two figures ([ADR 0014](docs/adr/0014-requests-measured-by-cpu-time-and-database-time.md), findings in [docs/research/request-cpu-time.md](docs/research/request-cpu-time.md)): its **CPU Time**, the CPU its threads spend on the request (user and system together, Postgres excluded), and its **Database Time**, the summed time of the request's statements to Postgres. Both routers measure every request, the Catalogue API's and the Admin Console's. The sections below are for the Operator, a Client developer and an Agent: the log line and the header, what the request-cost work changed in how `runway-api` is built and behaves, and the Benchmark.

### The request log line (Operator)

Every request writes one JSON line on stdout, with `step: "request"` and these fields under `fields`, once the response body has ended:

| Field | Meaning |
| --- | --- |
| `router` | `api` for the Catalogue API, `admin` for the Admin Console. |
| `method`, `route` | The HTTP method, and the route that handled it, such as `/v1/designers/{id}`; a path with no route is logged as it came. |
| `status` | The HTTP status code. |
| `wall_us` | Microseconds from the request's arrival to the end of its body, waiting included. |
| `cpu_us` | The request's CPU Time, in microseconds. |
| `clock_reads` | How many times `runway-api` read the CPU clock for this request; each read costs CPU Time itself, and the [Benchmark](#the-benchmark-agent) reports that cost. |
| `db_us` | The request's Database Time, in microseconds. |
| `statements` | The number of statements it sent to Postgres. |

The lines come from the module `runway_api::request`, so `RUST_LOG` can silence them alone and keep every other line:

```sh
RUST_LOG=info,runway_api::request=off
```

With the NixOS module, set `services.runway.api.logLevel = "info,runway_api::request=off";`. Silencing the lines does not stop the measuring: the `Server-Timing` header and the Benchmark do not depend on `RUST_LOG`.

### The `Server-Timing` header (Client developer)

Every response carries a `Server-Timing` header with three metrics, in milliseconds:

```
Server-Timing: cpu;dur=0.412, db;dur=2.031;desc="3 statements", total;dur=3.870
```

- `cpu`: the request's CPU Time in `runway-api`.
- `db`: its Database Time, with the number of statements in `desc`.
- `total`: wall time, from the request's arrival to the response head.

The header goes out with the response head, before the body is sent, so `cpu` and `db` cover the request up to that point; a long body, such as a Rendition's bytes, adds to the log line's figures but not to the header's. Browser devtools list the three metrics in the request's Timing tab. JavaScript on another origin cannot read the header from `fetch` or `PerformanceResourceTiming`: the API sends no `Access-Control-Expose-Headers` and no `Timing-Allow-Origin`, whatever `RUNWAY_API_CORS_ORIGINS` allows. A client outside a browser, such as `curl -i`, reads it.

### What the request-cost work changed (Operator)

These changes make a Catalogue API request cost less CPU Time. None of them changes `/v1`'s contract: when a request succeeds, every status, header, body and cursor is the same, and so are the settings and the module's options. Two failure cases differ, and are described below: a connection cut while it had been idle for under a second, and an S3 failure in the middle of a Rendition's transfer. What an Operator or a developer can notice:

- **The release profile.** The workspace's `[profile.release]` in `Cargo.toml` sets thin LTO (`lto = "thin"`), one codegen unit (`codegen-units = 1`) and `panic = "unwind"`, which is cargo's default. It applies to both binaries wherever the release profile builds them: `nix build` and the flake's `runway` package, `cargo build --release`, and the `runway-api` that `bench` builds. `devenv up` runs `cargo run`, the dev profile, which it does not change. **Release builds take longer.** The reduced-scale proof of the change measured `runway-api`'s release build at 17 min 06 s before and 23 min 47 s after, on a shared VM (pull request #283), so plan for 20 minutes or more for a clean build. `devenv test` pays it too, because its `bench --smoke` check builds `runway-api` in release mode.
- **The allocator.** `runway-api` allocates through [mimalloc](https://github.com/microsoft/mimalloc) (`#[global_allocator]` in `api/src/main.rs`) instead of the system's. The Worker is unchanged.
- **The pool's connection liveness check.** The Postgres pool no longer pings a connection on every acquire. It pings only a connection that has been idle for at least 1 second (`IDLE_BEFORE_PING` in `storage/src/lib.rs`), and discards and reopens it when the ping fails. The Worker gets the same pool, since both use the storage crate. What a Client sees when Postgres closes the API's connections, by a restart or by `pg_terminate_backend`: a connection idle for 1 second or more is replaced before the request uses it, and the request answers 200; a connection cut while it had been idle for less than that fails the first request that takes it, with `500` and the code `internal`, the pool drops it, and the next request answers 200 on a fresh connection. Before, every acquire pinged, so that first request succeeded.
- **One connection per request.** A `/v1` request reads the catalogue, the API key check included, on one pooled connection that it takes on its first read and gives back when the request ends, instead of taking one per statement. A Rendition request gives its connection back before it reads S3, so a slow S3 never holds a Postgres connection. The API key and a record's visibility are still looked up on every request, so a revoked key or a Hidden record stops being served at once, as before. Nothing is cached.
- **Rendition bytes are streamed.** `/v1/renditions/<sha256>`, and the Admin Console's Rendition route, send the S3 body to the Client as it arrives instead of reading the whole object into memory first. The status, `Content-Type`, `Content-Length`, `ETag` and `Cache-Control` are the same, and so are the 304 and 404 answers: a conditional request still answers 304 before any S3 read. **What a Client sees if S3 fails mid-transfer:** the response has already started, so its status is 200 with the full `Content-Length`, and the body then stops early. The Client's body read fails, as a failed transfer; it never receives a short body that looks complete. An S3 failure before the first byte, such as an object missing from S3 whose row is visible, still answers `500` with the code `internal`. The request log line's `wall_us` and `cpu_us` cover the body, so a long transfer adds to them; `Server-Timing` still stops at the response head.
- **S3 checksum validation is unchanged.** The S3 client keeps the SDK's default, `WhenSupported`, so it still validates the checksum S3 sends with an object, and there is no setting for it. Switching to `WhenRequired` was tried in a debug build only, where it saved about 1 ms of CPU per full-size Rendition read and 0.2 ms per thumbnail. It was not adopted: that is not a release measurement, and the check guards the body against corruption.
- **The Image feed reads stored rows, in one statement.** A `GET /v1/images` page, newest or shuffled, is read from two tables that migration 0032 keeps current by triggers, in the transaction of every change: `feed_image`, one row for each Image that has both Renditions and is not Hidden, with what an item shows of its Renditions, and `feed_image_collection`, one row for each visible Image Collection, with its survivor Collection's Season, category, gender and City, its Designer's name and its kind. A page is then an ordered read of each: a statement that read about 20 blocks per Image on the newest feed and 40 on the shuffled one now reads under 1 (11 and 113 blocks for a page of 25 at scale 0.05). The page is one statement, with its Image items, instead of a page query followed by a second statement that read the items by id, and the shuffle's start key is computed in `runway-api` (`image_shuffle_key` in `storage/src/catalogue.rs`, the same value as 0014's SQL function), so **a feed request makes 2 statements** instead of 3, and a shuffled first page 2 instead of 4 (a shuffled page that wraps past the end of the order makes one more), in the log line's `statements` and in `Server-Timing`'s `desc`. What an Operator or developer can notice: the migration fills both tables from the existing rows, in a few seconds at scale 0.05 and in proportion to the Images at the default scale, and keeps them current at a cost: a Rendition insert now also locks its Image's row and writes one `feed_image` row (a bulk insert of Renditions does this once per statement), a Hide, Unhide, Merge, Unmerge or rename rewrites the rows of the Image Collections it reaches, and the tables take about 100 MB per 400,000 Images. The Worker's rewrite of a listed Image that changes neither its position nor its Image Collection writes nothing to them. A Hidden or incomplete Image, and every Image of a Hidden or merged-away Collection or Designer, is still absent, and every item, order and cursor is the same. Both statements read every parameter through an InitPlan, `(SELECT $n)`, so Postgres plans each once per connection and keeps that generic plan. The Image detail and the Covers still read their items with the shared statement (the Image Collection's own list and the batch, below, no longer do).
- **A Designer's detail is one statement and one stored range.** `GET /v1/designers/{id}` read the Designer, then its Collections, then its Covers: the Collections statement called `collection_visible()` on every row of `collection` before it joined, 36,200 blocks and about 60 ms for a Designer of four Collections at scale 0.05, and the Covers statement called `image_visible()` on every Cover Image, 1,917 blocks for 24 Covers. Migration 0033 stores the answer in `designer_collection_list`: for each surviving Designer, one row for each visible surviving Collection its detail lists (a Collection of the Designer, of a Designer merged into it at any depth, or the survivor such a Collection is merged into, so a survivor merged from another Designer's Collection is listed under both), with the Collection's Season, category, gender and City, its Cover's Image id and the Cover's item, copied from `collection`, `collection_city`, `collection_cover`, `feed_image` and `feed_image_collection`. Triggers on `collection`, `designer`, `collection_city`, `city`, `collection_cover`, `visible_collection`, `feed_image` and `feed_image_collection` keep it equal to its rule in the transaction of every change, so a Hide, Unhide, Merge or Unmerge takes effect on the next request; Hiding a Designer writes nothing here, because the statement finds the Designer in `visible_designer` first. The statement is then the Designer's `visible_designer` and `designer` rows and one index range of its list, ordered by `designer_collection_list_order_idx`: **a request makes 2 statements** (the API key check and the detail) instead of 4, in the log line's `statements` and in `Server-Timing`'s `desc`, and reads 6 blocks for four Collections, 7 for 24 and 7 for 30, from 36,300 or more: one probe of `visible_designer`, which migration 0034 gives the survivor's name (kept current by a trigger on `designer`, so a rename rewrites one row for the survivor and one for each Designer merged into it, besides the rows 0032 and 0033 already rewrite, and takes the Merge tree's advisory lock first, as 0035 states, so a rename that overlaps a Merge leaves no stale name), and the index range. The statement has no `ORDER BY` of its own: the range comes off the index in order. What an Operator or developer can notice: the migration fills the table from the existing rows (1,618 rows at scale 0.05, under a second) and keeps it current at a cost: each rewrite that 0028, 0031 and 0032 make of a Merge tree fires a refresh of the lists that reach it, about 0.7 ms for a Designer of 24 Collections, so at scale 0.05 an Admin's Hide of a Collection takes about 5 ms instead of 1.3, a Hide of a Designer of 30 Collections 0.29 s instead of 0.13 s, and a Merge of two Designers 0.5 s instead of 0.03 s; a write to `feed_image` of an Image that is not a Cover adds one probe of `collection_cover_image_id_idx`, and a bulk insert refreshes once per statement. Every response is the same bytes (compared on 1,869 requests against the baseline build, `/v1/designers/{id}` for every id included). The Designer's Cover is the Cover of the first Collection in the list that has one, which is what `designer_cover()` answers, so it is taken from the list. What an Operator can also notice: on a fresh connection the first statement that returns an enum column logs one extra statement, with its own Database Time counted twice, because sqlx looks the enum types up; it was already so for `/v1/collections` and is now so for `/v1/designers/{id}`, and a connection that has served one such request no longer does it.
- **An Image Collection's Images are one stored range.** `GET /v1/image-collections/{id}/images` read each Image's two Renditions and stored objects from the base tables and called `image_visible()` on every Image before it sorted and limited: 20,560 blocks for a first page of 25 and 6,044 for the tenth page at scale 0.05, and 24 to 25 ms of Database Time (DB p95 25.05 and 23.28 ms), plus a second statement for the Image Collection's visibility and the API key check. It now reads the tables migration 0032 keeps current: the Image Collection's `feed_image_collection` row, which exists exactly when the Image Collection is visible (it is not Hidden, its Collection and every Designer along the Merge chain are visible), and `limit + 1` rows of `feed_image_page_idx` from the cursor, in position order. **A request makes 2 statements** (the API key check and the page) instead of 3, in the log line's `statements` and in `Server-Timing`'s `desc`, and reads **7 blocks** for a page of 25, none of them heap (the index range's 4 or 5 index pages and the visibility map's page, and 2 for the Image Collection's row), 7 reads instead of 32 on a cold cache, DB p95 0.179 ms for the first page and 0.109 ms for the tenth (warm requests do not tell 7 blocks from 8 or 32: the same DB p95 within noise; the blocks do, and a cold cache does). The statement has no `ORDER BY` of its own to sort: the range comes off the index in order. Only a page with no row, an Image Collection that is visible but has no servable Image, or one that is Hidden or unknown, runs a second statement, `image_collection_visible()`, to tell the empty page (200) from the 404: that is 3 statements, as before. Every status, header, body byte and cursor is the same (4,280 first and tenth pages, one pair for each of the 2,800 Image Collections of the scale 0.05 catalogue, compared row for row against the base-table statement), an Image its Source no longer lists is still returned, a Hidden Image or one without both Renditions is still absent, and a Hide, Unhide, Merge, Unmerge or rename takes effect on the next request, because the triggers of 0032 refresh both tables in the transaction of the change. Nothing is cached. What an Operator or developer can notice: migration 0036 builds `feed_image_page_idx` on `feed_image (image_collection_id, position, image_id)` with the ten Rendition columns of an item stored in it (`INCLUDE`), so the range is an index-only scan with no heap fetch, and 0037 drops 0032's `feed_image_image_collection_idx`, which it replaces; migration 0038 adds `feed_image_collection_hash_idx`, a hash index on `feed_image_collection (image_collection_id)` beside its primary key, which the planner reads for the probe of the Image Collection's row in 2 blocks (a hash bucket page and the heap page) instead of the B-tree's 3 (it is about 140 KB at scale 0.05 and a rename that rewrites 44 Image Collections takes the same time with it, within the noise). The index is about 4 times as big as the one it replaces, 73 MB against 19 MB at scale 0.05 and about 1.5 GB against 0.4 GB at the default scale, and it is built `CONCURRENTLY`, so a deploy does not lock out the Worker while it builds. Writes cost the same within the noise of the measurement (4,000 Renditions deleted and inserted again, and 300 one by one, on a copy of the scale 0.05 catalogue, with and without the change). An index-only scan reads the heap for a page of `feed_image` that is not yet marked all-visible, so right after a burst of Rendition writes a page of this list reads some heap blocks, as before the change, until autovacuum visits the table; the response is the same. The Image Collection list is now one of the routes whose first statement on a fresh connection returns an enum column, so on a new connection its first request logs one extra statement, with its own Database Time counted twice, because sqlx looks the enum types up (see the Designer's detail above); a connection that has served one such request no longer does it. The CPU Time of the route fell by about 0.03 to 0.04 ms (p95 0.131 to 0.093 and 0.075 to 0.043 ms), which is within the 10 ms tick noise of the process CPU, so the change is claimed for Database Time only.
- **The Image batch is one stored row for each Image.** `GET /v1/images/batch` read each requested Image's Renditions and stored objects from the base tables, called `image_visible()` on each and resolved its Collection and Designer through two recursive Merge walks: 7,092 blocks and 8.8 ms of execution for the Benchmark's 100 ids (90 of them visible) at scale 0.05, and DB p95 10.082 ms, over the 10 ms budget (on the same catalogue, before the change; the baseline run measured 9.985 ms and the previous change's report 10.786 ms, so about 0.8 ms of run-to-run noise). Migration 0039 stores each servable Image's whole item in `image_batch_item`, the join of its `feed_image` row and its Image Collection's `feed_image_collection` row (migration 0032's two relations), so the batch is one statement that probes one row for each id through a hash index: **a request still makes 2 statements** (the API key check and the batch) and reads **190 blocks** for the 100 ids, 2 for each (a hash bucket page and the heap page), in 0.092 ms of execution; the statement's mean over the Benchmark's 210 calls is 0.207 ms. DB p95 is **0.354 ms** (10.082 before, 9.728 ms less), DB p50 0.266 ms (9.808 before, 9.542 less) and Postgres's CPU per request 0.250 ms (9.700 before, 9.450 less), measured on one kept catalogue before and after the migration. The batch is now `within` the budget with a margin of 9.646 ms. The route's own CPU Time is unchanged within the noise (p95 0.275 and 0.300 ms, mean 0.243 and 0.239 ms; the process CPU per request, 0.350 and 0.300 ms, is one 10 ms tick over 200 requests), so the change is claimed for Database Time only. Every status, header, body byte and `missing` id is the same (5,502 batches against the baseline build on the scale 0.05 catalogue, which has 12,089 Hidden Images, 89 Hidden Image Collections, 49 Hidden Collections, 14 Hidden Designers and 57 Collection and 12 Designer Merges: all 4,001 consecutive batches that cover every Image id and 100 unknown ones, 1,500 random batches in random order, and a repeated id; 480,998 items, none different), the Images come in the order asked, and a Hide, Unhide, Merge, Unmerge or rename takes effect on the next request, because triggers on `feed_image` and `feed_image_collection` rewrite the rows in the transaction of the change (`api/tests/image_batch.rs` and `tests/0039_image_batch_item.sql`). Nothing is cached. What an Operator or developer can notice: **writes cost more**, because a row repeats its Image Collection's Designer, Season and City, so a Merge, an Unmerge, a rename or a change of Season or City rewrites a row for every Image under it. On a copy of the scale 0.05 catalogue, the Designer with the most Images (6,927), three runs each, median: a rename took 158 ms before and 252 ms after, a Merge into another Designer 387 ms and 599 ms, a Hide of the Designer 277 ms and 278 ms (its rows are only deleted); a Hide of the largest Image Collection (376 Images) took 8.5 ms and 11.2 ms, a Hide of one Image 0.25 ms and 0.31 ms, and the Worker's refresh of 300 Images one by one (each Rendition write) 35 ms and 59 ms, so about 0.08 ms more for each Image written; refreshing 4,000 Images in one statement took 170 ms before and 389 ms after (135 to 346 and 237 to 489 ms: a shared VM). A refresh holds an advisory lock on the Image Collection's bucket (its id modulo 1,024), so a Worker write and an Admin's Hide or Merge of the same Image Collection wait for each other and the later one reads what the earlier committed; two transactions that take buckets in different orders across their refreshes can deadlock, and Postgres aborts one, as for 0028's, 0031's and 0032's locks. The table is 86 MB of heap and 22 MB of indexes at scale 0.05 (349,673 rows; the hash index on `image_id` 12 MB, the primary key 7.7 MB, `image_collection_id` 2.4 MB), in proportion to the Images at the default scale, and the migration fills it from the existing rows in a few seconds. The batch has its own statement, `catalogue_images_batch` in `storage/src/catalogue.rs`: the Image detail and the Covers keep the shared one, with the same rows as before.
- **Less work in the measuring and the Image items.** `TraceLayer` is gone from the router, so a 5xx no longer logs tower-http's extra `response failed` event at ERROR beside the API's own error event; the debug-level HTTP span it opened did nothing at `info`. The request log line and `Server-Timing` keep their fields, format and meaning, and are still measured on every request. Image items build their Rendition URLs, ETags and JSON with fewer allocations, byte for byte the same response.

### The Benchmark (Agent)

The Benchmark is the repeatable run that sends a fixed number of requests to every Catalogue API endpoint, in each request shape (first page and deep page, each filter, search, batch, detail, Rendition bytes and a conditional Rendition request), over a synthetic catalogue, and reports their CPU Time and Database Time. It is the `bench` script of devenv, which runs `cargo run -p runway-bench --bin bench` (the crate is `bench/`):

```sh
devenv up -d                 # Postgres and RustFS must be running
devenv shell -- bench        # the default scale, writes a report under docs/benchmark/
```

`bench` seeds its own database and bucket on the stack's Postgres and RustFS, builds `runway-api` in release mode, starts it, sends 10 warm-up and 200 timed requests to each of the 27 request shapes (the report's Variant column), writes the report on success and removes its database and bucket even when it fails, unless `--keep` or `--reuse` says otherwise. It needs the devenv shell: it reads `PGHOST`, `PGPORT`, `PGDATA` and the `RUSTFS_*` variables from it.

| Flag | Default | Meaning |
| --- | --- | --- |
| `--seed <n>` | `2026` | The catalogue's seed. The same seed and scale give the same catalogue and the same requests, so two reports compare. With `--reuse`, it must match the kept database's seed. |
| `--scale <x>` | `0.25` | The fraction of firstVIEW's catalogue to seed. `1` is about 8,700 Designers, 56,000 Image Collections and 8 million Images; the default is a quarter of that. With `--reuse`, it must match the kept database's scale. |
| `--out <path>` | `docs/benchmark/<date>-catalogue-api.md` | Where to write the Markdown report. |
| `--smoke` | off | A check that `bench` still works, not a measurement: it writes the report to a temporary file (`runway-bench-smoke-<pid>.md` in the temp directory, or `--out`) and leaves out the Verdict column. |
| `--baseline <rev>` | off | A git revision to build and measure beside the working tree, on the same seeded catalogue: see [proving a change](#proving-a-change-with---baseline). Its `migrations/` must match the working tree's. |
| `--keep` | off | Leave the seeded database and bucket in place instead of dropping them, and print their names. The report's Conditions name the kept database. |
| `--reuse <database>` | off | Measure a database kept by `--keep` instead of seeding: it applies the current commit's migrations, analyses the database again and sends the same requests its seed and scale would send. It never drops the database. |

<a id="proving-a-change-with---baseline"></a>
**Proving a change with `--baseline`.** One `bench` run measures the commit a change starts from and the change itself, so before and after come from the same seeded catalogue, the same Run and the same VM load. A CPU Time or Database Time change is proven this way:

```sh
devenv up -d
devenv shell -- bench --baseline <starting-commit> --scale 0.05 --out docs/benchmark/<date>-<change>.md
```

- `<starting-commit>` is the commit the change starts from, usually the `main` commit your branch was made on (`git merge-base origin/main HEAD`). Any revision git resolves to a commit works; `bench` refuses one that does not.
- `--scale 0.05` with the default seed, `2026`, is the reduced scale of a proof. A default-scale `--baseline` run does not fit one Run on the shared VM: it seeds the full catalogue and builds `runway-api` twice ([how long it takes](#how-long-it-takes)).
- `bench` checks out the baseline commit with `git worktree add --detach` in a temporary directory and builds `runway-api` there in release mode, in its own target directory, `target/bench-baseline/<commit>`, beside the working tree's build. It keeps that directory, so a later `--baseline` run of the same commit reuses its compiled dependencies and rebuilds only `runway-storage` and `runway-api`, about 2 minutes instead of a release build from scratch. `cargo clean` removes them. It starts both on the one seeded database and measures each request shape on the baseline, then on the working tree, shape after shape, so a spike of load lands on both. The working tree is measured as it is, uncommitted changes included. The temporary checkout is removed when the run ends, also when it fails.
- **The two builds must share their migrations.** Both run on one database, which has the working tree's schema, so `bench` compares the `migrations/` of the two commits before it seeds anything and stops, naming the files that differ. A change that adds or edits a migration cannot be proven this way: use [`--keep` and `--reuse`](#before-and-after-on-a-kept-catalogue), which apply the change's migrations to a catalogue seeded at the base.
- Compare only the two sides of one run. A Ferro VM is shared, so the same variant in two runs differs by the load of their times. Process CPU per request is counted in clock ticks of 10 ms (the report's CPU tick resolution), so a difference of a few hundredths of a millisecond is noise.
- The pull request of a change states, for the variants it changed, the p95 CPU Time and the process CPU per request before and after, from the report's Baseline comparison.

A reduced-scale proof says whether the change made requests cheaper. It does not say whether a request is within the Request Budget: **the Request Budget is judged only by a final report at the default scale, run without `--baseline`** (`devenv shell -- bench --out docs/benchmark/<date>-<what it measures>.md`), not by the reduced-scale proofs. The Verdict column of a proof is indicative only.

<a id="before-and-after-on-a-kept-catalogue"></a>
**Before and after on a kept catalogue.** When the change has migrations, seed once on the base commit, then measure the change against the same catalogue:

```sh
devenv shell -- bench --keep                          # on the base commit; prints the database and bucket
git switch <change-branch>
devenv shell -- bench --reuse <database> --out <path> # seeds nothing; applies the change's migrations
```

`--reuse` takes the seed and scale the database was seeded with; passing `--seed` or `--scale` is only a check that they match. It refuses a database that does not exist, was not kept by `bench --keep`, or was seeded with a different seed or scale, and it drops nothing. The report's Conditions say whether the catalogue was seeded or reused, the commit it was seeded at, the database name when kept or reused, and row counts read from the measured database. The two runs are at different times, so the VM's load differs between them.

**Dropping a kept catalogue.** Neither `--reuse` nor a later run removes a kept database or bucket. Drop them by hand when done, using the names `--keep` printed (also in the report's Conditions):

```sh
devenv shell -- bash -c 'psql "$DATABASE_URL" -c "DROP DATABASE <database> WITH (FORCE)"'
```

Then delete the bucket named by `--keep` from the RustFS console on `127.0.0.1:9001`, or with any S3 client.

`devenv test` runs `bench --scale 0.001 --smoke` as one of its checks, so the Benchmark does not go stale as the schema and the API change.

<a id="how-long-it-takes"></a>
**How long it takes.** Seeding and the release builds are almost all of it: the timed requests are 210 for each of the 27 request shapes. Read the "Seeding time" row of a report's Conditions for the figure of that run. These come from the committed reports and pull requests of the request-cost work, on a shared VM:

| Run | Seeding | Release build of `runway-api` |
| --- | --- | --- |
| `--scale 0.05`, seed 2026, with `--baseline` | 244.70 to 329.02 s (4 to 5.5 min) in the four committed proofs: 329.02 s in `docs/benchmark/2026-12-18-request-cost.md`, 244.70 s in `2026-12-19-cheaper-fixed-cost.md`, 269.67 s in `2026-12-19-cheaper-image-items.md` and 254.70 s in `2026-12-19-stream-renditions.md` | 17 min 06 s before the release profile change and 23 min 47 s after (pull request #283); a `--baseline` run builds two, and a repeat run with the same baseline commit about 2 min for each |
| `--scale 0.25`, seed 2026, no `--baseline` | 1224.19 s (20.4 min) on commit d8369b5 (PR #257), with a complete run, API build and measurements included, of 26 min 49 s | before the release profile change, so the build is now longer |

The reports record the seeding time, not the total of the run. The proof tickets estimated **60 to 80 minutes** for a reduced-scale `--baseline` run: seeding, two release builds of 15 to 24 minutes each, and the paired measurement. Start it early in a Run. A default-scale seeding took 37 to 42 minutes under load in the attempts to run `--baseline` at that scale, which is why that run does not fit one Run and why the default-scale final report is run without `--baseline`. `--reuse` skips the seed, so a default-scale before/after comparison on a kept catalogue only seeds once. The committed [Designers report](docs/benchmark/2026-12-16-designers.md) is the `--scale 0.01` run, where seeding took about 27 s. It predates the CPU cross-check columns, the top Postgres statements and the clock read cost, so it has fewer columns and parts than "Reading the report" describes; a report from the current `bench` has them all. The Request Budget is judged at the default scale, and `--scale 0.01` gives a quicker, indicative run.

**Reading the report.** It has five parts, four without `--baseline`: the Conditions (commit, baseline commit with `--baseline`, seeded-at commit, whether the catalogue was seeded or reused, scale, seed, row counts, seeding time, CPU model and count, and the database when kept or reused), the Results table, the Baseline comparison with `--baseline`, the top Postgres statements by total execution time, and the cost of one clock read.

- The Results table has one row per request shape, with p50, p95 and p99 of CPU Time, Database Time and wall time, in milliseconds, and the statements per request. It also has four CPU figures of the run, each per request: the mean CPU Time, `runway-api`'s process CPU, its unattributed CPU (process CPU minus mean CPU Time: what hyper, the S3 client and the connection pool spend outside the measured polls) and Postgres's CPU.
- The **Request Budget** is the most CPU Time and Database Time a Catalogue API request may take in the Benchmark, at the 95th percentile: **CPU Time p95 at most 1 ms and Database Time p95 at most 10 ms**, each request shape judged on its own. The Verdict column reads `within` when both **CPU p95 (ms)** and **DB p95 (ms)** are within the budget, and `over` when either is not. A `--smoke` report has no Verdict column, and a report at a scale other than the default is indicative only: **only a final report at the default scale, run without `--baseline`, judges the Request Budget**, not the reduced-scale reports that prove a change. An `over` row is the work to do: the top-statements table names the statements that cost the most, and the **CPU p95 (ms)** and **DB p95 (ms)** columns say whether the cost is in `runway-api` or in Postgres, and **Statements/request** counts the queries a request makes. An endpoint that cannot meet its Request Budget without changing `/v1` is a decision for the Operator (ADR 0014).
- The **Baseline comparison** is there only when the run had `--baseline`, between the Results and the top statements. It has one row per request shape and compares the baseline build with the working tree's, measured in the same run: the CPU Time p95 of each and the change (working minus baseline, so a negative number is a gain), the mean CPU Time of each, and the process CPU per request of each. The Results table above it, with its Verdict column, is the working tree's alone, and the Conditions name the **Baseline commit**. A change is proven by the rows of the request shapes it touches: the change in p95 CPU Time and in process CPU per request, which also holds what CPU Time cannot see.
- The last table is the clock read cost: each read of the CPU clock is a system call, and the table gives the price of one read and the CPU Time the reads add to a request, so you can see how much of a small CPU Time is the measuring itself.
- A Ferro VM is shared with other Runs, so wall time and CPU Time can be affected by them; wall time most. Judge by CPU Time.

## Configuration

These are all the environment variables the Worker reads. A duration is [humantime](https://docs.rs/humantime) syntax, such as `500ms`, `30s`, `5m`, `6h`, `7d` or `1h 30m`, and must be longer than zero.

| Variable | Module option | Default | Meaning |
| --- | --- | --- | --- |
| `DATABASE_URL` | `database.createLocally`, or `database.urlFile` | required | Postgres connection URL. |
| `RUNWAY_S3_ENDPOINT` | `s3.endpoint` | required | URL of the S3 service, such as `http://127.0.0.1:9000` for the development stack. |
| `RUNWAY_S3_ACCESS_KEY_ID` | `s3.accessKeyId` | required | S3 access key. |
| `RUNWAY_S3_SECRET_ACCESS_KEY` | `s3.secretAccessKeyFile` | required | S3 secret key. |
| `RUNWAY_S3_REGION` | `s3.region` | `us-east-1` | S3 region. |
| `RUNWAY_S3_BUCKET` | `s3.bucket` | `runway` | Bucket for the Renditions; the Worker creates it when it is missing. |
| `RUNWAY_STORAGE_BUDGET` | `worker.storageBudget` | unset: no limit | The Storage Budget: a whole number of bytes, or a whole number with a suffix. `KB`, `MB`, `GB` and `TB` are powers of 1000; `KiB`, `MiB`, `GiB` and `TiB` are powers of 1024. Suffixes are case-sensitive and there are no fractions: `10GB` and `500GiB` are valid, `1.5TB` and `10gb` are not. |
| `RUNWAY_CRAWL_ORDER` | `worker.crawlOrder` | `oldest` | The Crawl Order: `oldest` (oldest Season first) or `random`. |
| `RUNWAY_CRAWL_SEED` | `worker.crawlSeed` | `0` | The seed of `random`: a whole number from 0 to 2^64 − 1. `oldest` ignores it. |
| `RUNWAY_CONCURRENCY` | `worker.concurrency` | `8` | Most requests in flight to the Source, and the tasks each of the Fetch and download pools runs. The two pools together never exceed it in requests. At least 1. |
| `RUNWAY_REQUEST_TIMEOUT` | `worker.requestTimeout` | `30s` | How long one request to the Source may take. A timeout counts as push-back. |
| `RUNWAY_USER_AGENT` | `worker.userAgent` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36` | The User-Agent of every request to the Source. |
| `RUNWAY_FIRSTVIEW_BASE_URL` | `worker.firstViewBaseUrl` | `https://www.firstview.com` | firstVIEW's address. The tests point it at the fake firstVIEW. |
| `RUNWAY_MAX_ATTEMPTS` | `worker.maxAttempts` | `5` | Tries of one unit before it is marked failed. At least 1. |
| `RUNWAY_BACKOFF_BASE` | `worker.backoffBase` | `1s` | Base of the retry backoff and of the pause after push-back. |
| `RUNWAY_BACKOFF_CAP` | `worker.backoffCap` | `5m` | The most the retry backoff or the pause after push-back may grow to. |
| `RUNWAY_LEASE_DURATION` | `worker.leaseDuration` | `5m` | How long a claimed unit stays leased before another claim may take it; this is how work left by a crash resumes. Keep it longer than a unit takes. |
| `RUNWAY_REFRESH_INTERVAL` | `worker.refreshInterval` | `6h` | How long Fetch and the Image downloads run before the next Refresh, and how old a listing's last completed walk must be for that Refresh to walk it again. A backlog does not delay it. |
| `RUNWAY_RECHECK_AGE` | `worker.recheckAge` | `7d` | How old an Image Collection's last check must be for a Refresh to enqueue a Recheck of it. |
| `RUNWAY_PROGRESS_INTERVAL` | `worker.progressInterval` | `60s` | How often the Worker logs a progress line. |
| `RUNWAY_HEARTBEAT_INTERVAL` | `worker.heartbeatInterval` | `5s` | How often the Worker writes its Heartbeat to Postgres. |
| `RUST_LOG` | `worker.logLevel` | `info` | The log filter, in [`EnvFilter` syntax](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html), such as `warn` or `runway_worker=debug`. |

Changing `RUNWAY_CRAWL_ORDER` or `RUNWAY_CRAWL_SEED` applies only to work enqueued afterwards. Work already queued keeps the key it was given, so a running crawl does not re-order what it has already discovered, fetched or queued to download.

The Worker reads every setting once, at startup: restart it to change one. The exceptions are the pause and the Admin-set Storage Budget, which live in Postgres and apply within `RUNWAY_HEARTBEAT_INTERVAL`, with no restart (see Storage Budget and Pause above).

### `runway-api` settings

These are all the environment variables `runway-api` reads. The first six are the Worker's, with the same meaning and defaults. Durations are as above. A setting it cannot parse makes `runway-api` exit non-zero and name the setting, and so does an address that is already in use. A wrong `DATABASE_URL` or S3 setting does not: it retries every second and logs `step: "storage"` with the error.

| Variable | Module option | Default | Meaning |
| --- | --- | --- | --- |
| `DATABASE_URL` | `database.createLocally`, or `database.urlFile` | required | Postgres connection URL. |
| `RUNWAY_S3_ENDPOINT` | `s3.endpoint` | required | URL of the S3 service. |
| `RUNWAY_S3_ACCESS_KEY_ID` | `s3.accessKeyId` | required | S3 access key. |
| `RUNWAY_S3_SECRET_ACCESS_KEY` | `s3.secretAccessKeyFile` | required | S3 secret key. |
| `RUNWAY_S3_REGION` | `s3.region` | `us-east-1` | S3 region. |
| `RUNWAY_S3_BUCKET` | `s3.bucket` | `runway` | The bucket the Rendition bytes are read from; `runway-api` creates it when it is missing. |
| `RUNWAY_API_LISTEN` | `api.listen` | `0.0.0.0:8080` | `host:port` the Catalogue API listens on. |
| `RUNWAY_API_PUBLIC_URL` | `api.publicUrl` | `http://127.0.0.1:8080` | The absolute URL Clients reach the Catalogue API at. The `url` of every Rendition in a response is this, without a trailing slash, followed by `/v1/renditions/<sha256>`. The default works only on the machine that runs it: set it in production. |
| `RUNWAY_API_CORS_ORIGINS` | `api.corsOrigins` | empty: no CORS | Comma-separated `http` or `https` origins, such as `https://app.example.com,https://admin.example.com`, that a browser may call the Catalogue API from. The API answers them with CORS headers for `GET` and the `Authorization` header, with no credentials. |
| `RUNWAY_ADMIN_LISTEN` | `api.adminListen` | `127.0.0.1:8081` | `host:port` the Admin Console listens on. The default is loopback only; the module keeps it so. |
| `RUNWAY_ADMIN_SESSION_LIFETIME` | `api.sessionLifetime` | `12h` | How long an Admin's session stays live after sign-in. |
| `RUNWAY_API_DECLARED_FILE` | `admins` and `clients`: the module writes the file and sets this | unset: nothing is reconciled | Path of the JSON file that declares the host's Admins and Clients, reconciled at every start; it names credentials, which are read from `$CREDENTIALS_DIRECTORY`, and a file that does not parse or names a missing credential exits non-zero naming this setting. The format is [below](#the-declared-file-outside-the-module). |
| `RUNWAY_WORKER_DOWN_AFTER` | `api.workerDownAfter` | `30s` | How old a Worker's last Heartbeat may be before the Console marks it down. Keep it longer than `RUNWAY_HEARTBEAT_INTERVAL`. |
| `RUST_LOG` | `api.logLevel` | `info` | The log filter, as for the Worker. |

## Developing with devenv

[devenv](https://devenv.sh) is the development environment ([ADR 0012](docs/adr/0012-nix-flake-and-devenv-no-docker.md)). It needs `nix` with flakes. `devenv shell` gives the shell: Rust 1.99 with clippy and rustfmt, sqlx-cli 0.9 and the Nix linters (`nixfmt`, `statix`, `deadnix`). The workspace is at the repository root: `storage/` is the only crate that talks to Postgres or S3, `worker/` builds the `runway-worker` binary, and `api/` builds the `runway-api` binary.

```sh
devenv up
```

`devenv up` starts the stack and runs in the foreground, so Ctrl-C stops it. It runs:

- **Postgres 18**, with a `runway` role that owns the `runway` database. It listens on a Unix socket only, no TCP port; devenv exports `PGHOST` and `PGPORT`, and `DATABASE_URL` in the shell already names the database.
- **RustFS**, the S3 service, on `127.0.0.1:9000`, and its console on `127.0.0.1:9001`. The access key is `runway` and the secret key `runway-secret`, and the shell exports `RUNWAY_S3_ENDPOINT`, `RUNWAY_S3_ACCESS_KEY_ID` and `RUNWAY_S3_SECRET_ACCESS_KEY` to match.
- **The migrations**: a task runs `sqlx migrate run` once Postgres is up, because the `sqlx::query!` macros need the schema when the binaries compile.
- **The Worker** (`cargo run --bin runway-worker`) and **`runway-api`** (`cargo run --bin runway-api`). The first start compiles the workspace and takes a few minutes. They wait for Postgres and RustFS, create the bucket, and the Worker starts walking firstVIEW.

**Ports.** The Catalogue API is on **`127.0.0.1:8080`** and the Admin Console on **`127.0.0.1:8081`**, both on loopback only, and `RUNWAY_API_PUBLIC_URL` is set to match. If a port is taken, devenv allocates the next free one; `devenv up --strict-ports` fails instead.

**Test defaults.** The shell gives the Worker settings that are not its own, so a development crawl is bounded and repeatable: a 10 GB Storage Budget (`RUNWAY_STORAGE_BUDGET=10GB`) and a random Crawl Order from a fixed seed (`RUNWAY_CRAWL_ORDER=random`, `RUNWAY_CRAWL_SEED=2026`). To change one, put it in `devenv.local.nix`, which git ignores:

```nix
{ lib, ... }: { env.RUNWAY_STORAGE_BUDGET = lib.mkForce "50GB"; }
```

**Logs and stopping.** `devenv up -d` starts the same stack in the background. Then:

```sh
devenv processes list              # each process and its status
devenv processes logs worker       # the last 100 lines of the Worker's log; -n sets the count
devenv processes logs api
devenv processes attach            # stream every process's status and logs until Ctrl-C
devenv processes restart api
devenv down                        # stop the processes
```

Each process's log is one JSON line per event, as described above. `devenv down` stops the Worker with SIGTERM, a clean stop. The data lives in `.devenv/state/`, so it survives a restart; remove that directory, with the stack stopped, for a fresh start.

**The dev Admin and Client key.** `devenv up` runs `runway-api` with a declaration of one Admin and one Client ([declaring Admins and Clients](#declaring-admins-and-clients)), so you can sign in and call `/v1` at once. They are fixed values, not secrets, so never use them on a real host:

| | |
| --- | --- |
| Admin login | `dev` |
| Admin password | `runway-dev-password` |
| Client | `dev` |
| API key | `MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY` |

```sh
curl -H "Authorization: Bearer MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY" http://127.0.0.1:8080/v1/designers
```

Sign in to the Console at <http://127.0.0.1:8081/sign-in> as `dev`. Only the `api` process declares them, so `devenv test` and a `cargo run` of your own declare nothing. They are Declared, so the Console shows them read-only. If devenv moved a port, as above, use the one it allocated.

**Running a command against the stack.** With the stack up, `devenv shell -- <command>` runs it in the same environment, so `cargo test` and `cargo run --bin runway-api -- create-admin alice` reach the same Postgres and RustFS.

**Regenerating `.sqlx`.** `.sqlx/` holds the offline query data, so the workspace builds with no database (`SQLX_OFFLINE=true cargo build --workspace`), and so does `nix build`. After adding or changing a `query!`, regenerate it against devenv's Postgres, with the stack up and the migrations applied, and commit the changed files in `.sqlx/` with the query:

```sh
devenv shell -- cargo sqlx prepare --workspace
devenv shell -- cargo sqlx prepare --workspace --check   # what reviewers run
```

## Testing

```sh
devenv test
```

`devenv test` is the one check a change must pass, for Agents, reviewers and developers alike. It starts Postgres and RustFS, but neither the Worker nor `runway-api`: the tests start their own binaries, and a test run never crawls the real firstVIEW. It then runs, in order, and stops at the first failure:

1. `check`, the [fast checks](#fast-checks-while-working): `sqlx migrate run`, so the query macros compile; `cargo fmt --check`; `CARGO_BUILD_WARNINGS=deny cargo clippy --workspace --all-targets`; `cargo test --workspace` under the same `CARGO_BUILD_WARNINGS=deny`, so a rustc warning in a test target fails too: the unit tests, the Worker's end-to-end tests in `worker/tests/worker.rs` and `runway-api`'s in `api/tests/*.rs`, one file per feature; and `nix run .#schema-test`, the [schema harness](#testing-the-schema);
2. `cargo doc --no-deps --workspace` with `RUSTDOCFLAGS="-D warnings"`;
3. `bench --scale 0.001 --smoke`, so the Benchmark does not go stale;
4. the Nix linters: `nix fmt -- --ci` (the flake's `nixfmt-tree` over the whole tree), `statix check .` and `deadnix --fail .`;
5. `nix flake check`, which builds the `runway` package with its unit tests, proves the NixOS module imports and evaluates, and runs the NixOS VM test: a machine with the module's Worker and `runway-api` on local Postgres 18 and RustFS, which checks the Heartbeat, both loopback ports, the units' hardening and `runway-create-admin`.

`nix flake check` and the schema harness test the tree that git tracks, so `git add` a new file before running them.

<a id="fast-checks-while-working"></a>
**Fast checks while working.** A whole `devenv test` takes 12 to 17 minutes: about 3 for `cargo test --workspace` and 6 to 7 for `nix flake check`, which builds the package again in the Nix sandbox and boots the NixOS VM test. While working on a change, run its first step, `check`, on the stack `devenv up` runs, and `devenv test` once when the change is done:

```sh
devenv up -d postgres rustfs                       # or the whole stack with `devenv up -d`
devenv shell -- check -p runway-api --test feed    # one test file: about 25 s with a warm build
devenv shell -- check                              # every test
```

`check` passes its arguments to `cargo test`, or `--workspace` with none, and always runs fmt, clippy and the whole schema harness. It runs `sqlx migrate run` on the dev database, which refuses a migration edited since it was applied there. `devenv test` does not start while processes of `devenv up` run: stop them with `devenv processes down` first, and start the stack again after it.

**The end-to-end tests** run on the Postgres and RustFS of `devenv test`, or of `devenv up` when you run `cargo test` yourself in `devenv shell` (the stack must be up). Each test makes its own database and bucket on that stack, so tests share nothing, and runs the real `runway-worker` or `runway-api` binary with its settings in the environment. A Worker test asserts through the storage crate and S3. An API test, with the shared harness in `api/tests/harness/mod.rs`, seeds the catalogue through SQL and asserts only through HTTP on the two ports. `devenv shell -- cargo test --bins` runs only the unit tests, but the `sqlx::query!` macros still connect to the database at compile time, so the stack must be up for it too; with it down, run `SQLX_OFFLINE=true cargo test --bins`, which builds from `.sqlx`.

**The fake firstVIEW.** The end-to-end tests crawl a fake firstVIEW: a small HTTP server in `worker/tests/worker.rs` on a loopback port, serving the trimmed, saved pages in `worker/tests/fixtures/firstview/` and JPEGs it generates. The tests point the Worker at it with `RUNWAY_FIRSTVIEW_BASE_URL`. It can answer slowly, answer 429 or 500, or serve a changed page, and it records every request. **Tests never contact the real firstVIEW.** A test that needs another page or behaviour adds it to the fake.

## Deploying with the NixOS module

Production is a NixOS host, and the flake is how it gets runway ([ADR 0012](docs/adr/0012-nix-flake-and-devenv-no-docker.md)). The flake's outputs are:

- `packages.<system>.runway`, also the default package: `nix build` leaves `result/bin/runway-worker` and `result/bin/runway-api`. It is built from `.sqlx`, with no database.
- `overlays.default`, which adds `pkgs.runway`.
- `nixosModules.default`, which runs the Worker and `runway-api` as hardened systemd services.

The module's options are under `services.runway`, and each setting in the [configuration tables](#configuration) names the option that sets it. Importing the module changes nothing: the Worker and the API are off until `worker.enable` and `api.enable` are set, and either one brings the local stack with it.

| Option | Default | Meaning |
| --- | --- | --- |
| `worker.enable`, `api.enable` | off | Run the Worker, or `runway-api`, as a systemd service. `api.enable` also installs the `runway-create-admin` command. |
| `package` | the flake's `runway` | The package that holds both binaries. |
| `database.createLocally` | on | Set up Postgres 18 on this host with a `runway` database and role. |
| `database.urlFile` | none | File that holds the `DATABASE_URL` of an external Postgres, used when `database.createLocally` is off. |
| `s3.createLocally` | on | Set up RustFS on this host, on `127.0.0.1` only, with its console off. |
| `s3.port` | `9000` | The port of the local RustFS. |
| `s3.endpoint` | the local RustFS | URL of the S3 service; required when `s3.createLocally` is off. |
| `s3.region`, `s3.bucket`, `s3.accessKeyId` | `us-east-1`, `runway`, `runway` | `RUNWAY_S3_REGION`, `RUNWAY_S3_BUCKET` and `RUNWAY_S3_ACCESS_KEY_ID`. The access key id is not a secret. |
| `s3.secretAccessKeyFile` | none, required | File that holds the S3 secret key. |
| `worker.*` | the Worker's own | The Worker's settings: `storageBudget`, `crawlOrder`, `crawlSeed`, `concurrency`, `requestTimeout`, `userAgent`, `firstViewBaseUrl`, `maxAttempts`, `backoffBase`, `backoffCap`, `leaseDuration`, `refreshInterval`, `recheckAge`, `progressInterval`, `heartbeatInterval` and `logLevel`. |
| `api.*` | `runway-api`'s own, but on loopback | `listen`, `publicUrl`, `corsOrigins` (a list), `adminListen`, `sessionLifetime`, `workerDownAfter` and `logLevel`. |
| `admins.<login>.passwordFile` | none: no Admin is Declared | File that holds the password of the Declared Admin `<login>`: see [declaring Admins and Clients](#declaring-admins-and-clients). |
| `clients.<name>.keyFiles` | `[ ]` | Files that each hold one API key of the Declared Client `<name>`: see [declaring Admins and Clients](#declaring-admins-and-clients). |

The module's defaults are the production ones: **no Storage Budget** (`worker.storageBudget = null`) and the **oldest Season first** (`worker.crawlOrder = "oldest"`). Unlike the binary, `api.listen` and `api.adminListen` default to loopback, `127.0.0.1:8080` and `127.0.0.1:8081`, and no option opens the firewall. Set `api.publicUrl`, whose default works only on the host itself.

**Secrets.** The module never puts a secret in the Nix store. `s3.secretAccessKeyFile` and `database.urlFile` are absolute paths of files you put on the host by other means (a secrets manager, `agenix`, `sops-nix`, or by hand), readable by root. systemd hands them to each service with `LoadCredential`, and the local RustFS reads the S3 key from the same file. Do not set either option to a store path. The passwords and keys of [Declared Admins and Clients](#keeping-the-files-secret) are files in the same way.

### An example host

The host's flake takes runway as an input and adds its module:

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    runway.url = "git+https://<gitea-host>/ferro/runway";
  };

  outputs =
    { nixpkgs, runway, ... }:
    {
      nixosConfigurations.catalogue = nixpkgs.lib.nixosSystem {
        system = "x86_64-linux";
        modules = [
          runway.nixosModules.default
          ./hardware-configuration.nix
          ./configuration.nix
        ];
      };
    };
}
```

`hardware-configuration.nix` is the file `nixos-generate-config` writes on the host, with its root file system and kernel modules. `configuration.nix` sets the boot loader, which every NixOS host needs and the module does not set (the example is for an EFI host; on a BIOS host set `boot.loader.grub.devices = [ "/dev/sda" ];` instead), and runs the Worker and `runway-api` on the host's own Postgres 18 and RustFS, behind a reverse proxy:

```nix
{
  boot.loader.systemd-boot.enable = true;
  boot.loader.efi.canTouchEfiVariables = true;
  system.stateVersion = "25.11";

  services.runway = {
    worker.enable = true;
    api = {
      enable = true;
      publicUrl = "https://api.example.com";
      corsOrigins = [ "https://app.example.com" ];
    };
    # holds the S3 secret key and nothing else; the local RustFS uses it too
    s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";

    # a Declared Admin and Client; see "Declaring Admins and Clients" for
    # what the files hold and how to keep them secret
    admins.alice.passwordFile = "/run/keys/runway-admin-alice";
    clients.frontend.keyFiles = [ "/run/keys/runway-client-frontend" ];
  };

  services.nginx = {
    enable = true;
    recommendedProxySettings = true; # sets X-Forwarded-Proto
    virtualHosts."api.example.com" = {
      enableACME = true;
      forceSSL = true;
      locations."/".proxyPass = "http://127.0.0.1:8080";
    };
  };
  security.acme = {
    acceptTerms = true;
    defaults.email = "ops@example.com";
  };
  networking.firewall.allowedTCPPorts = [ 80 443 ];
}
```

`nixos-rebuild switch --flake .#catalogue` deploys it. The Worker and `runway-api` run as `runway-worker.service` and `runway-api.service` under the dynamic user `runway`; both connect to the local Postgres over its Unix socket as the `runway` role, with no password. Follow them with `journalctl -u runway-worker -f` and `journalctl -u runway-api -f`. A stop sends SIGTERM and each exits 0.

`overlays.default` is for a host that wants `pkgs.runway` from its own nixpkgs: add `nixpkgs.overlays = [ runway.overlays.default ];` and `services.runway.package = pkgs.runway;`. Without it the module uses the package the flake built with its own pinned nixpkgs.

### An external Postgres or S3

Each local service is switched off on its own. Turn off `database.createLocally` and the services read the Postgres URL from a file; turn off `s3.createLocally` and they use the S3 service you name:

```nix
{
  services.runway = {
    database = {
      createLocally = false;
      # holds postgres://runway:<password>@<postgres-host>:5432/runway
      urlFile = "/run/keys/runway-database-url";
    };
    s3 = {
      createLocally = false;
      endpoint = "https://s3.example.com";
      region = "eu-central-1";
      bucket = "runway";
      accessKeyId = "<access key id>";
      secretAccessKeyFile = "/run/keys/runway-s3-secret";
    };
  };
}
```

The module fails to evaluate when `s3.secretAccessKeyFile` is unset, when `s3.endpoint` is unset with `s3.createLocally` off, or when `database.urlFile` is unset with `database.createLocally` off. The URL file may hold a password, so it is read at run time and never enters the store.

### Production: reverse proxy, Console and CDN

- **Put a reverse proxy with TLS in front of the Catalogue API**, on the module's loopback port, `127.0.0.1:8080`, as the example does. The Catalogue API carries API keys and the Console carries sessions, and neither speaks TLS itself. The proxy must set `X-Forwarded-Proto: https`: the Console then marks its session cookie `Secure` (it is always `HttpOnly` and `SameSite=Strict`), and without the header the cookie is not `Secure`. Pass the `Sec-Fetch-Site` request header through unchanged: the Console uses it to refuse a sign-in from another site.
- **Keep the Console's port on a private network.** Only Admins need it, and it is not behind the proxy's public name. The module's default, `127.0.0.1:8081`, is loopback only: reach it over an SSH tunnel, `ssh -L 8081:127.0.0.1:8081 <host>`, then open <http://127.0.0.1:8081/sign-in>. To reach it over a VPN or a private network instead, set `api.adminListen` to that interface's address, such as `10.0.0.5:8081`. Do not bind it to a public address: anyone who reaches the port can try to sign in.
- **Set `api.publicUrl`** to the public `https://` URL of the Catalogue API, because Clients load Renditions from the `url` it builds. **Set `api.corsOrigins`** to the origins of the browser apps that call the API; leave it empty when only servers call it.
- **Optionally put a CDN in front of `/v1/renditions/`.** A Rendition's URL holds its sha256, so its bytes never change: the API answers with `Cache-Control: public, max-age=31536000, immutable` and a strong `ETag`, and the URL needs no key. Everything else under `/v1` needs a key and must not be cached for other Clients, so route only `/v1/renditions/` through the CDN, on the host `api.publicUrl` names. **A Hidden Rendition stays in the CDN until you purge it** ([ADR 0007](docs/adr/0007-renditions-served-at-sha256-urls.md)): the API refuses it at once, with a 404 that is `no-store`, but copies in a CDN or a browser outlive that until they expire. Purge its `/v1/renditions/<sha256>` URL by hand.

## Declaring Admins and Clients

The usual way to give people and programs access is to **declare** them in the host's configuration ([ADR 0013](docs/adr/0013-declared-admins-clients-and-keys.md)): the Admins who sign in to the Admin Console, and the Clients with the API keys they call the Catalogue API with. A host rebuilt from its configuration then has its access back with no step by hand. A record that the configuration sets is **Declared**. The Admin Console and `runway-create-admin` make the others ([the first Admin](#first-admin-first-client-key)).

```nix
{
  services.runway = {
    admins.alice.passwordFile = "/run/keys/runway-admin-alice";
    clients.frontend.keyFiles = [
      "/run/keys/runway-client-frontend"
      "/run/keys/runway-client-frontend-next" # a second key, to rotate to
    ];
  };
}
```

- `services.runway.admins.<login>.passwordFile`: the Declared Admin `<login>` and the file that holds its password. A login is a lower-case ASCII letter, then up to 62 lower-case letters, digits, `.`, `_` or `-`.
- `services.runway.clients.<name>.keyFiles`: the Declared Client `<name>` and a list of files, each holding one API key. The list is empty by default, so a Client may be declared with no key. A Client name is a lower-case ASCII letter, then up to 62 lower-case letters, digits, `_` or `-`.

A password file holds the password and nothing else, and an empty password is refused. A key file holds one key in the format `runway-api` issues: 32 random bytes as 43 characters of base64url without padding. Either file may end in one newline, which is not part of its value: `generate-key` writes the 43 characters and a newline, so `wc -c` reports 44. A key file with any other text stops the start, naming the credential. A key is declared once: the same key twice, or a key that belongs to another Client, stops the start too.

**The paths are absolute strings, and the files never enter the Nix store.** Write `"/run/keys/runway-admin-alice"`. The options take a string, so a Nix path literal such as `./alice-password` or a derivation such as `pkgs.writeText` is refused when the module evaluates, with a type error naming the option. Never interpolate one into the string either, as in `"${./alice-password}"` or `"${pkgs.writeText "pw" "…"}"`: that is an absolute string, so the module accepts it, but it copies the secret into the Nix store, which every user of the host can read. The module also refuses a path that is not absolute, and a login or name outside the formats above, when it evaluates, naming the option. It hands each file to `runway-api.service` alone with systemd's `LoadCredential`, so `runway-api` reads it at run time (the Worker's unit gets none). The store holds only the declaration, which names logins, Client names and credential IDs, never a secret.

### Generating a key

`runway-api generate-key` prints one fresh API key in the format the Console issues, and needs no settings and no database. Set `umask 077` first, so the file is never readable by others, even for a moment. From a checkout of the flake:

```sh
umask 077
nix shell .#runway --command runway-api generate-key > runway-client-frontend
```

Anywhere `nix` runs, `nix shell git+https://<gitea-host>/ferro/runway#runway --command runway-api generate-key` does the same from the repository. With a built package it is `result/bin/runway-api generate-key`, and in development `devenv shell -- cargo run --bin runway-api -- generate-key`. Then put the file where `keyFiles` names it, and give the Client's owner the key. Only the key's sha256 and its first 8 characters reach the catalogue, and the Console lists just that prefix, so the full key is shown once: keep it where its owner can fetch it. A password needs no command: write the password you choose into its file.

### Keeping the files secret

systemd reads the files as root, before it starts the service, so the `runway` user needs no access to them, and nobody else should have any. Keep them out of the Nix store and out of git. Three ways to put them on the host:

- **agenix:** declare the secret and point the option at its decrypted path, `config.age.secrets.<name>.path`:

  ```nix
  {
    age.secrets.runway-admin-alice.file = ./secrets/runway-admin-alice.age;
    services.runway.admins.alice.passwordFile = config.age.secrets.runway-admin-alice.path;
  }
  ```

- **sops-nix:** the same with `config.sops.secrets.<name>.path`:

  ```nix
  {
    sops.secrets.runway-client-frontend = { };
    services.runway.clients.frontend.keyFiles = [ config.sops.secrets.runway-client-frontend.path ];
  }
  ```

- **A root-only file** that you put on the host yourself, mode `0400`, owner root. The umask makes the file `0400` from its first byte:

  ```sh
  sudo install -d -m 0700 /var/lib/runway-keys
  sudo sh -c 'umask 277 && cat > /var/lib/runway-keys/runway-admin-alice'   # then type the password and press Ctrl-D
  ```

  A file under `/run`, as the examples above use, does not survive a reboot: put a hand-placed file in a directory that does, such as `/var/lib/runway-keys`.

`config.age.secrets.<name>.path` and `config.sops.secrets.<name>.path` are strings that name a path under `/run`, set when the host activates, so they meet the rule that a path is an absolute string. The encrypted `.age` and sops files may be in git; the decrypted files may not.

### What a deploy does

`runway-api` reads the declaration, checks it and reconciles it in one transaction at every start, after the migrations and before it opens either port, so a deploy (`nixos-rebuild switch`) that restarts it applies the new declaration. **The declaration is authoritative for Declared records.**

- A declared Admin that does not exist is created, and a disabled one is enabled. An Admin made in the Console with the same login becomes Declared.
- A changed password is replaced: the password in the file is checked against the stored hash, and when it does not verify, the hash is replaced and that Admin's sessions end, so they sign in again. An unchanged password changes nothing.
- An Admin removed from `admins` is disabled, not deleted, and comes back when declared again.
- A declared Client that does not exist is registered, and each key in its files is issued. A Client made in the Console with the same name becomes Declared, and so does a key of that Client that the Console issued.
- A key removed from `keyFiles` is revoked, and a revoked key is never accepted again: declaring it again fails the start, naming the key's 8-character prefix. To rotate a key, add the new file, deploy, move the Client to the new key, then remove the old file and deploy again.
- A Client removed from `clients` stays registered, with its Declared keys revoked.
- A failed reconciliation changes nothing. `runway-api` exits non-zero with the reason in a JSON log line on stdout, which the journal keeps (`journalctl -u runway-api`), and systemd restarts it every 5 seconds until the declaration is fixed. An invalid login or key, a key declared twice and a revoked key all fail it this way. A missing or unreadable secret file fails earlier: systemd refuses to load the credential, so `runway-api` does not start, and the journal names the credential.
- Reconciliation writes **no audit entries**: the audit log names an acting Admin, and the configuration's history in git records what was declared. It logs one line with `step: "declared"` and the counts.

### In the Admin Console

A Declared Admin, Client and API key is marked **declared** in the Admin Console and is read-only there: the Console refuses to disable a Declared Admin, to issue a key to a Declared Client and to revoke a Declared key, and the JSON API answers each with 409 and the code `declared`. Change them in the configuration. An Admin, Client or key made in the Console is not Declared and works as before: create and disable Admins, register Clients, issue and revoke their keys. `runway-create-admin` works as before too.

### The declared file outside the module

The module writes the declaration and sets `RUNWAY_API_DECLARED_FILE` for `runway-api.service`. To run `runway-api` yourself, set `RUNWAY_API_DECLARED_FILE` to a JSON file, and put the secrets in the directory `$CREDENTIALS_DIRECTORY` names, one file per credential (systemd's `LoadCredential` makes such a directory, and `devenv up` sets one up for its dev Admin and Client). The file names credentials, never secrets:

```json
{
  "admins": { "alice": { "passwordCredential": "admin-password.alice" } },
  "clients": { "frontend": { "keyCredentials": ["client-key.frontend.0"] } }
}
```

Here `$CREDENTIALS_DIRECTORY/admin-password.alice` holds Alice's password and `$CREDENTIALS_DIRECTORY/client-key.frontend.0` the key. `admins` and `clients` are both required (use `{}` for none) and any other member is refused, so a typo is never an empty declaration. A credential ID is one file name, with no `/`. With the setting unset nothing is reconciled, and the Declared records stay as they are. A file that does not parse, a missing credential or an unset `CREDENTIALS_DIRECTORY` exits non-zero naming `RUNWAY_API_DECLARED_FILE`.

## First Admin, first Client key

The usual way to set up access on a deployed host is to [declare it](#declaring-admins-and-clients), and `devenv up` declares a dev Admin and a dev Client key for development ([the dev values](#developing-with-devenv)). This section is the alternative, for a host that does not declare or for a record you want to make without a deploy: the first Admin from the command line, then Admins, Clients and keys in the Console. Records made this way are not Declared.

With the Worker and `runway-api` running, on a development stack or a deployed host:

1. **Create the first Admin.** The password is read from stdin, not from an argument, and stored as an argon2id hash. A login is a lower-case ASCII letter, then up to 62 lower-case letters, digits, `.`, `_` or `-`.

   On a deployed host, run the module's command as root. It runs `runway-api create-admin` as a transient unit with the API's user, settings and S3 credential:

   ```sh
   printf '%s' 'a-long-password' | sudo runway-create-admin alice
   ```

   In development, with `devenv up` running:

   ```sh
   printf '%s' 'a-long-password' | devenv shell -- cargo run --bin runway-api -- create-admin alice
   ```

   It prints `created Admin alice (id 1)`, and exits non-zero with the reason when the login is taken or invalid or the password is empty. Once one Admin exists, create more in the Console.
2. **Sign in.** Open the Console, <http://127.0.0.1:8081/sign-in> on the host or in development, and sign in as `alice`. The home page shows the Workers table.
3. **Register a Client and issue its key.** Open **Clients**, register a Client (a lower-case ASCII letter, then up to 62 lower-case letters, digits, `_` or `-`), then issue it a key. **The full key is shown once**, in the response that issues it; afterwards only its first 8 characters, the prefix, are listed. A lost key cannot be recovered: revoke it and issue another. Revoking a key stops it at once.
4. **Call the API** with the key:

   ```sh
   curl -H "Authorization: Bearer $KEY" http://127.0.0.1:8080/v1/designers
   ```

   A missing, unknown or revoked key answers 401. The endpoints, their parameters and responses are in the OpenAPI document, <http://127.0.0.1:8080/v1/openapi.json>, and its docs page, <http://127.0.0.1:8080/v1/docs>. The list is empty until the Worker has discovered Designers.

## Schema

The catalogue's Postgres schema is the migrations in `migrations/`, in sqlx's simple format: `migrations/<NNNN>_<name>.sql`, a 4-digit version from `0001`, applied in that order, not reversible. The Worker embeds them with `sqlx::migrate!` and applies them at startup.

sqlx records a checksum of each file in `_sqlx_migrations`, so an applied migration is never edited: add a new one. `.gitattributes` forces LF line endings on `*.sql`, because a CRLF file would change the checksum.

The migrations build their large indexes concurrently (`CREATE INDEX CONCURRENTLY`), so they do not block the Worker's writes while they run. The first process to start applies them under a Postgres advisory lock and logs `step: "migrate"`; the other waits for the lock, so the two never migrate at once. If a build is interrupted, the next start drops the invalid index it left and builds it again.

Every migration opens with a comment stating, for each table it creates, the candidate keys, the domain of every column, and the join dependencies checked. The schema is the backend's contract, so those comments are part of it.


## Testing the schema

One command runs the whole harness, from the repository root, on the Postgres that devenv runs. Start the stack first, or let `devenv test` run it with the other checks:

```sh
devenv up -d
devenv shell -- nix run .#schema-test
```

It:

1. creates a fresh database, `runway_schema_test_<pid>_<random>`, on the Postgres that `PGHOST` and `PGPORT` name, so two runs never share one;
2. applies every migration with `sqlx migrate run`, using sqlx-cli 0.9.x from nix, pinned by `flake.lock`;
3. runs `sqlx migrate run` a second time, and fails if `_sqlx_migrations` changed;
4. fails if a migration left an index with `pg_index.indisvalid = false`, which an interrupted `CREATE INDEX CONCURRENTLY` does (research in issue #55);
5. runs every `tests/*.sql` file through `psql` with `ON_ERROR_STOP=on`;
6. exits non-zero on the first failure, and drops its database in every case.

There is no upgrade run: nothing is deployed yet, so a migration may change the schema freely ([ADR 0012](docs/adr/0012-nix-flake-and-devenv-no-docker.md), which supersedes [ADR 0005](docs/adr/0005-upgrade-the-deployed-stack-in-place.md)).

It needs `nix` with flakes and the devenv stack up: `devenv test` starts the stack itself; to run the script by hand, start the stack with `devenv up -d` and use `devenv shell` for the environment. `RUNWAY_MIGRATIONS` overrides the migration directory and `RUNWAY_TESTS` the test directory. `nix run .#schema-test` tests the tree that git tracks, so `git add` a new file before running it. To test the working tree instead, run `devenv shell -- ./scripts/schema-test.sh`.

## Adding a test

Each migration `<NNNN>_<name>.sql` gets its own `tests/<NNNN>_<name>.sql`; the harness runs every `tests/*.sql` in name order, in one `psql` session each. A test file runs in a transaction that it rolls back, so files do not see each other's rows.

Assertions are `DO` blocks that raise unless the schema does what the migration's header claims. Test query results, and constraint failures: name the SQLSTATE (`unique_violation`, `check_violation`, …) and the constraint that must raise it, never the text of the DDL. `tests/0001_source.sql` is the model.

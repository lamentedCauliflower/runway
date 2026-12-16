---
status: accepted
---

# Requests are measured by their CPU Time and Database Time, against a Request Budget

The Catalogue API is optimised for the CPU each request costs (Operator, 2026-12). Each request's CPU Time is the thread CPU clock (`CLOCK_THREAD_CPUTIME_ID`), read before and after every poll of the request's future and of its response body and summed. Wall time would count waiting on Postgres and S3 and queueing behind other tasks, and poll wall time counts preemption as work. Postgres cannot give its CPU per request, so each request also records its Database Time and its statement count. Both, with wall time, go to one log line per request and a `Server-Timing` header. The Benchmark, a `devenv` script run on a synthetic catalogue a quarter of firstVIEW's size, gives the percentiles, and cross-checks them with the CPU used by `runway-api` and by Postgres over a run. A `/v1` endpoint is within its Request Budget when its p95 CPU Time is at most 1 ms and its p95 Database Time is at most 10 ms. Findings: [docs/research/request-cpu-time.md](../research/request-cpu-time.md).

## Considered Options

- Poll wall time (`tokio-metrics`, `tracing` busy time): rejected, it grows when the host is busy, and the Ferro's own Runs share their VM.
- Instructions retired (`perf_event_open`): rejected, they are not time, and a production host may forbid the counters.
- Postgres CPU per statement (`pg_stat_kcache`): rejected for now, nixpkgs does not package it.
- In-memory caches in `runway-api`: rejected. A Hidden record or a revoked key must take effect at once, so the work is made cheaper instead: SQL, indexes, and values Postgres computes ahead, as it does for Covers.

## Consequences

- Each read of the CPU clock is a system call, about 0.86 µs in a Ferro VM. That makes 10–35 µs per request, and the Benchmark reports it.
- CPU Time misses hyper's parsing and writing, the S3 client's connection tasks and `spawn_blocking`. The Benchmark's process CPU per request shows how much that is.
- `/v1` keeps its contract while it is optimised. An endpoint that cannot meet its Request Budget without changing `/v1` is a decision for the Operator.

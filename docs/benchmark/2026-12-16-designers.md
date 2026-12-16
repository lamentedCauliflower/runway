# Runway Benchmark: Designers

## Conditions

| Condition | Value |
| --- | --- |
| Commit | b4a8e3a66260d9d53d52fab0cbacc575f1279750 |
| Scale | 0.01 |
| Seed | 2026 |
| Designers | 87 |
| Collections | 348 |
| Image Collections | 560 |
| Images | 80000 |
| Renditions | 160000 |
| Stored objects | 160000 |
| Seeding time | 27.47 s |
| CPU model | Intel(R) Xeon(R) CPU           E5620  @ 2.40GHz |
| CPU count | 8 |
| Note | A Ferro VM is shared with other Runs; wall time and CPU time can be affected by them. |

## Results

| Variant | CPU p50 (ms) | CPU p95 (ms) | CPU p99 (ms) | DB p50 (ms) | DB p95 (ms) | DB p99 (ms) | Wall p50 (ms) | Wall p95 (ms) | Wall p99 (ms) | Statements/request | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 0.854 | 1.087 | 1.259 | 23.319 | 29.239 | 35.204 | 25.406 | 31.851 | 37.908 | 3.00 | over |
| GET /v1/designers/{id} | 0.695 | 0.850 | 0.957 | 57.472 | 63.549 | 66.662 | 59.876 | 65.794 | 69.094 | 4.00 | over |

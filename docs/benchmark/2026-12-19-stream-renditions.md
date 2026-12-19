# Runway Benchmark: Catalogue API

## Conditions

| Condition | Value |
| --- | --- |
| Commit | b31c7b8fe05c7109c462b1ef13c7738556d2f58c |
| Baseline commit | 8c87494015adb1ca43f8598655c91ad5894d3b8b |
| Seeded at commit | b31c7b8fe05c7109c462b1ef13c7738556d2f58c |
| Catalogue | seeded |
| Scale | 0.05 |
| Seed | 2026 |
| Designers | 435 |
| Collections | 1740 |
| Image Collections | 2800 |
| Images | 400000 |
| Renditions | 800000 |
| Stored objects | 800000 |
| Seeding time | 254.70 s |
| CPU model | Intel(R) Xeon(R) CPU           E5620  @ 2.40GHz |
| CPU count | 8 |
| CPU tick resolution | 10.000 ms (CLK_TCK = 100) |
| Note | A Ferro VM is shared with other Runs; wall time and CPU time can be affected by them. |

## Results

| Variant | CPU p50 (ms) | CPU p95 (ms) | CPU p99 (ms) | CPU mean (ms) | Process CPU/request (ms) | Unattributed CPU/request (ms) | Postgres CPU/request (ms) | DB p50 (ms) | DB p95 (ms) | DB p99 (ms) | Wall p50 (ms) | Wall p95 (ms) | Wall p99 (ms) | Statements/request | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 0.436 | 0.498 | 0.530 | 0.439 | 0.750 | 0.311 | 24.250 | 24.234 | 26.096 | 28.536 | 25.557 | 27.667 | 29.931 | 3.00 | over |
| GET /v1/designers (deep page, depth 10) | 0.266 | 0.303 | 0.316 | 0.266 | 0.600 | 0.334 | 6.100 | 6.270 | 6.946 | 7.500 | 7.450 | 8.141 | 8.641 | 3.00 | within |
| GET /v1/designers?q=House (first page) | 0.443 | 0.497 | 0.610 | 0.447 | 0.750 | 0.303 | 26.700 | 26.635 | 27.704 | 28.882 | 27.985 | 29.129 | 30.299 | 3.00 | over |
| GET /v1/designers?q=House (deep page, depth 10) | 0.240 | 0.301 | 0.351 | 0.251 | 0.550 | 0.299 | 6.650 | 6.937 | 7.892 | 9.127 | 8.107 | 9.213 | 10.227 | 3.00 | within |
| GET /v1/collections (first page) | 0.481 | 0.698 | 0.780 | 0.520 | 0.850 | 0.330 | 20.750 | 20.029 | 27.158 | 30.693 | 21.565 | 29.123 | 32.446 | 3.00 | over |
| GET /v1/collections (deep page, depth 10) | 0.247 | 0.316 | 0.353 | 0.256 | 0.500 | 0.244 | 6.850 | 7.073 | 7.857 | 8.831 | 8.251 | 9.148 | 10.071 | 3.00 | within |
| GET /v1/image-collections/175/images (first page) | 0.465 | 0.582 | 0.629 | 0.473 | 0.850 | 0.377 | 115.900 | 112.755 | 123.503 | 132.061 | 114.629 | 125.430 | 133.761 | 3.00 | over |
| GET /v1/image-collections/175/images (deep page, depth 10) | 0.315 | 0.381 | 0.417 | 0.318 | 0.650 | 0.332 | 109.900 | 108.000 | 113.248 | 119.922 | 109.689 | 114.954 | 121.488 | 3.00 | over |
| GET /v1/images?order=newest (first page) | 0.477 | 0.621 | 0.674 | 0.495 | 0.850 | 0.355 | 74.350 | 71.981 | 88.830 | 94.989 | 73.517 | 90.458 | 96.852 | 3.00 | over |
| GET /v1/images?order=newest (deep page, depth 10) | 0.284 | 0.348 | 0.394 | 0.289 | 0.650 | 0.361 | 60.950 | 60.189 | 62.268 | 66.348 | 61.533 | 64.059 | 67.869 | 3.00 | over |
| GET /v1/images?order=shuffle&seed=2026 (first page) | 0.469 | 0.541 | 0.572 | 0.474 | 0.800 | 0.326 | 32.700 | 32.596 | 34.461 | 38.114 | 33.943 | 35.943 | 39.724 | 4.00 | over |
| GET /v1/images?order=shuffle&seed=2026 (deep page, depth 10) | 0.242 | 0.306 | 0.337 | 0.250 | 0.550 | 0.300 | 10.650 | 10.640 | 11.919 | 13.929 | 11.816 | 13.196 | 15.433 | 3.00 | over |
| GET /v1/images?designer=128 | 0.458 | 0.603 | 0.656 | 0.475 | 0.800 | 0.325 | 29.750 | 28.602 | 36.183 | 37.291 | 30.115 | 38.046 | 39.161 | 3.00 | over |
| GET /v1/images?season_year=2005&season_term=cruise | 0.519 | 0.644 | 0.727 | 0.526 | 0.950 | 0.424 | 119.850 | 116.838 | 124.633 | 130.070 | 118.638 | 126.402 | 132.003 | 3.00 | over |
| GET /v1/images?category=haute_couture | 0.495 | 0.608 | 0.694 | 0.506 | 0.950 | 0.444 | 113.750 | 112.152 | 114.679 | 125.203 | 113.782 | 116.373 | 127.144 | 3.00 | over |
| GET /v1/images?gender=women | 0.488 | 0.694 | 0.769 | 0.511 | 0.900 | 0.389 | 75.600 | 72.003 | 91.289 | 98.845 | 73.582 | 93.247 | 100.851 | 3.00 | over |
| GET /v1/images?city=10 | 0.539 | 0.654 | 0.739 | 0.548 | 0.950 | 0.402 | 216.900 | 213.206 | 222.755 | 251.444 | 215.045 | 224.743 | 253.381 | 3.00 | over |
| GET /v1/images?kind=runway | 0.476 | 0.673 | 0.742 | 0.495 | 0.850 | 0.355 | 74.900 | 71.571 | 93.199 | 97.485 | 73.134 | 95.083 | 99.427 | 3.00 | over |
| GET /v1/images/batch (100 ids) | 0.694 | 0.865 | 0.912 | 0.713 | 1.050 | 0.337 | 41.650 | 40.757 | 45.427 | 55.034 | 42.576 | 47.516 | 56.954 | 2.00 | over |
| GET /v1/designers/{id} | 0.474 | 0.563 | 0.684 | 0.478 | 0.950 | 0.472 | 291.300 | 285.502 | 300.049 | 343.801 | 287.287 | 302.076 | 345.837 | 4.00 | over |
| GET /v1/collections/{id} | 0.321 | 0.430 | 0.440 | 0.341 | 0.700 | 0.359 | 6.100 | 6.429 | 7.317 | 8.790 | 7.538 | 8.575 | 10.128 | 4.99 | within |
| GET /v1/images/{id} | 0.198 | 0.249 | 0.272 | 0.201 | 0.450 | 0.249 | 5.900 | 5.797 | 7.498 | 7.985 | 7.061 | 8.739 | 9.441 | 2.00 | within |
| GET /v1/seasons | 0.326 | 0.396 | 0.432 | 0.334 | 0.600 | 0.266 | 39.600 | 39.377 | 40.290 | 42.102 | 40.548 | 41.700 | 43.424 | 2.00 | over |
| GET /v1/cities | 0.176 | 0.211 | 0.230 | 0.180 | 0.400 | 0.220 | 0.300 | 0.391 | 0.517 | 0.604 | 1.317 | 1.493 | 1.611 | 2.00 | within |
| GET /v1/renditions/{sha256} (thumbnail) | 0.376 | 0.465 | 0.573 | 0.384 | 0.800 | 0.416 | 0.900 | 0.872 | 1.027 | 1.253 | 3.002 | 3.474 | 3.828 | 1.00 | within |
| GET /v1/renditions/{sha256} (full) | 0.431 | 0.548 | 0.648 | 0.445 | 1.300 | 0.855 | 0.950 | 0.929 | 1.117 | 1.336 | 4.399 | 5.051 | 44.276 | 1.00 | within |
| GET /v1/renditions/{sha256} (If-None-Match, 304) | 0.094 | 0.113 | 0.121 | 0.094 | 0.250 | 0.156 | 0.900 | 0.897 | 1.024 | 1.110 | 1.882 | 2.072 | 2.216 | 1.00 | within |

## Baseline comparison

| Variant | Baseline CPU p95 (ms) | Working CPU p95 (ms) | CPU p95 change (ms) | Baseline CPU mean (ms) | Working CPU mean (ms) | Baseline process CPU/request (ms) | Working process CPU/request (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 0.476 | 0.498 | +0.022 | 0.412 | 0.439 | 0.750 | 0.750 |
| GET /v1/designers (deep page, depth 10) | 0.301 | 0.303 | +0.002 | 0.261 | 0.266 | 0.550 | 0.600 |
| GET /v1/designers?q=House (first page) | 0.500 | 0.497 | -0.003 | 0.439 | 0.447 | 0.750 | 0.750 |
| GET /v1/designers?q=House (deep page, depth 10) | 0.304 | 0.301 | -0.003 | 0.263 | 0.251 | 0.550 | 0.550 |
| GET /v1/collections (first page) | 0.601 | 0.698 | +0.097 | 0.480 | 0.520 | 0.800 | 0.850 |
| GET /v1/collections (deep page, depth 10) | 0.322 | 0.316 | -0.006 | 0.269 | 0.256 | 0.600 | 0.500 |
| GET /v1/image-collections/175/images (first page) | 0.502 | 0.582 | +0.080 | 0.437 | 0.473 | 0.850 | 0.850 |
| GET /v1/image-collections/175/images (deep page, depth 10) | 0.370 | 0.381 | +0.011 | 0.295 | 0.318 | 0.650 | 0.650 |
| GET /v1/images?order=newest (first page) | 0.544 | 0.621 | +0.077 | 0.468 | 0.495 | 0.800 | 0.850 |
| GET /v1/images?order=newest (deep page, depth 10) | 0.349 | 0.348 | -0.001 | 0.294 | 0.289 | 0.650 | 0.650 |
| GET /v1/images?order=shuffle&seed=2026 (first page) | 0.551 | 0.541 | -0.010 | 0.478 | 0.474 | 0.850 | 0.800 |
| GET /v1/images?order=shuffle&seed=2026 (deep page, depth 10) | 0.309 | 0.306 | -0.003 | 0.264 | 0.250 | 0.550 | 0.550 |
| GET /v1/images?designer=128 | 0.547 | 0.603 | +0.056 | 0.438 | 0.475 | 0.800 | 0.800 |
| GET /v1/images?season_year=2005&season_term=cruise | 0.602 | 0.644 | +0.042 | 0.506 | 0.526 | 0.900 | 0.950 |
| GET /v1/images?category=haute_couture | 0.640 | 0.608 | -0.032 | 0.522 | 0.506 | 0.900 | 0.950 |
| GET /v1/images?gender=women | 0.558 | 0.694 | +0.136 | 0.475 | 0.511 | 0.900 | 0.900 |
| GET /v1/images?city=10 | 0.616 | 0.654 | +0.038 | 0.542 | 0.548 | 0.950 | 0.950 |
| GET /v1/images?kind=runway | 0.522 | 0.673 | +0.151 | 0.461 | 0.495 | 0.800 | 0.850 |
| GET /v1/images/batch (100 ids) | 0.978 | 0.865 | -0.113 | 0.775 | 0.713 | 1.100 | 1.050 |
| GET /v1/designers/{id} | 0.641 | 0.563 | -0.078 | 0.508 | 0.478 | 1.000 | 0.950 |
| GET /v1/collections/{id} | 0.442 | 0.430 | -0.012 | 0.381 | 0.341 | 0.750 | 0.700 |
| GET /v1/images/{id} | 0.211 | 0.249 | +0.038 | 0.177 | 0.201 | 0.450 | 0.450 |
| GET /v1/seasons | 0.459 | 0.396 | -0.063 | 0.344 | 0.334 | 0.650 | 0.600 |
| GET /v1/cities | 0.230 | 0.211 | -0.019 | 0.199 | 0.180 | 0.400 | 0.400 |
| GET /v1/renditions/{sha256} (thumbnail) | 0.508 | 0.465 | -0.043 | 0.422 | 0.384 | 0.850 | 0.800 |
| GET /v1/renditions/{sha256} (full) | 0.831 | 0.548 | -0.283 | 0.683 | 0.445 | 1.350 | 1.300 |
| GET /v1/renditions/{sha256} (If-None-Match, 304) | 0.118 | 0.113 | -0.005 | 0.088 | 0.094 | 0.250 | 0.250 |

## Top Postgres statements

| Query | Calls | Total (ms) | Mean (ms) | Shared blocks hit | Shared blocks read |
| --- | --- | --- | --- | --- | --- |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ), page AS ( -- The page is driven by the surviving Collections in -- collection_newest_idx order, and each Collection's Image -- Collections and Images are read through -- image_image_collection_position_idx, so no Sort ever -- covers the whole Image table. SELECT c.id AS collection_id, c.season_year::smallint AS season_year, c.season_term AS season_term, images.image_collection_id, images.position, images.id FROM collection c CROSS JOIN LATERAL ( SELECT ic.id AS image_collection_id, i.position::integer AS position, i.id AS id FROM image_collection ic JOIN image i ON i.source_id = ic.source_id AND i.image_collection_ref = ic.ref WHERE ic.collection_id = ANY (ARRAY( SELECT s.from_id FROM survivors s WHERE s.id = c.id )) AND image_visible(i.id) AND EXISTS ( SELECT $15 FROM rendition r WHERE r.image_id = i.id AND r.kind = $16::rendition_kind ) AND EXISTS ( SELECT $17 FROM rendition r WHERE r.image_id = i.id AND r.kind = $18::rendition_kind ) AND ($7::text IS NULL OR ic.kind = $7::text::image_collection_kind) AND ($8::smallint IS NULL OR (c.season_year, c.season_term, c.id) < ($8::smallint, $9::text::season_term, $10::bigint) OR (ic.id, i.position, i.id) > ($11::bigint, $12::integer, $13::bigint)) ORDER BY ic.id, i.position, i.id LIMIT $14 ) images WHERE c.merged_into_id IS NULL AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $19 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($8::smallint IS NULL OR (c.season_year, c.season_term, c.id) <= ($8::smallint, $9::text::season_term, $10::bigint)) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC LIMIT $14 ) SELECT id AS "id!", position AS "position!", image_collection_id AS "image_collection_id!", collection_id AS "collection_id!", season_year AS "season_year!", season_term AS "season_term!: SeasonTerm" FROM page ORDER BY season_year DESC, season_term DESC, collection_id DESC, image_collection_id, position, id | 3380 | 273954.840 | 81.052 | 45116996 | 95 |
| WITH RECURSIVE page ( id, position, image_collection_id, image_collection_kind, collection_id, thumbnail_sha256, thumbnail_width, thumbnail_height, thumbnail_byte_size, thumbnail_content_type, full_sha256, full_width, full_height, full_byte_size, full_content_type ) AS ( SELECT i.id, i.position::integer, ic.id, ic.kind, ic.collection_id, rt.sha256, st.width::integer, st.height::integer, st.byte_size::bigint, st.content_type::text, rf.sha256, sf.width::integer, sf.height::integer, sf.byte_size::bigint, sf.content_type::text FROM image_collection ic JOIN image i ON i.source_id = ic.source_id AND i.image_collection_ref = ic.ref JOIN rendition rt ON rt.image_id = i.id AND rt.kind = $6::rendition_kind JOIN stored_object st ON st.sha256 = rt.sha256 JOIN rendition rf ON rf.image_id = i.id AND rf.kind = $7::rendition_kind JOIN stored_object sf ON sf.sha256 = rf.sha256 WHERE ($1::bigint IS NULL OR ic.id = $1::bigint) AND ($5::bigint[] IS NULL OR i.id = ANY($5)) AND image_visible(i.id) AND ($2::integer IS NULL OR (i.position, i.id) > ($2::integer, $3::bigint)) ORDER BY i.position, i.id LIMIT $4 ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c WHERE c.id IN (SELECT collection_id FROM page) UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, collection_id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ), designer_chain (from_id, id, name, merged_into_id) AS ( SELECT s.from_id, d.id, d.name::text, d.merged_into_id FROM survivors s JOIN collection c ON c.id = s.collection_id JOIN designer d ON d.id = c.designer_id UNION ALL SELECT ch.from_id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN designer_chain ch ON d.id = ch.merged_into_id ) SELECT p.id AS "id!", p.position AS "position!", p.image_collection_id AS "image_collection_id!", p.image_collection_kind AS "image_collection_kind!: ImageCollectionKind", c.id AS "collection_id!", dch.id AS "designer_id!", dch.name AS "designer_name!", c.season_year::smallint AS "season_year!", c.season_term AS "season_term!: SeasonTerm", c.category AS "category!: Category", c.gender AS "gender!: Gender", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", p.thumbnail_sha256 AS "thumbnail_sha256!", p.thumbnail_width AS "thumbnail_width!", p.thumbnail_height AS "thumbnail_height!", p.thumbnail_byte_size AS "thumbnail_byte_size!", p.thumbnail_content_type AS "thumbnail_content_type!", p.full_sha256 AS "full_sha256!", p.full_width AS "full_width!", p.full_height AS "full_height!", p.full_byte_size AS "full_byte_size!", p.full_content_type AS "full_content_type!" FROM page p JOIN survivors s ON s.from_id = p.collection_id JOIN collection c ON c.id = s.collection_id JOIN designer_chain dch ON dch.from_id = s.from_id AND dch.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = c.id LEFT JOIN city ct ON ct.id = cc.city_id ORDER BY p.position, p.id | 9352 | 190584.893 | 20.379 | 29299687 | 4203 |
| WITH RECURSIVE designers (id) AS ( SELECT $1::bigint UNION SELECT d.id FROM designer d JOIN designers ON d.merged_into_id = designers.id ), collections (id, merged_into_id) AS ( SELECT c.id, c.merged_into_id FROM collection c WHERE c.designer_id IN (SELECT id FROM designers) UNION SELECT c.id, c.merged_into_id FROM collection c JOIN collections ch ON c.id = ch.merged_into_id ) SELECT c.id AS "id!", c.season_year::smallint AS "season_year!", c.season_term AS "season_term!: SeasonTerm", c.category AS "category!: Category", c.gender AS "gender!: Gender", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", collection_cover(c.id) AS "cover_id?" FROM collections ch JOIN collection c ON c.id = ch.id AND c.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = c.id LEFT JOIN city ct ON ct.id = cc.city_id WHERE collection_visible(c.id) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC | 420 | 117442.078 | 279.624 | 15212556 | 0 |
| SELECT season_year AS "season_year!", season_term AS "season_term!: SeasonTerm" FROM season_visible ORDER BY season_year DESC, season_term DESC | 420 | 16558.010 | 39.424 | 2336459 | 3 |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ) SELECT i.id AS "id!", image_shuffle_key(i.id) AS "key!" FROM image i JOIN image_collection ic ON ic.source_id = i.source_id AND ic.ref = i.image_collection_ref JOIN survivors s ON s.from_id = ic.collection_id JOIN collection c ON c.id = s.id WHERE image_visible(i.id) AND EXISTS ( SELECT $13 FROM rendition r WHERE r.image_id = i.id AND r.kind = $14::rendition_kind ) AND EXISTS ( SELECT $15 FROM rendition r WHERE r.image_id = i.id AND r.kind = $16::rendition_kind ) AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $17 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($7::text IS NULL OR ic.kind = $7::text::image_collection_kind) AND ($8::bigint IS NULL OR (image_shuffle_key(i.id), i.id) > ($8::bigint, $9::bigint)) AND ($10::bigint IS NULL OR (image_shuffle_key(i.id), i.id) < ($10::bigint, $11::bigint)) ORDER BY image_shuffle_key(i.id), i.id LIMIT $12 | 860 | 8910.892 | 10.362 | 723200 | 72 |
| SELECT d.id AS "id!", d.name::text AS "name!", normalise_name(d.name) AS "normalised_name!", normalise_name(d.name) <-> normalise_name($1::text) AS "distance!", designer_cover(d.id) AS "cover_id?" FROM designer d WHERE d.merged_into_id IS NULL AND NOT EXISTS ( SELECT $6 FROM designer_hidden h WHERE h.designer_id = d.id ) AND ($2::real IS NULL OR normalise_name(d.name) <-> normalise_name($1::text) > $2 OR (normalise_name(d.name) <-> normalise_name($1::text) = $2 AND (normalise_name(d.name), d.id) > ($3::text, $4::bigint))) ORDER BY normalise_name(d.name) <-> normalise_name($1::text), normalise_name(d.name), d.id LIMIT $5 | 860 | 5947.801 | 6.916 | 306051 | 7 |
| SELECT d.id AS "id!", d.name::text AS "name!", normalise_name(d.name) AS "normalised_name!", designer_cover(d.id) AS "cover_id?" FROM designer d WHERE d.merged_into_id IS NULL AND NOT EXISTS ( SELECT $4 FROM designer_hidden h WHERE h.designer_id = d.id ) AND ($1::text IS NULL OR (normalise_name(d.name), d.id) > ($1, $2)) ORDER BY normalise_name(d.name), d.id LIMIT $3 | 860 | 4735.788 | 5.507 | 280028 | 12 |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), page (id, designer_id, season_year, season_term, category, gender) AS ( SELECT c.id, c.designer_id, c.season_year, c.season_term, c.category, c.gender FROM collection c WHERE c.merged_into_id IS NULL AND NOT EXISTS ( SELECT $11 FROM collection_hidden h WHERE h.collection_id = c.id ) AND designer_visible(c.designer_id) AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $12 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($7::smallint IS NULL OR (c.season_year, c.season_term, c.id) < ($7::smallint, $8::text::season_term, $9::bigint)) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC LIMIT $10 ), designer_chain (from_id, id, name, merged_into_id) AS ( SELECT d.id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN (SELECT DISTINCT designer_id FROM page) p ON p.designer_id = d.id UNION ALL SELECT ch.from_id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN designer_chain ch ON d.id = ch.merged_into_id ) SELECT p.id AS "id!", p.season_year::smallint AS "season_year!", p.season_term AS "season_term!: SeasonTerm", p.category AS "category!: Category", p.gender AS "gender!: Gender", ch.id AS "designer_id!", ch.name AS "designer_name!", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", collection_cover(p.id) AS "cover_id?" FROM page p JOIN designer_chain ch ON ch.from_id = p.designer_id AND ch.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = p.id LEFT JOIN city ct ON ct.id = cc.city_id ORDER BY p.season_year DESC, p.season_term DESC, p.id DESC | 860 | 1481.542 | 1.723 | 214701 | 4 |
| SELECT content_type::text AS "content_type!" FROM stored_object WHERE sha256 = $1::bytea::sha256_digest AND stored_object_visible($1::bytea::sha256_digest) | 1260 | 831.778 | 0.660 | 86940 | 0 |
| SELECT api_key_client($1::sha256_digest) AS "client_id" | 10200 | 545.056 | 0.053 | 10446 | 2 |

## Clock read cost

Measured with a loop of 1000000 `CLOCK_THREAD_CPUTIME_ID` reads.

| Measure | Value |
| --- | --- |
| One `CLOCK_THREAD_CPUTIME_ID` read | 0.813 µs |
| Clock reads per request | 9.86 |
| CPU Time added per request | 0.0080 ms |

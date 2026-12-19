# Runway Benchmark: Catalogue API

## Conditions

| Condition | Value |
| --- | --- |
| Commit | 3857e924039d1ab0b15739c27ff1bcd8f30d8437 |
| Baseline commit | ff4706158ba72d45d51d89165a054d5b97cef99f |
| Seeded at commit | 3857e924039d1ab0b15739c27ff1bcd8f30d8437 |
| Catalogue | seeded |
| Scale | 0.05 |
| Seed | 2026 |
| Designers | 435 |
| Collections | 1740 |
| Image Collections | 2800 |
| Images | 400000 |
| Renditions | 800000 |
| Stored objects | 800000 |
| Seeding time | 244.70 s |
| CPU model | Intel(R) Xeon(R) CPU           E5620  @ 2.40GHz |
| CPU count | 8 |
| CPU tick resolution | 10.000 ms (CLK_TCK = 100) |
| Note | A Ferro VM is shared with other Runs; wall time and CPU time can be affected by them. |

## Results

| Variant | CPU p50 (ms) | CPU p95 (ms) | CPU p99 (ms) | CPU mean (ms) | Process CPU/request (ms) | Unattributed CPU/request (ms) | Postgres CPU/request (ms) | DB p50 (ms) | DB p95 (ms) | DB p99 (ms) | Wall p50 (ms) | Wall p95 (ms) | Wall p99 (ms) | Statements/request | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 0.480 | 0.632 | 0.686 | 0.492 | 0.850 | 0.358 | 27.050 | 25.618 | 33.417 | 35.450 | 27.199 | 35.248 | 37.235 | 3.00 | over |
| GET /v1/designers (deep page, depth 10) | 0.231 | 0.256 | 0.272 | 0.234 | 0.550 | 0.316 | 6.050 | 6.113 | 6.415 | 6.593 | 7.258 | 7.590 | 7.754 | 3.00 | within |
| GET /v1/designers?q=House (first page) | 0.455 | 0.505 | 0.544 | 0.456 | 0.850 | 0.394 | 27.100 | 26.620 | 28.770 | 29.989 | 27.857 | 30.073 | 31.128 | 3.00 | over |
| GET /v1/designers?q=House (deep page, depth 10) | 0.256 | 0.326 | 0.376 | 0.265 | 0.550 | 0.285 | 7.150 | 6.979 | 9.036 | 11.489 | 8.163 | 10.204 | 12.672 | 3.00 | within |
| GET /v1/collections (first page) | 0.464 | 0.528 | 0.616 | 0.468 | 0.800 | 0.332 | 18.950 | 18.869 | 20.332 | 20.805 | 20.197 | 21.732 | 22.410 | 3.00 | over |
| GET /v1/collections (deep page, depth 10) | 0.256 | 0.309 | 0.323 | 0.261 | 0.550 | 0.289 | 6.900 | 6.979 | 7.462 | 7.709 | 8.198 | 8.696 | 8.994 | 3.00 | within |
| GET /v1/image-collections/175/images (first page) | 0.451 | 0.566 | 0.615 | 0.462 | 0.850 | 0.388 | 116.900 | 112.068 | 131.415 | 143.899 | 113.772 | 135.339 | 145.699 | 3.00 | over |
| GET /v1/image-collections/175/images (deep page, depth 10) | 0.320 | 0.404 | 0.451 | 0.328 | 0.750 | 0.422 | 116.100 | 108.901 | 140.557 | 147.427 | 110.564 | 142.393 | 149.316 | 3.00 | over |
| GET /v1/images?order=newest (first page) | 0.474 | 0.541 | 0.565 | 0.479 | 0.850 | 0.371 | 73.600 | 71.909 | 75.432 | 78.171 | 73.297 | 76.844 | 79.695 | 3.00 | over |
| GET /v1/images?order=newest (deep page, depth 10) | 0.327 | 0.466 | 0.517 | 0.344 | 0.700 | 0.356 | 63.400 | 61.350 | 68.411 | 75.915 | 62.920 | 70.130 | 77.708 | 3.00 | over |
| GET /v1/images?order=shuffle&seed=2026 (first page) | 0.488 | 0.580 | 0.614 | 0.493 | 0.850 | 0.357 | 33.150 | 32.691 | 34.560 | 35.103 | 34.026 | 36.105 | 36.539 | 4.00 | over |
| GET /v1/images?order=shuffle&seed=2026 (deep page, depth 10) | 0.277 | 0.330 | 0.347 | 0.280 | 0.600 | 0.320 | 11.450 | 11.161 | 12.814 | 17.387 | 12.445 | 14.263 | 19.141 | 3.00 | over |
| GET /v1/images?designer=128 | 0.452 | 0.550 | 0.588 | 0.465 | 0.800 | 0.335 | 28.900 | 28.064 | 30.852 | 34.326 | 29.464 | 32.580 | 36.225 | 3.00 | over |
| GET /v1/images?season_year=2005&season_term=cruise | 0.520 | 0.607 | 0.707 | 0.525 | 0.900 | 0.375 | 121.050 | 116.923 | 123.052 | 129.352 | 118.633 | 124.871 | 131.173 | 3.00 | over |
| GET /v1/images?category=haute_couture | 0.549 | 0.668 | 0.789 | 0.559 | 1.000 | 0.441 | 119.050 | 113.855 | 130.444 | 140.348 | 115.492 | 132.471 | 142.397 | 3.00 | over |
| GET /v1/images?gender=women | 0.490 | 0.574 | 0.609 | 0.496 | 0.900 | 0.404 | 73.350 | 71.659 | 74.162 | 78.512 | 73.195 | 75.785 | 79.852 | 3.00 | over |
| GET /v1/images?city=10 | 0.573 | 0.684 | 0.745 | 0.583 | 1.050 | 0.467 | 221.400 | 213.429 | 231.411 | 272.233 | 215.360 | 233.822 | 274.149 | 3.00 | over |
| GET /v1/images?kind=runway | 0.494 | 0.587 | 0.632 | 0.500 | 0.850 | 0.350 | 73.950 | 72.300 | 75.221 | 77.672 | 73.782 | 76.739 | 79.382 | 3.00 | over |
| GET /v1/images/batch (100 ids) | 0.715 | 1.121 | 1.191 | 0.784 | 1.100 | 0.316 | 44.500 | 41.415 | 55.481 | 59.151 | 43.245 | 57.969 | 61.745 | 2.00 | over |
| GET /v1/designers/{id} | 0.490 | 0.570 | 0.650 | 0.497 | 1.000 | 0.503 | 296.300 | 287.532 | 328.013 | 426.654 | 289.484 | 329.857 | 428.540 | 4.00 | over |
| GET /v1/collections/{id} | 0.318 | 0.354 | 0.420 | 0.323 | 0.650 | 0.327 | 6.150 | 6.408 | 7.047 | 7.732 | 7.544 | 8.359 | 9.022 | 4.99 | within |
| GET /v1/images/{id} | 0.236 | 0.346 | 0.398 | 0.250 | 0.550 | 0.300 | 7.350 | 7.138 | 9.806 | 10.918 | 8.629 | 11.578 | 12.985 | 2.00 | within |
| GET /v1/seasons | 0.347 | 0.422 | 0.492 | 0.357 | 0.650 | 0.293 | 39.950 | 38.930 | 41.132 | 46.757 | 40.248 | 42.393 | 48.264 | 2.00 | over |
| GET /v1/cities | 0.185 | 0.209 | 0.220 | 0.188 | 0.400 | 0.212 | 0.350 | 0.438 | 0.556 | 0.631 | 1.431 | 1.637 | 1.731 | 2.00 | within |
| GET /v1/renditions/{sha256} (thumbnail) | 0.392 | 0.464 | 0.506 | 0.403 | 0.800 | 0.397 | 1.000 | 0.923 | 1.123 | 1.277 | 2.995 | 3.369 | 3.544 | 1.00 | within |
| GET /v1/renditions/{sha256} (full) | 0.652 | 0.810 | 0.869 | 0.668 | 1.350 | 0.682 | 0.950 | 0.942 | 1.170 | 1.457 | 4.404 | 5.095 | 5.452 | 1.00 | within |
| GET /v1/renditions/{sha256} (If-None-Match, 304) | 0.090 | 0.119 | 0.132 | 0.093 | 0.300 | 0.207 | 0.950 | 0.870 | 1.005 | 1.288 | 1.908 | 2.139 | 2.445 | 1.00 | within |

## Baseline comparison

| Variant | Baseline CPU p95 (ms) | Working CPU p95 (ms) | CPU p95 change (ms) | Baseline CPU mean (ms) | Working CPU mean (ms) | Baseline process CPU/request (ms) | Working process CPU/request (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 0.663 | 0.632 | -0.031 | 0.576 | 0.492 | 1.000 | 0.850 |
| GET /v1/designers (deep page, depth 10) | 0.438 | 0.256 | -0.182 | 0.379 | 0.234 | 0.750 | 0.550 |
| GET /v1/designers?q=House (first page) | 0.686 | 0.505 | -0.181 | 0.611 | 0.456 | 1.100 | 0.850 |
| GET /v1/designers?q=House (deep page, depth 10) | 0.497 | 0.326 | -0.171 | 0.414 | 0.265 | 0.900 | 0.550 |
| GET /v1/collections (first page) | 0.711 | 0.528 | -0.183 | 0.616 | 0.468 | 1.100 | 0.800 |
| GET /v1/collections (deep page, depth 10) | 0.456 | 0.309 | -0.147 | 0.411 | 0.261 | 0.850 | 0.550 |
| GET /v1/image-collections/175/images (first page) | 0.645 | 0.566 | -0.079 | 0.571 | 0.462 | 1.050 | 0.850 |
| GET /v1/image-collections/175/images (deep page, depth 10) | 0.554 | 0.404 | -0.150 | 0.466 | 0.328 | 1.000 | 0.750 |
| GET /v1/images?order=newest (first page) | 0.726 | 0.541 | -0.185 | 0.627 | 0.479 | 1.100 | 0.850 |
| GET /v1/images?order=newest (deep page, depth 10) | 0.548 | 0.466 | -0.082 | 0.463 | 0.344 | 1.000 | 0.700 |
| GET /v1/images?order=shuffle&seed=2026 (first page) | 0.805 | 0.580 | -0.225 | 0.701 | 0.493 | 1.300 | 0.850 |
| GET /v1/images?order=shuffle&seed=2026 (deep page, depth 10) | 0.587 | 0.330 | -0.257 | 0.468 | 0.280 | 0.950 | 0.600 |
| GET /v1/images?designer=128 | 0.812 | 0.550 | -0.262 | 0.638 | 0.465 | 1.150 | 0.800 |
| GET /v1/images?season_year=2005&season_term=cruise | 0.882 | 0.607 | -0.275 | 0.713 | 0.525 | 1.250 | 0.900 |
| GET /v1/images?category=haute_couture | 0.853 | 0.668 | -0.185 | 0.696 | 0.559 | 1.250 | 1.000 |
| GET /v1/images?gender=women | 0.858 | 0.574 | -0.284 | 0.671 | 0.496 | 1.150 | 0.900 |
| GET /v1/images?city=10 | 0.874 | 0.684 | -0.190 | 0.717 | 0.583 | 1.250 | 1.050 |
| GET /v1/images?kind=runway | 0.848 | 0.587 | -0.261 | 0.686 | 0.500 | 1.200 | 0.850 |
| GET /v1/images/batch (100 ids) | 1.272 | 1.121 | -0.151 | 0.928 | 0.784 | 1.350 | 1.100 |
| GET /v1/designers/{id} | 0.936 | 0.570 | -0.366 | 0.751 | 0.497 | 1.450 | 1.000 |
| GET /v1/collections/{id} | 0.705 | 0.354 | -0.351 | 0.594 | 0.323 | 1.200 | 0.650 |
| GET /v1/images/{id} | 0.426 | 0.346 | -0.080 | 0.318 | 0.250 | 0.750 | 0.550 |
| GET /v1/seasons | 0.578 | 0.422 | -0.156 | 0.448 | 0.357 | 0.800 | 0.650 |
| GET /v1/cities | 0.311 | 0.209 | -0.102 | 0.280 | 0.188 | 0.600 | 0.400 |
| GET /v1/renditions/{sha256} (thumbnail) | 0.571 | 0.464 | -0.107 | 0.469 | 0.403 | 0.850 | 0.800 |
| GET /v1/renditions/{sha256} (full) | 0.874 | 0.810 | -0.064 | 0.730 | 0.668 | 1.400 | 1.350 |
| GET /v1/renditions/{sha256} (If-None-Match, 304) | 0.135 | 0.119 | -0.016 | 0.113 | 0.093 | 0.300 | 0.300 |

## Top Postgres statements

| Query | Calls | Total (ms) | Mean (ms) | Shared blocks hit | Shared blocks read |
| --- | --- | --- | --- | --- | --- |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ), page AS ( -- The page is driven by the surviving Collections in -- collection_newest_idx order, and each Collection's Image -- Collections and Images are read through -- image_image_collection_position_idx, so no Sort ever -- covers the whole Image table. SELECT c.id AS collection_id, c.season_year::smallint AS season_year, c.season_term AS season_term, images.image_collection_id, images.position, images.id FROM collection c CROSS JOIN LATERAL ( SELECT ic.id AS image_collection_id, i.position::integer AS position, i.id AS id FROM image_collection ic JOIN image i ON i.source_id = ic.source_id AND i.image_collection_ref = ic.ref WHERE ic.collection_id = ANY (ARRAY( SELECT s.from_id FROM survivors s WHERE s.id = c.id )) AND image_visible(i.id) AND EXISTS ( SELECT $15 FROM rendition r WHERE r.image_id = i.id AND r.kind = $16::rendition_kind ) AND EXISTS ( SELECT $17 FROM rendition r WHERE r.image_id = i.id AND r.kind = $18::rendition_kind ) AND ($7::text IS NULL OR ic.kind = $7::text::image_collection_kind) AND ($8::smallint IS NULL OR (c.season_year, c.season_term, c.id) < ($8::smallint, $9::text::season_term, $10::bigint) OR (ic.id, i.position, i.id) > ($11::bigint, $12::integer, $13::bigint)) ORDER BY ic.id, i.position, i.id LIMIT $14 ) images WHERE c.merged_into_id IS NULL AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $19 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($8::smallint IS NULL OR (c.season_year, c.season_term, c.id) <= ($8::smallint, $9::text::season_term, $10::bigint)) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC LIMIT $14 ) SELECT id AS "id!", position AS "position!", image_collection_id AS "image_collection_id!", collection_id AS "collection_id!", season_year AS "season_year!", season_term AS "season_term!: SeasonTerm" FROM page ORDER BY season_year DESC, season_term DESC, collection_id DESC, image_collection_id, position, id | 3380 | 275200.847 | 81.420 | 45116998 | 101 |
| WITH RECURSIVE page ( id, position, image_collection_id, image_collection_kind, collection_id, thumbnail_sha256, thumbnail_width, thumbnail_height, thumbnail_byte_size, thumbnail_content_type, full_sha256, full_width, full_height, full_byte_size, full_content_type ) AS ( SELECT i.id, i.position::integer, ic.id, ic.kind, ic.collection_id, rt.sha256, st.width::integer, st.height::integer, st.byte_size::bigint, st.content_type::text, rf.sha256, sf.width::integer, sf.height::integer, sf.byte_size::bigint, sf.content_type::text FROM image_collection ic JOIN image i ON i.source_id = ic.source_id AND i.image_collection_ref = ic.ref JOIN rendition rt ON rt.image_id = i.id AND rt.kind = $6::rendition_kind JOIN stored_object st ON st.sha256 = rt.sha256 JOIN rendition rf ON rf.image_id = i.id AND rf.kind = $7::rendition_kind JOIN stored_object sf ON sf.sha256 = rf.sha256 WHERE ($1::bigint IS NULL OR ic.id = $1::bigint) AND ($5::bigint[] IS NULL OR i.id = ANY($5)) AND image_visible(i.id) AND ($2::integer IS NULL OR (i.position, i.id) > ($2::integer, $3::bigint)) ORDER BY i.position, i.id LIMIT $4 ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c WHERE c.id IN (SELECT collection_id FROM page) UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, collection_id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ), designer_chain (from_id, id, name, merged_into_id) AS ( SELECT s.from_id, d.id, d.name::text, d.merged_into_id FROM survivors s JOIN collection c ON c.id = s.collection_id JOIN designer d ON d.id = c.designer_id UNION ALL SELECT ch.from_id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN designer_chain ch ON d.id = ch.merged_into_id ) SELECT p.id AS "id!", p.position AS "position!", p.image_collection_id AS "image_collection_id!", p.image_collection_kind AS "image_collection_kind!: ImageCollectionKind", c.id AS "collection_id!", dch.id AS "designer_id!", dch.name AS "designer_name!", c.season_year::smallint AS "season_year!", c.season_term AS "season_term!: SeasonTerm", c.category AS "category!: Category", c.gender AS "gender!: Gender", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", p.thumbnail_sha256 AS "thumbnail_sha256!", p.thumbnail_width AS "thumbnail_width!", p.thumbnail_height AS "thumbnail_height!", p.thumbnail_byte_size AS "thumbnail_byte_size!", p.thumbnail_content_type AS "thumbnail_content_type!", p.full_sha256 AS "full_sha256!", p.full_width AS "full_width!", p.full_height AS "full_height!", p.full_byte_size AS "full_byte_size!", p.full_content_type AS "full_content_type!" FROM page p JOIN survivors s ON s.from_id = p.collection_id JOIN collection c ON c.id = s.collection_id JOIN designer_chain dch ON dch.from_id = s.from_id AND dch.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = c.id LEFT JOIN city ct ON ct.id = cc.city_id ORDER BY p.position, p.id | 9352 | 216657.259 | 23.167 | 29299155 | 5122 |
| WITH RECURSIVE designers (id) AS ( SELECT $1::bigint UNION SELECT d.id FROM designer d JOIN designers ON d.merged_into_id = designers.id ), collections (id, merged_into_id) AS ( SELECT c.id, c.merged_into_id FROM collection c WHERE c.designer_id IN (SELECT id FROM designers) UNION SELECT c.id, c.merged_into_id FROM collection c JOIN collections ch ON c.id = ch.merged_into_id ) SELECT c.id AS "id!", c.season_year::smallint AS "season_year!", c.season_term AS "season_term!: SeasonTerm", c.category AS "category!: Category", c.gender AS "gender!: Gender", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", collection_cover(c.id) AS "cover_id?" FROM collections ch JOIN collection c ON c.id = ch.id AND c.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = c.id LEFT JOIN city ct ON ct.id = cc.city_id WHERE collection_visible(c.id) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC | 420 | 117928.571 | 280.782 | 15212556 | 0 |
| SELECT season_year AS "season_year!", season_term AS "season_term!: SeasonTerm" FROM season_visible ORDER BY season_year DESC, season_term DESC | 420 | 16533.639 | 39.366 | 2336464 | 3 |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ) SELECT i.id AS "id!", image_shuffle_key(i.id) AS "key!" FROM image i JOIN image_collection ic ON ic.source_id = i.source_id AND ic.ref = i.image_collection_ref JOIN survivors s ON s.from_id = ic.collection_id JOIN collection c ON c.id = s.id WHERE image_visible(i.id) AND EXISTS ( SELECT $13 FROM rendition r WHERE r.image_id = i.id AND r.kind = $14::rendition_kind ) AND EXISTS ( SELECT $15 FROM rendition r WHERE r.image_id = i.id AND r.kind = $16::rendition_kind ) AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $17 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($7::text IS NULL OR ic.kind = $7::text::image_collection_kind) AND ($8::bigint IS NULL OR (image_shuffle_key(i.id), i.id) > ($8::bigint, $9::bigint)) AND ($10::bigint IS NULL OR (image_shuffle_key(i.id), i.id) < ($10::bigint, $11::bigint)) ORDER BY image_shuffle_key(i.id), i.id LIMIT $12 | 860 | 11958.361 | 13.905 | 723193 | 79 |
| SELECT d.id AS "id!", d.name::text AS "name!", normalise_name(d.name) AS "normalised_name!", normalise_name(d.name) <-> normalise_name($1::text) AS "distance!", designer_cover(d.id) AS "cover_id?" FROM designer d WHERE d.merged_into_id IS NULL AND NOT EXISTS ( SELECT $6 FROM designer_hidden h WHERE h.designer_id = d.id ) AND ($2::real IS NULL OR normalise_name(d.name) <-> normalise_name($1::text) > $2 OR (normalise_name(d.name) <-> normalise_name($1::text) = $2 AND (normalise_name(d.name), d.id) > ($3::text, $4::bigint))) ORDER BY normalise_name(d.name) <-> normalise_name($1::text), normalise_name(d.name), d.id LIMIT $5 | 860 | 6033.163 | 7.015 | 304110 | 6 |
| SELECT d.id AS "id!", d.name::text AS "name!", normalise_name(d.name) AS "normalised_name!", designer_cover(d.id) AS "cover_id?" FROM designer d WHERE d.merged_into_id IS NULL AND NOT EXISTS ( SELECT $4 FROM designer_hidden h WHERE h.designer_id = d.id ) AND ($1::text IS NULL OR (normalise_name(d.name), d.id) > ($1, $2)) ORDER BY normalise_name(d.name), d.id LIMIT $3 | 860 | 4973.723 | 5.783 | 280140 | 12 |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), page (id, designer_id, season_year, season_term, category, gender) AS ( SELECT c.id, c.designer_id, c.season_year, c.season_term, c.category, c.gender FROM collection c WHERE c.merged_into_id IS NULL AND NOT EXISTS ( SELECT $11 FROM collection_hidden h WHERE h.collection_id = c.id ) AND designer_visible(c.designer_id) AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $12 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($7::smallint IS NULL OR (c.season_year, c.season_term, c.id) < ($7::smallint, $8::text::season_term, $9::bigint)) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC LIMIT $10 ), designer_chain (from_id, id, name, merged_into_id) AS ( SELECT d.id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN (SELECT DISTINCT designer_id FROM page) p ON p.designer_id = d.id UNION ALL SELECT ch.from_id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN designer_chain ch ON d.id = ch.merged_into_id ) SELECT p.id AS "id!", p.season_year::smallint AS "season_year!", p.season_term AS "season_term!: SeasonTerm", p.category AS "category!: Category", p.gender AS "gender!: Gender", ch.id AS "designer_id!", ch.name AS "designer_name!", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", collection_cover(p.id) AS "cover_id?" FROM page p JOIN designer_chain ch ON ch.from_id = p.designer_id AND ch.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = p.id LEFT JOIN city ct ON ct.id = cc.city_id ORDER BY p.season_year DESC, p.season_term DESC, p.id DESC | 860 | 1465.716 | 1.704 | 214707 | 4 |
| SELECT content_type::text AS "content_type!" FROM stored_object WHERE sha256 = $1::bytea::sha256_digest AND stored_object_visible($1::bytea::sha256_digest) | 1260 | 874.724 | 0.694 | 86939 | 1 |
| SELECT api_key_client($1::sha256_digest) AS "client_id" | 10200 | 616.198 | 0.060 | 10673 | 2 |

## Clock read cost

Measured with a loop of 1000000 `CLOCK_THREAD_CPUTIME_ID` reads.

| Measure | Value |
| --- | --- |
| One `CLOCK_THREAD_CPUTIME_ID` read | 0.906 µs |
| Clock reads per request | 9.71 |
| CPU Time added per request | 0.0088 ms |

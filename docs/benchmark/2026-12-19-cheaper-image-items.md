# Runway Benchmark: Catalogue API

## Conditions

| Condition | Value |
| --- | --- |
| Commit | fcfc37832cc96a71e08550eb4679fa5ed9c87e47 |
| Baseline commit | 2fa899b4cd15d0b7498e9c3f01a454f72e269499 |
| Seeded at commit | fcfc37832cc96a71e08550eb4679fa5ed9c87e47 |
| Catalogue | seeded |
| Scale | 0.05 |
| Seed | 2026 |
| Designers | 435 |
| Collections | 1740 |
| Image Collections | 2800 |
| Images | 400000 |
| Renditions | 800000 |
| Stored objects | 800000 |
| Seeding time | 269.67 s |
| CPU model | Intel(R) Xeon(R) CPU           E5620  @ 2.40GHz |
| CPU count | 8 |
| CPU tick resolution | 10.000 ms (CLK_TCK = 100) |
| Note | A Ferro VM is shared with other Runs; wall time and CPU time can be affected by them. |

## Results

| Variant | CPU p50 (ms) | CPU p95 (ms) | CPU p99 (ms) | CPU mean (ms) | Process CPU/request (ms) | Unattributed CPU/request (ms) | Postgres CPU/request (ms) | DB p50 (ms) | DB p95 (ms) | DB p99 (ms) | Wall p50 (ms) | Wall p95 (ms) | Wall p99 (ms) | Statements/request | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 0.872 | 1.069 | 1.116 | 0.888 | 1.550 | 0.662 | 31.850 | 29.991 | 40.651 | 43.051 | 32.637 | 43.290 | 45.885 | 3.00 | over |
| GET /v1/designers (deep page, depth 10) | 0.518 | 0.643 | 0.678 | 0.521 | 1.100 | 0.579 | 8.650 | 8.215 | 12.001 | 12.410 | 10.462 | 14.274 | 15.066 | 3.00 | over |
| GET /v1/designers?q=House (first page) | 0.823 | 1.047 | 1.143 | 0.818 | 1.450 | 0.632 | 32.100 | 31.576 | 39.168 | 44.359 | 34.138 | 41.847 | 47.190 | 3.00 | over |
| GET /v1/designers?q=House (deep page, depth 10) | 0.536 | 0.710 | 0.781 | 0.552 | 1.150 | 0.598 | 8.950 | 8.480 | 11.700 | 12.503 | 10.873 | 14.420 | 15.039 | 3.00 | over |
| GET /v1/collections (first page) | 0.849 | 1.113 | 1.165 | 0.880 | 1.500 | 0.620 | 23.250 | 22.133 | 31.754 | 34.056 | 24.757 | 34.556 | 37.106 | 3.00 | over |
| GET /v1/collections (deep page, depth 10) | 0.572 | 0.708 | 0.741 | 0.581 | 1.150 | 0.569 | 9.050 | 8.867 | 12.353 | 13.051 | 11.379 | 14.751 | 15.450 | 3.00 | over |
| GET /v1/image-collections/175/images (first page) | 0.667 | 0.819 | 0.954 | 0.693 | 1.350 | 0.657 | 123.600 | 121.745 | 134.347 | 138.653 | 124.234 | 136.946 | 141.816 | 3.00 | over |
| GET /v1/image-collections/175/images (deep page, depth 10) | 0.559 | 0.671 | 0.695 | 0.574 | 1.250 | 0.676 | 126.600 | 121.243 | 148.226 | 160.223 | 123.835 | 150.589 | 162.464 | 3.00 | over |
| GET /v1/images?order=newest (first page) | 0.883 | 1.082 | 1.139 | 0.908 | 1.650 | 0.742 | 83.600 | 81.237 | 94.578 | 107.227 | 83.936 | 98.127 | 110.167 | 3.00 | over |
| GET /v1/images?order=newest (deep page, depth 10) | 0.643 | 0.753 | 0.792 | 0.652 | 1.350 | 0.698 | 70.150 | 68.497 | 77.709 | 85.582 | 71.267 | 80.489 | 87.955 | 3.00 | over |
| GET /v1/images?order=shuffle&seed=2026 (first page) | 0.979 | 1.183 | 1.309 | 0.997 | 1.800 | 0.803 | 41.900 | 39.932 | 51.630 | 56.564 | 42.668 | 54.473 | 59.534 | 4.00 | over |
| GET /v1/images?order=shuffle&seed=2026 (deep page, depth 10) | 0.658 | 0.789 | 0.828 | 0.666 | 1.300 | 0.634 | 16.200 | 15.480 | 21.774 | 23.068 | 18.284 | 24.619 | 26.685 | 3.00 | over |
| GET /v1/images?designer=128 | 0.923 | 1.087 | 1.159 | 0.931 | 1.600 | 0.669 | 38.150 | 37.422 | 47.616 | 53.120 | 40.225 | 50.903 | 56.120 | 3.00 | over |
| GET /v1/images?season_year=2005&season_term=cruise | 0.885 | 1.113 | 1.138 | 0.914 | 1.600 | 0.686 | 131.300 | 128.029 | 144.141 | 156.101 | 130.668 | 146.849 | 158.721 | 3.00 | over |
| GET /v1/images?category=haute_couture | 0.851 | 1.048 | 1.089 | 0.874 | 1.550 | 0.676 | 127.850 | 126.097 | 138.511 | 155.804 | 128.853 | 141.105 | 158.761 | 3.00 | over |
| GET /v1/images?gender=women | 0.859 | 0.982 | 1.021 | 0.865 | 1.550 | 0.685 | 82.700 | 80.508 | 92.348 | 104.335 | 83.139 | 94.986 | 106.871 | 3.00 | over |
| GET /v1/images?city=10 | 0.884 | 1.029 | 1.068 | 0.891 | 1.550 | 0.659 | 246.150 | 240.488 | 283.455 | 299.489 | 243.063 | 286.093 | 302.390 | 3.00 | over |
| GET /v1/images?kind=runway | 0.808 | 1.008 | 1.105 | 0.814 | 1.450 | 0.636 | 83.300 | 80.531 | 99.636 | 112.037 | 82.998 | 102.226 | 115.012 | 3.00 | over |
| GET /v1/images/batch (100 ids) | 1.046 | 1.338 | 1.443 | 1.077 | 1.600 | 0.523 | 50.300 | 48.594 | 63.083 | 64.846 | 51.161 | 67.091 | 67.777 | 2.00 | over |
| GET /v1/designers/{id} | 0.724 | 0.873 | 1.010 | 0.738 | 1.500 | 0.762 | 316.400 | 310.561 | 342.748 | 391.737 | 313.269 | 345.237 | 396.896 | 4.00 | over |
| GET /v1/collections/{id} | 0.696 | 0.826 | 0.879 | 0.704 | 1.450 | 0.746 | 8.750 | 8.344 | 11.494 | 12.290 | 10.953 | 13.964 | 14.645 | 4.99 | over |
| GET /v1/images/{id} | 0.332 | 0.415 | 0.481 | 0.337 | 0.750 | 0.413 | 6.450 | 6.006 | 9.189 | 9.531 | 7.929 | 10.927 | 11.372 | 2.00 | within |
| GET /v1/seasons | 0.567 | 0.690 | 0.736 | 0.586 | 1.100 | 0.514 | 48.600 | 45.771 | 62.373 | 69.920 | 48.054 | 64.487 | 72.174 | 2.00 | over |
| GET /v1/cities | 0.294 | 0.387 | 0.414 | 0.304 | 0.650 | 0.346 | 0.600 | 0.524 | 0.679 | 0.786 | 1.900 | 2.210 | 3.083 | 2.00 | within |
| GET /v1/renditions/{sha256} (thumbnail) | 0.609 | 0.833 | 0.990 | 0.626 | 1.050 | 0.424 | 1.350 | 1.225 | 1.834 | 2.042 | 4.353 | 5.483 | 6.172 | 1.00 | within |
| GET /v1/renditions/{sha256} (full) | 1.012 | 1.193 | 1.264 | 1.032 | 1.850 | 0.818 | 1.350 | 1.268 | 1.774 | 1.884 | 6.184 | 7.092 | 7.452 | 1.00 | over |
| GET /v1/renditions/{sha256} (If-None-Match, 304) | 0.133 | 0.203 | 0.243 | 0.142 | 0.400 | 0.258 | 1.300 | 1.089 | 1.633 | 1.892 | 2.320 | 3.187 | 3.888 | 1.00 | within |

## Baseline comparison

| Variant | Baseline CPU p95 (ms) | Working CPU p95 (ms) | CPU p95 change (ms) | Baseline CPU mean (ms) | Working CPU mean (ms) | Baseline process CPU/request (ms) | Working process CPU/request (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 1.399 | 1.069 | -0.330 | 1.075 | 0.888 | 1.700 | 1.550 |
| GET /v1/designers (deep page, depth 10) | 0.691 | 0.643 | -0.048 | 0.537 | 0.521 | 1.050 | 1.100 |
| GET /v1/designers?q=House (first page) | 1.365 | 1.047 | -0.318 | 1.067 | 0.818 | 1.700 | 1.450 |
| GET /v1/designers?q=House (deep page, depth 10) | 0.758 | 0.710 | -0.048 | 0.607 | 0.552 | 1.250 | 1.150 |
| GET /v1/collections (first page) | 1.424 | 1.113 | -0.311 | 1.103 | 0.880 | 1.700 | 1.500 |
| GET /v1/collections (deep page, depth 10) | 0.698 | 0.708 | +0.010 | 0.567 | 0.581 | 1.150 | 1.150 |
| GET /v1/image-collections/175/images (first page) | 1.180 | 0.819 | -0.361 | 0.949 | 0.693 | 1.600 | 1.350 |
| GET /v1/image-collections/175/images (deep page, depth 10) | 0.675 | 0.671 | -0.004 | 0.559 | 0.574 | 1.150 | 1.250 |
| GET /v1/images?order=newest (first page) | 1.362 | 1.082 | -0.280 | 1.099 | 0.908 | 1.750 | 1.650 |
| GET /v1/images?order=newest (deep page, depth 10) | 0.763 | 0.753 | -0.010 | 0.666 | 0.652 | 1.250 | 1.350 |
| GET /v1/images?order=shuffle&seed=2026 (first page) | 1.432 | 1.183 | -0.249 | 1.154 | 0.997 | 1.850 | 1.800 |
| GET /v1/images?order=shuffle&seed=2026 (deep page, depth 10) | 0.768 | 0.789 | +0.021 | 0.623 | 0.666 | 1.250 | 1.300 |
| GET /v1/images?designer=128 | 1.376 | 1.087 | -0.289 | 1.092 | 0.931 | 1.800 | 1.600 |
| GET /v1/images?season_year=2005&season_term=cruise | 1.384 | 1.113 | -0.271 | 1.110 | 0.914 | 1.850 | 1.600 |
| GET /v1/images?category=haute_couture | 1.437 | 1.048 | -0.389 | 1.151 | 0.874 | 1.850 | 1.550 |
| GET /v1/images?gender=women | 1.351 | 0.982 | -0.369 | 1.097 | 0.865 | 1.800 | 1.550 |
| GET /v1/images?city=10 | 1.334 | 1.029 | -0.305 | 1.077 | 0.891 | 1.700 | 1.550 |
| GET /v1/images?kind=runway | 1.341 | 1.008 | -0.333 | 1.106 | 0.814 | 1.750 | 1.450 |
| GET /v1/images/batch (100 ids) | 2.525 | 1.338 | -1.187 | 1.929 | 1.077 | 2.450 | 1.600 |
| GET /v1/designers/{id} | 0.959 | 0.873 | -0.086 | 0.813 | 0.738 | 1.600 | 1.500 |
| GET /v1/collections/{id} | 0.861 | 0.826 | -0.035 | 0.731 | 0.704 | 1.500 | 1.450 |
| GET /v1/images/{id} | 0.485 | 0.415 | -0.070 | 0.405 | 0.337 | 0.850 | 0.750 |
| GET /v1/seasons | 0.715 | 0.690 | -0.025 | 0.599 | 0.586 | 1.100 | 1.100 |
| GET /v1/cities | 0.392 | 0.387 | -0.005 | 0.314 | 0.304 | 0.600 | 0.650 |
| GET /v1/renditions/{sha256} (thumbnail) | 0.788 | 0.833 | +0.045 | 0.622 | 0.626 | 1.100 | 1.050 |
| GET /v1/renditions/{sha256} (full) | 1.203 | 1.193 | -0.010 | 1.013 | 1.032 | 1.800 | 1.850 |
| GET /v1/renditions/{sha256} (If-None-Match, 304) | 0.176 | 0.203 | +0.027 | 0.148 | 0.142 | 0.350 | 0.400 |

## Top Postgres statements

| Query | Calls | Total (ms) | Mean (ms) | Shared blocks hit | Shared blocks read |
| --- | --- | --- | --- | --- | --- |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ), page AS ( -- The page is driven by the surviving Collections in -- collection_newest_idx order, and each Collection's Image -- Collections and Images are read through -- image_image_collection_position_idx, so no Sort ever -- covers the whole Image table. SELECT c.id AS collection_id, c.season_year::smallint AS season_year, c.season_term AS season_term, images.image_collection_id, images.position, images.id FROM collection c CROSS JOIN LATERAL ( SELECT ic.id AS image_collection_id, i.position::integer AS position, i.id AS id FROM image_collection ic JOIN image i ON i.source_id = ic.source_id AND i.image_collection_ref = ic.ref WHERE ic.collection_id = ANY (ARRAY( SELECT s.from_id FROM survivors s WHERE s.id = c.id )) AND image_visible(i.id) AND EXISTS ( SELECT $15 FROM rendition r WHERE r.image_id = i.id AND r.kind = $16::rendition_kind ) AND EXISTS ( SELECT $17 FROM rendition r WHERE r.image_id = i.id AND r.kind = $18::rendition_kind ) AND ($7::text IS NULL OR ic.kind = $7::text::image_collection_kind) AND ($8::smallint IS NULL OR (c.season_year, c.season_term, c.id) < ($8::smallint, $9::text::season_term, $10::bigint) OR (ic.id, i.position, i.id) > ($11::bigint, $12::integer, $13::bigint)) ORDER BY ic.id, i.position, i.id LIMIT $14 ) images WHERE c.merged_into_id IS NULL AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $19 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($8::smallint IS NULL OR (c.season_year, c.season_term, c.id) <= ($8::smallint, $9::text::season_term, $10::bigint)) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC LIMIT $14 ) SELECT id AS "id!", position AS "position!", image_collection_id AS "image_collection_id!", collection_id AS "collection_id!", season_year AS "season_year!", season_term AS "season_term!: SeasonTerm" FROM page ORDER BY season_year DESC, season_term DESC, collection_id DESC, image_collection_id, position, id | 3380 | 309235.707 | 91.490 | 45117059 | 82 |
| WITH RECURSIVE page ( id, position, image_collection_id, image_collection_kind, collection_id, thumbnail_sha256, thumbnail_width, thumbnail_height, thumbnail_byte_size, thumbnail_content_type, full_sha256, full_width, full_height, full_byte_size, full_content_type ) AS ( SELECT i.id, i.position::integer, ic.id, ic.kind, ic.collection_id, rt.sha256, st.width::integer, st.height::integer, st.byte_size::bigint, st.content_type::text, rf.sha256, sf.width::integer, sf.height::integer, sf.byte_size::bigint, sf.content_type::text FROM image_collection ic JOIN image i ON i.source_id = ic.source_id AND i.image_collection_ref = ic.ref JOIN rendition rt ON rt.image_id = i.id AND rt.kind = $6::rendition_kind JOIN stored_object st ON st.sha256 = rt.sha256 JOIN rendition rf ON rf.image_id = i.id AND rf.kind = $7::rendition_kind JOIN stored_object sf ON sf.sha256 = rf.sha256 WHERE ($1::bigint IS NULL OR ic.id = $1::bigint) AND ($5::bigint[] IS NULL OR i.id = ANY($5)) AND image_visible(i.id) AND ($2::integer IS NULL OR (i.position, i.id) > ($2::integer, $3::bigint)) ORDER BY i.position, i.id LIMIT $4 ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c WHERE c.id IN (SELECT collection_id FROM page) UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, collection_id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ), designer_chain (from_id, id, name, merged_into_id) AS ( SELECT s.from_id, d.id, d.name::text, d.merged_into_id FROM survivors s JOIN collection c ON c.id = s.collection_id JOIN designer d ON d.id = c.designer_id UNION ALL SELECT ch.from_id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN designer_chain ch ON d.id = ch.merged_into_id ) SELECT p.id AS "id!", p.position AS "position!", p.image_collection_id AS "image_collection_id!", p.image_collection_kind AS "image_collection_kind!: ImageCollectionKind", c.id AS "collection_id!", dch.id AS "designer_id!", dch.name AS "designer_name!", c.season_year::smallint AS "season_year!", c.season_term AS "season_term!: SeasonTerm", c.category AS "category!: Category", c.gender AS "gender!: Gender", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", p.thumbnail_sha256 AS "thumbnail_sha256!", p.thumbnail_width AS "thumbnail_width!", p.thumbnail_height AS "thumbnail_height!", p.thumbnail_byte_size AS "thumbnail_byte_size!", p.thumbnail_content_type AS "thumbnail_content_type!", p.full_sha256 AS "full_sha256!", p.full_width AS "full_width!", p.full_height AS "full_height!", p.full_byte_size AS "full_byte_size!", p.full_content_type AS "full_content_type!" FROM page p JOIN survivors s ON s.from_id = p.collection_id JOIN collection c ON c.id = s.collection_id JOIN designer_chain dch ON dch.from_id = s.from_id AND dch.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = c.id LEFT JOIN city ct ON ct.id = cc.city_id ORDER BY p.position, p.id | 9352 | 208994.717 | 22.348 | 29300957 | 3947 |
| WITH RECURSIVE designers (id) AS ( SELECT $1::bigint UNION SELECT d.id FROM designer d JOIN designers ON d.merged_into_id = designers.id ), collections (id, merged_into_id) AS ( SELECT c.id, c.merged_into_id FROM collection c WHERE c.designer_id IN (SELECT id FROM designers) UNION SELECT c.id, c.merged_into_id FROM collection c JOIN collections ch ON c.id = ch.merged_into_id ) SELECT c.id AS "id!", c.season_year::smallint AS "season_year!", c.season_term AS "season_term!: SeasonTerm", c.category AS "category!: Category", c.gender AS "gender!: Gender", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", collection_cover(c.id) AS "cover_id?" FROM collections ch JOIN collection c ON c.id = ch.id AND c.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = c.id LEFT JOIN city ct ON ct.id = cc.city_id WHERE collection_visible(c.id) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC | 420 | 128643.663 | 306.294 | 15212601 | 0 |
| SELECT season_year AS "season_year!", season_term AS "season_term!: SeasonTerm" FROM season_visible ORDER BY season_year DESC, season_term DESC | 420 | 19119.620 | 45.523 | 2336459 | 3 |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ) SELECT i.id AS "id!", image_shuffle_key(i.id) AS "key!" FROM image i JOIN image_collection ic ON ic.source_id = i.source_id AND ic.ref = i.image_collection_ref JOIN survivors s ON s.from_id = ic.collection_id JOIN collection c ON c.id = s.id WHERE image_visible(i.id) AND EXISTS ( SELECT $13 FROM rendition r WHERE r.image_id = i.id AND r.kind = $14::rendition_kind ) AND EXISTS ( SELECT $15 FROM rendition r WHERE r.image_id = i.id AND r.kind = $16::rendition_kind ) AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $17 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($7::text IS NULL OR ic.kind = $7::text::image_collection_kind) AND ($8::bigint IS NULL OR (image_shuffle_key(i.id), i.id) > ($8::bigint, $9::bigint)) AND ($10::bigint IS NULL OR (image_shuffle_key(i.id), i.id) < ($10::bigint, $11::bigint)) ORDER BY image_shuffle_key(i.id), i.id LIMIT $12 | 860 | 9572.749 | 11.131 | 723207 | 65 |
| SELECT d.id AS "id!", d.name::text AS "name!", normalise_name(d.name) AS "normalised_name!", normalise_name(d.name) <-> normalise_name($1::text) AS "distance!", designer_cover(d.id) AS "cover_id?" FROM designer d WHERE d.merged_into_id IS NULL AND NOT EXISTS ( SELECT $6 FROM designer_hidden h WHERE h.designer_id = d.id ) AND ($2::real IS NULL OR normalise_name(d.name) <-> normalise_name($1::text) > $2 OR (normalise_name(d.name) <-> normalise_name($1::text) = $2 AND (normalise_name(d.name), d.id) > ($3::text, $4::bigint))) ORDER BY normalise_name(d.name) <-> normalise_name($1::text), normalise_name(d.name), d.id LIMIT $5 | 860 | 7248.852 | 8.429 | 305630 | 7 |
| SELECT d.id AS "id!", d.name::text AS "name!", normalise_name(d.name) AS "normalised_name!", designer_cover(d.id) AS "cover_id?" FROM designer d WHERE d.merged_into_id IS NULL AND NOT EXISTS ( SELECT $4 FROM designer_hidden h WHERE h.designer_id = d.id ) AND ($1::text IS NULL OR (normalise_name(d.name), d.id) > ($1, $2)) ORDER BY normalise_name(d.name), d.id LIMIT $3 | 860 | 5891.002 | 6.850 | 280252 | 12 |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), page (id, designer_id, season_year, season_term, category, gender) AS ( SELECT c.id, c.designer_id, c.season_year, c.season_term, c.category, c.gender FROM collection c WHERE c.merged_into_id IS NULL AND NOT EXISTS ( SELECT $11 FROM collection_hidden h WHERE h.collection_id = c.id ) AND designer_visible(c.designer_id) AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $12 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($7::smallint IS NULL OR (c.season_year, c.season_term, c.id) < ($7::smallint, $8::text::season_term, $9::bigint)) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC LIMIT $10 ), designer_chain (from_id, id, name, merged_into_id) AS ( SELECT d.id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN (SELECT DISTINCT designer_id FROM page) p ON p.designer_id = d.id UNION ALL SELECT ch.from_id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN designer_chain ch ON d.id = ch.merged_into_id ) SELECT p.id AS "id!", p.season_year::smallint AS "season_year!", p.season_term AS "season_term!: SeasonTerm", p.category AS "category!: Category", p.gender AS "gender!: Gender", ch.id AS "designer_id!", ch.name AS "designer_name!", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", collection_cover(p.id) AS "cover_id?" FROM page p JOIN designer_chain ch ON ch.from_id = p.designer_id AND ch.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = p.id LEFT JOIN city ct ON ct.id = cc.city_id ORDER BY p.season_year DESC, p.season_term DESC, p.id DESC | 860 | 1700.511 | 1.977 | 214713 | 4 |
| SELECT content_type::text AS "content_type!" FROM stored_object WHERE sha256 = $1::bytea::sha256_digest AND stored_object_visible($1::bytea::sha256_digest) | 1260 | 1260.309 | 1.000 | 86940 | 0 |
| SELECT api_key_client($1::sha256_digest) AS "client_id" | 10200 | 880.468 | 0.086 | 11006 | 2 |

## Clock read cost

Measured with a loop of 1000000 `CLOCK_THREAD_CPUTIME_ID` reads.

| Measure | Value |
| --- | --- |
| One `CLOCK_THREAD_CPUTIME_ID` read | 1.023 µs |
| Clock reads per request | 15.27 |
| CPU Time added per request | 0.0156 ms |

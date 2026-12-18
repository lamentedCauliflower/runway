# Runway Benchmark: Catalogue API

## Conditions

| Condition | Value |
| --- | --- |
| Commit | dda3a62d469ed8d4cc410666780c3e03c80aff0a |
| Baseline commit | f8bcc132422f5476ab761bac9e0d780d904a4133 |
| Seeded at commit | dda3a62d469ed8d4cc410666780c3e03c80aff0a |
| Catalogue | seeded |
| Scale | 0.05 |
| Seed | 2026 |
| Designers | 435 |
| Collections | 1740 |
| Image Collections | 2800 |
| Images | 400000 |
| Renditions | 800000 |
| Stored objects | 800000 |
| Seeding time | 329.02 s |
| CPU model | Intel(R) Xeon(R) CPU           E5620  @ 2.40GHz |
| CPU count | 8 |
| CPU tick resolution | 10.000 ms (CLK_TCK = 100) |
| Note | A Ferro VM is shared with other Runs; wall time and CPU time can be affected by them. |

## Results

| Variant | CPU p50 (ms) | CPU p95 (ms) | CPU p99 (ms) | CPU mean (ms) | Process CPU/request (ms) | Unattributed CPU/request (ms) | Postgres CPU/request (ms) | DB p50 (ms) | DB p95 (ms) | DB p99 (ms) | Wall p50 (ms) | Wall p95 (ms) | Wall p99 (ms) | Statements/request | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 1.146 | 1.377 | 1.476 | 1.165 | 1.900 | 0.735 | 33.700 | 34.615 | 42.805 | 45.438 | 37.864 | 45.900 | 48.825 | 3.00 | over |
| GET /v1/designers (deep page, depth 10) | 0.568 | 0.738 | 0.787 | 0.568 | 1.150 | 0.582 | 8.850 | 9.188 | 12.412 | 13.009 | 11.552 | 15.397 | 16.108 | 3.00 | over |
| GET /v1/designers?q=House (first page) | 1.117 | 1.370 | 1.426 | 1.142 | 1.850 | 0.708 | 36.000 | 36.554 | 45.484 | 46.975 | 39.674 | 48.560 | 50.333 | 3.00 | over |
| GET /v1/designers?q=House (deep page, depth 10) | 0.591 | 0.786 | 0.843 | 0.597 | 1.200 | 0.603 | 10.100 | 10.727 | 13.516 | 14.042 | 13.214 | 16.661 | 17.307 | 3.00 | over |
| GET /v1/collections (first page) | 1.297 | 1.588 | 1.641 | 1.300 | 2.100 | 0.800 | 29.250 | 30.598 | 37.724 | 38.806 | 34.085 | 41.381 | 42.829 | 3.00 | over |
| GET /v1/collections (deep page, depth 10) | 0.501 | 0.693 | 0.774 | 0.524 | 1.050 | 0.526 | 8.500 | 8.260 | 12.077 | 13.478 | 10.457 | 14.224 | 16.994 | 3.00 | over |
| GET /v1/image-collections/175/images (first page) | 0.957 | 1.232 | 1.293 | 0.983 | 1.600 | 0.617 | 138.450 | 137.388 | 164.458 | 206.008 | 140.211 | 167.558 | 208.666 | 3.00 | over |
| GET /v1/image-collections/175/images (deep page, depth 10) | 0.618 | 0.773 | 0.839 | 0.632 | 1.350 | 0.718 | 138.850 | 138.953 | 158.522 | 171.989 | 141.453 | 161.919 | 174.578 | 3.00 | over |
| GET /v1/images?order=newest (first page) | 1.211 | 1.519 | 1.605 | 1.232 | 1.950 | 0.718 | 95.350 | 96.814 | 118.401 | 125.347 | 99.922 | 121.300 | 130.571 | 3.00 | over |
| GET /v1/images?order=newest (deep page, depth 10) | 0.672 | 0.842 | 0.946 | 0.681 | 1.400 | 0.719 | 80.500 | 82.686 | 97.443 | 104.793 | 85.455 | 101.000 | 107.571 | 3.00 | over |
| GET /v1/images?order=shuffle&seed=2026 (first page) | 1.240 | 1.506 | 1.575 | 1.262 | 2.100 | 0.838 | 45.950 | 46.156 | 58.554 | 61.058 | 49.344 | 61.886 | 64.332 | 4.00 | over |
| GET /v1/images?order=shuffle&seed=2026 (deep page, depth 10) | 0.620 | 0.812 | 0.862 | 0.627 | 1.300 | 0.673 | 15.750 | 16.358 | 19.693 | 20.990 | 18.961 | 22.868 | 23.325 | 3.00 | over |
| GET /v1/images?designer=128 | 1.155 | 1.427 | 1.532 | 1.168 | 1.850 | 0.682 | 38.450 | 39.345 | 49.093 | 53.574 | 42.721 | 52.548 | 56.998 | 3.00 | over |
| GET /v1/images?season_year=2005&season_term=cruise | 1.069 | 1.365 | 1.467 | 1.101 | 1.800 | 0.699 | 144.350 | 143.827 | 180.974 | 207.471 | 146.749 | 183.643 | 210.892 | 3.00 | over |
| GET /v1/images?category=haute_couture | 1.144 | 1.387 | 1.446 | 1.152 | 1.850 | 0.698 | 142.200 | 142.818 | 173.688 | 194.953 | 145.618 | 176.689 | 198.803 | 3.00 | over |
| GET /v1/images?gender=women | 1.123 | 1.377 | 1.437 | 1.136 | 1.800 | 0.664 | 91.200 | 92.453 | 114.372 | 124.237 | 95.388 | 117.797 | 127.220 | 3.00 | over |
| GET /v1/images?city=10 | 1.182 | 1.461 | 1.550 | 1.193 | 1.900 | 0.707 | 273.100 | 273.264 | 327.317 | 353.125 | 275.983 | 330.525 | 356.114 | 3.00 | over |
| GET /v1/images?kind=runway | 1.119 | 1.384 | 1.449 | 1.135 | 1.750 | 0.615 | 93.000 | 92.765 | 117.103 | 127.954 | 95.717 | 120.195 | 131.174 | 3.00 | over |
| GET /v1/images/batch (100 ids) | 1.856 | 2.604 | 2.781 | 1.951 | 2.450 | 0.499 | 52.600 | 54.164 | 66.298 | 71.590 | 57.429 | 70.580 | 75.410 | 2.00 | over |
| GET /v1/designers/{id} | 0.923 | 1.198 | 1.583 | 0.949 | 1.800 | 0.851 | 371.600 | 365.292 | 471.954 | 521.501 | 368.200 | 476.615 | 529.131 | 4.01 | over |
| GET /v1/collections/{id} | 1.075 | 1.391 | 1.656 | 1.075 | 2.100 | 1.025 | 14.100 | 14.951 | 24.923 | 55.104 | 19.727 | 32.676 | 59.937 | 5.00 | over |
| GET /v1/images/{id} | 0.578 | 0.713 | 0.826 | 0.607 | 1.250 | 0.643 | 10.450 | 11.668 | 18.899 | 26.963 | 15.866 | 23.938 | 34.037 | 2.00 | over |
| GET /v1/seasons | 0.730 | 0.856 | 1.016 | 0.729 | 1.300 | 0.571 | 60.000 | 64.943 | 92.232 | 110.779 | 68.959 | 95.932 | 121.088 | 2.00 | over |
| GET /v1/cities | 0.401 | 0.522 | 0.579 | 0.399 | 0.750 | 0.351 | 0.700 | 0.735 | 1.532 | 1.951 | 3.075 | 6.076 | 7.508 | 2.00 | within |
| GET /v1/renditions/{sha256} (thumbnail) | 1.022 | 1.427 | 1.742 | 1.032 | 1.700 | 0.668 | 1.900 | 2.003 | 4.366 | 5.324 | 8.067 | 14.487 | 17.296 | 1.00 | over |
| GET /v1/renditions/{sha256} (full) | 1.326 | 1.490 | 1.710 | 1.321 | 2.300 | 0.979 | 1.800 | 2.004 | 3.057 | 4.554 | 10.054 | 13.722 | 16.712 | 1.00 | over |
| GET /v1/renditions/{sha256} (If-None-Match, 304) | 0.234 | 0.329 | 0.421 | 0.240 | 0.600 | 0.360 | 1.650 | 2.007 | 3.075 | 4.173 | 4.918 | 7.620 | 8.819 | 1.00 | within |

## Baseline comparison

| Variant | Baseline CPU p95 (ms) | Working CPU p95 (ms) | CPU p95 change (ms) | Baseline CPU mean (ms) | Working CPU mean (ms) | Baseline process CPU/request (ms) | Working process CPU/request (ms) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| GET /v1/designers (first page) | 1.518 | 1.377 | -0.141 | 1.263 | 1.165 | 2.050 | 1.900 |
| GET /v1/designers (deep page, depth 10) | 0.901 | 0.738 | -0.163 | 0.671 | 0.568 | 1.300 | 1.150 |
| GET /v1/designers?q=House (first page) | 1.582 | 1.370 | -0.212 | 1.287 | 1.142 | 2.050 | 1.850 |
| GET /v1/designers?q=House (deep page, depth 10) | 0.847 | 0.786 | -0.061 | 0.668 | 0.597 | 1.300 | 1.200 |
| GET /v1/collections (first page) | 1.666 | 1.588 | -0.078 | 1.351 | 1.300 | 2.100 | 2.100 |
| GET /v1/collections (deep page, depth 10) | 0.878 | 0.693 | -0.185 | 0.645 | 0.524 | 1.250 | 1.050 |
| GET /v1/image-collections/175/images (first page) | 1.365 | 1.232 | -0.133 | 1.112 | 0.983 | 1.850 | 1.600 |
| GET /v1/image-collections/175/images (deep page, depth 10) | 0.833 | 0.773 | -0.060 | 0.702 | 0.632 | 1.400 | 1.350 |
| GET /v1/images?order=newest (first page) | 1.570 | 1.519 | -0.051 | 1.453 | 1.232 | 2.250 | 1.950 |
| GET /v1/images?order=newest (deep page, depth 10) | 0.955 | 0.842 | -0.113 | 0.790 | 0.681 | 1.500 | 1.400 |
| GET /v1/images?order=shuffle&seed=2026 (first page) | 1.693 | 1.506 | -0.187 | 1.415 | 1.262 | 2.300 | 2.100 |
| GET /v1/images?order=shuffle&seed=2026 (deep page, depth 10) | 0.920 | 0.812 | -0.108 | 0.716 | 0.627 | 1.400 | 1.300 |
| GET /v1/images?designer=128 | 1.513 | 1.427 | -0.086 | 1.145 | 1.168 | 1.800 | 1.850 |
| GET /v1/images?season_year=2005&season_term=cruise | 1.452 | 1.365 | -0.087 | 1.175 | 1.101 | 1.900 | 1.800 |
| GET /v1/images?category=haute_couture | 1.530 | 1.387 | -0.143 | 1.281 | 1.152 | 2.050 | 1.850 |
| GET /v1/images?gender=women | 1.579 | 1.377 | -0.202 | 1.299 | 1.136 | 2.100 | 1.800 |
| GET /v1/images?city=10 | 1.543 | 1.461 | -0.082 | 1.293 | 1.193 | 2.100 | 1.900 |
| GET /v1/images?kind=runway | 1.601 | 1.384 | -0.217 | 1.397 | 1.135 | 2.150 | 1.750 |
| GET /v1/images/batch (100 ids) | 2.848 | 2.604 | -0.244 | 2.170 | 1.951 | 2.750 | 2.450 |
| GET /v1/designers/{id} | 1.278 | 1.198 | -0.080 | 1.098 | 0.949 | 2.050 | 1.800 |
| GET /v1/collections/{id} | 1.411 | 1.391 | -0.020 | 1.105 | 1.075 | 2.150 | 2.100 |
| GET /v1/images/{id} | 0.822 | 0.713 | -0.109 | 0.669 | 0.607 | 1.450 | 1.250 |
| GET /v1/seasons | 0.944 | 0.856 | -0.088 | 0.872 | 0.729 | 1.500 | 1.300 |
| GET /v1/cities | 0.612 | 0.522 | -0.090 | 0.456 | 0.399 | 0.850 | 0.750 |
| GET /v1/renditions/{sha256} (thumbnail) | 1.416 | 1.427 | +0.011 | 1.204 | 1.032 | 1.900 | 1.700 |
| GET /v1/renditions/{sha256} (full) | 2.294 | 1.490 | -0.804 | 1.750 | 1.321 | 2.800 | 2.300 |
| GET /v1/renditions/{sha256} (If-None-Match, 304) | 0.339 | 0.329 | -0.010 | 0.252 | 0.240 | 0.600 | 0.600 |

## Top Postgres statements

| Query | Calls | Total (ms) | Mean (ms) | Shared blocks hit | Shared blocks read |
| --- | --- | --- | --- | --- | --- |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ), page AS ( -- The page is driven by the surviving Collections in -- collection_newest_idx order, and each Collection's Image -- Collections and Images are read through -- image_image_collection_position_idx, so no Sort ever -- covers the whole Image table. SELECT c.id AS collection_id, c.season_year::smallint AS season_year, c.season_term AS season_term, images.image_collection_id, images.position, images.id FROM collection c CROSS JOIN LATERAL ( SELECT ic.id AS image_collection_id, i.position::integer AS position, i.id AS id FROM image_collection ic JOIN image i ON i.source_id = ic.source_id AND i.image_collection_ref = ic.ref WHERE ic.collection_id = ANY (ARRAY( SELECT s.from_id FROM survivors s WHERE s.id = c.id )) AND image_visible(i.id) AND EXISTS ( SELECT $15 FROM rendition r WHERE r.image_id = i.id AND r.kind = $16::rendition_kind ) AND EXISTS ( SELECT $17 FROM rendition r WHERE r.image_id = i.id AND r.kind = $18::rendition_kind ) AND ($7::text IS NULL OR ic.kind = $7::text::image_collection_kind) AND ($8::smallint IS NULL OR (c.season_year, c.season_term, c.id) < ($8::smallint, $9::text::season_term, $10::bigint) OR (ic.id, i.position, i.id) > ($11::bigint, $12::integer, $13::bigint)) ORDER BY ic.id, i.position, i.id LIMIT $14 ) images WHERE c.merged_into_id IS NULL AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $19 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($8::smallint IS NULL OR (c.season_year, c.season_term, c.id) <= ($8::smallint, $9::text::season_term, $10::bigint)) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC LIMIT $14 ) SELECT id AS "id!", position AS "position!", image_collection_id AS "image_collection_id!", collection_id AS "collection_id!", season_year AS "season_year!", season_term AS "season_term!: SeasonTerm" FROM page ORDER BY season_year DESC, season_term DESC, collection_id DESC, image_collection_id, position, id | 3380 | 348420.254 | 103.083 | 45117051 | 48 |
| WITH RECURSIVE page ( id, position, image_collection_id, image_collection_kind, collection_id, thumbnail_sha256, thumbnail_width, thumbnail_height, thumbnail_byte_size, thumbnail_content_type, full_sha256, full_width, full_height, full_byte_size, full_content_type ) AS ( SELECT i.id, i.position::integer, ic.id, ic.kind, ic.collection_id, rt.sha256, st.width::integer, st.height::integer, st.byte_size::bigint, st.content_type::text, rf.sha256, sf.width::integer, sf.height::integer, sf.byte_size::bigint, sf.content_type::text FROM image_collection ic JOIN image i ON i.source_id = ic.source_id AND i.image_collection_ref = ic.ref JOIN rendition rt ON rt.image_id = i.id AND rt.kind = $6::rendition_kind JOIN stored_object st ON st.sha256 = rt.sha256 JOIN rendition rf ON rf.image_id = i.id AND rf.kind = $7::rendition_kind JOIN stored_object sf ON sf.sha256 = rf.sha256 WHERE ($1::bigint IS NULL OR ic.id = $1::bigint) AND ($5::bigint[] IS NULL OR i.id = ANY($5)) AND image_visible(i.id) AND ($2::integer IS NULL OR (i.position, i.id) > ($2::integer, $3::bigint)) ORDER BY i.position, i.id LIMIT $4 ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c WHERE c.id IN (SELECT collection_id FROM page) UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, collection_id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ), designer_chain (from_id, id, name, merged_into_id) AS ( SELECT s.from_id, d.id, d.name::text, d.merged_into_id FROM survivors s JOIN collection c ON c.id = s.collection_id JOIN designer d ON d.id = c.designer_id UNION ALL SELECT ch.from_id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN designer_chain ch ON d.id = ch.merged_into_id ) SELECT p.id AS "id!", p.position AS "position!", p.image_collection_id AS "image_collection_id!", p.image_collection_kind AS "image_collection_kind!: ImageCollectionKind", c.id AS "collection_id!", dch.id AS "designer_id!", dch.name AS "designer_name!", c.season_year::smallint AS "season_year!", c.season_term AS "season_term!: SeasonTerm", c.category AS "category!: Category", c.gender AS "gender!: Gender", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", p.thumbnail_sha256 AS "thumbnail_sha256!", p.thumbnail_width AS "thumbnail_width!", p.thumbnail_height AS "thumbnail_height!", p.thumbnail_byte_size AS "thumbnail_byte_size!", p.thumbnail_content_type AS "thumbnail_content_type!", p.full_sha256 AS "full_sha256!", p.full_width AS "full_width!", p.full_height AS "full_height!", p.full_byte_size AS "full_byte_size!", p.full_content_type AS "full_content_type!" FROM page p JOIN survivors s ON s.from_id = p.collection_id JOIN collection c ON c.id = s.collection_id JOIN designer_chain dch ON dch.from_id = s.from_id AND dch.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = c.id LEFT JOIN city ct ON ct.id = cc.city_id ORDER BY p.position, p.id | 9352 | 273555.379 | 29.251 | 29301783 | 2921 |
| WITH RECURSIVE designers (id) AS ( SELECT $1::bigint UNION SELECT d.id FROM designer d JOIN designers ON d.merged_into_id = designers.id ), collections (id, merged_into_id) AS ( SELECT c.id, c.merged_into_id FROM collection c WHERE c.designer_id IN (SELECT id FROM designers) UNION SELECT c.id, c.merged_into_id FROM collection c JOIN collections ch ON c.id = ch.merged_into_id ) SELECT c.id AS "id!", c.season_year::smallint AS "season_year!", c.season_term AS "season_term!: SeasonTerm", c.category AS "category!: Category", c.gender AS "gender!: Gender", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", collection_cover(c.id) AS "cover_id?" FROM collections ch JOIN collection c ON c.id = ch.id AND c.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = c.id LEFT JOIN city ct ON ct.id = cc.city_id WHERE collection_visible(c.id) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC | 420 | 154517.916 | 367.900 | 15212881 | 0 |
| SELECT season_year AS "season_year!", season_term AS "season_term!: SeasonTerm" FROM season_visible ORDER BY season_year DESC, season_term DESC | 420 | 27892.629 | 66.411 | 2336474 | 3 |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), collection_chain (from_id, id, merged_into_id) AS ( SELECT c.id, c.id, c.merged_into_id FROM collection c UNION ALL SELECT ch.from_id, c.id, c.merged_into_id FROM collection c JOIN collection_chain ch ON c.id = ch.merged_into_id ), survivors (from_id, id) AS ( SELECT from_id, id FROM collection_chain WHERE merged_into_id IS NULL ) SELECT i.id AS "id!", image_shuffle_key(i.id) AS "key!" FROM image i JOIN image_collection ic ON ic.source_id = i.source_id AND ic.ref = i.image_collection_ref JOIN survivors s ON s.from_id = ic.collection_id JOIN collection c ON c.id = s.id WHERE image_visible(i.id) AND EXISTS ( SELECT $13 FROM rendition r WHERE r.image_id = i.id AND r.kind = $14::rendition_kind ) AND EXISTS ( SELECT $15 FROM rendition r WHERE r.image_id = i.id AND r.kind = $16::rendition_kind ) AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $17 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($7::text IS NULL OR ic.kind = $7::text::image_collection_kind) AND ($8::bigint IS NULL OR (image_shuffle_key(i.id), i.id) > ($8::bigint, $9::bigint)) AND ($10::bigint IS NULL OR (image_shuffle_key(i.id), i.id) < ($10::bigint, $11::bigint)) ORDER BY image_shuffle_key(i.id), i.id LIMIT $12 | 860 | 12113.902 | 14.086 | 723396 | 51 |
| SELECT d.id AS "id!", d.name::text AS "name!", normalise_name(d.name) AS "normalised_name!", normalise_name(d.name) <-> normalise_name($1::text) AS "distance!", designer_cover(d.id) AS "cover_id?" FROM designer d WHERE d.merged_into_id IS NULL AND NOT EXISTS ( SELECT $6 FROM designer_hidden h WHERE h.designer_id = d.id ) AND ($2::real IS NULL OR normalise_name(d.name) <-> normalise_name($1::text) > $2 OR (normalise_name(d.name) <-> normalise_name($1::text) = $2 AND (normalise_name(d.name), d.id) > ($3::text, $4::bigint))) ORDER BY normalise_name(d.name) <-> normalise_name($1::text), normalise_name(d.name), d.id LIMIT $5 | 860 | 8066.943 | 9.380 | 309899 | 7 |
| SELECT d.id AS "id!", d.name::text AS "name!", normalise_name(d.name) AS "normalised_name!", designer_cover(d.id) AS "cover_id?" FROM designer d WHERE d.merged_into_id IS NULL AND NOT EXISTS ( SELECT $4 FROM designer_hidden h WHERE h.designer_id = d.id ) AND ($1::text IS NULL OR (normalise_name(d.name), d.id) > ($1, $2)) ORDER BY normalise_name(d.name), d.id LIMIT $3 | 860 | 6510.344 | 7.570 | 280253 | 11 |
| WITH RECURSIVE designer_up (id, merged_into_id) AS ( SELECT d.id, d.merged_into_id FROM designer d WHERE d.id = $1::bigint UNION ALL SELECT d.id, d.merged_into_id FROM designer d JOIN designer_up s ON d.id = s.merged_into_id ), designer_down (id) AS ( SELECT id FROM designer_up WHERE merged_into_id IS NULL UNION ALL SELECT d.id FROM designer d JOIN designer_down s ON d.merged_into_id = s.id ), page (id, designer_id, season_year, season_term, category, gender) AS ( SELECT c.id, c.designer_id, c.season_year, c.season_term, c.category, c.gender FROM collection c WHERE c.merged_into_id IS NULL AND NOT EXISTS ( SELECT $11 FROM collection_hidden h WHERE h.collection_id = c.id ) AND designer_visible(c.designer_id) AND ($1::bigint IS NULL OR c.designer_id IN (SELECT id FROM designer_down)) AND ($2::smallint IS NULL OR c.season_year = $2) AND ($3::text IS NULL OR c.season_term = $3::text::season_term) AND ($4::text IS NULL OR c.category = $4::text::category) AND ($5::text IS NULL OR c.gender = $5::text::gender) AND ($6::integer IS NULL OR EXISTS ( SELECT $12 FROM collection_city cc WHERE cc.collection_id = c.id AND cc.city_id = $6 )) AND ($7::smallint IS NULL OR (c.season_year, c.season_term, c.id) < ($7::smallint, $8::text::season_term, $9::bigint)) ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC LIMIT $10 ), designer_chain (from_id, id, name, merged_into_id) AS ( SELECT d.id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN (SELECT DISTINCT designer_id FROM page) p ON p.designer_id = d.id UNION ALL SELECT ch.from_id, d.id, d.name::text, d.merged_into_id FROM designer d JOIN designer_chain ch ON d.id = ch.merged_into_id ) SELECT p.id AS "id!", p.season_year::smallint AS "season_year!", p.season_term AS "season_term!: SeasonTerm", p.category AS "category!: Category", p.gender AS "gender!: Gender", ch.id AS "designer_id!", ch.name AS "designer_name!", ct.id AS "city_id?", ct.name::text AS "city_name", ct.country::text AS "city_country", collection_cover(p.id) AS "cover_id?" FROM page p JOIN designer_chain ch ON ch.from_id = p.designer_id AND ch.merged_into_id IS NULL LEFT JOIN collection_city cc ON cc.collection_id = p.id LEFT JOIN city ct ON ct.id = cc.city_id ORDER BY p.season_year DESC, p.season_term DESC, p.id DESC | 860 | 2271.670 | 2.641 | 214713 | 4 |
| SELECT content_type::text AS "content_type!" FROM stored_object WHERE sha256 = $1::bytea::sha256_digest AND stored_object_visible($1::bytea::sha256_digest) | 1260 | 1815.114 | 1.441 | 86940 | 0 |
| SELECT api_key_client($1::sha256_digest) AS "client_id" | 10200 | 1212.988 | 0.119 | 11384 | 2 |

## Clock read cost

Measured with a loop of 1000000 `CLOCK_THREAD_CPUTIME_ID` reads.

| Measure | Value |
| --- | --- |
| One `CLOCK_THREAD_CPUTIME_ID` read | 1.231 µs |
| Clock reads per request | 14.93 |
| CPU Time added per request | 0.0184 ms |

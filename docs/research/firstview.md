# firstVIEW: site structure for the Worker

Observed by fetching https://www.firstview.com on 2026-11-26. firstVIEW has no API, so everything here comes from its HTML and can change without notice.

## Scale

- firstVIEW says its archive holds "more than eight million photographs", with runway photography since 1989 (https://www.firstview.com/).
- Women's listing: 2,462 pages of 20 Image Collections, about 49,000 (`collection_results.php?s_g=Women&b=date&clear=1`). Men's listing: 334 pages, about 6,700 (`s_g=Men`).
- A full image is about 245 KB and firstVIEW's thumbnail about 77 KB (`Content-Length` of `/files/58096/9234467-6ac40651e6d08.jpg` and its `thumb_` version). Full images alone: about 2 TB for the whole archive.

## Listings (Discovery)

- `collection_results.php?page=P&filter_year=&filter_season=&s_t=&s_p=&s_g=Women&s_n=&l=`, P from 1; `s_g` is `Women` or `Men`. Sorted newest first: page 1 holds Spring / Summer 2027 and the last page Spring / Summer 1989.
- Each row: `<h3 class="collectTitle"><a href="collection_images.php?id=58160"><strong>080 Reborn</strong> - <span class="seasonX">Spring / Summer 2027</span> - <span class="gender">Women</span></a></h3>`. A row gives only the firstVIEW id, Designer name, Season and Gender.
- Filters, all as query parameters:
  - `filter_year`: 1989–2027.
  - `filter_season`: `2` Spring / Summer, `5` Prefall, `1` Fall / Winter, `3` Cruise.
  - `s_t` (type): `7` Runway Collection, `4` Runway Details, `11` Runway Atmosphere, `3` Backstage Beauty and Fashion, `8` Lookbook, `5` Bridal Collection.
  - `s_n` (category): `1` Ready-to-Wear, `2` Haute Couture, `3` Swim.
  - `s_p` (city): about 37 values as "Country - City", for example `1` France - Paris, `8` Italy - Milan, `15` England - London, `2` USA - New York, `18` Japan - Tokyo.
  - `l`: the Designer's initial letter.
- City appears on no page; the only way to learn it is to walk the listing filtered by `s_p`.

## An Image Collection page (Fetch)

- `collection_images.php?id=N&list=all` lists every Image on one page (394 for id 58096). Without `list=all` it shows 20.
- Header: `<span class="pageTitle">Chanel -  Ready-to-Wear - Runway Collection  - Women</span>`, `<span class="season">Spring / Summer 2027</span>`, `<span class="info">394 picture(s)</span>`. This page gives the Category and type, which the listing row does not.
- Each Image appears as a thumbnail `src="/files/58096/thumb_9234467-6ac40651e6d08.jpg"`. Its full image is the same path without `thumb_`: `/files/58096/9234467-6ac40651e6d08.jpg`. The number before the dash is firstVIEW's image id, and the order on the page is the Image's position. So the full image needs no request to the close-up page (`collection_image_closeup.php?of=0&collection=58096&image=9234467`).
- Image responses carry `ETag` and `Last-Modified`.

## Mapping to the catalogue

| firstVIEW | Catalogue |
| --- | --- |
| designer name | Designer (via a Source Link) |
| `collection_images.php?id=N` | Image Collection, Source Link id `N` |
| type Runway Collection / Runway Details / Runway Atmosphere / Backstage Beauty and Fashion / Lookbook | Image Collection kind runway / details / atmosphere / backstage / lookbook |
| type Bridal Collection | Category Bridal, kind runway |
| category Ready-to-Wear / Haute Couture / Swim | Category |
| Women / Men | Gender |
| year + Spring / Summer, Prefall, Fall / Winter, Cruise | Season |
| city filter `s_p` | City |
| image id + full image URL | Image, Source Link id and URL |

## Out of scope

Video (`collection_videos_designers.php`), street style (`streetstyle.php`) and logging in.

## robots.txt

`User-agent: *` / `Disallow: /`, with search engines allowed. The Operator has firstVIEW's permission to crawl; see ADR 0004.

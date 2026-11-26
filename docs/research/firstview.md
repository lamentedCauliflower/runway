# firstVIEW: site structure for the Worker

Observed by fetching https://www.firstview.com on 2026-11-26. firstVIEW has no API, so everything here comes from its HTML and can change without notice. Its counts grew by a few Image Collections while this note was written.

## Scale

- firstVIEW says its archive holds "more than eight million photographs" (https://www.firstview.com/).
- Its runway photography starts in 1989. The homepage does not say so; the listing does: `filter_year` runs 1989–2027, and the last Women's page holds Spring / Summer 1989.
- Women's listing: 49,249 Image Collections on 2,463 pages of 20 (`collection_results.php?s_g=Women&b=date&clear=1` reports `49249 results - 2463 page(s)`). Men's listing: 6,696 on 335 pages (`s_g=Men`). Together: about 56,000 Image Collections on 2,798 pages.
- A full image is about 245 KB and firstVIEW's thumbnail about 77 KB (`Content-Length` of `/files/58096/9234467-6ac40651e6d08.jpg` and its `thumb_` version). Full images alone: about 2 TB for the whole archive. Adding our own thumbnails, at about the size of firstVIEW's, brings it to about 2.5 TB.

## Listings (Discovery)

- `collection_results.php?page=P&filter_year=&filter_season=&s_t=&s_p=&s_g=Women&s_n=&l=`, with `s_g` either `Women` or `Men`. `P` runs from 0 to the page count minus 1: page 0 is the first page, so a walk that starts at 1 misses 20 rows. `<div id="cd_results">49249 results - 2463 page(s)</div>` gives the totals.
- Order: newest Season first, then Designer name A–Z within a Season. The last pages are less strict and mix 1989 to 1995: pages 2460–2462 hold Seasons from Spring / Summer 1989 to Fall / Winter 1995. A new Image Collection lands inside its Season's block, not on page 0. firstVIEW also adds Image Collections to old Seasons: id 54773 is Chloe, Fall / Winter 1995. Adding or removing a row shifts every row after it by one, so a walk can see a row twice or miss one.
- Each row is a title and an info paragraph:
  ```html
  <h3 class="collectTitle"><a href="collection_images.php?id=57820" title="57820"><strong>Andrea Lalanza</strong> - <span class="seasonX">Spring / Summer 2027</span> - <span class="gender">Women</span></a></h3>
  <p class="collecInfo"><span class="nature">Ready-to-Wear</span>, <span class="type">Bridal Collection</span>, <span class="place">Barcelona</span></p>
  ```
  A row gives seven fields: the firstVIEW id (`id`), the Designer name (`strong`), the Season (`seasonX`), the Gender (`gender`), the category (`nature`), the type (`type`) and the City (`place`).
- How complete rows are, from a sample of 6,280 rows (every 10th Women's page and every 5th Men's page):
  - Every row had the title's `strong`, `seasonX` and `gender` and the info's `nature`, `type` and `place`.
  - `place` was empty in 284 rows.
  - `nature` was empty in 15, all of them Bridal Collection. Across all 1,417 Women's Bridal Collection rows, `nature` is `Ready-to-Wear` in 1,245 and empty in 172.
  - Type `Street Style` appeared in 57 rows, though `s_t` has no value for it.
  - `seasonX` held only a year (` 2004`) in 27 rows, 21 of them Bridal Collection and 6 Runway Collection (Victoria's Secret ` 2011`, several Designers ` 2004`). Across all Women's Bridal Collection rows it is 184 of 1,417. The glossary's Season needs one of the four terms, so these rows have no Season yet: see Open questions.
- Filters, all as query parameters:
  - `filter_year`: 1989–2027.
  - `filter_season`: `2` Spring / Summer, `5` Prefall, `1` Fall / Winter, `3` Cruise.
  - `s_t` (type): `7` Runway Collection, `4` Runway Details, `11` Runway Atmosphere, `3` Backstage Beauty and Fashion, `8` Lookbook, `5` Bridal Collection.
  - `s_n` (category): `1` Ready-to-Wear, `2` Haute Couture, `3` Swim.
  - `s_p` (city): values from 1 to 54 with gaps, labelled "Country - City", for example `1` France - Paris, `8` Italy - Milan, `15` England - London, `2` USA - New York, `18` Japan - Tokyo. It filters by City; it is not where City comes from. A row's `place` is the city alone (`Paris`), and not every `place` has an `s_p` value (`Lima` has none).
  - `l`: the Designer's initial letter.
- Soft failure: a listing sometimes answers HTTP 200 with no count and no rows, `<div id="cd_results"> results - 0 page(s)</div>`. A listing that is really empty says `0 results - 0 page(s)` instead. This happened twice on 2026-11-26. Once, every page from about the 170th request of the sample, sent 4 at a time, answered this way. Once, ten filtered listings in a row did, sent about one a second. Every such page returned its rows when fetched again a minute later. The Worker treats such a page as a failure to retry with backoff, like a 429. It is not the end of a listing.

## Designers

- `alpha_list.php?type=designer&deslist=1&l=C` lists the Designers whose names start with `C` (610), each as `<a href="collection_designer.php?s_d=6266" …>Chanel</a>`. `s_d` is firstVIEW's Designer id. `l` runs from `A` to `Z`, and `l=A` also holds the names that start with a digit or a symbol. The 26 letters list 8,688 Designers.
- 21 names have two `s_d` each. `Chloe` is both 284 and 8068, and each has a Spring / Summer 2027 Image Collection.
- `collection_designer.php?s_d=N&page=P` lists one Designer's Image Collections of both Genders, 20 per page, `P` from 0. It takes the same filter parameters and shows the same rows as the listing. Chanel (`s_d=6266`) reports `285 results - 15 page(s)`: pages 0–14, with 5 rows on the last.
- No listing row and no Image Collection page carries `s_d`. Only these two pages do.

## Which walk Discovery takes

Discovery walks the Women's and Men's listings unfiltered, keyed by firstVIEW id. Their 2,798 pages give every Image Collection with all seven fields, so City needs no walk per `s_p` value and Category needs no Image Collection page. The Designer walk gives the same rows but costs about three times as many requests: 26 letter pages plus at least one page for each of 8,688 Designers. It is how to re-walk one Designer, or to learn `s_d`, which the catalogue does not need now.

New Image Collections land inside the listing, in any Season, so a later walk finds them only if it walks the whole listing. A walk that stops at the first page where every row is already known misses them.

## An Image Collection page (Fetch)

- `collection_images.php?id=N&list=all` lists every Image on one page (394 for id 58096). Without `list=all` it shows 20.
- Header: `<span class="pageTitle">Chanel -  Ready-to-Wear - Runway Collection  - Women</span>`, `<span class="season">Spring / Summer 2027</span>`, `<span class="info">394 picture(s)</span>`. The header repeats the listing row's Designer, category, type, Gender and Season, without City. Only this page gives the Image list, its order and the picture count.
- Each Image appears as a thumbnail `src="/files/58096/thumb_9234467-6ac40651e6d08.jpg"`. Its full image is the same path without `thumb_`: `/files/58096/9234467-6ac40651e6d08.jpg`. The number before the dash is firstVIEW's image id, and the order on the page is the Image's position. So the full image needs no request to the close-up page (`collection_image_closeup.php?of=0&collection=58096&image=9234467`).
- Image responses carry `ETag` and `Last-Modified`.

## Mapping to the catalogue

| firstVIEW (listing row unless stated) | Catalogue |
| --- | --- |
| Designer name (`strong`) | Designer (via a Source Link) |
| `collection_images.php?id=N` | Image Collection, Source Link id `N` |
| `type` Runway Collection / Runway Details / Runway Atmosphere / Backstage Beauty and Fashion / Lookbook | Image Collection kind runway / details / atmosphere / backstage / lookbook |
| `type` Bridal Collection | Category Bridal and kind runway, whatever `nature` says |
| `type` Street Style | none: out of scope, the row is skipped |
| `nature` Ready-to-Wear / Haute Couture / Swim, when `type` is not Bridal Collection | Category |
| `gender` Women / Men | Gender |
| `seasonX`: year + Spring / Summer, Prefall, Fall / Winter or Cruise | Season |
| `place`, when not empty | City; none when empty |
| image id + full image URL (Image Collection page) | Image, Source Link id and URL |

`type` decides Category before `nature` does. A Bridal Collection row says `nature` Ready-to-Wear or nothing, and its Category is Bridal either way. That keeps one Bridal presentation in one Collection, apart from the Designer's Ready-to-Wear Collection of the same Season.

## Open questions

- A `seasonX` with only a year (` 2004`) fits no Season in the glossary. The Operator decides how the catalogue holds it, on ferro/runway#13.

## Out of scope

Video (`collection_videos_designers.php`), street style (`streetstyle.php`, and listing rows of type Street Style) and logging in.

## robots.txt

`User-agent: *` / `Disallow: /`, with search engines allowed. The Operator has firstVIEW's permission to crawl; see ADR 0004.

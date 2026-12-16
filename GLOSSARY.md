# Runway

A catalogue of runway photography that fashion designers browse for inspiration, and the Workers that fill it from Sources such as firstVIEW. The catalogue does not depend on any one Source.

## Language

### Catalogue

**Designer**:
A fashion house or label that presents Collections, as named by a Source.
_Avoid_: brand, house, label (as the term)

**Collection**:
One Designer's presentation for one Season, Category and Gender. Those four make it unique; City is optional.
_Avoid_: show, line, firstVIEW "collection" (that is an Image Collection)

**Season**:
A year together with one of Spring / Summer, Prefall, Fall / Winter or Cruise, or the year alone when the Source gives no term. A year alone is a Season of its own, apart from that year's four.
_Avoid_: period, drop

**Category**:
The market a Collection belongs to: Ready-to-Wear, Haute Couture, Swim or Bridal.
_Avoid_: line, segment

**Gender**:
The Women's or Men's side a Collection is presented for.
_Avoid_: sex, department

**City**:
Where a Collection was presented, when a Source says so.
_Avoid_: location, place, fashion week

**Image Collection**:
One Source's set of Images of one Collection, of a single kind: runway, details, atmosphere, backstage or lookbook. A Collection can have several.
_Avoid_: gallery, album, set, shoot

**Image**:
One photograph in an Image Collection, at a position within it.
_Avoid_: photo, picture, look

**Rendition**:
One stored size of an Image: the full image, or the thumbnail we make from it.
_Avoid_: variant, size, version

**Cover**:
The visible Image that stands for a Collection or a Designer where they are listed: a Collection's first runway Image, or its first Image of any kind when it has no runway Image; a Designer's is that of its newest Collection that has one.
_Avoid_: thumbnail (that is a Rendition), hero, poster, key image

### Sources

**Source**:
A website or archive that Images and their metadata come from, such as firstVIEW.
_Avoid_: target, provider, site

**Source Link**:
The tie between a catalogue record and one Source, holding that Source's own id and URL for it. Designers and Collections can have several; Image Collections and Images have exactly one.
_Avoid_: external id, reference, mapping

**Merge**:
Folding one Designer or Collection into another that stands for the same thing. The merged record keeps its Source Links and points to the one it was merged into.
_Avoid_: dedupe, combine, alias

### Crawling

**Worker**:
The long-running process that crawls Sources and stores what it finds in the catalogue.
_Avoid_: scraper, bot, spider

**Discovery**:
The phase of a crawl that walks a Source's listings to learn which Image Collections exist and their metadata.
_Avoid_: indexing, listing scan

**Fetch**:
The phase of a crawl that downloads an Image Collection's Images and stores their Renditions.
_Avoid_: download job, scrape

**Crawl Order**:
The order in which Fetch takes Image Collections: oldest Season first, or random from a fixed seed.
_Avoid_: priority, sort

**Storage Budget**:
The most bytes of Renditions the catalogue may hold; unset means no limit.
_Avoid_: quota, cap, limit

**Heartbeat**:
A Worker's periodic report of its state, which shows that it is alive.
_Avoid_: ping, health check

### Serving

**Catalogue API**:
The HTTP API through which any UI reads the catalogue and its Renditions.
_Avoid_: public API, backend, REST API

**Client**:
An application that calls the Catalogue API under its own API key, such as the main frontend.
_Avoid_: app, consumer, tenant

**Hidden**:
Kept in the catalogue but withheld from the Catalogue API, together with everything under it. Only an Admin hides or unhides a record.
_Avoid_: deleted, takedown, unpublished, unlisted (an Image its Source no longer lists)

### Request cost

**CPU Time**:
The CPU time `runway-api`'s threads spend on one request while they work on it, user and system together. It excludes Postgres, which runs in its own processes.
_Avoid_: latency, response time, busy time, duration

**Database Time**:
The summed time of one request's statements to Postgres, as `runway-api` waits for them.
_Avoid_: query time, DB latency

**Benchmark**:
The repeatable run that sends a fixed set of requests to each Catalogue API endpoint over a synthetic catalogue and reports their CPU Time and Database Time.
_Avoid_: load test, perf test, profile

**Request Budget**:
The most CPU Time and Database Time a Catalogue API request may take in the Benchmark, at the 95th percentile.
_Avoid_: SLO, target, limit, ceiling

### Administration

**Admin**:
A person who signs in to the Admin Console.
_Avoid_: operator, moderator, superuser, user

**Admin Console**:
The HTML interface where Admins watch the Workers and administer the catalogue.
_Avoid_: dashboard, back office, admin panel

**Declared**:
Set by the Nix configuration of the host rather than in the Admin Console, and read-only there. Admins, Clients and API keys can be Declared.
_Avoid_: managed, provisioned, static

**Merge Candidate**:
Two Designers whose names are close enough that they may be one, waiting for an Admin to approve them as a Merge or reject them.
_Avoid_: duplicate, suggestion, match

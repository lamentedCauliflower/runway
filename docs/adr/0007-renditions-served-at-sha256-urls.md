# The Catalogue API serves Renditions at sha256 URLs, and the bucket stays private

Clients load a Rendition from the Catalogue API at a URL derived from its stored object's sha256. The URL needs no API key, so a plain `<img>` tag works. The bytes behind a sha256 never change, so the response is cached for a year as `immutable` (RFC 8246) and a CDN can sit in front. Once no visible Image uses an object, the API refuses it at once. Copies already in browser or CDN caches outlive that until they expire or a CDN is purged by hand; we accepted that trade for the caching.

## Considered Options

- Presigned S3 URLs: rejected. Each signing makes a new URL, which defeats every cache, and a URL lasts at most 7 days.
- A public bucket: rejected. It exposes every object, Hidden ones included, and ties Clients to the S3 host and its key layout.

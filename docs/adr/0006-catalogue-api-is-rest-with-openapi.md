# The Catalogue API is REST with an OpenAPI description, not GraphQL

The Catalogue API must serve any shape of UI, which is what GraphQL promises. We chose REST with JSON under `/v1` and an OpenAPI 3.1 description generated from the code. Each resource keeps its own URL, so HTTP caching and a CDN work. Any Client can generate a typed client in its own language from the description. And a public endpoint does not need the depth, breadth and cost limits that GraphQL needs to protect itself. Lists are paged by an opaque cursor, as in Pinterest's own API. Findings: [docs/research/api-and-admin.md](../research/api-and-admin.md).

## Considered Options

- GraphQL (`async-graphql`): rejected. It has no URL per object to cache, and a public GraphQL endpoint must analyse each query's cost to resist denial of service (https://graphql.org/learn/security/).

# The Admin Console is HTML rendered by the API, on its own port

The Admin Console is HTML that `runway-api` renders from templates, with htmx for partial updates, not a single-page app. The Ferro has backend Agents and no frontend Agent, and this needs no Node toolchain. It listens on its own port, so it can stay on a private network while the Catalogue API faces the internet. Every Admin action is also in a JSON admin API, and both call the same code, so a richer UI can replace the Console later without new backend work.

## Considered Options

- A single-page app (react-admin, Refine) on the admin API: rejected for now. It needs a frontend Agent and a Node build.
- A generic database tool (pgAdmin, Adminer): rejected. It edits rows, so it cannot perform a Merge with its cascade or show the Workers.

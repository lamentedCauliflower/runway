# Admin-set Worker settings live in Postgres and override the environment

An Admin can pause one Source's crawl and change the Storage Budget from the Admin Console, without a restart. Both are stored in Postgres, which the Worker already reads, and the Worker applies a change within seconds; work already in flight finishes. A pause survives a restart. A Storage Budget set there overrides `RUNWAY_STORAGE_BUDGET`, and once it is cleared the environment applies again. Every other setting is still read once at startup. Each Worker writes a Heartbeat to Postgres, so the Console can tell whether it is alive and what state it is in.

## Considered Options

- An HTTP control endpoint on the Worker: rejected. The API would need every Worker's address, and a setting would not survive a restart.

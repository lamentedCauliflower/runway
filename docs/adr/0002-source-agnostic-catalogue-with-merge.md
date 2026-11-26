# A catalogue that does not depend on any Source, with Merge from the start

More Sources will follow firstVIEW, and designers want "Chanel, Spring / Summer 2027, Ready-to-Wear, Women" whichever Source photographed it. So Designer and Collection are canonical records that any number of Sources attach to through Source Links. Image Collections and Images each come from exactly one Source. A new Source attaches to an existing Designer by exact normalised name and to an existing Collection by its identity (Designer, Season, Category, Gender).

Names drift ("Yves Saint Laurent" and "Saint Laurent") and fuzzy matching is not built yet, so the schema supports Merge from day one. A merged Designer or Collection is never deleted: it keeps its Source Links and points to the record it was merged into, so old references still resolve and a Source's re-crawl lands on the surviving record. Collections that become identical after a Designer Merge are merged the same way. There is no command that performs a Merge yet.

## Considered Options

- One record per Source (mirror each Source 1:1): rejected; the same Collection would appear once per Source, and joining them later means rewriting every reference.
- Deleting the merged record and rewriting references: rejected; it loses which Source named what and breaks idempotent re-crawls.

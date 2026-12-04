---
status: accepted
---

# Admins, Clients and API keys can be Declared in the Nix configuration

A host's access must be rebuilt from its configuration, so the NixOS module declares Admins, Clients and API keys, and `runway-api` reconciles them from a file at every start. The file is authoritative for what it declares: a Declared record missing from the database is created; a Declared Admin is enabled, and its password is replaced, and its sessions ended, when the one in its file no longer verifies; a Declared Admin who leaves the file is disabled, and a Declared key that leaves it is revoked. A Client that leaves the file stays registered, as nothing is deleted. An Admin or Client created in the Admin Console whose login or name is then declared becomes Declared. A revoked key is never revived: `runway-api` refuses to start while the file declares one. Secrets reach `runway-api` only as files, through systemd's `LoadCredential`, never through the Nix store. A Declared key is one the Operator generated in the format `runway-api` issues (32 random bytes as 43 characters of base64url; `runway-api generate-key` will print one; it is not built yet, as `runway-api` has only `create-admin`), and its sha256 identifies it, so keys need no names.

Declared records are read-only in the Admin Console. Records created in the Console live beside them. Reconciliation writes no audit entries, as the first Admin from the command line has none: the log always names an acting Admin, and the configuration's history records what was declared.

## Considered Options

- Configure access only in the Admin Console: rejected, a rebuilt host would need its Admins and keys set up again by hand.
- Only Declared records, no creation in the Console: rejected, an Admin still needs to register a Client or issue a key without a deploy.
- Audit entries by a system actor: rejected, it would break the log's rule that every entry names an acting Admin, for a record git already keeps.

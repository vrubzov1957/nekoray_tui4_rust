# ADR-0019: Versioned full configuration backup and destructive restore

Status: Accepted  
Date: 2026-09-08

## Context

The existing importer is intentionally additive: it accepts heterogeneous proxy sources, previews
repairs/duplicates/invalid entries and applies server changes against an optimistic group revision.
That contract is not sufficient for an application backup because it does not preserve stable group,
server and profile identities, profile selections, subscriptions, split rules or application settings.
Iteration 9 also exposed a JSON export shape that was useful diagnostically but did not carry enough
identity to restore the complete application state losslessly.

The handbook requires a separate versioned Rust JSON backup containing the configuration required for
restore while excluding runtime PIDs/journals/API tokens. The file contains proxy credentials, so its
storage and UX must treat it as secret-bearing data. A full restore replaces several SQLite tables and
the owner-only `config-v1.json`; those two resources cannot participate in one operating-system
transaction.

## Decision

1. Keep generic source import and full application restore as separate commands and API endpoints.
   Generic import stays preview/apply and additive. Full restore accepts only the explicit
   `nekotui.config` / `nekotui-rs-json-v1` schema version 1.
2. The backup preserves stable group/server/subscription/profile/rule identities, current group,
   profile selections, normalized server specs/canonical URIs and application settings. It excludes
   observed latency/speed/traffic/GeoIP, runtime journals, child PIDs and daemon/API authentication.
3. Restore is replacement, not merge. The runtime must be fully stopped, and the TUI presents an
   explicit destructive confirmation before applying it.
4. SQLite replacement of groups, subscriptions, servers, profiles, split rules and current app state
   occurs in one foreign-key-safe transaction after all cross-reference validation succeeds. Runtime
   journal/history tables are not part of this replacement.
5. `config-v1.json` keeps its existing owner-only atomic writer. The settings file is written before
   the SQLite transaction; if database restore fails, the previous settings are best-effort restored.
   There is deliberately no claim of cross-filesystem/SQLite atomicity. A rollback failure is surfaced
   as part of the public error rather than hidden.
6. Settings that differ from the running process are restored to disk but reported as
   `restart_required`; the current process is not partially reconfigured around a restored catalog.
7. Desktop export saves a unique owner-only JSON file (0600 on Unix) in Downloads when available,
   falling back to the private application data directory, and also attempts clipboard copy. Import
   accepts either complete clipboard JSON or a copied `.json` path/`file://` URL. The raw HTTP daemon
   restore body is bounded to 64 MiB and uses a dedicated 120-second client timeout.
8. The iteration-9 server-only JSON shape is not silently treated as a full backup because it lacks
   stable IDs and cannot restore profile selections losslessly. It may still be consumed through the
   ordinary compatibility importer where structurally applicable.

## Consequences

Full configuration backup now has explicit, versioned restore semantics rather than overloading the
high-throughput compatibility importer. Destructive replacement is predictable and profile/server
references remain stable. Large remote restores avoid unnecessary JSON-string re-escaping because the
backup document is sent as the request body directly.

The settings file and SQLite database still cannot commit atomically together; the compensating
settings rollback is the narrowest compatible solution without introducing a new storage architecture.
Native file-picker UI is also intentionally not introduced: copied file paths match the reference
workflow and avoid an additional desktop dependency in the Ratatui core.

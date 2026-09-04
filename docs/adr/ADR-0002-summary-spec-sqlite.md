# ADR-0002: ServerSummary/ServerSpec split and SQLite
Status: accepted
Date: 2026-09-03

## Decision
SQLite/rusqlite bundled, WAL/STRICT, one dedicated DbActor. Compact columns form `ServerSummary`; full normalized `ServerSpec` remains lazy JSON by ID. Structural changes carry group revisions.

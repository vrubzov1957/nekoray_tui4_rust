# ADR-0003: Local HTTP/JSON + SSE API
Status: accepted
Date: 2026-09-03

## Decision
Daemon transport is authenticated loopback HTTP/1.1 JSON for commands/snapshots plus SSE for replayable deltas. Status never contains the server catalog.

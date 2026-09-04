# ADR-0007: Per-user daemon model
Status: accepted
Date: 2026-09-03

## Decision
systemd user service on Linux, LaunchAgent on macOS, Task Scheduler LogonTrigger on Windows. Embedded and daemon modes use the same AppService, protected by one runtime-owner lock.

# ADR-0009: Windows TUN privilege boundary
Status: accepted
Date: 2026-09-03

## Decision
The only elevated Rust component is a per-session narrow TUN supervisor. It may launch only the bundled sing-box with an owned config under the runtime root and must not become a general privileged command channel.

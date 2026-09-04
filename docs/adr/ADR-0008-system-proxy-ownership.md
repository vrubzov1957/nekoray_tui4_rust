# ADR-0008: System proxy ownership
Status: accepted
Date: 2026-09-03

## Decision
System proxy is a separately journaled side effect with exact snapshot/apply/readback/conditional restore. Never overwrite an externally modified proxy state.

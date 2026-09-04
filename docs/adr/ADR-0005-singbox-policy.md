# ADR-0005: sing-box version/capability policy
Status: accepted
Date: 2026-09-03

## Decision
Stable releases pin a tested 1.13.x artifact, bootstrap target 1.13.21. Version/capability decisions live in `neko-runtime::singbox` and every generated live config is checked by the selected binary before process replacement.

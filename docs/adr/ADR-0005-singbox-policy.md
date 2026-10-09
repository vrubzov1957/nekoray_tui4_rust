# ADR-0005: sing-box version/capability policy
Status: accepted
Date: 2026-09-03

## Decision
Stable releases pin a tested sing-box artifact; version/capability decisions live in `neko-runtime::singbox`
and every generated live config is checked by the selected binary before process replacement.

The bootstrap target was `1.13.21`. **Amended by `ADR-0123`:** iteration 42 moved the pin to the current
stable `1.14.3` at the maintainer's request, after checking that the only feature removed in `1.14` that
our generated configs could use (legacy DNS server formats) is not used by the compiler.

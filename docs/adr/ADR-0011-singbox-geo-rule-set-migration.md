# ADR-0011: sing-box GeoIP/Geosite rule-set migration
Status: accepted
Date: 2026-09-05

## Context
The runtime is pinned to sing-box 1.13.x. Legacy `geoip`/`geosite` route fields were removed upstream in 1.12, while the persisted/imported NekoTUI split-rule model still contains `GeoIp` and `Geosite` variants. Emitting those fields would make an otherwise valid runtime plan fail only at `sing-box check` or startup.

## Decision
Keep the domain/storage/import representation so existing data is not destroyed, but fail runtime compilation explicitly when an enabled GeoIP/Geosite split rule is present. Do not silently drop it and do not emit removed legacy fields.

A complete migration will use sing-box rule-sets only after the repository has a defined rule-set source/cache/update/integrity/offline lifecycle. That lifecycle is a separate compatibility migration rather than an implicit network fetch from the runtime compiler.

## Consequences
- Current domain/suffix/keyword/regex/IP/process/package rules continue to compile normally.
- Enabled legacy GeoIP/Geosite rules produce a deterministic `sing_box_incompatible` failure before the live slot is replaced.
- Stored rules remain round-trippable for a future rule-set migration.
- The follow-up implementation must define trusted rule-set artifacts and tests before re-enabling those rule kinds in generated configs.

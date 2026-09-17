# ADR-0021: Legacy portable export adapter for full configuration restore

Status: Accepted
Date: 2026-09-17

## Context

ADR-0019 separated the additive compatibility importer from the versioned full restore and decided
that full restore accepts only the explicit `nekotui.config` / `nekotui-rs-json-v1` schema version 1.
That decision assumed every export a user can restore was written by the same Rust binary.

Users also hold exports written by the legacy Go NekoTUI and by pre-iteration-10 Rust builds. That
shape is flat and identity-free: `"app": "nekotui"`, no `format`, a string `exported_at`, `settings`
limited to `socks_port`/`clash_api_port`, groups carrying `subscription_url`/`subscription_type` with
inline server objects, and profiles carrying `mode`/`final_outbound`/`selected_group_name`/
`selected_server_key`. A real 463 KiB export of this shape — 20 groups, 1135 servers, 3 profiles —
was rejected by `parse_restore` with the generic "configuration backup is not valid NekoTUI JSON v1"
message, which reads as "the file is broken" even though the file is valid JSON produced by this
application family.

The rejection was misleading rather than protective. ADR-0019 point 8 already allows the legacy shape
to be consumed through the ordinary compatibility importer, and that importer does accept these
servers. It cannot, however, restore settings, groups, subscriptions, profiles, split rules or the
active selection, so redirecting the user there would silently discard most of the backup.

## Decision

1. `parse_restore` parses to `serde_json::Value` first, so a JSON syntax error, an unsupported schema
   and a recognized legacy document are three distinct failures instead of one generic message.
2. The legacy portable shape is detected structurally rather than by version: a document is legacy
   only when it does not advertise the current `format`, does not advertise the current `app`, and
   carries a `groups` array. A corrupted or future `ConfigBackupV1` therefore still reaches the strict
   parser and reports its own diagnostics.
3. `ConfigBackupV1` stays strict and unchanged. The legacy shape is converted by a separate adapter
   that produces the same `AppConfig` + `ConfigRestorePlan` pair, so the destructive replacement
   transaction, its invariants and its confirmation UX are shared instead of duplicated.
4. Individual servers are mapped by `neko_import::structured::parse_legacy_neko_server`, the mapper the
   compatibility importer already uses. Repair policy — TLS inference, Reality validation, transport
   aliases, default ports — stays in exactly one place.
5. Identities are synthesized because the legacy document carries none: groups, subscriptions,
   servers, profiles and split rules receive fresh UUIDv7 identifiers. The legacy document has no
   `current_group_id`, so the active profile's group selection is used, with the first resolvable
   selection and then the first group as fallbacks.
6. The adapter must satisfy every `restore_config` invariant, because the replacement transaction
   fails closed. It therefore collapses nodes that collide on the real `(group_id, dedupe_key)`
   unique index, skips unmappable entries instead of aborting the whole restore, clears a group
   selection that references a missing group, and guarantees exactly one active profile.
7. Two legacy fields cannot be reconstructed losslessly. `selected_server_key` is an opaque legacy key
   with no per-server counterpart in the document, and transports outside the represented set
   (`xhttp`, `hysteria`) have no canonical model. Both are reported rather than silently dropped.
8. `RestoreDocument` carries the adapter's `notes` to `import_json_v1`, which writes them to the event
   log after the success line, so a converted restore is never presented as a verbatim one.

## Consequences

Users can restore the exports they actually hold, including files written before the versioned format
existed, and they learn exactly what the conversion changed. `ConfigBackupV1` keeps its strict,
lossless contract for the current format, and both paths share one replacement transaction and one
destructive confirmation.

The adapter is intentionally lossy for `selected_server_key` and for transports outside the
represented set; those limitations are surfaced as notes instead of being hidden. Detection is
structural rather than version-based, so a future backup format that keeps the `nekotui-rs` `app`
marker but changes `format` still routes to the strict parser, which is where its own version
diagnostics belong.

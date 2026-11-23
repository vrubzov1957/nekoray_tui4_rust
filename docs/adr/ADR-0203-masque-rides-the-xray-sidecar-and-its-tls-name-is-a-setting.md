# ADR-0203 — MASQUE rides the Xray sidecar, and its TLS name is a setting

**Status:** Accepted (iteration 74). Decision 5's one-release rollback is **completed** by
`ADR-0207` (iteration 76), which removed the second engine, its binary and its settings. Decision 2's
`Mx`/`Mu` spelling is superseded by `ADR-0236` (iteration 88): one `Masque` protocol, badge
`MASQUEx`, with `mx`/`mu` kept as read aliases.
**Date:** 2026-11-18
**Related:** `ADR-0099` (WireGuard through the Xray sidecar), `ADR-0113` (a WARP node is a
self-contained row), `ADR-0117` (the profile catalogue is retired), `ADR-0078` (the pinned `usque`
contract this replaces), the migration guide
`warp-masque-xray-migration-2026-11-18.md`.

---

## Context

**The engine could not do what the product needs.** `usque` has no upstream dialler: its only hook
is `HTTPS_PROXY`, which the H2 transport reads and the H3 transport does not. A MASQUE node therefore
could never stand in a chain (`CD-25`, `S6`), and the chain support table refused it with
`ChainBlock::Mu`. Its TLS server name was an external constant the product did not pass, so on a
network that cuts the documented Cloudflare name the node failed with a handshake error three layers
away from the cause. The pinned Xray (`26.10.31`) already ships in the release archive and has both
things: a `masque` outbound with `masqueSettings.warp`, `tlsSettings.serverName`, and
`sockopt.dialerProxy`.

**Measured before the change** (the guide's §1/§9, on the target line, 2026-11-18): Xray h2
`warp=on` in 0.6–1.3 s directly and through a SOCKS hop; h3 in 0.4–0.8 s directly; a `.ru` name passed
where `consumer-masque.cloudflareclient.com` was cut, and the certificate presented for the passing
name carried the same SPKI the account already pins. The engine is a property of the rendering, not
of the node: the loopback SOCKS listener the rest of the product dials is unchanged.

## Decision

**1. `WarpEngineKind::Xray` renders MASQUE for new nodes.** `xray_masque::render` produces one
`masque` outbound (`masqueSettings.warp`, `privateKey`, the tunnel addresses with `/32`/`/128`, the
DNS list), a `socks` inbound on the same loopback port the `usque` sidecar used, and — only when a
chain hop is present — the hop outbound plus `streamSettings.sockopt.dialerProxy`. Three details are
contractual rather than incidental: **ALPN is exactly one value** (`h3` or `h2`), `allowInsecure` is
never written (it would skip the key pin), and an address family the account cannot supply is omitted
rather than written empty.

**2. The badge is `MASQUEx`; `Mx`/`Mu` are legacy spellings, not engines.** New rows are
`ServerSpec::Masque` (stored as `"masque"` in the same protocol column) and the badge composes
`MASQUE` with the Xray suffix. `mx` and `mu` stay readable forever and run through Xray too. Neither
spelling is consulted to choose a renderer: the engine is chosen from the configuration (the
transitional flag) and the transport. The name rule is the stored one — the protocol label first,
then the backend suffix, `x` = Xray (`ADR-0236`).

**3. The TLS server name has a stated priority, and `auto` walks a list.** The first level is the
node's own `MasqueWarpSpec::masque_sni` (the per-profile column the guide names lives here, because
this codebase retired the profile table in `ADR-0117` and keeps the credential in the row); then
`NEKOTUI_WARP_MASQUE_SNI`; then `AppConfig::warp_masque_sni`; then the documented default. `auto`
is a value, not a name: it walks `warp_masque_sni_candidates` in the user's order, beginning with
the name that tunnelled last for that node. A value that is empty, an IP literal or not a DNS name is
refused before the sidecar starts; a Cloudflare name is allowed but warned about in the status,
because it is the product's own default and is correct on an ordinary network.

The configuration file is the **persistent** level, and that is an architectural choice rather than a
convenience: the process that performs an acquire may be the daemon, which read `config-v1.json` at
its own start, and a service started by launchd/systemd does not inherit the TUI's environment. An
environment variable is therefore a per-run override for the process that *does* see it (an embedded
TUI, a foreground daemon, `just run`); the file is the only level that reaches every owner. To make a
name survive the owner it was chosen under, the acquire resolves this priority **once** and writes a
non-default, non-`auto` result onto the new node; the node then carries it through any restart. The
default and `auto` are deliberately not written: the first must remain changeable by a future
release, and the second must keep walking.

**3a. A build may carry a first-run *seed*, and the seed is written into the configuration file
rather than read as a live level.** `packaging/defaults/nekotui-defaults.toml` is staged beside the
binaries (`xtask package` copies it, both installers require it) and is looked for at
`<exe_dir>/nekotui-defaults.toml` — the same `current_exe` anchor the tool resolvers use — or at
`NEKOTUI_DEFAULTS_FILE` in development. It is applied **once per format**: when `config-v1.json`
is created, and — for installations that already have one — on the first start of a build that
carries a **newer** `format`, guarded by the `applied_defaults_format` marker in the file. The marker
is what makes the step one-shot: a user who later deletes a seeded value keeps it deleted, and a new
package does not put it back. A new `format` is the mechanism by which a value added by a later
release (the undesirable-colo list, `format = 2`, `ADR-0217`) reaches an installation that already
has a configuration.

Applying the seed to an existing file is deliberately narrow. Only an absent or blank
`warp_masque_sni`, an empty candidate list, and (since `format = 2`) an empty
`warp_unwanted_colos` list are filled; a value the user wrote always wins. The
write merges the seeded keys into the JSON that is on disk instead of round-tripping through the
struct, so a key this version does not know survives, and a `config-v1.json.pre-defaults-<ms>` copy
is made first. A failed merge is a warning and no change, so two consecutive starts cannot disagree
because of a half-applied seed. Older binaries ignore the marker and still load the file, which keeps
a rollback possible. The database is not consulted: the configuration is the only authority, and
"the DB exists" is neither a reason to seed nor a reason to skip.

The packaged file is **not** used to synthesize environment variables, and that is a decision rather
than an omission. The environment is an explicit per-run override for the process that sees it
(development, CI, support); a service daemon started by launchd/systemd does not inherit it. Deriving
`NEKOTUI_*` values from a TOML would (a) give the same setting two homes, (b) make `warp status`'s
`env`/`config` provenance a lie, and (c) mutate process-wide state after threads exist, which this
workspace forbids. The seed writes the *configuration*, and the existing four-level priority stays
`node → env → config → compiled default`.

The shipped name is a property of the **jurisdiction the build targets**, not a global constant.
Another country needs a name trusted there; leaving it unset keeps Cloudflare's
`consumer-masque.cloudflareclient.com`, which is correct on an ordinary network. The file's own
comments explain that rule and give an editable example, because the person who retargets a package
reads that file and not this ADR.

**4. Chain support is intrinsic, not a special case.** `ChainBlock::Mu` stays in the vocabulary of a
stored message and is never produced. A hop is a TCP path, so `without_quic_over_hop` drops `h3`
attempts when one is present: `h3` through a TCP proxy is a guaranteed timeout, not a slow success.

**5. `usque` becomes an optional, deprecated rollback for exactly one release.**
`AppConfig::warp_masque_engine` is `xray` when absent (every existing file) and `usque` only when the
user writes it. `doctor`/`warp status` report a missing `usque` as an unavailable optional capability,
never as a failure to start WARP. The resolver, the renderer, `usque_path`, `NEKOTUI_USQUE`, the
`Usque` engine and its `--http2` flag are marked `#[deprecated]` with a removal checklist; the next
release deletes them together, with no data migration (the flag is not stored on a node).

> **Completed (iteration 76, `ADR-0207`).** The release after `0.1.74` removed every item on that
> checklist, plus `xtask usque`, `upstream/usque.toml` and `bin/usque` from the packaging scripts.
> One thing did need a migration: `0024` converts a stored `warp_profiles.engine = 'usque'` to
> `xray`, because the row's secrets are an account Xray renders and deleting it would discard a
> registration. The configuration keys are gone from the struct and are silently ignored on load —
> the "no data migration" above still holds for a node, and for the file it holds in the sense that
> no value has to be rewritten.

**6. The retired catalogue's CHECK is widened by a rebuild.** `0015` pinned
`masque → usque`; SQLite cannot alter a CHECK, so `0023` creates a new `warp_profiles`, copies every
column (including `0016`'s `server_id`/`sidecar_slot`), drops the old table, renames, and recreates
all four indexes. No row changes; `usque` remains legal for the transitional flag's value.

## Deviations from the guide, recorded rather than hidden

- **The per-profile SNI column is `MasqueWarpSpec::masque_sni`.** The guide edits
  `warp_profiles.masque_sni`; that table was retired by `ADR-0117`, and the self-contained row is
  where the first priority level now lives.
- **The TLS-pin pre-flight is the end-to-end probe.** The guide asks for a handshake that compares
  the peer SPKI with `endpoint_pub_key`. No TLS client in this workspace exposes the peer certificate,
  and the runtime already starts the sidecar and asks `cdn-cgi/trace` for `warp=on` — which only
  answers that way if the pin held. The substitute is stronger, and it is the verdict the product
  already trusts.
- **`warp_masque_engine = "usque"` is kept for one release,** as §3.4 suggests; `usque` is otherwise
  neither resolved nor required.

## Alternatives

- **Keep `usque` and add a proxy hook.** It has no hook for H3, and the H2 `HTTPS_PROXY` path
  requires a proxy per process rather than a dialler per outbound. It cannot carry the selected
  hop's identity and would break the chain's "each member is a loopback listener" model. Rejected.
- **Two renderers behind one badge.** The badge would no longer say which renderer runs, and a
  stored row would need a second column to answer a question the transport already answers. Rejected.
- **Deriving the engine from `Mx`/`Mu`.** `Mu` rows written before this iteration would silently
  change renderer on upgrade, and a rollback would require rewriting rows. Rejected: the engine is
  configuration, the badge is provenance.
- **Sending `allowInsecure` to make the blocked default work.** Xray skips its key pin when that
  flag is set, so the one check that distinguishes the endpoint from a substitute would be off.
  Rejected; the SNI is the supported answer.

## Consequences

- A MASQUE node can stand in a chain, and the chain table no longer refuses `Mu`/`Mx`.
- The release bundle still ships `usque` for one release; nothing requires it.
- `Mx` and `Mu` rows share every code path except the badge's spelling; the store, import/export and
  TUI tables handle both explicitly, so a future removal is a compiler-guided sweep.
- The DB gains schema version 23; older binaries still read every table they know (the catalogue
  keeps its shape apart from the widened CHECK).
- A fresh installation starts with the name its bundle was built for, because the packaged seed
  lands in `config-v1.json`; an existing installation keeps whatever its file says. Retargeting a
  build is a one-file change in `packaging/defaults/nekotui-defaults.toml`.

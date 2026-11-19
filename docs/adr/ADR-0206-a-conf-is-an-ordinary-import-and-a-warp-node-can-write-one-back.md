# ADR-0206 — A `.conf` is an ordinary import, and a WARP node can write one back

**Status:** Accepted (iteration 75).
**Date:** 2026-11-19
**Related:** `ADR-0117` (a WARP node is a self-contained row), `ADR-0110` (the WARP group takes no
pasted servers), `ADR-0115` (the smart importer's format detection), `ADR-0036` (the zapret group is a
view over storage partitions), `ADR-0203` (the decoy / SNI work this shares the WireGuard side with).

---

## Context

The smart importer already accepts URI lists, Base64 containers, sing-box/Xray JSON, Clash YAML,
Happ payloads, NekoTUI backups and Amnezia `vpn://` containers. It did not accept a `wg-quick` /
AmneziaWG `.conf`, although the WARP subsystem has read those files since iteration 35. The maintainer
asked for the file to go through the same paste/file path as everything else, with one rule: **not
into the WARP group and not into a zapret group**, while ordinary groups must accept it. The WARP
details window (`e`) should also be able to export a `.conf` that can be pasted back into an ordinary
group.

There was already a second problem hiding in the format: `vpn://` is a **container list**. The
existing decoder read only an `amnezia-xray` container's `last_config`. An AWG container carries the
same field with a complete client `.conf`, and a **server installation** export carries neither — it
has `hostName`, SSH credentials and container settings, and no key material at all.

## Decision

**1. The grammar lives in `neko-domain`, once.** `crates/neko-runtime/src/warp/wgconf.rs` held the
pure parser (`PrivateKey`, `Address`, `MTU`, `S1…S4`, `H1…H4`, `Jc/Jmin/Jmax`, `I1…I5`, plus the
WARP-only classification). `neko-import` may not depend on the runtime, and a second grammar would
drift. The pure part moved to `neko_domain::wgconf`; the runtime module re-exports it and keeps the
endpoint pool, which needs `rand`. The importer uses `parse_wireguard` (any peer, no `S`/`H`) and the
acquisition path uses `parse` (WARP peer, no `S`/`H`), so one grammar serves both answers.

**2. The importer detects a `.conf` by structure, not by extension.** `[Interface]` with a
`PrivateKey` line is the fact; a path's suffix is not. `ImportFormat::AmneziaWg` is the detector's
answer, `parse_amnezia_wg` turns it into a `Wgx` draft, and the ordinary preview/apply pipeline
inserts it into the selected group. A **WARP** profile with no decoy gets the built-in QUIC recipe and an explicit warning, the same
rule acquisition uses: the Xray WireGuard outbound without `finalmask` does not reach Cloudflare on
a blocked network. A plain WireGuard server is left as its file says — the recipe it never asked
for would be a different tunnel.

**2b. One node is a node, not a subscription list.** `apply_import` treats a **local file that
yields a single server** like pasted text: the node goes into the selected group. Before this, every
file-path preview took the source-import branch and created a `file://` subscription group around
the one node — right for a multi-node list, wrong for a connection file, and invisible until the
user applied it and found a new group named after the file. A multi-node local file still becomes a
refreshable source, and a URL is still a subscription even when it answers with one server, because
the refresh is what a URL is for.

**3. The destination rule is the backend's.** `AppService::apply_import` peeks the preview before it
consumes the token. If a `Wgx` draft is present and the destination has `warp_label` or
`kind == Zapret`, the import is refused with the group named and the preview stays usable, so the
user can choose an ordinary group and press Enter again. The TUI's own WARP-group refusal stays as
the earlier, cheaper answer; the backend is what a direct API caller meets.

**4. Export is a projection of the node.** `WgWarpSpec::to_amnezia_wg_conf` writes the file from the
self-contained spec: private key, addresses, MTU, peer key, endpoint, reserved, pre-shared key,
keepalive, the AWG `S/H/J/I` parameters and the decoy. `S1…S4` and `H1…H4` are Cloudflare's own values
because a generated WARP node has those values by construction and an imported profile that changes
them is refused (the Xray WireGuard outbound cannot render them), so writing the defaults is
lossless. The details window offers `C copy .conf` only for a `Wgx` node and warns that the text
contains the private key. A round trip through the importer is a test.

**5. `vpn://` selects the container that actually has a client config.** The decoder prefers
`defaultContainer`, then the Xray side, then an AWG container — but only if that container has a
`last_config`. An AWG `last_config` goes through the same `.conf` parser. An export with no
`last_config` anywhere is refused with the container names and the reason: it is a server
installation profile (SSH host/user/password), so there is no client private key, peer key, address
or Xray UUID a node could use, and the user must export the connection from a client. The refusal is
shown in the preview window, not only counted: "Invalid: 1" is the same word for a broken file and
for a file that is the wrong kind of export, and only the reason tells the user which door to use.
The WARP group's own import door reads a `wg-quick` file, so a `vpn://` file placed there is refused
by name and pointed at the smart importer rather than parsed as a broken `.conf`.

## Consequences

- A `.conf` and a re-imported export cannot disagree: one grammar, one node shape.
- The AWG server case is a refusal by field (`S1 = 32`), not a tunnel that silently loses its
  obfuscation. A plain WireGuard peer with no `S`/`H` is accepted, the same node a `wireguard://`
  link already makes; only the WARP acquisition path insists on Cloudflare's peer key.
- The exported chain is one `I1` line. `WarpDecoy` stores `I1…I5` as a flat sequence; the WARP corpus
  has one line per profile, and a multi-line file re-imports as the same bytes in one chain.
- The maintainer's `amnezia_config.vpn` sample is a server token and is refused by name. That is the
  file's limitation, not a missing branch; a client export from Amnezia is the input that becomes a
  node.

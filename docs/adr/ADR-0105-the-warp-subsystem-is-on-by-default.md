# ADR-0105 — the WARP subsystem is on by default

**Status:** Accepted
**Date:** 2026-10-08

> **Superseded by [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md) (consolidation, iteration 46).** WARP is not a subsystem, so there is no switch to default on or off. The `warp` Cargo feature this record turns on by default still exists in eight manifests as a leftover (`ADR-0135`, "Остатки"); the model itself is in `ADR-0135`, and the file is kept as dated history.

**Amends:** `ADR-0084` — it flips the default that ADR set, and it does so by discharging that ADR's
**own removal criterion 1**. Everything else in `ADR-0084` stands: the boundary of what the feature
gates, the three pieces of plumbing that stay unconditional, and the `dep:p256` / `dep:x25519-dalek`
form. It **defers to** `ADR-0099`…`ADR-0104` (the transport/engine split, the catalogue, the group
that reveals it) rather than restating them.
**Introduced by:** iteration 36, as the follow-up that made the interface reachable. The measurement
that authorises the flip was taken in iteration 35.
**Rules invoked:** §22.23 (a build-time switch is an architectural axis and needs an ADR), §22.26 (the
unverified stays marked), §22.24 (a step ends with its pass criterion).

---

## Context

`ADR-0084` hid the subsystem behind a default-off Cargo feature, and the reason was honest: the only
transport that had been measured — MASQUE through the pinned `usque` — could not pass on the network
the product was measured on. Cloudflare's WARP endpoint was itself blocked there, so the emergency
channel could not carry traffic out of the network that needed it. A `w` key that can only ever answer
`WarpUnreachable` is worse than no key.

Two things then changed, and together they emptied the reason.

**Iteration 35 measured a transport that works.** WireGuard through Xray — an outbound of type
`wireguard` with `noKernelTun: true` and `streamSettings.finalmask.udp[noise]` — passed on the
measured network at **8/8, 6/6 and 3/3 across three endpoints**, where the same transport without the
masking passed **0/8** and failed as a hard 10.02 s hang rather than a slow connection. That is
`ADR-0102` and `docs/architecture/warp-w0-findings.md` §12. The old verdict ("WARP does not work on
this network") had measured one protocol and generalised to the subsystem.

**Iteration 36 built the interface** (`ADR-0104`): a dedicated virtual group, an add modal with the
note at the top, and connect-as-an-ordinary-server. And that is where the second problem surfaced, and
it is the one this ADR is really about:

> **No build path in this repository ever passed `--features warp`.**

`just dev`, `just run`, `just run-package`, `just package`, `cargo run -p nekotui`, `cargo build` —
every one of them produced a binary with no `w` key, no `warp` button in the header and no group to
reveal, because the feature was declared and forwarded correctly and then never switched on by
anything. The subsystem was not hidden from the product; it was **absent from every build the product
is actually made from**, and the only two recipes that passed the flag were the two test recipes that
existed to test it.

That also inverts the protection `ADR-0084` claimed. Its consequence said: "a release that forgot
`--features warp` gets a build without the subsystem rather than one with half of it." In practice
nothing remembered the flag, so the outcome was not protection against a half-build — it was a
guarantee of a *complete* absence, discovered only when someone went looking for a key that was never
compiled in.

## The decision

**The `warp` feature is turned on in the `default` of every crate and binary that carries it.** Eight
manifests: `crates/neko-domain`, `crates/neko-store`, `crates/neko-runtime`, `crates/neko-control`,
`crates/neko-api`, `crates/neko-tui`, `bins/nekotui`, `bins/nekotuid`.

### The switch moves into the code, not into the recipes

The alternative was to pass `--features warp` from `scripts/run-dev.sh`, `scripts/package.sh` and the
justfile. That was rejected, and not only because it touches more files: it makes the product's surface
depend on **which entry point you used**. A developer running `cargo run -p nekotui` and a release
running `dist/<platform>/nekotui` would differ, and every future recipe would have to remember the
flag to stay honest. Putting it in `default` makes "on" a property of the build itself, so the two
cannot diverge.

It also removes the failure mode in both directions. Before, forgetting the flag produced a product
with no WARP. After, forgetting nothing produces a product with WARP, and the only way to lose it is
to *decide* to lose it — eight explicit lines.

### Turning it off is a one-line edit, and the instruction is in the manifest

Every one of the eight manifests carries the same comment block immediately above the line, naming the
other seven and the exact edit:

```toml
# **To turn it off**, replace this line with `default = []` — in this crate *and* in the other seven
# that carry the feature …
default = ["warp"]
```

`scripts/verify-static.py` asserts the eight together, so a partial flip — five manifests reverted,
three forgotten — fails a check instead of shipping a subsystem that is on in the daemon and off in
the TUI. It also asserts that the instruction text is present, because the switch is meant to be
usable by whoever decides to flip it back, and an instruction that lives only in this ADR is an
instruction nobody finds.

### What is unchanged

The whole boundary of `ADR-0084` stands, and it is what makes the switch a real off rather than a
cosmetic one:

* every module, route, key, row and CLI subcommand stays `#[cfg(feature = "warp")]`-gated;
* `ports::warp_port` + `MAX_BASE_PORT` and migration `0012_warp_state.sql` stay **unconditional** (the
  size of a port block and the shape of a database must not depend on a build feature);
* the forwarding chain stays per-crate, including the five-of-six asymmetry between `nekotuid` and
  `nekotui`;
* `p256` and `x25519-dalek` stay behind `dep:`, so a build with the feature off still loses those 16
  crates.

## Consequences

* **The product reaches WARP from every entry point.** `cargo run -p nekotui`, `just dev`,
  `just package` and `just run-package` all produce the `w` key, the header button and the group.
  Measured: a bare `cargo test -p neko-tui` now lists **147** tests where the feature-off build listed
  125, and 22 of them are the subsystem's own.
* **The two feature configurations converge in the default build.** `cargo test --workspace` now
  covers the subsystem, so the plain and `--features warp` counts become the same number.
  `just verify-fast`'s second half becomes a no-op in the default configuration — **and the recipes
  keep the flag deliberately.** They are the apparatus that still works if someone flips the default
  off, and a name-filtered recipe without the flag silently reports success after running zero tests,
  which is the exact failure mode `ADR-0084` named when it added the flag to those two recipes.
* **`ADR-0084`'s archive consequence is resolved.** A release built without the feature used to ship
  `bin/usque` — an engine nothing in the binary could start. The default build now can start it, so
  the archive and the binary agree without touching the packaging layout.
* **`W-5` is still not run.** This ADR changes what a build contains; it is not evidence that the
  subsystem works on macOS, on Windows, or on any network other than the one iteration 35 measured.
  §22.26 applies and that step stays open. What is being accepted here, explicitly, is that a release
  ships a key whose usefulness is network-dependent — which is true of the zapret exits too, and is
  why both are user-visible rather than automatic.

## Removal criteria

This ADR's own switch comes off in two cases, and only these:

1. **The subsystem is deleted** (`ADR-0084` criterion 2). The feature is what makes that mechanical:
   eight `default` lines, the `warp = [...]` chains and the gated modules go together, and the
   unconditional plumbing (port, migration) is the only thing that needs a separate decision.
2. **A supported platform must not offer WARP.** If a platform's acceptance run shows the channel
   cannot be offered there, the honest move is to hide it again — and the switch is eight lines
   precisely so that this stays cheap.

## Alternatives considered

* **Pass `--features warp` from the recipes.** Rejected: the product's surface would depend on the
  entry point, and it leaves the failure mode intact for every future recipe. It is also the change
  the maintainer explicitly ruled out.
* **`default = ["warp"]` in the two binaries only, leaving the six libraries off.** Rejected on
  evidence: the only dependents of those six crates are `bins/nekotui`, `bins/nekotuid` and
  `tools/xtask`, and no manifest in the workspace uses `default-features = false` on a path
  dependency — so the blast radius is identical either way, while the binaries-only version loses the
  subsystem's coverage from a focused `cargo test -p neko-tui` and makes "the default" a fact that
  differs by crate for no benefit.
* **Delete the `warp` feature entirely and ship unconditionally.** Rejected: the feature is the
  mechanism that keeps removal criterion 2 cheap, and keeping it costs one line per manifest. It is
  also the only remaining way to serve a platform that must not offer the channel.
* **Keep the default off and document that `--features warp` is required.** Rejected: this is what
  the repository already did, and the documentation did not exist where it mattered — the result was
  an interface that no build contained, which is indistinguishable from one that was never written.

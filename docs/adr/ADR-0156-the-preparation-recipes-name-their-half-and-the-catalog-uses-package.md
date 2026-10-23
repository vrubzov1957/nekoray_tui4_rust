# ADR-0156 — the preparation recipes name their half, and the catalog uses `package`

**Status:** Accepted (iteration 58).
**Date:** 2026-10-23.
**Related:** `justfile`, `scripts/zapret-ctr.sh`, `scripts/zapret-ctr.ps1`,
`docs/release.md`, `docs/architecture/zapret-container-router-handbook.md`,
`docs/architecture/zapret-ctr-checklist.md`, `docs/architecture/adguard-home-operations.md`,
`docs/architecture/dns-subsystem-decision-v1.md`.

---

## Context

Three recipes prepare the container ecosystem, and their names had drifted away from what they do:

* `zapret-ctr-setup` was described in several current documents as `doctor → build → import → status`,
  although the recipe already ran the Flowseal z2 pack and the other suppliers' corpus was a command
  with no caller in the PowerShell mirror;
* `dns-ctr-setup` and `net-ctr-setup` were easy to read as aliases, even though the first prepares
  only AdGuard Home and the second is the only recipe that prepares both halves;
* the catalog recipes looked like they wrote `target/ctr-home`, while `just run-package` reads the
  platform's own application directories. A packaged run therefore started with an empty catalog and
  looked like a broken zapret instead of a missing import.

The PowerShell script had also fallen behind the POSIX reference: it lacked `import-suppliers` and
`pack-install-zapretgui`, its supplier-import function shadowed the repository `$Root` with a local
`$root`, one warning used a quote that made the parser reject the file, and `build` printed its return
value as a stray `0`.

The DNS command had a separate problem. It called `Resolve-Carrier`, which on Windows prefers a native
`dockerd` inside WSL2 and selects the custom socket `/run/nekotui-docker/docker.sock` even when that
daemon has never been started. The resolver does not need L3 forwarding, so `dns-ctr-setup` alone
would fail on a machine where Docker Desktop was up but the zapret carrier was not. That is exactly
the case the recipe's own description said it supported.

## Decision

**1. The three preparation recipes are three different halves, not aliases.**

| Recipe | What it prepares | What it does not do |
| --- | --- | --- |
| `zapret-ctr-setup` | carrier, exit image, all four zapret catalog layers | does not touch AdGuard Home |
| `dns-ctr-setup` | AdGuard Home image and seed config | does not touch zapret; starts nothing |
| `net-ctr-setup` | both, zapret first | still starts nothing |

`net-ctr-setup` composes the other two as dependencies with the same `home`; a change to either half
reaches it without a third copy of the steps.

**2. The catalog recipes default to `home=package`.**

`package` means the platform's own application directories, the home `just run-package` reads.
`dev` and `ctr` remain explicit names for `target/dev-home` and `target/ctr-home`; a directory is
still accepted. The scripts' own direct-command default stays `ctr` so the container-tier sandbox is
unchanged when a developer calls `scripts/zapret-ctr.*` without a recipe. The **recipes** the packaged
flow uses pass `package`.

`zapret-ctr-import-app` is the catalog-only spelling of the same four-step import: Flowseal z1,
Flowseal z2, the other suppliers' z1, then ZapretGUI z2. It does not build the image. If
`nekotui-zapret-exit:latest` is already present, that recipe is the whole packaged preparation.

**3. `NEKOTUI_CTR_BIN` is an opt-in override for a prebuilt product.**

The default stays `cargo run`, so a script run after a source change cannot silently use an old
binary. The packaged flow sets `NEKOTUI_CTR_BIN` to the staged executable; the catalog and DNS steps
then do not compile the workspace.

**4. DNS preparation prefers an answering native daemon, but does not require the carrier.**

`Resolve-DnsCarrier` makes the choice for `dns-setup`:

* a native WSL2 `dockerd` that answers at the custom socket is preferred, so both halves use one
  daemon;
* a native daemon that answers at its default socket is accepted;
* otherwise the product is left on the default `docker`/`podman` CLI instead of a socket that only
  `carrier` can start.

`net-ctr-setup` still runs `carrier` first, so the combined flow normally stays on the native daemon.
A standalone `dns-ctr-setup` on a machine with Docker Desktop up and the native carrier stopped now
works instead of failing at the daemon probe.

**5. `dns-setup` remains a subcommand of `scripts/zapret-ctr.*`.**

There is no `scripts/dns-ctr.sh`/`.ps1`. A separate script would duplicate the table of homes and the
runtime choice, and the copy would drift the first time a home is added. The recipe name carries the
distinction; the implementation stays in one place.

## Consequences

**Positive.**

* A packaged flow can prepare the catalog without rebuilding the application or the image:
  `just zapret-ctr-import-app` with `NEKOTUI_CTR_BIN` is enough when the image exists.
* A fresh machine that has Docker Desktop but not the WSL carrier can prepare the resolver; the
  combined recipe still starts the carrier and uses it.
* The PowerShell and POSIX scripts expose the same commands, and the four catalog layers are
  installed in the order ADR-0090 requires.
* A future reader sees one table that says which recipe prepares which half, instead of three names
  that look interchangeable.

**Costs and limits.**

* `zapret-ctr status` still needs a state directory; `home=package` is not accepted there. The
  packaged status is `nekotui zapret exit status` (and `nekotui dns status`), not the ecosystem
  script's `status`.
* The DNS fallback can choose Docker Desktop while the native carrier is stopped. If the carrier is
  started later, the resolver may need to be prepared again on the native daemon. This is preferable
  to making DNS-only preparation fail, and the combined recipe avoids it by starting the carrier
  first.
* Imports reconcile in place and bump the `zapret` group revision. The strategy count, not the
  revision, is the duplicate check.
* `NEKOTUI_CTR_BIN` is deliberately not the default. A stale staged binary is a real hazard, so the
  caller must opt in.

## Alternatives rejected

| Alternative | Why not |
| --- | --- |
| Make `zapret-ctr-setup` an alias of `net-ctr-setup` | hides which half is being prepared and pulls DNS into a zapret-only workflow |
| Keep the DNS command on `Resolve-Carrier` | selects a custom socket that `carrier` was never asked to start; DNS does not need L3 |
| Make `dns-ctr-setup` depend on `carrier` | forces the L3 carrier and its WSL2 requirements on a resolver that only needs a published loopback port |
| Create `scripts/dns-ctr.*` | duplicates the home table and runtime selection; the second copy drifts |
| Default `NEKOTUI_CTR_BIN` to the staged binary | silently uses yesterday's product after a source change |
| Make `build` reuse the image without the stamp | a cached image with different engine digests would be mistaken for current; the existing stamp/engine check stays |
| Rewrite historical ADRs and iteration reports | they are records of what was believed then; current operational documents are the ones corrected |

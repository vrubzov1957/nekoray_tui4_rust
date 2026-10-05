# ADR-0076: One exit image carries both engines, and the bundle says which one runs

Status: Accepted
Date: 2026-10-05

Relates to: the zapret2 foundation handbook
(`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`) §5 (Z2-0), §8.2, §9.3,
§17.1–§17.2, §21.1 (decision Z1, Z8), and rule §22.1/§22.4/§22.6. It concerns
`upstream/zapret2.toml`, `packaging/zapret-ctr/{Dockerfile,entrypoint.sh}`,
`scripts/zapret-ctr.{sh,ps1}` and `tools/xtask/src/main.rs`. The host-side half of this contract
(engine selection, the `engine` file, `LABEL_ENGINE`) was accepted in
`ADR-0077`; this record covers the image and the acquisition of the engine.

## Context

Iteration 21 added the zapret2 IR and its compiler, so a zapret2 strategy can be turned into an argv.
It could not be **run**: `just zapret-ctr-build` produces an image carrying only `nfqws` and
`sing-box`, and nothing fetches `nfqws2` or the `lua/` directory it loads. A user following the
handbook's acceptance checklist would stop at step 1.

Three constraints made the shape of this step a decision rather than an implementation detail.

* **zapret2 is an engine plus a Lua library, versioned as a unit.** `nfqws2 --lua-init=@…` resolves
  function names against `lua/*.lua` at start. A binary from one release and a `lua/` from another is
  not a degraded configuration — it is a configuration whose behaviour cannot be predicted, and the
  failure is silent (see below). Handbook decision Z8 therefore pins them together in one manifest.
* **The engine fails silently on a bad Lua name.** Measured on the pinned binary in this iteration:
  `nfqws2 --dry-run` with `--lua-desync=totally_nonexistent_function` prints its banner, reports the
  profile count and **exits 0**. So neither the build nor a lint based on `--dry-run` can stand in
  for pinning the two artefacts together. This is the empirical reason Z8 is not merely tidy.
* **There is exactly one carrier.** ADR-0041 made the container the only zapret path and ADR-0044
  retired the host engines; the exit image is already the place where "which binary runs" is decided.

The obvious alternative — a second image, a second `just` family, a second carrier path for zapret2 —
was available and was rejected: it would duplicate the daemon probe, the network repair, the
`import`/`status`/`doctor` surface and the cache bookkeeping in `scripts/zapret-ctr.sh`, all of which
are engine-agnostic, and it would give the user a second place where "which engine is this exit"
is answered.

## Decision

**1. One image, two engines, chosen per exit.** `packaging/zapret-ctr/Dockerfile` gains
`nfqws2` and `lua/*.lua` under `/opt/zapret2/`. Which of the two runs is decided by the exit bundle's
`engine` file (`crates/neko-runtime/src/zapret/exit.rs::ENGINE_FILE`), which `exit::write` already
emits for **every** exit, zapret2 included. `nfqws` is the default when the file is absent, so an
image built before this record, or a bundle written before it, behaves exactly as before.

**2. An unknown engine name is a refusal, not a fallback.** `entrypoint.sh` reads the file and
dispatches on an explicit list; anything else exits non-zero with a message naming the value. The
alternative — `*) engine=nfqws ;;` — would turn a corrupt bundle into a working exit running the
**wrong** engine, which is the one outcome no layer could then detect: the container is up, the queue
is bound, and the strategy being executed is not the one that was chosen. Silent degradation is
already the failure mode this whole track exists to remove (`ADR-0073`).

**3. `nfqws2` and `lua/` are fetched together, pinned twice, and their digests are part of the image
cache key.** `upstream/zapret2.toml` carries the archive digest and a per-file digest for
`binaries/linux-{x86_64,arm64}/nfqws2` **and for all six `lua/*.lua`**. The per-file digests are not
redundant bookkeeping: upstream's published `sha256sum.txt` lists only `binaries/`, so the Lua files
are pinned by the archive digest plus their own content digest and by nothing else. `cmd_build`'s
`stamp` includes a digest over the whole `lua/` directory, so replacing Lua at a fixed engine
version rebuilds the image instead of reusing a cache that would run new Lua against an old index —
which is the split-brain handbook §22.4 forbids.

**4. `lua_compat_ver` is recorded in the manifest and read from the binary's banner.**
The pinned binary reports `github version v1.0.5.2 (…) lua_compat_ver 6`. That number is what ties
`packaging/zapret-pack/lua-index.txt` to the engine: the index is generated from the pinned Lua and
embedded in the product, so a mismatch between the index in the binary and the Lua in the container
is a silent, total failure of the desync gate. The manifest is the single place the number lives
(`upstream_check` reports it, `doctor` compares it), because a value encoded in Rust would turn
every pin update into a code change.

**5. Where the banner can be checked, it is; where it cannot, that is stated.**
`nfqws2 --version` is a Linux binary, so on a macOS or Windows host `xtask` cannot run it.
`xtask zapret-engine --family 2` therefore verifies what is verifiable everywhere — the archive
digest, every member digest, and the `lua_compat` recorded in the index file — and the banner is
verified **inside the image** by `zapret-ctr-build`/`doctor`, where the platform is Linux by
construction. The two checks are reported as two checks. A green `doctor` on a host that never ran
the binary must not read as "the banner was confirmed".

**6. The `lua/` directory gets its own fetch path rather than a generalisation of the member
writer.** The existing `fetch_upstream_members` writes every member flat into `<root>/bin/`, which is
right for the four manifests that use it and wrong for a directory whose file names and relative
layout are part of the contract (`/opt/zapret2/lua/zapret-lib.lua` is already embedded in
`neko-runtime::zapret::lua_index::CONTAINER_LUA_DIR`). Teaching the shared writer about nested
paths would have touched four existing manifests to serve one new one; instead the new fetch reuses
the same `Manifest`/`Target`/`Member` types and the same verification, and differs only in **where**
the files land. Two placements, one format — not two manifest formats.

**7. `nfqws2` is fetched, not vendored, and is not in the release archive.** Unchanged from ADR-0028:
the licence position between user and upstream is the same as for `nfqws`, and the image is built by
the user from pinned binaries. (WARP's `usque` is the deliberate opposite and is a later decision.)

## Consequences

* `just zapret-ctr-build` now produces an image in which a zapret2 exit can actually run, and the
  engine a running container executes is answerable three ways — the bundle's `engine` file, the
  `dev.nekotui.zapret.engine` label (`ADR-0077`), and the banner.
* The image grows by the size of `nfqws2` plus the Lua directory (hundreds of KiB to a few MiB
  depending on platform). This is the accepted cost of not having two images.
* `scripts/zapret-ctr.ps1` carries the same change; Windows builds the same image from the same pins.
* The image cache is invalidated by a Lua change, which is correct but means a pin bump of Lua alone
  triggers a rebuild.
* A host that cannot run the Linux binary gets archive/member/index verification only. The banner
  check belongs to the image, and is reported as such.

## Alternatives rejected

* **A second image / second `just` family for zapret2.** Rejected above: duplicates an
  engine-agnostic script surface and creates a second answer to "which engine is this exit".
* **A global engine setting on the machine.** Rejected by handbook rule §22.1 and `ADR-0077`: the
  engine is a property of the strategy, and a machine-level switch would make an existing exit change
  engine under a running deployment.
* **Teaching the shared member writer nested destinations.** Rejected in decision 6: four manifests
  would carry a feature none of them uses, for one that does.
* **Running `--dry-run` at build time as the gate.** Measured and rejected: it exits 0 on a
  nonexistent Lua function. A lint that cannot fail is not a gate (handbook §19.2 keeps the lint for
  flag syntax, and the index for names).
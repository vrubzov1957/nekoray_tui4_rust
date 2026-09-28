# neko-zapret — Bootstrap Z5 record (delivery slice: the engine reaches a user, and the TUN arbitration is corrected)

**Status:** delivery slice implemented; the §9.4 tester and the `neko-control` commands implemented
(§8); **Z5's exit criterion is still not met** — the TUI and API halves are unbuilt (§1).
**Date:** 2026-09-27.
**Scope:** `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` §4 «Bootstrap Z5 — тестер,
Windows, TUI/API». This record covers a slice that Z5's item list does not name, and it exists because
the slice turned out to be a prerequisite rather than a detour: nothing in Z5 is reachable by a user
until the engine can be installed, and one of Z5's own premises (§1 п.11's macOS branch) was found to be
false while planning the UI.

The code is the source of truth; this file records *why* it is shaped the way it is.

---

## 1. Exit criterion — not started

> **Выходной критерий Z5:** полный vertical slice доступен из TUI на всех трёх платформах: импорт
> стратегии из буфера обмена → каталог показывает её в отдельной группе с бейджем → `Test` даёт статус
> connectivity → `Enable` поднимает соответствующий движок → `Share` кладёт `zapret://`-строку в буфер.

Every clause of that chain is unbuilt. The five items §4 assigns to Z5:

| Item | State |
|---|---|
| 1. `neko-runtime::zapret::tester` (connectivity probes, rate-limit/jitter, §9.4) | **done** (§8.1) |
| 2. `compiler::to_argv` Windows branch + `engines::winws` + vendored pinned binary (§22.1) | **partially**: the Windows compile target and the `winws` pins exist (Z1/Z5-opening), but `HostEngine` still refuses on Windows (`host.rs::pending`) and no `winws` supervisor exists |
| 3. `neko-control` zapret commands (§9.1) + the second active catalog projection (§8.1) | **done** for the catalog, import, enable, stop, test and capture (§8.2); the second *active* projection the TUI renders is §8.4's remaining work |
| 4. `neko-api` `/v1/zapret/*` (§13.3) + SSE events | **not started** — `neko-api` contains no reference to zapret at all |
| 5. `neko-tui` render, hotkeys, modals (§15) | **not started** |

So this slice does not move the exit criterion. What it moves is the distance to it: an engine can now
be installed by a user, the product can be asked what it makes of that engine, the arbitration the UI
will express has been corrected before the UI was written against it, and — as of §8 — the whole chain
below the UI is implemented and drivable from a shell.

---

## 2. What this slice added

### 2.1 The TUN ⇄ raw-tier arbitration was corrected (ADR-0030)

The one substantive runtime change. §1 п.11 gave macOS an interface-aware carve-out so that a TUN
profile and the raw tier could run together; the mechanism it named (`--exclude-if`) **does not exist in
the pinned upstream**, and the daemon's real gate — "a tunnel interface holds the IPv4 default route" —
is tripped by our own TUN profile, which compiles `auto_route: true`. The carve-out therefore permitted
exactly the combination upstream refuses, and would have degraded silently to the `proxy` transport,
which cannot honour `fake`/`rst`/`seqovl`.

`tun_and_raw_tier_are_mutually_exclusive()` now returns `true` on every platform. The exclusion was
already enforced in both directions through one predicate, so only the policy value changed; the
permissive branch stays in the predicate and stays tested, because a split-tunnel TUN plus
`--allow-vpn`/`--iface` is a real upstream-supported combination and is where a future relaxation would
go. ADR-0030 carries the measurement; the handbook row, ADR-0027 decision 5 and §5 of the Z3 record
carry correction notes.

### 2.2 The engine can be delivered to a user (ADR-0031)

* `scripts/install-zapret.sh` (Linux, macOS) and `scripts/install-zapret.ps1` (Windows) — fetch the
  pinned engine from the copyright holder's release, verify the archive digest **and** each member's
  digest, and install into the active release's `bin/`, next to `sing-box` and `xray`. Idempotent, with
  `--force`, `--uninstall` and `--dry-run`.
* `scripts/install.sh` is **untouched**: a default install cannot acquire zapret, which is the property
  the separation exists for.
* `scripts/prepare-release-metadata.sh` publishes both scripts as release assets (`install-zapret`,
  `install-zapret.sh`, `install-zapret.ps1`) and includes them in `checksums.txt`, so the documented
  one-liner is `curl -fsSL <release>/install-zapret | sh`. They carry no `@REPOSITORY@` placeholder,
  because the fetch is not from our repository.
* `nekotui zapret status` — a read-only, unprivileged report of all three engines and, on macOS, the
  daemon's state. It reuses `ZapretEngineResolver::probe_all` and `zapret_daemon::status`, so the
  installer, the developer recipes and the product cannot disagree about where the engine is.
* `just zapret-dev-setup` / `zapret-dev-status` / `zapret-dev-run` / `zapret-dev-teardown`, plus a hint in `just setup`.
  `just setup` deliberately still fetches no engine.

### 2.3 The pins are central, and the duplication is guarded

`docs/upstream-pinning.md` is new: it inventories all five third-party inputs (sing-box, Xray, zapret,
zapret-for-mac, the Flowseal corpus), records where each pin lives and how to obtain a new version and
its digests from GitHub, and lists **every** file a bump must touch — including the two that are easy to
miss, `THIRD_PARTY_NOTICES` (which is copied into every bundle) and the literal pins asserted in
`scripts/verify-static.py`.

Two things it documents were fixed or found here:

* `THIRD_PARTY_NOTICES` recorded sing-box and Xray but **neither zapret engine**, while ADR-0028
  referred to it by name. The two engines, WinDivert, the Cygwin runtime and the strategy corpus are now
  recorded, with the "never redistributed" position stated explicitly.
* The installers repeat the engine pins, because a `curl | sh` script cannot run `xtask`. That
  duplication is now impossible to get wrong quietly: `the_install_scripts_pin_exactly_what_the_manifests_pin`
  asserts the digests each script carries are *exactly* those the manifests pin for the targets that
  script serves. It was verified to fail on a single changed hex digit, naming the digest, and it fails
  when a digest is put in the wrong platform's script.

---

## 3. The header control: designed, not built

The design is settled in ADR-0031 and is deliberately **not** implemented here.

The control is one right-side button after `TUN`, bound to `z`, labelled `Zapret`, painted with its own
accent (`theme::PURPLE`) when live. It is **not** a `HeaderMode` variant, and that is the design
decision rather than a detail: the header surface states which *port-owning* plane has the runtime, and
the raw tier owns no port — it is orthogonal, permitted alongside SOCKS and the system proxy and
excluded only against TUN. A mode variant would have to hide either the SOCKS state or the zapret state
whenever both are live.

Why no button yet: the control is unbacked. `RuntimeHandle::zapret_apply` exists and is tested in the
coordinator, but nothing calls it from `neko-control`; `neko-api` has no route; and the catalog has a
path accessor (`AppPaths::zapret_catalog_dir`) with **no reader**. A `z` binding today would be a
control with nothing to apply — and this repository's convention is that a placeholder states the step
that will fill it, not that it silently does nothing.

---

## 4. Handbook gaps found by this slice

Recorded in `zaprs-terrain-map-v1.md` as entry 17.

1. **§1 п.11's macOS mechanism does not exist.** The flag it names is absent from the entire pinned
   upstream repository, and the daemon's real gate is about the default route rather than about
   interfaces. Corrected in place; ADR-0030.
2. **§4's Z5 list has no delivery item**, although the exit criterion begins with a user importing a
   strategy and ends with a running engine — which presupposes an installed engine. The gap is not
   harmful (Z6 owns packaging), but it is why this slice had to be scoped separately rather than
   appearing as an item.
3. **§20.5's `THIRD_PARTY_NOTICES` work is Z6, and it was needed early** — the notice was already
   inconsistent with ADR-0028's own reference to it. Z6 item 1 is therefore partly pre-paid, and the
   remaining Z6 work is the doctor wiring, CI and the live-machine matrix.

---

## 5. Verification

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | zero warnings |
| `cargo test --workspace --locked --no-fail-fast` | see §6 |
| `cargo test -p xtask` | 15 pass, including the new pin-agreement guard |
| `scripts/verify-static.py` | 79 pass, 1 known failure ("no generated build caches" — a working copy has `target/` and `.git`) |

Verified by hand rather than by unit test, because these are the paths that need a real machine:

* `scripts/install-zapret.sh` end to end on macOS arm64: fetched the pinned archive, verified the
  archive digest and both member digests, installed `zapretd`/`zaprctl` with mode `0755`, and the
  installed binary reports `zapretd v0.2.0 (go1.26.3 darwin/arm64)`.
* The **resolver contract**, which is the whole point of the layout choice: a `nekotui` binary placed
  in a staged `versions/<v>/` directory resolves `<exe_dir>/bin/zapretd` and reports it `available`
  with version `v0.2.0`. The installer and the product agree on the location, demonstrated rather than
  assumed.
* Idempotency (a second run reports "already installed and unchanged"), `--uninstall`, `--dry-run`, and
  the refusal when the application is not installed.
* `scripts/prepare-release-metadata.sh` publishes the zapret scripts byte-identically, executable, and
  present in `checksums.txt`.

The Windows script has **not** been executed — this host is macOS and no PowerShell is installed, so its
syntax was reviewed by hand only. That is recorded rather than implied.

---

## 6. Commit state

`feat(zapret, delivery): ship the engine through an opt-in installer and make the TUN exclusion uniform`

---

## 7. Where this leaves the track

The next slice is Z5's own list, in dependency order, and it is one slice rather than four:

1. a catalog reader for `AppPaths::zapret_catalog_dir` plus the `Zapret` group projection (§8.1);
2. `neko-control` apply/stop, calling the already-tested `RuntimeHandle::zapret_apply`;
3. `neko-api` `/v1/zapret/*` plus the SSE event;
4. the header control from §3, which is small once 1–3 exist.

The macOS `zapretd` path still has **never been executed against a real daemon** — Z4's exit criterion
and Z3's remain undemonstrated for want of a privileged runner. That is unchanged by this slice and is
the single largest outstanding risk on the track.

---

## 8. The end-to-end slice: the chain below the UI

This section was added after §1–§7, and it is the answer to a question the earlier slice did not ask:
*is the raw tier actually runnable on a developer's own machine?* Four capabilities were named in
ADR-0031 as missing; building them turned up a fifth that no component was responsible for. ADR-0032
records the decisions.

### 8.1 The §9.4 tester exists now

`neko-runtime::zapret::tester` — item 1 of §1's table, "not started" until this slice — implements the
probe set and the rate-limit. Its endpoint set mirrors Flowseal's `utils/test zapret.ps1` /
`utils/targets.txt` (Discord, YouTube including `redirector.googlevideo.com` and `i.ytimg.com`, Google,
Cloudflare), with one deliberate difference: the upstream script's lightest checks stop at connect, and
the failure this subsystem exists to defeat happens *after* the handshake, so every probe issues a real
ranged GET.

`ZapretStrategySummary` gained `last_test_at_ms` so the 60-second window survives a process boundary —
without it, `nekotui zapret test` would probe every time it was called, which is precisely the shape
§9.4's rate-limit exists to prevent. Probes go out with `no_proxy()`: a probe that travelled through
the system proxy would report the proxy's health and call it the strategy's.

### 8.2 The control layer and the CLI

`neko-control::ZapretService` is the layer §14.1 assigns to "the control layer": `catalog`, `active`,
`import`, `import_directory`, `resolve`, `enable`, `disable`, `test`, `capture`, plus a `read_only`
constructor with no runtime, so a diagnostic runs while a TUI owns the runtime — which is the only
moment a diagnostic is worth having. It reaches the engine **only** through
`RuntimeHandle::zapret_apply`, because the coordinator is the only thing that can enforce §1 п.11's
exclusion against TUN.

`nekotui zapret {status,import,list,enable,stop,test,capture}` drives it. The CLI is the delivery
vehicle for this slice: it makes the same calls a UI will, so the chain is testable now, on a real
machine, without spending the header-control and `neko-api` work first (ADR-0032 decision 5).

### 8.3 The gap nobody owned: a released strategy set could not be imported

Measured, not reasoned. All 22 strategies in the pinned Flowseal corpus reference
`list-general-user.txt`, `list-exclude-user.txt` and `ipset-exclude-user.txt`. **The upstream release
does not ship them** — `service.bat`'s `load_user_lists` creates them on first run, because they hold
the lists the user edits. The importer refuses a `.bat` whose asset it cannot resolve, by design. The
result was 22 failures for the same three names and an empty catalog.

`ZapretService` now materialises them before converting, into
`AppPaths::zapret_user_lists_dir()`, empty, never overwriting, searched last, and **announced** when it
creates them. The names are one public constant (`neko_import::zapret::USER_LIST_NAMES`) shared with the
golden tests. `--assets DIR` extends the search path (appended, never prepended) so the committed
corpus, which keeps scripts and payloads in separate directories on purpose, is importable offline.

### 8.4 Verification, and the boundary

`crates/neko-control/tests/zapret_slice.rs` imports the whole committed corpus through the same service
the CLI uses, asserts all 22 convert, and checks the group kind, the catalog, resolution by id and by
name, and the capture report. It stops at the engine boundary deliberately: a test must not install a
system daemon.

| Gate | Result |
|---|---|
| `cargo test --workspace --locked --no-fail-fast` | green; `zapret_slice` adds 3, `neko-control` 2, `nekotui` unchanged at 5 |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo clippy` on the four touched crates | no new findings in any changed file |
| `just zapret-dev-status` on macOS arm64 | resolves `zapretd v0.2.0` through the env override; the daemon is correctly reported `not installed` |

Executed by hand on this host: `just zapret-dev-engines` fetched and verified the macOS engine, and
`nekotui zapret status` produced the full report. **Not executed:** `enable`, and therefore the daemon
install, the engine start, the probe and the capture report against a live engine. That is the
privileged boundary — the first `enable` writes root-owned plists into `/Library/LaunchDaemons` and runs
`launchctl bootstrap system` behind one authorization dialog — and it is the user's to cross. The
procedure is `docs/zapret-dev-runbook.md`.

### 8.5 Still outstanding

* `neko-api` `/v1/zapret/*` and the SSE event — untouched.
* The header control (§3) — designed, not built.
* The Windows `winws` supervisor — unchanged from §1.
* Z3's and Z4's exit criteria remain undemonstrated: still no run against a real `nfqws` or `zapretd`.


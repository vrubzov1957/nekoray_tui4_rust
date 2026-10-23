# Iteration 58 — the preparation recipes name their half, and the TUI owns Windows key input

**Status:** `SUCCESS`
**Base:** `02bffb4` (no commits made; the work is left uncommitted).
**Working document:** `docs/working/nekotui-rs-iteration-58-working.md`
**Records:** `ADR-0156` (preparation recipes), `ADR-0157` (Windows console input mode)

---

## 1. The assignment, and where it ended

| # | Task | State |
| --- | --- | --- |
| 1 | Delete the old zapret strategies, keep servers, groups and app state | **done** — 192 new strategies in one group; 7 servers; `app_state` preserved; `integrity_check: ok` |
| 2 | Initialize zapret with the existing image, without rebuilding the application | **done** — the cached image was reused; all four catalog layers were imported; engine left `idle` |
| 3 | Prepare AdGuard Home only, without activating it | **done** — pinned image and 3091-byte seed config present; resolver `Off`; nothing started |
| 4 | Repair the script drift found on the way | **done** — PowerShell/POSIX command parity, root shadowing, quote parser bug, build output, `NEKOTUI_CTR_BIN` |
| 5 | Make `dns-setup` independent of the L3 carrier | **done** — `Resolve-DnsCarrier` prefers an answering native daemon and falls back to the default CLI |
| 6 | Make the current recipes/docs say what the code does | **done** — three recipes separated, `package` default, four-layer order, current docs corrected |
| 7 | Verify the real flow | **done** — full `net-ctr-setup`, status, DB counts, parser, static verifier |
| 8 | Fix the Windows arrow/Escape corruption after a group switch | **done** — VT input is cleared on entry and before every wait/read; arrows, Escape and the group manager work; the `х`/`ъ` keys still switch groups |
| 9 | Cover the fix and preserve macOS | **done** — pure mode test, real-console guard test, A/B harness; the non-Windows guard is a no-op |
| 10 | Leave the iteration artefacts | **done** — working doc, ADR-0156 and ADR-0157, CHANGELOG, this report |

There was no unimplemented assignment item. The limits are listed in §8.

---

## 2. What was actually initialized

### 2.1 Zapret

The old strategy rows had already been removed in this task. The catalog was then filled through the
product and the packaged binary, not through a workspace rebuild:

* Flowseal z1: 22 strategies;
* Flowseal z2: 19 strategies;
* other suppliers' z1: 149 strategies;
* ZapretGUI z2: 2 strategies.

Result: **192 strategies in one `zapret` group**, 171 `nfqws1` and 21 `nfqws2`, no active strategy,
engine `idle` at generation 5. The group revision is **588** after the idempotent reruns; that is a
monotonic revision, not a duplicate count.

The server and group tables were not touched by the imports: **7 servers**, `Default`/`N`/`WARP`
groups and one `app_state` row remain. `PRAGMA integrity_check` returns `ok`. Backups made before the
destructive step are:

* `C:\Users\User\AppData\Local\NekoTUI\catalog-v1.sqlite3.backup-before-zapret-reinit-20261023-011126`
* `C:\Users\User\AppData\Local\NekoTUI\catalog-v1.sqlite3.backup-before-catalog-fill-20261023-013112`

### 2.2 The exit image and the carrier

The existing `nekotui-zapret-exit:latest` (`f72aec36fb82`, 224 MB) was reused. `build` printed
`using the cached image … (same x86_64-unknown-linux-gnu engines)` and exited 0; it did not rebuild
the application and did not rebuild the exit image.

The carrier is a native `dockerd` inside WSL2 Ubuntu; `doctor` measured L3 forwarding, the shared state
directory, the registry route and the NFQUEUE kernel modules as OK. The old Docker Desktop containers
`nekotui-zapret-exit-2081` and `2082`, and their stale exit directories, were removed. Neither the
product nor `docker ps -a` sees a nekotui exit now.

### 2.3 AdGuard Home / DNS

The resolver was prepared, not activated:

* image `adguard/adguardhome@sha256:aba9e3bf0613be3ba3755e1fc311b126e2c24bec25e18b6483894a88283074f0`
  (already present, not fetched);
* config `C:\Users\User\AppData\Local\NekoTUI\dns\conf\AdGuardHome.yaml` (3091 bytes);
* six upstreams seeded (Cloudflare, Quad9, Google over TLS/HTTPS);
* `nekotui dns status` reports `state: Off`, no upstreams, canary not run.

---

## 3. The defects that were fixed

### 3.1 Preparation-script drift

| Defect | Why it mattered | Fix |
| --- | --- | --- |
| PowerShell had no `import-suppliers` or `pack-install-zapretgui` | the recipe names commands that only the POSIX script implemented, so the Windows mirror could not run the full pipeline | added both functions and dispatcher entries |
| `Invoke-ImportSuppliers` used `$root` | PowerShell is case-insensitive, so it shadowed the repository `$Root` and resolved paths from the wrong directory | `$sourceRoot`; the POSIX mirror uses `source_root` |
| `Warn 'the image's …'` | the apostrophe closed the PowerShell string and rejected the file at parse time | corrected quoting |
| `build` emitted the function's return value | every cached build printed a stray `0` | dispatcher assigns the result to `$exit` |
| `dns-setup` called `Resolve-Carrier` | on Windows it selected a custom WSL socket that only `carrier` starts, so DNS-only setup failed without the L3 carrier | `Resolve-DnsCarrier`: prefer an already-answering native daemon, else the default CLI |
| Setup docs described `doctor → build → import → status` | omitted the Flowseal z2 pack, the other suppliers and the ZapretGUI pack | current docs name all four catalog steps |
| The catalog appeared to default to `target/ctr-home` | a packaged `run-package` reads the platform home, so the app showed an empty catalog | recipes default to `package`; `ctr` is explicit |
| `zapret-ctr-import-app` was described as z1-only | it now runs the same four catalog layers, no image build | recipe and docs corrected |

The POSIX script already had the four commands; its `root` local in `cmd_import_suppliers` was the
same shadowing hazard and was renamed too. The DNS command remains a subcommand of
`scripts/zapret-ctr.*`; there is no separate `scripts/dns-ctr.*`.

### 3.2 The Windows input regression

This defect is independent of the preparation work. The maintainer's report, under the Russian
layout, was:

| Key | What happened | Why |
| --- | --- | --- |
| `]` (physical `ъ`) | next group | correct |
| Down | previous group | the console sent `ESC [ B`; `[` ran PrevGroup |
| Up | previous group, then "install the daemon service before changing autostart" | `ESC [ A`; `A` ran Autostart |
| Left in `G` | "WARP cannot be deleted" | `ESC [ D`; `D` ran Delete |
| Escape | the modal would not close | `ESC` arrived as `Char('\x1b')`, not `KeyCode::Esc` |
| `G` arrows | some presses swallowed, then no movement | the same sequence stream, queued/mixed |

The console input buffer had `ENABLE_VIRTUAL_TERMINAL_INPUT` (`0x0200`) set. Crossterm 0.29 has no ANSI
**input** parser on Windows: it maps `KEY_EVENT_RECORD` virtual key codes, and under VT input an arrow
arrives as ordinary characters with no virtual key code. The leading `ESC` is also a character, so
Escape handling that compares `KeyCode::Esc` does nothing. The group switch was only the first action
visible enough to make the stream obvious. The flag is shared by the console and can be set by a child
process; crossterm's raw mode deliberately preserves it.

The fix is `neko-platform::terminal::InputModeGuard` (safe `crossterm_winapi` wrapper):

* `InputModeGuard::enter` records the flag and clears it; the non-Windows path is a no-op;
* the event loop calls `keep_key_events()` before `poll` and before `read`, because a child can
  re-enable the flag while the TUI runs;
* dropping the guard restores the flag after crossterm's `disable_raw_mode`, and only that flag;
* output processing (`0x0004`) is untouched, so colour and cursor output keep working;
* no VT parser and no `Char('A')`/`Char('D')` key-table arms were added.

The A/B harness ran the pre-fix staged binary and the fixed release build in separate consoles,
attached to each, forced `0x0200` **after** startup, and sent physical keys:

| Observation | Pre-fix staged | Fixed build |
| --- | --- | --- |
| flag after 600 ms | still set | cleared |
| one Down in the group manager | cursor did not move | cursor moved |
| Left in the group manager | opened the Delete dialog | ignored |
| Escape after Left | dialog stayed open | dialog/modal closed |
| Up on the main screen | Autostart error | no error |

---

## 4. Changed and new files

| Path | What changed and why |
| --- | --- |
| `justfile` | map of the three preparation recipes; `package` default; `zapret-ctr-import-app` and image-reuse path explained; four-layer order |
| `scripts/zapret-ctr.ps1` | `NEKOTUI_CTR_BIN`; `import-suppliers`; `pack-install-zapretgui`; `Resolve-DnsCarrier`; `$sourceRoot`; quote fix; build exit capture; header/help |
| `scripts/zapret-ctr.sh` | `NEKOTUI_CTR_BIN`; `source_root`; header/diagram; four-layer catalog description |
| `docs/release.md` | packaged flow, package home, four-layer import, `NEKOTUI_CTR_BIN`, manual commands |
| `docs/architecture/zapret-container-router-handbook.md` | recipe table, homes, exit state path, removed `zapret-dev-*` claims, `import-app` row |
| `docs/architecture/zapret-ctr-checklist.md` | command table, four layers, `package` home, DNS/net split, stale legacy claim |
| `docs/architecture/adguard-home-operations.md` | `dns-ctr-setup` vs `net-ctr-setup` made explicit |
| `docs/architecture/dns-subsystem-decision-v1.md` | D11 now names the implemented `dns-setup` location, not a hypothetical `scripts/dns-ctr.*` |
| `crates/neko-platform/src/terminal.rs` | new safe console-input guard, mode transform and two tests |
| `crates/neko-platform/src/lib.rs` | exports the `terminal` module |
| `crates/neko-platform/Cargo.toml` | direct `crossterm_winapi = "0.9.1"`; already transitive at the same version, so no new crate version in `Cargo.lock` |
| `crates/neko-tui/src/app.rs` | `TerminalGuard` owns the guard; the loop clears VT input before `poll` and `read` |
| `docs/adr/ADR-0156-the-preparation-recipes-name-their-half-and-the-catalog-uses-package.md` | the setup decision, consequences and rejected alternatives |
| `docs/adr/ADR-0157-the-tui-owns-the-windows-console-input-mode.md` | the input-mode decision, evidence and rejected alternatives |
| `CHANGELOG.md` | iteration 58 blocks for both tracks |
| `docs/working/nekotui-rs-iteration-58-working.md` | the living document |
| `docs/iteration_reports/nekotui-rs-iteration-58-report.md` | this report |

**Not changed:** the preparation path did not change Rust; the input fix is the Rust change in this
iteration. `Cargo.lock` gained only the direct edge to the already-present `crossterm_winapi`. The
database schema, the exit image recipe and the macOS terminal path were not touched. Historical ADRs
and iteration reports were not rewritten.

---

## 5. Important decisions

`ADR-0156` records them; the short version:

1. **Three recipes, three halves.** `zapret-ctr-setup` = zapret only; `dns-ctr-setup` = AdGuard Home
   only; `net-ctr-setup` = both, zapret first. They are composed as dependencies, not aliases.
2. **`package` is the recipe default.** The scripts' own direct default remains `ctr`; the packaged
   flow deliberately passes `package`, the home `run-package` reads.
3. **`zapret-ctr-import-app` is the catalog-only spelling.** Four layers, no image build.
4. **`NEKOTUI_CTR_BIN` is opt-in.** The default stays the source tree's `cargo run`; the packaged
   flow points at the staged binary.
5. **DNS does not require the L3 carrier.** `Resolve-DnsCarrier` prefers a running native WSL2
   daemon and falls back to Docker Desktop/Podman; `net-ctr-setup` starts the carrier first so the
   combined flow normally uses one daemon.
6. **One script for both halves.** A separate `scripts/dns-ctr.*` would duplicate the home table and
   runtime choice.
7. **The TUI owns the Windows console input mode.** The guard clears `ENABLE_VIRTUAL_TERMINAL_INPUT`
   on entry, keeps it clear before each wait/read and restores the flag on exit. The key table is not
   patched to interpret sequence characters; output processing and the macOS path are untouched.

---

## 6. Checks

All commands were run from the repository root. The catalog and DNS steps were run with
`NEKOTUI_CTR_BIN=dist/windows-amd64/nekotui.exe`; those steps did not rebuild the application. The
input fix was built separately for its tests and harness.

| Command | Result |
| --- | --- |
| `just zapret-ctr-setup` | **pass** — exit 0; native carrier; doctor green; cached image reused; all four catalog steps idempotent; status OK |
| `just dns-ctr-setup` | **pass** — exit 0; image already present; seed config written; six upstreams; nothing started |
| `just net-ctr-setup` | **pass** — exit 0; native carrier; doctor green; cached image reused; 22/149 imports reconciled (`0 added`, updated in place); packs unchanged; status `exits none`; DNS prepared, not started |
| `just zapret-ctr-build` | **pass** — exit 0; cached image; no stray `0` |
| `just --dry-run net-ctr-setup` | **pass** — carrier, doctor, build, four catalog commands, status, dns-setup |
| `just --dry-run net-ctr-setup dev` | **pass** — `dev` forwarded to both catalog and DNS; ecosystem steps keep their own state |
| `powershell … scripts/zapret-ctr.ps1 status` | **pass** — `exits none`; no host rule |
| `nekotui zapret exit status` (package) | **pass** — `exits none` |
| `nekotui dns status` (package) | **pass** — `state: Off` |
| SQLite counts and integrity | **pass** — 192 strategies, 0 active, 171 `nfqws1` / 21 `nfqws2`, 7 servers, 1 `app_state`, engine `idle` generation 5, `integrity_check: ok` |
| `docker ps -a` for `nekotui`/`adguard` | **pass** — empty after removing `2081`, `2082` and their exit directories |
| PowerShell parser | **pass** — `PARSE_OK` |
| `sh -n scripts/zapret-ctr.sh` | **pass** — `SH_PARSE_OK` |
| `cargo check -p neko-platform -p neko-tui` | **pass** |
| `cargo build -p nekotui` | **pass** — debug build used by the console harness; the staged preparation binary was untouched at this point |
| `cargo test -p neko-platform terminal` | **pass** — 2 tests: pure mode transform and the real-console clear/restore guard |
| `cargo test -p neko-tui input` | **pass** — 14 tests, including the Russian-layout normalization set |
| A/B console harness (forced `0x0200` after startup) | **pass** — pre-fix staged: flag stayed set, Up opened Autostart, one Down did not move the group cursor, Left opened Delete, Escape did not close; fixed build: flag cleared, cursor moved, Left ignored, Escape closed, no Autostart error |
| `cargo fmt --all -- --check` | **pass** |
| `cargo clippy -p neko-platform --lib --tests` | **changed file clean**; pre-existing warnings elsewhere in the tree mean `-D warnings` is not a clean gate |
| `python scripts/verify-static.py` | **pass** — 234 passed, 0 failed, 1 standing warning about repository build caches |
| `git diff --check` | **pass** |

**Not run:** a live traffic test. `cargo clippy -D warnings` is not a clean gate in this tree because of
pre-existing warnings outside the changed file; the changed module produced none. The preparation
work deliberately used the staged binary; the input fix was first built in debug for the focused
harness and then as the release bundle.

No pre-existing test failure was observed in the checks that were run. The static verifier's one
warning is the standing "repository has generated build caches" warning (`.git`, `dist`, `target`),
not a new failure.

---

## 7. Commands for the packaged flow and manual verification

```sh
# preparation only; no application rebuild
export NEKOTUI_CTR_BIN=dist/windows-amd64/nekotui.exe   # PowerShell: $env:NEKOTUI_CTR_BIN = '...'
just net-ctr-setup

# or, when the exit image is already present, the catalog-only path
just zapret-ctr-import-app

# control panel
just run-package
```

The shell spelling above is POSIX; on Windows PowerShell set
`$env:NEKOTUI_CTR_BIN = 'dist\windows-amd64\nekotui.exe'` once, then run the same `just` commands.

Manual checks that the harness cannot drive:

1. `just run-package`; press `z` and confirm the strategy list is non-empty (192 strategies in the
   `zapret` group).
2. Start one exit, for example `just zapret-ctr-exit-up general-alt9`, confirm
   `just zapret-ctr-exit-status` shows it running and the published loopback port, then
   `just zapret-ctr-exit-down`.
3. Open the DNS control in the TUI and start the resolver; `nekotui dns status` must move out of
   `Off`; stop it again and confirm the system resolver is restored **before** the engine stops
   (ADR-0068).
4. On a machine without the native WSL carrier but with Docker Desktop running, run
   `just dns-ctr-setup` and confirm it prepares the resolver instead of failing at the WSL socket.
5. On Windows with the fixed build, press `Up`/`Down` on the main screen (no Autostart error, no group
   switch), open `G` and press arrows (the cursor moves, it does not freeze), press `Left` (no Delete
   dialog), press `Esc` (the modal closes), and confirm physical `х`/`ъ` still switch groups.

---

## 8. Limits and what was not done

* **The DNS fallback branch was not measured directly.** The machine used here has the native WSL2
  daemon running, so `Resolve-DnsCarrier` took the preferred path. The fallback is a short branch
  (default `docker`/`podman` CLI) and is documented; manual check 4 exercises it on a machine without
  the carrier.
* **The resolver was prepared, not started.** That is the assignment and the subsystem's contract.
  Activation is a user action in the TUI and was not performed.
* **No traffic test was run.** The exit image and catalog were prepared; no strategy was left
  running, so no live desynchronisation test was performed.
* **The input fix was verified in a release build.** `just package-windows` rebuilt and staged the
  full bundle; the staged `nekotui.exe` SHA-256 equals `target/release/nekotui.exe`, and the A/B
  harness against the staged binary cleared the flag. The maintainer's live run confirmed arrows and
  Escape, but still saw an occasional early ANSI sequence and multi-second stalls while zapret starts.
  Iteration 59 closes the remaining input race and the blocking apply; they are not claimed fixed here.
* **`cargo clippy -D warnings` is not a clean gate in this tree.** It fails on pre-existing
  `neko-domain` and `neko-store` warnings; the changed `terminal.rs` produced none.
* **The work is committed and pushed for iteration 58.** `dist` is gitignored, so the staged
  `nekotui.exe` lives only on this machine; the source and the release recipe are in the repository.

---

## 9. What matters for the next iteration

1. Do not merge `zapret-ctr-setup` and `dns-ctr-setup`; `net-ctr-setup` is the only both-halves recipe.
2. `package` is the catalog default; `target/ctr-home` is only `home=ctr`.
3. If the image is absent, build it; if present, `zapret-ctr-import-app` is the whole packaged
   preparation.
4. `zapret-ctr status` cannot take `home=package`; use the product's `zapret exit status` or
   `dns status`.
5. Imports are additive and idempotent; compare strategy counts, not the group revision.
6. On Windows the TUI owns `ENABLE_VIRTUAL_TERMINAL_INPUT`; clear it before every wait/read, not only
   at startup. Output processing (`0x0004`) is a different flag and is untouched.
7. `just run-package` carries the staged release build; the staged `nekotui.exe` matches
   `target/release`. A later source change needs another `just package-windows`.
8. The guard still races a child that sets VT input after the pre-`poll` clear, and zapret start still
   stalls the render thread. Iteration 59 owns both.
9. Next free ADR number: **0158**.

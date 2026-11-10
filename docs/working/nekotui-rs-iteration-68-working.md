# Working document: iteration 68 — the desync platform on Windows, and two restore bugs

> Document status: **closed** · Opened 2026-11-10 · Closed 2026-11-10
> This document describes the tree as it stands, not the plan. §5 is the progress log; §6 is the
> evidence, including the measurements that decided the zapret question.

## 1. Task

| # | Task item | Acceptance criterion | State |
|---|---|---|---|
| 1.1 | Make the container desync work on Windows again | A `nekotui` exit on this machine answers `www.youtube.com` 200 and a strategy-modified host, the way the macOS reference (`192.168.3.202:2082`) does | done — §5.1 |
| 1.2 | Find out whether the image/build is at fault | The image is the pinned engines and the engine applies the strategy; the carrier is the variable | done — §6.1 |
| 2.1 | `f` must restore a zapret strategy whose name exists on both engines | A snapshot captured from a running exit restores that exit, no `names 2 strategies` skip | done — §5.2 |
| 3.1 | `NEKOTUI_RESTORE=full` must restore after a reboot in daemon mode | No `the composition changed; try again` for an automatic restore | done — §5.3 |

Not in scope, by the user's own correction: the Shift/Caps Lock inversion. It stopped being
reproducible after a terminal restart, and the instruction was to leave the keyboard alone and fix
zapret.

## 2. Initial state

- Branch `main`, base `e1e932f` (iteration 67), working tree clean.
- The live exit `nekotui-zapret-exit-2082` was running on **Docker Desktop**; the native WSL2
  `dockerd` socket `/run/nekotui-docker/docker.sock` did not exist.
- Tester: every strategy `2/9` (Cloudflare and Google, the endpoints no strategy modifies).
- Reference on the LAN: `192.168.3.202:2082` (ALT9 on macOS, Colima) answers `www.youtube.com` 200,
  `i.ytimg.com` 404, `www.google.com` 200 — measured at the start of this iteration.

## 3. What was changed

| File | Change |
|---|---|
| `crates/neko-runtime/src/zapret/carrier.rs` | `ensure_daemon` no longer accepts a carrier that merely answers: a Windows daemon naming `Docker Desktop` is not ready, so the native WSL2 `dockerd` is started (`ADR-0180`) |
| `crates/neko-domain/src/layer.rs` | `LayerExit.engine: Option<EngineFamily>`; `matches` compares the engine when both sides know it (`ADR-0181`) |
| `crates/neko-control/src/layer.rs` | capture records the engine; restore, rollback and LAN re-share name it (`1:`/`2:`); `run_restore` re-plans from the row it was planned from, and the automatic path no longer re-reads the manual row (`ADR-0182`) |
| `crates/neko-control/src/auto_layer.rs` | test-only `LayerExit` literal follows the new field |

No image, no upstream pin and no strategy catalogue entry changed: §6 is why.

## 4. What was deliberately not changed

- **The strategy.** ALT9 is the reference strategy and it works; the tested failures are the carrier.
  No corpus entry, argv or fooling method was edited.
- **The Doctor.** It already identifies a userspace carrier; this iteration fixed the start path
  that ignored the answer, not the detector.
- **The keyboard.** See §1.

## 5. Progress

### 5.1 The desync (task 1)

1. The reference was measured first (`192.168.3.202:2082`): YouTube 200. The local exit gave 000
   with `SEC_E_DECRYPT_FAILURE`.
2. A debug exit on a second queue and port was started from the same bundle with `--debug`. Its log
   shows profile 4 selected for `www.youtube.com`, `hostfakesplit` applied, and the parts sent.
3. A packet capture on the daemon's `eth0` shows the split parts and the `.www.google.com` fakes
   leaving the machine, the server ACKing the ClientHello and answering with its handshake — so the
   desync reached the wire, and the failure was that the **server built its handshake from the fake
   segment**: Docker Desktop's userspace stack inserted it into the stream. This is exactly the
   mechanism `zapret-container-carrier-verdict.md` §2 records, and `ADR-0165` records as unsolved.
4. The native `dockerd` was started and the same bundle run on it: `www.youtube.com` **200**,
   `i.ytimg.com` **404**, `www.google.com` **200**. No strategy change was involved.
5. The bug in the product was then found: `ensure_daemon` returned Docker Desktop because it
   answered, so the native start never ran. Fixed per `ADR-0180`; `cargo check -p neko-runtime`
   passes.
6. The live exit was moved to the native daemon (same bundle, labels, port 2082) and re-measured
   from the host: 200 / 404 / 200 / 404.

### 5.2 The snapshot (task 2)

`LayerExit` now carries `engine`, capture fills it from `ZapretExitRow.engine`, and every restore
path passes an engine-qualified selector (`1:…`/`2:…`) to `enable_at`/`exit_share`. A row without
an engine keeps the bare name, so old snapshots behave as before.

### 5.3 The boot restore (task 3)

`run_restore` takes the row it was planned from. The automatic restore (`NEKOTUI_RESTORE=full` on
daemon start) compares against that row; the manual restore still re-reads the saved snapshot, which
is the race `T1` exists for. `ADR-0182`.

A dedicated test was then added (`auto_restore_re_plans_from_the_auto_snapshot`): an auto row with
SOCKS off against a manual row with SOCKS on, driven through the crate-private `restore_auto_layer`.
It required `Finished` with no error, and it was confirmed to fail with the old `T1` — the failure is
the user's own `StaleRevision: the snapshot's composition changed after the confirmation` — so it is
a regression test and not a description of the new code.

### 5.4 The cold re-seed of the package catalog (follow-up)

1. Backup: `catalog-v1.sqlite3.backup-before-reseed-20261110-183557` (SQLite backup API, so the WAL
   is included).
2. The 192 `zapret_strategies` rows were deleted and the engine slot cleared the way
   `zapret_delete` clears it — `active_strategy_id`/`last_strategy_id`/`engine`/`pid` to NULL,
   `status='idle'` — then `PRAGMA foreign_key_check` was empty. The `zapret` group row was kept, so
   the catalog's position did not move.
3. `just net-ctr-setup` rebuilt the ecosystem: native carrier (already up) → doctor (L3 forwarding
   ok) → **image rebuilt** (`sha256:cb03441e…`) → `import` (22) → `pack-install` (19 + 59 assets) →
   `import-suppliers` (149) → `pack-install-zapretgui` (2 + 60 assets) → status → AdGuard half.
4. Result: 192 rows again, same 171/21 split, no duplicate `(group, name, engine)`, and the
   product (`zapret list`) prints `192 strategies in 1 group`.
5. The exit was recreated **by the product**, not by hand: `just zapret-ctr-exit-up 'general ALT9
   [flowseal]' 2082` started it on the rebuilt image, and the host measured 200 / 404 / 200 / 404.
6. A second `just net-ctr-setup` was idempotent (ZapretGUI pack: `добавлено 0, заменено 0, без
   изменений 2`), which is the property the recipe claims.

The first run of the recipe crashed `just` itself with SIGSEGV right after the image build (exit
139); the same command then completed to exit 0, and the steps run individually through the same
PowerShell script gave identical results. Recorded as an environment one-off, not a seeding defect.

### 5.5 The boot restore without the interface (follow-up)

1. The question was whether the restore that appears a few seconds after opening
   `start_nekotui_sticky.cmd` is the daemon's own or a reaction to the interface. The logs answer it:
   the ONLOGON task started `nekotuid-background.exe` at 18:58:13, `layer.restore_started auto=true`
   ran at 19:00:05, and `nekotui.exe` — the interface — started at 19:00:06. The restore was already
   in flight; the interface only watched it. Nothing to add there: `NEKOTUI_RESTORE=full` already is
   the lazy, daemon-side behaviour, and the TUI opens nothing that starts it.
2. Same logs, different defect: the restore finished `zapret=1` at 19:02:11 but created the exit on
   **Docker Desktop** and YouTube through 2082 answered `000`. Three causes, all Windows-only:
   `ensure_wsl_daemon` knew a distribution only from `NEKOTUI_CTR_WSL_DISTRO` (absent in a Task
   Scheduler action) or from the *running* list (empty after a boot); the bootstrap script was passed
   as an `wsl.exe` argument and arrived mangled (`sh: 7: [: Illegal number:`, measured with the same
   argument); and the script backgrounded `dockerd` and exited at once, so WSL tore the session — and
   the still-initialising daemon — down (empty log, no socket, no process).
3. Fixed in `carrier.rs` (`ADR-0183`): the default distribution from `wsl -l -v` (the `*` row) is a
   single last candidate; the bootstrap is written to `sh -s` on stdin, and it polls the socket for up
   to 20 s before exiting, which is what keeps the session alive long enough for `dockerd` to attach.
   `CARRIER_WAIT` in `auto_layer.rs` gained `60` and `90` seconds for a cold login.
4. Verified twice against the reference machine, with no `NEKOTUI_CTR_*` variables set: with Ubuntu
   running but its native daemon stopped, and with **every** distribution stopped. Both times the log
   says `the native WSL dockerd is up distro=Ubuntu`, the exit is created on the native daemon, and
   the host measures YouTube **200** / `i.ytimg` **404** through 2082.
5. New unit test `the_default_wsl_distro_is_the_starred_row` covers the parser (a localized header is
   not a name; Docker Desktop's distribution is refused; a stopped default is still the default).

## 6. Evidence

### 6.1 The carrier, measured

| | Docker Desktop | native WSL2 `dockerd` |
|---|---|---|
| `www.youtube.com` | 000, `SEC_E_DECRYPT_FAILURE` | **200** |
| `i.ytimg.com` | 000 | **404** |
| `www.google.com` | 200 | **200** |
| nfqws profile | 4, `hostfakesplit` sent | 4, `hostfakesplit` sent |

The engine, argv, image and bundle are identical in both columns. The image is therefore not the
fault, and no rebuild was due for this symptom (the image does carry the iteration-67 pins: `nfqws`
v72.13, `nfqws2` 1.0.6, `sing-box` 1.14.4).

### 6.2 Gates run

| Gate | Result |
|---|---|
| `cargo check -p neko-runtime --locked` | pass |
| `cargo check -p neko-control --locked` | pass |
| `cargo fmt --all -- --check` | pass |
| `cargo test -p neko-domain --lib` | 145 passed |
| `cargo test -p neko-runtime --lib zapret::` | 214 passed |
| `cargo test -p neko-control --lib` | 173 passed, 1 ignored |
| `cargo test -p neko-control --test layer_slice` | 19 passed |
| `python3 scripts/verify-static.py` | 238 passed, 0 failed, 1 warned (no build caches) |
| `just net-ctr-setup` (cold re-seed) | exit 0 — 192 strategies, then a second run idempotent |
| `just zapret-ctr-exit-up` from the re-seeded catalog | exit started, YouTube 200 / `i.ytimg` 404 |
| `nekotui zapret exit up` with no `NEKOTUI_CTR_*` and Ubuntu stopped | native `dockerd` started by the product, YouTube 200 / `i.ytimg` 404 |

## 7. Limitations

- The automatic-restore test carries its own service fixture inside `layer.rs`, because
  `restore_auto_layer` is crate-private and the integration suite only reaches the public
  `restore_layer`. It duplicates the slice fixture's shape; sharing it would need a test-only public
  module.
- `discord.com` answers 000 through both the local exit and the macOS reference; that is the network
  and the strategy's Discord profile, not this iteration.
- The native `dockerd` is started by the product only on a path that starts an exit (`ADR-0165`);
  a machine that only reads status still sees whatever carrier answers.
- A WSL distribution that is **not** the default is still found only when something runs there or
  when `NEKOTUI_CTR_WSL_DISTRO` names it (`ADR-0183`). Persisting the ecosystem's choice in the
  configuration is the next step if a machine ever needs it.

### 5.6 Version = finished iteration

`[workspace.package] version` is now `0.1.68` (`0.1.<iteration>`, `ADR-0184`). One edit: every crate
inherits it (`version.workspace = true`), binaries embed `CARGO_PKG_VERSION`, `Cargo.lock` and
`project.json` follow. Test fixtures (`app_version: "0.1.2"` in the slice tests,
`test-install-sh.sh`) were intentionally not touched — they test the mechanism, not the number.
Measured: `nekotui --version` and `nekotuid --version` both `0.1.68`; verify-static 238/0/1.

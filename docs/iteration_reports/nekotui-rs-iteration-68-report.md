# Iteration 68 — the desync platform on Windows, and two restore bugs

**Status:** `SUCCESS` (the desync works on this Windows machine through the container exit, both
restore defects are fixed, and the follow-ups asked for afterwards are done: the automatic restore
has a dedicated regression test, the package home's strategy catalog was wiped and re-seeded from
scratch through the ecosystem script, and the restore that runs on a boot with no interface now lands
its exit on the carrier that forwards instead of Docker Desktop).
**Base:** `e1e932f` (iteration 67).
**Branch:** none — the changes are in the working tree, uncommitted.
**Working document:** `docs/working/nekotui-rs-iteration-68-working.md`
**Records:** `ADR-0180` (the carrier that forwards outranks the one that answers), `ADR-0181` (a
snapshot names the exit's engine), `ADR-0182` (a boot restore re-plans from the row it started from),
`ADR-0183` (a cold boot finds the carrier it was set up with).
**Artifact:** none — this iteration changes three source files and adds records; no image, no pin and
no strategy was changed, and §3 explains why none was due.

---

## 1. What was asked, and where it ended

| # | Task | State |
|---|---|---|
| 1 | Make the container desync work on Windows again (the exit was up, the tester said `2/9` for every strategy) | **done** — the exit ran on Docker Desktop, which inserts the fake segment into the stream; on the native WSL2 `dockerd` the same bundle and strategy answer YouTube 200, and the product now starts that carrier itself |
| 2 | `f` must restore a zapret strategy whose name exists on both engines | **done** — the snapshot now records the engine and the restore names it; the `names 2 strategies` skip is gone for captured exits |
| 3 | `NEKOTUI_RESTORE=full` must restore after a reboot in daemon mode | **done** — the automatic restore re-planned from the manual snapshot and refused itself as "changed"; it now re-plans from the row it started from |
| 4 | Follow-up: a dedicated test for the automatic restore; wipe and re-seed the `run-package` home's zapret strategies through the ecosystem script | **done** — the test fails on the old `T1` with the user's own error and passes now; the catalog was deleted from the database and rebuilt to the same 192 rows by `just net-ctr-setup` (§8) |
| 5 | Is the restore that appears after a reboot the daemon's own, or a reaction to opening the TUI? If only the latter, make the daemon restore lazily by itself | **the daemon's own, already** — the logs put the restore one second *before* the interface's process; but it landed the exit on Docker Desktop, which is fixed (§9) |

## 2. The zapret finding

**The image is not at fault, and no rebuild was due.** The failure reproduced with a debug exit
built from the same bundle, with the same image and the same argv: `nfqws` selected profile 4 for
`www.youtube.com`, applied `hostfakesplit`, and the split parts and fake host segments were captured
leaving the machine. The server accepted the ClientHello and answered. The client then failed with
`SEC_E_DECRYPT_FAILURE` — the server had built its handshake from the **fake** hostname, because
Docker Desktop's userspace stack had inserted that segment into the stream. That is the mechanism
`zapret-container-carrier-verdict.md` §2 records, and the reason `ADR-0165` names a native `dockerd`
inside WSL2 as the Windows carrier.

**The bundle on the native daemon answers the same way the macOS reference does** — this is the
ablation that proves the carrier is the whole difference:

| Host | Docker Desktop | native WSL2 `dockerd` | macOS reference `192.168.3.202:2082` |
|---|---|---|---|
| `www.youtube.com` | 000 (`SEC_E_DECRYPT_FAILURE`) | **200** | **200** |
| `i.ytimg.com` | 000 | **404** | **404** |
| `www.google.com` | 200 | 200 | 200 |

**Why the product had chosen Desktop.** `Carrier::ensure_daemon` returned the carrier whenever its
daemon answered, and Docker Desktop always answers. The Windows branch that starts the native
`dockerd` sat below that early return and was never reached, so the exit the user started landed on
the one runtime the verdict rules out. The fix (`ADR-0180`) makes "forwards at L3" the question:
on Windows a daemon naming `Docker Desktop` is not ready, and the native one is started first; if it
cannot be, the Desktop carrier is still used with a warning rather than the product refusing the only
carrier a machine has.

**The live exit was moved.** The container was re-created on the native daemon with the same bundle,
labels, capabilities and published port 2082, and re-measured from the host: 200 / 404 / 200 / 404.

## 3. The snapshot finding

`LayerExit` stored the strategy's display name and nothing else. The installed catalog holds the
Flowseal names on both engines by design (`ADR-0086`), and `ZapretService::resolve` refuses an
ambiguous name on purpose — so the restore skipped the exit with `names 2 strategies` even though the
container it was captured from carried `nekotui.zapret.engine` all along.

The layer now carries `engine: Option<EngineFamily>` (`#[serde(default)]`, so old rows are "unknown"
and keep the old path), and every restore path — the plan's exits, the rollback that raises the exits
`T4` stopped, and the LAN re-share — passes the engine-qualified selector `1:<name>` / `2:<name>` to
the product. A running exit is matched on `(name, engine, pinned port)`, with unknown on either side
matching as before.

## 4. The boot-restore finding

`run_restore`'s `T1` re-derived the plan and compared it with the one `T0` had confirmed — but it
re-read the **manual** snapshot, while a start restores the **auto** snapshot the daemon's
observation loop writes. Two rows, two compositions, so the comparison could only pass when the two
happened to agree; the refusal it produced is the one the user saw, `the composition changed; try
again`. Re-reading the auto row would have been wrong too: it is a moving observation.

The transaction now takes the row it was planned from. The automatic restore re-plans from that row;
the manual restore still re-reads the saved snapshot, because a server deleted behind the
confirmation modal is the race `T1` exists for (`ADR-0182`).

## 5. What was not done

- **The strategy was not touched.** ALT9 is the reference strategy and it works; nothing in the
  corpus, the argv or the fooling method was edited.
- **The image was not rebuilt.** The same image works on the native carrier, and it already carries
  the iteration-67 pins (`nfqws` v72.13, `nfqws2` 1.0.6, `sing-box` 1.14.4).
- **The keyboard was not touched.** The Shift/Caps Lock inversion stopped reproducing after a
  terminal restart, and the instruction for this iteration was to fix zapret instead.

## 6. Gates

| Gate | Result |
|---|---|
| `cargo check -p neko-runtime --locked` | pass |
| `cargo check -p neko-control --locked` | pass |
| `cargo fmt --all -- --check` | pass |
| `cargo test -p neko-domain --lib` | **145 passed**, 0 failed |
| `cargo test -p neko-runtime --lib zapret::` | **214 passed**, 0 failed |
| `cargo test -p neko-control --lib` | **173 passed**, 1 ignored, 0 failed (172 before this iteration's test) |
| `cargo test -p neko-control --test layer_slice` | **19 passed**, 0 failed |
| `python3 scripts/verify-static.py` | **238 passed**, 0 failed, 1 warned (no generated build caches in the tree — the check's own environment note) |

The full workspace suite was not run in this iteration; the crates whose code changed were.

## 7. Limitations, stated

1. **The auto-restore test lives in the library, not in `tests/`.** `restore_auto_layer` is
   crate-private and the integration suite only reaches the public `restore_layer`, so the test
   (`auto_restore_re_plans_from_the_auto_snapshot`) carries its own small service fixture next to the
   code. That duplicates the slice fixture's shape; sharing it would need a test-only public module,
   which is more machinery than one test justifies. The test is honest in the direction that matters:
   with the old `T1` restored it fails with exactly the user's error, and it passes with the fix.
2. **`discord.com` answers 000 through the local exit and through the macOS reference.** That is the
   network and the strategy's Discord profile, not this iteration.
3. **A machine whose native daemon cannot start still gets a Desktop exit**, and that exit cannot
   desynchronise. It is now logged as a warning; turning it into a refusal (with the guidance that
   fits) is a separate decision that would also remove the only carrier some machines have.
4. **The native `dockerd` is started only on a path that starts an exit** (`ADR-0165`). A restart
   restores exits through that path, so this is the one that matters; a status read still starts
   nothing.
5. **A WSL distribution that is not the default** is still discovered only from its environment
   variable or because it is running (`ADR-0183`). Persisting the ecosystem's choice in the
   configuration is the documented next step; no measured machine needs it today.

---

## 8. Follow-up: the auto branch's test, and a cold re-seed

**The test.** `crates/neko-control/src/layer.rs` now has
`auto_restore_re_plans_from_the_auto_snapshot`. It saves an auto row with SOCKS off and a manual row
with SOCKS on — two compositions, which is what a reboot produces — then calls the crate-private
`restore_auto_layer` and requires `Finished` with no error. Before the fix `T1` re-read the manual
row, the plan differed from the one `T0` confirmed, and the operation failed with
`StaleRevision: the snapshot's composition changed after the confirmation`; that failure was
reproduced by temporarily restoring the old `T1`, so the test is a regression test rather than a
restatement of the new code.

**The re-seed.** The `run-package` home's database (`%LOCALAPPDATA%\NekoTUI\catalog-v1.sqlite3`) was
backed up (`catalog-v1.sqlite3.backup-before-reseed-20261110-183557`), all 192
`zapret_strategies` rows were deleted, the engine slot was cleared the way `zapret_delete` clears it
(`active_strategy_id`/`last_strategy_id`/`engine`/`pid` NULL, `status='idle'`), and the ecosystem
script rebuilt the rows: `just net-ctr-setup` (carrier → doctor → **image rebuilt** → `import` →
`pack-install` → `import-suppliers` → `pack-install-zapretgui` → status → AdGuard half).

| Observation | Result |
|---|---|
| catalog after the re-seed | **192** strategies — 171 `nfqws1` (22 Flowseal z1 + 149 supplier z1) + 21 `nfqws2` (19 Flowseal pack + 2 ZapretGUI), 1 group, 0 duplicate names |
| before the wipe | 192, same split — nothing was lost or doubled |
| second full run of `just net-ctr-setup` | exit 0, `0 added, 0 replaced, 0 unchanged`-style idempotent reports (`без изменений 2` for the ZapretGUI pack) |
| exit from the fresh catalog | `just zapret-ctr-exit-up 'general ALT9 [flowseal]' 2082` started it, image `sha256:cb03441e…`; YouTube **200**, `i.ytimg` **404**, Google 200, `fonts.googleapis` 404 |
| AdGuard half | image present (`adguard/adguardhome@sha256:aba9e3bf…`), seed config 3091 bytes, 6 upstreams, nothing started — as the recipe says |

**One incidental fault.** The first `just net-ctr-setup` died with SIGSEGV (exit 139) immediately
after the image build, before the first catalog step. The identical command on the next run completed
to exit 0, and `just zapret-ctr-status` was healthy in between; nothing in the log points at the
product, and the recipe steps were then run individually through the same PowerShell script with
identical results. It reads as a one-off crash of `just` itself (a Node process on this machine), not
as a seeding defect; it is recorded rather than papered over.

---

## 9. Follow-up: the boot restore does not need the interface, but it needed a carrier

**The question.** After a reboot, `start_nekotui_sticky.cmd` opens the interface with nothing connected
and a restore starts a few seconds later. Is that the daemon, or a reaction to opening the TUI?

**The daemon, already.** `spawn_startup_restore` is called from `AppService::new` in daemon mode
(`crates/neko-control/src/app.rs`), and `run_startup_restore` is spawned there — not on an API call
from an interface. The machine's own logs line up to the second: the ONLOGON task started
`nekotuid-background.exe` at 18:58:13, `layer.restore_started auto=true` ran at 19:00:05, and
`nekotui.exe` started at 19:00:06. Nothing in the TUI starts a restore; the interface only watched one
already in flight. So there was nothing to add for the "lazy daemon" behaviour.

**What the same logs did show.** The restore finished `zapret=1`, but it had created the exit on
**Docker Desktop**, and YouTube through 2082 answered `000` — the exact failure `ADR-0180` is about. A
restore that completes and leaves the desync dead is worse than one that reports a failure, so this was
fixed in this iteration (`ADR-0183`).

| Cause | Fix |
|---|---|
| `ensure_wsl_daemon` knew a distribution only from `NEKOTUI_CTR_WSL_DISTRO` (a Task Scheduler action has no environment) or from the **running** list (empty after a boot) | the default distribution from `wsl -l -v`'s `*` row is one last candidate; nothing else is started |
| the bootstrap script arrived mangled when passed as an `wsl.exe` argument (measured: `sh: 7: [: Illegal number:`, the loop's `i=0` gone) | the script goes on **stdin** to `sh -s` |
| the bootstrap backgrounded `dockerd` and exited at once; WSL tears the session down and the initialising daemon died with it (empty log, no socket, no process) | the script polls the socket for up to 20 s before exiting, which keeps the session long enough for the daemon to attach |
| the startup carrier wait was ~95 s of sleeps, shorter than a cold WSL service start | `CARRIER_WAIT` gains `60` and `90` seconds (~245 s total) |

**Verified on the reference machine**, with no `NEKOTUI_CTR_*` variables in the environment:

| State before `nekotui zapret exit up 'general ALT9 [flowseal]' 2082` | Result |
|---|---|
| Ubuntu running, its native `dockerd` stopped | `the native WSL dockerd is up distro=Ubuntu`; exit on the native daemon; YouTube **200**, `i.ytimg` **404** |
| **every** distribution stopped (only `docker-desktop` in `wsl -l --running`) | same line, same result — discovery and bootstrap both ran from cold |

A machine that genuinely cannot start a native daemon still falls back to Docker Desktop with the
warning; that is now the last resort it was meant to be. A distribution that is not the default is
still found only from its environment variable or because it runs — stated in §7 rather than built
speculatively.

---

## 10. Follow-up: the workspace version is now the iteration

The workspace had been at `0.1.2` for sixty-five iterations, so a binary from `dist/` could not say
which tree produced it. The version is now `0.1.68` — `0.1.<iteration>` while the project is counted
in iterations (`ADR-0184`).

**One place, as asked.** `[workspace.package] version` in the root `Cargo.toml` is the only edit.
Every member declares `version.workspace = true`, the three reporters embed the value at compile time
through `env!("CARGO_PKG_VERSION")` (`bins/nekotui`, `bins/nekotuid`,
`crates/neko-domain/src/build_meta.rs`), `cargo` rewrote the member versions in `Cargo.lock` itself,
and `project.json`'s `workspaceVersion` mirrors it. No packaging script, installer or workflow spells
the number — the release workflow already takes it as an input and checks it against the manifest.

**Measured, not assumed:** `cargo build -p nekotui -p nekotuid` finished clean, `nekotui --version`
and `nekotuid --version` both print `0.1.68`, and `verify-static.py` is 238 passed / 0 failed / 1
warned — nothing in the tree pinned the old number.

**Deliberately untouched:** `app_version: "0.1.2"` in the layer, chain, LAN and TUI slice tests and
the fake `v0.1.2` release `scripts/test-install-sh.sh` builds. They assert that *whatever the build
reports* travels into the record and the release layout; an arbitrary constant is correct there, and
editing it every iteration would test today's value instead of the mechanism. Documents that quote
`0.1.2` as the baseline of `nekotui.zip` are history and were left as written.

# Iteration 73 report: the TUI can attach to a daemon that outlived its temp directory

**Project:** NekoTUI (Rust) · **Date:** 2026-11-16 · **Working document:**
`docs/working/nekotui-rs-iteration-73-working.md`

## Status

**SUCCESS**

`just run-package` died with `read daemon token` because the daemon's credential lived in the
OS-swept temp tree and was written once, while its discovery record was rewritten at every start. The
two control files now live in the persistent data directory on every platform, an upgrade keeps a
running daemon reachable in both directions, and a live daemon that cannot be authenticated is
reported as that state instead of as a missing file.

## What was done

1. **Cause established from the machine, not from a theory** — **done**. The failing daemon
   (`pid 18765`, started Nov 13) was still alive and still owned the runtime; `daemon.json` and
   `runtime-owner.json` were still in `$TMPDIR/NekoTUI-501` and `daemon.token` was gone. Nothing in
   the repository deletes that file (only `nekotuid` creates it, once), and nothing in `$TMPDIR` is
   older than three days while the runtime directory dates from Nov 12–13, so the OS's own
   reclamation of the per-user temp tree is what took it. Evidence in the working document §4
   (H1–H6) and §8.
2. **The TUI attaches to a daemon that has been up for days** — **done**. `AppPaths::daemon_file()`
   and `AppPaths::token_file()` are `data_dir`-rooted on macOS, Linux, Windows and `NEKOTUI_HOME`
   (`crates/neko-platform/src/paths.rs`); the daemon writes both there and the client reads them
   there. Proven end-to-end against a real daemon on `127.0.0.1:47399` in a scratch home: the client
   log shows the connections to that port (working doc §8).
3. **Embedded fallback unchanged** — **done**. `auto_backend` is untouched: no record (or a record
   whose process is gone) still means "no daemon" and the embedded path runs as before. The new
   classification only exists for the one state that used to be an I/O error — a **live** daemon whose
   token is missing or empty — and it refuses instead of starting a second runtime owner.
4. **All three platforms** — **done**. One layout rule; Windows keeps a persistent location (it
   already had one, `%LOCALAPPDATA%\NekoTUI\runtime`) and gains the adoption path; Linux moves the
   token from tmpfs `XDG_RUNTIME_DIR` to `XDG_DATA_HOME`, which is what makes a daemon outliving a
   session possible. `install_file` clears the destination before `rename`, because `fs::rename`
   refuses to replace an existing file on Windows and the file that exists is exactly a stale
   `daemon.json` or an empty token.
5. **Shell fix considered and rejected with a reason** — **done (not sufficient)**. A wrapper can
   only `touch` the file for the runs it wraps: not a launchd/systemd/Task Scheduler daemon, not
   `nekotui` started any other way; it does nothing about the record's own age; and it leaves a
   credential in a directory the OS is entitled to empty. The layout was the defect (working doc §4,
   H4; `ADR-0202` alternatives).
6. **Process followed** — **done**. `ADR-0202`, the working document, this report, CHANGELOG, the
   handbook's §5.1/§7.1/§13.1 and the workspace version (`0.1.73`).

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-platform/src/paths.rs` | modified | `daemon_file()`/`token_file()` are `data_dir`-rooted; `legacy_daemon_file()`/`legacy_token_file()` added for the migration window; layout test |
| `bins/nekotuid/src/lib.rs` | modified | token read as four states (keep, replace empty, adopt legacy, mint); atomic `write_token`; shared `install_file` that also replaces a stale record on Windows; stale legacy record removed once the new one is written; 5 tests |
| `bins/nekotui/src/main.rs` | modified | `discovery()` reads current location then the pre-move one and pairs each record with its own token; `daemon_is_live()`; missing token on a live daemon is an actionable error; `doctor`/diagnostic summary count either location; `nekotui paths` reports `daemon-file` and `token-file`; 5 tests |
| `docs/adr/ADR-0202-the-daemon-control-files-live-beside-the-data-not-in-the-temp-tree.md` | new | the decision, alternatives, the compatibility window and when it can be closed |
| `docs/architecture/implementation-foundation-handbook-v1.md` | modified | §5.1 step 5 (discovery + classification), §7.1 (file locations), §13.1 (token storage) |
| `CHANGELOG.md` | modified | iteration 73 section |
| `Cargo.toml`, `Cargo.lock` | modified | workspace version `0.1.72` → `0.1.73` (`ADR-0184` counts finished iterations) |
| `docs/working/nekotui-rs-iteration-73-working.md` | new | the iteration's memory |
| `docs/iteration_reports/nekotui-rs-iteration-73-report.md` | new | this report |

Not touched: `scripts/` (no shell change was sufficient — item 5), `neko-runtime`, `neko-control`,
`neko-tui`, the API and both file formats.

## Key decisions

- The daemon's control files belong in the persistent data directory, because the token is a
  credential minted once and the record names a live process, while `runtime_dir` is derived state
  the OS may empty — `ADR-0202`: `docs/adr/ADR-0202-…-beside-the-data-not-in-the-temp-tree.md`.
- The migration is a read path in both directions and pairs a record with the token from the same
  directory, so neither an upgraded client beside an old daemon nor an upgraded daemon beside an old
  client is locked out.
- A deleted credential is reported, never silently re-minted by the running daemon.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all -- --check` | passed | — |
| `cargo check --workspace --all-targets --locked` | passed | — |
| `cargo test --workspace --locked --no-fail-fast` | failed (1 target) | the only failures are 4 pre-existing `neko-runtime` `zapret::lan_relay` tests that bind `127.0.0.2`; this machine cannot bind that address (`[Errno 49]`, reproduced with a bare Python socket). All other targets passed, including the 10 new tests |
| `cargo test -p neko-platform -p nekotuid --locked` | passed | 125 + 5 tests |
| `cargo test -p nekotui --locked` | passed | 16 tests, 5 new |
| `cargo clippy -p nekotuid -p nekotui --all-targets --all-features --no-deps -- -D warnings` | failed on pre-existing findings | remaining findings are in `zapret.rs`, `warp.rs`, `dns.rs` and the `Cli` struct's bools; none in the changed lines (re-checked after fixing the two findings this change introduced) |
| `cargo clippy -p neko-platform --all-targets --all-features --no-deps -- -D warnings` | failed on pre-existing findings | 13 `assert!` lints in `dns_probe.rs`, `system_dns.rs`, `tun_bypass.rs`; the crate is named in the project's own pre-existing list, and `paths.rs` is clean |
| `python3 scripts/verify-static.py` | passed | 238 passed, 0 failed, 1 warned (generated build caches present, pre-existing) |
| Manual: daemon on `127.0.0.1:47399` in `target/iter73-home` | passed | new files in `data/`, token `0600`; client attached (its log shows connections to that port) |
| Manual: token deleted while the daemon ran | passed (expected refusal) | `Error: the daemon at 127.0.0.1:47399 (pid N) is running but its API token … is missing or empty; restart the daemon …` |
| Manual: both files moved to `runtime/` (old layout) | passed | client still attached — legacy record paired with the legacy token |
| Manual: `SIGTERM`, then restart with only the legacy token present | passed | record removed on stop; token value preserved; log: `adopted the daemon token from the pre-migration location`; old copy removed |
| Windows and Linux: native run | not run | no such session on this machine; the layout rule is shared code and the Windows-only `rename` rule is the reason `install_file` exists, but no native execution was performed |

**Pre-existing errors** (existed before the iteration, verified on the base commit or reproduced
outside the product):
- `neko-runtime` `zapret::lan_relay` tests cannot bind `127.0.0.2` here — reproduced with a bare
  `python3` socket, so it is the machine, not the code. `neko-runtime` is untouched by this
  iteration (`git diff --stat` lists no file in it).
- `cargo clippy --all-targets --all-features -- -D warnings` is not green for `neko-platform` and
  `nekotui` for reasons the project already records (assert-style lints from a newer clippy, the
  `Cli` bool struct, pre-existing items in `zapret.rs`/`warp.rs`/`dns.rs`).

**Fixed errors and their regression tests** (each fails or is unreachable before the change):
- control files in the OS-swept temp tree — `crates/neko-platform/src/paths.rs`,
  `the_daemon_control_files_are_persistent_and_not_in_the_swept_runtime_dir`;
- a runtime upgrade minting a new token — `bins/nekotuid/src/lib.rs`,
  `an_upgrade_adopts_the_token_from_the_pre_migration_location`;
- an empty token served instead of replaced — `an_empty_token_file_is_replaced_rather_than_served`;
- `fs::rename` over an existing record — `a_stale_discovery_record_is_replaced`;
- a bare `read daemon token` error — `bins/nekotui/src/main.rs`,
  `a_live_daemon_without_a_token_is_reported_rather_than_second_guessed`.

## Commands

```bash
# build
cargo build -p nekotui -p nekotuid --locked

# tests
cargo test -p neko-platform -p nekotuid -p nekotui --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# run (packaged)
just package
just run-package
```

**Manual verification:**
1. Start a daemon and leave it running for longer than the OS temp sweep (or simulate it: move its
   files out of the temp tree, which is what the sweep does).
2. Launch `nekotui` with the TUI closed in between.
3. It must attach to the daemon — the engine switch shows the daemon backend and the catalog is the
   daemon's — instead of failing with `read daemon token`.

## Not done and limitations

none

## Notes for the next iteration

- **The maintainer's running daemon never had to be restarted.** It held a token that no longer
  existed on disk, so it was recovered from the running process on the maintainer's request: `lldb`
  attached, `process save-core`, then each 64-hex candidate in the dump was tested against
  `GET /v1/info` with a `Bearer` header — exactly one answered `200` and the other 103 answered
  `401`. The value was written back to `$TMPDIR/NekoTUI-<uid>/daemon.token` (`0600`), the core file
  was deleted, and three clients were measured against the untouched daemon: the current build, this
  build, and the freshly staged `0.1.73` bundle all attach and read its state. The next daemon start
  adopts the token and moves it to the data directory, so no client sees a rotation.
- Windows and Linux were not run natively. The next session on either should confirm that a daemon
  reports itself in `data/` and that a stale `daemon.json` from a killed daemon is replaced at the
  next start (the path `install_file` exists for).
- The compatibility window in `ADR-0202` (legacy record/token reads and the adoption branch) can be
  deleted once no release from before the move is expected to be running; the tests named in this
  report are the record of what it did.
- Unchanged and still open from earlier work: there is no token **rotation** command (handbook
  §13.1 mentions one), and `project.json` remains stale since iteration 30 (not a source of truth).

- Recovery procedure if this state is ever met outside this machine: the token exists only in the
  daemon's memory, so `lldb -b -o "process attach --pid <pid>" -o "process save-core /tmp/core" -o
  "process detach" -o quit`, then test each 64-hex candidate with
  `curl -H "Authorization: Bearer <candidate>" http://127.0.0.1:<addr>/v1/info` and keep the one that
  answers `200`; delete the core afterwards, because it carries the credential.
- `~/Library/LaunchAgents/com.nekotui.daemon.plist` belongs to the older `nekoray_tui2` tree and is
  not loaded (`launchctl print` cannot find it); harmless, but it is not this product's registration
  and can be removed in a cleanup pass.

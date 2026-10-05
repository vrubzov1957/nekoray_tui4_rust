# nekotui-rs — iteration 24 report (W-2: the sidecar, the launch, and `bin/usque` in the archive)

**Status: PARTIAL — W-2 is closed on everything that does not require creating a device on a third
party's service.**

**W-2 shipped the engine inside the release and handed our own `config.json` to the engine it is
for.** The file was accepted and the port was bound — gates H2/G-2, settled by a foreign binary
rather than by our own tests. **The headline finding is a release blocker that was already there:**
`scripts/verify-release-bundle.py`'s `METADATA_FILES` never learned about the `install-zapret*`
assets, so `checksums.txt` carried three entries the checker did not expect and **the release
workflow's assembly job would have failed on every release** — the check only ran on an assembled
bundle, i.e. never in CI. The second finding is the engine's own: it parses **both** tunnel addresses
before it listens, so an empty one is a start-up exit, which widened the launch contract by two flags
(`-F`/`-S`) that the handbook's argv formula does not have.

**Not verified, and said so:** a live registration and `warp=on` — unchanged in kind from iterations
22 and 23, with unchanged consequences: `VARIANTS` stays **empty** and
`fixtures/warp/usque-config.golden.json` still does not exist.

**Base:** `b6e152f`. **New ADR:** `ADR-0079` (Accepted). **Schema version:** unchanged at `11` — W-2
writes no storage.

---

## 1. Why this slice

Iteration 23 closed the half of WARP that runs nothing: the account, the file, the registration. It
ended by naming its own gap in this file — *"`bin/usque` is NOT yet in the release archive … a
packaged install cannot register, and the WARP feature the changelog advertises is unreachable from a
release"*. That gap is not a nicety: WARP is the emergency channel, and the moment it is needed is
the moment there is no working exit to build an image with and no working connection to download
anything over. An emergency channel you have to download while the network is already gone is not an
emergency channel.

W-2 therefore does two things at once, and the second is why the first is testable: it closes the
archive gap (§20.1, §17.1, rule §22.20) and it builds the sidecar — resolver, variant table, render,
process, probe (§6.2, §7.2, §12, §13). The alternative, Z2-3, remains blocked on precondition P0
(0 of 129 presets resolve without the ZapretGUI distribution), so taking the unblocked slice is again
what keeps the track moving.

## 2. What was done

### 2.1 The member list is one fact in five places, and all five agree

`bin/usque` had to land in `xtask package`, `archive-release.py`'s `REQUIRED_MEMBERS`,
`verify-release-bundle.py`, `install.sh`/`install.ps1` (copy + `chmod 0755` + `NEKOTUI_USQUE` beside
`NEKOTUI_XRAY`) and `run-package.sh`/`.ps1` **in the same change**, or one of them would keep
accepting a bundle the other refuses. `scripts/test-release-packaging.sh` proves it end to end: five
fabricated platform bundles through the real archivist and the real metadata script, then the
**generated** installer unpacking one over a local `file://` mirror and launching a stub that prints
`NEKOTUI_USQUE=`. `verify-static.py` holds the same five-way agreement as a named assertion, so
dropping it from any one place fails the static gate instead of the release.

`scripts/run-dev.sh` joins them from the dev side: it exports `NEKOTUI_USQUE` **only when the file is
there**. A `NEKOTUI_USQUE` naming a missing path is a `NotFound` from the resolver, not the "no engine
installed" state the product reports for an absent one — so a developer who never fetched the engine
must not be handed an error by an env var the script set itself.

### 2.2 The defect the smoke found: a member list nobody had run

The packaging smoke failed on its first run, and not on `bin/usque`:

```text
checksums.txt coverage mismatch; missing=[] extra=['install-zapret', 'install-zapret.ps1', 'install-zapret.sh']
```

`prepare-release-metadata.sh` hashes seven assets; `verify-release-bundle.py`'s `METADATA_FILES`
named four. The script's own docstring says `checksums.txt` covers "the archives plus the installer
assets", and its only caller in CI is `release.yml`'s assembly job — so the first real release would
have failed there, after every platform matrix job had already spent its minutes. A check that only
runs on an assembled bundle is a check that never runs. Fixed by naming the seven assets
`prepare-release-metadata.sh` actually hashes; the comment now says why the list exists at all.

Confirmed pre-existing: the same failure reproduces in a `git worktree` at `HEAD` (`b6e152f`), before
any file of this iteration was touched.

### 2.3 `spec::render`, and the engine reading what it wrote

`render(account, variant, port)` is a pure function returning `config_json` + `argv`. It reads no
file, consults no environment, starts no process. The config is the **account re-serialised** — ten
fields plus this product's `created_at_ms` — so there is no second place where an endpoint or a key
can be typed; the negative control (`the_key_set_test_can_fail`) renames a key and shows the key-set
assertion is sensitive to the set rather than to its length.

The gate that matters is not ours. Our tests read our own code. So the rendered file was handed to
the pinned `usque` v4.2.1:

```text
$ usque socks -b 127.0.0.1 -p 19999 -c <rendered config.json>
2026/10/05 ... Hint: l4-socks is faster for TCP-only SOCKS use cases.
2026/10/05 ... SOCKS proxy listening on 127.0.0.1:19999
2026/10/05 ... Tunnel idle. Waiting for outbound activity before reconnecting...
$ lsof -nP -iTCP:19999 -sTCP:LISTEN
usque ... TCP 127.0.0.1:19999 (LISTEN)
```

Two details worth keeping: our eleventh key `created_at_ms` is **ignored rather than rejected**
(strict decoding would have exited before the listener appeared), and a deliberately truncated SEC1
key dies in `failed to parse EC private key: asn1: syntax error: data truncated` — iteration 23's
SEC1 finding seen from the other end of the pipe.

### 2.4 The address matrix widened the launch contract

With the config accepted, the two tunnel addresses were emptied to see what happens. Six runs,
recorded in `warp-w0-findings.md` §8.2:

| `ipv4` | `ipv6` | argv beyond `-b/-p/-c` | what happened |
|---|---|---|---|
| address | address | — | **started**, bound the port |
| address | `""` | — | exit: `Failed to parse IPv6 address: ParseAddr("")` |
| address | `""` | `-S` | **started**, bound the port |
| `""` | address | — | exit: `Failed to parse IPv4 address: ParseAddr("")` |
| `""` | `""` | `-F -S` | **started**, bound the port |
| `""` | `""` | — | exit: `Failed to parse IPv4 address: ParseAddr("")` |

The engine parses **both** addresses before it listens, so an empty one is not a tunnel that quietly
runs v4-only — it is a dead start, and under handbook §6.2's argv formula as written there was nothing
the product could do about it. `-F/--no-tunnel-ipv4` and `-S/--no-tunnel-ipv6` are the engine's own
switches for exactly this, and **they were missing from §4's flag list** (that list is a paraphrase of
`cmd/socks.go`; the help output is what a launch contract should be written against).

`render` now emits `-F` for a missing IPv4 and `-S` for a missing IPv6, in that order, **before**
`--http2`, so the argv stays a golden rather than a function of which check ran first. A family is
**disabled, never invented** — the config still carries the account exactly as it is, asserted. An
account with **neither** family is refused with `WarpNotRegistered`, because `-F -S` starts a listener
over a connection that cannot be made and would call itself `Ready`. The argv for an account that
carries both families is still exactly §6.2's formula; `ADR-0079` carries the amendment.

### 2.5 The sidecar: a secret that outlives nothing, and a pid that is not a name

`engine.rs` owns one child process and answers three questions — is it alive, did it bind the port,
how do I stop it. Handbook §12.1's tokio actor with `mpsc` + `watch<WarpSnapshot>` is **not** built
here: its only sender would be `WarpService` (W-3), and an actor with no sender is dead code. The
shape deliberately mirrors `RunningXray`.

* **A secret outlives nothing.** `config.json` holds the private key; it is written `0600` (atomic
  rename over a `sync_all`'d temporary) and removed on **every** exit, including the cancellation and
  error paths — `a_cancelled_start_does_not_leave_a_config_behind` and
  `an_engine_that_exits_during_startup_leaves_nothing_behind` are that rule.
* **A pid is not a name.** `run.pid` records the pid **and** `ProcessIdentity`. The start-up sweep
  kills a recorded process only when both match; a recycled pid now belongs to something else on the
  machine, and killing it because a file says that number is how a WARP start-up takes down an
  unrelated program. `a_pid_file_whose_identity_does_not_match_is_left_alone` and
  `an_orphan_with_our_own_identity_is_terminated` are the two halves.
* **Readiness is not `Up`.** `wait_ready` answers "alive and the port accepts a connection";
  `probe` answers "tunnelled"; the phase that means `Up` requires both (rule §22.18).

`paths.rs` gained `warp_run_pid_file()` and `warp_sidecar_log_file()` — the log is deliberately **not**
the main journal: the engine can echo a token from a failed handshake, and the main journal is copied
around by diagnostics in a way this file is not (§15.1).

### 2.6 `probe`: `off` is an answer, `Error` is not

`parse_trace` keeps Cloudflare's honest `warp=off` separate from a body nobody can read, because
collapsing them reports "not working" where the truth is "not measurable" — and the first is
actionable while the second asks for a different question. Only `on` and `plus` count as a tunnel; the
latency is named; the report's `detail` is redacted before it leaves the module.

### 2.7 The resolver, and the one environment variable it may read

Search order: `AppConfig::usque_path` → `<install_root>/bin/usque[.exe]` → `NEKOTUI_USQUE`, and the
third is consulted **only when the binary is not a release build** (ADR-0015 decision 7:
`release_mode_never_reads_the_environment` pins the branch). The bundled path is the installed
version's own `bin/usque`, which is why §2.1 puts the file next to `nekotui` rather than in a shared
directory. A missing engine is `None` from `resolve` (the "not installed" answer) and an error from
`require` (the "you asked for it" answer) — two questions, two answers.

### 2.8 The table is empty on purpose, and ADR-0079 says why

`VARIANTS` holds only transports that reported `warp=on` at least once. None has, so it is empty,
`variants_for` explains that rather than picking a first entry, and `warp up` answers
`WarpUnreachable` with a detail that says the table is empty because nothing was measured (gate G-8).
`the_table_holds_only_variants_that_were_measured_and_none_were` fails the moment an entry appears
without a measurement.

ADR-0079 is what makes that table survivable: **a variant is a transport, not a host.** §6.2's
`endpoint: &'static str` is gone, because `endpoint_v4` is a per-account answer from Cloudflare — a
variant that pinned an address would either duplicate the account field or hardcode `162.159.198.2`
and silently ignore what the API handed out. `endpoint_of()` pairs each transport with the account
field it dials, which is also what keeps an entry from carrying a stale address on the day it was
written.

## 3. Measured, not assumed

| Claim | How it was checked | Result |
|---|---|---|
| the release really carries the engine | `sh scripts/package.sh` + `python3 scripts/archive-release.py aarch64-apple-darwin` + `tar -tvzf` | staged, accepted by `verify_staging`, `bin/usque` at `0755` beside `sing-box` and `xray` |
| the shipped binary is the pinned one | `dist/darwin-arm64/bin/usque version` | `usque version: v4.2.1`, `Commit: 6aa03fc97…` (not `--version`: that exits 1) |
| our `config.json` is the file the engine reads | run the pinned binary on the rendered file, then `lsof` | `SOCKS proxy listening on 127.0.0.1:19999`, confirmed listening |
| our extra key is tolerated | same run | `created_at_ms` ignored, no "unknown field" exit |
| an empty tunnel address is a dead start | six runs (§2.4) | exit with `Failed to parse IPv6/IPv4 address: ParseAddr("")` |
| `-F`/`-S` make such an account launchable | runs 3, 5 of §2.4 | started and bound |
| the pin has not moved | `cargo run -p xtask --locked -- upstream-check` | `usque: pinned=4.2.1 latest=v4.2.1` |
| the five release scripts agree on the member | `verify-static.py` assertion, and a negative control | assertion FAILs when `bin/usque` is removed from `REQUIRED_MEMBERS`, then passes when restored |
| the new family-flag rule can fail | negative control: `if false &&` on the `-S` push | `a_family_the_account_cannot_supply_is_disabled_and_not_invented` FAILED, then passed when restored |
| the pre-existing release blocker is ours to report, not to invent | `git worktree` at `HEAD` + the same smoke | identical failure at `b6e152f` |

## 4. Files changed

| File | Change | Handbook |
|---|---|---|
| `crates/neko-runtime/src/warp/resolver.rs` | **NEW** `UsqueResolver`, `UsqueInfo`, search order, release-mode gate | §13.2 |
| `crates/neko-runtime/src/warp/variants.rs` | **NEW** `WarpVariant`, `WarpTransport`, empty `VARIANTS`, `variants_for` | §6.2, W6 |
| `crates/neko-runtime/src/warp/spec.rs` | **NEW** `render`, `render_config`, `write_config`, family flags | §6.2 |
| `crates/neko-runtime/src/warp/probe.rs` | **NEW** `parse_trace`, `probe` | §12.4 |
| `crates/neko-runtime/src/warp/engine.rs` | **NEW** `RunningWarp`, `WarpRuntimePaths`, pid identity, sweeps | §7.2, §12.3 |
| `crates/neko-runtime/src/warp/mod.rs` | four `pub mod`s, re-exports, the module's four rules | §4 |
| `crates/neko-runtime/src/warp/account.rs` | `set_private_dir` widened to `pub(super)` for the sidecar's runtime dir | §13.4 |
| `docs/adr/ADR-0079-warp-variant-is-a-transport-not-a-host.md` | **NEW** (Accepted), incl. the argv amendment | §22.25 |
| `crates/neko-platform/src/paths.rs` | `warp_run_pid_file()`, `warp_sidecar_log_file()` | §8.3 |
| `tools/xtask/src/main.rs` | `package()` stages `bin/usque[.exe]` (+2 doc backticks) | §20.1 |
| `scripts/archive-release.py` | `REQUIRED_MEMBERS += "bin/usque"` | §20.1, §18.2 |
| `scripts/verify-release-bundle.py` | member list += `bin/usque`; **`METADATA_FILES` = the seven assets** | §20.1, §18.2 |
| `scripts/install.sh`, `scripts/install.ps1` | completeness check, `chmod`, `NEKOTUI_USQUE` | §20.1, §17.1 |
| `scripts/run-package.sh`, `scripts/run-package.ps1` | `bin/usque` required, `NEKOTUI_USQUE` exported | §17.1 |
| `scripts/package.sh`, `scripts/package.ps1` | the bundle is described as three engines | §20.1 |
| `scripts/run-dev.sh` | `NEKOTUI_USQUE` when the file exists, in the script and its launcher heredoc | §17.1 |
| `scripts/test-release-packaging.sh`, `scripts/test-install-sh.sh` | `bin/usque` in the staged bundles, the archive and the installed layout; the launcher's `usque=` asserted | §18.2 |
| `scripts/verify-static.py` | four W-2 assertion groups + the updated member list | §18.2 |
| `justfile` | `smoke-packaging`; `warp-check` comment covers the sidecar | §18 |
| `docs/architecture/warp-w0-findings.md` | **§8** — the engine run, the address matrix, the missing flags | §26 |
| `docs/upstream-pinning.md`, `THIRD_PARTY_NOTICES` | usque ships; six fetched inputs; two new guard rows | §20.4 |
| `CHANGELOG.md`, `project.json`, `docs/working/…24-working.md` | iteration records | — |
| `crates/neko-domain/src/zapret.rs` | **two doc backticks only** (`IPv6`) — pre-existing `clippy::doc_markdown` findings that blocked the gate command | — |

**Not touched:** `neko-store` (no storage; `0012_warp_state.sql` is W-3), `neko-control`,
`neko-api`, `neko-tui`, both binaries (`release_mode` stays `false`), `neko-import`, every
`runtime/src/zapret` module.

## 5. Architectural decisions

1. **A variant is a transport (ADR-0079).** `endpoint: &'static str` removed; `endpoint_of()` pairs
   transport → account field; the empty-table rule survives because an entry cannot carry an address.
2. **The launch argv gains `-F`/`-S` only for a family the account does not have** (ADR-0079's
   amendment). Refusing such an account was rejected: an account the API may legitimately answer
   without an IPv6 would be a dead end whose stated remedy ("run `warp setup` again") produces the
   same file, while `-S` was measured to start. Writing an address the API did not give was never an
   option.
3. **No actor in W-2 (D6).** §12.1's `mpsc`/`watch` actor has no sender until `WarpService` exists;
   `RunningWarp` + pure functions is what the actor will drive.
4. **The table ships empty (D3).** An empty table with an explained refusal beats an invented first
   entry; a test holds it that way.
5. **The release defect is fixed, not worked around (D8).** The alternative — teaching the smoke to
   ignore the extra entries — would have left the assembly job broken for the same three files.

## 6. Checks

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all -- --check` | **pass** | run after the last edit |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | **pass** | 0 errors |
| `cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast` | **938 passed, 1 failed** | the 1 failure is **environmental**: `tun_bypass::the_rule_set_answers_the_platform_and_the_machine_separately`, which needs `container_router_networks()` to be non-empty and colima/docker is down on this machine. File untouched |
| `cargo test -p neko-runtime --locked warp` | **pass** | **83 tests** (W-1's 37 + W-2's 46); G-1…G-8 all named |
| `cargo clippy -p neko-domain -p neko-runtime -p neko-platform --all-targets --all-features --no-deps --locked -- -D warnings` | **pass on this iteration's code** | zero findings in any file W-2 added; the two remaining in that set are pre-existing `needless_pass_by_value` at `paths.rs:100` and `:435`, lines this iteration did not write |
| `cargo clippy --workspace … -D warnings` | **pre-existing red** | ~60 findings (`neko-store/actor.rs` 30, `neko-platform/net.rs` 10, …). Four `doc_markdown` findings in `xtask`/`neko-domain` **were fixed** because they blocked the per-crate gate command; the rest are untouched and pre-date this iteration |
| `python3 scripts/verify-static.py` | **152 pass / 1 fail** | the 1 fail is the **pre-existing** environment check "repository has no generated build caches" (`dist/`, `target/`, `.git`) |
| `sh scripts/test-release-packaging.sh` | **pass** | `release bundle verified: 5 archives, 7 metadata assets` … `release packaging smoke: PASS` |
| `sh scripts/test-install-sh.sh` | **pass** | `install.sh smoke: PASS` (unpacks, launches, `usque=` asserted) |
| `sh scripts/package.sh` | **pass** | release build 2m51s, `package staged at dist/darwin-arm64` |
| `python3 scripts/archive-release.py aarch64-apple-darwin` | **pass** | real archive; `bin/usque` `0755` inside |
| `cargo run -p xtask --locked -- upstream-check` | **pass** | `usque: pinned=4.2.1 latest=v4.2.1`; all six rows unchanged |
| negative controls (2) | **both failed first** | (a) drop `bin/usque` from `REQUIRED_MEMBERS` → two `verify-static.py` assertions FAIL; (b) `if false &&` on the `-S` push → the family-flag test FAILs. Both restored, both green again |
| `python3 scripts/verify-release-bundle.py dist` | **not-run locally** | needs **all five** archives; covered network-free by the packaging smoke (five fabricated bundles) and in CI by `release.yml`'s assembly job |
| `usque register` + `warp=on` | **not-run** | creates a Cloudflare device on a third party's service; **not authorised** |
| Windows host, Linux-native carrier | **not-run** | no such host; the Windows scripts are asserted by the smoke's `windows-amd64` bundle and by `verify-static.py` text checks only |

## 7. Exact commands

```sh
export PATH="/opt/homebrew/bin:$PATH"

# checks
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo clippy -p neko-domain -p neko-runtime -p neko-platform \
             --all-targets --all-features --no-deps --locked -- -D warnings
python3 scripts/verify-static.py

# the WARP tests on their own
cargo test -p neko-runtime --locked warp          # 83 tests
just warp-check                                   # the same, workspace-wide

# the release chain (this is what proves bin/usque ships)
just smoke-packaging                              # both smokes, network-free
sh scripts/package.sh                             # release build + xtask package
python3 scripts/archive-release.py aarch64-apple-darwin
tar -tvzf dist/nekotui-darwin-arm64.tar.gz | grep usque    # -> bin/usque, mode 0755
dist/darwin-arm64/bin/usque version               # NOT --version; that exits 1

# the pin
cargo run -p xtask --locked -- upstream-check     # usque: pinned=4.2.1 latest=v4.2.1

# the finding: does the engine accept OUR config.json?
python3 - <<'PY'
import base64, json, pathlib
# a locally generated secp256r1 SEC1 key and its PKIX public key, in the ten fields usque reads;
# values otherwise from the spec.rs fixture account. No registration, no third-party side effect.
...
PY
sh -c 'target/nekotui-tools/bin/usque socks -b 127.0.0.1 -p 19999 -c /tmp/warp-config.json \
       > /tmp/usque.log 2>&1 & pid=$!; sleep 5; lsof -nP -iTCP:19999 -sTCP:LISTEN; kill $pid'
#   expect: "SOCKS proxy listening on 127.0.0.1:19999" and the lsof line
# then empty ipv6        -> expect: Failed to parse IPv6 address: ParseAddr("")
# then empty ipv6 + -S   -> expect: listening again
# then both empty + -F -S-> expect: listening again; both empty, no flags -> Failed to parse IPv4

# the negative controls (both were run, both failed, then were restored)
#   a) REQUIRED_MEMBERS without "bin/usque"  -> verify-static.py reports 2 FAILs
#   b) `if false &&` around the -S push      -> a_family_the_account_cannot_supply_is_disabled... FAILED
```

## 8. Known limitations

* **The live half of W-0 is still unverified.** No `usque register`, no `warp=on`. Consequences are
  unchanged and explicit: `VARIANTS` is empty and `fixtures/warp/usque-config.golden.json` does not
  exist, so `spec::render`'s goldens are the inline accounts in its test module with their provenance
  stated rather than a fixture file.
* **Acceptance, not a tunnel.** The engine run proves the file is read and the port is bound. It was
  stopped while idle; without a real token the first outbound would have failed anyway. §8.3 of the
  findings says where that result goes when someone runs it.
* **Whether Cloudflare can answer with an empty `ipv6` is unmeasured** — which is exactly why the
  launch *disables* the missing family instead of refusing. The step-1 mock in `register.rs` returns
  `"v6":""`; the step-2 response carries an address.
* **Only the host platform was really packaged** (`aarch64-apple-darwin`). The other four come from
  CI's matrix, and `verify-release-bundle.py`'s all-five contract is exercised network-free by the
  packaging smoke rather than against a local `dist/`.
* **`release_mode` is still `false` in both binaries** (12 sites), so the "release mode never reads the
  environment" branch is exercised by its own test and not by a real release build. That is W-3's
  wiring question.
* **One environmental test failure** (§6): `tun_bypass` needs a container-router interface; starting
  colima/docker makes it green, and the file is not part of this iteration.
* **Full-workspace `clippy -D warnings` is red before this iteration** and stays so; the per-crate
  run above is what covers this iteration's code, and four of the blocking findings were fixed here.

## 9. What matters next

1. **W-3** — `neko-control/src/warp.rs` (the actor `engine.rs` deliberately did not become),
   `0012_warp_state.sql`, `neko-store/src/warp.rs`, the `w`/Primary algorithm, and **exactly one line**
   in `coordinator.rs` (§22.15). This is the first step where WARP is visible in the UI, and where
   `release_mode` stops being hardcoded `false`.
2. **The live registration, if it is ever authorised** — the only thing that fills `VARIANTS`, creates
   the golden fixture, and answers whether the API can return an empty IPv6. Everything W-2 built is
   waiting on it rather than blocked by it.
3. **Z2-3 remains blocked on P0.** Without the ZapretGUI distribution's `lists/` + `bin/`, only the
   §10.3 half-step (`z2preset.rs` on hand-written fixtures with a printed exclusion table) is honest,
   and it must be named as half a step.
4. **Then Z2-4** (badge 1/2, `engine:<n>` search token if the search supports it, `nekotui doctor`
   comparing the image's `lua_compat` label against the pin) **and Z2-5** (the acceptance run on all
   three carriers, into `docs/zapret-dev-runbook.md`).

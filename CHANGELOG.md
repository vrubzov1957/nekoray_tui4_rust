# Changelog

## Unreleased — iteration 106

### Concurrent tests share one machine budget, and a sweep cannot outlive its operation

A latency or speed sweep used to open its engines per group. Three latency groups and three speed
groups at once meant six independent pools of probes, and the process ran out of file descriptors
while starting an `xray` sidecar. A cancelled or panicked sweep also returned before finishing its
operation: rows stayed `testing…` across restarts and test engines kept running. Both are fixed in
`neko-control`, so the embedded TUI and `nekotuid` behave the same.

- **One process-wide probe budget.** `TestScheduler` is a semaphore of 16 permits held by every
  probe from the latency, speed and one-shot paths. It is a property of the machine, not of a group,
  so starting more sweeps no longer multiplies descriptors, child processes or provider load.
  `ADR-0262`.
- **A probe owns its node, and only its node.** `ProbeLease` holds the permit and a per-node
  refcount; when it is the last owner it stops exactly that node's sidecar and never a plan node or
  another sweep's in-flight engine. The old per-completion keep-set is gone. A connect that has
  started a sidecar but not yet published its plan pins that key, so a finishing probe cannot stop
  the engine the connect is about to dial. `ADR-0262`.
- **A sweep always reaches a terminal state.** `SweepGuard` finishes the operation and clears its
  rows' `running` status on cancellation, panic or stall; a 150 s watchdog wraps the probe stream so
  a dependency that parks a future cannot leave the footer at `0`. The one-shot `latency_current` /
  `latency_all` path has no operation, so its watchdog drops the probes and clears their rows
  directly. `ADR-0263`.
- **A restart retires the previous process's badges.** `AppService::new` calls
  `reset_running_tests()` before loading the catalogue, so a crash or force-quit cannot leave a row
  `testing…` forever. `ADR-0263`.
- **Switching stays responsive during a sweep.** The sidecar actor has an `Interactive` lane and a
  `Bulk` lane, polled interactive-first; a user connect waits for at most one start, not a sweep's
  queue. Stops are batched (one grace for the whole set), and a cancelled bulk start answers
  `Cancelled` without spending a WARP budget. `ADR-0264`.
- **Dropped owners kill their children.** `RunningSidecar` and `RunningTestProxy` now send
  `start_kill` from `Drop`, so a panicked sweep cannot leave test `sing-box`/`sing-box-lx`/`xray`
  processes or zombies behind. `ADR-0264`.

## Unreleased — iteration 105

### A direct API route that survives a poisoned resolver and a cut SNI

ProtonVPN acquisition no longer needs a connected node. With `Via = —` the account, certificate and
catalogue requests are resolved over DoH/DoT and sent through an ephemeral Xray that connects without
SNI and still verifies Proton's certificate by name. A selected `Via` keeps iteration 104's
behaviour: it is already an encrypted tunnel, so the local network never sees the SNI and adding a
second hop would only add a way to fail.

- **One reusable transport, not a Proton special case.** `neko_runtime::api_transport` takes a host,
  a port and a `Manipulation` (`None`, `NoSni`, `FakeSni(name)`), and answers a base URL, an optional
  `Host` header and an optional proxy. Proton and Cloudflare registration both use it.
- **DNS is resolved over IP literals with a fallback chain.** Three DoH providers
  (`cloudflare-dns.com`/`1.1.1.1`, `dns.google`/`8.8.8.8`, `dns.quad9.net`/`9.9.9.9`) are tried in
  order, then the same three over DoT on 853. The first `NOERROR` answer with an `A` record wins; the
  local resolver is never consulted and every provider's failure is named. On the reference network
  Cloudflare's DoH answers `SERVFAIL` for `proton.me` while Google and Quad9 answer `NOERROR`, which is
  why one provider would not have been enough.
- **True no-SNI, not an insecure shortcut.** The ephemeral Xray renders `freedom` + TLS with
  `verifyPeerCertByName` and no `serverName`, and `alpn: ["http/1.1"]`. The certificate is still
  validated; `allowInsecure` is not used. Fake-SNI is supported by the renderer as a reserve and is
  not enabled by default.
- **One engine per acquire.** The target owns the process across the account, the certificate and the
  catalogue, and stops it on every result path. Its config lives under
  `runtime_dir/api-transport/attempt-<uuid>` and is written `0600`.
- **Proton:** `Via = —` → DoH/DoT + no-SNI; a selected `Via` → the existing SOCKS pass-through.
  `NEKOTUI_PROTON_API_NO_SNI=0` turns the direct manipulation off without changing the `Via` path.
- **Cloudflare:** registration passes `Manipulation::None`, so the measured direct/`--via` request is
  unchanged. `NEKOTUI_WARP_API_NO_SNI=1` is the switch a blocked network flips; it uses the same code
  and the bundled Xray, not a second implementation.
- **Failures name the layer.** A failing resolver lists the providers; a failing request includes the
  route; a manipulated route without Xray is a named refusal that points at `Via`; a sidecar start
  failure no longer calls a Proton request a "WARP sidecar". TUN and other VPNs are not changed: the
  transport alters no route, DNS or firewall, and the error says `Via` is the remedy when the current
  default route cannot reach the API.

## Unreleased — iteration 104

### ProtonVPN's free WireGuard nodes join the WARP panel, and a `Wg` row stops calling itself WARP

The `a` modal on the WARP group now opens with a `Source` row. `WARP` is still the default and still
the form it was; `ProtonVPN (free)` replaces the device/endpoint half with the account and the
official catalogue. It creates one guest account per installation, refreshes it on demand, and
writes the selected free server as an ordinary WireGuard node in the same `warp_label=1` group — no
second group, subscription or table. The node is one row per logical server (116 free servers in 10
countries when measured), `Android 12`/`ProtonVPN 5.18.75.1` headers, AmneziaWG 1.5 with Proton's own
`I1` and `Jc/Jmin/Jmax`, and no 3.1 fields.

- **The source is the first question and the default is unchanged.** `←`/`→` switches sources
  without closing the panel. Proton's form is horizontal: `Account`, `Via`, `Country`, `Server`,
  `Port`, `Create node`. `Enter` on `Account` creates a guest account or refreshes the existing one
  and fetches the catalogue; `Enter` on `Create node` writes the row. A CAPTCHA is a named terminal
  state and is never retried automatically.
- **One `Via` SOCKS port carries both the account and the catalogue**, over `socks5h`, so the local
  resolver is not consulted. Direct is attempted only when `Via = —`; on a blocked network the
  transport error names the selector instead of blaming Proton. `ADR-0260`.
- **Provenance distinguishes the row, not the group.** A Proton node stores
  `source.kind=proton` / `original_format=proton_wg`; its name is
  `Proton <country> <server> (est. YYYY-MM-DD)`, with plan and connection limits kept in the
  panel's account summary instead of repeated on every row. Its export is Proton's own recipe
  (`/32`, `10.2.0.1`, no `S`/`H`), not a WARP profile with an edited DNS line.
- **A `Wg` row is no longer called WARP.** `is_warp_node` became `needs_sidecar`, and the connect
  notice names the engine — WireGuard, MASQUE, AmneziaWG or mieru — so an imported or Proton node no
  longer sends the user looking for a Cloudflare subsystem that is not involved. The control layer
  now draws the same line: Cloudflare is identified by its peer key or registration, only it gets the
  `warp=on` probe, the colo observation and the `WarpUnreachable` code; a Proton or imported profile
  fails as `SidecarUnreachable` — "the WireGuard node … did not reach its peer directly/through the
  chain", with the endpoint it tried — instead of a red "WARP failed" with the detail replaced.
- **The `Source` selector keeps the cursor.** Flipping `WARP`/`ProtonVPN (free)` in either direction
  leaves the highlight on the `Source` row; the next `←`/`→` changes the source again instead of
  silently editing `Account`/`Device`.
- **`D` says which server it will delete.** The confirmation names the row (`Delete "US_114"?`), and
  the modal carries its id, so the name on screen and the row removed cannot disagree.
- **The Proton default spreads across the free catalogue.** Selecting the Proton source and every
  fresh or updated catalogue pick a random country and a random server inside it, instead of always
  opening on the first row. The panel takes a seed (same seed → same pair) and the arrows still
  override the draw; an empty catalogue stays at zero.
- **An imported `.conf` keeps its port.** The parser now writes the file's `Endpoint` port into
  `endpoint_ports`, and an older non-WARP `Wg` row with an empty list recovers the stored
  `tunnel.port`. WARP registrations keep their multi-port probe unchanged.
- **`I` imports a copied `.conf`.** A `.conf`/`.vpn` path or a `[Interface]` block is routed to the
  ordinary preview importer, one file to one node in the current group; JSON backups still reach the
  restore door.

## Unreleased — iteration 103

### The installer upgrades, rolls back and can prepare the raw tier, and the published image carries no engine bytes

`install.sh` / `install.ps1` now own a versioned installation instead of overwriting one directory.
Each release lands in `versions/<vX.Y.Z>/`; `current` and `previous` are pointers, so `--rollback`
(or `--rollback-to`) switches back without a download and `--list` shows what is installed. Stable
launchers in `~/.local/bin` (Windows: `%LOCALAPPDATA%\NekoTUI\bin`) read `current` on every start and
export every engine path, including `NEKOTUI_MIERU`; an existing background service is re-registered
through the stable launcher and restarted only when it was already running.

- **The launchers are put on `PATH` once.** If `~/.local/bin` (or `NEKOTUI_BIN_DIR`) is missing from
  the shell profile, the Unix installer adds a marked block to the detected profile and asks for a
  terminal restart; a reinstall does not duplicate it and `--uninstall` removes it. Windows appends
  the launcher directory to the user `Path` (and the current process). If the directory is already on
  `PATH`, nothing is changed and no restart is requested. The release archive stays directly runnable
  (`./nekotui`), and `start_nekotui_sticky` remains the launch for service mode with last-connection
  restore.
- **The database is never inside the replaceable tree, and an upgrade backs it up.** Before a switch
  the installer takes a consistent SQLite backup into `<data>/installer-backups/` and keeps the three
  newest. `--uninstall` keeps configuration and backups; `--purge-config` removes them. `ADR-0259`.
- **`--subsystems` is opt-in and prepares, it does not activate.** Without the flag only NekoTUI is
  installed. With it, the installer downloads the new `nekotui-subsystems.tar.gz` release asset,
  verifies it against `checksums.txt`, installs Colima + Docker through Homebrew on macOS (never
  Docker Desktop), installs and starts `docker.io`/`docker`/`podman` on Linux, pulls the published
  exit image, imports the Flowseal catalog, installs the zapret2 and bobr packs and seeds AdGuard
  Home — but starts no exit and enables no resolver. `--check` reports what would happen and changes
  nothing; `--yes` answers the package-manager prompts.
- **The installers live in the repository, and the release stays clean.** `scripts/install.sh` is
  piped from `raw.githubusercontent.com` (the MiMo-Code pattern); the release carries only the five
  platform archives, `nekotui-subsystems.tar.gz` and `checksums.txt`. The old `install`, `install.sh`,
  `install.ps1`, `install-zapret*` and `version.txt` assets are gone. A plain run installs the base
  product; the same script with `--subsystems` prepares the container ecosystem.
- **No owner/repository is scattered.** It appears in exactly two lines, the self-contained defaults
  of `install.sh` and `install.ps1`; `--repo` / `-Repository` and `NEKOTUI_REPOSITORY` override them.
  Workflows, release notes and the GHCR image follow `${{ github.repository }}` / the event, so moving
  to another repository means editing those two lines and republishing the image.
- **The published exit image fetches its pinned engines at first start.** `containers.yml` publishes
  `ghcr.io/<repository>/zapret-exit` multi-arch, tagged `v<workspace version>`, `latest` and
  `sha-<short>`. The image carries `engine-pins.sh` (generated from `upstream/*.toml`) and
  `fetch-engines.sh`; no bol-van bytes are redistributed (`ADR-0031`). The product mounts
  `<data>/zapret-ctr/engines` at `/var/cache/nekotui-zapret`, so every exit after the first reuses the
  verified cache. A locally built image still bakes the engines in and never fetches.
- **Pins cannot drift silently.** `scripts/render-container-engine-pins.py --check` fails when
  `engine-pins.sh` disagrees with the manifests, and `xtask` fails when the generated table stops
  pinning exactly the Linux engine, Lua and sing-box digests. The subsystem bundle also carries the
  manifests it was built with.
- **The Linux release no longer depends on `libssl.so.1.1`.** The first install from a real
  GitHub-built archive exposed that the Ubuntu 20.04 build linked OpenSSL 1.1, so the binary did not
  start on a modern distribution. `openssl` is now vendored for Linux only (macOS keeps the system
  Security framework, Windows keeps schannel); `perl` was added to the build container. This is the
  same class of portability defect the real-artifact test was added to catch.
- **The Windows mirror refreshes the background task on upgrade, and never starts it.** `install.ps1`
  reads `NekoTUI\nekotuid` with `schtasks`, asks the product whether the daemon was running, stops it
  so the new version's files can replace the old ones, and re-registers the task through the stable
  launcher. Starting the daemon is the product's job, not the installer's; `-PurgeConfig` also
  removes the Roaming config.
- **The Windows path was executed on Windows 11 hardware and fixed where it broke.** The checked-in
  script could not even answer `-Check` on a clean machine: PowerShell 5.1 turns a native program's
  stderr into a terminating error, and the absent scheduled task is exactly such a program. Also
  fixed: `-RollbackTo` alone silently ran an install; `tar.exe` was taken from PATH and Git's GNU tar
  rejected the archive's `C:\` paths; `-Subsystems` on an up-to-date install never fetched
  `checksums.txt`; `pack-install-bobr` was named in the help and in the dispatcher's "try:" list but
  had no implementation; replacing a version directory whose daemon was running left the locked
  executable and nested the new tree inside the old one; and an old-version daemon could survive the
  upgrade and uninstall. `nekotuid service status` now reports `Running` on Windows from the daemon's
  discovery record instead of always answering `InstalledStopped`.
- **The Windows half was verified end to end.** On Windows 11 the documented `iex` path installed
  `v0.1.103` to `%LOCALAPPDATA%\NekoTUI`, added the launcher directory to the user `Path` once, and
  a rerun reported "already up to date". Upgrade, `-List`, `-Rollback`, `-RollbackTo` and `-Uninstall`
  were exercised with the SQLite backup passing `pragma quick_check`; the scheduled task followed
  the active version and was stopped, not started, by the upgrade. `-Subsystems -Yes` prepared the
  native WSL2 dockerd, pulled `ghcr.io/<repository>/zapret-exit:v0.1.103`, imported 198 strategies
  (172 nfqws + 26 nfqws2, including the bobr pack) and seeded AdGuard Home without starting an exit
  or touching the resolver.
- **A release is published, with a compact `vX.Y.Z` tag and title.** The manual workflow defaults to
  `publish=release` (draft/none remain), publishes the seven assets and marks the release latest. The
  installers resolve the latest tag without a metadata asset: Unix follows the
  `/releases/latest` redirect, PowerShell reads `tag_name` from the GitHub API. `--version vX.Y.Z`
  pins a release. Verified end to end on macOS and Linux arm64 by piping the repository installer.
- **The Windows installer no longer depends on `$PSScriptRoot` when piped.** `Ensure-WindowsRuntime`
  receives the extracted subsystem script explicitly, so `irm ... | iex` works for a plain install
  and `-Subsystems` works when the saved script is run.
- **The workspace version is `0.1.103`.**

Verified on macOS from the repository-hosted installer against the published `v0.1.103` release: the
documented `curl .../scripts/install.sh | sh` one-liner installed `v0.1.103`, a rerun reported
"already up to date", `--subsystems` imported 50 strategies and prepared AdGuard Home, and a real
published-image exit answered through SOCKS. The same one-liner installed and listed `v0.1.103` on
Linux arm64 (Ubuntu 24.04) with no OpenSSL 1.1 dependency. The native matrix is green on macOS
arm64/Intel, Linux amd64/arm64 and Windows amd64. Windows was additionally executed on Windows 11
against the same published release, through a local mirror for the second version, and every defect
that run exposed was fixed before this entry; the remaining machine-specific steps (a clean machine
without WSL2, `-PurgeConfig`) are listed in the iteration report and `ADR-0259`.

## Unreleased — iteration 102

### A pasted AnyTLS + Reality link imports, and its client tuning survives the round trip

A vpnctl node exported as `anytls://…?security=reality&pbk=…&sid=…&fp=firefox&min_idle_session=2`
was rejected by the importer with "no supported proxy entries found", although the URI parser
understood the link. The detector and the candidate scanner each kept their own scheme list, and the
scanner's copy had never learned `anytls://` (nor the `naive` family). One list now feeds both stages,
so a scheme the detector recognises is a scheme the scanner can hand to the parser; refused schemes
reach the parser and are refused by name instead of vanishing. `ADR-0257`.

- **AnyTLS session tuning is part of the node.** `idle_session_check_interval`, `idle_session_timeout`
  and `min_idle_session` are read from the link and from sing-box JSON, validated (a duration the
  runtime cannot parse is dropped with a warning, not carried into a config that would not start),
  emitted by the compiler, and written back by the canonical link export. They default to absent, so
  stored nodes and older links load unchanged. `ADR-0258`.
- **The duplicate `"type": "anytls"` key in the outbound literal is gone.** It was harmless to the
  JSON macro and misleading to the reader.
- **The workspace version is `0.1.102`.**

Verified end to end against a live vpnctl node with the pinned stock sing-box 1.14.4: the pasted
link previews as one valid node, the compiler's outbound passes `sing-box check`, and three
requests through the local SOCKS listener answered HTTP 200 over one established session.

## Unreleased — iteration 101

### The TUN excludes the transport it was capturing, and a closed terminal no longer leaves a core busy

The two reported defects were both "the product is working, and the machine is not": enabling the TUN
took the whole machine off the network for about a minute, and closing the terminal left `nekotui`
alive at 100 % CPU. Both are reproduced from the live installation and fixed where the cause is.

- **The TUN now excludes the WARP endpoint the sidecar actually dials.** `ADR-0120` excluded the
  stored `WgWarpSpec.tunnel`, but the sweep's winner is an anycast address from the generator's pool:
  a live primary TUN excluded `162.159.192.3/32` while the sidecar was dialling `8.34.146.44:1074`.
  `LiveSidecar::wireguard_endpoint()` reads the actor's live `via` (`wg:<ip>:<port>`), and
  `load_runtime_specs` appends it to the same route-exclusion list while a TUN is on. The stored
  tunnel stays: it is the sweep's first attempt. A busy actor logs a warning rather than failing the
  apply. `ADR-0256`.
- **A hung-up console stops the process instead of pinning a core.** Crossterm 0.29's Unix reader
  loops forever once the tty reaches EOF (`read` returns `Ok(0)` and its inner loop retries), and
  `ConsoleInput::drop` joined it unconditionally, so `Ctrl`-closing the terminal left the reader
  spinning. The render loop now asks the kernel with a safe zero-timeout `poll` on stdin
  (`neko_platform::terminal::stdin_hung_up`, `rustix`) and takes the ordinary safe-point shutdown; the
  reader's join is bounded so a stuck thread is detached at exit. Daemon mode is unchanged: its
  backend outlives the console.
- **A subscription records its surviving count when it is added.** `valid_count` was written only by
  `replace_subscription`, so a freshly added multi-node source showed no number until the first `U`.
  `apply_source_import` now records the offered count (after the importer's dedup/rejection) for both
  a new group and a re-import into an existing one. The count is part of `ConfigBackupV1`
  (`valid_count`, `serde(default)` so older exports still restore) and is written back by
  `restore_config` verbatim — it may exceed the restored rows when the user pruned the group by hand.
- **README states the measured scale.** A new section records the machine, the ~70 000-node group,
  the ~100 000-node database, 3–4 s import, 1–2 s group switch and stable isolated test batches, and
  calls 100 000+/group with a few hundred thousand total a conservative projection that was **not
  measured above**.
- **The workspace version is `0.1.101`.** It had stayed at `0.1.98` since iteration 98 while the
  project moved three iterations on; `0.1.<iteration>` is the rule the manifest itself states.

## Unreleased — iteration 100

### The code is split where it already is, and WARP stops being a flag

A structural iteration, no behaviour change. It follows the analysis in
`docs/analysis/nekotui-rs-structure-and-refactoring-ru-it98.md`: the crate boundaries were right,
the files inside them were not.

- **WARP is part of the product, not a cargo feature.** 301 gated lines across 33 source files
  (278 `#[cfg(feature = "warp")]` attributes, 10 `#[cfg(all(test, …))]`, 9 paired
  `#[cfg(not(...))]` fallbacks, 4 crate-level guards), the eight `[features]` entries and the
  `--features warp` recipes are gone; `p256` and `x25519-dalek` are ordinary dependencies. The flag was on by default
  and its off-build was a no-op second run in `verify-fast`, so every build and every reader paid for
  a configuration nobody compiled. `verify-static.py` now asserts the inverse — no manifest and no
  source file may reintroduce it. `ADR-0254`.
- **Inline tests moved out of production files.** `scripts/extract_test_modules.py` moved 84
  `#[cfg(test)] mod` bodies (46 498 lines) into `foo/tests.rs` / `foo/<name>_tests.rs`. The bodies are
  unchanged, `use super::*` still names the same parent, and the workspace test count is identical
  (1 495). `tui/state.rs` went from 47 % test lines in one file to a production file plus six test
  modules; `modal/mod.rs` lost 3 088 test lines from the same file.
- **`modal::render` is a geometry table plus a family dispatcher.** The 1 574-line match became
  `modal/render/{help,servers,groups,profiles,connections,warp,zapret,import,layer,confirm}.rs`; each
  family owns its arms, and `share` keeps its existing module. `modal/mod.rs` is 1 962 lines instead
  of 5 559.
- **`impl AppService`'s four standalone blocks moved beside their services.** DNS (`dns.rs`), WARP
  (`warp/app.rs`), the Primary/AUX close operations (`connect.rs`) and zapret (`zapret.rs`) left
  `control/app.rs`; `Inner::catalog` and the helpers the moved blocks call became `pub(crate)`. The
  public facade is unchanged: 101 public methods, still one type. `control/app.rs` is 8 222
  production lines instead of 9 878.
- **The refactor has a gate now.** `scripts/check_structure.py` fails on a new file over 3 000
  production lines and warns on the other thresholds; it runs from `just static-check`, with an
  allowlist that may only shrink. `scripts/rs_metrics.py` produces the before/after tables, and
  `CONTRIBUTING.md` states the rule. `ADR-0255`.
- **`scripts/verify-static.py` reads modules, not paths.** The split would otherwise turn a move into
  a red gate: positive checks concatenate `foo.rs` with `foo/` (`read`), and absence checks use one
  file (`read_file`). The test-module scanner is shared with the metrics script.

Not done in this iteration, and recommended next: the main `impl AppService` (6 415 lines, stage 2b),
`handle_modal_key` / `perform_action` (2 947 lines, stage 2c), `store/actor.rs` (stage 2e), the
`UiState` composition (stage 3, high borrow-checker risk) and the `neko-api` split (stage 4a). The
iteration report records why each was deferred.

## Unreleased — iteration 99

### A config reaches the engine that can run it, and a dead node is not an `error`

The live `All_Configs_Sub.txt` group showed 10 `vlessx` rows as `error` and 5 `vlesslx` rows as
skipped (`unknown`). Both were the product's verdicts, not the nodes'. `ADR-0253`.

- **XHTTP `xmux` is rendered in `sing-box-lx`'s spelling.** The renderer copied Xray's
  `cMaxLifetimeMs` into `c_max_lifetime_ms`, a key lx does not have, and lx's decoder rejects the
  whole config (`unknown field "c_max_lifetime_ms"`). The sidecar therefore never started and the
  row kept its previous verdict — the silent skip. Ranges (`"16-32"`) are now passed through as
  `XmuxRange` spellings instead of being coerced to integers, and `maxConcurrency` /
  `cMaxReuseTimes` / `hMaxRequestTimes` survive. All 5 stored XHTTP specs pass `sing-box-lx check`.
- **Xray's removed `allowInsecure` is dropped, not refused.** Xray 26 deleted the key
  (`infra/conf/transport_security.go:362`), and the renderer refused every node that carried it.
  That is a client preference — most of the corpus pastes `allowInsecure=1` without needing it — and
  Xray is the only backend that speaks `tcp`+`headerType=http`, so the refusal left the row
  permanently red with nothing else to route it to. The key is simply not written: verification
  stays on, the config starts, and a certificate that genuinely cannot verify reads `unavailable`.
  `ADR-0244`'s rule for NaiveProxy now covers Xray.
- **A proxy-generated 502 is not a reachable node.** The measurement client spoke HTTP to its own
  `mixed` test inbound; when the node fails, sing-box fabricates `502 Bad Gateway`
  (`transport/http/forward.go`), and the relaxed discovery tier counts any response as traffic. All
  10 Xray rows measured blue `reachable` at ~2 011 ms while `curl` through the same sidecar got
  `Connection reset`. The client now speaks `socks5h` to the same inbound, where a failed dial is a
  failed dial.
- **The importer no longer panics on a subscription line that starts with a multi-byte character.**
  The `mieru://`/`mierus://` probe sliced `raw[..8]`/`raw[..9]`, which can cut through a character;
  one such line in the live file aborted the whole import. The probe is a byte-prefix compare now.

## Unreleased — iteration 98

### `mieru` is a fourth engine, and a live group cannot be closed by accident

Two changes that belong to the same report: a protocol the product could not carry, and a group that
disappeared while its tunnel stayed up.

- **`mieru` nodes run on the upstream client, as a loopback SOCKS5 sidecar.** The plan gains
  `RequiredBackend::Mieru`, the bundle gains `bin/mieru`, and the process owner gained environment
  variables and a stdout drain — `mieru` reads `MIERU_CONFIG_JSON_FILE` instead of `-c`, and logs to
  stdout instead of stderr. `just mieru` fetches the version pinned in `upstream/mieru.toml`
  (3.40.0) and verifies the GitHub API digests; the licence is recorded in `LICENSES/mieru.txt` and
  `THIRD_PARTY_NOTICES`. `ADR-0251`.
- **`mieru://` and `mierus://` links import without running the binary.** A small protobuf wire
  reader decodes the `ClientConfig` (and the optional `TrafficPattern`) locally, so a link's password
  never appears in `ps` through `mieru explain`. `mieru://` imports as `mieru`, `mierus://` as the
  same protocol with its shared-key/traffic-pattern fields, JSON `ClientConfig` is accepted, and
  export writes `mierus://`.
- **Names are forwarded, not pre-resolved.** A `mieru` bridge hands the destination to `mita`; the
  compiler emits no `action:"resolve"` rule for it, while the WARP/AWG bridges keep theirs
  (`ADR-0164`). The exception is the named list, not a dead rule.
- **`w`/`z` ask before ending a live group.** A live WARP group or an armed/running zapret tier opens
  a three-answer question: **close** and disconnect every node (plus everything chained through
  them), **hide only** and keep everything running, or **cancel**. Hiding is the session flag it was;
  the same key brings the row back, and `z` on a hidden tier reveals it without stopping it.
  `ADR-0252`.
- **Closing a group is one backend operation.** `POST /v1/runtime/group/close` removes the group's
  plan entries, walks third-level children by parent **port**, stops the runtime when the Primary
  went with the group, and clears a TUN whose channel was removed. The TUI cannot do that alone
  because a child names its parent by port, not by server id.
- **A stale plan no longer breaks every runtime move.** `apply_runtime` prunes connections whose
  server was deleted (a subscription re-import replaces ids), rewrites a deleted `profile_id`, and
  resolves a Primary when the plan is meant to run TUN. On the diagnosed live instance one deleted
  server made every `t`/`shift+t` fail with `server not found`; the plan now heals at the funnel
  every move passes. A remembered selection that no longer exists reads as "no selection" instead of
  a hard error.
- **Migration `0036` widens the backend CHECK to `mieru`.** The rebuild restates the columns added
  after `0025` (the encryption bit, the WARP test degree and `colo`) so the upgrade cannot drop user
  data; no stored row changes meaning.


### The footer test strip fits any terminal and says what it hid

The footer showed the details of two running tests and dropped the rest without a word, although a
tester can run on several groups at once.

- **One compact shape for every tester, the leftmost included.** The footer prints `⏱ 15/133
  (2+4)` (or `⇅ 7/133 (3+1)` for a speed sweep): the glyph names the tester, `15/133` is probes
  finished of the sweep, and the pair is the sweep's counters — **blue** is *light* (nodes that
  answered the relaxed probe), **green** is *full* (nodes that also passed the strict one). The words
  (`latency`, `light`, `full`) are gone; entries keep two spaces between them.
- **The budget is the terminal's.** The test items take at most three quarters of the footer's
  width, so a wide terminal shows more sweeps and a narrow one fewer. The first draft's fixed limit
  of five is gone.
- **Nothing disappears silently.** Whatever does not fit is counted at the right edge as
  `N tests hidden` — or `N hidden` when a snapshot restore or a zapret sweep was the one left out,
  because a restore is a phase, not a test. A restore keeps its own `snapshot 3/6 · applied` form and
  does not push a tester into the compact shape. `ADR-0250`.
- **The strip names its blocks with inverted chips.** A solid grey ` TESTING ` chip opens a sweep
  block and a solid grey ` RESTORING ` chip opens the snapshot's phase (`snapshot 3/6 · applied`) —
  the footer's inverted-chip form, like `CHAIN ACTIVE (2)` on the right, but neutral: the colours in
  the strip belong to the counters. A zapret sweep gets none: it reports a strategy verdict through
  its message.
- **The legend is written down.** What the glyph means and what the blue and green counters are is
  documented in `footer_strip`'s doc comment and in `ADR-0250`, next to the code that draws them.

## Unreleased — iteration 96

### A chain that cannot leak, and a boot that keeps trying

Two reports against the running bundle: a third level the product refused to build, and a boot that
came back as a different topology than the one the user left.

- **A third level carried by a sidecar joins the chain.** A `VLESS-lx`/Xray/WARP exit used to be
  refused with "the third-level node on port 3081 is carried by a sidecar; its hop into the parent AUX
  is not wired yet". The control layer now reserves the parent AUX's internal `mega-in` port **before**
  it starts the sidecar, and the sidecar carries that hop in its own config
  (`sockopt.dialerProxy`/`detour`). `compile_mega` emits the bridged slot: a SOCKS dial to the sidecar,
  with no second hop of its own. `ADR-0248`.
- **An AUX is never dialled outside its chain after a restore.** A boot restore whose **Primary**
  could not be started used to drop it, force `chain = off` and apply the AUX channels directly — the
  green header over a connection the user did not ask for, persisted to disk and captured into the
  observation. The restore now applies **nothing** in that case, keeps the snapshot, and reports
  `ChainCarrierUnavailable` in one `warn` line. A failed AUX or third-level member is still skipped:
  only the carrier decides the topology. `ADR-0249`.
- **The carrier is retried lazily, so an offline boot heals by itself.** A daemon start watches its
  restore; on a carrier failure it retries the transaction on a `10, 20, 30, 60, 120, 180, 300`-second
  ladder and then every five minutes, until it succeeds or the user applies something. A machine that
  is offline for hours costs one sidecar attempt per five minutes and nothing else, and a failure for
  any other reason ends the loop. `ADR-0249`.

## Unreleased — iteration 95

### A router is a shuffle table, and it is off until a port asks for it

The `P` window was the least developed surface in the product: a one-line list, no cursor, a crash
on Enter, and a mode that applied everywhere whether the user asked for it or not. It is now the
object the maintainer described (`ADR-0247`): a set of inbound ports and a table of
`domain → another port` shuffles.

- **The feature is router shuffling.** The footer, the `P` list, the settings title and the help
  screen say so; `P` is `shuffle`. The title row says `SHUFFLE` after the channel count while the
  active router serves at least one port, and says nothing for `off` or a router with no inbound.
- **There is no mode, no default target and no rule kind.** A flow no rule matches keeps the port it
  dialled; a rule sends it to another local SOCKS channel. `direct`, `block`, `proxy`, geosite,
  geoip, process, package and regex rules are gone from the object, the API, the database and the
  compiler.
- **The rule condition is `has` or `not`.** Matching is a domain suffix only: `yandex.ru` covers
  the domain and its subdomains, `.yandex.ru` and `*.yandex.ru` cover only subdomains, and
  `ru`/`.ru`/`*.ru` cover every `.ru` name. The order is the priority: the first match wins.
  A negated rule is compiled as a `logical` **and** of the listener scope and the inverted domain,
  because sing-box's `invert` negates the whole rule: a flat
  `{inbound, domain_suffix, invert}` leaks onto every other listener. That leak is what looped the
  AUX in the live chain test (`!(inbound=aux-socks-in-1 domain_suffix=.ru)` on `aux-socks-in-2`).
- **The inbound set is the scope.** The settings screen lists every active channel (Primary, AUX and
  third level); the checked ones are the ports whose traffic the rules may redirect. Every other
  listener keeps its own upstream. An empty set is the parked shape.
- **`Off` is row 0 and the base state.** It is persisted as `routing_off` on the active row, not as
  the absence of a row: parking keeps the router's id, inbound set and remembered node, and the `*`
  moves to `Off`. Selecting a router turns routing on. Fresh and upgraded databases start parked.
- **An inbound target moves every other inbound.** `not .ru → 2081` with `2080` and `2081` both
  inbound sends 2080's traffic out the channel on 2081; only 2081's own listener omits the rule.
  The dialog offers every active channel — the target is a destination, not a scope — and the table
  does not mark such a rule `no change`.
- **A shuffle hop enters a private listener.** While routing is on, every channel also binds a
  loopback-only `shuffle-in` SOCKS entry on an internal port from the `chain-in` window, with one
  rule: that channel's own upstream, hop included. `to-<port>` dials it, so a flow is shuffled at
  most once and no rule — self-target, cycle or overlapping pattern — can send it back into the
  table. Public listeners stay anonymous; users see and type nothing new. The entries exist only
  while the router emits rules, so a parked router compiles the pre-router shape byte for byte.
- **The settings screen is three entered sections.** The form (name, inbound, rules, save), the
  inbound list and the shuffle table; the table stays visible while the ports are chosen. The cursor
  is a full-width highlight, the WARP panel's idiom. `Enter` enters a half, `Esc` leaves one level,
  `Space` toggles, `a` adds, `Enter` edits, `d` deletes and `J`/`K` reorder. `r` no longer opens a
  second copy of the same screen; `e` does.
- **A missing target is a warning.** The active router's name is red in `P`, the rule row says
  `! missing`, and routing keeps working for every destination that does not name the dead port.
- **A parked router can be deleted, and a deleted router cannot block a restore.** While `Off` is
  selected the active row is memory, not the plan: `D` deletes it and the next row takes the active
  flag. A snapshot whose router was deleted still restores every connection it holds, applies with
  routing off, and writes one `warn` line at the end saying the shuffle router is gone. Losing a
  router never costs the user their session.
- **Enter on a router can no longer end the process.** The event loop catches a refusal from
  `handle_modal_key`, keeps the window and paints the sentence in it. Switching to another router
  while the runtime is up reapplies the plan; a failed apply rolls the active row back. Editing the
  active router or its rules reapplies too.
- **DNS stays on the tunnel.** The only resolver block is `plain_dns` (`final: remote`); the shuffle
  is decided from the destination name, so it needs no DNS-side rule and a hijacked TUN query never
  reaches the system resolver. `off` removes the rules, not the channel's transport.
- **`f`/`F` snapshots carry the router and its posture.** A restore activates the saved router
  before the apply and restores `routing_off`; a stale or refused operation never switches the row,
  a rollback puts the previous one back, and a deleted router still refuses by name. A JSON
  configuration backup carries the inbound set and the shuffle rules too.
- **Old profile rules are dropped, not misread.** Migration `0035` rebuilds `split_rules` around a
  required `target_port` and `negate`, drops `action`/`kind`, and removes `mode`,
  `final_outbound` and `final_port` from `profiles`. Rows that cannot name a port are deleted; the
  profiles and their inbound sets survive. A legacy backup does the same and reports how many rules
  it dropped.
- **A subscription's refresh yield is grey.** `Subscription (325)` is metadata about the last
  refresh; the live `190 srv` stays yellow, and it is the only number on the row that is.

## Unreleased — iteration 94

### The mega-chain mode is a context, and the tester's report fits

Four reports from a live run of the three-level chain, and one table cell that never learned to
clip.

- **The mega-chain mode stays armed.** A number, a group switch (`[`/`]` or the manager), a
  confirmation, the help screen and every other window leave it on; `Esc` and a second `shift+m` —
  on any row — are the manual exits, and a refused number says which channel it is still armed on.
  Two facts still end it by themselves and now say so in one footer flash: entering the `Zapret`
  view (its numbers are strategies) and the named AUX channel leaving the plan. The message is
  `third-level chain arming off · <reason> · press shift+m to arm it again`, so the stage that was
  turned off and the reason are both named (`ADR-0246`).
- **The whole title bar turns yellow while the mode is armed**, and it outranks every other state
  colour — TUN red, system-proxy blue, SOCKS green, the channel and idle greys. The footer's yellow
  chip with the channel number stays (`ADR-0246`).
- **A failed `shift+m` is a warning modal, not a footer notice.** Each body names the sequence that
  fixes it: chain mode, an applied plan, `]` out of the Zapret view, the AUX row, `+`/`shift+<n>` on
  a row with no channel. `MegaWarning` is the old `MegaNeedsChain`, now that "chain mode is off" is
  one of its five subjects (`ADR-0246`).
- **A long tester's report is cut with `…` and keeps its `⇉`.** The `test result` and `traffic`
  cells are fitted against the columns the table actually lays out, and the chain mark is reserved
  two cells so `1234ms ↓56.… ⇉` still says the measurement ran through a chain (`ADR-0243`,
  `ADR-0246`).
- **LAN sharing on a third-level exit is pinned.** `_` moves its listener to `0.0.0.0` like any
  other connection, the row's mark changes from `^` to `=`, and the live three-node run toggles it,
  carries a request through it and turns it off again. A compiler test pins the emitted `listen`
  (`ADR-0246`).
- The `mega_live` harness now stops the runtime it starts and keeps its farm out of the plan's own
  port windows, so the ignored test is repeatable instead of failing on the previous run's leftovers.

## Unreleased — iteration 93

### The group row and the sweep tell the truth

Seven reports against the running bundle, five of them one complaint in different places: the screen
showed a number or a value it had not measured.

- **A clipped table cell now ends in `…`** on its last visible display cell, for the address, the
  name and the strategy name. The width is computed with the same `Layout` the table uses, so the cut
  and the widget agree; a value that fits is untouched.
- **The group list prints a subscription's refresh yield**: `Subscription (325)` is the number of
  valid servers the last refresh produced, so the surviving `srv` count has a denominator. The number
  is the import's yield after deduplication and rejection (`ADR-0245`).
- **A yellow `•` marks a group tested and not opened since**; `last_opened_at` is written by
  `set_current_group` at most once per 30 seconds.
- **The virtual `Zapret` row's strategy count is yellow**, like every group's `srv`.
- **The `a` modal has a body** while its input is empty: the accepted link schemes, the
  one-node-or-a-list rule and the keys. A typed link replaces the hint; `request_import` is unchanged.
- **A snapshot restore's footer prints its phase, not `light 0 · full 0`.** The light/full pair is
  drawn only when the operation carries a test tally.
- **A failed engine start is no longer a node verdict.** A sweep releases each per-node engine as its
  probe finishes, so the live count is bounded by the probe parallelism, not the group size. A probe
  that never ran (`RuntimeBusy`, `ExternalProcessFailed`, `Timeout`, `IoError`) leaves the row's mark
  alone; only a refused configuration is `error`. An `Unsupported` row is skipped, and the `error`
  an old sweep wrote on one is cleared to "never measured" — no measurement is claimed.
- **An unknown SIP003 plugin, a NaiveProxy REALITY/pinned certificate and the no-TLS Xray-only
  subset (VLESS or Trojan) outside Xray's private set are dropped at import**, with the reason in the invalid list,
  instead of being stored as rows that can only fail. The engine's "private" set was measured: a
  public IP and a normal provider domain are both refused by Xray, while a private IP and a
  dotless/`local`/`internal` name are accepted. NaiveProxy's droppable TLS preferences are removed with a
  warning and the node keeps running. `ADR-0233` and `ADR-0061` are amended.
- **XHTTP's integral numeric options are rendered as integers**, so `1000000.0` reaches lx as
  `"1000000"` and no longer fails `strconv.Atoi`.

## Unreleased — iteration 92

### The mega-chain mode reaches the screen

`Primary → AUX → AUXM` can now be built from the interface, seen and left without a manual.

- **`shift+m` arms a management mode on the AUX channel under the cursor.** The footer's chain chip
  turns yellow and reads `MEGA-CHAIN MANAGEMENT MODE FOR :2082 (Esc to exit)`; nothing else changes
  until a number is pressed. Without chain mode the key raises a warning that names `shift+c`, and a
  plan that is not applied says so instead of pretending there is an entry to dial.
- **`shift+<n>` inside the mode** attaches, removes, moves or rebuilds a third-level exit through
  that channel, then **leaves the mode** with a flash naming `shift+m`. An occupied port asks first:
  one confirmation covers the move and the rebuild, and it names the chain it replaces.
- **`+` on a third-level row still refuses** rather than dismantling the chain (`ServerHoldsMegaRole`,
  iteration 91). `Esc` leaves the mode; so does any window, or the channel disappearing.
- **The footer counts both levels.** `CHAIN ACTIVE (N+M)`: `M` is the applied third-level chains, and
  a chain with none keeps the old `(N)`.
- **The `m` window** lists third-level exits as `MEGA … · via 2082` rows and draws five nodes
  (`You → primary → AUX → AUXM → destination`), with a note naming which node the destination sees.
- **The table marks a third-level row `^`** (`*` Primary, `-` AUX, `=` LAN).
- **Replacing an AUX that carries chains warns** with the count before the act: the channel keeps its
  port, so the children survive and are rebuilt against the incoming node (`ADR-0243`).
- **A third-level row is connected when its own chain is**, not when the aggregate says so: one
  failed chain no longer blanks its healthy sibling in the table, the `m` window or the header count.
- **The mode also ends when a window opens from the backend path** (the `m` window was the missing
  case) and when the `Zapret` view is entered, because the number keys mean strategies there.
- **`Enter` on a third-level row is refused** with a notice naming `shift+m`: promoting an exit to
  the Primary would dismantle its chain, and the confirmation describes an AUX switch.
- **Turning the chain off names the third level** it also stops, and says so when the TUN rides one
  of those exits; `shift+o` on an exit refuses a chain that did not start.
- **A real three-node run is now a recipe**, `just mega-live`: four real `sing-box` processes —
  three loopback `shadowsocks` servers and the product's own Primary/AUX/third-level — carrying a
  real HTTP request through the third-level port (`crates/neko-control/tests/mega_live.rs`).

## Unreleased — iteration 91

### The third level gets a gesture and a snapshot

`Primary → AUX → AUXM` can now be created, removed, moved and rebuilt, and a saved snapshot carries
it. There is still no screen for it (iteration 92).

- **One daemon decision.** `toggle_mega(row, parent port, target port)` answers add, remove, move and
  rebuild through `DesiredRuntime::mega_key_intent`; the port is the channel's identity, so a row on
  an occupied third-level slot rebuilds the chain there (`ADR-0242`).
- **The child is judged against its parent.** `mega_support`, not the Primary: the two congestion
  controllers of a QUIC pair meet at that hop, and a node refused there says the same sentence the
  AUX pre-flight uses.
- **Fail closed.** Without an **applied** chain the key refuses and names `shift+c`: a child started
  now would be a direct listener on its public port. A row that holds the Primary or an AUX channel is
  refused by name too.
- **Replacing an AUX keeps its chains.** A child enters by port, and the port keeps its number, so
  `shift+<n>` on another row rebuilds the chain against the new node instead of dismantling it; the
  control layer exposes `mega_children(port)` so the interface can say so before the act, and the
  replacement is refused when a child cannot sit behind the new node (`mega_support`).
- **Snapshot schema 3.** `RuntimeLayer.mega` names each chain by its AUX **slot** and its own
  third-level slot; `tun_mega_slot` records a TUN riding a third-level channel. Older rows read with
  no third level. A child whose parent was skipped is skipped with `MegaParentGone`; a partial third
  level is a skip, not a rollback.
- **The API route.** `POST /v1/runtime/mega` with `{server_id, parent_port, target_port}`, both
  transports, and a parity test.

## Unreleased — iteration 90

### The third chain level gets a process

`Primary → AUX → AUXM` can now be compiled and run. There is still no key that creates a chain (that
is iteration 91) and no screen that shows one (92), but the runtime can carry a plan that already
names one.

- **One process per chain.** `RuntimePlan.mega` holds a slot per child, each with its own listener on
  the `base + 1000` run and its own controller. A third-level node may use a different engine from
  its AUX, and its failure is local (`ADR-0240`).
- **The parent AUX gains a `mega-in`.** One loopback SOCKS inbound per child, with the session
  credentials, routed into the AUX's own outbound — the child has already entered the AUX, so it
  must not be sent round the hop a second time. The inbound's port is in the AUX's expected
  listeners.
- **The internal entry port is allocated and remembered.** The coordinator chooses it from the
  `chain-in` window, keeps it across applies and prunes it with the chain; a changing number would
  restart the parent on every apply for no visible reason.
- **The third level starts after the AUX and fails on its own.** A child that does not start leaves
  the two-level chain running, is absent from `ChainSnapshot.mega`, sets `Slots.mega` to `Degraded`
  and is named in `applied.last_error`. A TUN pointed at a channel that failed is not started
  (`ADR-0241`).
- **The journal can hold several chains.** `runtime_journal` is keyed by `(slot, plan_hash)` and
  admits `mega`, so two children do not overwrite each other and an orphaned process is reaped after
  a crash (schema 31).
- **A sidecar-backed child is refused for now.** Its sidecar needs the hop into the parent's internal
  port, which is control's handoff in iteration 91; dialling directly would leak the chain.

## Unreleased — iteration 89

### The plan can describe a third chain level

Groundwork for the mega-chain (`Primary → AUX → AUXM`). Nothing changes on screen yet: the gesture,
the compiler and the third-level listener arrive in later iterations. What this iteration establishes
is the model and the port namespace, and the fail-closed rules they must hold even before a process
exists.

- **The third level is a member with a parent port.** `RuntimeConnection.parent_port` names the
  **public** AUX channel (`2082`) it enters through, not a server id: replacing the server on that
  port keeps the chain and changes only its transit. `aux()` now stops at the second level, and
  `mega()`/`mega_occupant()` answer for the third. `ADR-0237`.
- **The third-level run is derived: `base + 1000`.** With the default base `2080` the channels are
  `3081…3095` and `shift+1` is `3081`; moving `NEKOTUI_BASE_PORT` moves the run with it. The base
  itself is reserved and never bound, `is_chain_port` excludes the run, and the TUN bridge steps over
  it for the one base where the default bridge port would land inside. `ADR-0238`.
- **No third level without chain intent.** The session is not persisted, so a restored plan has no
  intent; `normalize` drops every `parent_port` entry rather than let it start as a direct listener.
  The same pass enforces depth two, one role per server, and the two ceilings.
- **The chain snapshot carries the channel ports.** `ChainSnapshot.members` now names each AUX with
  its port, and `mega` lists the third level with both ends and both channels. An older snapshot
  without `mega` reads as "no third level".
- **One key, four gestures.** `mega_key_intent` answers add, remove, move and replace; `Replace` is
  the `shift+<n>` that rebuilds an occupied channel with the row under the cursor. `+` on a
  third-level row refuses instead of silently dismantling it (`ServerHoldsMegaRole`). `ADR-0239`.
- **A third level is judged against its immediate parent.** `mega_support` reads the one protocol
  table with the AUX as the upstream, so a QUIC exit over a QUIC transit AUX is `QuicOverQuic` even
  when the Primary is TCP.

## Unreleased — iteration 88

### A mislabelled link is repaired, and every node goes to the engine that can run it

- **`ss://` is an envelope, not a protocol.** 9,551 corpus links labelled `ss://` carry a complete
  VMess JSON profile; the importer now decodes the payload (Base64 or JSON), recognises the profile
  by its own address/id/port, and parses it as VMess. The measured recovery is 9,388 links. A
  wrapped `ss://<profile>@host:port` takes the profile's own endpoint. `ADR-0229`.
- **A UUID credential is VLESS with or without the query.** `ss://<uuid>@host` and
  `vmess://<uuid>@host` lose the vanity label instead of failing as Shadowsocks, recovering the
  ~1,404 links that named a server but not a transport. `ADR-0229`.
- **Provider-prefixed schemes are repaired through an explicit table.** `germanyvmess://`,
  `ar-vless://`, `hiddifyhttps://` and ~155 links with a country/channel prefix parse; `less://` is
  `vless://`, not `ss://`. `ADR-0229`.
- **VMess envelope defects are repaired locally.** A payload followed by a query, percent-encoded,
  or followed by a display token now decodes at the prefix, recovering ~571 links. `ADR-0229`.
- **Stock sing-box is the default engine.** Xray answers only for a feature stock cannot express
  (unsafe uTLS, Vision-over-UDP443, TCP HTTP-header, mKCP); `sing-box-lx` only for XHTTP and VLESS
  encryption. The order is one function and it is pinned by the static verifier. `ADR-0230`.
- **VLESS `encryption=mlkem768x25519plus…` is a security layer.** It is stored, counted as
  encrypted (no `!`), makes a Vision flow legal on raw TCP, and is rendered by lx/Xray; stock
  sing-box refuses the field by name. `ADR-0231` (amends `ADR-0214`, `ADR-0226`).
- **ECH reaches the engine.** The raw `ECHConfigList` (or `ech=true` without one) is stored and
  rendered as a PEM block for sing-box/lx and Base64 for Xray; a non-TLS `ech` is dropped with a
  warning. `ADR-0232`.
- **Xray's TCP HTTP-header and mKCP are typed transports.** They are no longer silently mapped to
  HTTP/2 or raw TCP: Xray renders them, both sing-box builds fail closed, and the no-TLS VLESS
  subset is imported as runtime-incompatible with a reason. `ADR-0233`.
- **Hysteria port hopping is preserved.** `mport=a-b,port` becomes `server_ports` (`a:b`,
  `port:port`) plus `hop_interval`; a range over 8,192 ports is warned about, not refused.
  `ADR-0234`.
- **Hysteria v1 and HTTP(S) proxy are node kinds.** Both are built by stock sing-box; a cleartext
  `http://` proxy wears `!`, an `https://` proxy does not. `ADR-0235`.
- **`XHTTP extra` reaches lx's flat fields.** Known keys are mapped to lx's snake_case names with
  the string/integer coercions its schema requires; unknown keys are dropped so the documented
  defaults stand. `ADR-0212`, `ADR-0233`.
- **A chained measurement ends with `⇉` instead of `[C]`.** One glyph in place of four cells, still at
  the end of the result: a leading `↠` was tried first and reverted because the cell already carries
  `↓`/`↑`; a short `⇶` trial was replaced as well. `⇉` (two paired heads) stays out of the numbers
  and is carried by Menlo, Hack and JetBrains Mono. Its font coverage is narrower than `[C]`; if a
  terminal shows a fallback box, revert the glyph.
- **The WARP variants are `Wg` and `Masque`, not `Wgx`/`Mx`/`Mu`.** `WG` and `MASQUE` are the
  protocols; `x` is the engine suffix the badge composes, so the rows read `WGx` and `MASQUEx`.
  `Mx` and `Mu` were two spellings of one MASQUE-through-Xray kind and are now aliases. Stored rows
  and snapshots that say `wgx`, `mx` or `mu` still read, and new writes say `wg`/`masque`; no row is
  lost or rejected. `ADR-0236`.

> **Re-import required:** `encryption`, `ech`, `mport`/`server_ports` and XHTTP `extra` are new model
> fields. Rows imported before this iteration do not have them until their subscription is
> refreshed; until then they behave as they did before.

## Unreleased — iteration 87

### The group list moves the cursor before it scrolls, and a tester shows its progress

- **`↑`/`↓` inside a scrolled `G` list move the highlight, not the list.** The window was anchored
  to the cursor's bottom line (`cursor_end - height`), so every press scrolled the whole list and
  left the highlight on the last visible line. The modal now carries its own scroll offset and
  follows the cursor only when it reaches the top or bottom edge, the same rule the server table and
  the other scrolling windows use. Wrapping still jumps to the first/last page. `ADR-0228`.
- **A running group tester says how far it has got.** The yellow mark reads
  `⏱ testing... (42/324)` instead of only `testing...`, using the operation's own
  `completed`/`total` — the pair the footer already prints. It is omitted when the sweep does not
  know its size. `ADR-0221` (decision 6).

## Unreleased — iteration 86

### A manual subscription refresh asks the source and repaints the table

- **`U` no longer accepts a cached answer.** A deliberate refresh sends no validators and asks every
  intermediary to revalidate (`Cache-Control: no-cache`). GitHub's raw endpoint advertises a
  five-minute freshness window; a `304` from it left the rows untouched while the source had already
  changed. `ADR-0227`.
- **A successful refresh always reloads its group.** The catalogue reload was gated on the
  *persisted* current group, which can differ from the group the table is showing; when it differed,
  the rows were replaced and no event was emitted. The reload and `GroupsChanged` now happen for
  every replacement, and `CatalogInvalidated` carries the group id for the interface to filter.
- **A failed refresh leaves a reason.** A parse or database refusal is written to
  `subscriptions.last_error` instead of ending the operation silently. The completion line reports
  `+N ~M -K`, so "refreshed" and "changed" are no longer the same flash.
- **A lost sidecar port is not a node error.** A 32-wide latency sweep can lose an ephemeral port
  between reservation and bind; a child that exits during startup is now retried on a fresh port,
  the same as `PortBusy`. The 35 red XHTTP rows on `converted.txt` were this shape. `ADR-0211`.

## Unreleased — iteration 85

### An event-stream lag resyncs instead of detaching the interface

- **The embedded event bridge survives a slow consumer.** `Client::events` treated
  `broadcast::RecvError::Lagged` — what a consumer gets when it falls behind the event ring — as a
  closed stream, so after one burst the TUI received no events at all: a chain test showed "started"
  in the footer but no row turned yellow, and a subscription refresh only appeared after a group
  switch. A lag now sends `ResyncRequired` and keeps the subscription, which is what the remote SSE
  arm already did. `ADR-0225`.

### A VLESS `flow` the transport cannot carry is refused at import

- **An unusable Vision link is refused where the user can see why.** `xtls-rprx-vision` and
  `xtls-rprx-vision-udp443` need the TLS connection itself, and only raw TCP with TLS or REALITY
  provides it; over WebSocket, gRPC, HTTP, HTTPUpgrade or XHTTP both `sing-box`/`sing-box-lx` and
  `xray-core` refuse at dial time. The importer now rejects the link with a one-sentence reason and
  counts it as skipped, instead of storing a row that can never connect. `ADR-0226`.

### The `!` mark was audited across every protocol and combination

- **One predicate, checked against all 4,521 stored rows.** Every `unencrypted` bit matched
  `ServerSpec::is_encrypted()`: VLESS without TLS (751 rows), SOCKS (15), and no other protocol
  loses the mark. The only uncovered case was Shadowsocks method `none` behind `v2ray-plugin;tls`:
  the plugin adds a real TLS layer, so an otherwise-plain node is encrypted on the wire and must not
  be marked. `plugin_provides_tls` now reads that flag (bare `tls`, `tls=true`, `tls=1`), while
  `obfs-local` — obfuscation only — and an explicit `tls=false` change nothing. `ADR-0214`.

## Unreleased — iteration 84

### The WARP service suite is compiled out, and every WARP registration shows its live colo

- **The `svc` badge and its nine-probe suite are off by default.** The WARP group no longer shows the
  `D+Y+G+C` service-availability column, and a WARP speed test no longer runs the nine-endpoint suite
  after its verdict. The mode is a compile-time constant,
  `neko_domain::WARP_SERVICE_SUITE_ENABLED = false`; flipping it to `true` restores both without a
  migration or a configuration key, because the schema, the summary fields and the classifier stay.
  `ADR-0223`.
- **A one-port WARP registration still shows its live colo.** Liveness stays the link's own question:
  a registration pinned to one endpoint is still probed with the generic HTTPS check, because port
  854 measured `warp=off` and asking it `warp=on` would restart a working tunnel. Its Cloudflare
  account is now recognised separately, so an auxiliary `cdn-cgi/trace` runs beside the liveness
  probe and supplies the edge without owning the verdict. A plain `wireguard://` link gains no
  request. `ADR-0224`.
- **The live colo actually refreshes.** The 20 s supervisor trace already read `colo` and discarded
  it; it now records the code through one batch command before republishing the live set. The row's
  bold code follows the session's edge, and the persisted code is written once when it changes.
  No new request, column or schema change. `ADR-0224`.

## Unreleased — iteration 83

### The resolver names its blocker, a group row names its tester, and `Shift+C` never holds the keys

- **Port 53 on macOS/Colima is diagnosed, not repeated.** A refused publish is classified as
  `PortBusy`; the engine asks the runtime (`colima ssh -- sudo ss -lntup`) who holds the port and the
  error modal names the holder (usually Lima's `dnsmasq` on `0.0.0.0:53`), says why no container can
  publish there, and gives the `bind-interfaces`/`listen-address=127.0.0.1` command plus the undo.
  A loopback refusal instead points at Colima discovery, and discovery now falls back to
  `colima list --json` before it ever chooses loopback. It is stated rather than executed: the
  product does not edit a system resolver behind the user. `ADR-0222`.
- **A group row says which tester is running, and when the last one finished.** A latency or speed
  operation already carries its `group:<id>`/`all-groups` scope, so the running mark is read from the
  in-memory operation list and disappears with it. The finished fact is an aggregate on `groups`
  (`last_test_at`, `last_test_kind`) written in the same transaction as the server measurement and
  skipped for the non-terminal `Running` status: `0030`, no join and no scan on the list read. The
  row always draws the tester's icon (`⏱`/`⇅`) and then either yellow `testing...`, the local
  `YYYY-MM-DD HH:MM` of the last run, or `never`; only the name is white, the server count is yellow,
  and the cursor is a full-width highlight rather than a `>` marker. `ADR-0221`.
- **The row number column is five cells**, so a catalogue larger than 9 999 no longer truncates.
- **`Shift+C` is a task, not a blocking call.** The chain confirmation fills `PendingChain` and
  returns; the event loop polls it like the plane/connect/WARP slots. The reported `l` → `l` →
  `Shift+C` freeze is gone, and a second move is refused with a sentence instead of racing the plan.
  On an embedded exit the pending chain task is aborted and `stop_runtime` is bounded at ten seconds,
  so `q` and `Ctrl+C` leave. `ADR-0220`.
- **README's WARP section now describes the birth of a node** — device + endpoint → WARP node, the
  `a` panel flow, detected/marked colo, and the two-account rule: WireGuard and MASQUE each need their
  own device, and both devices and endpoints are reusable and freely combinable.

## Unreleased — iteration 82

### A WARP row says which colo the live session exits, not only what was measured

- **Measured and live are still two different facts.** The row keeps one `colo` — now the **last
  observed** code, whether a tester measured it or the admitted session's own trace reported it. A
  separate in-memory overlay describes the session that is running now: the attempt that actually
  dialled (`wg:<address>:<port>` or `h2`/`h3`) and its current code. The overlay itself writes
  nothing and has no `update_rev`; the observed code is persisted through the existing column.
- **The last real code survives a disconnect.** A connect that exits through DME writes DME to the
  row, so switching to another node no longer falls back to an older ARN. The write is gated by an
  in-memory “last written” map: a healthy session costs **zero** database writes on the 20 s
  supervision pass, and a connect costs at most one when the code actually changed.
- **The connect path captures it for free.** `up_inner` already had the winning attempt label and the
  admission `cdn-cgi/trace` report; it now keeps both on the sidecar record. A reused sidecar keeps
  its facts, so pressing Enter on an already-running node does not lose them.
- **The supervisor refreshes it.** The existing 20 s liveness probe already read `colo` and discarded
  it. It now republishes the complete live set, and the catalogue compares first: an edge that keeps
  answering the same code emits no event, causes no repaint and writes nothing.
- **The overlay follows the plan.** Stopping a sidecar outside the plan (including the `retain(&[])`
  teardown) removes its entry, so a dead process never leaves a claim behind. Bootstrap and group
  switches carry the current set in `CatalogSnapshot`.
- **The table shows live, bold.** In the WARP group the `colo` cell is the live code while a session
  exists (bold), otherwise the last observed code (plain). An undesired live code is red like any
  other. If a WireGuard session dialled an endpoint other than the saved one, the address cell shows
  the live `host:port` with a trailing `~`; an unchanged endpoint is untouched.
- **The details panel spells both out.** `Colo` is the last observed code, `Live via` and `Live colo`
  are the session, and the saved address row stays the saved address. A test that is not connected
  shows no live rows.
- **No schema bump, no migration, no config key, no extra probe.** `ADR-0219` records the design;
  `ADR-0218` is amended to say its colo is the last observed code.

## Unreleased — iteration 81

### A WARP device and endpoint are stored apart, and the panel measures them

- **The `a` panel is two sections.** The top obtains a Cloudflare device (transport and `Get Via`)
  or selects a stored one; the bottom lists the measured endpoints of that device with `#`, a `*` on
  the chosen row, `endpoint`, `colo` and `ping`. The selector is the main table's inverted full-width
  row, not a `>` marker. The WARP panel only **generates**: importing a `.conf` stays the ordinary
  importer's path into an ordinary group, so there is no source row and no path row.
- **A stored device keeps its rows.** Transport shows the device's own `WireGuard` read-only, Get Via
  shows `—`, the action row says `Selected`, and the Cloudflare terms line stays (using the service
  is the agreement). Nothing is hidden and nothing is triggered by the action row.
- **The endpoint half has three cursor buttons.** `[n] Scan` is the first row of that half,
  `[s] Select node` sits above the table and `[y] Create WARP-node` under the half with a blank line
  before the hotkey hints. They are cursor rows like `Selected`/`Create device`; `Enter` activates
  them, and `n`/`s`/`y` still work from anywhere. `Create` is grey until a device **and** a measured
  endpoint are both available, then blue, and carries the chosen pair in brackets as its note
  (`[2de4 (WireGuard) + 188.114.96.96:2408]`; a missing half is a `?`) — the separate `Selected:` row
  is gone. `Selected` for a stored device is green. While a batch runs the `Scan` row counts dots and
  the loop repaints for it; the hint under it is muted. The footer names only `r` and `Esc`. The
  table headings (`#`, `S`, `endpoint`, `colo`, `ping`) are drawn even when the list is empty, and
  the panel is 88 % wide so the addresses are not squeezed.
- **Choosing a node is a mode.** `[s] Select node` opens the list: `↑`/`↓` move the highlight,
  `[Enter]` stars the row and leaves, `[Esc]` leaves without choosing, every other key is refused.
  The row becomes the mode's instructions while it is on. Walking can no longer choose, and outside
  the mode the arrow keys reach only `Scan`, `Select node` and `Create`.
- **A scanned node is born named and coloured.** Accepting an endpoint writes the row as
  `WARP <device short> (<protocol>)` — the account's code and transport, not the colo and address —
  and patches the measured `colo` onto it in the same transition, so the table shows the real code
  instead of a dash until the first tester run.
- **One navigation ring, no `Tab`.** `↑`/`↓` walk the device rows, `Scan`, `Select node`, `Create`,
  and back to the device rows; `Tab` no longer splits the panel into two panes. `[`/`]` walk the
  device selector beside `←`/`→`, like the group bar.
- **Two catalogues, and a node is still a snapshot.** Schema 29 adds `warp_devices` and
  `warp_endpoints`; `servers` does not reference either. A device keeps its keys and decoy, an
  endpoint keeps its address, port, colo, ping and timestamp, and accepting a pair writes one
  self-contained node through the existing path. Deleting a device never touches a node.
- **Scanning is cheap and bounded.** `n` measures a batch of 20 (capped at 40) from a seeded global
  shuffle of the `(prefix, octet)` pool, with a real tunnel per candidate and one `cdn-cgi/trace` for
  `colo` and latency — no YouTube suite. A candidate that never answered is not listed. `r` erases
  the list and starts a fresh shuffle; `Esc` cancels the scan and stops its sidecars.
- **Unwanted colos are a preference, not a refusal.** `warp_unwanted_colos` sits beside
  `warp_masque_sni` in `config-v1.json`, and `nekotui-defaults.toml` seeds `["DME"]` for a new or
  upgraded installation (`format = 2`). Such rows are painted red and sorted below every desirable
  row even when their ping is lower; the list itself is never displayed. A desirable row is selected
  by default.
- **`y` needs both halves.** With no device or no selected endpoint it opens a notice over the panel
  that says which half is missing; the panel returns with its state when the notice closes. The same
  device and raw endpoint a second time is a `WarpEndpointDuplicate` notice, not a second node.
- **The chosen endpoint is dialled first.** A node's own `tunnel.host:port` is passed as
  `preferred`, so an endpoint accepted on ARN is not silently replaced by a random DME draw at
  connect time.
- **Busy work is grey and `Esc` is two keys in one.** While a device is being obtained or endpoints
  are scanned, the working section is muted and says so. The first `Esc` cancels the create or the
  scan (a cancelled create stores no device), the second closes the panel; the footer names the one
  that is current.

### A WARP row says which colo its endpoint exits through

- **`colo` column in the WARP group**, between `svc` and the tester's columns. It is the code the
  node's endpoint last exited through (`ARN`, `DME`, `WAW`), and unwanted codes are red.
- **Measured by both tests.** `s` asks for it after the service suite and `l` pays one extra
  `cdn-cgi/trace` per WARP row, because a provider can rebalance BGP routes and the code can change
  within days. A trace that fails writes nothing — the previous answer is still the last fact.
- **No colo-based reordering in the table.** The row keeps the user's order; only the colour is new.
- **Schema 29 adds `servers.colo`**, nullable, so a row measured before this iteration reads as
  "not measured" rather than as a colo it never had.

## Unreleased — iteration 80

### A WARP row says what its tunnel carries

- **The WARP group has a `svc` column.** It shows which services the row's **own tunnel** carried on
  the last speed test, as letters: uppercase for a service that answered every endpoint, lowercase
  for one that answered partly (`D+G+C+y`). It is measured through the node's WARP sidecar and runs
  during <kbd>s</kbd>, not during latency — a latency sweep still costs one probe per row.
- **It is the strategy tester's target set and classification.** `ZapretTester::service_suite` runs
  one h1 pass over `MVP_TARGETS`, and `degree_from_probes` is the shared classifier, so a WARP badge
  and a zapret badge cannot disagree. The strategy verdict, its cache, the h2 demotion pass and the
  direct baseline are deliberately not part of it: a WARP node asks what its endpoint carries, not
  whether a strategy works on this machine.
- **The degree survives a restart.** Schema 28 adds the four `test_*` columns to `servers` — the same
  shape `zapret_strategies` has used since migrations 6 and 13. `test_total = 0` is "never
  measured", rendered as an empty cell, while a measured suite that answered nothing renders `0/9`.
- **Only in the WARP group.** Ordinary groups keep the exact layout they had; the column is a fact
  about the group the user is standing on.

### Turning chain mode off releases its AUX channels

- **The policy is one named constant.** `chain::RELEASE_AUX_ON_CHAIN_OFF = true` reads as: an AUX
  channel that existed to run behind the hop must not survive the hop's removal as a silently direct
  listener. The opposite reading — keep the channels and let them come up independently — is one edit
  away and is documented beside the constant.
- **The decision is a pure function.** `connections_after_chain_off` keeps only the Primary when the
  constant is true and returns the plan untouched otherwise; both readings are pinned by the same
  test. `set_chain(false)` applies it once, logs the number of released channels on the single
  `chain.intent_changed` line, and recomputes `socks_enabled` from what is left.
- **A TUN that exited through a released AUX comes down with it** through the model's existing
  `normalize` rule, not through a second copy of it.

## Unreleased — iteration 79

### XHTTP has an engine that can start it

- **An XHTTP node now runs on `sing-box-lx`.** Stock `sing-box` has never had XHTTP, and Xray 26
  refuses the shape most catalogues publish: **VLESS without TLS** (`vless without TLS or other
  encryption is prohibited`). On the live catalogue that is **281 rows** that no Xray configuration
  could start. `sing-box-lx` renders XHTTP in all four modes over TLS, REALITY and h2c, so a new
  XHTTP import is classified as `SingBoxLx` and shows the **`lx`** badge.
- **Working rows keep their engine and their badge.** The engine is a **stored** property: a row
  imported before this iteration keeps Xray — and `x` — as long as Xray can render it. A schema-26
  data step moves only the rows whose stored engine cannot render their own spec, and only to what
  the classifier names: on the live copy, `xray` 1 157 → 876, `sing_box_lx` 0 → 281, and **zero**
  VLESS rows remain on Xray without TLS. The 745 TLS/REALITY XHTTP rows were not touched.
- **The Xray-only features still select Xray.** `xtls-rprx-vision-udp443` and the `unsafe`,
  `randomizednoalpn` and `hello*` ClientHello presets outrank the transport, because lx cannot
  express them. Everything else lx can express already ran on stock sing-box.
- **An lx node is an ordinary sidecar.** Its renderer is the stock sing-box outbound builder with the
  XHTTP arm enabled; the plan dials its loopback SOCKS listener through `synthetic_socks_spec`, and a
  chain hop is the same `detour` + `chain-hop` pair every AUX uses. The process is admitted when its
  listener binds, like the Xray AUX, so the test — not the admission step — decides reachability.
- **Measured:** a no-TLS VLESS/XHTTP node served by Xray 26.10.31 was rendered by the product's own
  `lx` path, started, bridged and measured **available in 244 ms**; the same config through a local
  `chain-in` answered **204**. `sing-box-lx check` accepts the config that `xray run -test` refuses.
- **WARP was assessed for the same move and stays on Xray.** lx's `wireguard` endpoint can express the
  decoy natively (`i1…i5` + `jc`) and lx's `masque` maps the account's key material, and live probes
  matched Xray on the working accounts (one WireGuard account worked on lx where Xray failed in the
  same run). The gain for working rows is consolidation, not reliability, and the WARP subsystem's
  variant/SNI/probe machine is built around the current engine; the mapping and the live table are
  recorded for a dedicated iteration.

### A sidecar that loses its port is restarted, not failed

- **A latency sweep can no longer turn a working node red by taking its sidecar's port.** The
  sidecar's loopback port is chosen with `bind(0)` and released before the engine binds it, while a
  32-wide sweep reserves its own loopback ports at the same moment; a start that lost that race
  returned `PortBusy` and the row read `error` until the next test. `up_single` now retries such a
  start on a fresh port (three attempts) and reports every other start failure exactly as before.
  A retry is logged at `debug`, so the file log still says what happened without adding noise to the
  panel.

### The table says when a node has no encryption at all

- **`!` at the end of the badge.** Plain VLESS, a bare SOCKS proxy, a VMess/Shadowsocks row with its
  crypto switched off — any node with **no encryption layer of any kind** now reads `VLESSlx!` or
  `SOCKS!` in the protocol column, so it is visible at a glance which rows are safe to send traffic
  through and which are not (`ADR-0214`). REALITY/TLS, WireGuard/AmneziaWG, MASQUE, VMess default
  crypto and Shadowsocks AEAD never carry it; authentication does not count as encryption.
- **Derived once, stored, read from the summary.** `ServerSpec::is_encrypted()` is the single
  predicate; schema 27 adds `servers.unencrypted` and backfills it from `spec_json` in Rust, and every
  spec-writing path keeps it in step. The list query grows by one integer column and still never
  selects a spec, so the 100k-row budget is unchanged.
- **Order is engine, then warning.** The suffix names the engine (`x`/`lx`) and `!` comes last, which
  is why the protocol column is two cells wider than before the mark (7 → 9): the widest badge is
  `TROJANlx!`.

## Unreleased — iteration 78

### AmneziaWG has an engine, and an Xray AUX has a chain

- **AmneziaWG nodes import and connect.** A `.conf` whose `S`/`H`/`Jc` parameters are set is no longer
  refused: it parses as `ServerSpec::Awg`, keeps the obfuscation verbatim (`WgRange` for a number or
  a `min-max` range, the `I1…I5` tag strings untouched), and reaches the same import path from both
  the `.conf` grammar and an AmneziaVPN `vpn://` export, and the details window's `C` copy writes
  it back as a `.conf` (the only lossless export form; a share link cannot carry the fields). The
  badge was **`AWGl`** as shipped in this release (`AWGlx` from iteration 79, when the lx suffix
  became two letters): `protocol_badge` appends the engine, because the suffix names the engine, not
  the protocol.
- **The two kinds are told apart by fields, not by file name.** `S = 0` with `H = 1..4` is vanilla
  WireGuard (`Wgx` on Xray, including the `Jc`/`I` decoy); anything else is AWG on lx. A `vpn://`
  export is a container list: the side that carries a `last_config` wins, so the same link may hold
  a VLESS/REALITY outbound or an AWG profile. The 3.1 client writes that `last_config` as a JSON
  string whose `config` member is the `wg-quick` text; it is now unwrapped instead of failing as
  "not a WireGuard configuration". A `wireguard://` link naming AWG fields (`s1`, `h1`, `i1`,
  `headerprotectionkey`, the 3.x timers) is refused and points at the `.conf`/`vpn://` import,
  rather than connecting without its obfuscation.
- **A second engine beside the two the bundle already carries.** Stock `sing-box` has no
  `wireguard` endpoint with AmneziaWG's fields and Xray's outbound has no field for them either, so
  the product now ships `bin/sing-box-lx` (`Leadaxe/sing-box-lx` 1.14.4-lx.35, GPL-3.0-or-later) and
  starts it only on the AWG path (`ADR-0209`). The plan's own `sing-box` still owns the listeners,
  routing, TUN and accounting; the AWG sidecar is dialled through a loopback SOCKS port like a `WGx`
  node. `xtask sing-box-lx`, `just sing-box-lx` and both installers fetch/install/export it; the
  bundle verifier fails when it is missing.
- **The WARP engine type became a general one.** `WarpEngineKind` is now `SidecarEngineKind`
  (`Xray`, `SingBoxLx`) in `neko-domain`, the process owner and resolver moved from `warp` to
  `neko_runtime::sidecar`, and a sidecar launch names its engine instead of being WARP by
  construction. A fourth engine is one variant, one renderer and one resolver entry — the actor,
  ports, digests, readiness and sweep do not change.
- **Schema version 25** (`0025_sing_box_lx_backend.sql`) widens `servers.runtime_backend` to
  `('sing_box','xray','sing_box_lx')`. No row is converted: the step only widens what is legal, so an
  older build still understands every value it meets. The rebuild toggles foreign-key enforcement
  around its transaction (the `0004` pattern) so `profiles.selected_server_id` survives the upgrade.
- **Missing or broken is named, never silently downgraded.** A missing `sing-box-lx` answers
  `SidecarEngineUnavailable` and names the binary; a sidecar that starts but carries nothing answers
  `SidecarUnreachable`. Neither falls back to Xray or to plain WireGuard — a fallback would be a
  tunnel that looks configured and never comes up.
- **Chain mode no longer refuses a node that needs Xray.** The support table reads only the two
  protocols; `ChainBlock::XrayRequired` is kept as vocabulary and is never produced. An AUX whose
  `required_backend()` is `Xray` runs as an Xray sidecar whose outbound carries
  `sockopt.dialerProxy = "chain-hop"` and whose own config holds the `socks` hop to the Primary's
  `chain-in` (`ADR-0210`). The Primary's coordinator-managed Xray is unchanged; the renderer is the
  same `generate_config`, so the two cannot diverge.
- **Measured, not assumed.** A local Xray XHTTP server and the real VLESS/REALITY/Vision config both
  answer `200` through a stock sing-box `chain-in`, so the 1 026 `xhttp` rows, 114 `unsafe` uTLS rows
  and 7 vision-udp443 rows can be chain members. Xray remains their engine in this iteration;
  `ADR-0212` moves XHTTP to `sing-box-lx` in iteration 79, because the live sweep showed Xray 26
  refuses the 284 no-TLS XHTTP rows outright.
- **The chained Xray hop names its credentials the way Xray does.** The generated hop was
  `settings.auth.{user,pass}`, a shape Xray ignores, so every chained `*x` probe hit the Primary's
  `chain-in` unauthenticated and failed in 0–1 ms. It is now `chain::chain_hop_xray`
  (`settings.servers[].users[]`), pinned by a regression test. Live after the fix: a local XHTTP node
  measured **157 ms direct, 255 ms through the chain with `measured_via_chain=1`**; a real WARP
  Primary's `chain-in` answered `204`.
- **A parallel sweep queues; an ordinary sidecar is admitted on its listener.** The sidecar actor's
  eight-slot queue answered `RuntimeBusy` to the surplus rows of a fourteen-node sweep — five red
  `error` rows whose process was never attempted. Set-wide commands (`UpSpec`, `Retain`, `Stop`) now
  wait for a slot (`ADR-0211`), `RuntimeBusy` produces **no row verdict**, and the Xray sidecar
  returns its port as soon as the engine has bound it: reachability is the **test's** verdict, not
  the admission step's. A 17-row chained sweep went from ~90 s with five `error` rows to **12.5 s
  with zero**; a 195-row sweep finished in 82 s with zero queue errors. Its 46 remaining red rows
  were Xray's own `vless without TLS` refusal, which is the `ADR-0212` population.
- **`chacha20-poly1305` returns to stock sing-box.** Xray aliases it (and `xchacha20-poly1305`) to
  the same AEAD stock sing-box spells `chacha20-ietf-poly1305`; `required_backend()` no longer sends
  those rows to Xray, and the compiler projects the spelling at render time. The stored method and
  the exported URI are unchanged — only the engine and the rendered `method` change.
- `scripts/verify-static.py` asserts the new manifest, the three-engine member list, the lx pin, the
  chain-hop tag/alias and the two named errors; both packaging smokes stage the third binary.

## Unreleased — iteration 77

### A zapret exit reports its traffic, and the graph names its scopes

- **The exit's own `sing-box` is the accounting source.** A zapret exit terminates the client's SOCKS
  connection and opens a new one inside its netns, so it is the one process that sees every byte and
  destination. Its Clash API is now rendered (`experimental.clash_api`, a fixed container port
  `9090`), published on a second mapping that is **always** `127.0.0.1`, and found again through a new
  container label `nekotui.zapret.controller` (`ADR-0208`). No image rebuild: the pinned `sing-box`
  already carries `with_clash_api`.
- **The graph has four scopes, and only `All` promises each byte once.** `g` cycles
  `Off → Primary → Aux → Zapret → All`. `Primary` and `Aux` are views and overlap on purpose: in chain
  mode every AUX payload is carried by the Primary, so `All` adds AUX only when no chain is applied;
  a zapret exit is dialled directly and is always added. The arithmetic lives in one function
  (`all_scope_rates`).
- **The log panel shows exit connections.** One `[ZAPRET 2081] conn: -> example.com:443` line per new
  flow, deduped by the flow id, with the exit's own `:853` lookups suppressed (plumbing, not traffic)
  and no process named (inside the container the client is the Docker gateway).
- **An exit-only session can open the graph.** Visibility and the `g` cycle key off
  `socks_channel_count()`, and a fresh session starts on the most specific live source: Primary, else
  Aux, else Zapret. Before this, a machine whose only channel was an exit had an empty graph that
  could not be turned on.
- **Reading is bounded.** The exit list is refreshed every 5 s, the controllers at the existing 250 ms
  accounting cadence, and an exit whose controller does not answer is retried after 30 s — a container
  from a build without the API answers `ECONNREFUSED` forever. Probe exits are never sources.
- **An exit started by `0.1.76` or earlier is not accounted** until it is restarted: it carries no
  controller label. It keeps working; the reader skips it rather than guessing a port.
- `scripts/verify-static.py` asserts the rendered API, the loopback-only publish, the label, the
  reader and the four graph modes, and that `ADR-0208` records the four decisions.

## Unreleased — iteration 76

### `usque` leaves the product: Xray is the only WARP engine

- **One WARP engine, and it is the Xray the bundle already ships.** The one-release rollback that
  `ADR-0203` defined is complete: `WarpEngineKind` has a single variant (`Xray`), `render_for` no
  longer takes an engine, and the renderer that wrote a different binary's `config.json` is gone
  (`ADR-0207`). Both transports — `WireGuard` and MASQUE — are rendered by `xray_wg` / `xray_masque`.
- **The engine can no longer be found, because there is nothing to find.** `UsqueResolver`,
  `UsqueInfo`, `NEKOTUI_USQUE` and the control layer's per-transport binary dispatch are removed. A
  WARP node of either transport resolves `bin/xray` once and caches it, so a connect never pays for a
  process spawn. `doctor` and `warp status` report Xray for both transports; `masque_engine_kind`
  stays in the DTO as `"xray"`.
- **A `0.1.74`/`0.1.75` configuration file still loads.** `AppConfig::usque_path` and
  `warp_masque_engine` are removed from the struct and, because the loader does not deny unknown
  fields, the two keys are **silently ignored** rather than refused. The rollback was a per-run
  setting, not stored state: a machine that asked for it now runs MASQUE on Xray.
- **Schema version 24** (`0024_warp_one_engine.sql`) converts a stored `warp_profiles.engine =
  'usque'` to `xray` and narrows the CHECK to `engine = 'xray'`. The row keeps its id, name, endpoint,
  decoy, verdict and slot — its secrets are an ordinary MASQUE account the Xray outbound renders, so
  the engine changed and the registration did not. Like `0023`, the step runs only when the retired
  catalogue still exists and records the version either way.
- **Packaging requires one engine fewer.** `xtask usque`, `upstream/usque.toml` and `just usque` are
  deleted; `just upstreams` is `sing-box xray`. `bin/usque` is removed from the archivist, the bundle
  verifier, both installers, both `run-package` scripts, the launchers, the bundle smokes, the
  `NEKOTUI_USQUE` exports and `THIRD_PARTY_NOTICES`. WARP is still an emergency channel that needs no
  download when the network is gone, because Xray was already in the archive for `WireGuard`.
- **The absence is a check, not a hope.** `scripts/verify-static.py` fails if the manifest returns,
  if `usque` appears in the fetch/archive/install/run scripts, if the coordinator names a WARP engine
  of its own, or if `ADR-0078`/`ADR-0099` lose their supersession pointer to `ADR-0207`.
- **History is not rewritten.** `ADR-0078` is marked superseded in part (its account *wire shape*
  still holds), `ADR-0099` is superseded, and `ADR-0203` decision 5 is marked completed. Migration
  `0023` and its test data keep the old spelling because they describe the schema at v23.

## Unreleased — iteration 75

### The acquire path lists every channel, and a `.conf` is just another file the importer reads

- **A listener shared on the LAN is a channel again.** `_` makes the runtime bind `0.0.0.0`, and the
  acquire modal filtered every non-loopback address out — so a plan with one Primary and three AUX
  channels offered only the zapret exits, not even `:2080`. `warp_via_ports` now accepts a loopback
  **or wildcard** address (both are reachable at `127.0.0.1:<port>`) and still refuses a listener
  pinned to a specific foreign interface. The regression test carries all three shapes in one plan.
- **The acquire form draws the rows its arm uses.** `Generate` has `Source`, `Transport`, `Via`,
  `Create`; `Import` has `Source`, `Path`, `Create`. The inert `Path` the maintainer reported is
  gone, and so is the mirror-case inert `Via`; the cursor walks the visible rows and wraps.
- **The smart importer reads AmneziaWG `.conf` files.** A `[Interface]`/`PrivateKey` file — pasted
  text or a path — is detected by structure (`ImportFormat::AmneziaWg`), parsed into a `Wgx` draft
  and previewed like JSON or a URI list. A profile without a decoy gets the measured QUIC recipe and
  an explicit warning. A non-WARP peer or an AWG server's `S`/`H` parameters are refused by field;
  the Xray WireGuard outbound cannot render them, and a silent de-obfuscation would be a tunnel that
  never comes up.
- **The destination rule is the backend's.** `apply_import` refuses a preview carrying a `Wgx` draft
  when the selected group is the WARP group (`warp_label`) or a zapret group — with the group named
  and the preview left usable for a retry. Ordinary groups accept it.
- **A WARP node exports its own `.conf`.** `C` in the server details window copies an AmneziaWG
  `wg-quick` file built from the self-contained `WgWarpSpec` (keys, addresses, MTU, endpoint,
  reserved, keepalive, AWG `S/H/J/I` and the decoy). The title shows the key only for `Wgx`, and the
  notice says the text carries the private key. A round trip through the importer is a test.
- **`vpn://` selects the container that actually has a client config.** An AWG container's
  `last_config` goes through the same `.conf` parser as the smart importer. An export with no
  `last_config` anywhere — a server installation token with SSH credentials and no keys — is refused
  with its container names and the thing to export instead, rather than "nothing found". Verified
  against both client exports supplied for the check: a `.vpn` carrying an Xray `last_config` and the
  same connection as a standalone Xray JSON each import as one VLESS + Reality node with the SNI,
  uTLS fingerprint, Reality key, short ID and flow preserved.
- **A one-node file lands in the selected group.** A `.vpn` carrying one client connection, a
  one-outbound Xray JSON or a `.conf` is a node, not a subscription: `apply_import` inserts it where
  the cursor is. Before this, any file-path import created a `file://` subscription group named after
  the file. A multi-node file still becomes a refreshable source, and a URL is still a subscription.
- **The preview says why an entry was rejected.** `Invalid: 1` alone cannot be acted on, and it is
  the same word for a broken file and for a server installation profile. The window now prints the
  importer's own reason, says "Nothing to import" when there is no valid entry (so `Enter` does not
  apply an empty preview), and the WARP group's `a` → `Import` door names a `vpn://` file and points
  at the smart importer instead of answering "not a WireGuard configuration".
- **One `wg-quick` grammar.** The pure parser moved from `neko-runtime` to `neko_domain::wgconf`, so
  acquisition and the importer cannot drift; the runtime module keeps the endpoint pool and
  re-exports the parser under its old path.

## Unreleased — iteration 74

### The daemon survives its terminal, MASQUE rides Xray, and the acquire form names its path

- **Closing the terminal no longer touches the backend daemon.** `nekotui` installed no signal
  handler, so a terminal close killed it at an arbitrary instruction — including in the one window
  where a "switch engine" had already stopped and unregistered the daemon and the replacement
  embedded owner did not exist yet. `SIGHUP`/`SIGTERM` are now a **request** handled at the render
  loop's safe point: an embedded backend stops its own runtime, a daemon backend is told nothing, and
  an ordinary quit never changes the service (`ADR-0204`). The unified log still records what the old
  build did at 06:55:03: `launchctl bootout` called from `nekotui` itself, daemon removed, plist
  re-registered 11 s later.
- **A failed handoff restores the service.** If the embedded owner cannot be created after the daemon
  was stopped, `main` installs and starts the background service again before returning the error, so
  the installation is never left with no owner.
- **MASQUE runs on the Xray sidecar** (`masqueSettings.warp`), not on `usque` (`ADR-0203`). The
  loopback SOCKS listener, the AUX bridge, the port pool and the chain's `dialerProxy` rule are
  unchanged; a MASQUE node can now stand in a chain, and `h3` attempts are dropped when a TCP hop is
  present. `usque` remains an optional, deprecated rollback behind
  `warp_masque_engine = "usque"` for one release, with its path, binary, engine variant and
  `--http2` flag marked for removal.
- **The MASQUE TLS name is a setting with four levels**: the node's `masque_sni`, then
  `NEKOTUI_WARP_MASQUE_SNI`, then `warp_masque_sni`, then the documented default; `auto` walks
  `warp_masque_sni_candidates`, beginning with the name that tunnelled last for that node. Empty
  values, IP literals and non-names are refused before the sidecar starts; a Cloudflare name is
  allowed but warned about, because it is the one most networks cut first.
- **`Mx` is the badge for new MASQUE rows.** `Mu` stays readable forever and runs through Xray too;
  the badge records provenance, never the renderer. Store spelling, import/export, the row colour,
  the sidecar notice and the details pane handle both.
- **Schema version 23** (`0023_warp_masque_on_xray.sql`) rebuilds the retired `warp_profiles`
  catalogue to accept `masque + xray` while keeping every row, column and index and still accepting
  `usque` for the transitional flag. The step runs **only when the table exists**: an installation
  that has already retired it (`ADR-0117` drops it after the one-shot fold) records version 23 and
  keeps the catalogue gone. Running it unconditionally is what made the first packaged 0.1.74 build
  fail at launch with `no such table: warp_profiles` behind the generic "SQLite operation failed".
- **The acquire modal gains a `Via` row.** It lists every **live** loopback SOCKS5 endpoint of the
  applied plan — Primary, AUX and running zapret exits alike, by the port the runtime actually bound
  (`:2080`, `:2085`, …) — and defaults to `—` (direct). The chosen port is sent to the registration
  as `socks5h://127.0.0.1:<port>`, and a port that stopped reads as `—` rather than being passed to
  Cloudflare. The `Create` row is drawn as the footer's active chip: a solid accent block with the
  base colour for text, bold.
- **A fresh installation is seeded from the bundle's `nekotui-defaults.toml`.** The package stages
  the build's configured `[warp.masque].sni` beside its binaries; `AppConfig::load_or_create` copies
  it into the new `config-v1.json` **once** (first run, or after a corrupt file was quarantined) and
  never reads the packaged file again. An installation that already has a configuration is seeded
  the same way on the first start of this build, once: only an unset name is filled, a name the user
  wrote wins, the merge keeps every other key (including ones this version does not know), and a
  backup copy is made first. The `applied_defaults_format` marker is what keeps a later deletion
  deleted. The shipped name is a property of the jurisdiction the build targets — not a global
  recommendation — and the file's comments explain where to change it and how to fall back to the
  compiled default. The packaged file is never used to set environment variables.

## Unreleased — iteration 73

### The TUI can attach to a daemon that outlived the OS temp sweep

- **A daemon that ran for days could become unreachable, and the TUI died with `read daemon
  token`.** The discovery record and the API token lived in the runtime directory, which is
  OS-managed temporary state — on macOS `$TMPDIR/NekoTUI-<uid>`. The record is rewritten at every
  daemon start, the token is written once and only read, so an age-based sweep could take the
  credential and leave the record of the process that had minted it. The next `nekotui` read the
  live record, found no token, and aborted — even though the daemon was running and owned the
  runtime. Both files now live in the application **data** directory on every platform, beside
  `config-v1.json` (`ADR-0202`); nothing in `runtime_dir` is a credential any more.
- **An upgrade does not lock out the daemon it upgrades.** The client reads the current location
  first and the pre-`ADR-0202` runtime location second, pairing each record with the token from its
  own directory; the first daemon started after the move adopts the old token instead of minting a
  new one, then removes the old copy and the stale record. A daemon started by the previous build is
  therefore still reachable, and no client sees a rotation.
- **A missing credential is now a state, not an I/O error.** A record whose process is gone is "no
  daemon", so `--auto` still embeds. A record whose process is **live** while its token is missing
  or empty is reported as such — the address, the pid, the file, and how to restart the daemon so it
  mints a new token — and never starts a second runtime owner.
- **Both control files are installed atomically and over an existing file.** A token write goes
  through a temporary file, so a client never reads a half-written value, and a restart on Windows
  can replace the `daemon.json` a killed daemon left, which `fs::rename` refuses to do there.
- No format change; `nekotui paths` reports `daemon-file` and `token-file`; the diagnostic summary
  counts the record from either location.

## Unreleased — iteration 72

### The Flowseal pack is ours, and the vendor tree is split by role

- **The untrusted zapret.moe host is gone from the product inputs.** `upstream/flowseal-z2.toml`
  replaces the three installer/port manifests and names Flowseal's official repository **for
  reference only** (`revision = "local-flowseal-z2-1.10.3"`, because the ported text is ours);
  nothing fetches or self-replaces from it. The pack sources, `THIRD_PARTY_NOTICES`, the test
  fixtures and the asset list that carried the host name were rewritten with it.
- **`ALT9`, `ALT12` and `ALT13` are in the Flowseal zapret2 set.** `ALT9` is one entry (the
  1.9.4/1.9.5 pair was one lineage); `ALT12`/`ALT13`/`EXP` are ports of the z1 `.bat` files, without their
  `%GameFilterTCP%`/`%GameFilterUDP%` profiles (past the G4 capture-window cap). Pack `2026.11.4`:
  **23 strategies, 67 assets, 127 885 bytes**; lint **24 of 24**.
- **ZapretGUI's corpus is quarantined, not shipped.** The 149-file z1 installer tree and the
  107-file z2 tree moved to `tmp/iteration-72-quarantine/`. Four profiles were kept because their
  recipe is absent from Flowseal and they measured 9/9 (`FLARE1`, `YTDisBystro_31_1`,
  `datanoackpadencapmidsldwssize`) or cover Discord voice (`discord_voice_dtls`). The
  `original_bolvan*` files are ZapretGUI-authored despite the name and went with the rest.
- **The tree is split by role.** `packaging/zapret-pack/flowseal/` and `…/bobr/` each hold one
  `curated.toml` and one artifact; `fixtures/zapret/bat/` is the Flowseal z1 input,
  `fixtures/zapret2/presets/` the z2 inputs, `fixtures/zapret/profile/<supplier>/` the salvaged
  profiles. The ZapretGUI z2 pack, its recipes, its script command and its IR directory are gone;
  the pipeline is `import` → `pack-install` → `pack-install-bobr` → `import-suppliers`.
- **Deduplication is measured, not asserted.** `scripts/zapret-z1-dedup.py` ranks every non-Flowseal
  z1 row against Flowseal on the catalog IR: 0 exact copies, 0 at token Jaccard ≥ 0.80, but every
  ZapretGUI row shares its mechanism (`ops` = 1.000). The `_allsites` twins are 0.984–0.985 tokens
  apart, which is the artificial inflation the purge removes.

## Unreleased — iteration 71

### `shift+o` points the system proxy at the cursor's AUX channel

- The system proxy was only ever able to dial the **Primary**: `o` promoted the remembered selection
  when the runtime was AUX-only and then pointed the OS setting at the Primary's `socks_addr`. It now
  has the same per-row gesture the TUN got in `ADR-0169`: **`shift+o`** points the machine's proxy at
  the SOCKS listener of the server under the cursor's **AUX channel**. `o` keeps its meaning.
- Same rules as `shift+t`, deliberately: an already-on proxy is turned **off** by either key
  whichever endpoint it had (moving a live machine-wide dial must not be a silent second press); a row
  with no AUX channel gets a modal that names `+` and `shift+<n>`; and a confirmation names the row,
  the channel and the port before anything moves. `Enter` applies, `Esc` cancels.
- The enable half is **one** implementation now (`enable_system_proxy_on_endpoint`): the Primary path
  and the AUX path differ only in how they resolve the endpoint, so the OS snapshot, the journal, the
  rollback and the `SystemProxyChanged` event cannot drift apart between them.
- Wire: `POST /v1/runtime/system-proxy/aux` + `SystemProxyAuxAction { server_id }` (`ADR-0170`). The
  port is resolved by the service from the applied snapshot and never sent by a client, so an AUX
  channel that is not observed ready is refused before the OS is touched. The old route is untouched
  (`R-09`).
- The key survives a Russian layout (`Щ` → `O` in `normalize_russian_layout`), and the TUI binds it in
  the runtime context beside `o`.

## Unreleased — iteration 70

### A TLS mod follows the blobs it modifies, so eleven strategies start

- **`--dpi-desync-fake-tls-mod` is positional in `nfqws`, and the compiler emitted it first.** The flag
  rewrites `tls_fake_last` — the blob the *preceding* `--dpi-desync-fake-tls` loaded — and every blob
  after it inherits the value (`nfq/nfqws.c:3028`, `:3043`). Emitted among the profile-level flags it
  therefore landed on **every** blob, including the four-byte literals some presets keep beside a real
  ClientHello, and `onetime_tls_mod` refused the strategy with `could not mod tls` (`:1529`, `:3519`).
  A second ordered list, `AFTER_FAKES_FLAG_ORDER`, now emits it after the fakes (`ADR-0191`).
- The `FAKE TLS AUTO` family is unaffected and is now covered by a test: a profile with **no** explicit
  fake still gets the flag, because `dp_fake_defaults` (`nfq/params.c:245`) builds the default
  ClientHello after argv parsing and copies `tls_mod_last` into it.
- Measured in the exit image: `original_bolvan_v2_badsum_1` dies with `could not mod tls` before the
  change and reaches `setpcap: Operation not permitted` after it. 11 catalog rows.

### A repeated `--dpi-desync` replaces instead of accumulating

- **`nfqws` assigns its three desync slots on every occurrence** (`nfq/nfqws.c:2602-2615`), so a second
  `--dpi-desync` in one profile keeps only the last. `parse_modes` appended, which turned the corpus's
  `multidisorder` followed by `multisplit` into `multidisorder,multisplit` — a combination the engine
  refuses with `invalid desync combo`. It now assigns (`ADR-0192`).
- **`--dpi-desync=none` is refused rather than skipped.** `desync_mode_from_string`
  (`nfq/desync.c:187-225`) has no `none` arm and returns `DESYNC_INVALID`, which the engine turns into
  `invalid dpi-desync mode` + `exit_clean(1)` (`nfq/nfqws.c:2611`). Skipping it shipped the *earlier*
  mode for a source that had switched desync off. Nothing in the corpus spells it.
- Measured: `original_bolvan_v2_badsum_test` died with `invalid desync combo : multidisorder+multisplit`
  and now reaches `setpcap`.

### A `--dpi-desync-fakedsplit-pattern` that names a file is a blob

- **The field was `Option<String>`, so the corpus's `bin/` prefix survived into the argv and the file
  was never staged.** The engine loads the flag through `load_file_or_exit` (`nfq/nfqws.c:2930`) — the
  same function every `--dpi-desync-fake-*` uses — so a name is a file and has to be an asset.
  `Technique::FakedSplit::pattern` is now `Option<FakePayload>`, the importer parses it with the blob
  parser (refusing `!`, which is special-cased only for `--dpi-desync-fake-tls`), `asset_names` registers
  it, and the asset walk collects it (`ADR-0193`). `0x00` stays a literal — 43 of 46 occurrences.
- Measured: `bystro292_2` and `ytdisbystro-31-2` died with `could not read bin/tls_clienthello_N.bin`
  and now reach `setpcap`.

### `known-bad.toml` is empty, because all six of its entries were our defects

- The seed filter listed six `unusable` rows and one `harmful`. The six are exactly the three defects
  above, and the file now says so and lists nothing: an entry belongs there only when a strategy
  **cannot be launched at all**, and none of the 186 rows is in that state (`ADR-0188` unchanged).
- The `harmful` entry, `general ALT11 [flowseal·z2]`, was removed on the maintainer's rule: `harmful` is
  a measurement of this network on one day, not a property of a strategy that runs. It stays in the
  catalog and stays visible.
- The header no longer calls itself a proposal — it has been read by `SeedFilter` since iteration 69 —
  and the test that asserted "seven entries" now asserts that every entry is complete instead, so a
  legitimately empty file is not a test failure.

### The z1→z2 adaptation contract is written down, and the z2 bundles are audited

- **`docs/zapret-z1-to-z2-adaptation.md`**: both pinned engines (`nfqws` v72.13, `nfqws2` v1.0.6 /
  `lua_compat 6`) and the corpus pins, one row per zapret1 knob with its zapret2 spelling and the source
  line that justifies it, the three mechanism differences a naive port gets wrong, a ten-line checklist,
  and the deviations the vendored corpus already carries.
- **The one that matters is `tcp_ts_up`**: `nfqws1` put the TCP timestamp option first, `nfqws2` does
  not, and Linux then *accepts* a forged bad-ack segment — so a port of a `fooling=ts` strategy must
  carry `tcp_ts_up` on the step that forges the ack (`zapret2/docs/manual.md:3629`,
  `lua/zapret-lib.lua:924`).
- **`lab/z2/z2_bundle_audit.py`** checks every zapret2 bundle the product exports: each `--blob`,
  hostlist, ipset and `--lua-init` resolves; each `--lua-desync` names a function the pinned lua or the
  bundle defines; `--qnum` agrees with the nftables rule. **21/21 clean** — the zapret2 load path has no
  reference defect, so a "blue" row is not explained by loading.

### One ported preset violated the contract, and a lint now refuses that class

- **`general FAKE TLS AUTO v2` forged `tcp_ack=-66000` on twelve steps and carried no `tcp_ts_up`**,
  while its sibling `general FAKE TLS AUTO` carries it on all twelve — the golden IR says it in one
  line: the sibling has `tcp_ack: 12, tcp_ts_up: 12`, `v2` has `tcp_ack: 12`. That is the `tcp_ts_up`
  rule broken in a strategy the pack ships. Twelve `:tcp_ts_up` tokens were added; nothing else was
  touched. `rawsend_dissect_segmented` applies the step's own arguments as fooling when no explicit set
  is passed (`lua/zapret-lib.lua:1235-1236`), so the flag is consumed by `multidisorder` exactly as by
  `fake` — the omission was consequential on all twelve, not only on the six `fake` steps.
- **`scripts/zapret-z2-port-lint.py`** enforces the four structural rules of the adaptation contract —
  no zapret1 flag in a zapret2 preset, `tcp_ts_up` on every step that forges `tcp_ack`, every `blob=`
  resolves, `zapret-lib` loads first. **22/22 presets pass** after the correction, and the mutation
  probe (removing the twelve tokens again) fails with twelve findings. It is step 2 of the re-vendor
  procedure, so the defect fails a command instead of shipping.
- **The pack's revision moved `2026.10.6` → `2026.11.2`**, because `pack_install` reconciles by slug and
  an unchanged id would report the previous bytes as "19 unchanged". `fixtures/zapret2/README.md` gains
  a correction table with the new digest, so its "verbatim" claim stays true.
- Verified end-to-end: `nekotui zapret export` of the corrected strategy writes
  `tcp_ack=-66000:tcp_ts_up` on all twelve steps of the `argv.txt` a container is started from.

### The z1↔z2 parity is measured, and the ports are not rewritten (`ADR-0194`)

- **Measured on real video, wave-aware**: 16 blocks, 10 open, one shared media URL per block (a per-arm
  `yt-dlp -g` compares CDN nodes, not strategies — run 2 proved it), randomised order inside a block.
  The z2 port of `ALT13` and the two hand-ports of `SIMPLE FAKE` behave like their zapret1 sources:
  `alt13z1` 9/10, `bobr`/`sfz1`/`sfz2`/`sfz2nots` 8/10, no systematic loser.
- **Discord, as far as it can be measured without an account**: `discord.com/api/v9/gateway`,
  `cdn.discordapp.com` and `media.discordapp.net` all fail from a direct connection on this network
  (`000`) and are answered by **every** arm — 200, 403 and 401, the last two being Discord's own answers
  to an unsigned request. The z1 and z2 arms are indistinguishable. A media *stream* stays unmeasured:
  it needs a signed URL.
- **The `tcp_ts_up` experiment was mis-designed and the run said so**: `general SIMPLE FAKE` forges
  `tcp_ts` and no `tcp_ack`, so `sfz2` and `sfz2nots` are identical by construction. Their agreement in
  all ten blocks is a negative control that behaved as predicted, not evidence about the rule. Both
  defects of the design are written into §5.2 rather than quietly fixed.
- **The ports stay text.** Rewriting the 19, or generating them from the Flowseal `.bat` corpus, would
  produce a corpus only this project can regenerate — the next upstream release could not be ported by
  anyone else. The format stays the community's, the structure is linted, the meaning is measured
  (`ADR-0194`).
- No zapret1 equivalent is written for a zapret2 Lua module: `nfqws` has no Lua, so the mapping is
  one-way. What a port owes is that a module is declared, carried and hashed — which `ADR-0186` already
  does and the bundle audit already checks.
- The two seeding-filter integration tests no longer pin `known-bad.toml`'s contents. They derive their
  expectation from the list, so an empty list reads as "149 of 149 install" — the regression test for the
  three compiler fixes — and the filter's wiring is tested separately against a list the test owns.

### The live catalog is re-seeded, the lab is unloaded, and a placeholder is reported at import

- **A closed TUI, a backup, then a user-shaped seed.** All zapret rows were deleted from the platform
  home (`~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`) and the pipeline run in the user's
  order: `import` → `pack install` → `pack-install-bobr` → `import-suppliers` →
  `pack-install-zapretgui`. **193 rows** (171 zapret 1 + 22 zapret2), no duplicate names, no active, no
  `unusable`, `integrity_check` ok. `NEKOTUI_HOME` is not a way to name that home — `AppPaths::under`
  adds a `data/` segment — and `scripts/zapret-ctr.sh` already unsets it for the `package` home.
- **Only `pack-v1.jsonl.deflate` moves.** Three packs, three allowlists, three golden IR directories,
  three `pack_id`s. All 19 `fixtures/zapret2/ir/` files change because `pack_id` is in every strategy's
  provenance; only one has a content change. `bobr-v1` and `zapretgui-z2-v1` are untouched, all three
  `zapret-pack-check` runs are byte-for-byte "up to date", and only `pack-v1` is `include_bytes!`-ed
  into the binary. `fixtures/zapret2/README.md` now says so.
- **A fill-in placeholder is reported rather than discovered at launch.** `bystro292_1/2` ship
  `--ipset-ip=XXX.XXX.XXX.XXX/XX`; nfqws1's `parse_ip_list` cannot read it and exits 1 before it
  touches a packet. The raw option is still emitted verbatim — the preset is a template the user edits —
  but the import now raises `placeholder_value` naming the flag and the startup failure. Three tests pin
  the rule, its false-positive boundary and the two corpus files. Nothing goes into `known-bad.toml`.
- The twelve test containers are stopped, removed and pruned; ports 2080–3030 are free. The packaged
  binary was rebuilt and its `zapret export` of three strategies is byte-identical to the debug build's,
  so the three compiler fixes travel into `dist/`.
- The workspace version moves to **0.1.70** (`ADR-0184`: `0.1.<iteration>`), in `Cargo.toml`,
  `Cargo.lock` and `project.json`'s `workspaceVersion`. Final gates: fmt / both checks clean,
  **1694 passed / 13 failed / 6 ignored** (the 13 are the standing sandbox refusals), verify-static
  238 passed.

### A tester verdict explains itself, a sweep re-measures, and duplicates are only documented

- **`harmful` and `error` now write the comparison that decided them into `test_reason`.** Iteration 69
  wired that column to `unusable` only, so the seven `harmful` rows in the live catalog held `''`
  beside an empty `0/0` degree — a one-word verdict nobody could check. `verdict_reason()` builds the
  sentence from the run's own probes and baseline (`0/9 … while 2/2 control endpoints answered on the
  machine's own path`), and the CLI's `why` line now prints it for every non-numeric verdict. Numeric
  verdicts still clear the column. `ADR-0195` amends `ADR-0190`'s two decisions; the TUI stays one word.
- **The seven rows are re-measured, not backfilled.** They were measured at 17:36–17:45, before the
  `tcp_ts_up` correction to `general FAKE TLS AUTO v2` was packed, so at least that verdict described an
  argv the catalog no longer holds. A known-good control (`general ALT9 1.9.4 [zapretgui]`, 9/9 over
  h1 and h2) proved the tier and the network healthy first; then each row was re-run with
  `--refresh`. No DB row was edited by hand. `alt11` on zapret1 was already documented as harmful in
  `tester.rs` (2026-10-07): its last profile claims every flow, and `fake:blob=tls_max:tcp_ts=-600000`
  is fatal to unblocked traffic on this network. The re-seed simply measured it again — `harmful` is a
  measurement of this network on this day, not a property written into the strategy.
- **The z2 ALT9 rows were never lost.** `general ALT9 1.9.4 / 1.9.5 [zapretgui]` sit at sort 4000/4010
  and both measure `reachable 9/9`. What does not exist is a **Flowseal** z2 port of `general ALT9`:
  the pinned 19-preset `zapret2-youtube-discord` corpus never ported it, and versioned names were
  excluded from that allowlist in iteration 26. `known-bad.toml` held seven entries, none of them an
  ALT9; iteration 70 emptied it and all seven strategies are present in the live catalog again. There
  is nothing to restore.
- **Pressing `l` again measures every row from the cursor.** `sweep_step` passed `refresh = false`, so
  a row inside §9.4's 60-second window was answered from the database in the same tick as its
  `testing…` announcement — it looked skipped although the selector list always included it. The sweep
  now uses the service's existing `refresh` bypass; the single-strategy `test` keeps the window, and
  `begin_test`'s mutual exclusion still means a second `l` cancels rather than double-probing
  (`ADR-0196`).
- **`testing…` survives another reader replacing the catalog.** `TestOutcome::Testing` is an event, not
  a store row, so a full re-read on `OperationFinished`, a `LayerRestore` or a late `PendingZapret`
  used to drop it mid-probe. `UiState` now remembers the in-flight row id, all three catalog
  assignments go through `replace_zapret_catalog`, and the sweep's end clears the marker before the
  read-back. The store and daemon are unchanged (`ADR-0197`).
- **`known-duplicates.toml` documents the zapretgui lineage and filters nothing.** Command-line
  comparison does **not** support "different versions of Flowseal under different masks": the best IR
  token Jaccard against a Flowseal row is 0.349, and the `1.9.9a game filter` family carries 48
  `--new` markers against Flowseal's 8. The one strict near-duplicate is inside zapretgui — z2 ALT9
  `1.9.4` vs `1.9.5`, 241 lines each, 16 different. Nine pairs are recorded with a closed
  relationship vocabulary and file-level evidence; a validation-only loader has no production caller,
  and a mutation-probe guard fails if anyone ever wires it into `SeedFilter` (`ADR-0198`).
- Four more ADRs (`ADR-0195`…`ADR-0198`), four new report sections (§14–§17), and two stale claims
  repointed: `known_bad.rs`'s module doc and §1 of `docs/zapret-z1-to-z2-adaptation.md`.


### Six `nfqws2` presets cannot work on the pinned engine, and are corrected

- **The z1/z2 asymmetry the maintainer reported has two causes, both in the preset text.** Every
  `nfqws1` row that failed measured `unreachable`; six of nineteen `nfqws2` rows measured `harmful` —
  traffic broken by the strategy that was supposed to fix it. Reading the pinned engine (`ADR-0199`)
  and bisecting each row through a live container exit named them.
- **Cause 1: a header field forged on the real payload.** `multisplit` and `multidisorder` transmit
  `desync.dis.payload` and call `rawsend_payload_segmented` with no options, so
  `rawsend_dissect_segmented` applies the whole `desync_opts()` fooling set to the **real** segments
  (`lua/zapret-lib.lua:1233`, `lua/zapret-antidpi.lua:483`); `fakedsplit` passes `opts_orig` for
  exactly this reason (`:826`) and `hostfakesplit` says «FOOLING AND REPEATS APPLIED ONLY TO FAKES»
  (`:699`). `general ALT11` and `general FAKE TLS AUTO ALT3` carried `repeats=8:tcp_ts=-600000` on six
  `multisplit` steps, `general FAKE TLS AUTO v2` carried `tcp_ack=-66000:tcp_ts_up:repeats=11` on six
  `multidisorder` steps. Only the header-forging argument was removed — `repeats` measured harmless
  (kept, `google 200` three times) and `general FAKE TLS AUTO ALT2` ships `repeats=8` and measures
  `reachable 9/9`.
- **Cause 2: a fake parked inside the stream.** `general ALT8`, `general FAKE TLS AUTO ALT` and
  `general SIMPLE FAKE ALT` carried `tcp_seq=2`; the receiver keeps whichever segment arrives first, so
  a fake shifted by two bytes overlaps the real payload by all but two and *is* the payload. They now
  carry `tcp_seq=1000`. The corpus is a natural experiment: every preset using `2` measured `harmful`,
  every preset using `1000` (`general ALT4`, `general FAKE TLS AUTO ALT2`) measured `reachable 9/9`.
- **Measured end-to-end after the rebuild and re-seed:** `general FAKE TLS AUTO ALT`, `…ALT3` and
  `…v2` went `harmful 0/9` → `reachable 9/9`; `general ALT11` → `unreachable 8/9`, `general ALT8` and
  `general SIMPLE FAKE ALT` → `unreachable 7/9`. The catalog now holds **zero** `harmful` rows, from
  six.
- **The lint refuses both shapes.** `scripts/zapret-z2-port-lint.py` gains **P5** (no
  `tcp_ts`/`tcp_ack`/`tcp_seq`/`tcp_md5` on a step that sends the real payload) and **P6** (a fake's
  `tcp_seq` shift ≥ 1000); a mutation probe over a copy of the corpus with the corrections reverted
  yields 29 findings across five presets (16 P5, 13 P6) and moves the summary from `22 of 22` to
  `17 of 22`, so neither rule is vacuous.
- **The pack records the deviation.** `pack_id` `2026.11.2` → `2026.11.3`, a correction table in
  `curated.toml` with the reason per preset, six new digests in `fixtures/zapret2/README.md`, the two
  causes in the pack README, and §4.5 + §7 in `docs/zapret-z1-to-z2-adaptation.md`. The allowlist's
  ALT9 exclusion is now stated where the entries are: the `flowseal·z2` band is nineteen rows by
  design, and the two z2 ALT9 presets are the ZapretGUI pack's (sort 4000/4010).
- One new ADR (`ADR-0199`), a re-seeded live catalog (193 rows: 171 `nfqws1`, 22 `nfqws2`, pack
  `2026.11.3` for nineteen of them), and report §20 with the before/after pairs.


## Unreleased — iteration 69

### A capture window has a direction, so a strategy's inbound half can run

- **`general ALT13 mod+TIMER [bobr]` could not be imported, and would have been harmful if it could.**
  Its idle watchdog arms a timer on the outgoing ClientHello and cancels it on inbound bytes; the
  capture rule steered outbound only, so the timer was never cancelled and every healthy connection
  would have been reset three seconds in. `WindowSpec` gained `inbound`, and `capture::ruleset`
  renders a second chain (`input`, hook priority −150 — upstream's `input_hook`) matching `sport`,
  feeding the same queue (`ADR-0185`).
- **The pack builder's direction gate no longer refuses what the IR can now express.** G3 refused any
  `--in-range` other than the literal `x`, with the reason "asks for a direction the IR cannot
  express" — true when it was written. It now refuses only `--wf-*-in`, which declares an inbound
  *port set* the single-window IR cannot carry.
- The flag is `false` in the serialised IR of every outbound-only strategy, so all 21 golden IR files
  are byte-identical to `HEAD`.

### A strategy-owned Lua module is IR data, not a seventh pinned module

- **The pinned Lua is a closed set of six files under `/opt/zapret2/lua`**, and `stallaware.lua`
  belongs to one strategy and lives where its assets are materialised. `Nfqws2Program::lua` carries
  it (`Nfqws2LuaModule { name, asset, functions }`), the compiler emits
  `--lua-init=@/zapret/<file>` after `lib`/`antidpi` and before `auto`/`obfs`, and a new rule **V9**
  refuses a malformed module (`ADR-0186`).
- **The exported names are read out of the bytes** (`lua_functions`), so there is no second list to go
  stale: G2 accepts a `--lua-desync` name the module defines, and a `local function` is not an export.
  A module that redefines a pinned global is refused at compile time — the pinned file loads first and
  would win, so the strategy would run the engine's version and its own file would be dead weight.

### The vendored corpus gains `general ALT13 mod+TIMER [bobr]`, and the seeding bands stop overlapping

- **`just bobr-pack-build`** builds a pack of one (8 assets, 11 591 bytes deflated) from the measured
  profile plus the lab's watchdog; `just bobr-pack-install` installs it. A pack of its own because its
  provenance is two origins — the Flowseal `general ALT13` body and a module authored here — and a
  pack header carries one (`upstream/bobr.toml` says both).
- **`curated-z2` and `zapretgui-z2` were both `2000–2999`**, and both packs are installed into the
  same database, so the 149 appended supplier rows landed in a range a later pack wrote into. Every
  band is now disjoint and follows the order the seed commands run in: z1 0–999, Flowseal z2
  1000–1199, bobr 1200–1299, appended suppliers 1300–2999, `curated-z2` 3000–3999, ZapretGUI z2
  4000–4099. The pipeline gained the `pack-install-bobr` step in all three recipes that compose it.
- **`packaging/zapret-pack/known-bad.toml` now has a reader** (`neko_import::zapret::known_bad`): a
  triple key `(source, engine, upstream name)`, three verdicts — `unusable`, `harmful`,
  `broken-by-conversion` — and a refusal for an unknown engine, an unknown verdict or the same
  strategy listed twice.

### A strategy measured bad is filtered at seeding, and the skip is reported

- **`SeedFilter` is one predicate with two callers**, `import_directory` and `pack_install`, so the
  pack path cannot install the row the importer would skip. Measured through the real CLI on a
  throwaway home: **149 total, 144 imported, 5 skipped** for the supplier corpus, **18 added,
  1 skipped** (`general ALT11 [flowseal·z2]`, `harmful`) for the pack.
- **A skip is never silent.** `ZapretSkip { source_file, name, engine, verdict, reason, evidence }`
  rides on both reports and counts toward the total; the CLI prints the verdict, the reason and the
  evidence, and names `--include-skipped` as the override. The corpus keeps every file it had — the
  filter is a seeding default, not an edit (`ADR-0188`).
- **`broken-by-conversion` is its own verdict.** `bystro292_1 [zapretgui]` fails on a blob that never
  materialised, which is a defect to fix rather than a strategy to write off; flattening it into
  `unusable` is what made the audit's class B invisible.

### A name held on two engines carries its engine in the name

- **Seventeen Flowseal names exist once per engine**, and `nekotui zapret test "general ALT11
  [flowseal]"` answered `names 2 strategies` — so the `9/9` a user read belonged to the *other*
  engine's row. A curated entry may now carry an explicit `display`, and the second row uses it:
  `general ALT11 [flowseal·z2]`, engine inside the bracket where "where this came from" already lives
  (`ADR-0189`).
- **The slug never moves.** `display` overrides the name only; the pack identity `pack install`
  reconciles against is unchanged, and the pack builder refuses two entries with one display name.
- **A fresh seed holds every name once**: 186 rows (165 `nfqws1` + 21 `nfqws2`), `ambiguous_names()`
  empty, 16 `·z2` rows, and `general ALT11 [flowseal]` resolves to exactly one strategy.

### A full house is measured twice, and only the letter changes

- **`general ALT4 [flowseal]` reads `9/9` over HTTP/1.1 and `8/9` over HTTP/2** (measured in the lab;
  the endpoint it loses is the video CDN, and a real `yt_dlp` download cannot resolve the video through
  it). The tester asked one question, so the row was green and the browser was broken.
- **One extra pass, gated three ways**: only after a full house over h1, only over h1's own route, and
  never on `ProbeRoute::Host`. Cost is ~0.8 s on a working strategy and **zero on the ~125 broken
  rows** of a sweep (`ADR-0187`).
- **The demotion lands in `partial_groups`**, which already renders lower-case: the row becomes
  `9/9 D+G+C+y` in **blue** instead of `9/9 D+Y+G+C` in green. `zapret_degree_color` gained one
  condition — green requires `partial_groups.is_empty()` — and it can only ever demote. The `n/9`
  number, the database columns and the grey/blue/green bands are unchanged.
- The CLI prints the second pass as one `h2` line plus the endpoints it lost.

### A verdict with no numbers keeps its reason in the row

- **`unusable`/`harmful` were one word with nothing behind them**, so a re-run that reached the same
  verdict looked identical to the previous one and the reason lived only in a log that rotates at
  10 MB. The report carries `reason`, the store keeps it in `zapret_strategies.test_reason`
  (`migration 0022`, schema 22), and the CLI prints it under a `why` line (`ADR-0190`).
- **The column is written on every observation, `''` included**, so a strategy that was `unusable`
  yesterday cannot keep its refusal text beside today's green row.
- **The TUI does not show it.** `ADR-0092`'s one-word row is untouched; the column is for `sqlite3`
  and for whatever surface wants it later.

### A test that had never run

- `restore_never_calls_ensure_primary` in `neko-control/src/layer.rs` had no `#[test]`, and its
  doc comment had drifted onto the test below it, so §16.2's in-crate half had never executed. It is
  registered and green, and the `dead_code` warning it produced is gone. Pre-existing at `HEAD`
  (`37de296`), not a regression of this iteration.

## Unreleased — iteration 68

### The exit starts on the carrier that forwards, so the desync reaches the wire again

- **The reported symptom was the carrier, not the strategy or the image.** Every strategy measured
  `2/9` — only Cloudflare and Google, the endpoints no strategy modifies — because the exit was
  running in **Docker Desktop's** engine, whose userspace stack inserts the fake hostname segment
  into the container's stream: the server builds its handshake from it and the client fails with
  `SEC_E_DECRYPT_FAILURE`. The identical bundle on a native `dockerd` inside WSL2 answers
  `www.youtube.com` **200** and `i.ytimg.com` **404**, exactly as the macOS reference does.
- **`Carrier::ensure_daemon` no longer settles for a carrier that merely answers.** On Windows a
  daemon naming `Docker Desktop` is not ready, so the native WSL2 `dockerd` is started before it
  (`ADR-0180`) — the branch `ADR-0165` promised but the early return made unreachable. If the native
  daemon cannot start, the Desktop carrier is still used and the log says the desync cannot reach the
  wire.
- **The live exit was re-created on the native daemon** with the same bundle, labels and published
  port, and re-measured from the host.

### A snapshot names the exit's engine, and a boot restore stops refusing itself

- **`f` restored four connections and skipped `general ALT [flowseal]`** with `it names 2
  strategies`: the snapshot stored only a display name, which the catalog holds once per engine
  (`ADR-0086`). `LayerExit` now carries the container's own engine label, and the restore passes the
  engine-qualified selector (`1:…`/`2:…`) to `enable_at`/`exit_share` — in the plan, in the rollback
  that re-raises the exits the transaction stopped, and in the LAN re-share (`ADR-0181`). An older
  row without the field keeps the bare-name path.
- **A reboot with `NEKOTUI_RESTORE=full` failed with `the composition changed; try again`** because
  the restore's `T1` re-planned from the *manual* snapshot while a start restores the *auto* one.
  The transaction now takes the row it was planned from: the automatic restore compares against it,
  and `f` still re-reads its own saved snapshot, which is the race `T1` exists for (`ADR-0182`).
- **The automatic branch has a regression test.** `auto_restore_re_plans_from_the_auto_snapshot`
  saves an auto row and a deliberately different manual row and drives the crate-private
  `restore_auto_layer`; with the old `T1` restored it fails with the reported `StaleRevision: the
  snapshot's composition changed after the confirmation`, and with the fix it finishes cleanly.
- **The `run-package` home's strategy catalog was wiped and rebuilt from the ecosystem script, to
  check that seeding works from an empty table.** All 192 `zapret_strategies` rows were deleted and
  the engine slot cleared the way `zapret_delete` clears it; `just net-ctr-setup` rebuilt the image
  and the rows (`import` 22, `pack-install` 19, `import-suppliers` 149, `pack-install-zapretgui` 2)
  back to the same 192/171+21 split with no duplicate names, and an exit started from that catalog
  answers YouTube 200. A second run of the recipe is idempotent.

### The version counts finished iterations

- **The workspace is `0.1.68`** — `0.1.<iteration>` while the project is counted in iterations. The
  number is written once, in `[workspace.package] version` of the root `Cargo.toml`; every member
  inherits it (`version.workspace = true`) and the binaries report it through
  `env!("CARGO_PKG_VERSION")`, so a rebuild bumps `nekotui --version`, `nekotuid` and the
  connection's `app_version` with no other edit (`ADR-0184`).
- `project.json`'s `workspaceVersion` mirrors the manifest; nothing reads it at build time.
- Test fixtures and test-only scripts keep their own constants (`app_version: "0.1.2"` in the slice
  tests, `test-install-sh.sh`'s fake release): they check that whatever the build reports travels
  into the record and the release layout, not that the number is today's.

### A boot with no interface restores on the carrier that forwards

- **The restore after a reboot is the daemon's own, and it was landing the exit on Docker Desktop.**
  The logs put `layer.restore_started auto=true` one second *before* the interface's process, so
  nothing had to be added for the daemon to restore by itself — but the exit it created could not
  desynchronise (YouTube `000` through it), which is the failure `ADR-0180` is about.
- **A cold boot now finds the distribution the ecosystem was set up with.** `ensure_wsl_daemon` knew
  one only from `NEKOTUI_CTR_WSL_DISTRO` (a Task Scheduler action carries no environment) or from the
  *running* distributions (empty after a boot); the default distribution from `wsl -l -v`'s `*` row is
  now one last candidate, and nothing else is started (`ADR-0183`).
- **The bootstrap survives the trip.** Passed as an `wsl.exe` argument it arrived mangled (measured:
  `sh: 7: [: Illegal number:`), so it goes on standard input to `sh -s`; and it now polls the socket
  for up to twenty seconds before exiting, because WSL tears the session down and killed the
  still-initialising `dockerd` with it (empty log, no socket, no process).
- **The startup carrier wait covers a cold login**: `60` and `90` seconds added to the schedule.
- Verified with no `NEKOTUI_CTR_*` set, twice: with Ubuntu running and its daemon stopped, and with
  every distribution stopped. Both times `the native WSL dockerd is up distro=Ubuntu`, the exit lands
  on the native daemon and the host measures YouTube 200 / `i.ytimg` 404.

## Unreleased — iteration 67

### The container exit is rebuilt from a clean image and both engines are run

- **The exit ecosystem was recreated from nothing, not patched.** No exit container was running
  (`nekotui zapret exit status` → `exits none`), and the local `nekotui-zapret-exit:latest` carried no
  stamp from the current pins — `zapret-ctr-doctor` said so explicitly. The image was removed and
  `just zapret-ctr-setup` rebuilt the whole chain: carrier check (L3 forwarding **confirmed**), registry
  reachability from the daemon, image from the Linux engines, then all four catalog suppliers.
- **The image is the new pins, verified inside the container**: `nfqws` v72.13, `nfqws2` **v1.0.6** with
  `lua_compat_ver 6` (the banner check the build performs), `sing-box` **1.14.4**, six Lua modules, and
  the entrypoint. `just zapret-ctr-status` reports the same two digests the build stamped.
- **The strategy catalog is complete from an empty home.** The packaged home ends at **192 strategies
  (171 `nfqws` + 21 `nfqws2`)**, and a from-scratch run into `dev` builds the identical 192 from the four
  suppliers in order — 22 (Flowseal z1) + 19 (Flowseal z2 pack) + 149 (other suppliers' z1) + 2
  (ZapretGUI z2) — so a fresh machine is not relying on rows a previous import left behind.
- **Both engines were started and stopped through the product**, not just built: a z1 strategy ran
  `nfqws` on `127.0.0.1:2081` and a z2 strategy ran `nfqws2` (LuaJIT) on `127.0.0.1:2082`, each bound to
  queue 200 inside its own netns; `zapret exit down --all` removed both containers and left no rule and
  no process behind. The entrypoint contract suite is **18/18**.
- No source code changed in this round: it is a rebuild-and-run verification of the iteration-67 pins.

### The pins move to the releases that exist, and the compiler to 1.99.1 (`ADR-0179`)

- **Moved**: sing-box `1.14.3` → **`1.14.4`** (2026-10-24, stable; `1.15.0-alpha.13` is a pre-release
  and is not taken), Xray `26.3.27` → **`26.10.31`** (the 2026-10-31 security release), zapret2
  `1.0.5.2` → **`1.0.6`**. usque `4.2.1` and zapret `72.13` are already `releases/latest`.
- **Every edit site the runbook names moved with them**, because the gates refuse a half-done bump:
  the five sing-box digests (including the separate legacy-macOS asset), every Xray target, both
  zapret2 engines and all six Lua module digests, `THIRD_PARTY_NOTICES`, the two legacy-macOS literals
  in `scripts/verify-static.py` (and its Xray version assertion), and the `tools/xtask` asset test.
- **Xray's digests are literal now.** The empty `sha256` fields were the stable-release blocker
  `ADR-0102` recorded; `26.10.31` closes it, and `verify-static.py` fails on a `sha256 = ""`
  reappearing, so the pin no longer depends on the release API answering.
- **zapret2 moves as one unit with its Lua.** Four of the six modules changed content, so all six
  per-file digests are new; `LUA_COMPAT_VER` is still **6** (`nfq2/nfqws.h` in the v1.0.6 tree), so the
  embedded index keeps its header number, and the committed strategy pack is rebuilt from the
  fixtures so its header names the pin it was built against (`pack-v1.jsonl.deflate`, 19 strategies,
  0 excluded, 110273 bytes).
- **The compiler moves to 1.99.1 everywhere at once**: `rust-toolchain.toml`, the workspace
  `rust-version` and `clippy.toml` `msrv` (`1.99.0`), and the nine `rustup` lines across
  `.github/workflows/{ci,extended,native,release}.yml`. `scripts/lib/toolchain.sh` needs no edit: it
  resolves `rustup which cargo` from the pin rather than carrying a number.
- **Libraries moved inside semver** (`cargo update`: tokio `1.53.1` → `1.54.1`, reqwest `0.13.4` →
  `0.13.5`, clap `4.6.6` → `4.6.7`, thiserror `2.0.20` → `2.0.21`, uuid `1.26.0` → `1.29.0`, and the
  rest of the patch line), and one advisory needed a major: **`zip 4.6.1` → `9.2.1`** for
  RUSTSEC-2026-0367/0368/0369 (extraction through symlinks, SUID/SGID preservation; the last is 9.1).
  Its one call site — `xtask`'s subscription-archive reader — moves from `file.name()` to
  `file.name()?`, which zip 9 made fallible.
- **The last advisory is closed by moving `p256` 0.13 → 0.14**, which pulls `crypto-bigint 0.7.10`
  (≥ 0.7.6) and drops RUSTSEC-2026-0387 from the graph — `cargo audit` now reports no vulnerability for
  this project, and nothing was suppressed in `deny.toml`. The move is not cosmetic: `p256` 0.14's
  `to_sec1_der` now emits the `[0]` curve element Go's `x509.ParseECPrivateKey` requires, byte-identical
  to the Go vector, so the hand-written SEC1 encoder this repository carried as a workaround was
  deleted and the golden test now pins the crate's bytes instead of asserting they differ.
- **Measured**: `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets --locked`
  clean; `cargo test -p xtask` 22 passed; `cargo test -p neko-runtime --lib warp::register` 18 passed;
  `python3 scripts/verify-static.py` 238 passed / 0 failed / 1 warned; `just chain-check` green on the
  new engines (including S3 `finalmask` beside `dialerProxy` on Xray 26.10.31); a live Cloudflare
  registration through the pinned `usque`. The iteration-67 report carries the exact outcomes.

## Unreleased — iteration 66

### A Colima carrier is the context the CLI knows, not the binary on `PATH` (`ADR-0175`)

- **Reported**: after a reboot with the product running as a service daemon, `f` (restore snapshot)
  raised the connections but no zapret container, and said `docker ps failed` — while the container was
  healthy in a terminal, because the carrier is Colima.
- **The cause was a binary lookup standing in for a configuration fact.** `colima_carrier` required
  `find_program("colima")` before it would name the context, and a launchd agent has
  `PATH=/usr/bin:/bin:/usr/sbin:/sbin`: the Homebrew `colima` is not there, detection returned `None`,
  `Carrier::detect_with` fell through to the `docker` on `PATH` (another context), and `restore_facts`
  recorded `container_runtime: false`. `plan_restore` then skipped every exit with `ContainerMissing`.
- **Using a context needs the docker CLI, not the program that registered it.** The carrier is now
  recognised by a registered context read from the CLI's own configuration
  (`<docker config>/contexts/meta/*/meta.json`, `DOCKER_CONFIG` honoured), never by running
  `docker context …` — `ADR-0150` forbids that subcommand and `verify-static.py` enforces it. A
  registered context with a stopped VM still counts: starting it is `ensure_daemon`'s bounded repair,
  and only that path still needs the `colima` and `limactl` binaries.
- **Measured**: `cargo test -p neko-runtime --lib carrier --locked` 24 passed (the new test pins the
  `meta.json` reader, the directory rule and that the detector no longer spells `find_program` in
  `colima_carrier`); `verify-static.py` 238 passed / 0 failed / 1 warned, including both carrier guards.

### A partial restore names the command that fixes it (`ADR-0176`)

- **Reported**: a snapshot with TUN enabled restored without the TUN, no password was asked for, and the
  only sentence was either absent or `no zapret container runtime is available` / `TUN is not authorized
  (no helper)` — true, and unusable.
- **Why no password**: the restore transaction runs in the daemon, and every daemon path passes
  `Prompt::Never` (a background reconcile must not raise a dialog), so `tun_ready: false` became
  `Skipped::Tun { NotAuthorized }` and the window was never consulted. That design is unchanged.
- **The line now carries the remedy**: `remedy(skipped)` maps the two actionable reasons to one command
  each — `NotAuthorized` → `nekotui helper install`, `ContainerMissing` → start the carrier
  (`colima start`), `docker context ls`, `just zapret-ctr-doctor` — and `restore_outcome` appends it as a
  `; fix: …` clause after the skipped list. The confirmation's per-reason sentence spells the same
  commands, so the loss is actionable before it is accepted.
- **Measured**: `neko-control` `layer` 28 passed (including `remedy_tests`: each reason, the combined
  sentence, and that a lost server has no command); `neko-tui` `layer_view` 8 passed (the confirmation
  names `nekotui helper install`); `cargo check --workspace --all-targets --locked` clean; `fmt` clean.

## Unreleased — iteration 65

### A recycled pid is a dead engine, not a foreign owner (`ADR-0174`)

- **Reported**: after a power cut, `start_nekotui.cmd` printed `Error: runtime journal PID 5008 for
  Primary was reused by a foreign process` and nothing started — on every later attempt as well. The
  journal row from the interrupted session named an engine pid that the reboot had handed to an
  unrelated process, `recover_runtime_journal` read that as foreign ownership, and the row is only
  cleared on a **successful** recovery, so one recycled number bricked the installation until the
  database was edited by hand.
- **Two questions were sharing one answer**: *may this process be signalled* (only with an exact
  process-start identity match — unchanged) and *may the next start proceed* (always — a person has to
  be able to open the interface precisely when the machine needs fixing). The cautious answer to the
  first was being used as the answer to the second.
- **Three verdicts now, and only one authorizes a signal**: `JournalledProcess::{Owned, Reused,
  Unverifiable}`, read in one function, with `ProcessInstance::identity_is_verifiable()` owning the
  difference between a real creation time (`start:…`) and Windows' `pid:<n>` placeholder. `Reused` is
  proof the recorded engine exited — the row is retired, its config reaped, the holder never touched.
- **Everything undecidable is quarantined, not fatal**: a missing identity, a failed identity query, a
  placeholder identity (an elevated engine a standard user may not inspect), and a verified engine that
  could not be stopped all retire the row and leave the process running. `RuntimeRecoveryReport` gains
  `already_gone` and `quarantined`; its `warnings` — written since the first version and read by
  nobody — are now logged line by line by `nekotui` and `nekotuid`.
- **The config path authorizes a delete, not a kill**: a row written under an older `NEKOTUI_HOME` names
  a live engine of ours and a file outside this root — it is stopped by identity and its file is left
  alone, where it used to fail startup.
- **Measured**: `cargo test -p neko-control --test recovery_slice --locked` 2 passed — the reported
  failure at the seam that produced it, asserting `Ok`, `stopped == 0`, and an **empty journal
  afterwards** (the row surviving is what made the failure permanent); `-p neko-runtime --lib recovery`
  7 passed; `-p neko-platform --lib identity` 3 passed; `cargo check --workspace --all-targets
  --locked` clean; `verify-static.py` 238 / 0 / 1. In every "recycled" test the unrelated process
  holding the number is the test binary's own pid, so the test running is the proof it was not
  signalled.

### The TUN exits through a port, so an AUX channel can carry it (`ADR-0169`)

- **The question: where does the TUN go?** It is sing-box capturing every packet and forwarding it to a
  local SOCKS port whose owner holds the upstream — so its choice of exit is a choice of **port**, and
  until now that port was always the Primary's bridge (2208). `shift+t` attaches it to the AUX channel of
  the row under the cursor instead, chained or not.
- **No new inbound, no new port, no new engine.** `compile_aux` emits a config whose only rule is "this
  inbound → this outbound" with `final: direct` and **no user split rules** — exactly the semantics
  `tun-bridge-in` exists to provide on the Primary. `tun_config` is handed the AUX's own SOCKS port as
  `upstream_port`, so the TUN dials a listener that is already there. `tun_bridge_port(base)`'s collision
  arithmetic is untouched because an AUX TUN binds nothing.
- **The target is a port, not a server** (`DesiredRuntime::tun_aux_port`). `shift+<n>` onto another server
  replaces the occupant of the same port and the TUN stays up; removing the last member on that port takes
  it down. Both rules are enforced once, in `normalize`, so no caller has to remember them.
- **`t` and `shift+t` are one gesture once the plane is up**: both take the active TUN down, whichever
  target it had. `t` also clears the target, so the Primary is what the next `t` means.
- **`POST /v1/runtime/tun/aux`** with a `ServerId` body, `Client::toggle_tun_aux` on both arms, and
  `AppService::toggle_tun_aux` resolving the port from the **applied** snapshot — the port is the
  coordinator's, and the "no AUX channel" refusal is then one sentence for a local and a remote caller.
- **Three prompts on `shift+t`**: a confirmation (name cut to 24 characters, group in parentheses,
  address:port, the channel's port) that `Enter` accepts; a refusal naming `+` / `shift+<n>` when the row
  has no AUX channel; and a refusal on a zapret strategy that points at the exit's published
  `127.0.0.1:<port>`, because a TUN through a container whose egress *is* the TUN closes a loop.
- **`m` marks the row whose channel carries the TUN** — the Primary's too — and `tun_active()` no longer
  requires `primary_active()`, so an AUX-only runtime with a TUN is a state the header can name.
- **The snapshot round-trips an active AUX TUN**: `RuntimeLayer.tun_slot`, `LAYER_SCHEMA_VERSION` 1 → 2,
  `I-8` (a target requires the TUN, a real slot, and a member holding it), and `P13` branching —
  `NeedsPrimary` only for a Primary TUN, `TunChannelGone` for an AUX one whose channel is not in the plan.
- **An old layer still restores**: `tun_slot` is `#[serde(default)]`, `integrity` accepts `1..=2`, only a
  *newer* schema is refused, and the fallback is stated twice — `LayerWarning::LegacyPrimaryTun` in the
  plan (confirmation and outcome) and a `layer.legacy_tun` log line in `begin_restore`.
- **Measured**: `cargo test --workspace --locked` 1630 passed / 13 failed / 6 ignored, where 10 of the
  failures are the documented sandbox refusals and 3 are `warp::engine` timing tests that pass in
  isolation (`-p neko-runtime --lib` alone: 472 passed / 6 failed); clippy 437 findings, **0 on added
  lines**; `verify-static.py` 238 passed / 0 failed / 1 warned.

### The title row counts channels, and a zapret exit is one of them (`ADR-0170`, `ADR-0171`, `ADR-0172`)

- **The header says what is up, in one sentence**: `🐱 NekoTUI — Proxy Servers | 3 SOCKS (2 LAN) | TUN`.
  `3 SOCKS` counts **every** ready channel including the Primary (the old `(2 AUX)` denominator excluded
  the one that was up); `(N LAN)` is the LAN-shared subset and the whole parenthetical is omitted at zero;
  `TUN` and `SYSTEM` close the group, in that order, and each is absent while its plane is off; the
  `[Embedded]`/`[Daemon]` tag is gone because the right-hand buttons already carry `Engine: …`.
- **The row counter moved to the group bar**: `1/1 srv` was the header's last segment and is now the
  bar's, beside the row count it belongs with — `G:Main  2/94 · 1/12 srv · …`. The header is about the
  runtime, the bar is about the table, and each fact sits on the line a user reads it from. A `-` rather
  than a `0` when no row is under the cursor.
- **The mode tag is gone, and `HeaderMode` is colour-only** (`accent`, `surface`, `neutral`). `● SOCKS`,
  `● TUN`, `◆ SERVER SELECTED` and `○ RUNTIME OFF` were the header repeating its own colour and the
  table's cursor; the two idle rungs now collapse to one surface. `RUNTIME OFF` returns as a **segment**
  in the slot the count would occupy, which is the one thing nothing else on screen says.
- **A zapret exit is a SOCKS channel** (`ADR-0171`). The count and the colour both read
  `socks_channel_count()` = ready connections + `ZapretExitRow::is_connected_channel()` exits, so a
  machine whose only way out is a strategy reads `1 SOCKS` on a **green** header instead of `RUNTIME OFF`
  on grey — the reported bug, and the `ADR-0037` claim it made. The colour ladder gains that rung above the
  AUX-only one: an exit can never be promoted to the Primary (`ADR-0042`), so there is nothing for the
  "no Primary" nudge to suggest. An exit's LAN count uses `lan_endpoint`, not `share_lan` (`ADR-0159`).
- **The footer is a priority list** (`ADR-0172`). `m` takes the visible slot `\ reset all` held, labelled
  `pipes`; both reset keys move to the tail — registered, `footer = true`, but past the edge of a narrow
  terminal, because a destructive action that needs a confirmation is not what a reader is hunting for.
- **The `?` screen scrolls.** It was forty rows in an eighty-six-percent window whose modal swallows every
  press, so the bottom could not be reached at all: `ModalState::Help { scroll }` with
  `↑↓`/`jk`/`PgUp`/`PgDn`/`Home`/`End`, a clamp written back by the draw, and a **pinned** hint row.
- **The three `shift+t` prompts got the shape the `m` and `f` windows already have**: the verdict is the
  **border title** (` AUX TUN: Confirmation ` / ` AUX TUN: Not applicable ` / ` AUX TUN: Not available with
  zapret `, `TUN` in capitals as asked), the body opens with `Attempting TUN for server` and the row's
  facts, and the keys are a pinned footer (`hint`) instead of the last sentence of the body.
- **Measured (this pass)**: `cargo test --workspace --locked --no-fail-fast` **1644 / 11 / 6** — 10 are
  the documented sandbox refusals (`ps failed: Operation not permitted` in `identity`, `owner_lock` and
  `warp::engine`; `Can't assign requested address` in `zapret::lan_relay`) and the eleventh is
  `neko-runtime`'s `a_reserved_port_is_skipped_even_while_it_is_free`, which binds a port and passes in
  isolation; `neko-tui` lib **354**; clippy 450 findings, **0 on added lines**; `verify-static.py`
  **238 / 0 / 1** (its header invariant repointed twice, never dropped).

### Green means a proxy server, not a channel (`ADR-0173`)

- **The count and the colour were reading the same predicate** (`ADR-0171`): a zapret exit counted as
  a SOCKS channel and painted the header green, so an exit-only runtime — no catalogue node on the
  Primary or AUX — read `1 SOCKS` on green, claiming the proxy had taken over the machine's traffic.
  The maintainer split the two facts: the count stays (an exit is a channel), the colour narrows.
- **Green is now `UiState::proxy_server_active()`** — some applied connection is serving on the
  **Primary or the AUX** role, one predicate for two roles, so the `ADR-0064` AUX-only grey rung
  retires as a *state* (the grey itself survives).
- **The exit-only rung falls to the channel grey, not to green**: `HEADER_AUX_SURFACE` is renamed
  `HEADER_CHANNEL_SURFACE` because its meaning widened from "AUX up, no Primary" to "a channel is up
  and no proxy server holds the runtime" — the same fact for an AUX-only and an exit-only runtime. The
  header still counts the exit (`1 SOCKS`), so the `ADR-0037` bug stays fixed; only the hue is
  reserved.
- **One fact, one reader, restated**: the number reads `socks_channel_count()`; the colour reads
  `proxy_server_active()` (and `zapret_channel_count()`); each reader reads its own predicate and
  neither re-derives the other's. `aux_only_active()` stays as a predicate, just no longer a colour
  input.
- `verify-static.py`'s header invariant is repointed to `HEADER_CHANNEL_SURFACE` +
  `state.proxy_server_active()` (repoint, never drop).

## Unreleased — iteration 64

### A staged bundle carries the two files a person runs (`ADR-0168`)

- **`start_nekotui` and `start_nekotui_sticky`, in `packaging/launch/`.** `start_nekotui.sh` / `start_nekotui_sticky.sh` for macOS and
  Linux, `start_nekotui.cmd` / `start_nekotui_sticky.cmd` for Windows — a batch file needs no execution policy and no
  POSIX shell, which a stock Windows host has neither of. `just package`, `package-target` and the
  release workflow all stage the pair next to `nekotui` in `dist/<platform>/`.
- **`start_nekotui` is three things and nothing else**: it finds the binary beside itself, clears
  `NEKOTUI_HOME` and `NEKOTUI_DAEMON_EXE` (the two a development shell leaves behind, which would point
  the bundle at `target/dev-home` and at a daemon from a build tree), and executes it with the
  arguments it was given. It exports **no** engine path — the product resolves `bin/sing-box`,
  `bin/xray` and `bin/usque` beside itself and prefers them over the environment (`ADR-0018`) — and it
  selects no backend and moves no port (`ADR-0063`).
- **`start_nekotui_sticky` is `start_nekotui` plus one variable**: it sets `NEKOTUI_RESTORE=full` and calls `start_nekotui`,
  so the pair cannot drift apart. It restores nothing by itself — the policy reaches the install (`d`)
  and the daemon acts on it (`ADR-0166`), which the file's header says plainly.
- **One staging point.** The copy lives in `xtask package`, the function every packaging path goes
  through, so `package-macos`/`-linux`/`-windows`, `just package-target` and both release-workflow jobs
  carry the pair without a per-path step. The files are copied verbatim and their mode is set again
  afterwards, because a checkout that lost the executable bit would otherwise ship a launcher nobody
  can run.
- **The packaging refuses a bundle without them.** `scripts/archive-release.py` and
  `scripts/verify-release-bundle.py` require the pair per platform — `.sh` must not satisfy a Windows
  bundle — and `scripts/test-release-packaging.sh` stages stubs so the fabricated bundles keep the
  shape of a real staging directory.
- **The installer is untouched on purpose**: an installed release generates its own launchers in
  `bin/`, pointing at `versions/<version>/` and following `current` across upgrades. The pair in the
  archive is what a staged or unpacked bundle is started with.
- **Measured on the staged macOS bundle**: `dist/darwin-arm64/start_nekotui.sh paths` with a dirty
  `NEKOTUI_HOME` resolves the platform's own application directories, and `start_nekotui_sticky.sh --help`
  reaches the binary through `start_nekotui.sh` — both exit 0.

## Unreleased — iteration 63

### A start brings back what the daemon last saw, through the `f` transaction (`ADR-0166`)

- **The question: does anything come back after a restart?** Before this iteration, only the tunnels
  did, and only in daemon mode, from the persisted plan. The zapret exits did not, the AdGuard Home
  resolver did not (the guard's own comment promised a "later tick" that was never written), the chain
  session did not, and nothing asked the container runtime to come up at all — so a reboot left a
  zapret or AdGuard user with an empty screen that looked like a broken exit.
- **Two snapshots, two tables.** `F`/`f` hold a *decision* (`runtime_layer`, schema 20); the daemon now
  writes an *observation* (`runtime_layer_auto`, schema 21). Neither writer can reach the other's
  table, which is the maintainer's first requirement and now a test
  (`the_manual_snapshot_and_the_observation_never_overwrite_each_other`).
- **One restore mechanism.** The start runs the same `T0`…`T11` transaction as `f`
  (`restore_auto_layer` → `begin_restore` → `run_restore`), so the order — chain session, sidecar,
  apply, exits, proxy, arming — is the order the manual restore already proved. `capture_layer` and the
  observation share one builder (`build_layer`); the old `apply_runtime(desired)` survives only as the
  fallback for a machine with no observation yet.
- **It waits instead of panicking.** The restore is spawned (the interface opens while it happens), the
  carrier is polled on `[0, 5, 15, 30, 45] s` *before* the transaction opens, and the resolver re-arm on
  `[0, 15, 30, 45, 60, 90] s`. Each stage reports at most one line.
- **The AdGuard container comes back.** The guard can only restart a container that exists and
  re-point a machine whose container is already serving; a container that is *absent* — what a reboot
  leaves — is created only by the enable transaction. The start runs `guard_once`, then
  `enable_quiet` (the `e` transaction with the background prompt), per attempt.
- **A teardown is not a disconnect.** `stop_runtime()` (user stop) clears the observation;
  `stop_runtime_for_handoff()` (`b`, the daemon's shutdown) suspends the capture and keeps it. The API
  bit is `POST /v1/runtime/stop?handoff=true`, and an absent parameter means the user's stop.
- **An empty reading removes the observation** instead of recording it, so the next start never opens a
  transaction to bring back nothing — and it does so only once the run has observed something, so a
  cold `colima start` or a restore that failed cannot erase the row the next boot needs.

### The restore policy is stored, and the footer says what it will do (`ADR-0166`)

- **`NEKOTUI_RESTORE` = `off` | `containers` | `full`**, resolved once in
  `AppConfig::load_or_create`, and written back to the configuration by the **install** path — so the
  answer given at `d` (and at the `b` switch that installs the same registration) survives the reboot
  and the launches that do not carry the variable.
- **Stored rather than registered** because the three platforms express a background unit's environment
  in three incompatible ways, and a Windows Task Scheduler action carries none at all. One field in one
  file is read by whichever process owns the runtime.
- **The flash now says it**: `service installed · autostart enabled · connections will be restored
  after a restart` (or `containers`), and nothing when the policy is `off`. `A` says the same when it
  enables autostart. A mistyped variable keeps the stored policy and leaves one `warn` in the log,
  emitted after the subscriber exists.
- **The restore is the daemon's alone.** `spawn_startup_restore` returns unless the mode is `Daemon`,
  the same rule the capture loop already had and the one the pre-iteration-63 replay followed: an
  embedded runtime dies with its process, so restoring from a daemon's observation there would claim a
  continuity the product does not have. The variable is read by both binaries and acted on by one — the
  interface carries it to the install, the daemon restores.
- **`off` is the default, and it is asserted** (`the_default_configuration_restores_nothing`): the
  field, the pure resolver with no variable, and the spelling a fresh installation writes to the file.
- **The launch docs and the recipes say all of it**: `docs/release.md` gains a
  "Restore after a restart (`NEKOTUI_RESTORE`)" section with the three values, the `justfile`'s
  `run-package` comment explains why the launch is not where the restore happens, and the new
  `just run-package-dar [policy]` (`dar` = daemon auto restore) is the recipe that carries `full`
  (or `containers`, or `off`). Like `run-package-port`, it moves this run only — `d` is what records it.

### The DNS flood is a log level, not a routing defect (`ADR-0167`)

- **Measured, not argued**: ten resolutions of one name through the iteration-62 `resolve` rule cost
  **2** upstream exchanges with the cache (`cache_capacity: 4096`) and **19** with `disable_cache: true`
  — the cache was never broken, and `lookup succeed` is logged once per *resolution* on a cache hit
  too. The iteration-62 architecture is kept.
- **`dns: lookup succeed` and `route: found process path` are demoted to `debug`** at the one place a
  runtime line gets a level, after the error and warn tests — so a failing lookup stays visible.
- **`debug` is no longer drawn in the log panel.** The file log keeps every line; the panel stops
  spending one line per DNS query.
- **The emitted resolver documents state their cache** (`cache_capacity`, never `disable_cache`), pinned
  by a test for all four connection shapes.

## Unreleased — iteration 62

### A SOCKS5 client of a WARP node resolves the name inside the tunnel (`ADR-0164`)

- **The report: on Windows, YouTube did not open through the product's SOCKS5 ports** — neither the
  WARP group's tunnel (`127.0.0.1:2080`) nor a zapret exit — while TUN mode and `2ip.ru` worked. The
  tunnel itself was fine: the same request by **address** returned 200. The name was the problem, and
  it was resolved on the wrong side of the tunnel.
- **Root cause.** A WARP node is a SOCKS dial to its own Xray sidecar (`ADR-0117`), and Xray's
  `wireguard` outbound resolves a destination **name** with the core DNS client, which is the system
  resolver when the sidecar config declares no `dns` block. This network answers `www.youtube.com`
  with NXDOMAIN, so the request failed as if the site did not exist — a `dns` block could not fix it
  without leaking the query outside the tunnel (Xray's DNS transports dial through
  `internet.DialSystem`).
- **Fix.** When a node's entry is a bridge to a sidecar this process owns, the generated config now
  resolves the destination first, through the DoH server it already had: a non-terminating
  `{"action":"resolve","server":"remote"}` rule scoped to that listener. An AUX that is a bridge
  gets its own resolver (`detour` = its own bridge) and its own rule; an ordinary node still hands the
  **name** to the far end.
- **Measured** with the product's own plan config on the live machine: `www.youtube.com` → 200,
  `i.ytimg.com` → 204, `2ip.ru` → 404 (unchanged).

### The product starts the native Windows carrier, and uses the one that answered (`ADR-0165`)

- **The second half of the report: a zapret exit on Windows broke every desynced host** (`TLS error`,
  `SEC_E_MESSAGE_ALTERED`) while hosts outside the strategy's hostlists worked. The exit was running in
  **Docker Desktop's** engine, which terminates the container's TCP in userspace — the carrier
  `ADR-0150` and the carrier verdict already exclude. The identical bundle on the native WSL `dockerd`
  gave `www.youtube.com` 200.
- **Fix.** `Carrier::ensure_daemon` now starts the native `dockerd` on Windows (inside a running WSL2
  distribution, at the ecosystem tier's own socket, `setsid nohup`, bounded 30 s poll) instead of
  answering "not answering" on every platform but macOS. It never touches the distribution's default
  socket, which belongs to Docker Desktop's integration.
- **It returns the carrier that answered** (`Option<Carrier>`): starting the native daemon switches away
  from the runtime that was merely detected, and a `bool` left the caller asking Docker Desktop whether
  the exit image is built.

## Unreleased — iteration 61

### The windowless daemon is silent at session end, and the background engine switch re-arms the task (`ADR-0163`)

- **No more flashing console windows in daemon mode.** The windowless daemon gives every console
  child a visible window unless `CREATE_NO_WINDOW` is set, and several spawn paths lacked it: the
  service layer's own helper runner (`run_quiet_with_env` — every `schtasks` the product makes),
  the zapret carrier probes (`wsl.exe`/`docker.exe`, the TUI's five-second router probe reached
  them), and Xray config validation. All now carry the flag; embedded mode was never affected
  because the TUI owns a console its children inherit.
- **Background → temporary → background works repeatedly.** The temporary switch disables the
  task, and `schtasks /Run` refuses a disabled task — so the second switch to the background
  failed with `schtasks exit 1`. `service start` now runs `/Change /ENABLE` (best effort) before
  `/Run`, the Windows spelling of the macOS `bootstrap`+`kickstart` re-arm.
- **No `taskkill.exe` error dialog at PC shutdown.** The windowless daemon's only possible console
  events are logoff/shutdown, and the graceful teardown it then ran spawned console children (the
  WARP sidecar's bare `taskkill` from `PATH`) into a dying session — each fails to initialize with
  `0xC0000142` and Windows shows a dialog. The windowless binary now exits on the session-end
  signal without tearing down: logoff kills every process in the session anyway, and the next
  start's journal recovery owns the aftermath. The WARP `terminate` also resolves `taskkill`
  through `%SystemRoot%\System32`, never `PATH`, with the flag set.

### The Windows service starts a windowless daemon, and Windows recovery exists (`ADR-0162`)

- **The report: after installing the service, a separate terminal window appeared; closing it killed
  the backend, left the engines running, and `just run-package` then refused to start with
  `live journalled PID 23376 requires the Windows authenticated helper/process-identity recovery
  path; refusing an unsafe kill`.** One failure, two halves: the registered action was the
  console-subsystem `nekotuid.exe run`, which the interactive session gives a console window
  (closing it is a `CTRL_CLOSE_EVENT`, exit `0xC000013A`, engines orphaned), and the Windows arm of
  `stop_exact_process` had no termination path at all, so one orphan made every later start fail
  closed.
- **The daemon body is now one library with two entry points.** `nekotuid.exe` stays the console
  CLI (`run`, `service …`); `nekotuid-background.exe` is the same daemon compiled with
  `windows_subsystem = "windows"`, so no console is ever allocated and there is no window to close.
  The windowless binary logs the bound address instead of printing it, and takes the same
  `run`/`--addr` arguments.
- **The registration points at the windowless binary.** `perform(Install)` resolves
  `nekotuid-background.exe` beside the daemon and refuses with `NotFound` when the bundle does not
  carry it — a service registered without it would be a console window again. `NEKOTUI_DAEMON_EXE`
  still wins when set (`ADR-0018`). The task XML adds
  `<RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure>` ahead of
  `<MultipleInstancesPolicy>` (the schema's order, pinned by a test): three bounded restarts, and a
  `/End` from `service stop` is not a failure.
- **`service stop` is idempotent on Windows.** `schtasks /End` also fails when there is nothing to
  end, which broke the TUI's engine switch on an installed-but-not-running service. `stop()` now
  returns success when the daemon's own discovery record says the daemon is not alive.
- **Windows recovery terminates a verified PID.** The arm re-checks the recorded `start_nekotui` identity
  immediately before the kill, then `taskkill /PID <pid> /F` (no `/T`: the journal authorises one
  process) resolved through `%SystemRoot%\System32`, never `PATH`, started with `CREATE_NO_WINDOW`,
  then the shared bounded wait. A privileged engine that cannot be ended from a standard session is
  `PermissionDenied`, never a silent success. This is what makes the reported stuck machine heal
  itself on the next start.
- **Every staging path carries the new binary.** `just package-windows` / `package.ps1`,
  `run-package.sh` / `run-package.ps1`, `install.ps1`, `archive-release.py` and
  `verify-release-bundle.py` all require `nekotuid-background.exe` on Windows, and
  `scripts/verify-static.py` asserts they agree.
- **A task written by the previous build is visible, not silent.** The snapshot reads the
  registered `<Command>` out of the task XML, so a registration still pointing at `nekotuid.exe`
  shows up in `program`/`message`; reinstalling replaces it (`/F`).
- **Verification:** the pure task-XML builders now compile and test on every platform (15 service
  tests), `cargo check --target x86_64-pc-windows-msvc` compiles the Windows arms for real, and the
  live Windows acceptance steps (no visible window, survives closing every terminal, restart after
  a kill, recovery of an orphaned engine) are in the iteration-61 report.

### Install service works on Windows without elevation (`ADR-0161`)

- **The report: `just run-package` → Install service failed with
  `C:\Windows\System32\schtasks.exe command failed with exit code: 1` / `ERROR: Access is denied.`**
  The daemon was registered with `schtasks /Create /SC ONLOGON`. That keyword builds an **unscoped**
  logon trigger, and Task Scheduler requires an administrator for it; `/RU`, `/IT` and `/RL LIMITED`
  do not narrow it. The product's Windows daemon is a per-user limited-token task (`ADR-0007`,
  handbook §12.6), so requiring elevation contradicted its contract.
- **Registration now uses a user-scoped XML definition.** `install` writes a UTF-16 task document
  whose `<LogonTrigger>` and `<Principal>` both name `%USERDOMAIN%\%USERNAME%`, use
  `InteractiveToken` and `LeastPrivilege`, and carry the absolute `nekotuid.exe run` action. It is
  handed to `schtasks /Create /F /TN NekoTUI\nekotuid /XML <file>` and the temporary file is removed
  afterwards. `schtasks` creates the `NekoTUI` folder when it is absent, so the task name and every
  other operation stay unchanged.
- **Autostart uses the real `/Change` command.** `set_autostart` called `schtasks /Enable` /
  `/Disable`; those are not top-level verbs, and the failure was hidden until `/Create` started
  succeeding because `perform(Install)` uninstalls on an enable failure. It now calls
  `schtasks /Change /TN NekoTUI\nekotuid /ENABLE|/DISABLE`. The read-back also follows the schema:
  an enabled task omits `<Enabled>`, so only `<Enabled>false</Enabled>` means disarmed.
- **The task definition states the daemon's runtime policy:** ignore a second instance, no execution
  time limit, and do not stop on battery. The trigger is still "this user's logon", the token is
  still limited, and PowerShell is still not a runtime dependency.
- **Regression coverage:** the task-XML builder is pinned for user scope, `InteractiveToken` /
  `LeastPrivilege`, the exact command and arguments, XML escaping and the UTF-16 BOM; the autostart
  argv is pinned to `/Change`, and the enabled read-back is pinned to the schema's default. A live
  `service install` / `autostart off` / `autostart on` / `service uninstall` pass as the
  non-elevated user is recorded in the iteration-61 report.

## Unreleased — iteration 60

### A probe keeps its AUX slot, and a failed start no longer hides the group (`ADR-0160`)

- **The report: starting a strategy on AUX while a test ran failed with stale `winws` advice, the
  strategy was marked unusable, and the whole `Zapret` group vanished as if `z` had been pressed.**
  An exit's container name is derived from its **port**, so the test's probe and the user's channel
  were two writers of one name. `+` reused the probe's slot by strategy name, the channel's start
  removed the probe, and the sweep's teardown then removed the channel that had taken the port back
  (`nekotui-zapret-exit-2081 is removing`). The failure then triggered the deprecated host-engine
  fallback, which on Windows published `Failed` on the engine watch; the TUI read that as "the tier is
  off" and dropped the virtual group.
- **A probe's slot now belongs to its measurement.** Automatic allocation reuses a port only when
  strategy, engine **and role** agree; a pinned `shift+<n>` on a running probe's slot is refused by
  name (with `+` / `shift+<n>` as the way forward) before anything is removed; a measurement tears
  down only a `Probe` on its port; and a `Strategy` target matches transport exits only. `+` on a
  measured strategy takes the next free slot and the two coexist.
- **The probe allocates from the top of the same block, the channel from the bottom.** The first fix
  still put the probe on `2081`, the slot `+` chooses next; the live replay then saw `AUX slot 2081 is
  measuring …` with fourteen slots free. `allocate_probe_exit_port` now searches down from the last
  AUX port (`2095` with the default base), while `+` keeps searching up from the first. The pool is
  still one pool and a full one still answers `PortBusy`; the two writers meet only when it is nearly
  full, and a pinned `shift+<n>` naming the probe's exact top slot is the only refusal while the test
  runs.
- **The retired host engine is no longer offered where it cannot exist.** `enable_at` consults
  `host_engine_backend_exists()` (Linux only) and a new `host_fallback_applicable` scope: a
  `Conflict`, `PortBusy`, `InvalidArgument` or `Cancelled` is the call's answer, not a reason to try
  another placement. The `winws`/`Z5`/`just zapret-dev-setup` text cannot reach a user on Windows or
  macOS; the exit's own error, with the container-tier hint, is what is shown.
- **`Failed` is a result, not an off switch.** The virtual group is present while the tier is on
  **or its last start failed**, so the failure cannot hide the only route to retry; `z` on `Failed`
  still arms again, and `Starting`/`Stopping` no longer blink the group.
- **Regression coverage:** the three slot helpers, the target-role semantics, the fallback scope, the
  downward probe search, and the group-presence predicate are pinned by unit tests; `ADR-0052`'s
  accepted collision is reversed and the runbook/handbook no longer point a Windows user at `winws`.

## Unreleased — iteration 59

### One reader owns the console, and an ANSI sequence is decoded (`ADR-0158`)

- **The report: navigation still stuttered after iteration 58.** An arrow occasionally acted as the
  character in its ANSI sequence (Up → Autostart), then the next press worked. Clearing
  `ENABLE_VIRTUAL_TERMINAL_INPUT` before every `poll`/`read` was not enough: the render loop drew a
  frame between the clear and the wait, and any child process on the same console can set the flag in
  that window.
- **A reader thread now owns the console for the session.** `neko_tui::console::ConsoleInput` takes the
  mode guard, re-asserts the mode before every read, reads crossterm events and forwards them over a
  channel; the render loop only consumes events. A child that flips the flag costs one 15 ms slice.
- **A sequence is decoded at the event source.** `VtDecoder` turns `ESC [ A`/`B`/`C`/`D`, the SS3 form,
  the `~` family and modified arrows back into key events, and delivers a lone `Esc` after 30 ms (or
  immediately, before the next key, when one arrives first). An unknown sequence is replayed rather than
  swallowed. The key table was not patched: the reason `ADR-0157` rejected that still holds.
- **Carrier subcommands no longer share the TUI's console.** Every `wsl.exe`/`docker` child is spawned
  with `CREATE_NO_WINDOW`, so it can neither set the input mode nor read the user's keys.

### A LAN-shared exit reaches the network (`ADR-0159`)

- **The report: `=` in the table, but a phone could not use YouTube through `socks5://<lan-ip>:2081`.**
  The container really is published on `0.0.0.0` — inside the WSL2 VM, where `0.0.0.0` is the VM's
  wildcard. Windows mirrors it onto the host only through `wslrelay.exe`, which binds `127.0.0.1`. The
  LAN address had no listener, which is also why no firewall prompt ever appeared.
- **The product now publishes the port on the host's LAN addresses.** `neko_runtime::zapret::lan_relay`
  forwards each LAN address to the exit's loopback port, per shared exit, and discovers whether a
  forwarder is needed at all (a bind that fails while the address answers means the runtime published
  it, as on Linux and Docker Desktop).
- **The marker is reachability, not intent.** Rows carry `lan_endpoint`/`lan_error`; `=` is drawn only
  when an address really exists, the `m` window prints that address, and the footer says why a share was
  not published instead of printing the machine's address anyway.
- **The exit keys no longer block the interface.** `+`/`shift+<n>` and `shift+-` (which re-creates the
  container) run on the Tokio runtime through a `PendingExit` slot; the notice appears in the first
  frame and the operation lands later.
- **A transient `docker inspect` no longer fails a start.** The settle poll retries an unanswerable
  inspect inside its window instead of tearing the container down — the footer used to report
  `docker inspect … failed` beside an exit that then worked.

## Unreleased — iteration 58

### The TUI owns the Windows console input mode (`ADR-0157`)

- **The report: after switching groups on Windows, the arrows became actions and Escape stopped
  closing modals.** Down ran `[` (previous group), Up ran `A` (the Autostart error), Left ran `D`
  (Delete), and the group manager swallowed presses and froze. On the Russian layout the physical
  `х`/`ъ` keys still worked as `[`/`]`; the arrows were the broken half.
- **The cause was `ENABLE_VIRTUAL_TERMINAL_INPUT` on the console input buffer.** With that flag set,
  the console turns an arrow into the ANSI sequence `ESC [ A`/`B`/`C`/`D` instead of a key event.
  Crossterm 0.29 has no ANSI **input** parser on Windows, so the TUI saw `[`, `A`, `D` as ordinary
  characters; the leading `ESC` also arrived as `Char('\x1b')` rather than `KeyCode::Esc`, which is
  why modals would not close. The flag is shared by the console and can be set by a child process;
  crossterm's raw mode preserves it.
- **`neko-platform::terminal::InputModeGuard` now clears it and keeps it clear.** The guard uses the
  safe `crossterm_winapi` wrapper, clears the flag on entry, clears it again before `poll` and
  before `read`, and puts the original flag back on exit. Output processing (`0x0004`) is untouched.
  The no-op path keeps macOS and Linux unchanged, and no `unsafe` or new crate version was added.
- **Regression coverage:** a pure mode-transform test, a real-console test that forces the flag and
  checks the guard clears/restores it (skipping when no console exists), and an A/B console harness.
  The pre-fix staged binary reproduced all four symptoms with the flag forced on; the fixed build
  cleared the flag, navigated the group manager, ignored Left and closed with Escape.
- **The release build is staged.** `just package-windows` rebuilt and replaced
  `dist/windows-amd64/nekotui.exe`; its SHA-256 matches `target/release/nekotui.exe`, and the A/B
  harness against the staged binary cleared the flag and ignored a forced `Up` sequence. The
  preparation recipes still do not rebuild the app.
- **The live run is not fully smooth yet.** The maintainer confirmed arrows and Escape work, but saw
  an occasional early ANSI sequence and multi-second stalls while zapret starts. Both are scoped to
  iteration 59: the first is the remaining race in the console-input guard, the second is work that
  still runs on the render thread.

### The preparation recipes name their half, and the catalog lands where the app reads it (`ADR-0156`)

- **The report: zapret was re-initialized after the old strategies were deleted, but the preparation
  commands still looked interchangeable.** `zapret-ctr-setup` was documented as
  `doctor → build → import → status` even though it already installed the Flowseal z2 pack; the
  PowerShell script had no `import-suppliers` or `pack-install-zapretgui` at all; and the catalog
  recipes looked like they wrote `target/ctr-home`, which a packaged `run-package` does not read.
  A fresh packaged run therefore saw an empty catalog and looked like a broken zapret.
- **The three recipes are now visibly three different halves.** `zapret-ctr-setup` prepares only
  zapret (carrier, image, all four catalog layers, status); `dns-ctr-setup` prepares only AdGuard
  Home (pinned image and seed config, starts nothing); `net-ctr-setup` is the only recipe that
  prepares both, zapret first. They are composed, not aliases.
- **The catalog default is `package`, the platform's own application directories.** `dev` and `ctr`
  remain explicit homes; `target/ctr-home` is only the container-tier sandbox. The PowerShell and
  POSIX scripts now expose the same four catalog commands in the ADR-0090 order: Flowseal z1,
  Flowseal z2, the other suppliers' z1, ZapretGUI z2. `zapret-ctr-import-app` is the catalog-only
  spelling of that import and needs no image build when the image is already present.
- **`NEKOTUI_CTR_BIN` is an opt-in prebuilt product.** The default remains `cargo run`; the
  packaged flow points it at the staged `nekotui` so the catalog and DNS steps do not compile the
  workspace. This is how the packaged binary was used here.
- **DNS-only preparation no longer requires the L3 carrier.** `Resolve-DnsCarrier` prefers a native
  WSL2 `dockerd` that is already answering and falls back to the default `docker`/`podman` CLI
  instead of forcing a socket only `carrier` can start. `net-ctr-setup` still starts the carrier
  first, so the combined flow normally stays on one daemon.
- **Script defects found while running the real flow are fixed:** the PowerShell mirror gained the
  two missing commands; `Invoke-ImportSuppliers` no longer shadows the repository `$Root` (nor
  `cmd_import_suppliers` the POSIX `root`); a warning's quote no longer breaks the PowerShell parser;
  and `build` no longer prints a stray `0`.
- **Verified end to end:** the existing `nekotui-zapret-exit:latest` image was reused, the catalog
  reconciled to 192 strategies in one `zapret` group (171 `nfqws1`, 21 `nfqws2`) with 7 servers and
  the engine `idle`, the resolver remained `Off`, and the stale Docker Desktop exits `2081`/`2082`
  and their exit directories were removed.

## Unreleased — iteration 57

### One keypress is one action on Windows (`ADR-0155`)

- **The report: on Windows every interface key acted twice — letters, arrows and `Tab` alike — while
  macOS acted once.** The cause was in the dependency, not in the key table: crossterm 0.29 began
  reporting key **release** events on the Windows console (its changelog, *"Add key release event for
  windows"*, #745), so each physical keystroke arrived as a `Press` and a `Release` with the same
  `KeyCode`. A Unix terminal without the Kitty keyboard protocol reports only the press, which is why
  the same code was correct on macOS.
- **A release now carries no intent.** `is_actionable` accepts `Press` and `Repeat` and refuses
  `Release`; both key entry points call it — `map_key` returns no action for a release, and
  `handle_modal_key` returns before touching the modal, so a key-up cannot edit a form field, flip a
  toggle or re-submit a confirmation.
- **Held keys still repeat** (`Repeat` from the Kitty protocol, repeated `Press` from the Windows
  console), and the macOS path is unchanged. No dependency or terminal setting was changed.

## Unreleased — iteration 56

### The plan survives a dead upstream (`ADR-0151`)

- **The report: when the upstream link goes away — a router reboot, a Wi-Fi change, an ISP drop — the
  connection does not come back, and with chain mode on, everything riding the Primary goes down with
  it.** The maintainer's own observation names the machine that already works: the sleep/hang watchdog
  recovers a suspended or hung tunnel correctly and says so in the log. The gap was not that recovery
  is missing, but that **recovery could not see this failure**. Every health signal the product had
  was about the local process: `sing-box` stays alive and its SOCKS listener keeps accepting while the
  remote server has been unreachable for an hour, so the plan reads `Running` forever.
- **The applied Primary's own local SOCKS listener is now asked for an HTTPS response through itself**
  (`crates/neko-runtime/src/upstream.rs`). One question covers every node kind, chain mode (the
  Primary is the chain's first hop), TUN (the Primary is the TUN bridge's exit) and a WARP node (whose
  Primary dials the sidecar). The proxy is spelled `socks5h://` so DNS happens remotely, redirects are
  not followed so a captive portal cannot count as a tunnel, and **any** HTTP status is success —
  once a response exists the path carried bytes both ways, and treating `403` as "the link is down"
  would reconnect a working tunnel because a CDN disliked the exit address. Two endpoints are tried,
  the second only when the first fails at the transport layer.
- **A second defect in the same loop is fixed: a plan that is desired but no longer applied is healed
  too.** The sidecar supervisor began with `if applied_keys.is_empty() { return; }`, and
  `detect_runtime_exit` **clears** `applied.connections` when the Primary exits — so it returned at
  exactly the moment a restart was most needed, and a plan that died while the router was rebooting was
  never retried. The new supervisor heals `Missing` (no applied Primary, or the Primary slot is not
  `Running`) on the same ladder as `Silent`.
- **The retry is bounded, never abandoned: 15 s doubling to a 5-minute ceiling.** A router can take
  minutes to come back, so retrying every tick would turn a network outage into a process-start loop;
  the cap keeps trying for as long as the user's `desired` plan exists. The ladder is reset by a
  **successful probe**, not by a successful apply — an apply can succeed while the router is still
  down, and that must not look like recovery. Heals are serialised with `move_gate`, re-read the
  snapshot under the gate, and are a no-op on a generation mismatch, so a heal cannot restart a node
  the user just chose. Nothing is healed when `desired` is absent: the user stopped the runtime.
- **Recovery is one mechanism, not two.** The wall-clock suspend detector is shared with the sidecar
  loop, so a wake probes immediately in both. A seventh diagnostic joins §9's set —
  `chain.upstream_restarted`, carrying the reason, the strikes and the attempt number — and the static
  verifier's "six events" invariant is now "every event", so the next one cannot be added silently.

### A `WGx` sidecar is asked the question its own link can answer (`ADR-0154`)

- **The fault was one question asked of two different things.** `ADR-0144`'s liveness probe demands
  Cloudflare's `warp=on|plus` answer, which is right for MASQUE and wrong for a plain WireGuard link:
  a `WGx` node is a WireGuard *server*, not a Cloudflare WARP *device*, and has no `cdn-cgi/trace`
  claim to make. Asking it for `warp=on` condemns a working tunnel, restarts it, and asks again —
  forever. This is the node kind the report names, so the new supervisor would have inherited the
  defect the moment it began probing sidecars.
- **The question is now a property of the sidecar, decided once and stored.** `WarpSecrets::
  requires_warp_probe()` is MASQUE, or a WireGuard record whose port list is not exactly one — a
  registration's pool is swept, a plain `wireguard://` link pins its single port. The verdict that
  admits a variant at start and the question that later judges that same sidecar are now the same
  question by construction, instead of two calls to `secrets` that could disagree. A `WGx` node's `l`
  was already the ordinary sing-box latency measurement through a synthetic SOCKS bridge, not a WARP
  sweep; that is left alone, so there is still one notion of "reachable".
- **A `WGx` row can now be an imported plain WireGuard link**, so its details rows are conditional:
  the WARP-specific ones appear only when the row is one, `Endpoint ports` replaces
  `Advertised ports` when there is no device, and the pre-shared key and keepalive are shown when set.

### NaiveProxy and AnyTLS are node kinds (`ADR-0152`, `ADR-0153`)

- **NaiveProxy is implemented end to end** — URI (`naive+https://`, `naive+quic://`, and the bare
  `naive://`), sing-box JSON, Clash YAML and legacy Neko JSON; canonical URI, de-duplication, the
  details pane and a `naive` outbound built by the pinned sing-box 1.14.3. It is a first-class kind,
  not a Trojan variant: the credential is HTTP Basic over an HTTP/2 or HTTP/3 CONNECT tunnel.
- **Only the TLS fields that outbound accepts are emitted.** sing-box's NaiveProxy outbound takes
  `enabled`, `server_name` and a custom certificate, and rejects `insecure`, a non-empty `alpn`, uTLS,
  Reality, pins and version bounds at startup. The normalizer therefore marks such a profile
  *runtime-incompatible* rather than dropping a security decision silently, and the compiler fails
  closed naming the field — silently dropping `insecure` would turn a deliberately insecure profile
  into a secure one that then fails to connect.
- **AnyTLS is a node kind of its own** (`anytls://`, `type: "anytls"`), not a Trojan with a flag: the
  framing, padding and UDP-over-TCP treatment are its own. TLS is mandatory, and unlike NaiveProxy no
  option is dropped — the pinned outbound accepts the full TLS container, uTLS and Reality included.
- **A scheme the parser supports now reaches the parser.** `anytls://` was implemented but not listed
  in the detector, so a pasted link fell through to the Base64 path and was reported as garbage.
- **Mieru, Juicity, `ssr://` and `tg://` are recognised and refused by name** — *"Mieru is not
  supported by the pinned runtimes (sing-box 1.14.3, xray 26.3.27)"* — instead of arriving as
  "unsupported URI scheme" or as malformed Base64. A user pasting a real Mieru link has made no typo,
  and the refusal says so. Support is decided by what the pinned engines implement, not by what a
  protocol deserves.

## Unreleased — iteration 55

### The carrier is a named context, and the product can start it (`ADR-0150`)

- **The report: after OrbStack was installed on macOS, the zapret group and its container exit became
  unreachable and could not be enabled — `the docker daemon is not answering — start it, then 'just
  zapret-ctr-setup'` — while the exit was running the whole time.** On this machine the `docker` on
  `PATH` is OrbStack's shim and the CLI's active context is `orbstack`; the exits live on Colima, and
  `docker --context colima ps -a` showed `nekotui-zapret-exit-2082 Up 41 hours` and the image present
  the entire time the product reported `exits none` / `image … (not built)`. One sentence explains it:
  the product resolved its runtime through whatever the `docker` CLI's active context happened to be,
  and that context is not the product's to own.
- **The cause is fixed, not the symptom: a `Carrier` is now pinned to a docker `--context`.** On macOS
  `Carrier::detect` names `colima` when Colima is installed, and every subcommand is spelled
  `docker --context colima …`. `--context` is used and never `docker context use`, because the latter
  would rewrite the user's global configuration as a side effect of asking a question; and it is
  measured to win over a hostile `DOCKER_HOST`, which a bare socket path would not. `NEKOTUI_CTR_RUNTIME`
  still wins and is the escape hatch for a machine that deliberately keeps its exits elsewhere.
- **The product can now start an installed carrier — the product-side twin of the ecosystem script's
  `ensure_daemon`.** `Carrier::ensure_daemon` is one `docker info` in the ordinary case; only when that
  fails, and only on macOS, it reads the Lima instance, asks the guest whether it answers at all, and
  either `colima start`s a stopped VM or force-stops and restarts a **corpse** (Lima says `Running`,
  the guest answers nothing — the case the old printed advice `colima start` could never fix). Every
  step that can reach a dead guest is bounded at 10 s, and `colima start` at 120 s, because the measured
  fault does not fail — it waits, over seven minutes on a live forwarder with nothing behind it.
- **Recovery is only on the paths the user drives.** `exit_up_with` (the `+` gesture, `exit up`, a
  share) and `AppService::zapret_arm` (the `z` gesture) wake the carrier; `exit_status`, the TUI's 5 s
  router probe, `exit_down`, `list`, `image_present` and `doctor` call `daemon_answers` and never start
  a VM. The wake is deliberately **not** inside `ZapretService::arm`, because `layer.rs`'s restore
  re-arms a saved tier inside a transaction and would stall on a `colima start`; a read that woke would
  turn a stopped carrier into a possible minute-long wait on a keystroke-independent timer.
- **The daemon refusal now names a fix the installed product's user can run** — `start it (macOS:
  \`colima start\`), retry` — instead of the ecosystem's `just` recipe, which needs a repository
  they do not have; `just zapret-ctr-doctor` is still the discovery command when there is no runtime at
  all. The wording is the short one because every arm of `advice` has to fit the TUI footer's single
  clipped row. `ZapretExitStatus`'s wire shape is unchanged: the context is a property of the carrier,
  not a field the interface reads.
- **The DNS subsystem's visibility is fixed by the same pin** (`nekotui-dns` is a container on the same
  carrier); putting a wake in the shared `runtime_ready` was left alone, because that function is also
  the read-only doctor's. Named, not done.
- **The daemon the tests reach is a parameter, not whatever the machine has.** `Carrier::detect_with`
  takes the runtime name as an argument, and `neko_runtime::zapret::runtime_from_env` is the one reader
  of `NEKOTUI_CTR_RUNTIME`; the binaries resolve it once and carry it in
  `AppServiceConfig::zapret_runtime`, so the interface and the daemon cannot read one variable at two
  instants and disagree about which daemon holds the exits. This fixes a defect the pin above
  **exposed**: `layer_slice`'s fixture drives a real restore, and a restore tears down the exits it
  does not name — harmless while the ambient context was an empty OrbStack, and a suite that deletes
  the developer's `nekotui-zapret-exit-2082` the moment the product correctly found Colima.
  `NO_RUNTIME` (`nekotui-none`) is the name a fixture, and a user, sets to see the machine without a
  carrier.
- **The layer fixture reserves its own port block instead of assuming `2080`.** `TempRoot` asks for a
  base whose whole block `base..=base + AUX_SLOTS` is free and claims it in a process-local registry,
  with candidates one block apart so two tests in one binary cannot pin the same port. A restore's
  preview probes a pinned AUX port, and this machine legitimately holds `2082` — that is what a
  running exit publishes — so the fixtures that pin a slot assert against a block they own rather than
  against the developer's machine.
- **Tests**: the pinned/unpinned argv, the `recovery_plan` truth table (corpse / stopped / answering
  guest / no instance), `parse_lima_instance`, and `find_in`'s executable-and-order rule — all unit
  tests, plus `ADR-0150` and the iteration-55 report.

## Unreleased — iteration 54

### The interface comes up honest about the raw tier after a reopen (`ADR-0148`)

- **The report: with zapret enabled — including in background-service mode — closing and reopening the
  app leaves the interface saying the zapret group is **off** while the container exit is still
  steering. The next `z` then reads the row, sees `running`, and stops a tier the user was trying to
  start: "the button lights blue for a second and then white, and my container is gone".** Both halves
  that could have been wrong were right — the store's row said `running` with the active strategy and
  an `updated_at` matching the exit's start, and the daemon's `GET /v1/zapret/engine` answered
  `running`. Only the interface was wrong, so nothing about *saving* was touched.
- **The cause is a constructor that looks complete.** `UiState::from_bootstrap` sets the raw tier to
  `ZapretEngineSnapshot::default()`, whose status is `Idle` — and `Idle` is a **claim** ("the tier is
  off"), not an absence. `BootstrapSnapshot` is the coordinator's account of itself, and a container
  exit is not a coordinator slot, so the bootstrap *cannot* answer the question. The startup preamble
  knew this and re-read once before the first frame — but the TUI rebuilds itself from a bootstrap at
  **three** sites, and only that one was seeded.
- **The site the report met runs on every fresh daemon connection, so it is not an edge case.** A
  remote client opens `/v1/events` with no `Last-Event-ID`, the server sets `cursor = 0`, and against a
  ring whose front is far ahead that is a replay gap — so the server answers **every** fresh client
  with `ResyncRequired`. The envelope is already queued when the preamble runs, so the fresh, correct
  read is overwritten by the rebuild a moment later. Deterministic, not a race.
- **The fix names the read-back once — `seed_after_bootstrap` — and calls it at all three rebuild
  sites** (startup, the resync arm, and the config-import arm, which had the same hole with no report
  yet: a config import replaces the groups, servers, profiles and rules and says nothing about the raw
  tier). Naming it is what makes the rule checkable, because an omission inside a complete-looking
  constructor looks exactly like a caller that forgot nothing. It also reads back the servers the
  applied connections point at, which closes the same hole for the `m` window after a resync —
  iteration 52 fixed that on the `RuntimeChanged` path only.
- **A failed read leaves the snapshot as it found it.** A read that did not happen is not an answer,
  and turning one into "the tier is off" would be the same lie this change exists to stop telling.
- **Three regression tests against a real service, all proven non-vacuous.** The fixture is a real
  `AppService` over a private root with no engine installed, and the tier is written the way the
  container placement writes it — the store row and nothing else, which is also why no event can
  correct a wrong reading afterwards (`ADR-0041`). Removing the read-back from the resync arm makes
  `a_resync_keeps_the_tier_the_backend_reports` fail `left: Idle, right: Running`; removing the
  restore's read-back makes `a_finished_restore_reads_the_raw_tier_back` fail the same way; the cheap
  `a_bootstrap_alone_reports_the_raw_tier_off` pins the premise that makes the read-back load-bearing.
- **A new guard, `check_resync_invariants`, with five assertions and three mutation probes.** Every
  `from_bootstrap` rebuild must be paired with a `seed_after_bootstrap` read-back counted *per
  function* (globally, a new arm inside an already-seeded function would still balance); the set of
  rebuilding functions must be exactly the three `ADR-0148` names, so a fourth site is a deliberate
  edit to the check; the read-back must follow the rebuild, not precede it; and a finished restore must
  read the tier back for a `LayerRestore`. Deleting the resync call fails two assertions; **moving** it
  before the rebuild fails the ordering assertion alone; deleting the restore call fails the restore
  assertion.
- **A finished restore reads the raw tier back too — the second entrance to the same hole.** The
  maintainer's follow-up: with zapret already steering (the control purple after the reopen fix), `f`
  restoring a snapshot that contains it left the control **dark** while the footer said "… and 1 zapret
  raised". The restore's whole zapret half is container-placement writes — the preparation's stops, the
  exits it raises, the arm — and the placement writes the store row and emits **no**
  `ZapretEngineChanged`, because the event stream's zapret feed is the coordinator's watch and a
  container exit is not a slot of that coordinator (`ADR-0041`). A stop in the same window *is*
  reported (`disable` reaches the coordinator), so the one event that arrives says `Idle` over a tier
  the restore has already raised again: the footer right, the row right, the control wrong. The
  `OperationFinished` arm now reads the tier back for `OperationKind::LayerRestore` — the same read the
  sweep arm already made for its catalogue, so the shape is not new. `record_placement_running` also
  moves the `active` flag, so the catalogue is re-read with it.
- **Deliberately not fixed, named in the report:** the row can say `Running` while nothing steers
  (`exit_down` does not rewrite it — the opposite direction from this report, with its own mitigation),
  and a rebuild still resets `zapret_exits`/`zapret_router_strikes`, which is honest (`None` is "not
  looked", not "none") and refills within 5 s. The **deeper cause is named rather than patched**: the
  container placement is the raw tier's main path and does not publish to the event stream, so every
  client is only as fresh as its last read — a CLI `zapret enable` against a running daemon is still
  invisible to a connected TUI until something re-reads. Making the placement report itself is an
  architecture decision (who owns the truth: the coordinator's plane or the store row) and is the next
  iteration's candidate.

### A restore is one transaction: its outcome is decided by what it could not restore (`ADR-0149`)

- **The report: a restore that raised all three connections and the zapret exit still finished red —
  "snapshot restored in part: 3 connections and 1 zapret raised; skipped: none".** "In part" and
  "skipped: none" cannot both be true. `T11` decided with `skipped.is_empty() && warnings.is_empty()`,
  and a **warning** is a fact about something the restore *did* raise (handbook §8.5: "something the
  user should see even though the restore proceeds") while a **skip** is something the snapshot asked
  for and the machine could not give. The machine that reported it has a chain and a zapret exit in the
  snapshot, which is exactly `CD-13`/`M-6` — the exit is raised and goes directly — a true, expected,
  non-actionable statement turned into `ErrorCode::LayerPartial`: red log entry, red flash, HTTP 409.
- **`skipped` decides; `warnings` describe.** Three outcomes: whole → success; whole-but-warned →
  success that names the warning in its own clause and logs it at `warn` (nothing failed, so nothing
  is red); skipped → `LayerPartial`, naming both the skipped element and, when there is one, the
  warning. The rule is a pure function `restore_outcome` rather than a branch inside `run_restore`,
  because a 350-line transaction is unreachable from a test.
- **A warning's sentence is written once — `LayerWarning::text` in `neko-domain`.** The confirmation
  prints what the restore *will* do and the outcome prints what it *did*; the duplicated copy in
  `layer_view` is deleted, because two copies of one wording is how the two come to describe different
  problems.
- **The confirmation asks `Continue?` when nothing is skipped.** "Restore the rest?" is the question a
  *loss* asks, and putting it under a plan that will raise everything tells the user a part was
  dropped. A warning is not a loss.
- **The second report: the `zapret` control goes white and the virtual group leaves the walk for the
  whole restore, then comes back.** A transaction's **intermediates are not answers**. `zapret_prepare`
  stops every exit as its opening move and that stop *is* reported (`disable` reaches the coordinator),
  while the raise that follows is a container-placement write that emits nothing (`ADR-0041`) — so the
  one event the window receives during a restore is the transaction's own `Idle`. `ADR-0148` fixed the
  *end*; the middle was still answered from an intermediate.
- **`UiState::restore_tier_hold`: whether the tier was on when the running restore began.** Taken in
  `upsert_operation` from the tier's answer as it stands when the transaction is first seen — the
  answer the transaction has not touched yet — and dropped when it leaves `Pending`/`Running`. Taken
  there and not at the key, so a restore this TUI did not start (another client's, or a daemon's that
  this session reconnected to) is held too. While held the group stays in the walk and the control
  reads `Armed` — **blue**, *on and waiting* — never `Active` (purple, *carrying traffic*), because
  nothing is steering while the exits are down. Not taken for a tier that was already off, which would
  be the same falsehood in the other direction.
- **Four new tests, all proven non-vacuous.** Deleting the hold's disjunct fails
  `a_running_restore_holds_the_tier_it_is_rewriting` on *"the control is white and the group is gone
  mid-restore"*; putting `warnings` back into `T11`'s condition fails
  `a_whole_restore_is_a_success_even_when_it_carries_a_warning` and reproduces the reported line
  verbatim, `skipped: none` included; `only_a_skip_makes_a_restore_partial` and
  `the_hold_is_not_taken_for_a_tier_that_was_off` pin the two boundaries.
- **A second guard, `check_layer_transaction_invariants`, with five assertions.** `skipped` alone gates
  `complete`; `LayerPartial` appears only in the failure arm of `if outcome.complete`; a warning's
  wording has one home; the hold is read only together with `layer_restore_running()`; and it is taken
  and dropped in `upsert_operation`. Mutation probe: mentioning `LayerPartial` before the success
  branch fails the second assertion.
- **Named, not fixed:** a resync landing mid-restore re-introduces the flicker, because a rebuild
  resets the hold while `layer_restore_running()` comes back true from the bootstrap. The
  end-of-transaction read-back still settles it; keeping the hold across a rebuild is a different
  question.

## Unreleased — iteration 53

### A modal that tells a phone what to dial, and the three defects underneath it (`ADR-0145`)

- **The feature: `n` opens a Share modal — pick a connection, read the address, scan the code.** The
  runtime could already share a connection with the LAN (`share_lan`, `_`), but the product could not
  tell a user *what to type into a phone*: the address had to be found elsewhere, the port guessed,
  and the scheme known. The modal shows the connections, the machine's LAN address and interface, a
  canonical `socks5://<ipv4>:<port>` URI, a QR code, and the restart cost — in words, because the
  enable restarts the slot and the connection drops for a moment.
- **`_` inverts `desired`, so a retry after a refused enable turned sharing *off* (`C1`).** A failed
  apply deliberately keeps the **attempt** in `desired` while `applied` keeps describing what is really
  running (`F-3`). The two therefore disagree after any refusal — and a toggling request computed from
  `desired` read `true`, wrote `false`, and did the opposite of what the user asked. The modal sends an
  **absolute** target instead (`set_lan(id, enabled)`, `POST /v1/runtime/lan/set`); `_` keeps its
  toggling meaning and resolves the flip *inside* the gate. Asking twice for the same thing now changes
  nothing the second time, and a retry after a failure is a retry.
- **`lan_interface()` handed back the tunnel's address on a machine whose enumeration succeeded
  (`C8`).** The candidate list was built from `get_if_addrs().unwrap_or_default()` — which erases the
  `Err` — and the route-hint fallback then ran unconditionally, so the hint won whenever the ranking
  found nothing, *including* when "nothing" was the correct answer. On a TUN machine that is the
  tunnel's address, which no phone on the LAN can reach. The fallback now happens only on a failed
  enumeration, as `ADR-0053` always said, and the modal's candidate list and the chosen answer share
  one ranking so they cannot disagree.
- **Four public runtime moves did a read-modify-write with no shared gate (`C6`).** `ensure_runtime_free`
  `try_lock`s the snapshot gate and releases it at once, so two moves could each read the plan the other
  was about to replace and one user action vanished. A new `move_gate` is now taken by **every** public
  move that reads a plan, edits it and writes it back — `connect_primary`, `disconnect_primary`,
  `toggle_aux`, `set_lan`/`toggle_lan`, `toggle_tun`, `set_system_proxy`, `set_chain`. The one nested
  caller (`zapret_enable_at` → `toggle_aux`) reaches a gate-free inner, because taking it twice would be
  a deadlock rather than a nested lock. The order is the snapshot gate **before** the move gate; the
  reverse would make every move queue behind a running restore instead of being refused.
- **The generation was `applied + 1`, which repeats after a failure (`D-20`).** The coordinator refuses
  a plan whose generation is not strictly greater than what it holds, and after a failed apply `desired`
  is ahead of `applied` — so `applied + 1` could name a generation that already existed and the retry
  was refused as stale. That reads to the user as "the button stopped working". It is
  `max(applied, desired) + 1` now, which is strictly increasing within the process.
- **Open SOCKS without credentials is accepted as a product decision, and the risk is in the UI
  (`ADR-0129`'s reasoning, inverted deliberately).** Any host on the LAN that can reach the port can
  use the connection. The modal says so; credentials are out of scope until a separate ADR. The URI
  scheme is a **hypothesis** until the manual matrix (`M1`–`M3`: v2rayNG, Shadowrocket, Throne) dials
  it, and the release is held if they do not.
- **The QR version is pinned, which is the one place this iteration departs from its specification.**
  Left to itself the encoder picks the smallest version a payload fits, and a `socks5://` URI is mostly
  digits — so a short address draws at version 2 (25 modules) while a long one draws at version 3 (29),
  and the modal's own "needs 37×19" sentence would be false exactly when the terminal is too small for
  the size it names. The version is pinned to 3 so the reserved geometry is the geometry drawn, for
  every address the product can produce.
- **`n` is now spoken for, so a stale handbook row was corrected.** The chain handbook claimed `y`/`n`
  confirm a modal; neither ever did (`submit` is `Enter`/`Ctrl+S`/`Ctrl+Enter`/`F2`), but `n` being free
  is what made the wording harmless. The foundation handbook's §9.5 said a share change restarts "the
  affected runtime plane" — the listen address is part of the slot's compiled config, so the **slot**
  restarts (`R-15`). Both corrected.
- **Six control tests against the real service, and three of them proven non-vacuous by reintroducing
  the defect they exist for.** The fixture installs **no engine on purpose**: a failed apply is exactly
  the `desired`-ahead-of-`applied` state `C1`, `D-02` and `D-20` are about, so the engine-free fixture
  is the right one rather than a compromise. Removing the move gate makes the lost-update test fail
  3 times out of 3; making `Set` invert again fails the retry test; reverting the generation rule fails
  the sequence test. Four of the specification's eleven tests need `applied.share_lan == true`, which
  needs a running sing-box; they are named as gaps in the report rather than papered over.
- **A new guard, `check_lan_share_invariants`, with twelve assertions and a non-vacuity probe.** One
  definition for the capability name, one builder for the URI, one writer for `share_lan` (and it is
  the gated one), no interface enumeration reachable from a frame, no `block_on` on the Share path, the
  route hint read in one module, the advertised minor version equal to the daemon's, the QR pin, and the
  lock order. A 14-mutation probe confirms every assertion fires; the probe also found that cutting
  "production code" at the first `#[cfg(test)]` token would have silently blinded the guard to the rest
  of five files that carry inline test helpers, so the boundary is the first test-gated **module**.

### The share URI carries a generated server name (`ADR-0146`)

- **A client refused the bare `socks5://<ip>:<port>` QR**, and the fix it asked for is a name after a
  `#`: `socks5://192.168.3.2:2081#neko-2-2081`. The fragment is how the v2ray-family clients *name* a
  profile, and a nameless proxy reads to at least one of them as an incomplete import. The scheme is
  unchanged — the product serves SOCKS5, and `socks://` is the spelling this project's own importer and
  exporter disagree about. This amends `D-09`, which is the procedure `HB` App. D `S3` prescribes for a
  wire format the clients reject.
- **The name is generated, never stored**: the last octet of the address and the port, which is the pair
  a user recognises in a list of proxies. No column, no migration, and no second answer to "what is this
  channel called" that could disagree with the address printed beside it. `share_name` is the one
  builder and `share_uri` is still the one assembler (`R-07` holds).
- **The QR version follows the payload, from 3 to 4.** The name adds up to 16 bytes and the widest
  address reaches 45, past version 3's 42-byte ceiling at level M — and a payload that does not fit is
  not an error the module can report: the matrix becomes `None` and the modal draws an address with no
  code and no explanation, for an address the product itself had just produced. Geometry is 41×21 now,
  and the too-small sentence says so; a test parses the numbers out of the sentence and compares them
  with the constants so the two cannot drift.
- **A real off-by-one fell out of the bump: the key line was lost on a terminal the code filled exactly.**
  The blank line before the hint was pushed unconditionally, so at 80×30 the spacer took the last row
  and `pin_keys` — which can only pad while there is room — had nowhere to put the keys. The result was
  a QR code with no visible way out. The hint is now dropped whole when none of it fits; the hint is the
  first thing this modal may lose and the keys are the one thing it may not.
- **The scheme is centralized and the URI carries empty userinfo (`ADR-0146` follow-up).** The client
  still refused the `socks5://…#neko-2-2081` form, and asked for `socks://@192.168.3.2:2081#neko-2-2081`
  — the `@` is the empty userinfo (no login, no password). The scheme moved into one `SHARE_SCHEME`
  constant (`"socks"`), `share_uri` builds `{SHARE_SCHEME}://@…`, and the guard fails the build if a
  socks scheme is assembled anywhere else, so flipping the prefix is a one-line change. The `@` is
  length-neutral against the dropped `5`, so the QR version and geometry are unchanged.

### The `Warp` button goes purple when a node of the group is connected (`ADR-0147`)

- **The header now answers the same question for `z`, `C` and `w`.** zapret is blue while armed and
  purple while steering; chain is blue for a plan and purple while carrying traffic; `w` was blue
  whenever the group was on screen and had no second state at all. It gains `Active` — purple when at
  least one node of the WARP group is connected — using the same `theme::PURPLE`, because a colour has
  to mean one thing across the header.
- **`Active` outranks `Hidden`**, so a group the user has put away with `w` while a node of it is still
  up does not read as switched off. `w` takes the group out of the walk; it disconnects nothing, and
  muting the control there would claim "WARP is not in use" over a live channel (`ADR-0037`).
- **"Connected" is an applied connection whose slot is observed ready**, in a chain or not — the AUX
  channels are applied connections too, so a WARP node going through a Primary counts the same way.
  `desired` is not consulted, because after a refused apply it names a connection that never came up.
- **Group membership survives a group switch.** The catalogue holds one group's rows, so the id is read
  from there first and from the session's server memory second; a server this session has never loaded
  resolves to `None` and the control says "not connected" rather than guessing. This amends `ADR-0117`'s
  "no lit state" decision — that record was right that there is no WARP *phase* left to publish, and the
  state is now derived from connections instead.

### The log clock is the machine's local time, not `UTC`

- **The bottom log panel printed `UTC`, so every reader outside `UTC` subtracted their own timezone on
  every line.** An entry's `at_ms` is an epoch instant — the same number in Moscow as in Lisbon — and
  the panel formatted its time of day directly, which is `UTC` by definition. It now shifts the
  instant by the machine's offset, so `19:04` is 19:04 where the user is.
- **One offset, read once — not a table of changes.** A zone is a table of changes and the exact
  answer for an arbitrary instant is the offset in force *at that instant*; but the log is a live tail
  and every line on it is seconds or minutes old, so one offset is the right one for all of them.
  Asking per line would put a platform lookup on the draw path for a difference nobody could see. The
  single case this simplifies is a session left running across a daylight-saving change, which
  resolves on the next start.
- **`chrono`, which is also what makes this work on Windows.** `std` has no local clock and
  `unsafe_code` is forbidden workspace-wide, so the platform calls (`localtime_r` on Unix, the
  timezone APIs on Windows) cannot be made from here — the alternative was two hand-written
  per-platform readers (a `TZif` parser and a registry read), maintained by hand, for a clock that is
  not a critical feature. One standard crate is cheaper for one or two people to own, which is the
  reasoning `if-addrs` was added on. Four new lockfile entries, all MIT/Apache; nothing else moves.
- **Failure is `UTC`, never a guess.** If the platform will not name an offset — a container with no
  zone, a stripped-down build — `chrono` answers `UTC`, i.e. `0`: exactly the clock the panel printed
  before this change. Measured on the maintainer's machine: `date +%z` is `+0300`, resolved offset
  `+10800 s`.

## Unreleased — iteration 52

### A restored snapshot's servers are named in the `m` window

- **The report: after `f` restores a saved snapshot, the connections window shows `AUX 127.0.0.1:2081`
  with nothing after it, and `unknown` in the chain map above it — while the connection is carrying
  traffic correctly through that very port.** Both are the same hole seen from two sides. The window
  resolves a server id through the catalogue (which holds **one** group's rows) and, as a fallback,
  through what this session has already seen. A snapshot stores **ids**, and the groups those ids
  belong to may never have been opened since the process started — so nothing could name them. The
  Primary was the one row that still resolved, because `traffic_connection` covers it and nothing
  covered the AUX; that asymmetry is what made the report look like a chain bug.
- **The session's memory is now filled for every server the runtime names, not only the Primary.**
  `UiState::unresolved_runtime_servers()` answers *which ids this session cannot name* — every applied
  connection plus the chain's Primary and every hop, deduplicated — and `app::resolve_runtime_servers`
  reads those through the existing `server_details` call and remembers them. It runs where the runtime
  snapshot lands (the event path, the same place the Primary's header metadata was already resolved),
  so it is one compact read per id the session has never seen and the draw path still awaits nothing.
  An id that cannot be read — a server deleted since the snapshot was taken — is skipped, and the
  window prints the hole it really has.
- **A second memory, because a host and a port are not a label.** The chain map asks for `host:port`;
  the slot row asks for `endpoint [country, city] (group)`. `seen_endpoints` could answer the first and
  never the second, so the label half is `seen_labels`, filled by the **same call** that fills the
  endpoints — a resolver that filled one and forgot the other would leave the same server half-named.
  The group's name is composed once, in `UiState::group_label`, for the header, the slot rows and this
  memory alike; it had four copies of the same fallback before.
- **Five tests, and the user-visible one is pinned by a mutation probe.** A fixture that reproduces the
  reported state exactly — an empty catalogue, empty memories, a `traffic_connection` naming only the
  Primary — asserts the blank tail first and its absence after the resolution, at both the state level
  (`endpoint_cache_tests`) and through the rendered window (`modal::tests`,
  `modal::chain_map_render_tests`). Disabling the label write makes the slot-row tests fail and leaves
  the chain-map test passing, which is the two halves being covered separately and on purpose.

### The chain compatibility matrix, measured — and the two defects it found

- **Every cell measured, not sampled: 196 of 196 carry traffic** (`scripts/chain-matrix.py`, a rig, not
  product code). Fourteen protocol/backend kinds as Primary and as AUX, every cell with a **control**
  that measures the same node outside a chain first, and a `works` verdict that means a real HTTP
  request crossed **both** proxies and came back. `socks`, `shadowsocks`, `vmess-tcp`, `vless-tcp`,
  `vmess-ws-tls`, `vless-ws-tls`, `trojan-tls`, `vless-vision-tls`, `vless-reality`, `hysteria2`,
  `tuic`, `ss-chacha20-xray`, `vless-xhttp-xray`, `vless-vision-udp443-xray` — all 14 × 14, and the
  three Xray-backed kinds are included, measured through the sidecar + `dialerProxy` shape.
- **What provably cannot run in a chain is now a list, and it is short** (report §10): `Mu` as an AUX
  is **impossible** — `usque` has no upstream-proxy option at all, so nothing can point it at
  `chain-in`; a node whose server is not publicly reachable cannot be an AUX behind a WARP Primary,
  because an AUX dials its own server through the chain; the three Xray-backed AUX kinds are **refused
  by policy but measured to work**, which makes the refusal a scope decision (handbook `§15.2`) rather
  than a physical limit. Nothing else is refused, and one `wgx`-in-`wgx` cell is **open** rather than
  broken — two runs of the identical shape gave opposite answers.
- **`wgx` (ordinary WireGuard through the Xray sidecar) is measured in both roles.** `socks → wgx` is
  the WireGuard handshake carried through a chain — `S3`'s live half, measured — and `wgx-b → wgx-b` is
  a WARP node carrying a chain as its Primary. The failures are all handshake timeouts to Cloudflare on
  the second or later use of an account in one session, so a single WARP failure is **not** a verdict
  and the rig reports the affected cells as "not measured" rather than as failures.
- **A refused chained measurement no longer paints the node red.** Both measurement paths wrote
  `TestStatus::Error` **and patched the row** when the chain policy refused, three lines below a comment
  saying they leave the row's mark alone. A node refused because it cannot chain is not a node that
  cannot work, and `error` is what `table.rs` renders for one that was dialled and failed. One
  `status_after_a_refused_measurement()` → `None`, with a test naming `Error` as the value it must not
  be. A walk of **every** `TestStatus::Error` write in `app.rs` found this to be the only class of
  over-rejection — the maintainer's standing concern, answered.
- **`hysteria2` as an AUX is warned, never refused — now pinned by a test.**
  `chain_support` answers `Warned(QuicInChain)` (`M-10`), the route is returned, and the probe runs;
  `a_warned_member_is_measured_through_the_chain_rather_than_refused` is what keeps "may be slower" from
  regressing into a red `error` for a node that works.
- **Xray 26 removed `allowInsecure`, and the product still wrote it** — so any Xray-backed node imported
  with `allowInsecure=1` could not start at all, and the user saw only a generic start failure. Measured
  with `xray run -test` on the pinned binary: `true` is **refused at start**, `false` and absent are
  `Configuration OK.` The key is never written now, and `allow_insecure` on an Xray node is refused **by
  name**, naming the removed key and its replacement (`pinnedPeerCertSha256`/`verifyPeerCertByName`,
  which *pin* the certificate rather than skip it — there is no longer any way to say "do not verify").

### A live tunnel is asked whether it is still a tunnel (`ADR-0144`)

- **The reported hang: a connection through an Xray-backed Primary (a WireGuard node in the WARP group)
  hangs after about a day or after the machine wakes from sleep, and switching node and back fixes it.**
  The sidecar's **process is alive** and its userspace WireGuard session is not, so `try_wait` — the only
  watcher `ADR-0134` gave that lifecycle — saw nothing, the snapshot kept saying the plan was applied,
  and every connection through the node hung. "Switching node and back" was the user finding the restart
  nothing was performing. A sing-box Primary does not show it because it re-dials per connection.
- **`exited` asks the operating system; the probe asks the tunnel.** Every applied WARP sidecar is asked
  the question `warp test` already asks — an HTTPS request to `cdn-cgi/trace` **through the sidecar's own
  SOCKS port**, whose answer must say `warp=on|plus`. Not "the request succeeded": a TCP connect to the
  port succeeds against a sidecar whose tunnel is dead. Every `SIDECAR_PROBE_INTERVAL` (20 s), not every
  2 s tick, because the question costs a request through the tunnel; and `SIDECAR_PROBE_STRIKES` (2)
  consecutive failures before it acts, because one `Unreachable` is what a congested link or a radio
  still coming back after a wake looks like.
- **A silent sidecar is stopped before the re-apply — and without that the whole mechanism is a no-op.**
  `up_spec` **reuses** a live process whose spec still matches, and a liveness failure is exactly the
  case where the spec did not change and the tunnel did: re-applying the plan would hand the same frozen
  session straight back. So the supervisor stops precisely the keys the probe condemned (a new
  `Command::Stop` on the sidecar actor, the counterpart of `Retain` — `Retain` kills everything unnamed,
  which is right for a sweep and wrong for a heal) and the apply that follows starts a fresh process.
- **A suspend is now visible from inside the process.** `Instant` is the monotonic clock, which **stops
  while the machine is asleep** — so after a wake the supervisor fired on time and read its own
  `last_probe` table as saying "probed three seconds ago", because the hours away are not monotonic
  seconds. A liveness probe added without noticing this would have been correct and still a full
  interval late, every time, in exactly the case it was written for. The supervisor now reads a
  wall-clock gap of more than `SUSPEND_DETECTION_FACTOR × tick` (30 × 2 s) as "the machine was away",
  and forgets the monotonic schedules — so the first probe after a wake is **immediate**. The threshold
  is chosen against the product's own apply budget (one command is allowed 40 s), and a false positive
  costs one probe request while a false negative is the bug.
- **The repair is bounded and stated**: immediate first probe, one more strike interval, then an
  ordinary `apply_runtime` — the tunnel is rebuilt within about half a minute of a wake, and within
  twenty seconds of a sidecar that goes silent while the machine is awake. A failed probe is reported
  through §9's existing `CHAIN_LOG_SIDECAR_RESTARTED` with `reason = "the tunnel stopped carrying
  traffic"`, so one query still finds every restart and the reason field separates a liveness restart
  from a spec-hash or epoch one. **Not verified live** — the reproduction needs a stand where a machine
  is suspended with a live `wgx` Primary; the report carries the command and the reason.
- **The two halves that can be pinned without a stand are pinned**: the suspend threshold
  (`a_late_tick_is_a_suspend_only_when_it_is_later_than_any_apply_could_be`, seven boundaries including
  the 40 s apply budget and a backwards clock) and the reuse that makes the stop mandatory
  (`a_running_sidecar_is_reused_only_for_its_own_spec`).

### An engine child does not inherit the ambient proxy (`ADR-0143`)

- **The product owns the child's dialling, so a variable the user set for an unrelated reason must not
  move it.** Every engine here is a network program that consults the ambient proxy configuration for
  outbound connections of its own. Measured: on a host with `HTTPS_PROXY` set, `usque --http2` dials the
  **proxy** instead of Cloudflare and reports
  `remote endpoint has a different public key than what we trust in config.json` — a message that names
  the WARP account and is about a proxy the user forgot about. The same account, the same minute, fails
  with the variable set and proceeds without it.
- **`PROXY_ENVIRONMENT` in `neko-platform`, applied at every spawn.** Eight names in both spellings
  (`HTTP_PROXY`/`http_proxy`, `HTTPS_PROXY`/`https_proxy`, `ALL_PROXY`/`all_proxy`,
  `NO_PROXY`/`no_proxy` — `NO_PROXY` because it is a *modifier* of the same decision), one list, two
  helpers (`neko_platform::process::without_proxy_environment` for synchronous children and
  `neko_runtime::engine_env::without_proxy_environment` for `tokio` ones — the split is forced by the
  crate graph, and the async helper reads the platform constant so they cannot drift). `env_remove`, not
  `env_clear`: on Windows a child with no `SystemRoot` or `PATH` can fail to load its own DLLs, and every
  engine here is dynamically linked. Five tests, and the control comes first — a child that is **given**
  the variables sees them, or the property test would pass on a machine where they never arrived.

### Item 1 — the MASQUE (`Usque`) tunnel: not our config

- **Verdict: the tunnel is blocked by the network/provider, not by the product.** The stored
  `endpoint_pub_key` is **byte-identical** to the live certificate's SPKI (checked across `h2`, `h3`, no
  ALPN and ± a client certificate), a **fresh registration** through the local proxy behaves exactly like
  the stored one, `h3` hangs in the handshake (`http3: parsing frame failed: timeout`), and `h2`
  completes TLS and answers `connect-ip` HTTP 200 and then carries no traffic. A MASQUE tunnel that is
  recognisable to DPI is cut by the provider, which is the shape all four measurements have. The one
  part of this that **was** ours is the ambient proxy above, and it is fixed.

## Unreleased — iteration 51

### Snapshot layer — one key saves the runtime state, another restores it as one transaction

- **The snapshot layer exists end to end** (`ADR-0140`, `ADR-0141`, `nekotui-snapshot-handbook-v1.md`).
  `Shift+F` saves the whole runtime state — the profile, the SOCKS/TUN switches, the system-proxy flag,
  the Primary and its AUX channels with their ports and LAN flags, the zapret exits and the chain flag —
  and `f` restores it as a single transaction: it either succeeds whole, rolls back to the previous
  state, or says honestly what it could not bring back. **Secrets are not saved**: no chain password, no
  chain port, no WARP key or sidecar port. The layer describes *what was connected*, not how to
  authenticate to it, and `a_secret_never_serialises` is the guard.
- **A new singleton table `runtime_layer`** (`neko-store` migration `0020`, schema 20). It is its own
  table and not `runtime_state.desired_json`, because the intent row is the *live* plan and the layer is
  a *saved* state that must not move when the plan does. The step is additive by design: `migrations.rs`
  does not refuse a newer schema, so an older binary opening this database must find every table it
  knows exactly as it left it — `migration_20_is_additive` asserts that rather than trusting it.
- **One gate for the whole feature.** `Inner.layer_gate` is a `tokio::sync::Mutex` held for a capture
  and for the whole of a restore, and **checked** — with `try_lock`, never awaited — by every public
  runtime mutator (`connect_primary`, `toggle_aux`, `toggle_tun`, `set_chain`, `set_system_proxy`,
  `stop_runtime`, the zapret verbs, the resolver, and the WARP verbs). The restore's own transaction
  calls internal paths only, so it cannot block itself (`F-04`).
- **The decision is a pure function.** `neko_domain::plan_restore` reads a layer, a set of facts and two
  capability flags and answers `Refused` or `Ready(plan)`. Every machine-dependent fact — is the profile
  there, is the node still in the catalogue, can it go through a chain, is the port free, is TUN
  authorized, is the proxy ours — is gathered by one control-side factory. That is what makes the
  handbook's whole check table testable without a runtime: **25 domain tests**, each an assertion over
  values.
- **A slot is an offset from the base, never from the Primary.** A pinned port is `base + slot`, so a
  saved layer survives `NEKOTUI_BASE_PORT` moving — and the pinned keys `shift+<n>`, which set
  `base + n`, keep meaning what they meant.
- **The chain gate is closed and fail-closed.** `RESTORE_CAPS` keeps `chain_restore` and
  `tun_with_chain` false until `F2`/`S-R12` and `S-TUN` close. With the gate closed a layer that asked
  for the chain raises its **Primary** and skips **every** AUX, because raising them directly is the one
  outcome the mode exists to prevent; the zapret exits still go up, directly, because the raw tier never
  runs through a chain. Both halves of the open path are implemented and exercised by tests that pass
  the capabilities explicitly, so opening a gate is a one-line change with the other side already
  covered.
- **Four new error codes and one operation kind.** `LayerRefused` (the only one that is an HTTP status,
  `422`), `LayerPartial`, `LayerRolledBack`, `LayerRecoveryNeeded` (all three operation outcomes, with
  explicit branches in the API's error table so none of them falls into the `_` arm's 500), and
  `OperationKind::LayerRestore`. `OperationRegistry` gains `finish_with_error` and `finish_cancelled`.
- **The restore answers with an operation** and reports progress through the existing footer strip; no
  new `Event` variant. Its outcome is carried by the **error**, not the state: a partial restore is
  `Finished` with a `LayerPartial` error, and the footer's severity rule now reads `error.is_some()`
  before it reads the state (`§13.7`).
- **The interface**: `Shift+F` / `f` (both layouts — the Russian `А`/`а` already normalise to `F`/`f`),
  four modals (no snapshot, replace, restore confirm — complete or partial with every skip and its
  reason — and refusal), a **pinned** `● restore` button between `R` and `?` on the second line, and a
  capture that refreshes the summary so the button lights the moment a save lands.
- **The guards**: while a restore runs, every mutating key refuses with a notice, `Esc` cancels it while
  the daemon still allows a cancel (and reports the refusal once it does not), `Shift+C` is refused
  before it even opens its confirmation, and `q` is refused in embedded mode — where the interface owns
  the process — while remaining allowed against a daemon.
- **`api_minor` is 2 and the `layer` capability is declared**, which is what an interface reads before it
  shows the button; four routes (`GET /v1/layer`, `POST /v1/layer/capture`, `GET /v1/layer/preview`,
  `POST /v1/layer/restore`) and four client methods with both arms.
- **`scripts/verify-static.py` gains `check_layer_invariants`**: the nine diagnostic names defined once
  and emitted from a call site, no public mutator or `ensure_primary` in the transaction, the version
  and capability pair, the schema number, the domain layer's purity, **every public runtime mutator
  checking the gate** (`G-2`, all twenty), and both capability gates still closed. `194 → 204` checks.
- **Handbook coverage, measured**: 9 of the 10 PRs of `§17` are done; **59 of the 74** tests the
  handbook names exist under those names (§16.1, §16.4, §16.5, §16.6 complete); **0 of 10** live spikes
  have run. Weighted, the feature is **≈ 88 % ready** — implementation **≈ 99 %**, verification **40 %** —
  and what remains is a stand, not a decision. The report's §9 carries the rubric; `ADR-0141` gains a
  seventh deviation (the interface's texts are English, like every other string it prints, rather than
  the handbook's Russian templates).
- **The first live restore taught one real defect, and it is fixed** (`ADR-0141` deviation 8): the
  restore's transaction now runs the **sidecar prerequisite** the ordinary connect paths always ran —
  `ensure_warp_sidecar` for every planned WARP row, the Primary un-chained and an AUX on the plan's
  hop (`chain_hop_for`). A member whose sidecar cannot be had is **skipped** (`SkipReason::
  WarpSidecarFailed`, the third added reason), not rolled back, and a skipped Primary takes the chain
  with it (`F-09`). The modals now say **when** the snapshot was captured — "saved 2 h ago (2026-10-11
  18:54 UTC)" in the replace prompt, the same stamp in the restore prompt — and the chain-skip
  sentence says what happens to the members that dial through it. `verify-static.py` **204 → 205**.
- **The chain gate is open** (`ADR-0142`, the owner's instruction): a saved chain snapshot now restores
  its **chain** — the Primary enters it, the AUX the chain-support table admits ride it, and the session
  is rebuilt from scratch (port from the free window, a new password, the new generation), because the
  layer never carries a secret. A `Mu`/Xray-backend member is skipped with a named reason, a
  QUIC-over-QUIC one is kept with a warning, and a chain whose AUX set empties turns off with a warning
  (`F-10`). Switching chain → non-chain and back recreates the members correctly: the config is
  regenerated wholesale by the apply, and a WARP AUX's sidecar is restarted on the plan's hop — or
  without one — by `T5½`. **TUN-with-chain stays closed** until `S-TUN`; the live `S-R12` spike remains
  owed. `verify-static.py` pins both values (`ADR-0142`).
- **The restore button's look is the owner's spelling** (`ADR-0141` deviation 9): no `●` marker and no
  fill when a snapshot is saved — the **blue text** is the one presence indicator; the button **fills**
  only while a restore transaction is running (read from the operation list, so it is true even after a
  reconnect); without a snapshot it is an ordinary muted hint. The save and restore confirmations now
  open with an uppercase direction header — **`SAVING: STATE > DB`** and **`RESTORING: DB > STATE`** —
  followed by a blank line, so the two modals cannot be told apart by one word.

## Unreleased — iteration 50

### Chain mode — the diagnostics §9 asked for, the `[C]` mark, and the footer the maintainer specified

- **§9's six chain diagnostics now exist** (`ADR-0139`). `chain.intent_changed`, `chain.applied`,
  `chain.refused`, `chain.port_retry`, `chain.sidecar_restarted` and `chain.measure_cancelled` are
  emitted under one `tracing` target, which is what iteration 49 recorded as missing — and why that
  iteration's whole live investigation had to be read out of sing-box's stderr. The **names** are
  `pub const` strings in `neko-domain/src/chain.rs` (the pure crate has no `tracing` and does not gain
  one); the emissions live in `neko-runtime` and `neko-control`, the two crates that do I/O.
  `scripts/verify-static.py` asserts each name is defined once **and** emitted from a call site.
- **The `[C]` mark appears without a group switch** — a defect fixed at its root. There were two
  hand-written appliers of a `ServerPatch` onto a cached row, and the interface's copy
  (`neko-tui/src/app.rs`, `Event::ServerPatched`) applied every field except `measured_via_chain`.
  Iteration 49 had fixed the daemon's copy and written down the general reason; this fixes the second by
  removing it — the mapping is now `neko_domain::ServerSummary::apply_patch`, stated once, and both
  callers use it.
- **The footer's chain line is `CHAIN PENDING` / `CHAIN READY` / `CHAIN ACTIVE (n)`**, replacing
  §7.3's three sentences. The cut is now "carrying traffic" versus "not yet", which is the better one
  for a one-line label; the old cut's distinction between the two plan states stays where it was already
  drawn, the `m` map. The Primary's name leaves the footer for the same reason.
- **The footer is no longer tinted, and its hints and label are inverted blue chips while the mode is
  on.** The maintainer asked for the coloured band across the footer to go — it fights the text it has to
  stay legible against — and then for the signal to be blue rather than red, in the shape an active
  zapret key already uses: a solid `BLUE` block with the dark base colour for the text. The square
  brackets are gone too; the chip is what says "badge", and both would be two ways of saying it.
  `theme::CHAIN_FOOTER_SURFACE` is removed, not left unused.
- **The header's chain button turns purple when a chain is running** (`ControlKind::Chain` is three
  states now: off, armed blue, active purple), borrowing the active zapret tier's colour as asked. A
  plan waiting for a Primary is still lit blue, and the two lit states are asserted to differ.
- **The `m` window's chain map reads `You → host:port → host:port → destination`**, and a Primary in
  **another group** resolves instead of printing `unknown`. The second half is the reported defect: the
  catalogue holds one group's rows and a WARP node lives in a group of its own, so a WARP Primary had no
  row to resolve while the user was looking at a subscription group. `UiState::seen_endpoints` is the
  session's memory of every row it has loaded, consulted after the live catalogue. A hop the catalogue
  does not hold still prints `unknown` rather than being dropped.
- **The `m` window no longer freezes — and the first attempt at this did not fix it.** Three things in
  its path did work the draw path must not do: the LAN interface enumeration ran **once per frame**;
  opening the window awaited the container runtime's CLI **unbounded**; and — the one that survived the
  first fix — it awaited `client.runtime_flows()` **every second while the window was up**. That read
  queries up to three sing-box clash controllers with a 1.2 s budget each, so one unresponsive slot is a
  second of frozen interface per refresh, with no relation to how many flows come back. All three are
  gone: the interface is sampled on open and on `r`; the exit probe goes through the router-check slot
  that already existed; the flow read goes through a new `PendingFlows` slot and lands in
  `UiState::live_flows`. The window awaits **nothing**, and prints `reading…` for a list it has not got
  rather than claiming there are none.
- **The `m` window reads as sections, scrolls, and stops announcing an empty exit list.** An empty exit
  list printed `(no exits)` — a claim about a subsystem nobody asked about, on a machine that does not use
  zapret at all; the three-state distinction (not read / read and empty / read with rows) survives, and
  only the middle state stopped speaking. Rows are now indented one level under each heading with a blank
  line between sections, the redundant `Chain map:` heading is gone (the map's own first line already is
  one), and a flow's `rule` is shown only when it is not `final` — the default outbound, which is what
  pushed every row past the modal's width and into a wrap. The body scrolls with `↑`/`↓`, `PgUp`/`PgDn`
  and `Home`/`End`, with the hint pinned at the bottom (`ModalState::GroupManager`'s shape). The offset is
  clamped in the render and written back there, so `modal::render` takes `&mut UiState` — the same shape
  as `rows_formatted_this_frame`.
- **Reality AUX nodes failing through a chain: recorded, not guessed.**
  `docs/architecture/chain-reality-in-chain-findings.md` establishes that the message is sing-box's own
  client-side one, that the chain is byte-transparent and cannot corrupt the handshake, and that Xray's
  `minClientVer` is inert in the pinned revision. Three hypotheses survive, with the runbook that
  settles each. **No chain code was changed on the strength of a hypothesis.**

## Unreleased — iteration 49

### Chain mode — PR B completed: M-8, M-9, the QUIC line, and the CI that gates a release

- **`+` on the Primary row no longer removes the Primary** — a defect fixed at its root. The AUX key's
  meaning was `!conns.iter().any(|c| c.server_id == server_id)` — "is this server anywhere in the plan"
  — which asked about **membership** where the key's question is about the **role**. It is now
  `DesiredRuntime::aux_key_intent`, a pure function of the plan with three total answers
  (`Add`, `Remove { index }`, `RefusePrimaryRole`), so the regression is pinned by a test that needs no
  runtime. The defect was reachable with chain mode entirely off, and it stopped the whole runtime when
  the Primary was the only connection (`ADR-0138`).
- **A server holds one role, and the overlap is refused by name.** New `ErrorCode::AuxMatchesPrimary`,
  raised before the missing-Primary guard so a user who pressed `+` on the Primary row while chain is a
  plan is answered about their own mistake. The reason comes from
  `neko_control::chain::aux_matches_primary_text`, which picks the chain-of-one sentence when the intent
  is on and the plain one-role sentence when it is not.
- **M-9 is built as a notice, not a question** (`§7.5`). `ChainIntercept::AuxIsPrimary` is a
  single-button acknowledgement, the shape M-5 and M-7 already use, because the daemon is *refusing*: a
  `[Да]` button that could not perform the connect would be the interface promising what it cannot do.
  The deviation from §7.5's `[Да]/[Нет]` is recorded in `ADR-0138` together with the exact shape of the
  migration that would lift it.
- **`Enter` on the row that holds the Primary disconnects it** (`§7.3` `OFF` п.1). The key that set the
  role is the key that unsets it, as `+` already does for an AUX channel; it replaces a no-op notice that
  left the product with no way to disconnect only the Primary. `AppService::disconnect_primary` gets its
  own body, returns the new snapshot, and stops the runtime when the Primary was the only connection.
- **M-8 exists, with two routes into it** (`§7.5`, `§8.3`). The plain disconnect confirms while the chain
  intent is on — the AUX servers that run through the row go down with it — and **deleting** the Primary
  raises the same modal with the deletion remembered as its intent, so the confirm disconnects and then
  deletes. The modal's title and verb follow the route: `Disconnect`/`Delete`.
- **`POST /v1/runtime/disconnect`**, with no body: the row acted on is whichever holds the role, so a
  body naming a server would be a second and worse answer to a question that has one. `Client` gains
  `disconnect_primary` for both arms; the new code maps to `409`.
- **The QUIC-over-QUIC line in M-2 and M-4** (`§7.5`'s last paragraph, `R2`, `Q-08`). It fires when the
  Primary **and** at least one AUX member are QUIC protocols — `R2`'s «в обеих ролях» — because a single
  QUIC end is M-10's warning and a line that also fired for it would be noise. Both modals carry it from
  one constant, and the predicate is the policy table's own `neko_domain::is_quic_protocol` (`R12`).
- **The §13 CI wiring.** `extended.yml` gains a `chain-live` job that installs `just`, caches
  `dist/linux-amd64/bin` under `hashFiles('upstream/*.toml')`, fetches the pinned engines and runs
  `just chain-check`; `native.yml` gains the two named chain steps on the macOS arm64 and Windows x86_64
  legs. `docs/release.md` records that a release does not run unless `chain-live` was green on the same
  commit, and `docs/upstream-pinning.md` records §14.6's paragraph as a rule of the runbook.

## Unreleased — iteration 48

### Chain mode — PR B, second half: the measurement through chain, and the flows it interrupts

- **A measurement now goes through the chain, and says so** (`CD-14`, `S-I`, `ADR-0137`).
  `compile_test_config(spec, port, chain)` attaches the hop with **the same three calls an AUX makes**
  (`strip_domain_resolver`, `set_detour`, `chain_hop_socks`), so `S1`'s live half validates one shape
  rather than two. With no route the test config renders byte-for-byte what it rendered before, which
  `chain_golden.rs` proves by re-compiling with the route present and absent.
- **`measured_via_chain` is one additive column, and migration `0019` adds it** (`ADR-0133`,
  `0019_chain_measured.sql`). A database that predates it reads every row as `0`, which is the correct
  answer for one that never ran chain mode. The column is carried by `ServerSummary` and `ServerPatch`,
  so the marker survives a restart.
- **The write is tri-state.** `patch_latency`/`patch_speed` take `Option<bool>`: `None` means "this
  write is not a measurement, leave the column alone". Three call sites pass `None` — the `Running`
  status, a cancelled probe restoring the previous verdict, and the compatibility pre-check that never
  ran a probe. A `bool` would make those erase the mark a real measurement left.
- **The result cell carries a `· chain` suffix** (`§7.4`'s last line). A suffix rather than a colour:
  a reader comparing two rows for one node needs to see *why* they differ, and a colour would say
  "different" without saying "chained". Applied to a non-empty result only.
- **Where the hop goes depends on where the dial is** (`ADR-0137`). A **sidecar-backed** test gets no hop
  in its own config, because the hop is in the sidecar: `WGx`'s sidecar already carries it (`CD-04`), and
  an Xray-required node's sidecar carries none — so **that measurement is refused** with
  `ChainUnsupportedProtocol` rather than run direct while the chain is on (`R2`).
- **The Primary's own measurement is not chained** (`CD-15`): its dial is the chain's entry, not a hop
  through it, so its result is not marked. The decision is the pure
  `neko_control::chain::measurement_route`, so all three answers are testable without an engine.
- **`S-I′`: a measurement with the intent on and nothing applied is refused** with
  `ChainRequiresPrimary`, at the **operation** rather than per row — the condition is a property of the
  plan, and reporting it as N node failures would be a lie about what failed. `S-I″` (a measurement whose
  generation moved is `Cancelled`, not `Error`) is met by the cancellation the runtime already has.
- **The flow intercepts exist** (`§7.5` M-4…M-10). One view-model
  (`neko_tui::chain_view::ChainIntercept`), one `ModalState` variant, one render arm, one confirm arm:
  - **M-4** — moving the Primary while the chain is applied, naming both ends.
  - **M-5** — an AUX connect with no applied chain, presented from the daemon's own
    `ChainRequiresPrimary`.
  - **M-6** — zapret while the intent is on, saying plainly that it runs **directly**.
  - **M-7** — a node that cannot be chained, presented from the daemon's own
    `ChainUnsupportedProtocol` with the block's sentence.
  - **M-10** — the first QUIC AUX of the session, once per session per node.
  The daemon decides and the interface presents (`R8`, `§7.6`): M-5 and M-7 are **not** pre-checks, so a
  remote client and the TUI get the same answer to the same request. `neko_domain::is_quic_protocol` is
  the policy table's own predicate, made public so the interface does not grow a second copy (`R12`).
- **`ChainUnsupportedProtocol` is one code for one fact** (`§4.5`, `§8.1`). `check_members` — the enable
  pre-flight — adopts it too, so the pre-flight and the per-AUX connect say the same thing about the same
  block. `UnsupportedProtocol` keeps its own meaning, and M-7's text is never put in front of a node the
  user may legitimately use as the Primary.
- **`toggle_aux` consults `chain_support` on the add path**: a node that cannot chain is refused at the
  `+` key with the sentence the enable pre-flight uses, rather than starting a listener whose traffic
  would leave directly.
- **Enabling chain stops an engaged zapret tier** (`§5.2` step 5, `§15.1`, `R7`). The read is
  best-effort — a machine with no container router must still be able to turn chain on — while the stop
  is strict. `ZapretEngineStatus::is_engaged` is the predicate.
- New document: `ADR-0137` (the measurement's context and the tri-state write, the intercepts as one
  view-model, the unified error code, the zapret stop, and why M-9 and M-8 are deferred).

### Chain mode — PR B, first half: the chain becomes reachable from the API and the TUI

- **`POST /v1/runtime/chain` exists** (`§4.2`). `ChainAction { enabled, expected_generation }` is the
  body; the reply is the ordinary `RuntimeSnapshot`, and there is no read route because the chain state
  rides in `RuntimeSnapshot.chain`. `Client::set_chain` is on **both** arms of the client enum, so an
  embedded TUI and a remote one take the same path.
- **The generation token is optional and is checked first** (`§4.2`, `§8.3`, `ADR-0136`). `None` means
  "apply to whatever the plan is"; `Some(g)` is refused with `StaleRevision` when the plan has moved, and
  the refusal carries the current generation in `current_revision`. The check runs **before** the no-op
  shortcut, so a command that asks for the state already in effect is still refused on a stale token.
- **`Shift+C` turns chain intent on or off** (`§7.1`, `CD-17`). The uppercase `С` of the Russian layout
  reaches it through the existing `normalize_russian_layout`; plain `c` stays unbound.
- **The chain surface is one pure view-model** (`crates/neko-tui/src/chain_view.rs`, `ADR-0136`). The
  footer state (`§7.3`), the header button (`§7.2`), the map (`§7.4`) and the three confirmation bodies
  (M-1/M-2/M-3) are derived from a `RuntimeSnapshot` plus a name lookup — no client, no process, no clock
  — so every state is testable without a terminal. The handbook's UI texts are rendered in the product's
  language; no implementation term reaches the screen (`R15`).
- **The footer is repainted while chain intent is on** (`CD-18`, `§7.2`). `theme::CHAIN_FOOTER_SURFACE`
  is a deliberate step darker than `PEACH`, applied to every branch of `render_footer` — the key hints, the
  flash and the active-test strip — and the state is always named in words (`ADR-0037`). The chain line
  rides on the right beside the version, so it never pushes the key hints off the edge, and it yields to
  the version when both cannot fit.
- **A `Chain` button in the header** (`§7.2`), lit by the **intent** rather than by the applied fact: the
  button is the control the user pressed, and `applied` is the footer's business.
- **The `m` window draws the chain map** (`§7.4`), built from `ChainSnapshot.members` rather than from the
  live flow list (`ADR-0136`), with the `R-18` disclosure whenever the chain is applied.
- **`S-A` is implementable again.** `set_chain` always went through `apply_runtime`, and
  `DesiredRuntime::normalize` refuses `socks_enabled` with an empty connection list — so turning chain on
  an **idle** machine failed with `InvalidArgument`, which is exactly the state M-1 describes.
  `set_chain` now derives `socks_enabled` from the plan. Found by `chain_slice.rs`, the harness PR A's exit
  criterion asked for.
- **`chain_slice.rs` exists** (`§3.4`): a real `AppService` over a private root and a real coordinator,
  with no engine installed. Ten tests: the plan, the fixed session, the secret-free snapshot, the stale
  token (both orderings), and the fail-closed `ChainRequiresPrimary` refusal on an AUX connect.
- **`just chain-check` now runs `neko-control` too.** `chain_slice.rs` is PR A's own exit criterion and no
  recipe ran it; the TUI and API halves were already covered and now have chain tests to find.
- New document: `ADR-0136` (the view-model, the English texts, the snapshot-derived map, the token checked
  first, and the `S-A` fix).

### Chain mode — PR A completed: the WGx sidecar hop, the sidecar key, and the post-apply restart

- **The WGx hop lives inside the sidecar's own config** (`CD-04`). With a hop,
  `xray_wg::render` adds a `chain-hop` SOCKS outbound to the sidecar's own `outbounds` list and points
  the `wireguard` outbound at it through `streamSettings.sockopt.dialerProxy`, **keeping the existing
  `finalmask`** the decoy wrote (`P0.4`). With no hop the config is byte-for-byte what it was without
  chain mode (`R3`). An AUX whose bridge is a loopback dial to a sidecar this process owns carries **no**
  `detour` — the hop is the sidecar's (`CompileInput.sidecar_nodes`).
- **The sidecar key is `(node, epoch, spec_hash)`** (`CD-24`, `CD-09`). `spec_digest(secrets, hop)` in
  `neko-control/src/warp.rs` hashes the `WarpSecrets` **and** the hop's port, password and epoch together;
  a changed hop or a changed epoch restarts the sidecar, and the password stays a `SecretString` so no
  `Debug` or `tracing` call can print it (`R11`). The digest lives in the actor, not in the runtime's
  `engine.rs`, because the actor does not own the specification.
- **The hop is a domain value that carries the epoch.** `ChainHop { port, password: SecretString, epoch }`
  in `neko-domain/src/chain.rs`, built from the session route and the epoch (`ChainHop::from_route`). It
  does **not** go into `DesiredRuntime.chain`, `AppliedRuntime.chain` or `RuntimeSnapshot.chain` — the
  restart is driven by the post-apply reconcile, and the port is preserved by the actor, not by the
  snapshot.
- **The epoch moves on every Primary (re)start in chain** (`CD-09`). The coordinator increments
  `chain_epoch` once per successful Primary start while the route is present, and publishes the applied
  epoch in `AppliedChain.epoch`.
- **The restart is reconciled after apply** (`CD-09`, `CD-10`). `load_runtime_specs` runs before the
  apply, and the epoch is decided during it, so the sidecar is started at load with the current epoch and
  `AppService` reconciles the sidecars after a successful apply whose applied epoch moved
  (`reconcile_chain_sidecars`). The second call passes the new epoch, the digest differs, and the actor
  restarts the sidecar on the port it was holding.
- **The previous port is tried first** (`CD-10`). A restart tries the held port; only when it is taken does
  the sidecar take a fresh ephemeral one. In the normal path the sidecar is stopped before it restarts, so
  the port is free and the AUX plan keeps dialling the same port.
- **The diagnostic names the cause** (handbook §9). `chain.sidecar_restarted` logs the node id, the epoch,
  the port, whether the port moved, and the reason — `epoch` when the chain epoch moved and `spec_hash`
  otherwise. A first start is not reported as a restart.
- **The compiler's sidecar exemption** (`CD-04`). `CompileInput.sidecar_nodes: Vec<ServerId>` lists the AUX
  entries that are bridges to a sidecar this process owns, and `compile_aux` skips the hop for those nodes
  instead of adding a `detour` that would route the loopback dial back through the Primary.
- **The control seam.** `ensure_sidecar_for(server_id, spec, hop)` starts a sidecar with the hop when a
  chain is applied; `chain_hop_for(desired)` builds the hop from the intent and the current applied epoch;
  `current_chain_hop` is the epoch the control layer currently believes; `reconcile_chain_sidecars` re-runs
  the sidecar starts after an apply whose epoch advanced.
- New documents: `ADR-0126` (the WGx hop, the sidecar key, the post-apply restart), `ADR-0133` (the
  `measured_via_chain` flag decision, with the tester write path deferred to iteration 47).
- New and extended tests: `chain_golden.rs`'s sidecar cases (`chain_on_skips_an_aux_that_is_a_sidecar_bridge`,
  `chain_on_adds_only_the_entry_and_the_first_rule_to_the_primary`), the `chain_hop` domain test, the
  `spec_digest` tests in `warp.rs`, and the `xray_wg` hop tests (`a_hop_goes_into_the_sidecar_beside_the_finalmask`,
  `no_hop_adds_nothing_to_the_sidecar_config`).

### Chain mode — PR A, the sing-box seam (no UI yet)

- **The compiler can build a chain, and building none changes nothing.** `CompileInput.chain:
  Option<ChainRoute>` is the switch. With a route the Primary's config gains a loopback `chain-in`
  inbound and its route rule **first**, and each AUX's proxy outbound gains `detour: "chain-hop"`,
  the shared `chain-hop` SOCKS outbound, and loses its `domain_resolver` (`ADR-0125`, `CD-03`,
  `CD-06`, `CD-08`). With no route every config is byte-for-byte what it was; `chain_golden.rs`
  proves the additions are the whole change.
- **Intent and fact are separate, and the session is not persisted.** `DesiredRuntime.chain`
  (intent), `AppliedRuntime.chain` (fact) and a secret-free `RuntimeSnapshot.chain` (`ADR-0124`,
  `CD-01`, `CD-02`). The `DesiredRuntime` field is `#[serde(skip)]`, so the session's port and
  password never reach `runtime_state.desired_json` and a restart starts with chain off (`S-K`); a
  round-trip test pins it.
- **A `chain-in` port is chosen from `20000…32767`** by a bind probe that skips the installation's
  AUX block and the ports the plan already owns, and a session password is 32 bytes of the
  OS-seeded CSPRNG in standard base64 (`CD-05`). `ChainRoute` keeps the password a `SecretString`, so
  no derived `Debug` can print it.
- **The coordinator consumes the route** and publishes `AppliedChain`/`ChainSnapshot`; `epoch` is
  incremented when the Primary slot that carries `chain-in` is (re)started (`CD-09`), and an applied
  chain is cleared when the Primary exits (`S-G`).
- **The control seam.** `AppService::set_chain` toggles intent through the existing `apply` path
  (`CD-16`) with the enable pre-flight, and `toggle_aux` refuses a **new** AUX while intent is on but
  no chain is applied (`CD-12`, `R2`). `neko_control::chain` is the pure policy over
  `chain_support`.
- New tests: `crates/neko-runtime/tests/chain_golden.rs`, the `neko_control::chain` pre-flight unit
  tests, and the domain/wire unit tests for the session, the route and the snapshot.
- Deferred to a later iteration: the `WGx` sidecar hop (`CD-04`), the sidecar spec-hash key
  (`CD-24`), `measured_via_chain` with migration `0019` (`CD-14`), and the API/TUI surface (PR B).

## Unreleased — iteration 44

### Fixes

- **A WARP sidecar whose specification changed is stopped, not abandoned.** `up_spec` removed the
  record of a live process when the spec no longer matched and let `RunningWarp`'s `Drop` run — which
  deliberately does not kill a child. The abandoned sidecar kept running and kept its port, and the
  sweep could not find it again because the drop removes the pid file with the rest. It now goes
  through the ordinary stop path, so a changed secret, decoy or endpoint replaces the process instead
  of leaking one.

### Chain gates (chain handbook §3.1) — run on the pinned engines

- **S-CFG, S1, S3 and S5 passed** against `sing-box 1.14.3` and `Xray 26.3.27`, each with a control
  that shows the run was not vacuous: S-CFG's decoder rejects a misspelled key, S1 checks both
  configs (key present and key removed), S3 checks the plain sidecar before the merged one, and S5's
  control leg proves the credentials and the route rule work before its subject leg shows the
  request fails. Results and the halves that remain `not-run` are in
  `docs/architecture/chain-spike-results-v1.md`.
- `tests/chain_live.rs` is the harness, and `just chain-spikes` / `just chain-check` run it. Both
  fail loudly when a pinned binary is missing rather than skipping the gate.

### Chain groundwork (no user-visible chain mode yet)

- `ErrorCode::ChainRequiresPrimary` and its `409 Conflict` mapping: the fail-closed refusal for an
  AUX or a measurement that needs an applied chain (`ADR-0130`). Nothing produces it yet.
- The chain session password is a secret by name, not by length: the redactor treats `password` and
  `pass` as secret keys, and `verify-static.py` refuses a `tracing` call that names a password
  (`ADR-0129`).
- `CHAIN_PORT_FIRST` / `CHAIN_PORT_LAST` (`20000…32767`) and `is_chain_port`, the one predicate that
  keeps `chain-in` out of the installation's AUX block (`ADR-0129`).
- `chain_hop_xray`, the Xray spelling of the hop, so a `chain-in` can serve both kinds of AUX.
- **One private-file helper instead of five.** `neko_platform::fs_private::{write_private,
  set_private_dir}` replaces the three `0600` writers and the three `0700` directory helpers that had
  grown in `warp/account.rs`, `warp/engine.rs`, `tester.rs` and `xray/mod.rs` (`CD-21`). The
  consolidation is not cosmetic: the `tester.rs` copy wrote the file first and set the mode
  afterwards, which is the window between "created" and "chmod" that the other copies were written to
  avoid. The shared helper sets the mode as part of the creation **and** re-applies it, so a file
  left behind by an older version with wider permissions is corrected too.
- `verify-static.py` gains two more chain invariants: the chain builders never write
  `domain_resolver` (`ADR-0131`), and no `tracing` call names a password. Both were shown to fail
  when a violation is planted.

### Not yet done

- **PR A and PR B are not implemented.** The chain session, the pre-flight in `neko-control`, the
  `chain-in`/`chain-hop` wiring in the compiler, the port reservation, migration `0019` and the
  whole TUI and API surface remain. The pieces above are groundwork: nothing calls them yet.
- The live halves of `S1` (zero `udp/53` queries) and `S3` (a curl through a real WGx AUX), and the
  gates that need a live peer or a lossy link (`S4`, `S8`, `S-R12`, `S6`, `S10`), are `not-run`.
- Why a WGx connect can take more than ten seconds before the TUN password prompt is not fixed: the
  sidecar's bring-up runs before the apply that asks for the password. A fix changes the order of
  authorisation and needs its own decision.

## Unreleased — iteration 43

### Fixes (chain handbook P0, release 0.2.0)

- **A WARP sidecar that exits while the plan uses it is restarted within seconds.** Before this, the
  process was checked only on the next connect, so a sidecar that died after hours of use left its
  node's traffic dead while the plan still showed as applied, and only restarting the application
  helped. An application supervisor now asks the WARP actor every two seconds which sidecars of the
  applied plan have exited and re-applies the plan once, with a 15-second cooldown per node
  (`ADR-0134`). It does not revive a runtime that has already failed.
- **Connecting a Primary no longer drops an AUX channel when the plan has no Primary** (`P0.1`). The
  old Primary was removed by position, so an AUX-only plan lost its first AUX. It is now removed by
  its role.
- **A WARP sidecar is reused only for the spec it was started from** (`P0.3`, `ADR-0128`). A changed
  secret, decoy or endpoint restarts the process. The port still does not take part in the identity.
- **The TUN bridge port no longer collides with an AUX channel** (`P0.2`, `ADR-0132`). For a block
  base in `2193…2208` the bridge moves to the first port above the block. Every other base keeps
  `2208`, so an ordinary configuration does not change.

### Chain groundwork (no user-visible chain mode yet)

- `ChainSupport`: one table that decides which AUX protocols may run through a chain, derived from the
  backend each node already requires (`ADR-0127`). Mu and Xray-required nodes are refused, Hysteria2
  and TUIC are warned, everything else is allowed.
- Pure builders for the chain's configuration fragments (`chain-in`, `chain-hop`, the removal of
  `domain_resolver`, and the `dialerProxy` merge that keeps the WireGuard `finalmask`).
- `verify-static.py` checks that the literal `2208` appears only in the port module and that the chain
  policy is defined once.

### Not yet done

- The chain session, its pre-flight, the API route and the TUI are not implemented. The live spikes
  `S-CFG`, `S1`, `S3`, `S5` have not been run (`docs/architecture/chain-spike-results-v1.md`).
- Why a WGx connect can take more than ten seconds before the TUN password prompt is not fixed: the
  sidecar's bring-up runs before the apply that asks for the password. A fix changes the order of
  authorisation and needs its own decision.

## Unreleased — iteration 42

- **A WARP node's sidecar is kept warm, and its last working variant is remembered** (task 1's cheap
  levers). Xray's WireGuard handshake is lazy — paid on the first packet, i.e. our probe — so the
  generated outbound now carries `keepAlive: 25` (seconds, **a number**: a string is a `uint32`
  unmarshal error on the pinned 26.3.27 and snake_case `keep_alive` is silently ignored, both
  measured with `xray run -test`). The actor also remembers, per node, the variant that last
  tunnelled and tries it first, so a bad first address draw no longer burns the probe budget on a
  switch-away-and-back; the memory is cleared when the whole table fails. The full sidecar pre-warm
  was studied and deferred: it needs a new API surface and cannot be measured without a live endpoint.
- **The DNS resolver control moved to `shift+h` and is renamed `DoH`.** It was `shift+z` beside
  `Zapret`, whose label `DoT/DoH` named the upstream transports rather than the subsystem. The
  maintainer asked for both changes for reachability and compactness; the handler (`input.rs`), the
  header button (`render.rs`), the binding registry (footer/help) and the CLI hint moved together.
- **Turning the resolver on now asks first.** `shift+h` opens a confirmation (`ModalState::DnsEnableConfirm`)
  naming the two preconditions — Docker plus the initialised extra-modules subsystem — and the one
  consequence that outlives the process: the system DNS setting the app writes is **not** removed if
  NekoTUI terminates unexpectedly, so it may have to be cleared or its old value restored by hand.
  Only `Enter` runs the unchanged enable transaction; `Esc` changes nothing. Disabling is not gated:
  it only puts the machine back.
- **A generated WARP node's name carries a four-character device code.** Every generated WireGuard row
  used to be `WARP (WireGuard)` and every MASQUE row `WARP (MASQUE)`, so several obtained configs were
  indistinguishable. The first four alphanumeric characters of the Cloudflare device id are appended —
  `WARP 8f3d (WireGuard)` — lowercased and stable; a `wg-quick` import with no device id keeps its
  plain name.
- **The `e` panel shows more for a WARP node** — interface addresses, MTU, `reserved`, a shortened peer
  key, the decoy recipe with its part count, and the advertised ports (WireGuard) or the HTTP/2 endpoint
  (MASQUE). Secrets (`private_key`, `access_token`) are still never displayed, and no other protocol's
  panel changed.
- **The `sing-box` pin moved to the current stable `1.14.3`** (`ADR-0123`), with fresh literal SHA-256
  per target; the bootstrap `sing-box`/`xray` review found `xray` already at `releases/latest`
  (`26.3.27`) and left it unchanged. The generated configs were checked against `1.14`'s only relevant
  removal (legacy DNS server formats) and need no rewrite. `ADR-0005` is amended; the pin half of
  `ADR-0061`'s decision 4 is superseded, its SIP003 conclusion untouched.
- **The WARP canonical share link remains not offered.** The maintainer asked for a portable
  `wireguard://` link so other clients could import the node. No standard `wireguard://` URI exists
  (the de-facto portable form is a `wg-quick` `.conf`), so per that instruction nothing was added:
  `canonical_uri` still answers `None` for `Wgx`/`Mu` and `y` copies nothing, which is `ADR-0037`'s
  "do not draw a capability that is not there".
- **`scripts/verify-static.py`** pins the renamed key and corrects a pre-existing guard drift the
  iteration surfaced: the README cold-start caveat says `2–4` configs while the guard asserted `2–3`.
  The guard now matches the README it checks.
- **The README is rewritten** — a new tagline, a subsystem table (`What blocks / How it looks / What
  cures it`), the cold-start caveat shortened from five steps to three, and every section retitled
  under `## 🧰 Подсистемы`. Because that rewrite dropped the old `## ☁️ Подсистема Cloudflare WARP`
  and `## 🛰️ …AdGuard Home` headings, the guard `the README explains WARP and its cold-start
  constraint` — which pinned those headings and their order — no longer describes the document; the
  maintainer asked for it to be removed rather than retargeted, so `verify-static.py` loses that one
  check (185 passed / 0 failed) while the other README pins stay.

## Unreleased — iteration 41

- **A runtime move is handed to the runtime instead of being awaited on the render thread**
  (`ADR-0121`). Reported: enabling a `WGx` node as an ordinary SOCKS Primary or AUX **freezes the
  whole interface on switching, roughly every other time**, while plain sing-box groups respond almost
  instantly. The render thread is a `spawn_blocking` thread whose own loop documents that it "holds no
  lock, no `await` and no privileged call while one is in flight" — and `perform_action` broke that for
  four keys, doing `rt.block_on(client.connect_primary(id))` (and `toggle_aux`/`toggle_lan`) inline.
  For a `WGx`/`Mu` node that call carries a sidecar prerequisite (`ADR-0117`): stopping the previous
  process under `STOP_GRACE` (2 s), waiting for the bind under `READY_TIMEOUT` (3 s) and proving the
  tunnel under `PROBE_TIMEOUT` (8 s), per variant, under a 40-second budget — with no input and no
  repaint for all of it. **Measured, so the fix is not a guess:** the only blocking *spawn* on that
  path (`xray version`) is 10-60 ms, so the wait is the tunnel coming up, not a syscall. The move is
  now a sixth deferred slot (`PendingConnect` + `ConnectIntent`, polled like the other five), and the
  notice distinguishes the two cases from `ProtocolKind`.
- **Nothing about the move itself changes** — the same call runs, in the same order, against the same
  state, and the backend still decides what replaces what and which port is released. Only *where the
  wait happens* moves. A failed connect still reaches `show_error` exactly as before, so the text a
  user sees does not depend on which side of the deferral it was produced on.
- **A refusal is now required, not merely polite** (`ADR-0121`). Deferring opens a window that did not
  exist — the move used to hold the render thread for its whole duration. Since a move ends by
  *replacing* the runtime snapshot, a second one issued before the first lands would be applied against
  the state the first is about to replace. `request_connect` self-refuses (one function, because three
  match arms reach it), and `refuse_while_switching` checks the slot too, so a plane flip cannot
  interleave with a connection change.
- **The `xray` engine binary is now cached like `usque`** (`ADR-0121`). `Actor::binary()` cached only
  the `Usque` branch; the `Xray` branch re-ran the resolver — a `canonicalize` and a blocking
  `xray version` spawn — on *every* `up_spec`, i.e. on every WireGuard connect. Both are resolved once,
  when the actor is built.
- **The WARP start-up sweep defers to a live runtime owner** (`ADR-0122`). Reported: the first connect
  after a restart (or with another process holding the same port) leaves **no internet even over
  SOCKS**, and switching to another WARP config fixes it. The sweep's test for "is this ours?" is a
  full `ProcessIdentity` match on a pid file, and a pid file cannot tell an orphan from the sidecar of
  a **live sibling** — a daemon, or the TUI this one started beside. Whoever starts a sidecar writes
  that record, so the second process to start matches the first one's and kills a working tunnel; the
  config that "fixes it" is simply one whose node the sweep did not recognise. Confirmed on the live
  tree: `run.pid` recorded a live sidecar while `runtime-owner.json` named the owning process. The
  sweep now reads the owner first (`live_owner_excluding`, one definition, now shared with
  `OwnerLock::acquire`), and **skips entirely** when a live owner holds the installation — including
  when the platform refuses to answer, because "the question was not answered" is not proof.
- **The sweep no longer runs on the caller's thread** (`ADR-0122`). `terminate` escalates with a
  *blocking* `std::thread::sleep(STOP_GRACE)` — up to two seconds per orphan — and it ran inline in
  `WarpEngineHandle::spawn`, which `AppService::new` awaits before the interface exists. `Actor::new`
  is now built inside the actor's task; no command is taken until it exists, so nothing races it.

## Unreleased — iteration 40

- **The TUN keeps every tunnel endpoint out of its own route** (`ADR-0120`). Reported: a WARP node
  works over the SOCKS port but **stops working when TUN is switched on** - the packets are visible
  in the TUN and the browser fails at DNS. Root cause: the sidecar speaks WireGuard/MASQUE over an
  ordinary UDP socket, and on macOS nothing binds that socket to the physical interface
  (`sockopt.interface` is Linux-only in Xray-core and the generated sidecar config sets no `sockopt`
  at all), so with `auto_route` up the transport enters the TUN; `process_path` then matches it and
  sends it `direct`, and **a re-originated tunnel session does not survive the round trip**. Measured
  with `scripts/diag-tun-warp-capture.sh`: with the endpoint captured, plain traffic and SOCKS 2080
  both time out (`captures = 1`, `matches = 2`, `direct = 1` - the rule is satisfied while the tunnel
  is dead); with the endpoint in `route_exclude_address`, both pass (`captures = 0`) and the route to
  the endpoint is the physical interface again.

- **The endpoint is the one thing that cannot be read off the plan's spec.** By the time the compiler
  sees a WARP node, `ADR-0117` has already replaced its spec with the bridged loopback SOCKS dial, so
  the endpoint is gone. `AppService::load_runtime_specs` now reads it off the **stored** spec before
  the bridge and returns it beside the specs (`LoadedRuntimeSpecs`); the compiler's input stays a pure
  function of what the caller passes.

- **`ServerSpec::warp_tunnel()` is a new accessor, and it is deliberately not `endpoint()`.** Every
  node answers `endpoint()`, and for an ordinary protocol that address is the remote server which is
  *supposed* to travel through the TUN - excluding it would silently un-capture exactly the traffic
  the user turned the TUN on for. Only `Wgx`/`Mu` answer `warp_tunnel()`.

- **A host-name endpoint is refused, not ignored.** `route_exclude_address` needs a static prefix, so
  a non-IP endpoint fails the plan instead of leaving the transport inside the TUN. `ADR-0102`
  already fixes an endpoint as `IP:port`.

- **`tun_config` takes `&TunExclusions { interfaces, endpoints }`** - one argument instead of two, and
  the fixed 27 LAN/reserved prefixes keep their original order so a plan with no WARP node renders
  byte-for-byte what it rendered before. Two new tests, both proven non-vacuous by mutation.

## Unreleased — iteration 39

- **WARP nodes are self-contained ordinary rows** (`ADR-0117`, superseding `ADR-0112/0113/0115/0116`).
  `ServerSpec::Wgx(WgWarpSpec)` / `Mu(MasqueWarpSpec)` carry the tunnel, the account (keys), the measured
  decoy and the source **inside `spec_json`** - the same rule a VLESS row follows with its uuid. No
  `profile_id`, no secrets files, no stored sidecar port. A row copied through `ConfigBackupV1` tunnels
  when it gets there.

- **The `a` modal writes the row directly**: registration/import turn the acquired secrets into a whole
  spec (`spec_from_secrets`) and `insert_warp_node` lands it in the WARP group as an ordinary insert.

- **The sidecar starts from the spec** (`UpSpec` actor command): the plan receives the bridged
  `synthetic_socks_spec` (the compiler itself refuses an unbridged node), and latency/speed measure the
  **tunnel**.

- **The fold**: an old installation's profiles migrate once at startup - secrets are read, written into
  the rows in place (ids and traffic counters survive), `warp_profiles` is dropped, the secrets files are
  deleted. Idempotent: the second run finds no table.

- **Removed**: the `warp_profiles`-writing contract machinery (`WarpRowRequest`/`ensure_row_for`/healing)
  and the catalogue CRUD tests that pinned it. The `W` catalogue stays removed (`ADR-0116`); TOS and the
  Cloudflare pipeline are unchanged.

- **The sidecar's SOCKS port is chosen by the operating system, per node** (`ADR-0118`). The reported
  `the WARP sidecar port 2096 is already in use` was never a busy port: it was *one* port for every node.
  `WARP_SLOTS`/`warp_port`/`warp_port_at`/`warp_range` are gone and the sidecar binds `127.0.0.1:0`,
  exactly as `RunningXray` does. The registry is keyed by node id and remembers the live port, so
  `up_spec` is idempotent; `retain(keep)` stops every sidecar outside the current plan, which is what
  releases the one a latency or speed test started.

- **One definition per credential type.** The runtime's `WarpAccount`/`WgAccount`/`WARP_PEER_PUBLIC_KEY`
  were field-for-field copies of `neko_domain`'s `MasqueAccount`/`WgAccount`/`WARP_PEER_PUBLIC_KEY`, kept
  only so the two layers could compile. They are deleted: the domain owns the vocabulary the node's
  `spec_json` embeds, the runtime re-uses it, and the two field-by-field bridges in
  `neko-control::warp::{secrets_from_spec, spec_from_secrets}` became moves. The unused
  `WarpSecretsFile`/`WgMaterialFile` pair in the domain went the same way. `verify-static.py`'s account
  guard now asserts the wire format where the type lives **and** that no second definition exists.

- **The WARP group's label is backfilled, and the duplicate group the fold created is merged**
  (`ADR-0119`, migration `0018`). `0017` added `groups.warp_label` defaulting to `0` and nothing
  backfilled it, so on a database older than the column the previous model's `WARP` group — created
  **by name**, holding the nodes — stayed unlabelled, and the fold, which looks the group up *by label*,
  created an empty `WARP` beside it. The user saw two groups: an empty one pinned to the front of the
  walk and the one with the servers at its old position. `0018` labels it, or moves the nodes onto the
  labelled group and drops the duplicate — move before delete, because `servers.group_id` is
  `ON DELETE CASCADE`.


## Unreleased — iteration 38

- **The obsolete `W` catalogue window is removed, not hidden** (`ADR-0116`, fifth pass). `Action::WarpWindow`,
  the `ModalState::Warp`/`WarpRemoveConfirm` variants, their render arms, key handlers and the profile body
  are deleted; `WARP_BINDINGS` is one `w` binding. The catalogue was the tail of the pre-pivot model: its own
  profile list, cursor and delete path contradicted «one profile — one ordinary row» (`ADR-0112`), and its
  ports (`2096+`) held nodes deleted from the main list. The one WARP-specific surface that remains is the
  managed `a` modal in the group labelled `warp`, which publishes ordinary `WGx`/`Mu` rows.
- **The sidecar lifecycle no longer destroys a live owner's files.** `RunningWarp::start` reserves the port
  **before** writing config/pid/log, returns `PortBusy` **without** sweeping on bind conflict, and records
  the **spawned child's** identity (`ProcessIdentity::inspect(child_pid)`) in `run.pid` — the previous build
  persisted the parent's PID, so an orphan sweep could not recognize the real listener and the reported
  «port 2100 is already in use» on `shift+3` (target 2083) came with the live owner's files erased. When the
  platform cannot report a process identity, a minimal record (pid, empty `start_id`) is written rather than
  failing the start: the port reservation is the primary guard, and an empty `start_id` makes the sweep treat
  the pid as gone rather than matching a recycled one.

- **The WARP view is an ordinary group** (`ADR-0110`–`ADR-0113`), not a second server table. `w` only
  hides/reveals the ordinary group; `a` is the managed tunnel-creation entry point, and paste into this
  group is refused. `Enter`, `+`, `shift+<n>`, `l`/`s`, columns, and row actions otherwise use the ordinary
  server paths. The former second key map, profile cursor as a table cursor, and special tester were
  removed.

- **A WARP node is the tunnel, not its sidecar** (`ADR-0113`, correcting the second pass). `WGx` and `Mu`
  are ordinary protocol kinds; `WarpNodeSpec` carries both the tunnel endpoint (shown/tested) and the
  loopback sidecar endpoint (dialled by the compiled plan). This fixes the old `SOCKS 127.0.0.1` display,
  loopback latency and failed speed tests. The sidecar is started from the node spec on ordinary connect,
  AUX and tester paths; no group-specific port guessing or WARP tester was added.

- **Multiple WARP profile nodes are represented as ordinary server rows** (`ADR-0112`): migration 0016
  adds per-profile row/slot references, the WARP port block has sixteen derived slots, and the sidecar
  actor tracks profiles independently. `WARP` is pinned first among stored groups (after virtual Zapret),
  including when the sort is `Original`.

- **Upgrades heal rows written by the second pass** (`ADR-0115`). The `warp:sidecar:<profile_id>` namespace
  belongs exclusively to this subsystem, so an old `Socks` spec or unreadable spec under that key is stale
  product data, not a user row to preserve. `find_row` returns an optional parsed spec and the existing
  repair path updates the row in place, keeping its id and counters. No schema migration was needed for
  this repair.

- **A newly-created node is visible without switching groups.** `warp_ensure` and `warp_ensure_rows` now
  reload the WARP catalogue and emit the normal `CatalogInvalidated` event after writing the row. This is
  intentionally not done in the per-connect sidecar prerequisite.

- **Pinned AUX keys now survive terminal differences and active slots.** `shift+1` can arrive as `!` or as
  digit `1` with SHIFT; both encodings map to the same action before the ordinary sort-digit handler. When
  replacing a port already held by the applied runtime plan, the controller does not ask the container
  subsystem to identify its own SOCKS listener. Zapret-exit displacement and the running-probe refusal
  remain intact.

- **The group counter uses one walk** (`ADR-0114`): the group bar, `[`/`]` and the `G` modal agree on the
  virtual Zapret entry plus the sorted stored groups. With the tier up the example is `Zapret 1/94`,
  `WARP 2/94`, `Default 3/94`; with it down, `WARP 1/93`. The WARP/CDN README section before AdGuard Home
  documents the cold-start limitation and the recommended 2–3 imported/generated profiles.

- **The blocker above is lifted: several WARP nodes can be live at once** (`ADR-0112`). The per-profile
  pivot was executed as a unit — migration `0016` (`warp_profiles.server_id`, `sidecar_slot`), the
  `WARP_SLOTS`/`warp_port_at` block, `ensure_rows()` per profile, and a per-profile engine set — and the
  group is now drawn by `server_table` with no second table of its own. The three differences that remain
  are the ones the maintainer listed: `a` opens the tunnel modal, a paste into the group is refused, and
  `w` hides it from the walk.

  - **The group survives a restart and is pinned to the front of the walk** (`ADR-0113`): it sits beside
    the virtual `Zapret` entry and ahead of `Default`, extracted before the sort is consulted, so no sort
    can move it.

- **The node *is* the tunnel, and the group stayed dumb** (`ADR-0113`, amending `ADR-0112`). The second
  pass published the **sidecar** as if it were the node, so the `proto` column read `SOCKS`, the `address`
  column showed `127.0.0.1`, the tester measured the loopback hop in 1 ms and the speed test never ran.
  `ServerSpec::{Wgx, Mu}(WarpNodeSpec)` carries two addresses: `tunnel` (what `endpoint()` answers and
  what the user reads) and `sidecar` (the loopback address the plan dials). Both badges are ordinary
  `ProtocolKind` values and are **not** gated by the `warp` feature — the *view* of a node is general,
  only the subsystem is gated.

  - **No WARP tester, no port guessing.** `l`/`s` are the ordinary testers; the one thing a `WGx`/`Mu`
    node needs before them is `ensure_sidecar_for(&spec)`, and that is a property of the **node**, not of
    the group — the tester does not know which group the row is in.
  - **The row is written in one place.** `WarpRowRequest { profile_id, profile_name, transport, tunnel,
    sidecar_port }` is the modal→store contract; `neko-store::warp_node_spec` is its only writer and
    `matches_contract` its only comparison (name, variant, `profile_id`, loopback sidecar port, tunnel).
    The `sidecar` port is **derived** from the slot, never stored and never parsed out of a name.

- **An upgraded installation no longer gets a modal** (`ADR-0115`, amending `ADR-0113`). `w` answered
  «SQLite operation failed / Conversion error from type Text at index: 0, a WARP row is not a WARP node»
  on machines whose rows the **second pass** had written: `warp:sidecar:<profile_id>` is this subsystem's
  own key, so nothing a user did can put a foreign row there — the row was stale, not someone else's.
  `find_row` now returns `Option<ServerSpec>` and the existing repair path heals it in place, keeping the
  id, the traffic counters and the row's place in the group. No migration: the schema already carried it.

- **A tunnel added by `a` shows up without switching groups.** The service's catalogue is a **cache** and
  `AppService::catalog` refills it only when the active group changes, so `reload_current()` — which the
  TUI did call — read the snapshot taken before the row existed. `warp_ensure`/`warp_ensure_rows` now call
  `reload_catalog(…, CatalogReason::Mutation)` for the `WARP` group, which is the same contract every
  other mutation uses and which also emits `CatalogInvalidated`, so a remote client is told too.
  Deliberately **not** on `ensure_sidecar_for`: that runs per row on `L`/`S`.

- **`shift+<n>` works across terminal encodings and on runtime-owned slots.** Crossterm terminals may
  send punctuation (`!`…`(`) or the digit plus a SHIFT modifier. Both forms now map to the same pinned-AUX
  action instead of falling through to sort or being ignored. When the target is already bound by the
  applied runtime, the controller recognizes its owner from the runtime snapshot and replaces it without
  asking the container subsystem. Other busy ports still use the Zapret-exit lookup; a running probe
  still refuses displacement (`ADR-0047`).

- **The group counter numbers one walk** (`ADR-0114`, amending `ADR-0036`). The bar read `1/93` on the
  `WARP` group while `[` from it lands on `Zapret` first: the numerator counted stored groups and the
  denominator did too, while `[`/`]` and the `G` modal walk the stored groups **plus** the virtual entry.
  The bar now reads `zapret 1/94 · warp 2/94 · default 3/94`, and `warp 1/93 · default 2/93` with the tier
  down — one sequence, three readers. The virtual entry's own bar went from `Z/{groups.len()}` (a number
  that appears in no walk) to `Z 1/{group_count()}`.

- **The README documents the Cloudflare WARP subsystem**, in the shape the maintainer asked for: what it
  is (infrastructure of a large CDN provider, obtained configs living as ordinary servers), a table of the
  keys, and — as the section's note — that it is **not a cold start**: the addresses used to obtain
  tunnels are themselves blocked, so one working config from elsewhere plus TUN is what obtains the first
  two or three, and more than that has no point.

## Unreleased — iteration 37

- **The `WARP` group survives a restart, and `w` toggles it** (`ADR-0106`, amending `ADR-0104` decision 2).
  The maintainer reported that the group's enable state was lost after a restart, and — in the same report —
  that enabling or disabling it left no notice in the footer. The second complaint is what found the first
  defect's second half: `Action::WarpGroup` toggled `!state.warp_view` rather than the presence, so from the
  state `]` leaves behind (group in the bar, cursor on a real group) `w` *re-opened the table* instead of
  putting the group away, and no notice about a state change appeared because no state change happened.

  - **Presence is derived: `!warp_group_hidden && !warp.profiles.is_empty()`.** The group is a view over the
    catalogue, so it is there when there is something to show, and the session's own hide is the new gated
    field `warp_group_hidden`. Nothing is persisted for this and nothing needs to be: the group comes back
    after a restart **because it has profiles**, which is the fix by the right reason rather than by saving a
    bit. `warp_group_shown` stays a `cfg`-free `bool`, because four navigation functions read it.
  - **The catalogue is read once before the first frame**, beside the raw tier's own startup read. A presence
    derived from the catalogue is absent until the catalogue arrives, and a group that appears only after the
    user presses a key is the reported defect with a shorter fuse. After that the backend's own events and the
    keypress reads keep it current — nothing polls.
  - **The notice has three answers, not two.** "Asked for" and "there" are different facts: a fresh install
    with no profiles presses `w` and gets "no WARP profiles yet · a adds one — the group appears with its
    first profile" rather than "shown" over an empty bar. `set_warp_view` now sets the notice **before** its
    early return, which used to sit above it and was the one path with no message at all.
  - **Regression tests:** `the_toggle_moves_the_presence_even_when_the_view_is_already_closed` fails against
    the `!state.warp_view` line it replaces, and
    `a_catalogue_is_what_puts_the_entry_in_the_order` asserts the order inverses hold for a group that arrived
    by derivation rather than by a test writing the field.

- **Connecting to WARP no longer freezes the interface** (the maintainer: «зависло на минуту весь интерфейс
  намертво»). The cause was measured rather than guessed: `warp_profile_connect` awaited `warp_toggle` on the
  render thread, and `toggle → WarpControl::up` sweeps the attempt table under a 40-second budget with an
  8-second probe timeout. The connect sequence and the variant sweep now run as pending work, like the plane
  transitions and the import fetch before them.

  - `WarpIntent` / `PendingWarp` / `WarpOutcome` / `WarpMessage`, `request_warp`, `run_warp_intent`,
    `apply_pending_warp`, a slot in `PendingWork`, and polling in the main loop. The refusal that guards a
    second press is `PendingWork::warp_in_flight`, which is `cfg`-free so that `refuse_while_switching` can
    check the WARP half as well as the plane half — the two race the same Primary.
  - **The result lands in one place.** `apply_pending_warp` is the only writer, so the header marker, the
    table's rows and the footer's flash cannot disagree about what happened. Every refusal carries the
    snapshot it left behind: a refusal after `profile_use` succeeded leaves the chosen profile moved, and a
    refusal from the up leg leaves the sidecar running with the Primary moved (§22.16).
  - `warp_aux_toggle` stays on the render thread, deliberately: it is **one** call with no sweep behind it —
    the same `toggle_aux` the server list's `+` makes — and moving only the WARP half would make the two AUX
    keys behave differently for no reason a user could observe. It does take the in-flight refusal.

- **A WireGuard sweep draws from the endpoint pool, and is bounded** (`ADR-0108`). The sweep was the profile's
  own address × every port the registration advertised, which is fifty attempts for the account that
  advertised the whole pool — a sweep that cannot finish inside the budget and therefore spends all of it on
  one address.

  - `MAX_ATTEMPTS = 4`, and the number is arithmetic: `UP_BUDGET` 40 s ÷ `PROBE_TIMEOUT` 8 s is five attempts
    wide. Measured on this network with this project's own renderer and the bundled `xray`: a single attempt
    succeeds about two times in three, a pool address about nine times in ten. One own-address attempt plus
    three pool draws fails about 3 × 10⁻⁴ of the time.
  - The rule is the **reference generator's** (`endpoint-pool.ts`): a prefix, a random fourth octet, and now
    an independently random port (`pool_endpoint_port`). The registration's own address leads once, on `2408`
    when the device advertises it — the port every successful measurement used, where `500` and `854`
    produced 0 of 1 each.
  - **Found by the tests:** reordering alone stopped working. Once the table is mostly random draws, a
    remembered `wg:addr:port` is almost never in it, so `warp_state.preferred_variant`/`last_ok_variant` —
    "try what worked last time, first" — was being silently forgotten. `promote_remembered` inserts it and
    truncates back to `MAX_ATTEMPTS`; it refuses a non-WireGuard label and a label whose address is a name.
  - **Measured, not assumed:** WARP through WireGuard + Xray **does** work here (`162.159.192.3:2408` 2/3,
    `162.159.192.6:4500` 2/3, pool addresses 9/10), so the previous "WARP does not work on this network"
    verdict was a MASQUE-only verdict. MASQUE was re-measured and is still dead (`h3`/`h2` both `Unreachable`
    after 8002 ms), which is why `WGx` is the badge that matters.

- **The add modal is a cursor list, and the terms are no longer a checkbox** (`ADR-0109`, `ADR-0107`). The
  maintainer: «Очень неудобно выбирать в модальном окне … навигацию между пунктами делать — надо более удобное
  с курсором списка сделать как в списке серверов» and «принять tos тут неуместна и неудобна».

  - Four rows — `Source`, `Transport`, `Path`, `Create` — with a `>` marker on the cursor's row. `Up`/`Down`
    move the cursor, `Left`/`Right`/`Space` change the value **on the row the cursor is on**, `Enter`
    activates the row. `Tab`/`Shift+Tab` are kept as the second way, because they are what the old modal
    taught and nothing about a cursor list makes them wrong.
  - **The last row is the action**, which is what makes plain `Enter` safe: the old modal had to refuse it
    because it could not say *which* thing `Enter` would do, and a row that reads "Create — obtain the profile
    now" can. `Ctrl+Enter`/`F2` still creates from any row.
  - The row logic is extracted into a pure `warp_add_row_key`, so the new navigation is testable without a
    backend — `app::warp_add_row_tests` asserts every action the old modal had beside the new ones.
  - **The checkbox is gone**; one line under the rows states that creating a profile registers a new device
    and accepts Cloudflare's terms, and importing registers nothing. The backend gate is unchanged and the
    generate action passes `accept_tos: true`, because the press *is* the acceptance — §11.4 is about
    defaults, and a client that opened with the flag already set would be accepting on the user's behalf.
  - **The create is deferred too**, so the "obtaining a config…" notice the maintainer asked for is possible
    at all: a notice drawn while the render thread is blocked in the registration request would appear after
    it, which is a report rather than a notice. A refusal reopens the modal with the fields intact and the
    cursor on the row that failed.

- **Notices on every WARP transition, with a severity** (§4 R1). Requesting a config is a `Neutral` notice
  **before** the work; a landed connect/sweep/AUX is `Success`; a refusal is `Error` rather than a grey hint.
  The AUX flash reads its direction off the runtime that just landed, because the key is a toggle and "on AUX
  slot 3" after a press that took the row **off** slot 3 would be the same class of lie as a stop reported as
  a start.

- **The profile table takes an ordinary node group's shape** (§4 R6). Columns `""`, `c`, `#`, `proto`,
  `address`, `name`, `test result` — the server table's columns and its header names. `proto` is the new
  `WGx` badge, in the new `theme::BROWN`, for WireGuard through the Xray sidecar; the other three combinations
  are muted, because `WGx` is the one this project measured as working. `test result` is the domain's own
  verdict plus the variant that produced it — in this subsystem the question is not "how fast" but "which path
  worked".

  - **Two of the server table's nine columns are deliberately absent**, and this is the one place the two
    tables differ: `s` marks the row `Enter` will connect to, and in this view `Enter` acts on the **cursor**,
    which is the first column already; `traffic` is per-server accounting a WARP profile has no counterpart
    for. A column blank in every row is a hole, and drawing nine to look symmetric would be claiming a
    symmetry that is not there (`ADR-0037`).

- **A test that had stopped running was found while gating, and is running again.** `cargo clippy`'s
  `dead_code` lint surfaced `warp::profile::tests::a_host_name_endpoint_is_refused_rather_than_resolved`:
  an earlier edit of this iteration had absorbed its `#[test]` attribute into the end of its doc comment, so
  the function existed, read as a test, and never ran. A `#[test]` function counts as used and a bare one does
  not, which is why only the lint could see it. Restored and passing, including its `"6 of 6"` assertion — the
  measurement `ADR-0108` cites. The same A/B run also closed 13 `doc_markdown` findings in this iteration's new
  doc comments and two pairs of identical `match` arms, which is what takes the clippy A/B from **+15 against
  `HEAD`** to **−2**.

- **Measured, recorded, not fixed:** `neko-tui` does not build with `--no-default-features`
  (`Event::WarpStateChanged` is uncovered), and it does not build that way at `HEAD` either — the `neko-tui`
  `warp` feature and `neko-domain`'s are not the same switch, and feature unification keeps the domain's on.
  Confirmed by A/B through `git stash`. Also known and unchanged: the four `warp::engine` tests fail in a
  sandbox that refuses `/bin/ps`.

- **No new crate, no new dependency, no new migration.** Secrets stay `0600` files (§22.11–22.13). Four ADRs:
  `0106` (presence derived), `0107` (terms by action), `0108` (bounded pool sweep), `0109` (cursor list).

## Unreleased — iteration 36

- **The WARP catalogue is reachable from the interface, and the `w` key changed meaning** (`ADR-0104`,
  amending `ADR-0100`). Iteration 35 built the profiles but left them visible only to
  `nekotui warp profile …`; the maintainer asked for the dedicated virtual group «по аналогии с zapret
  группой», for «получение туннеля» and «подключение к туннелю» to be two separate actions, and — in as
  many words — for `w` to stop being the channel's on/off switch and become «показать/включить группу».

  - **`w` reveals the group; `Enter` carries the emergency channel.** The key is the same and the subject
    changed, which is why this is an amendment to `ADR-0100` rather than a new key outside §14.1. Inside
    the group `Enter` **keeps** the meaning it has on a server row — "connect this" — because a WARP
    profile can be the Primary, which is the whole point of the group and the one fact that distinguishes
    it from the `Zapret` view, where `Enter` had to be refused (`ADR-0042` decision 1). The §7.3 algorithm
    is untouched: `WarpService::toggle` still reads the phase, writes the previous Primary ahead of the
    switch, and returns the Primary before stopping the sidecar (§22.16).

  - **The group is revealed, not unconditional.** `ADR-0100` decision 1 said "present unconditionally";
    presence is now the TUI-local `warp_group_shown`, set by `w` and cleared by the second `w`. The order
    stays derived — `[Zapret?, Warp?] + groups`, each entry present only when its own predicate says so —
    so `group_ref_at` and `group_ref_position` remain inverses, and the WARP entry sits **second** so a
    plane that stops shifts it by one rather than making it jump a place.

  - **`a` opens one add modal with a note at the top.** Cloudflare's registration endpoint is blocked by
    many providers — the reason `--via` exists on the CLI — so the modal says so, and names the two things
    that make it work (an egress that reaches `api.devices.cloudflare.com`, and TUN), *before* the fields,
    because it is the answer to the question the user is about to have. Then: source (generate here, or
    import a `wg-quick`/`AmneziaWG` `.conf`), transport, path, and a **terms checkbox that starts
    unticked**. `Ctrl+Enter`/`F2` creates; plain `Enter` moves between the four fields.

  - **The terms gate is one function, in `AppService`.** `warp_profile_add_generated` takes `accept_tos`
    and refuses with `WarpTosRequired` before anything leaves the machine (§11.4). The HTTP handler carries
    the flag rather than re-judging it, so there is one rule to keep in step — and the one that drifted
    would be the one that let a request out. Importing a `.conf` registers nothing and has no terms to
    accept, so `accept_tos` is on the generate arm of `WarpProfileAddRequest` only.

  - **Obtaining does not connect.** A profile added through the modal is placed under the cursor and is
    **not** made active: connecting is `Enter` on the row. Auto-activating would replace whichever profile
    was already chosen — a decision the user did not make.

  - **Routing by active group.** Inside the view `a`/`i`/`d`/`t`/`Enter`/`+`/`shift+<n>` act on the
    profile; `e`/`l`/`s`/`u`/`x` genuinely act on a server row and are refused out loud, as in the
    `Zapret` view. `t` sweeps the **active** profile only — iteration 35's contract — and says so rather
    than testing the wrong one. `d` gains a confirmation, because a secrets file goes with the row and
    adding the profile back registers a **new** key.

  - **New surface:** five `AppService` profile methods, five HTTP routes (`GET`/`POST
    /v1/warp/profiles`, `DELETE /v1/warp/profiles/{id}`, `POST …/{id}/use`, `POST …/{id}/test`), the
    matching `Client` methods, `GroupRef::Warp`, `warp_group_shown`/`warp_view`/`warp_cursor`/
    `warp_viewport_start`, `reconcile_warp_cursor`, the profile table with its own widths and verdict
    colours, the group-bar text and header counter, and two gated modal variants. No new crate, no new
    dependency, no new migration; secrets stay `0600` files.

  - **A defect found while gating, from iteration 35, fixed:** `crates/neko-runtime/src/warp/profile_store.rs`
    spelled the store crate's name in a doc-comment link, which failed the `§22.14` static guard ("no file
    in the WARP runtime reaches for the store or the control layer"). The code boundary was always
    correct — it was prose — and the cheap fix for a false positive is to weaken the guard, which is the
    wrong trade, so the sentence was rewritten instead. The guard is now green.

  - **Also fixed, same guard run:** the `w`-binding text the verifier pinned was repointed from
    `Action::WarpToggle` to `Action::WarpGroup`, and the check grew the profile routes it should always
    have covered. `scripts/verify-static.py` goes from 171 passed / 3 failed at `HEAD` to
    **174 passed / 1 failed**, the remaining failure being the known environmental `dist/` one.

- **The WARP subsystem is now ON by default** (`ADR-0105`, discharging `ADR-0084`'s own removal
  criterion 1). The interface `ADR-0104` built was unreachable in every build the product is actually
  made from: `just dev`, `just run-package`, `just package` and `cargo run -p nekotui` all produced a
  binary with no `w` key, no `header` button and no group, because the `warp` feature was declared and
  forwarded correctly and then switched on by **no build path at all**. The only two recipes that passed
  `--features warp` were the two recipes that existed to test it. `ADR-0084`'s consequence had claimed
  the flag protected against a half-build; in practice nothing remembered it, so it guaranteed a
  *complete* absence instead.

  - **The switch moved into the manifests, not into the recipes.** `default = []` → `default = ["warp"]`
    in the eight manifests that carry the feature (`crates/neko-{domain,store,runtime,control,api,tui}`,
    `bins/nekotui`, `bins/nekotuid`). No build script changed, so the product's surface can no longer
    depend on which entry point was used. Measured: a bare `cargo test -p neko-tui` lists **147** tests
    where the feature-off build listed 125, 22 of them the subsystem's own.

  - **Turning it off is a one-line edit, and the instruction is in the manifest.** Each of the eight
    carries the same comment immediately above the line, naming the other seven and the exact
    replacement. `scripts/verify-static.py` asserts all eight together — a partial flip fails a check
    instead of shipping a subsystem that is on in the daemon and off in the TUI — and asserts that the
    instruction text is present, because a switch whose instruction lives only in an ADR is a switch
    nobody finds.

  - **`ADR-0084`'s archive consequence is resolved as a side effect.** A release used to ship
    `bin/usque` — an engine nothing in that binary could start. The default build can now start it, with
    no change to the packaging layout.

  - **The two test recipes keep `--features warp` deliberately.** With the default on the flag is a
    no-op; if the default is ever flipped back it is the difference between testing the subsystem and
    reporting success after running zero tests. `ADR-0084`'s criterion 1 had anticipated that they would
    lose the flag; `ADR-0105` records why they did not.

  - **Unchanged, and what makes the switch a real off:** every module, route, key and row stays
    `#[cfg(feature = "warp")]`-gated, `ports::warp_port`/`MAX_BASE_PORT` and migration `0012` stay
    unconditional, and `p256`/`x25519-dalek` stay behind `dep:`. `W-5` — the three-platform acceptance —
    is still not run, and §22.26 still applies: what is accepted here is that a release ships a key
    whose usefulness is network-dependent.

- **Still outstanding:** the opt-in `sing-box-extended` engine (`ADR-0103`, deferred, unchanged).

## Unreleased — iteration 35

- **WARP is alive again, over WireGuard through the already-bundled Xray** (`ADR-0099`, `ADR-0101`,
  `ADR-0102`). The maintainer reported that we had «блоуируется провайдером dpi туннель, не верно
  устаналиваем» and that the WARP configs «вообще работают на нашей сети и просто мы не так используем».
  WG-0 measured both halves of that: the MASQUE path (`usque`) does not tunnel on the target network,
  while Xray 26.3.27 with a WireGuard outbound and `streamSettings.finalmask.udp[noise]` reaches
  `warp=on` in 8 of 8 and 6 of 6 attempts — but **only** with the decoy recipe (0 of 8 without it, at a
  hard 10 s hang), and only with `noKernelTun: true` (the product's own Xray owns routing table 10230).
  `finalmask.packet` is base64, not the hex the handbook shows.

  - **Two axes that were conflated are now separate.** A profile's **transport** (`WireGuard`/`Masque`) is
    fixed by its Cloudflare registration; its **engine** is derived from the transport
    (`WireGuard → xray`, `Masque → usque`), never stored independently, so a profile whose engine cannot
    speak its transport is unrepresentable (`ADR-0099`). `WarpSecrets::{Masque, WireGuard}` is what a
    renderer materialises, and `WarpEngineContext` resolves both binaries.

  - **A WireGuard registration keeps its own X25519 key** (`ADR-0101`). Unlike the MASQUE device — where
    `ADR-0078` could substitute random bytes because the key was never used as a scalar — a WireGuard
    device's key **is** the scalar, so `register_wg` generates a real `StaticSecret` (new dependency
    `x25519-dalek`, gated with the subsystem), sends its public half, and stores the private half. It also
    parses the measured root-shaped answer: `config.interface.addresses` is an object, `endpoint.v4`
    carries a placeholder port of `0`, the real ports are in `endpoint.ports`, and `endpoint.host`
    (`engage.cloudflareclient.com`) is read only to be reported as replaced.

  - **The catalogue is a real thing** (`ADR-0100`): `warp_profiles` (migration `0015`), one `0600` secrets
    file per profile at `<data_dir>/warp/profiles/<id>.json`, a `GroupRef::Warp` virtual group (like
    `Zapret`), a hidden `GroupKind::Warp` partition for the one loopback SOCKS row, and a lazy, idempotent
    materialisation of the legacy `account.json` into a `WARP (MASQUE)` profile. `nekotui warp profile`
    (`add`, `import`, `list`, `use`, `remove`, `test`) manages it locally; a `wg-quick`/`AmneziaWG` `.conf`
    imports as a
    WARP profile (peer-key classification, refusal otherwise), and an import with no decoy gets the
    built-in QUIC recipe so it can actually tunnel. No profile secret reaches SQLite, a backup, an export,
    an event or an API response.

  - **`noKernelTun` is mandatory and the endpoint is a literal.** The renderer refuses a host name before a
    process exists, and the pid file is per role, so the WARP Xray is distinguishable from the product's
    own by pid rather than by process name (`ADR-0102`, `ADR-0088`).

  - **Still outstanding — the TUI Warp virtual group and its top button** (a `warp` button next to
    `zapret`, with `w`, that reveals a second virtual group at the start of the group list like `Zapret`),
    the `AppService`/`Client` profile surface it needs, the HTTP `/v1/warp/profiles*` routes, and the
    opt-in `sing-box-extended` engine (`ADR-0103`, deferred). This is a dedicated-iteration-sized change
    and is deliberately left whole; see `docs/iteration_reports/nekotui-rs-iteration-35-report.md` §6/§8.

## Unreleased — iteration 34

- **The sweep never stops on a strategy, a refusal is a verdict with the engine's own reason, and a
  strategy that takes the controls down with it is reported as such** (`ADR-0094`, `ADR-0095`,
  `ADR-0096`). The maintainer reported three shapes of the same complaint — some strategies «пишет error
  но восстаналивается», some «совсем не верно работает — останавливая тестер не позволяя перейти к
  иным, и даже не написано error», and some at «доступность 0 … особенно для zapret2» — and asked for
  measurements rather than a guess: «проверить врено ли активируем, произвести замеры через контейнеры
  с такими конфигами, понять в чем л дело, чт оименно как и почему блокируется и починить».

  - **The measurement, class 3 (0 availability).** One port, one image, one instant, four strategies, the
    same nine probes. The machine's own path is censored: every Discord and YouTube endpoint times out
    while `www.google.com` answers `200` in 0.25 s and `www.cloudflare.com` in 1.33 s — so the two
    controls `MVP_TARGETS` already declares are real, and `1:general ALT12` proves the exit machinery
    works end to end at **9 of 9** through a container. `2:general ALT4` reaches 8 of 9. `2:general
    ALT11` and `2:general ALT7` reach **0 of 9** — including both controls. Their activation is correct:
    `rule.nft` installed, the engine bound to queue 200, and `verify-z2-apply.py` reports 21/21 exported
    with 203 profiles token-identical. The mechanism is in the preset: their last TCP profile's **only**
    filter is `--ipset-exclude=ipset-exclude.txt`, so it claims Google and Cloudflare too, and its
    `fake:blob=tls_max:…:tcp_ts=-600000` recipe is fatal to unblocked traffic. **`0/9` meant "breaks
    everything", not "unblocks nothing"** — which is why the verdict vocabulary needed a word for it.

  - **`TestOutcome::Harmful`, and the reference that makes it measurable.** A run that reaches nothing
    is `Error` (ADR-0092); a run that cuts every endpoint *and* whose own controls answer on the direct
    path is `Harmful` — a statement about the strategy, not about the machine. The claim needs a
    baseline, so the tester now probes the two control endpoints **directly** before the exit is
    started, and `nekotui zapret test` prints those lines under a `baseline` header so the claim can be
    checked rather than taken on faith. `harmful` has no degree: the sweep's summary counts it apart
    from `partial`.

  - **A container that started and stopped is not an exit that is up.** The nine `error` rows in the
    production catalogue all had the same shape: `exit up` reports success, `exit status` lists an exit,
    and all nine probes return `000` in ~0.3 ms — a connection refused by a port with nothing behind it.
    The container was `exited 1` about **1.1 s** after `docker run -d` returned (measured 6/6 on
    `1:original_bolvan_v2_badsum_3 [bolvan]`, polling exactly as the product does). `Carrier::run` now
    confirms the container is still `running` before it returns an `ExitStarted`, tearing it down and
    reporting a refusal otherwise. The code is `ZapretIncompatibleField`, which `is_strategy_fault`
    reads as "this is the strategy's property, not the machine's", so the sweep records `unusable` and
    walks past instead of stopping.

  - **The reason was on the container's stderr, and the reader only looked at stdout.** `docker logs`
    demuxes the container's two streams onto the CLI's *own* two, and `Carrier::logs` returned the CLI's
    stdout — so it never saw a single line the container wrote to stderr. By the engines' own logging
    contract that is where every error goes (`nfq/nfqws.c` and `nfq2/params.c`: `DLOG_FILE(syslog_priority
    == LOG_ERR ? stderr : stdout, …)`). Measured end-to-end: **0 of 5** runs carried the engine's reason
    before, **5 of 5** after. `Carrier::logs` now returns an `ExitLog { stdout, stderr }` and
    `engine_last_words` reports the engine's errors first, falling back to its routine output only when
    it said nothing on stderr. All nine rows now name their cause, deterministically, 2 of 2 each: seven
    at `could not mod tls`, two at `could not read bin/tls_clienthello_N.bin`.

  - **One of those causes was ours: the engine's working directory was read-only.**
    `--hostlist-auto=autohostlist.txt` is a discovery cache the engine **creates and appends to** in its
    working directory — upstream runs the engine from the zapret directory, which is writable. The exit
    mounted it read-only, so `1:YTDisBystro_34_2 [zapretgui]` and `_34_4` died with `cannot create
    autohostlist.txt` while the rule installed and the queue bound. The working directory is now the one
    mount that is writable; it is derived state (`exit::reset` removes the whole bundle before every
    export, and the assets are re-materialised from the content-addressed store, which is never mounted),
    so nothing the engine writes there can outlive an activation or reach a file the product owns.
    `Carrier::exit_argv` was extracted from `run` so the mount modes are testable — it had been inline
    for as long as it existed and no test could see any of it.

  - **A profile label is now a canonical slug, so no upstream name can take the transport down.**
    `2:general ALT9 1.9.4 [flowseal]` compiles to a command line carrying `--name=Все сайты (айпи)` —
    ZapretGUI's own prose. The entrypoint read `argv.txt` with `$(cat …)`, which word-splits and then
    pathname-expands, so the label arrived as three arguments; `exit::write` compensated by refusing the
    strategy, which aborted the sweep and left the row at `unknown` rather than `error`. The entrypoint
    now reads the file as lines (`IFS= read -r` into `set --`), and `compile_nfqws2::canonical_label`
    transliterates a label to ASCII: a table for Cyrillic and accented Latin, an `u<hex>` escape for any
    other alphabetic or numeric character — Arabic, Greek, CJK, anything — and `-` for the rest.
    **Deterministic and total**, so no upstream name can fail the transport again. `verify-z2-apply.py`
    compares the label as a count and a shape on both sides and asserts the emitted side is a slug.

  - **A container that cannot see its bundle is refused before anything is started.** The entrypoint
    resolved which engine to run *after* launching `sing-box`, so a bundle asking for an engine the image
    lacks left a SOCKS listener behind on a netns nothing steered. Resolution moved to the top; the
    contract test caught the leak, which is what it is for.

  - **Schema step `0014`.** The `CHECK(test_outcome IN (…))` constraint did not admit `unusable` (added
    earlier in this iteration) or `harmful` — verified against the production database, where
    `UPDATE … SET test_outcome='unusable'` returned `CHECK constraint failed`. The write path for
    `unusable` had been dead code since it was written, and only the fact that the sweep stopped before
    reaching one kept it from failing in the field. `0014` rebuilds the table with the widened constraint,
    restates all 21 columns, recreates the three indexes, and needs `PRAGMA foreign_keys = OFF` because
    `zapret_engine_state.active_strategy_id` references it. The new test asserts both new values are
    *rejected* before the migration and *accepted* after it, that every column is copied, and that the
    rebuilt table's shape matches a freshly migrated one.

  - **Two causes are measured and left for iteration 35**, both recorded in
    `docs/working/nekotui-rs-iteration-34-working.md` §4 with the experiments behind them:
    `could not mod tls` (seven rows) is the engine refusing a profile that sets `fake-tls-mod` alongside a
    fake TLS that is not a valid ClientHello — isolated A/B/C against the engine itself — and the host can
    decide that from the argv at export time; and `Technique::FakedSplit.pattern` is typed as a raw byte
    pattern, so a `--dpi-desync-fakedsplit-pattern=<file>` (two rows) is never resolved or staged, even
    though every file-naming value in the vendored zapret1 corpus uses exactly one prefix (`bin/`, 4602
    occurrences) and the asset is present.

  - **The build is the one step that needs the internet, and it needs it from inside the VM.**
    `just zapret-ctr-setup` failed on this machine with `the daemon cannot reach the registry`, while
    the host reached both registries in under half a second — so the remedy the message offered
    ("nothing in this repository can supply that") was wrong about the cause. Measured: with the tunnel
    down the daemon timed out on 443 to **docker.io and ghcr.io alike** (`dial tcp …: i/o timeout`),
    and with the TUN up the same pull returned `rc=0`. `ghcr.io` is not a way round this — it is
    blocked by the same route. Both places a reader meets the failure (`cmd_build`'s refusal and
    `cmd_doctor`'s advice) now name the actual remedy — bring the tunnel up, the TUN control or the
    system VPN, because the container VM reaches the network through this host — and `Justfile` says
    the same on `zapret-ctr-build` and `zapret-ctr-setup`. The base image stays
    `debian:bookworm-slim` from Docker Hub.

  - **A background daemon could not see the container runtime, and the engine switch to Temporary left the
    service registered to autostart** (`ADR-0097`, `ADR-0098`). Both were found by running the *packaged*
    build in the two engine modes, after the maintainer reported that pressing `z` in Background mode wrote
    `no container runtime - run 'just zapret-ctr-doctor' to see what to install` while the same installation
    in Temporary mode reported the exit ready — «когда в режиме engine background то zapret пишет
    недоступен! а когда temporary embed режим то zapret контейнер нормально доступен».

    - **The daemon could not spell `docker`.** `Carrier::detect` ran `Command::new("docker")` — a bare name
      resolved against `PATH` — and the plist `install` writes carries **no `EnvironmentVariables`**, so
      launchd starts the daemon with `PATH=/usr/bin:/bin:/usr/sbin:/sbin` while `docker` lives at
      `/usr/local/bin/docker`. Measured with one staged binary: under that minimal `PATH`, `nekotui zapret
      exit status` printed `runtime none — this machine cannot start an exit yet` **with the modal's own
      guidance block**, and under the shell's `PATH`, `runtime docker · daemon answering · image
      nekotui-zapret-exit:latest (built)`. Because `arm` verifies availability before the tier is armed and
      the virtual group is drawn only while the tier is enabled, this also took the 192 imported strategies
      off the screen — «мы даже виртуальную группу с zapret стратегиями не можем показать … ещё до
      включения какой либо стратегии». `detect` now tries the bare name **first** — so `PATH` still decides
      and an interactive run is unchanged — and then absolute candidates from `RUNTIME_DIRS` plus the
      per-user prefixes under `$HOME`. `Carrier` gained `program` for what is spawned; `cli` stays the
      display name, so a refusal still says `docker` rather than `/usr/local/bin/docker`.

    - **The engine switch wrote one fact where two were needed.** The switch to Temporary was
      `service::stop()` — a `launchctl bootout`, which deliberately leaves the plist installed — and a
      `LaunchAgent` is bootstrapped by launchd at **every login because the file is there**, so "stopped now"
      said nothing about the next login. The operation that should have withdrawn it was a no-op in both
      directions (`let _ = enabled; return Ok(())`), so `ServiceAction::DisableAutostart` reported success
      while changing nothing, and `snapshot().autostart` — defined as "the plist exists" — kept reading
      `true`. The daemon therefore returned after a reboot, and because `--auto` prefers a daemon that
      answers, the engine the user had set to Temporary switched itself back to Background. Disabling now
      removes the registration (`bootout`, then delete the plist) and enabling re-installs it from
      `default_daemon_exe()`; the switch writes both facts; `stop()` became idempotent with *the job is not
      loaded* as its postcondition; and `Action::Engine` installs a missing registration on demand instead of
      refusing, because the Embedded switch now leaves the service legitimately uninstalled. Measured against
      a throwaway `HOME` with a probe-only label, so the machine's own job could not be reached: `autostart
      off` leaves `[]`, `autostart on` restores `app.nekotui.nekotuid.plist`.

  - **Checks.** `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets
    --all-features --locked` warning-free; `cargo test --workspace --locked --no-fail-fast` with only the
    known `neko-platform::identity` sandbox pair failing (`neko-runtime` 286 passed / 0 failed including 5
    new resolution tests, `neko-platform` `service_path_tests` 4 passed including 2 new, `neko-store` 35
    passed / 0 failed); `scripts/verify-static.py` 173 passed / 1 failed (the known "no generated build
    caches"); `scripts/verify-z2-apply.py` 21/21 exported, 203 profiles identical, 38 canonical labels, 0
    substantive differences; `scripts/test-zapret-entrypoint.sh` 18 checks, all passed; `just
    zapret-pack-check` up to date. **`cargo clippy … -- -D warnings` is not green and was not before this
    iteration either** — the baseline stops at `neko-domain`, and once that is fixed ~60 further findings
    appear in `neko-store/src/actor.rs`, `neko-platform` and `neko-import`, none of them in a file this
    iteration touched. Re-measured after the follow-up work, with the toolchain having moved to
    `rustc 1.99.0`: **102 findings at `HEAD` and 102 with the change**, so the follow-up adds none of them
    (`git stash push -- <the four files>`, measure, `stash pop`).

## Unreleased — iteration 33

- **A service is reported as whole, partly or absent — and the zapret2 flakiness is the address, not
  the engine** (`ADR-0093`). The maintainer reported that the zapret2 strategy tests «то открывает
  ютуб то нет, хотя zapret1 стабильнее», and that YouTube works in the browser on runs where the test
  says it does not. Both halves are now explained and one of them is fixed.

  - **The measurement.** With TUN off the direct path is a clean control: all seven Discord/YouTube
    endpoints fail and `www.google.com`/`www.cloudflare.com` answer, so the target set is two controls
    plus seven discriminating endpoints. Two exits were then held open side by side (`2:general ALT`
    on `2081`, `1:general ALT12` on `2082`). `redirector.googlevideo.com` is the **only** target that
    resolves to a **single** address — six distinct answers over eight resolutions — while every other
    target returns several and a client walks them. One of those six, `64.233.163.198`, is unreachable
    **with no strategy at all**: `301` in 0.14 s from the host for `74.125.205.198` and
    `108.177.14.198`, timeout for `64.233.163.198`, and the same three results through *both* exits at
    the same instant. **There is no zapret1/zapret2 difference on this endpoint.** The interleaved run
    that looked like one (`z1 = 20/20`, `z2 = 15/20` on `redirector.googlevideo.com`, `12/12` on both
    for `yt3.ggpht.com`) is explained by the two containers having **separate resolver caches**: each
    rolls its own dice, so alternating probes does not alternate addresses.
  - **A longer budget and a retry both fail to rescue it, and that is measured rather than argued.** At
    a 20 s budget the endpoint still hung the full 20 s while everything else answered in
    0.10–1.03 s; when it answers it answers in 0.12–0.22 s, so the failures are hard hangs. And because
    the route is `socks5h` — resolution happens *inside* the exit — `ATTEMPTS_PER_TARGET = 2`
    re-resolves through the same cache and gets the same dead address. `PROBE_TIMEOUT` is therefore
    unchanged at 5 s: a larger budget buys nothing and costs four times the sweep.
  - **`ZapretTestDegree` gains `partial_groups`**, and the badge renders whole services in uppercase
    and partial ones in lowercase: `8/9 D+G+C y`. A service that answered nothing appears in neither
    case, and that absence is the signal. Before this, `clear_groups` required **all four** YouTube
    endpoints, so one endpoint's address lottery decided whether the group was named at all — and a row
    where YouTube was three-quarters served rendered identically to one where YouTube was entirely cut.
    Live, through the running exit, four consecutive `2:general ALT` runs now read
    `groups whole: Discord, Google, Cloudflare · partly: YouTube` with
    `cut YouTube youtube-video-redirect - 5002ms 0B attempt 2: operation timed out` — the flaky row is
    legible instead of blank.
  - **`redirector.googlevideo.com` stays in `MVP_TARGETS`.** A swap to a stable host was measured and
    works (`yt3.ggpht.com` 12/12 through both exits, `i.ytimg.com` 12/12, `m.youtube.com` 12/12/11/12,
    `music.youtube.com` 12/12/10/12, `s.ytimg.com` 1/8) and was still rejected: it fixes the symptom
    for one name, and the next rotating-anycast target added to the set would reintroduce exactly this.
    The target is upstream's own, is covered by the strategy's YouTube hostlist
    (`wide-youtube.l.google.com` is in `youtube.txt`), and is blocked on the direct path — so it is a
    real measurement, and removing it would delete the only probe of the video plane.
  - **Nothing in the zapret2 pack changes.** ADR-0089 stands: there is no engine defect to patch, and
    `verify-z2-apply.py` is unchanged at 19/19 exported, 165/165 profiles token-identical, 0
    substantive differences; `zapret-pack-check` is up to date at 19 strategies, 59 assets, 110275
    bytes.
  - **The retry is a wave, and the code says what it is not for.** `probe_all` issues every first
    attempt before any retry, so a retry is a second sample of a *burst* rather than a repeat of the
    first sample's conditions — measured, a retry fired into the same burst is the same coin. It is
    explicitly **not** claimed to rescue the dead-address case, and the doc comment says so.
  - **Two latent defects in `scripts/verify-static.py` are fixed on the way.** Two invariants
    hard-coded `CURRENT_SCHEMA_VERSION: i64 = 12` while the comment beside one of them claimed the
    number was "read from the source rather than restated here". Adding migration `0013` turned both
    red while telling the reader nothing about them. They now call a new `schema_step_is_current`,
    which *parses* the constant and asserts it equals the highest registered `MIGRATION_n` **and** that
    a `.sql` file exists for it — stronger than the literal it replaces, which kept passing when the
    constant and the registered steps disagreed.
  - **Schema step `0013`.** `ALTER TABLE zapret_strategies ADD COLUMN test_partial_groups TEXT NOT
    NULL DEFAULT ''`; `CURRENT_SCHEMA_VERSION` 12 → 13. Rows written before it read as "no partial
    group", which is the only honest reading — the code that wrote them could not produce one.
    `clear_groups_to_db`/`clear_groups_from_db` are renamed `group_list_to_db`/`group_list_from_db`,
    because one encoding now serves two columns and the old name named one of them.
  - **Checks.** `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets
    --all-features --locked` clean and warning-free; `cargo test --workspace --locked --no-fail-fast`
    **926 passed / 2 failed / 1 ignored** (the two are `neko-platform::identity`'s known sandbox pair —
    `ps` is refused here); `python3 scripts/verify-static.py` **173 passed / 1 failed** (the known
    "no generated build caches" check); `verify-z2-apply.py` and `just zapret-pack-check` unchanged and
    green.

## Unreleased — iteration 32

- **An `error` is no longer shown as `0/9`, and the zapret2 "regression" it caused is not one**
  (`ADR-0092`). The maintainer read `tests4.png` as "the zapret2 engine has been broken by iterations
  30 and 31 — no flowseal profile opens YouTube any more", and the row that carried the argument was
  `2:general ALT` at `0/9`. That row's stored verdict is `TestOutcome::Error` — "no endpoint answered
  **and none was cut**", which is every probe failing on the way out (DNS or connect). Nothing about
  the strategy was measured.

  - **`ZapretTestReport::degree()` returns an empty degree for `TestOutcome::Error`.** It computed
    `0/9` from the probes without consulting the verdict, and `zapret_test_display` prefers a non-empty
    degree over the verdict — so the cell said `0/9`, in the grey `zapret_degree_color` reserves for
    "does not work", which is exactly what a genuinely all-cut strategy gets. Nothing else had to
    change: `neko-store`'s `row_zapret_summary` already reads `test_total == 0` as "no observation", so
    the row keeps its verdict and loses its numbers, and the cell renders `error` — in red, a louder
    signal than the grey `0/9` it replaces. `nekotui zapret test` says
    `no verdict: none of the 9 probes reached an endpoint` instead of `0/9 endpoints answered`, and
    still prints the per-probe lines. `0/9` keeps its old meaning: nine endpoints probed, none
    answered, at least one cut. Nine of the nineteen z2 flowseal rows legitimately have it.
  - **The regression does not exist, and that is now measured rather than argued.** A new
    `scripts/zapret-z2-fingerprint.py` hashes the catalog's `ir_json` (with `id` stripped) plus
    `argv.txt`, `rule.nft`, `singbox.json`, `engine` and a name-keyed digest of the staged assets, per
    z2 preset. The pre-reinstall catalog and the live home are **identical on all nineteen**; the exit
    image predates `tests3`; and a fresh 22-row sweep reproduces `tests3` and not `tests4`. `tests3`
    and `tests4` are one configuration measured twice and differ **only** in the `Y` badge, which four
    rows lose because one YouTube endpoint (`youtube-video-redirect`) sits on the five-second budget —
    the endpoint `ADR-0089` had already identified as the only thing that wobbles. Today
    `general ALT4` and `general FAKE TLS AUTO ALT2` clear all four YouTube endpoints and all three
    zapret1 controls score 9/9.
  - **A second, independent confirmation of `ADR-0089`.** Sweeping the pre-revert catalog (backup
    01:21, ADR-0087 still applied) against the shipped verbatim pack reproduces ADR-0089's published
    figures exactly: ceiling 6/9, YouTube clear in **none** against 3 of 19, Cloudflare clear in three
    against six. It also shows why the raw endpoint count is the wrong metric — the patched arm scores
    *higher* (78 against 60) purely by desyncing Google traffic that was never blocked, while costing
    YouTube and Cloudflare.
  - **Guarded, not just fixed.** `neko-runtime`'s
    `an_error_has_no_degree_where_an_all_cut_run_has_a_zero_one` takes the verdict from
    `overall_outcome` rather than passing it in, so the pair cannot drift; `neko-store`'s
    `an_error_observation_keeps_its_verdict_and_drops_its_degree` pins the column convention
    (`test_total == 0` means "no observation") that carries the fix into the UI, which nothing in the
    compiler would notice if it changed.
  - **Handbook §3.2's wide-window trigger is corrected** from CPU cost to the ephemeral exposure, with
    `zapret-open-work.md` §5.2 linked; §22 rule 10 said the same wrong thing and was corrected with it
    (report 30 §7 item 3).

## Unreleased — iteration 31

- **The z1 corpus installs, in one process, and every rule that refused it is gone** (`ADR-0091`).
  This pass answers what the maintainer saw when they ran `just zapret-ctr-setup`: 22 of the 149
  `winws1` profiles rejected, and `import-suppliers` importing them one process per file.

  - **The refusals were our rules, not the corpus'.** `nfqws` reads a profile by joining every line
    with a space and word-expanding the result (`config_from_file`), so a value written across lines
    is one argument list and an option may take its value from the next line; and it parses with
    `getopt_long_only`, where one dash names the same long option. `tokenize_profile` now has that
    continuation rule and canonicalises `-flag` to `--flag`. `--hostlist=<file>,<domains>` is split
    into the hostlist asset plus `--hostlist-domains` — as written it makes `nfqws` open one file
    named after the whole string and **exit**, because a failed hostlist load is fatal. `Fooling::HopByHop2`
    was simply missing from the IR (`FOOL_HOPBYHOP2`, used 20 times by `alt6_181`/`alt6_182`).
  - **`UnconsumedKnob` is a warning now, not an error.** A representable knob that no op in the
    profile reads used to refuse the whole file; that is stricter than the engine, which parses the
    profile before anything asks which op reads which knob, and it cost eight vendored presets that
    **run**. The knob is emitted as the raw engine option it is (`Technique::Unknown`) and the
    conversion carries an `unconsumed_knob` warning, so the "no silent loss" rule is satisfied without
    refusing what the engine accepts — and the compiled argv stays identical to upstream's.
  - **A corpus with two authors imports in one batch.** `ZapretImportDefaults::source_prefixes` and
    `nekotui zapret import --supplier-prefix PREFIX=SUPPLIER` let the supplier be decided per file
    inside one call, which is what `import-suppliers` needed: it now makes one batch import over the
    whole directory. Measured: **149 of 149, exit 0, ~13 s**, against ~2 s × 149 processes; the nine
    `original_bolvan*` rows are still `[bolvan]` and the other 140 `[zapretgui]`.
  - **Guarded by tests, not by a log.** `neko-import`'s `the_whole_installer_corpus_converts` asserts
    all 149 convert and `neko-control`'s `a_corpus_of_two_authors_imports_in_one_batch` asserts the
    149 rows and their per-file suppliers, so a file that stops converting fails a test instead of
    disappearing quietly from a user's catalog.
  - **Nothing is promoted by this.** All 149 rows are imported, testable catalog entries; `ADR-0089`'s
    per-service tunnel sweep is still what decides whether any becomes a shipped/default recipe.

- **zapret1 gains a second input format, and the flags its corpus was refused for**
  (`docs/working/nekotui-rs-iteration-31-working.md`).

  - **The corpus that motivated it is `ZapretGUI 21.1.1.7`'s `winws1_builtin/` — 149 `nfqws` profiles,
    not `.bat` scripts.** `batconv`'s original lexer reads a Windows command line; a profile is one
    `--flag=value` per line, with `#` comments. `convert_profile` / `tokenize_profile` read it and
    share `parse_flags` with the `.bat` path, so the flag vocabulary stays single and only the lexing
    differs. *(Corrected by `ADR-0091` below: this bullet originally claimed the format has no
    continuation rule and that the corpus' apparent continuation lines are defects. Both were wrong —
    the engine has the rule, and the lines are the engine's own spelling.)*
  - **The G1 gap was exactly 11 flags, and it was ours, not the engine's.** In the pinned `v72.13`
    `nfq/nfqws.c` the option table holds 124 flags and the corpus uses 50 — all 50 accepted, 0
    unknown. Handled: `--comment` (inert in the engine: `case IDX_COMMENT: break;`), `--dup`,
    `--dup-cutoff`, `--dup-fooling`, and `--dpi-desync-split-tls` (a deprecated alias of
    `--dpi-desync-split-pos`, byte-identical to `host+1`/`sniext+1`/`midsld`). Refused **with a stated
    reason** rather than silently dropped: `--dup-autottl`, `--dup-autottl6`, `--dpi-desync-autottl6`,
    `--ipset-ip`, `--ipset-exclude-ip` (an anonymous inline ipset — there is no file for `AssetRef` to
    point at) and `--ipcache-hostname` (it sets the global `params.cache_hostname`, not a profile
    field). *(Corrected: the four flags that name a real `nfqws` option — `--dup-autottl`,
    `--dup-autottl6`, `--dpi-desync-autottl6`, `--ipset-ip`/`--ipset-exclude-ip`,
    `--ipcache-hostname` — are **preserved as raw `Technique::Unknown` options** for the argv backend,
    not refused; the reason above says why the typed IR has no field for them, which is a different
    statement from refusing the file.)*
  - **`Technique::Dup` is a new IR variant, and it is not a desync mode.** `--dup=N` duplicates the
    **real** packet through `tcp_orig_send` — nothing is fabricated, so unlike every `fake`-based
    technique it is expected to survive the container tunnel (`ADR-0041`). It is a separate variant
    precisely because that difference decides whether a recipe can work here at all. The argv backend
    emits `--dup*` (the engine's bound is `0..=1024`); the registry backend refuses it.
  - **A profile records its own provenance.** `StrategyProvenance::ProfileConvert` is distinct from
    `BatConvert`: a profile is not a `.bat`, and recording one as the other would put a false
    statement about the source format in the catalog. The **converter** decides, not the caller, so
    the two cannot drift apart.
  - **The supplier is told, never inferred** (`--supplier`, `ADR-0086`). ZapretGUI ships presets it
    wrote beside ones it republished from bol-van, in one directory; the importing caller is the only
    party that knows which is which. `nekotui zapret import` takes `--supplier`, the directory
    walker now accepts `.txt` beside `.bat`, and the committed corpus groups presets **one directory
    per supplier** (`profile/bolvan/`, `profile/zapretgui/`) — the directory name *is* the supplier
    statement, which is the convention the z2 pack already uses (`FixturePresets::read_preset`), and
    it is the only convention that survives a third supplier.

- **The measured answer is "two, not fifty-five" — and the count is the finding.**

  - The funnel that produced "55 new recipes" was re-run with the parser now in place. The three gates
    intersect to **three** presets, not fifty-five: **24** of 149 pass G1 (every flag understood),
    **65** pass G4 (the capture window is within the 10 000-port cap), and **3** pass both.
    *(Two different questions, and `ADR-0091` separates them: this funnel sizes what is worth
    **vendoring as a recommendation**, while **conversion** is now 149 of 149. A preset that converts
    is a catalog entry a user can try; a preset worth shipping still needs the tunnel measurement.)*
  - **Novelty is measured per recipe, not per preset, and that changes the answer.** Of the three,
    `original_bolvan_v2_badsum_test` and `discord_voice_dtls` each contribute one recipe the catalog
    does not carry (`multidisorder|multisplit` beside the `--dup=2 --dup-cutoff=n3` layer;
    `fake,tamper` on UDP 50000–50099, the Discord-voice gap), while **`original_bolvan_v2_badsum_6`
    contributes none** — its single profile is `fake,multidisorder` with a `--dpi-desync-fake-tls-mod`
    this corpus already uses 22 times. It is **excluded** rather than vendored: the "identical ⇒ do
    not add" rule applied, rather than a count reported.
  - **The blocker is structural, not a missing flag.** Flowseal's 22 strategies use **zero**
    `--dpi-desync-autottl` and **zero** `--dpi-desync-ttl`, while the ZapretGUI corpus is built on
    them (104 presets use `autottl`, 32 `ttl`, 32 `udplen-increment`, 27 `udplen-pattern`). IR v1 has
    **no TTL field** — the same reason `--dpi-desync-ttl` was already refused — so those presets are
    not unparsed, they are unrepresentable. Adding a TTL field is an ADR, not a vendoring decision.
  - **The assets the survivors need exist only in the installer, and were copied by hand.**
    `dtls_clienthello_w3_org.bin` (226 B), `discord.txt` (672 B) and `russia-blacklist.txt`
    (1 773 215 B) were each **verified absent from Flowseal's public repository first**, so no script
    could have fetched them; `upstream/zapretgui.toml` records all three as `[[extracted]]` entries
    with digests, byte counts and that check. This is the rule stated once: an input in a public git
    repository is scripted and pinned by commit, an input that exists only inside the installer is
    copied manually and recorded as installer-extracted.
  - **Nothing is vendored into the shipped *list* yet.** Per `ADR-0089` a recipe is a property of the
    *service*, justified per preset by measurement, and the tunnel sweep is that measurement. What is
    committed is **fixtures**: `fixtures/zapret/profile/<supplier>/` (2 presets) and eight assets,
    with digests and provenance in `fixtures/zapret/README.md`.

- **The catalog's order is the order of the imports, and the pipeline is sequenced to put Flowseal
  first** (`ADR-0090`).

  - `zapret_insert` orders a row it has not seen before by `MAX(sort_order) + 10`, and the bands in
    `packaging/zapret-pack/curated.toml` are checked **for pack entries only** — so an imported row
    appends, and the catalog is ordered by *when each corpus was imported*. Measured rather than
    reasoned: importing the profile corpus from inside `import` placed its rows at `sort_order` 0 and
    10, **above all 22 Flowseal rows**.
  - **`import-suppliers` is therefore a command of its own**, not a second half of `import`: the
    requested order — Flowseal z1, then Flowseal z2, then another supplier's z1 — is produced by
    `import` → `pack-install` → `import-suppliers`, which is what `just zapret-ctr-import`,
    `zapret-ctr-import-app` and `zapret-ctr-setup` now run. A fresh home measures 43 rows: Flowseal z1
    at 0–230, Flowseal z2 at 1000–1190, `original_bolvan_v2_badsum_test [bolvan]` at 1200,
    `discord_voice_dtls [zapretgui]` at 1210.
  - **A band would be the robust fix, and it is not taken yet** — because the store has no supplier to
    band by. `BatConvert` and `ProfileConvert` persist `source_file` and `upstream_tag` and nothing
    else, so the supplier lives only in the display-name suffix; only `Pack` carries a `source`.
    Making the supplier provenance data is the prerequisite for a band, and the ADR records that as
    the follow-up rather than leaving a half-done one behind.

## Unreleased — iteration 30

- **A zapret1 strategy is named like its zapret2 twin: `general ALT11 [flowseal]`, not
  `general-alt11`** (`ADR-0086`, working doc `docs/working/nekotui-rs-iteration-30-working.md`).

  - `ADR-0085` did this for the zapret2 pack only; the `.bat` corpus still produced `general-alt11`
    from its slug. `batconv` now reads the upstream name out of the fixture's `:: File:` header (the
    real Flowseal checkout's file name is the upstream name; the fixtures rename it to
    `general-alt11.bat`, which is why the header and not the file name is the source), falls back to
    the file name, and builds `<upstream name> [flowseal]`. The engine stays out of the name — the
    `1`/`2` badge already says it.
  - **The two engines' names are deliberately the same string.** Upstream's grouping parentheses
    (`general (ALT11).bat`) are normalised away, so both engines produce `general ALT11 [flowseal]` —
    what keeps them apart is not the name but `(group, engine)` (next bullet) plus the engine-qualified
    selector. An earlier draft of this entry claimed the parentheses were kept so the names would
    differ; that was never true of `batconv::display_name`.
  - **A name is identity within `(group, engine)`, not within the group.** The maintainer's rule:
    unique inside a subsystem, free to repeat outside it. `zapret_insert` now scopes its lookup by
    `engine_family`, so `import` and `pack install` cannot overwrite each other's rows. A legacy
    slug (`general-alt11`) still resolves and is renamed in place, keeping the row's id and its
    bindings; `test_outcome` is reset, as in `ADR-0085`. An engine-qualified selector
    (`nfqws2:general ALT11 [flowseal]`, also `2:` / `z2:`) picks one of the two rows, and an
    ambiguous bare name is refused with both candidates named.

- **Fixed: an exit was identified by its strategy *name alone*, which `ADR-0086` had just made
  ambiguous — and one of the two consequences was destructive** (`ADR-0088`).

  - `plan_test_route` looked a running exit up by name, so with a zapret2 exit on the AUX port a
    `1:general ALT11 [flowseal]` probe did **not** start a z1 probe at all: it measured the running
    z2 exit's argv and reported the z1 row. Every z1 measurement taken in that configuration was a
    measurement of zapret2. `exit_down` had the same rule and is the destructive half — tearing a
    probe down by name selected the user's own transport exit and removed it.
  - An exit's identity is now the pair `(strategy, engine)`: `nekotui.zapret.engine` is written to
    the container (**the label constant existed and was never written**), `ExitRecord::engine`
    reads it back, `ZapretExitTarget::Strategy { name, engine }` names it, and the selection rule
    is the free function `exit_matches()` instead of three lines inside an `async fn`. A container
    with no engine label never matches a strategy target: unknown is not a licence to guess.
  - **A probe is torn down by the port it was started on**, not by name — `PlannedTestRoute`
    carries `started: Option<u16>`, because a port names exactly one container and a name does not.
  - **Fixed on the way: `ZapretExitTarget::Port(u16)` could never be serialized.**
    `#[serde(tag = "kind")]` can only flatten a variant whose payload serializes as a map, so the
    newtype failed with «cannot serialize tagged newtype variant … containing an integer» — meaning
    **every `exit down --port` had always failed on the daemon path** and worked only in-process,
    where nothing is serialized. `All` was the only target that ever worked. Both payload variants
    are struct variants now, and `neko-api` has a round-trip test over every shape.

- ~~**The vendored zapret2 pack ships a measured recipe patch instead of upstream byte-for-byte**
  (`ADR-0087`).~~ **SUPERSEDED — reverted later in this same iteration, see the entry below.** Kept as
  the record of what was tried. In every **exposed TCP profile** — wide (no positive hostlist, and no
  ipset or only
  `ipset-all`) or target (positively matching `youtube`/`googlevideo`) — every `--lua-desync=` step is
  replaced by the single line
  `multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1`, placed where the
  profile's last step was. Filters, hostlists, ipsets, `--payload`, `--out-range`, `--blob` and the
  header stay upstream's. **67 profiles across the 19 presets**; the patch lives in the committed
  fixtures, not in the builder, so `zapret-pack-check` still means «same inputs, same bytes».
  `fixtures/zapret2/README.md` records the rule, the digests, and the sentence the promise replaces.

- **Measured: zapret2 is decisively worse than zapret1 in this container, and the patch did not close
  the gap.** Same session, same container, same tester, one exit at a time; an alternating A/B
  (`z2 → z1 → z2 → z1`) reproduces it exactly.

  - **zapret1: `general ALT9` 9/9, `general SIMPLE FAKE` 9/9, `general ALT11` 8/9.**
  - **zapret2: best 6/9; eleven of the nineteen presets 3/9.** Not one reaches 7.
  - **YouTube never exceeds 2/4 under any of the nineteen presets** — and always the same two
    endpoints answer (`i.ytimg.com`, `redirector.googlevideo.com`) while the two interface hosts
    (`www.youtube.com`, `youtu.be`) stay cut. zapret1 opens all four.
  - **Cloudflare is cut in 16 of 19 zapret2 runs although it is not blocked** — zapret1 holds it and
    so does the no-engine baseline. The wide ipset profiles break a working site.
  - **What the patch did fix:** the `0/9` catastrophe is gone. The maintainer's screenshot
    (`tests.png`) shows ten `[flowseal]` rows at `0/9`; the sweep has none, worst is `3/9`.
  - Full table, per-endpoint breakdown and the caveats are in §5 of the working doc.

- **REVERTED: the pack ships verbatim upstream again — the ADR-0087 patch was a regression, not a fix**
  (`ADR-0089`, supersedes `ADR-0087`).

  - **The maintainer's report:** «стало стабильно хуже — почти все или 3 или 6 открывают, большинство
    ломает cloudflare, ни один zapret2 не разблокировал ютуб».
  - **A natural control in the catalogs.** The pre-patch and post-patch packaged catalogs were both
    probed with the **same tester** (untouched this iteration). The `nfqws1` rows are the control —
    their configuration did not change, and all ten re-tested rows scored identically (within ±1 in
    the 2–3/9 band). So the network did not move; only `nfqws2` did. It went from a spread of 6–9/9 to
    a ceiling of 6/9, YouTube from clear-in-2-rows to clear-in-0, Cloudflare from 6 rows to 3.
  - **A one-variable A/B, three arms, two rounds, alternating, `nfqws1 general ALT9` as the reference
    at four points (9/9 every time).** The arms differ only in the same preset's `ir_json`:

    | preset | VERBATIM (ships) | TARGET-ONLY (p4+p5) | PATCHED (ADR-0087) |
    |---|---:|---:|---:|
    | `general ALT4` | **8–9/9** | 7/9 | 6/9 |
    | `general FAKE TLS AUTO ALT2` | **7–9/9** | 7/9 | 6/9 |
    | `general ALT` | **8–9/9** | 7/9 | 6/9 |
    | `general ALT11` | 0/9 | 2/9 | **3/9** |

    Every cell reproduced in both rounds; the run was repeated a second time with
    `docker rm -f` on every `nekotui-zapret-exit-*` before **each** individual probe, so no probe could be
    a reused container, and the pattern held. **The `VERBATIM` column is the only one that wobbles, and all
    of its wobble is the single flaky endpoint `youtube-video-redirect`** (the 404 one, which also flaps
    under `nfqws1`); the two arms that lose endpoints lose `youtube-web`, `youtube-short` **and**
    `cloudflare-web`, in every run, without exception. Read the table that way and the three arms are not
    noisy at all — they are three distinct signatures.
  - **Upstream wins 3 of 4, and decisively.** The patch wins only on `general ALT11` — the single
    preset it was derived from — and delivers **3/9, not the `9/9` ADR-0087 claims**; the ADR's
    headline number does not reproduce from the shipped pack. **Narrowing the rule does not rescue
    it** (the `TARGET-ONLY` arm recovers one point and loses one): the loss is in the *replacement*,
    not in its scope. YouTube is clear in none of the arms.
  - **Mechanism.** `nfqws2` takes the first matching profile, and a profile with only a *negative*
    filter matches everything nothing earlier claimed — including Google and Cloudflare, which are not
    blocked. `ADR-0087` patched that profile too. The reference does not: `netzapret`'s Universal V11
    has 70 sections and **no wide TCP catch-all with a desync at all**, and gives services that need
    nothing `--lua-desync=pass` — Cloudflare among them.
  - **What changed:** `fixtures/zapret2/presets`, `fixtures/zapret2/ir`, `fixtures/zapret2/README.md`,
    `packaging/zapret-pack/curated.toml` and the pack are restored to their pre-patch bytes;
    `zapret-pack-check` passes at 19 strategies, 59 assets, **110275 bytes** (the pre-iteration-30
    size). No Rust changed for the revert.
  - **Honest state after the revert — what it restores, and what it does not fix.** It restores the
    maintainer's own pre-iteration-30 behaviour, which is the state in which «хотя бы одна» zapret2
    unlocked YouTube: measured, `general ALT4` and `general ALT` now clear **all four** YouTube endpoints
    (`9/9`, and `8/9` in the runs where the flaky `youtube-video-redirect` flaps), and
    `general FAKE TLS AUTO ALT2` clears three of four. What it does **not** fix is that `general ALT11`
    scores `0/9` — and that is `general ALT11`'s **upstream** preset doing it, before and after this
    iteration, not a defect of the withdrawal. Neither the patch nor its withdrawal made zapret2
    competitive with zapret1 (`general ALT9` 9/9). The remedy for the `0/9` rows is a **per-service
    corpus**, chosen per preset and measured per preset, not a rewrite of every exposed profile — see
    `ADR-0089` decisions 2–3 and the vendoring finding in the iteration report.

- **Found, measured, NOT fixed: `zapret test` can measure another `NEKOTUI_HOME`'s exit and report the
  answer as this catalog's.**

  - `plan_test_route` reuses a running exit instead of starting its own, and it matches on
    `(strategy, engine)` — the pair `ADR-0088` defined. **Neither half is unique across homes**, and an
    exit started from one home is an ordinary container, so a test run from a *different* home finds it,
    matches it, and measures **its** argv. The row that gets written is the local one.
  - **Reproduced, not theorised.** A sweep from `NEKOTUI_HOME=target/ab-home` left behind
    `nekotui-zapret-exit-2081` (labels `role=probe`, `strategy="general ALT4 [flowseal]"`,
    `engine="nfqws2"`, mounted from `ab-home`) whose row carried the **patched** IR. A sweep from
    `NEKOTUI_HOME=target/verify-home` then probed `2:general ALT4 [flowseal]`, whose own row carried the
    **verbatim** IR — verified equal to `fixtures/zapret2/ir/flowseal-z2-general-alt4.json` — and reported
    `6/9`, the patched number, endpoint for endpoint. Forcing a fresh container removes it.
  - **Why it is not fixed here:** it puts the home into the exit's identity, which changes the model
    `ADR-0088` has just defined. That is a decision with its own ADR, not a side effect of a regression
    fix. The shape of the fix is written down in the iteration report (§6) and the working doc (§8.5).
  - **Until then, scrub before a sweep** — `docker ps -aq --filter "name=nekotui-zapret-exit-" | xargs -r
    docker rm -f`. The runbook's Step 5 now says so, along with the two costs: a probe whose process is
    killed is never collected, and killing one mid-measurement makes the run report fewer endpoints than
    the tester has (which is a *different* signature from a strategy that cut them).

- **Refused: the netzapret «Universal» presets are not added to the pack** — recorded rather than
  implemented, because the maintainer's condition was «only if they can really be useful», and three
  independent reasons say they cannot. See §7 of the working doc for the gate-by-gate evidence.

- **Vendoring review of both zapret2 references — one vendorable artifact found, none taken.**
  `netzapret` (`RixyPow/netzapret` @ `5ce5d49`) is **not self-contained**: it ships presets and build code
  only, with **all 119 referenced assets absent** (no `.lua`, no `lists/`, no `bin/`; `build.cmd` pulls
  them from a ZapretGUI install plus bol-van's `winws2.exe`). Its value to us was the *knowledge* that a
  recipe belongs inside a positively-scoped section — which is now `ADR-0089` decision 3.
  `tachyon` (`Dushnilin/tachyon` @ `6f9de48`) ships only the three stock Lua modules, but carries
  **`files/usr/share/tachyon/dpi-presets.json`** (16 522 bytes): a self-contained catalogue whose **19
  `zapret2` entries use only functions already in our `lua-index.txt`** and need none of the seven we
  lack — the one genuinely vendorable artifact either project has. **Not taken**, and the reason is
  measured rather than aesthetic: it is another product's catalogue in another product's schema, it has
  never been probed in our container, and this iteration is the worked example of what happens when a
  corpus is edited on a reference's authority without a per-preset measurement. Return condition is
  recorded: probe its 19 entries with our tester, and vendor the ones that beat our best flowseal preset
  on YouTube.

- **Correction to the netzapret half of that review: its presets are unusable, but its *lists* are a real
  candidate.** The first pass looked only at `presets/` and concluded «nothing to vendor». That was
  incomplete: the repository also carries **`config/lists/` — 109 domain and subnet files**, and
  `config/lists/README.md` says these are «весь состав целиком», i.e. **self-contained** — exactly what
  the presets were missing. netzapret is **MIT, © 2026 RixyPow**, and the lists are its own curation (the
  README names what it deliberately excluded and why: third-party directories like `disboard.org`, whole
  CDN ranges like `akamai.net`). Coverage is far wider than our 18 files and includes the services the
  maintainer asked about: `notion.txt`, `whatsapp.txt`, `telegram.txt`, `signal.txt`, `viber.txt`,
  `slack.txt`, `miro.txt`, `obsidian.txt`, `figma.txt`, and subnet lists `ipset-*` (cloudflare, discord,
  telegram, twitter, youtube). Its `notion.txt` leads with `notion.com` and states the measured reason
  (26.09: `notion.so` → 301, `notion.com` → 302 to `www.notion.com`) — we carry only `notion.so`.
  **Still not taken**, under the same rule as `dpi-presets.json`: measure first, then vendor. Recorded in
  working doc §9.1.1.

- **And there is nowhere to hook them even if we wanted to — checked, not assumed.** The chain:
  (1) the **z2 pack never consults `user-lists/`** — z2 assets come from the embedded pack, and
  `CatalogAssets::new` with a user search path is called in exactly one place,
  `crates/neko-control/src/zapret.rs:937`, which is the **z1 `.bat` import** branch;
  (2) the only extension point a foreign list can reach is the three names the z1 corpus references —
  `list-general-user.txt` (43 refs), `list-exclude-user.txt` (86), `ipset-exclude-user.txt` (131) — i.e.
  `USER_LIST_NAMES`, seeded **empty**, never overwritten, searched **last**;
  (3) but **not one of netzapret's 109 names matches a name any of our strategies references**: the
  intersection is empty for both engines (z2 references 18 names, z1 references 8, netzapret carries
  `amazon.txt`/`notion.txt`/`ipset-telegram.txt`/… — none of ours).
  So installing them would add **109 files nothing reads**. **Nothing is added to the install recipe** —
  a step that lays down unread files is noise dressed as capability. Working doc §9.1.2.

- **What *was* taken from netzapret is knowledge, not files**, and two of the facts are domain facts we
  did not have: the recipe-scoping rule (§8.2(c) → `ADR-0089` decision 3), `notion.com` being Notion's
  current primary domain while our `other.txt` carries only `notion.so`, and WhatsApp's app using port
  **5222**. The one small action this suggests is not vendoring but **editing a list we already ship** —
  adding `notion.com` to `fixtures/zapret2/assets/lists/other.txt`. That changes corpus bytes and needs a
  pack rebuild plus a measurement, so it is a separate decision rather than a side effect of this one.

- **WhatsApp's app does not go through our capture, and netzapret says why.** Its `whatsapp.txt` states
  that the app uses **port 5222** and its own addresses, so «a check over 443 cannot be trusted» and
  «closed» in a report while the messenger works is normal. Our capture is
  `tcp dport {80,443,2053,2083,2087,2096,8443}` — **5222 is not captured** — and the profile wiring
  `whatsapp.txt` filters on `--filter-tcp=80,443`. So WhatsApp **over the web on 443** is desynced and
  the **app on 5222 is not**. That is a property of the preset *and* of a capture rule that faithfully
  reproduces upstream's `--wf-tcp-out` (which also lacks 5222), not a defect in our compiler.

- **The strategy is applied correctly — measured, not asserted: 165 of 165 profiles are token-identical
  to upstream.** The maintainer drew the line this iteration — «мы не меняем стратегии (может багованные),
  а проверяем что верно применяется» — and this is the answer to that question, which is a different
  question from the one the withdrawn `ADR-0087` patch was answering.

  - **Method.** `nekotui zapret export "2:<name> [flowseal]"` writes the exact command line the container
    executes. Both that `argv.txt` and the upstream preset are split into profiles on `--new` and
    compared as **multisets of tokens**, normalising only the asset path prefix (`@lua/x` ↔
    `@/opt/zapret2/lua/x`, `lists/x` ↔ `x`) — a container detail, not a strategy detail.
  - **Result: 0 substantive differences.** Exactly one difference remains, uniform across all 19 presets,
    and both halves of it are checked against upstream source rather than waved through:
    - **`--lua-init` 6 modules → 2.** The 249 `--lua-desync=` calls in the corpus use seven functions
      (`fake` 157, `multisplit` 47, `fakedsplit` 13, `hostfakesplit` 10, `syndata` 9, `multidisorder` 7,
      `multidisorder_legacy` 6) and **every one is defined in `zapret-antidpi.lua`**, which we load.
      `zapret-auto.lua` serves `--hostlist-auto`, which appears in **none** of the 19 presets. And
      `custom_funcs.lua`, `custom_diag.lua`, `zapret-multishake.lua` **do not exist in bol-van/zapret2 at
      all** — they are Flowseal-fork modules from the Windows build, so their absence is a difference
      between two distributions of one engine, not a loss.
    - **`--wf-tcp-out` / `--wf-udp-out` / `--wf-raw-part` absent.** Every `--wf-*` option in upstream's
      `nfqws.c` is inside `#ifdef __CYGWIN__`; passing one to a Linux `nfqws2` is a fatal parse error. Our
      `rule.nft` *is* the Linux equivalent and reproduces the port sets exactly —
      `tcp { 80, 443, 2053, 2083, 2087, 2096, 8443 }`, `udp { 443, 19294-19344, 50000-50100 }`.
  - **The `--hostlist-exclude` ordering question is closed as not significant.** The previous window found
    `general ALT6` profile 8 emitting `--hostlist-exclude` before `--ipset` where upstream writes `--ipset`
    first. `--ipset`/`--ipset-exclude` fill `dp->ips_collection`/`ips_collection_exclude` and
    `--hostlist`/`--hostlist-exclude` fill `dp->hl_collection`/`hl_collection_exclude` — four independent
    collections — and the traversal order is fixed in code: `dp_match()` calls `IpsetCheck()` then
    `HostlistCheck()`, each walking its exclude collection before its include collection. Reordering the
    flags cannot change behaviour.
  - **A residual coverage gap is upstream's, and reproduced rather than fixed.** Profile filters also name
    TCP `1080` (35 profiles) and `444-65535` (1 profile); neither is in upstream's own `--wf-tcp-out`
    either. The `--wf-raw-part` extras have no Linux counterpart and could not change which profiles fire
    anyway — **no profile in the corpus is unfiltered** (0 of 165 lack a `--filter-*`).
  - **No strategy was modified.** `git diff HEAD -- fixtures/zapret2 packaging/zapret-pack` is empty and
    the pack is 110 275 bytes.
  - **Committed as a check, not a one-off**: `scripts/verify-z2-apply.py` runs the whole thing in one
    command (19/19 exported, 165 profiles, exit 0) so the question can be re-answered after any change to
    the z2 parser, the compiler or the pack.

- **Per-service unblocking (WhatsApp, Notion, …) is applied correctly.** The 19 presets reference 18 list
  files; all 18 are present in the fixtures *and* in the exported bundle, compared byte-for-byte.

  - **WhatsApp** — `whatsapp.txt` (72 bytes: `whatsapp.com`, `whatsapp.net`, `whatsapp.co`, `wl.co`,
    `wa.me`, `whatsappbrand.com`), referenced by **18 of 19** presets.
  - **Notion** — no `notion.txt`, but `notion.so` is line 100 of `other.txt` (2 578 bytes), also wired
    into **18 of 19** presets.
  - Other covered services in this revision: discord, youtube, facebook, instagram, twitter, soundcloud,
    roblox, itch.io, rutor, rutracker, plus `list-general.txt` (Cloudflare domains, `dis.gd`, …).
  - The mechanism closes: the profile wiring these lists filters on `--filter-tcp=80,443` and
    `--filter-udp=443`, both of which are in the capture rule — so WhatsApp and Notion over 443 do reach
    the desync. Nothing in the strategies changed.

- **Tachyon DPI/zapret reference docs copied into `docs/reference/tachyon/`, with provenance.** Eight of
  upstream's 23 knowledge-base files (`04`, `10`, `11`, `14`, `15`, `16`, `17` and `INDEX.md`) copied
  verbatim; `upstream/tachyon.toml` pins `Dushnilin/tachyon` at `6f9de48b…`, the licence and a SHA-256 per
  copied file; `LICENSES/tachyon.txt` carries upstream's GPL-2.0 text. The README says plainly that the
  material is **indirectly related** to this project — the two share the problem (DPI evasion via
  `nfqws`/`nfqws2`), not code or design — that nothing in the workspace reads it, and that our own
  documents win any disagreement. Upstream is GPL-2.0 against this workspace's MIT, so the copy is held to
  inert documentation and the licence travels with it; `THIRD_PARTY_NOTICES` records the same. The
  fifteen files describing Tachyon's own machinery (UCI, ucode, LuCI, job/transaction/event engines,
  Telegram bot, REST API, build pipeline) were deliberately **not** copied.

- **Corrected: netzapret's presets are not unusable — they are nfqws2 profiles in our own format, and
  the import path already exists.** An earlier entry concluded that netzapret had nothing to wire up
  because its `config/lists/` had "no consumer". That answered the wrong question: it described the
  *current wiring* (no z2 strategy references those names) rather than whether the presets can be
  brought in. Re-measured against the sources:

  - `netzapret/presets/*.txt` (17 files) are **nfqws2 profile files** — preamble (`--lua-init`,
    `--blob`), then `--new`-separated profiles with `--name` / `--filter-tcp` / `--hostlist=` /
    `--lua-desync=`. That is byte-for-byte the shape of `fixtures/zapret2/presets/flowseal/`, so
    `z2preset.rs` is already the right parser, and `just zapret-pack-build presets=<dir> assets=<dir>`
    takes the supplier from the subdirectory name — a netzapret preset would land as
    `… [netzapret]` under `ADR-0086` with no code change.
  - Coverage, counted per preset against `fixtures/zapret2/assets` (52 `.bin`, 18 lists) unioned with
    netzapret's own `config/lists/` (109 files): **blobs 52/53, list names 42/95, desync functions
    9/14 — so 16 of 17 presets are blocked and one is ready** (`ALL TCP & UDP multisplit_stun`).
  - Three gaps, all enumerated: **53 list names** come from the ZapretGUI install and are absent from
    netzapret (`ipset-amazon.txt`, `ipset-cloudflare.txt`, `ipset-cloudflare1.txt`,
    `cloudflare-ipset.txt`, `cloudflare-ipset_v6.txt`, `git-zapret-moe.txt`, `githubusercontent.txt`,
    `ipset-russia-youtube-rtmps.txt`, `russia-blacklist.txt`, `ntcparty.txt`, `ipset-anydesk.txt`,
    `ipset-lol-*.txt`, …); **four desync functions** exist in neither bol-van nor netzapret —
    `hostfakesplit_multi` (90 call sites), `tls_multisplit_sni`, `diag_once`, `tls_aggressive` (the
    same list independently surfaced in the tachyon pass; `pass` is handled natively in C and is not
    part of the gap); and **one blob**, `tls_clienthello_sberbank_ru_v2.bin`.
  - **One defect is ours, not upstream's, and is fully in our hands:** `--skip` is a real nfqws2 option
    (`nfq2/nfqws.c:1879`, "do not use this profile"), but `z2preset.rs` rejects it as an unknown flag —
    its own test at lines 1348–1354 cites `--skip` as an example drawn from netzapret's corpus. The
    parser has to grow (`--skip`, and `--hostlist-domains` / `--filter-l7` / `--ctrack-*` /
    `--ipcache-*` still need checking) before any of this can be imported.
  - The install recipe is still unchanged, but for a different and now-correct reason: not "there is
    nowhere to connect it" but **"assets and parser are missing"**. These presets were also written
    against WinDivert (`--wf-tcp-out=80,443-65535`) while our exit is a tunnel (`ADR-0041`), where
    fakes break — so importing them would still require per-preset measurement before anyone relies
    on them.

- **Evaluated `avatarDD/zapret-gui` (`2624f0f`, MIT) as a source of zapret2 material — and it closes
  the gap that netzapret could not.** Nothing was vendored; this is a measured assessment.

  - The two numbers the maintainer quoted check out differently. **"700+ strategies" is real and
    understated**: `catalogs/` holds 28 files with `[id]` blocks (`name =` / `author =` / `label =` /
    `description =` plus bare `--lua-desync=` lines) — 1855 blocks, **751 distinct ids**. The figure
    702 that comes out of counting `--new` is misleading: 680 of them sit in a single file,
    `catalogs/builtin/winws2_presets.txt`. **"11 invariants" does not exist**: both `ANALYSIS.md` §6.2
    and the project's own skill carry the same list, *Обязательные инварианты (нарушение = тихий 0%)*,
    and it has **6** items — `zapret-lib.lua` first among `--lua-init`; `zapret-antidpi.lua` loaded when
    `fake`/`multisplit`/… are used; extension scripts only when their functions are named; `circular`
    pulls its companion bundle; `--qnum N` equals the firewall's `queue num N`; every `--blob=` declared
    before the first `--new`. Items 3 and 4 do not apply to us (we load two Lua modules, not 26) and
    item 6 we already satisfy — all 165 profiles, see the apply-correctness entry above.
  - **The useful part is `import/`: 26 Lua modules, 89 lists, 90 blobs, MIT.** It contains exactly what
    netzapret's presets needed and netzapret did not ship — `zapret-multishake.lua` defines
    `hostfakesplit_multi` (90 call sites), `custom_funcs.lua` defines `tls_multisplit_sni` and
    `tls_aggressive`, `custom_diag.lua` defines `diag_once`, and `import/lists/` carries
    `ipset-amazon.txt`, `ipset-cloudflare.txt`, `cloudflare-ipset.txt`, `russia-blacklist.txt`,
    `ntcparty.txt`, `ipset-anydesk.txt` and others. Re-running the per-preset coverage with these added:
    **the Lua deficit disappears entirely** (every preset resolves all of its desync functions), and
    what remains is 1–18 specific list names per preset (`git-zapret-moe.txt`, `githubusercontent.txt`,
    `ipset-russia-youtube-rtmps.txt`, `static-whatsapp-net.txt`, the `nz-*` family) plus one blob.
  - **The catch: these are not importable profiles.** The catalog's own header says the entries are
    *приёмы* — bare `--lua-desync=` lines that the project's builder wraps with
    `--filter-tcp`/`--filter-l7`/`--payload`/`--hostlist`. The format is `[id]` + `name =`, not a
    `--new`-separated profile. So taking them needs a **converter**, not an import. There is a
    Linux-oriented subset — `*_nfqws2_keenetic*` (from `nfqws2-keenetic` 1.3.1) and `z2k-*`, 42 distinct
    ids, whose functions are almost all bol-van (`fake`, `multisplit`, `multidisorder`, `hostfakesplit`,
    `send`, `udplen`, `fakedsplit`, `fakeddisorder`, `tcpseg`, `syndata`, `oob`, `pktmod`, `http_*`)
    plus four of the project's own (`circular`, `z2k_quic_morph_v2`, `z2k_game_udp`, `z2k_timing_morph`);
    the explicitly Windows catalogue is `winws2_presets.txt` (85 ids), and the two sets do not overlap.
  - **On the installer the maintainer asked about** —
    `git.zapret.moe/…/releases/download/21.1.1.7/Zapret2Setup_21_1_1_7.exe`: it is a real Windows
    installer. Verified by HEAD request only (**the file was not downloaded**): HTTP 200,
    `content-length: 35 005 179`, `content-disposition: … filename="Zapret2Setup_21_1_1_7.exe"`. The
    antivirus complaint is expected and explainable — such packages bundle **WinDivert**, a
    kernel-mode driver, and install a service that intercepts traffic, which is exactly the behavioural
    shape heuristics report as HackTool/Generic, and NSIS/Inno packing trips unpacker heuristics on its
    own. **Explainable is not the same as proven safe**: no checksum is published, so the binary is not
    verifiable. It is also not needed and could not run here regardless — it is Windows-only and our
    exit is a Linux container on macOS — and the artifacts that made it interesting (the Lua modules
    and the lists) are already readable in the MIT-licensed `zapret-gui` repository. It was not fetched
    and must not be run on this machine; if it is ever required, that belongs in a disposable VM with
    the hash checked against an independently published one.
  - Net effect: this does not replace netzapret, it unblocks it — netzapret has import-ready profiles,
    `zapret-gui` has the assets those profiles lacked. The order of work is now (a) extend our parser
    (`--skip` and friends), (b) take the Lua modules and lists and stub the few remaining list names,
    (c) only then measure, since neither netzapret's presets nor `zapret-gui`'s приёмы have ever been
    measured in our container.

- **Inventoried the unpacked ZapretGUI installer and answered whether to add its strategies.** The
  maintainer downloaded and installed `Zapret2Setup_21_1_1_7.exe`; its tree is at
  `~/Dev/zapretgui/exe_Zapret/Stable/`. The containing checkout is the ZapretGUI **source**
  repository (`git.zapret.moe/zapretdiscordyoutube/zapretgui`, `4ee81652`), **MIT © 2025-2026
  censorliber** — so vendoring is permitted. Nothing from the tree was executed; only read.

  - **Inventory** (631 files, 137 MB): `lists/base/` 417 domain/subnet lists (2.7 MB); `bin/` 92 blobs;
    `lua/` 21 modules; `presets/winws2_builtin/` **107 zapret2 presets** (3 556 `--new` profiles);
    `presets/winws1_builtin/` **149 zapret1 presets**; `windivert.filter/`; and `exe/Monkey64.sys`,
    the WinDivert driver.
  - **Every gap listed earlier is now closed.** `lists/base/` carries `git-zapret-moe.txt`,
    `githubusercontent.txt`, `ipset-russia-youtube-rtmps.txt`, `static-whatsapp-net.txt`,
    `ipset-amazon.txt`, `ipset-cloudflare.txt`, `russia-blacklist.txt`, `ntcparty.txt`; `bin/` carries
    `tls_clienthello_sberbank_ru_v2.bin`; `lua/` carries the four missing desync functions
    (`hostfakesplit_multi`, `tls_multisplit_sni`, `diag_once`, `tls_aggressive`). **Netzapret's presets
    go from 1/17 resolvable to 13/17.** The remaining four (Universal V8/V9/V10, V11 Lite) are blocked
    only by `nz-*` lists — netzapret's own generated names, absent from its repository and from this
    installer alike.
  - **The 107 zapret2 presets already pass our parser.** Every flag they use is in `KNOWN_FLAGS`
    (`z2preset.rs:86`) — including `--in-range`, `--hostlist-domains` and the `--wf-*` set; `--skip` is
    not needed here, it is netzapret-only. They ship with their own assets, so nothing is missing.
    **But 12 of their desync functions are not in bol-van**: `hostfakesplit_multi` (116 call sites),
    `tls_multisplit_sni` (57), `circular`, `multisplit_tls`, `tls_aggressive`, `tls_fake_flood`,
    `tls_fake_simple`, `tls_split_gentle`, `tls_fake_split`, `tls_disorder_gentle`,
    `tls_fake_disorder_gentle`, `discord_urgent_sni`. Split: **74 presets run on bol-van functions
    alone; 33 need five ZapretGUI Lua modules**, which our compiler cannot yet load — it emits exactly
    two `--lua-init` entries, so those would silently do nothing until a function→module map exists
    (zapret-gui calls its equivalent `_EXTENSION_LUA_FILES`).
  - **Novelty measured by content, not by file count.** Comparing sets of `--lua-desync` sequences:
    our 19 presets yield 28 distinct recipes, the 107 yield **203, of which 175 are new to us**. But
    **all 19 of our preset names also appear among the 107** — our Flowseal corpus is a strict subset of
    this family, not something parallel to it. **55 presets both run on bol-van functions and carry
    recipes we do not have**; that is the safe first batch.
  - **Why adding all 107 would be wrong.** 91 of them contain three or more `fake` calls and fakes break
    under a tunnel (`ADR-0041`; netzapret's `RecipeCatalog.cs` says the same), so most of the batch is
    expected to fail in our configuration and we cannot tell which in advance. `ADR-0087` already priced
    "more is better" without measurement: upstream won three of four arms and the 9/9 headline did not
    reproduce. And the size is a decision, not a side effect — the pack is 110 275 B today and is
    embedded with `include_bytes!`, while these 107 alone need ~2.1 MB of new lists, ~1.13 MB of presets
    and ~190 KB of Lua, roughly +3.4 MB on the binary.
  - **Recommendation: yes, but in measured batches — first the 55 bol-van presets, sweep them, keep what
    actually raises the score, and only vendor the Lua modules if the survivors need them.** The 149
    `winws1_builtin` presets are a separate job for the zapret1 importer (`batconv`); they use
    `--dpi-desync=`, not `--lua-desync=`.
  - **On the installer's reputation**, upstream settles it in its own `docs/virus.md`: the antivirus
    complaints are about **WinDivert** (present here as `exe/Monkey64.sys`), and the project publicly
    offers money to anyone who proves an actual virus. That matches the assessment recorded above — a
    false positive, explained. The caveat still stands that the release publishes no checksum, so the
    binary remains unverifiable; it is also unnecessary now, since everything we wanted from it is
    readable on disk under MIT.

## Unreleased — iteration 29

- **The strategy list reads `general ALT11 [flowseal]` instead of `flowseal-z2-general-alt11`, and the
  two strings are now deliberately different** (`ADR-0085`, working doc
  `docs/working/nekotui-rs-iteration-29-working.md`).

  - `ADR-0081` had made one string serve two jobs: the spec's `name` *was* the slug. The list then
    spelled the engine twice — once as the `1`/`2` badge §8.1 already renders, once inside the name —
    and put the source first, which is the end a reader does not scan for. `PresetSource::display_name()`
    now builds `<upstream name> [<source>]`, and the slug stays `<source>-<engine>-<upstream name>`.
  - **The slug is untouched on purpose**: it is what `pack install` reconciles against, so moving it
    would turn every installed row into a new strategy. `curated.toml` is unchanged; a re-install
    classifies the rows as `replaced` (the comparison normalises the strategy `id` away), rewrites
    `ir_json` and resets `test_outcome` / `last_test_at`.
  - The pack record's `name` is read back out of the spec rather than from the curated entry, so the
    record and the spec cannot drift; `scripts/verify-static.py` asserts both halves.
  - **Consequence to know:** a slug is no longer a `--strategy` selector. `resolve` accepts an id, an
    id prefix or an exact name, so `flowseal-z2-general-alt11` used to resolve only because the two
    strings were equal. Say the word if slugs should stay resolvable — that needs the slug carried on
    the summary row.

- **Fixed: repeated `--hostlist` / `--ipset` flags were overwritten, not accumulated.** `nfqws2 --help`
  says «multiple hostlists allowed» / «multiple ipsets allowed», and a profile matches when *any* of
  them matches, so a second `--hostlist` adds a way to match. The parser assigned, keeping only the
  last line — which is how the vendored `general ALT11` lost 10 of the 11 hostlists of its `p6`
  profile (Discord, Facebook, Instagram, Twitter, Roblox, itch, soundcloud, rutracker, rutor, other:
  all shipped in the pack, none reachable). Now extended, with a regression test; the pack grew from
  49 to **59 assets** (hostlists 6 → 16) and the golden IR was regenerated.

- **Measured: why no zapret2 strategy unblocked YouTube, and what does.** Isolated A/B on the exact
  exported bundle, two runs each, 9 endpoints: exact export **0/9**; `+ --out-range` **0/9** (so the
  range was never the fix); `p7` alone → `multidisorder` **5/9**; `p4+p5+p7` → `multidisorder`
  **9/9, 4/4 groups clear**. The order matters because `nfqws2` takes the first matching profile, and
  `p4` (`googlevideo.com`) and `p5` (`youtube.txt`) match before `p7`. What breaks everything is the
  **direct `fake`** whose only fooling is `tcp_ts=-600000`: it kills even *unblocked* traffic (Google
  and Cloudflare go to `000`). `netzapret` says the same thing from its own measurements —
  «под туннелем подделки ломаются» — and its catalog carries the very recipe that measured 9/9,
  `multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1`.
  **The recipe change is not applied**: it edits 19 vendored presets and breaks the «No flag was
  reordered, renamed or dropped» promise in `fixtures/zapret2/README.md`, so it is a decision, not a
  bug fix. Three options are written up in §8 of the working doc.

## Unreleased — iteration 28

- **The setup recipe now installs both engines: `zapret-ctr-setup` runs `import` (the 22-strategy
  Flowseal-1 corpus) *and* `pack-install` (the 19-strategy zapret2 pack), so one command leaves the
  database holding 41 strategies across `nfqws` and `nfqws2` — the gap the maintainer hit, where the
  virtual group showed only z1** (working doc `docs/working/nekotui-rs-iteration-28-working.md`).

  - **Nothing in the data path was missing; only the composition was wrong.** A zapret2 strategy is an
    ordinary row in the `zapret` group with `engine_family = 'nfqws2'`, and the strategy tester, the AUX
    pool (`+` / `Shift+N`), Primary and `export` all choose their target from `spec.engine` — one code
    path, not two. What was wrong is that `just zapret-ctr-setup` was `carrier + doctor + ctr build +
    ctr import + ctr status`, and `ctr import` is the `.bat` corpus alone, while `zapret pack install`
    was a separate manual command nobody's recipe called. `packaging/zapret-pack/README.md` said so out
    loud — «`zapret-ctr-setup` **does not** install the pack» — which is how the sentence was found.
  - **`pack-install` is a new script step, not a new code path.** `cmd_pack_install` in
    `scripts/zapret-ctr.sh` (and `Invoke-PackInstall` in the `.ps1` mirror) runs `in_home zapret pack
    install` — the *embedded* pack, so no network and no `--file`. `just zapret-ctr-setup` now calls
    `import` then `pack-install`, and a standalone `just zapret-ctr-pack-install home="package"` covers
    a repeat install.
  - **Measured end to end on a fresh home.** `zapret import` → 22 strategies; `zapret pack install` →
    `добавлено 19, заменено 0, без изменений 0` (49 assets); a second run adds nothing, replaces
    nothing and leaves 19 unchanged; `zapret list` → `catalog 41 strategies in 1 group` and
    `engines 22 nfqws (zapret 1) + 19 nfqws2 (zapret2)`; SQLite by family → `nfqws1|22`, `nfqws2|19`.
    41 = 22 + 19, and both families now sit in the same virtual group.
  - **The false README sentence is gone rather than left to rot**, and `scripts/verify-static.py` now
    asserts the composition so it cannot silently regress: both halves present in both scripts, the
    justfile recipe, `import` ordered before `pack-install`, and the absence of that sentence.
  - **Not done, and recorded as a limitation rather than a stub:** handbook §20.3's «install the pack
    once on the first run of a new version». The marker needs no migration (it is «a row whose
    `provenance.pack_id` is `EMBEDDED_PACK.id`»), but a startup write whose failure has no surface was
    judged worse than its absence. `zapret-ctr-setup` and `zapret-ctr-pack-install` are the two
    supported ways in.

- **WARP is finished and hidden behind a default-off `warp` Cargo feature, because the live
  measurement says it cannot help on this network** (ADR-0084; `docs/architecture/warp-w0-findings.md`).

  - **Why a flag rather than a deletion.** W-0 measured the tunnel's own egress to be blocked here: `h2`
    reaches `Connected to MASQUE server` and the stream is then dropped, `h3` never connects, and a
    sweep of ports `2408/500/1701/4500/8443` gives `warp=on` nowhere. So the feature cannot be
    recommended and must not be reachable by default. It is not deleted because the subsystem is
    complete and correct and the measurement is a property of one network, not of the code — which is
    why the removal criteria are «a measured passing network» and «deletion», not a date.
  - **What the feature gates** is the *subsystem*: `domain::warp` and the `Event`/`ErrorCode`/
    `OperationKind` variants it owns; `store::warp` and its five actor commands; `runtime::warp` and
    its single coordinator line; `control::warp` with the service fields, the actor spawn and the event
    bridge; the eight `/v1/warp*` routes and their wire types; the `w`/`W` keys with the header
    indicator and the `W` window; `nekotui warp`; and `nekotuid`'s resolver.
  - **What it deliberately does not gate** is the inert plumbing that unconditional code depends on:
    `neko_platform::paths`' warp paths, `ports::warp_port` with `MAX_BASE_PORT`, and migration `0012`.
    Gating the port would make the **size of the AUX port block depend on a build feature**, and gating
    the migration would fork the schema across three binaries that share one database.
  - **`dep:p256`** keeps the one WARP-only dependency out of the default graph *and* stops cargo from
    inventing an implicit `p256` feature. Measured: `neko-runtime`'s unique-crate count is **156**
    default against **172** with `--features warp` — 16 crates removed from the default build.
  - **One join point needed real care.** The help overlay, the input registry and the header all
    iterate the key table, so the two WARP rows moved out of the `BINDINGS` array literal into a
    `WARP_BINDINGS` constant that is `&[]` without the feature, joined by `bindings()`. An attribute on
    an array-literal element is not accepted, and leaving the rows in place would advertise two keys a
    default build cannot dispatch.
  - **Verified behaviour-preserving, not merely compiling.** `cargo test --workspace --features warp`
    reproduces HEAD's default test surface exactly — **987 passed / 6 failed / 2 ignored on both
    sides** — while the default build reports **884 / 2 / 1**, losing exactly the 103 passing, 4
    failing and 1 ignored WARP tests. The 6 remaining failures are environmental on both sides and were
    reproduced at `eb8109c` with `git stash`: the sandbox refuses `/bin/ps`, which is how
    `neko_platform::ProcessIdentity` answers on macOS (2 in `neko-platform::identity`, 4 in
    `warp::engine`).
  - **Both configurations are gates, not an afterthought.** `just verify-fast` gained a second
    `cargo test --workspace --locked --features warp`, and `warp-check` / `warp-live` gained
    `--features warp` — without it the filter matches nothing and the recipe reports success after
    running zero tests. CI's existing `--all-features` already exercises the enabled configuration.
  - **Not run, and said so:** every Docker path — `just zapret-ctr-setup`, `zapret-ctr-build`,
    `zapret2-lint` — because Docker is unavailable on this machine and colima is down; `shellcheck`,
    which is not installed (`sh -n scripts/zapret-ctr.sh` was run instead); and W-5's three-OS
    acceptance, which is moot while W-0 stands negative. The release archive still carries `bin/usque`
    regardless of the Rust feature, so a build without `--features warp` ships an engine nothing can
    start — recorded in ADR-0084's consequences and tied to its removal criteria.

## Unreleased — iteration 27

- **W-4 is built: WARP has a surface — a `nekotui warp` CLI, eight `/v1/warp*` routes, the `w`/`W`
  keys, a header indicator and a `W` window — and the live W-0 measurement was finally run**
  (ADR-0083; the zapret2 + WARP foundation handbook §5, W-4).

  - **A real defect, found by the live run: the sidecar never started.** `spec::render` builds
    `argv = ["socks", "-b", …]`, where `argv[0]` is the engine's *subcommand* and the caller already
    chose the binary — but `RunningWarp::start` passed `&launch.argv[1..]`, dropping `"socks"`. Every
    real start therefore ran `usque -b 127.0.0.1 …` at the root command and died with
    `Error: unknown shorthand flag: 'b' in -b`. W-2's fake-engine test could not see it: the shell
    stub printed a banner and listened regardless of its arguments. Fixed to `&launch.argv`, and
    `WarpLaunch::argv`'s documentation now names `argv[0]` as the subcommand.
  - **The live W-0 measurement, run against the pinned engine.** This product's own `warp::register`
    succeeds through `api.devices.cloudflare.com` and writes `account.json` 0600; `usque`'s own
    registration host `api.cloudflareclient.com` is **blocked** here (TLS handshake timeout), which is
    the measured reason registration is ours. The sidecar binds its SOCKS port on both transports;
    `h2` reaches `Connected to MASQUE server` and the network then drops the stream, `h3` never
    connects, and a sweep of ports `2408/500/1701/4500/8443` gives `warp=on` nowhere. **Negative for
    this network** — a block on the WARP endpoint, not a bad account — recorded in
    `docs/architecture/warp-w0-findings.md` §9.
  - **`ADR-0083`: the variant table lists the engine's transports.** W-0's rule («`VARIANTS` holds
    only variants that reported `warp=on`») left the table empty, which disabled WARP on *every*
    machine until the person who pinned it happened to sit on a cooperating network. The rule was
    guarding against a false `Up`, which rule §22.18 already prevents at the probe; so `VARIANTS` now
    lists `h3` and `h2`, and the measurement rule lives where it can be enforced —
    `warp_state.last_ok_variant` is written only by a probe that saw `warp=on`.
  - **`nekotui warp …`** — `status`/`doctor`/`test`/`setup`/`forget` build a service with **no**
    coordinator (the actor with `runtime: None`), so they answer while a TUI runs; `up`/`down`/`toggle`
    need a running `nekotuid`, because the sidecar belongs to the runtime owner (§7.4) and one started
    by a CLI would stop when the CLI exited. `--json` is stable, and `warp status` waits for the
    actor's first composed snapshot rather than reporting the constructor's file-only one.
  - **The wire and the keys.** Eight routes (`/v1/warp`, `/setup`, `/up`, `/down`, `/toggle`, `/test`,
    `/doctor`, `/forget`) with `WarpSetup`/`WarpDoctor` now `Serialize`; the setup handler is where the
    explicit TOS gate lives. `w`/`W` map alongside `z`/`Z` (and `ц`/`Ц`), the header draws
    `w`+marker+variant+`PRIMARY`, a read-only `W` window explains an unavailable channel, and
    `Event::WarpStateChanged` now repaints instead of being an exhaustiveness placeholder.
  - **Z2-4 part: the strategy cell carries the engine badge `1`/`2`** (`strategy_name_cell`), so a
    mixed z1/z2 list is legible in one cell. The `engine:` search filter was **not** added: the list
    has no query tokenizer, and §14.3 says the badge suffices until it does.
  - **Z2-5 part: the pack is embedded and installable with no argument.** `neko_control::EMBEDDED_PACK`
    is the committed `pack-v1.jsonl.deflate` via `include_bytes!`, and `nekotui zapret pack install`
    without `--file` installs it. Verified end to end on a fresh home: 19 `nfqws2` rows in the
    `zapret` group, second run `0/0/19`.
  - **A blocking defect the maintainer's own question exposed: none of the 19 vendored zapret2
    strategies could have started.** `referenced_assets` — the one function that answers «which files
    does this strategy need» — walked only the **zapret (nfqws1)** IR shapes (`spec.hostlists`,
    `spec.payloads`, `spec.profiles`). A zapret2 strategy keeps its blobs and its per-profile filters
    under `spec.nfqws2`, so for a z2 spec it returned exactly the four top-level hostlists: **4 files
    out of 53**. `exit::plan` takes its list from there, so `zapret export --all` wrote 19 complete-
    looking bundles that each named files they did not contain — `ipset-exclude.txt` (12 strategies),
    `ipset-dns.txt` (7), `netrogat.txt` (5), `list-exclude.txt` (2), plus the 45–50 blob payloads the
    image does not ship. zapret2's own loader answers a missing hostlist with `exit_clean(1)`
    (`nfqws.c:3253`), so the engine would have died on arrival in all 19, while every command reported
    success. The IR was never wrong and the bytes were never missing from the pack
    (`fixtures/zapret2/assets/lists/` has all four files); one branch of one walk was.
    `referenced_assets` now walks the zapret2 program too — `Nfqws2BlobSource::Asset` blobs, then each
    profile's filter through a shared `collect_filter_assets` helper, since `Nfqws2Profile::filter` *is*
    the z1 `FilterSet`. **After the fix, 19 of 19 bundles are self-consistent** (54–59 assets each).
    Recorded in `docs/architecture/zapret2-export-assets-findings.md`.
  - **`forget` reported the account it had just deleted.** `WarpService::forget` removes
    `account.json`, clears the state row, and then returns `reported()` — which composes from the
    snapshot the **actor** last published, and the actor recomposes only on its health tick. So
    `nekotui warp forget --yes` printed `registered: true` for a machine whose account file was gone,
    and the TUI header carried the same stale fact for a tick. New `TunnelEngine::refresh` asks the
    actor to recompose and publish now; `setup` and `forget` call it before reading, so the actor stays
    the single publisher of every fact. Pinned by a test whose fake engine recomposes from the file the
    way the actor does — reverting the fix fails it.
  - **The live test was measuring the wrong thing, twice.** `crates/neko-runtime/tests/warp_live.rs`
    resolved a relative `NEKOTUI_USQUE` against the *package* directory (cargo runs an integration test
    with `crates/neko-runtime` as its cwd), so the recipe's own `dist/darwin-arm64/bin/usque` did not
    exist; and it counted a sidecar as "started" by checking that the error text did *not* contain
    `"exited during startup"`, which a missing binary does not produce — so **two spawn failures were
    counted as two started sidecars** and the test passed while the engine had never run. The path now
    resolves against the workspace root and the outcome is an enum (`Attempt::Started` /
    `Attempt::DidNotStart`). Verified in both directions: the fixed test fails on a missing binary and
    passes with the real one.
  - **Not run, and said so:** every Docker path — `just zapret-ctr-setup`, `zapret-ctr-build` and
    `zapret2-lint` — because Docker is unavailable on this machine and colima is down. That is also the
    reason the zapret2 asset defect survived iteration 26: `zapret2-lint` is the only check that starts
    the engine, and it never executed.

## Unreleased — iteration 26

- **Z2-3 is built: 19 zapret2 strategies ship in a reproducible pack, and the two maintainer questions
  from iteration 25 have measured answers** (ADR-0081, ADR-0082; the zapret2 + WARP foundation
  handbook §5, Z2-3).

  - **`neko-import::zapret::z2preset` parses a `winws2` preset into the IR, and `…::pack` gates it.**
    The parser has two entry points because a gate must be able to *refuse* a strategy whose assets are
    missing: `scan()` answers «what would this preset need?» without resolving anything (the Lua names
    it calls, the files a desync argument actually references, the direction, the capture window), and
    `parse()` is the strict one that resolves. Resolving first and gating afterwards would make the G6
    gate — the one that exists to report missing assets — unreachable.
  - **Eight gates, and only one of them excludes.** G1 syntax, G2 pinned-Lua functions, G3 direction,
    G4 window width, G5 identity, G6 assets, G7 size, G8 allowlist. G6 excludes the strategy and prints
    a table naming every missing file; the rest refuse the build, because a converter that cannot read
    an allowlisted preset is a bug to fix rather than to skip.
  - **Two measurement-driven rules that the handbook does not contain.** (1) A blob declared but never
    *referenced* is not a requirement: the corpus declares ~55 `--blob=` lines and opens ~8, and the
    earlier count of «42 missing blobs» was counting declarations. Only what a `--lua-desync` argument
    names needs bytes on disk. (2) Blob names the engine provides (`fake_default_tls`,
    `fake_default_http`, `fake_default_quic`) and names `lua/custom_funcs.lua` creates
    (`fake_zero64`, `fake_unknown_256`) are not files. The first three are now a domain-level constant
    and a new `Nfqws2BlobSource::Engine` variant the compiler emits nothing for; the second pair fails
    G2, because that module is not in the image's pinned `lua/`.
  - **A parser rule the corpus forced: `--new` separates profiles, `--name` does not begin one.** The
    vendored corpus names **none** of its profiles, so a parser that required a name would have
    rejected all 19; an unnamed profile gets a synthesised positional name (`p1`, `p2`) because the IR
    needs one and the engine's `--name=` then carries it.
  - **The pack is a reproducible artifact, and the thing that made it reproducible was a single field.**
    `ZapretStrategyId::new()` is a UUIDv7, so the id differed on every build and two builds differed
    first at byte 80 319. The id is now derived from the slug (SHA-256, first 16 bytes, stamped as a v8
    UUID): same inputs, same 102 707 bytes, and `just zapret-pack-check` is the statement CI can run.
  - **`xtask zapret-pack` and `xtask zapret-pack-check`, plus `just zapret-pack-build` /
    `just zapret-pack-check`.** Both read the committed fixture corpus, so neither downloads anything;
    the two arguments exist for re-vendoring from a fresh checkout. The build also writes the golden IR
    (`fixtures/zapret2/ir/<slug>.json`, 19 files) and the check compares it against a fresh build in
    both directions, because it is derived from the same build as the pack and a stale one is a lie
    about what the pack holds.
  - **The source pivot is a measurement, not a preference.** Handbook §1.4 assigned the presets to
    ZapretGUI and its assets to the ZapretGUI *installer*. Both halves failed measurement: the
    `21.1.7.5` installer (36 MB, sha256 matching the published `.sha256`) is Inno Setup 6.7.0 behind a
    custom loader that neither `innoextract` 1.9 nor `7z` will open — the old release fails identically
    — and even with it, the 21 ZapretGUI presets that pass every gate all need three list files
    (`git-zapret-moe.txt`, `discord-media.txt`, `google-backend.txt`) that exist in no checkout on this
    machine. `zapret2-youtube-discord@7d5aec1` carries the same Flowseal `general*` lineage **self-
    contained**: 21 of its 70 presets pass every gate with no missing asset at all, and 19 are the
    handbook's MVP allowlist. The cost is stated rather than hidden — `BuiltinVersion 2.11` and six
    `--lua-init` modules against ZapretGUI's `2.42` and eight — and it is recorded in
    `upstream/zapret2-youtube-discord.toml` and in ADR-0081.
  - **Naming is now a rule, not a convention** (ADR-0081): `<source>-<engine>-<upstream name>`, slug =
    the vendored file name = the strategy's displayed name, lowercase ASCII `[a-z0-9-]`. The engine
    stays in the slug only to separate two upstream presets of one lineage, because the stored engine is
    the `engine_family` column and a slug is identity for `pack install`. A curator cannot mistype it:
    the builder refuses an entry whose slug does not match its own name.
  - **`just zapret-ctr-setup` is untouched and still means what it meant.** It converts the z1 `.bat`
    corpus into the `zapret` group; the pack installs into the same group from the other side. The two
    are additive — the pack reconciles by `provenance.slug` and touches only rows whose provenance is
    `Pack`, and the imported rows keep their ids — and one source of truth per tier:
    `just zapret-ctr-setup` for z1, `just zapret-pack-build` for z2.
  - **Thirty-three new tests**, including the invariant that is easy to get wrong and invisible when it
    is: the pack carries one copy per **digest** (52 fixture blobs, 41 distinct digests — eleven are
    byte-identical aliases), and it is safe only because the catalog is content-addressed and the exit
    materialises every referenced *name* out of it. The vertical slice asserts that every asset name a
    packed strategy references is readable after an install.

- **The second maintainer question is answered by an ADR and no code:** WARP is one `usque` sidecar on
  a computed loopback port with an ordinary SOCKS row in group `WARP` — the handbook's model, which
  already gives the «dedicated aux socks port» the maintainer asked for, because `+` / `Shift+N` on
  that row are the ordinary AUX listeners. Measured in `usque` v4.2.1's own `--help`: several proxy
  modes exist but they are modes of *one* tunnel reading *one* `config.json`, so «parallel WARP» is not
  a feature. No new port pool, no new `ServerSpec`, no coordinator change (ADR-0082).

- **Not verified, and said so:**
  - **ZapretGUI is not vendored, and that is the finding, not an omission.** Nothing outside the
    Flowseal `general*` lineage in any corpus the vendoring collection holds passes the gates today;
    the counts per corpus are in `packaging/zapret-pack/README.md`. Netzapret's `Universal V5–V11` fail
    G2 (`hostfakesplit_multi`, `tls_multisplit_sni`, `tls_aggressive` are that project's own Lua), then
    G4 (a `443-65535` window is 65 094 ports against a 10 000 cap), then G6 (24 of `Universal V10`'s 62
    lists are not in its own checkout). Lifting G2 or G4 is an ADR, not an allowlist edit.
  - **`zapret2-lint` — the real `--dry-run` of every packed strategy on a live image — has not run**;
    it needs the container image, and building one needs the carrier. `just zapret-ctr-setup` remains
    the command that prepares it.
  - **A live registration and `warp=on`** — unchanged since iteration 22; `VARIANTS` stays empty.

## Unreleased — iteration 25

- **`w` is now a feature rather than a plan: the WARP control layer, the `w`/Primary algorithm, and
  exactly one line in the coordinator** (ADR-0080; the zapret2 + WARP foundation handbook §5, W-3).
  W-1 and W-2 built the account and the sidecar. What was missing is the layer that owns them — and
  with it, the first place WARP is visible in the product at all.
  - **The `w` sequence is driven end to end by a test**: Primary A → WARP → A, with
    `previous_primary` never holding the WARP row, a failed restore leaving the **sidecar running**
    (rule §22.16 — the emergency channel is never removed from under the only path to the internet),
    and a user who moved Primary by hand not being dragged back (handbook §7.3's last paragraph).
  - **Two seams instead of a weakened rule.** `TunnelEngine` and `PrimarySwitch` are traits, and
    `impl PrimarySwitch for AppService` delegates to the **public** `AppService` methods, so rule
    §22.14 (“WARP reaches the Primary only through the public surface”) holds literally rather than by
    review comment. `VARIANTS` is still empty by the W-0 rule, so a production `w` still refuses —
    and a test drives that refusal too, so the seam is not a way to quietly succeed.
  - **`warp_state` is a singleton with no secret in it** (migration `0012`, schema `11` → `12`,
    `CHECK(id = 1)`). Rule §22.11 is asserted against the **schema**: a later migration that added a
    `token` column would otherwise ship into every backup silently. An upgrade from v11 creates the
    row and nothing else.
  - **One writer of the row.** `ensure_row` lives in `neko-store`, is idempotent, heals a row the
    user deleted, and repairs a hand-edited port **while keeping the row's id and its traffic
    counters** — a re-created row would lose the accounting the user can see. The WARP row is an
    ordinary row in an ordinary group, which is what makes rule §22.13 true by construction instead of
    by discipline.
  - **The sidecar keeps out of the TUN route it exists to rescue** — the whole of WARP in
    `coordinator.rs` is `runtime_process_paths.push(warp.path…)`, and the count is a static assertion,
    because a second WARP branch there would be an ADR rather than an edit (rule §22.15).
  - **Three defects the gates found, all fixed rather than worked around.** (1) `verify-static.py`'s
    Rust delimiter scanner could not parse a lifetime — its lookahead treated `fn up<'a>(&'a self…`
    as a character literal, swallowed the `(`, and reported valid code as unbalanced; it now matches
    only real literal shapes and still catches a deliberately broken file. (2) The §22.14 store scan
    flagged the rule's **own** guard test, which names `private_key` in order to assert its absence.
    (3) Handbook §7.3 п.4's write-ahead was implemented as an **erase**, so a `w` after a `Failed`
    phase forgot where the user came from and the following `w` OFF disconnected them instead of
    restoring their server. “Skip the write” now means skip, not forget, and a test pins it — the same
    test that proves rule §22.17 (`Failed` never moves the Primary).
  - **A precondition was re-measured and iteration 24's number was wrong.** ZapretGUI presets resolve
    **129/129** for their lists and **23/129** for their blobs, not “0 of 129”: the earlier figure
    matched on basename where presets reference `lists/amazon.txt`. The 42 missing blobs exist only in
    the published release archive, not in the sources repository — so Z2-3 is **no longer blocked
    outright**, though which source supplies the preset lists is a maintainer decision and is recorded
    as one rather than chosen quietly. The upstream host `git.zapret.moe` answers from here
    (API 200 in 0.66 s, `main` at `77692524…`), and it is **not** GitHub: any future fetcher must
    probe availability first and pin the archive by tag **and** sha256, so a blocked host blocks a
    refresh rather than a build.

- **Not verified, and said so:** a live registration and `warp=on` — unchanged since iteration 22.
  `VARIANTS` stays empty, so **every production `w` still answers `WarpUnreachable`** before anything
  is created, and the golden config fixture still does not exist. The WARP UI, the `w`/`W` keys and
  the notices are W-4.

- **Gates:** `fmt` clean; workspace `check` clean; **954 tests pass** with one failure that is
  environmental and pre-existing (`tun_bypass` needs a container-router interface; `colima` is down);
  the three touched crates report **zero** clippy findings in this iteration's files (workspace-wide
  `-D warnings` was already red at the base commit); `verify-static.py` **160 passed / 1
  pre-existing** (“generated build caches” flags `dist/`, `target/` and `.git`, which exist in any
  working tree); `upstream-check` reports every pin current; both packaging smokes PASS.

## Unreleased — iteration 24

- **`bin/usque` ships in the release archive, and the launch that reads it was run against the pinned
  binary** (ADR-0079; the zapret2 + WARP foundation handbook §5, W-2). Iteration 23 left the engine
  pinned but unpackable — it said so itself, in this file. A packaged install could not register, and
  the changelog was advertising a WARP feature the installer never opened.
  - **The member list is one fact in five places, and all five now agree**: `xtask package` stages it,
    `scripts/archive-release.py`'s `REQUIRED_MEMBERS` and `scripts/verify-release-bundle.py` require
    it, `scripts/install.sh`/`install.ps1` copy and `chmod 0755` it and export `NEKOTUI_USQUE` beside
    `NEKOTUI_XRAY`, and `scripts/run-package.sh`/`.ps1` refuse a bundle without it. `scripts/test-release-packaging.sh`
    proves it end to end — five fabricated platform bundles through the real archivist, then the
    generated installer unpacking one and launching the stub with `usque=` set. `verify-static.py`
    holds the same five-way agreement as a named assertion, so removing it from any one of them fails
    the static gate instead of the release.
  - **A release-blocking defect that was already there.** That smoke failed on its first run, and not
    on `bin/usque`: `verify-release-bundle.py`'s `METADATA_FILES` never learned about
    `install-zapret{,.sh,.ps1}` when they were added, so `checksums.txt` had three entries the checker
    did not expect and **the release workflow's assembly job would have failed on every release** —
    a `required`-list check that only ran on the assembled bundle, i.e. never in CI. Fixed by naming
    the seven assets `prepare-release-metadata.sh` actually hashes.

- **`spec::render` is a pure function, and the file it writes was read by the engine it is for.**
  The gate that mattered here is not ours: our tests read our own code. So the rendered `config.json`
  was handed to the pinned `usque` v4.2.1 —
  `SOCKS proxy listening on 127.0.0.1:19999`, `lsof` confirms the bind, `Tunnel idle. Waiting for
  outbound activity…`. The document is ten fields plus this product's `created_at_ms`, and the extra
  key is ignored rather than rejected (measured: strict decoding would have exited before the
  listener appeared). `warp-w0-findings.md` §8 records the run, including that a truncated SEC1 key
  dies in `x509.ParseECPrivateKey` — iteration 23's finding seen from the other end.
  - **Both tunnel addresses are parsed before the listener, and an empty one is a dead start**, six
    runs recorded as a matrix in `warp-w0-findings.md` §8.2: `Failed to parse IPv6 address:
    ParseAddr("")` and the IPv4 twin. `-F/--no-tunnel-ipv4` and `-S/--no-tunnel-ipv6` are what the
    engine itself offers for a family an account has no address in, and they were **not** in the flag
    list §4 wrote down from the source. `render` now emits them for the missing family — disabled,
    never invented — and refuses an account that has neither, because `-F -S` starts a listener over a
    connection that cannot be made and would call itself ready. The argv for an account with both
    families is still exactly handbook §6.2's formula; ADR-0079 carries the amendment.

- **The sidecar half of W-2, and the two rules it holds.** `engine.rs` owns the process:
  `config.json` (mode `0600`, holding the private key) is removed on every exit including the error
  paths, and `run.pid` records the pid **and** the process's creation identity — a start-up sweep
  kills a recorded process only when both match, because a recycled pid belongs to something else on
  the machine. Readiness is deliberately two questions: `wait_ready` answers "alive and the port
  accepts a connection", `probe` answers "tunnelled", and neither says `Up` alone (rule §22.18).
  `probe::parse_trace` keeps `off` (Cloudflare's honest "you are not on WARP") separate from `Error`
  (a body nobody can read), because collapsing them reports "not working" where the truth is "not
  measurable". `resolver.rs` searches the configured path, then `<install_root>/bin/usque`, then the
  `NEKOTUI_USQUE` override **only** when the binary is not a release build (ADR-0015 decision 7) —
  and `scripts/run-dev.sh` exports that override only when the file is there, since a `NEKOTUI_USQUE`
  naming a missing path is an error rather than "no engine".

- **`VARIANTS` is empty, and that is the measured state rather than an oversight.** The table holds
  only transports that reported `warp=on` at least once; no live registration has ever run, because
  running one creates a device on a third party's service. `variants_for` explains the emptiness,
  `warp up` answers `WarpUnreachable` with a detail that says why (gate G-8), and a test fails the
  moment an entry appears without a recorded measurement. ADR-0079 is what makes that table possible:
  a variant is a transport, so an entry can never carry a stale address of its own.

## Unreleased — iteration 23

- **the WARP account is ten measured fields, and the registration that writes it is tested against a
  mock rather than against a third party's account** (ADR-0078; the zapret2 + WARP foundation handbook
  §5 W-1). Iteration 22 read the pinned `usque` source and reported what `config.json` really holds.
  This iteration turns that report into code — the account type, the port it needs, the file, and the
  two-step registration — without the one action nobody here is authorised to take.
  - **`WarpAccount` is the file `usque` actually writes**: ten fields, **no `license`**, plus the four
    `endpoint_*` values — two of which are *client constants* (`162.159.198.2` and `""`), not answers
    from the API, and are named as such in code so a reader does not go looking for the request that
    produced them. `is_usable()`/`unusable_because()` answer "what stops this account from working",
    which is a different question from "does the file exist": `WarpSnapshot::is_absent_without_account`
    keeps the two apart, because the first is answered by setup and the second by a key rotation.
  - **`upstream/usque.toml` pins usque v4.2.1 twice over, on five platforms** — archive digest *and*
    member digest, each cross-checked against what the GitHub API independently reports. `xtask usque`
    fetches and verifies it, `upstream-check` reports `usque: pinned=4.2.1 latest=v4.2.1`, and
    `just upstreams` now fetches sing-box, xray and usque in one recipe. **W-2 must still add
    `bin/usque` to the release archive** (`archive-release.py`, `verify-release-bundle.py`,
    `install.sh` — three files, one change); until it does, a packaged install cannot register, and
    this changelog is claiming a feature the installer never unpacks.
  - **the registration protocol runs against an axum mock, not against Cloudflare.** Success, host
    failover on timeout, a 400, a body that is not JSON, a token that must not appear in any error, and
    `--via` through a SOCKS5 stub — six cases, none of which touches a third party's service. The TOS
    gate is checked **before a single byte leaves the machine**, so a refused TOS cannot produce a
    device registration even by accident.
  - **the host order is a decision, and it costs 5 seconds per request.** `usque` knows one host;
    handbook X5 specifies a failover starting at `api.devices.cloudflare.com`. Both were measured
    reachable. ADR-0078 picks the two-host chain and states the cost plainly, because a failover that
    hides behind "it retries" is a failover nobody budgets for.

- **fix: `p256`'s SEC1 encoder writes a key Go refuses to parse, which would have produced an account
  file our own code read and the engine rejected.** `p256::SecretKey::to_sec1_der()` emits SEC1
  *without* the `[0] parameters` element naming the curve, and `x509.ParseECPrivateKey` — the exact
  call `usque` makes when it loads this file — answers `x509: unknown elliptic curve`. Measured by
  running Go 1.27 against the crate's own output. `sec1_der_p256` now assembles the structure itself
  and is pinned byte-for-byte against a vector produced by `x509.MarshalECPrivateKey`; the negative
  control (deleting the `[0]` element) was made to fail before it was made to pass. Every test in this
  project would have passed with the defect in place, because every test in this project is our code
  reading our code — the check that caught it is a *foreign program parsing our bytes*.

- **the handbook asks for a crypto dependency to produce a value nobody checks.** X5 specifies
  `x25519-dalek` for the step-1 `key`. `internal.GenerateRandomWgPubkey` is `base64(rand(32))` with no
  Curve25519 arithmetic — `curve25519` appears exactly once in the whole tree, as the string constant
  `KeyTypeWg`. Generating a *real* public key would send something different from what every working
  client sends, so the dependency is not added and the field is random bytes. `docs/architecture/
  warp-w0-findings.md` §7 records this and four other corrections (the field is `serial_number`, not
  `serial`; `endpoint_h2_v4` is a client constant; `usque version`, not `usque --version`, which
  exits 1; `cf_timestamp` is rendered in UTC and that is *unverified* against the API), each with a
  pointer to the code it landed in.

- **`redact()` scans the raw text instead of re-serialising the JSON.** `serde_json` sorts keys, which
  would reorder every diagnostic that mentions an account — a redaction feature that scrambles the
  thing it is redacting is worse than none. It masks the three secret fields, bearer tokens and long
  base64 runs, and deliberately does **not** mask hex digests: a redactor that hides the pin it just
  verified has removed the evidence instead of the secret.

- **the WARP port cannot collide with the exit's own aux range.** `ports::warp_port()` is
  `base + AUX_SLOTS + 1` and `MAX_BASE_PORT` dropped by one. The test that pinned the old ceiling was
  **corrected** rather than deleted — it was asserting a value that is now wrong, and deleting it would
  have hidden that the reserved range moved.

## Unreleased — iteration 22

- **the zapret2 engine actually runs: one exit image carries both engines, and the Lua the second one
  loads is pinned with it** (ADR-0076; the zapret2 foundation handbook §5 Z2-0). Iteration 21 could
  compile a zapret2 strategy and could not start one — no image had `nfqws2` or the `lua/` directory
  it loads. Nothing about the existing `nfqws`/`winws` paths changes behaviour.
  - **`upstream/zapret2.toml` pins zapret2 `v1.0.5.2` twice over.** The archive digest, plus a content
    digest for `binaries/linux-{x86_64,arm64}/nfqws2` **and for all six `lua/*.lua`**. The second pin
    is not redundant bookkeeping: upstream's published `sha256sum.txt` lists `binaries/` only, so
    archive-plus-member is the only second pin the Lua has. The manifest also records `[lua] compat =
    6` — the number `nfqws2 --version` prints and the number `packaging/zapret-pack/lua-index.txt`
    records — because a value compiled into Rust would turn every pin bump into a code change.
  - **the engine and its Lua are pinned *together* because the engine fails silently without them.**
    `nfqws2` resolves every `--lua-desync` name against those modules at start and says nothing when a
    name is missing. Measured on the pinned binary: `--dry-run` with
    `--lua-desync=totally_nonexistent_function` prints its banner, reports the profile count and
    **exits 0**. So a `--dry-run` lint cannot stand in for pinning the two artefacts together, and a
    binary from one release with Lua from another is an engine that runs and desynchronises nothing.
  - **`xtask zapret-engine --family 2`** fetches `nfqws2` and the six modules and verifies both;
    family 1's behaviour is untouched. **`xtask zapret-lua-index`** regenerates the committed
    function index from the fetched Lua — byte-identically, verified by diff — and `--check` is the
    form CI asks whether it is current. `upstream-check` now reports `zapret2` with its `lua_compat`,
    because a newer zapret2 at the same level is safe and a changed one is not, which a tag comparison
    alone would not show.
  - **the image carries both engines; the bundle says which one runs.** `nfqws2` and `lua/` land under
    `/opt/zapret2`, the path `neko-runtime::zapret::lua_index::CONTAINER_LUA_DIR` already names and
    every compiled `--lua-init` emits. `entrypoint.sh` picks the engine from the bundle's `engine`
    file — `nfqws` is the default when the file is absent, so an exit written before this behaves
    exactly as before — and **refuses an unknown name** instead of falling back. A catch-all would
    turn a corrupt bundle into a running exit executing the wrong engine for the chosen strategy, a
    state no other layer could detect.
  - **`scripts/test-zapret-entrypoint.sh`** runs the real entrypoint against fake engines: the default,
    each explicit engine, an unknown name, a z2 request against an image without `nfqws2`, and a
    missing `argv.txt` — 14 checks. It was made to **fail** first, by introducing exactly the
    catch-all branch it exists to catch.
  - **the image cache is keyed on the Lua too, and the banner is checked in the image.** Both build
    scripts key the cache on a digest of the whole `lua/` directory, so a Lua change at a fixed engine
    version rebuilds instead of reusing an image running new Lua against a compiled-in index. The
    build then runs the image's own `nfqws2 --version` and refuses to finish unless the printed
    `lua_compat_ver` matches the pin — the one check that can only happen where the platform is Linux
    by construction, and reported as such rather than assumed on a host that cannot run it.

- **fix: the `--out-range`/`--in-range` validator accepted tokens the engine rejects, and refused one
  it runs.** Found by running the compiler's own golden argv through the pinned `nfqws2`, which
  answered `invalid packet range value : d1` — a token our own test asserted as valid. Reading
  `nfq2/filter.c` (`packet_range_parse` / `packet_pos_parse`) and then measuring token by token
  against the binary showed the rule was wrong in both directions: a single `dN` is **not** a range,
  a bare letter is **not** a counter (`d`, `d-d`, `d1-d` all exit 1), and `b` is a valid direction
  letter the manual omits. `is_range_token` now matches the engine and carries the measurement as its
  documentation. Left alone this was a strategy that passes every gate, is written to a bundle, and
  dies at container start — the failure mode this whole track exists to remove.

- **W-0: the WARP spike, answered from the pinned `usque` v4.2.1 source rather than from the research
  document** (`docs/architecture/warp-w0-findings.md`). Three of its four questions are closed, and
  two of the handbook's own statements turn out to be wrong:
  - **`config.json` has no `license` field**, and carries four `endpoint_*` fields the handbook's
    `WarpAccount` does not have. `WarpAccount` must be rebuilt against the real layout — ten fields,
    `private_key` and `access_token` the secrets. A persisted WARP+ key has no upstream counterpart.
  - **`usque` knows one API host**, `api.cloudflareclient.com`, while the handbook specifies a
    failover starting at `api.devices.cloudflare.com`. Both hosts were measured reachable from this
    network and answer identically, so the ordering is a decision for W-1 to record, not an
    observation.
  - **the `socks` command line is confirmed**: `-c/--config` is a *persistent root* flag, so
    `usque socks -b 127.0.0.1 -p <port> -c <path> [--http2]` is right, and both transports share one
    SNI — the `VARIANTS` table W-2 must build is `{h3, h2} × {endpoint_v4, endpoint_h2_v4}`, not a
    list of hostnames.
  - **not verified, and said so**: `usque register` end to end and `warp=on` from a real tunnel. That
    creates a Cloudflare device on a third party's service, which this iteration is not authorised to
    do. The consequence is recorded rather than absorbed: the `VARIANTS` table has **no entries yet**,
    and `fixtures/warp/usque-config.golden.json` does not exist, so W-2's `spec::render` golden test
    has nothing to compare against until someone runs the spike.

## Unreleased — iteration 21

- **the zapret2 vertical's foundation: IR v2, a store projection, and a compiler that refuses what the
  pinned engine cannot run** (ADR-0077; the zapret2 foundation handbook). This is the first slice of the
  zapret2 work — `Z2-1` and `Z2-2` of the handbook's bootstrap sequence — and it is deliberately
  **additive**: nothing about the existing `nfqws`/`winws`/`zapretd` paths changes behaviour.
  - **a zapret2 strategy is an additive IR v2** (handbook §6.1). `ZapretStrategySpec` gains
    `engine: EngineFamily` (serde-default `Nfqws1`) and `nfqws2: Option<Nfqws2Program>`; the program is an
    ordered `--new` chain of profiles whose steps are `--payload`, `--out-range`, `--in-range` and
    `--lua-desync=<func>[:key[=value]]…`. `IR_SCHEMA_VERSION` is **not** bumped: a spec persisted before
    this change deserialises as the `nfqws1` strategy it was, and no stored `ir_json` is rewritten. The
    engine is a property of the strategy, not the machine — there is no global engine switch.
  - **the engine is a projection column, and the list path never parses the IR** (handbook §8.1).
    Migration `0011` adds `zapret_strategies.engine_family TEXT NOT NULL DEFAULT 'nfqws1'
    CHECK(engine_family IN ('nfqws1','nfqws2'))` and an index `(group_id, engine_family, sort_order,
    id)`. It is a plain `ALTER TABLE … ADD COLUMN`: the table is not rebuilt, foreign-key enforcement is
    not toggled, and an existing row reads as `nfqws1`. Schema version 10 → 11.
  - **`validate()` is the structural gate, on the write path** (handbook §6.1 V1–V6). Engine and shape
    agree in both directions; identifiers are `[A-Za-z0-9_]+`; an argument value carries no whitespace,
    `:` or `"` (the `argv.txt` word-split and the Lua `:` separator — the same constraint z1 already
    lives under); blob names are unique; the `blob`/`pattern`/`seqovl_pattern` arguments resolve to a
    declared blob or a `0x…` literal; and `--out-range`/`--in-range` match the manual's grammar.
  - **the compiler checks every Lua name against the pinned index** (handbook §9.2, decision Z9).
    `nfqws2 --dry-run` does **not** validate `--lua-desync` names, so a typo is an engine that starts,
    binds the queue and desynchronises nothing. `packaging/zapret-pack/lua-index.txt` is generated from
    the **pinned** zapret2 Lua (235 functions across six modules, `lua_compat=6`), committed, and embedded
    in the binary; the compiler adds `--lua-init` for `lib` and `antidpi` always and for `auto`/`obfs`
    only when used, in the fixed order upstream requires. A name absent from the index is
    `ErrorCode::ZapretLuaUnknownFunction` — its own code and its own hint — and a name from the `tests`/
    `pcap` debug modules is a plain refusal.
  - **the compile target follows the strategy, and one place writes the `engine` file.** `compile()`
    refuses a z2 strategy for any non-`Nfqws2Argv` target and a z1 strategy for `Nfqws2Argv`; `exit::plan`
    takes its target from the compiled config; and `exit::write` writes an `engine` file (`nfqws` or
    `nfqws2`, no newline) for **every** exit, z1 included, so the container has one format to read.
    `neko-control::zapret::exit_target_for(spec)` is the one place the choice is made from the strategy.
  - **what is checked, and what is not.** `cargo check --workspace` (excluding the pre-existing
    macOS-only `nekotui-win-helper`) is clean; the affected crates' tests pass (domain 52, store 29,
    runtime 188 in `zapret::`, import/control/api/tui green); `cargo fmt` clean; clippy reports no new
    warning on the added lines; `python3 scripts/verify-static.py` is 136 passed / 1 failed, the one
    failure being the pre-existing environment check that names `dist/` and `target/`. **Not done in this
    slice:** the container image does not yet install `nfqws2`/`lua/` (handbook `Z2-0`, ADR-0076, still
    open), the preset parser and pack (`Z2-3`), and the UI badge/filter (`Z2-4`). The WARP vertical is
    untouched and is the next iteration.

## Unreleased — iteration 20

- **a bonus DNS subsystem, and nothing else touched** (ADR-0066, ADR-0067, ADR-0068, ADR-0069,
  ADR-0074). An
  encrypted, IP-literal resolver — AdGuard Home pinned as a container **image by digest** — with a
  `DoT/DoH` control in the header beside `Zapret`, hotkey `Z`, lilac while it is on; its own ecosystem
  prepared by recipes and by both install scripts, which activate nothing. Store schema 9 → 10, one
  migration, one table. No upstream version bump. The whole subsystem is additive: it owns no AUX slot, no
  SOCKS channel and no exit, and it reaches for nothing in `zapret` except `carrier`'s generic container
  primitives, which were added for it — `ExitRun::run` is untouched. The control is labelled by its
  **transports** and not by the subsystem, because both are in use at once: each operator has a `tls://`
  and an `https://` candidate, the sweep keeps every one that answers rather than picking per operator, and
  `upstream_mode: parallel` asks them all — three DoT and two DoH upstreams on the machine it was measured
  on. Naming one protocol would be a claim the seed config does not make.
  - **what it is, and what it is not** (ADR-0066). The complaint that produced this track is a provider
    that both blocks the traffic and lies about the names. Zapret and the TUN each unblock part of that,
    independently; this is a third, orthogonal lever — **the transport of name resolution**. A plaintext
    query is a document the provider reads and may rewrite, and a forged answer arrives looking correct
    (`NXDOMAIN` with the authoritative bit set, or an address in a bogon range), which is not a blocked
    packet but a wrong answer. A resolver reached over TLS or HTTPS cannot be rewritten in flight. The
    temptation is to call that "unblocking", and a product that says so costs the user real time: a name
    that resolves correctly still travels through a DPI box, so a user who believes the DNS subsystem is
    a bypass will conclude that Zapret and the TUN are broken when the page still does not load. So the
    purpose is stated as a change of **intermediary**: it changes *who sees the names*, and nothing about
    whether a middlebox sees the traffic. The successful enable says so in as many words — "the encrypted
    resolver's operator sees your names now, not your provider" — because that is the one instant it is a
    fact about a change rather than a paragraph in a manual.
  - **it resolves names, and refuses only what is known to be malicious** (ADR-0074). The promise of a
    control called "unblock DNS" is that lookups stop being *rewritten*, and an ad-blocking tier under the
    same button would make that promise unverifiable — a false positive there is indistinguishable from
    the blocking the subsystem exists to avoid. So the line is drawn at the one category that survives the
    objection: two `purpose:security` lists from the AdGuard Hostlists Registry — URLHaus (malware) and
    PhishTank/OpenPhish (phishing) — and nothing else. Which lists those are is now **a file in the
    repository**, `upstream/adguardhome-filters.toml`, and that file is the switch (ADR-0075): every entry
    carries `enabled` and a `why`, so the refusals are *named* rather than left out — AdGuard Home's own
    two first-run ad lists, and four security-tagged lists that would fight this subsystem or refuse whole
    TLDs. Ad, tracker, parental-control and safe-search filtering stay off, and the static verifier parses
    the catalog to pin it: an enabled entry must be `purpose:security`, and a list swapped into the table
    fails a named check instead of quietly changing what the button promises. A list is named by its
    **AdGuard number** and its URL is derived from one pattern in `upstream/adguardhome.toml`, so a
    registry that moves is one line rather than nine. A disabled entry costs nothing, which is what makes
    naming the refusals free — measured on a live container: the pinned image loaded exactly the two
    enabled lists (3 173 and 38 206 rules), left all seven disabled ones at **0 rules**, and put exactly
    two files in its cache. Both enabled lists were measured against the canary's own names before being
    enabled: neither blocks `example.com`, `www.youtube.com` or `discord.com`, and the near-misses are
    typosquats registered against them. The switch for filtering as a whole is `NEKOTUI_DNS_FILTERING=off`,
    not an edit to the generated config — that file is rewritten on every activation, so a hand edit would
    be silently undone, and its own comment now says so and names both the variable and the catalog. The
    operational side — what actually runs, how to turn it on, **how to change which lists it blocks**, and
    the peculiarities that are only visible on a real machine — is written down in
    `docs/architecture/adguard-home-operations.md`, and the decision document that started the subsystem
    now carries a §0.1 saying what was built as decided and where the outcome differs from its letter.
    `seed_config` stays a pure function: `DnsFiltering` is an argument, and the environment is read by
    `filtering_from_env`. The query log is **in memory only** (`querylog.file_enabled: false`),
    because a resolver that persists every name a machine looked up is a file worth seizing;
    `--no-check-update` comes from the image's own pinned `CMD`, so the container cannot reach out on its
    own behalf. The API and UI bind to **loopback only, with authentication** — a generated password
    stored as a bcrypt hash in the seed config — because a loopback service without a password is
    reachable by every process on the machine, and this resolver has a documented history of CSRF-class
    defects.
  - **its own container, with its own lifecycle** (ADR-0067). The obvious shape — put the resolver in an
    existing container exit — is wrong, and the difference is a lifecycle: an exit's life is bound to a
    **strategy** and to the **AUX pool** (ADR-0059), while a resolver must be up before any strategy is
    chosen and after every strategy is stopped, and its port is a protocol port the machine's whole
    resolver configuration points at rather than a channel among channels. Sharing would mean that
    stopping a strategy breaks DNS, that switching a strategy restarts the resolver inside a container
    whose mount set is being rewritten around it, and that the AUX eviction rule becomes a rule about
    name resolution. So `nekotui-dns` is a fixed name, owns no AUX slot, and publishes a fixed port; it
    can never evict an exit and can never be evicted by one. Two of its container choices are deliberately
    the **opposite** of an exit's: `--restart unless-stopped` (a dead exit means one channel stopped
    steering, a dead resolver means every name on the machine stops resolving, and visibility — which is
    what `--restart no` buys an exit — comes to the resolver from the guard and the event stream
    instead), and **no capability at all** (no `NET_ADMIN`, no `NET_RAW`: a resolver binds a socket and
    speaks DNS, it filters no packets). The image's own `CMD` is relied on rather than re-spelled,
    because re-spelling it would add a second copy of a fact the digest pin already fixes.
  - **off is a restore before a stop** (ADR-0068). Turning the resolver off changes two things in two
    places: the machine's resolver configuration, which points at `127.0.0.1:53`, and the container, which
    is what answers there. Either order is mechanically possible, and that is the trap: stop first and for
    the length of the interval between the two writes the machine points at a port nothing is listening
    on, so every name fails — including the names of the proxy server a running tunnel needs in order to
    come back. That interval is not bounded by anything under this product's control; the restore may need
    an authorization, may hit a backend that refuses, or may simply be slower than the user expects. The
    asymmetry settles it: stopping late costs a container for a few milliseconds, stopping early costs an
    outage whose length nobody chose. So the order is **restore → stop, never the reverse**, and a failed
    restore deliberately leaves the engine **running** and returns the error — the machine still points at
    it, so stopping it would be exactly the outage the ordering exists to prevent. The intent is recorded
    before either write (the guard re-arms from it, so a crash must not leave it saying the user wants a
    resolver they just asked to stop using), and ownership is cleared **after** the restore succeeds, so a
    failed restore is not forgotten. A journal with no snapshot is not "nothing to do": it is a journal
    that cannot be acted on, and inventing a restore would write a resolver configuration this module
    never observed.
  - **its egress rides a contract written for one container** (ADR-0069). Pointing the machine's resolver
    at the container creates a cycle: a name is needed to reach the proxy server, the container answers
    it, its own upstream queries reach the host's routing table, the TUN holds a `/1` split default route
    that matches them, the TUN terminates them, and the TUN is the thing that needed the proxy. ADR-0054
    measured exactly this loop for an exit and ADR-0055 answered it with one contract and three
    mechanisms; the decision document left "how ADR-0055 expresses the bypass for the **second**
    container" as an explicit open question for the implementer rather than assuming an answer. The answer,
    read out of the code, is that **no new mechanism is needed**: `net::container_router_networks`
    enumerates the host's **interfaces** by name prefix (`docker`, `br-`, `podman`, `cni`, `virbr`,
    `veth`, `lxcbr`, `bridge`, `vmnet`) and never a container, a label or an image, so both containers —
    which arrive on the host through the same bridge or the same virtual machine's NAT — are covered by
    the rule the exit already needed. Filtering that enumeration by label would be a second, worse answer
    to "which interfaces are a container runtime's": a container started under a different name would
    silently lose its bypass and read as working. The cost is recorded rather than hidden — with the TUN
    up, the resolver's queries leave by the **physical** interface, so the provider sees encrypted flows
    to the resolver's addresses and knows resolution is happening and to whom, while the names stay inside
    TLS or HTTPS. That is the price of the resolver working in any VPN/TUN state, which is the property
    the subsystem was asked for; the tunnel tier that would carry the queries is Phase 2 in the decision
    document.
  - **the header control, which is what was asked for.** A `DNS` button beside `Zapret`, hotkey **`Z`**
    (uppercase, deliberately distinct from `z`), and **lilac** while the cacher is on. Five states are
    painted distinctly rather than collapsed into a boolean, and the two confusable ones are the point:
    `Ready` — the engine is up and the machine's DNS is **not** going through us — is blue like an armed
    tier, and `Degraded` — applied, and the canary is failing, so the answers are wrong — is amber. The
    colour is derived from the **observed state**, never from the intent (ADR-0037/ADR-0052), and the
    toggle rule is one predicate: `Z` turns it **off** from `On` and `Degraded`, and **retries the apply**
    from `Ready`, because undoing something that never happened is not an action. The Russian layout's `Я`
    normalises to `Z`, so the key survives a layout switch, and a test pins all three mappings plus the
    fact that the two tier keys are case-sensitive. The `i` window gained a resolver line that names the
    state, the backend, the endpoint, the upstreams, the canary, the coverage and the last incident by
    name.
  - **distribution: prepare both ecosystems, activate neither.** `nekotui dns setup|status|guard --once|
    doctor`; `dns-setup` added to both `zapret-ctr` scripts; `just dns-ctr-setup`, `just dns-ctr-status`,
    `just dns-ctr-doctor` and **`just net-ctr-setup`** (both ecosystems, composed as dependencies with the
    home forwarded, so `zapret-ctr-setup`'s three steps stay in one place); and `install-zapret.sh`/`.ps1`
    — the ADR-0031 published release asset, whose **name is deliberately unchanged**, because a rename
    would turn a working instruction into a 404 — now prepare both and activate nothing. The DNS half is
    done **by the product** (`<version>/nekotui dns setup`) rather than by the script, so the image digest
    has exactly one home and the seed config has one implementation; and it is **best effort and never
    fatal**, because the resolver is a bonus subsystem and nothing may make another subsystem depend on
    it. `--no-dns` / `-NoDns` skips it, and an older release with no `dns` command is detected and
    reported rather than reported as a failed install. Three boot-guard unit templates in `packaging/`
    run `nekotui dns guard --once`, and the pass exits **non-zero only for `RollbackFailed`** — the one
    outcome a boot unit with no terminal has to be able to read, and the one that leaves the machine
    pointed at a resolver that cannot serve.
  - **the honesty defect found outside the subsystem, and fixed.** A resolver failure can return
    `ErrorCode::TunAuthorizationRequired` — the helper refused, or no live `sudo -n` lease — and
    `show_error` rendered that as a modal titled ` TUN authorization ` whose body said that only the TUN
    sidecar and its helper may elevate. A TUN-titled modal over a resolver failure is exactly the claim
    ADR-0037 forbids, so both strings were made subject-neutral ("Authorization required", "the same
    helper for the TUN sidecar and the system resolver"). It is the same mistake as a lit control with
    nothing behind it, one layer up.
  - **what is not proven, stated rather than implied.** Nothing in this iteration ran against a container
    runtime *at the time this was written*: the pinned image was never pulled, the saga's nine steps were exercised only through the
    `DnsEffects` trait, and §D6's ten TUN toggles were never performed. What *is* checked: `cargo check`
    clean apart from two pre-existing `neko-runtime` warnings and the pre-existing macOS-only
    `nekotui-win-helper` failure; `cargo test -p xtask` 16/16 and `cargo test -p nekotui` 10/10; the CLI
    smoke-tested end to end against a throwaway `NEKOTUI_HOME`; both `zapret-ctr` scripts syntax-checked
    with the new command exercised in **both** branches; `install-zapret.sh --help` and `--dry-run` run;
    the launchd plist linted with `plutil`; `just --dry-run net-ctr-setup` shown to forward the home to
    both halves; and `python3 scripts/verify-static.py` at **104 passed / 1 failed**, where the one
    failure is the pre-existing environment check that names `dist/` and `target/`. The verifier gained
    `check_dns_subsystem()` — 31 assertions, including that the two copies of the image digest agree,
    that every published port names a specific address rather than a wildcard, that the address the
    machine is pointed at is discovered and threaded rather than a constant, that a health observation
    spends its budget on more than one question, that an honest empty answer is an answer while an empty
    answer with no zone behind it is not, that no per-container filter appeared in the bypass, that the
    restore precedes the stop in the path that restores, and that the eight ADRs exist — and each new
    assertion was made to **fail** deliberately before it was made to pass. **This paragraph was true
    when it was written and is not true of the iteration as a whole:** the pinned image was pulled and run,
    the saga was observed on a real machine, and the whole enable/disable cycle was performed — see the
    entries below, and the report's §6.1. The numbers here are the state at this point in the iteration,
    not the final ones.
- **closed gate G3 with a measurement, and made a canary timeout say which layer failed** (ADR-0070). The
  DNS subsystem was enabled on a machine that has Colima, and it did not work: the resolver started, its
  container was healthy, and the TUI reported *"the resolver started but did not answer a DNS query in
  time — waited 20s on 127.0.0.1:53. Last observation: `example.com/A -> Timeout`"*. That sentence was
  true and pointed at the wrong thing. Both layers below it were fine and one of them was never asked.
  - **what was actually wrong, measured rather than reasoned.** `docker exec nekotui-dns nslookup
    example.com 127.0.0.1` answers with real addresses, so the engine, the seed config and the digest pin
    were all doing their job — while `lsof -nP -i:53` and `netstat` showed **no listener at all** on the
    host, for a mapping `docker ps` reported as `127.0.0.1:53->53/tcp` and `/udp`. Two independent causes,
    and only one of them is about the port: (1) **Darwin refuses an unprivileged bind of a privileged
    port on a *specific* address and permits it on the *wildcard*** — `bind(127.0.0.1:53)` → `EACCES`,
    `bind(0.0.0.0:53)` → `EADDRINUSE` (the permission check passed), `bind(127.0.0.1:5353)` → success —
    which is the decision document's G3 hypothesis confirmed **as written**, and which is why Colima's
    forwarder silently skips the mapping; and (2) **Colima's default SSH port forwarder carries no UDP at
    all** — with a listener genuinely bound inside a container on a high port, the host gets a TCP socket
    and nothing else, and a datagram sent from the host never arrives. Cause (2) is not a port-number
    problem and no change to our publish spec can fix it.
  - **the port stays 53, and a high port is refused on purpose.** macOS `networksetup` and Windows
    `Set-DnsClientServerAddress` name an **address**, never an address and a port, and the OS resolver
    always queries 53; only Linux's `resolvectl` can express `ip:port`. Switching would therefore buy
    nothing on the platform that is broken and lose two that are not — and it would not save the
    privilege either, because the elevation this subsystem asks for is the **resolver change**
    (`networksetup` via the helper or one authorization then `sudo -n`; `resolvectl` via polkit;
    `netsh` on Windows), which is needed on all three platforms whatever port is used. `0.0.0.0` stays
    refused as well, and the measurement is the reason it must be: with `-p 0.0.0.0:53:53` the host binds
    `*.53` and **answers on its own LAN address**, which is an open resolver for the network. The repair
    recorded at this point was a setting of the runtime rather than of the spec — `colima start
    --port-forwarder grpc` for the UDP half, and the `pf rdr` anchor under `com.apple/nekotui-dns` for the
    privileged half — the anchor **recorded but not implemented blind**, because ADR-0055's lesson (stated
    in the same paragraph that proposes it) is that `pfctl -s rules` proves nothing and the acceptance is a
    real query. **ADR-0071 withdraws both**, and the reason is below: they were the answer to the wrong
    question.
  - **and a timeout now names the layer that failed.** `neko_platform::dns_host_port::host_port_state`
    asks the host a cheaper question first — does anything accept a connection on the published port? —
    and the answer picks the sentence: **refused** → *"the resolver's published port is not present on
    this host"*, carrying the platform's own repair; **accepted** → the mapping exists, so the resolver
    or the transport is the subject, said in as many words ("the query that failed was sent over UDP, and
    a runtime that forwards TCP without UDP answers exactly like this"); **no answer** → neither claim is
    made. Three states rather than two, so that "no evidence" cannot be reported as "absent". The branch
    is unit-tested in both crates, and the verifier gained the ADR.
- **made the resolver's address the container runtime's answer instead of a constant, which is what
  actually fixes the reported failure** (ADR-0071, superseding ADR-0070 decisions 3 and 4). ADR-0070
  established three facts — Darwin refuses an unprivileged bind of a privileged port on a *specific*
  address, `mDNSResponder` holds the host's `*.53`, and Colima's `ssh` forwarder carries no UDP — and read
  all three as facts about **the port**. They are facts about **the loopback address**, and that is the
  whole of the defect: it is the address that cannot be bound at a privileged port, the address
  `mDNSResponder` holds, and the address the forwarder cannot carry a datagram to. Nothing in the three
  facts says anything about a *different* address.
  - **what was measured.** With the *same container, image, port and spec* published on the Colima VM's
    own address — `-p 192.168.64.2:53:53/udp` and `/tcp` — a `dig` **from the host** answers over UDP
    (144 ms) and over TCP (3 ms), and `www.youtube.com/AAAA` answers too. No port forwarder, no privileged
    host port, no packet filter, no extra process; nothing of ours appears on the host's own port 53, and
    the host's `*.53` stays with `mDNSResponder`. The address, not the port, was the variable.
  - **the rule is now "a specific address, never a wildcard", not "loopback".** `ensure_loopback_only` is
    renamed `ensure_not_an_open_resolver` and still refuses `0.0.0.0`/`::` before the container exists;
    `neko_domain::is_publishable_endpoint` carries the same policy for a discovered address, so a runtime
    that reported a wildcard would be refused by the function that parses its answer. This is a
    **stronger** rule than the spelling it replaces — and it is the one that actually protects against an
    open resolver, on every platform. The resolver's HTTP interface stays on loopback unconditionally.
  - **the repair is withdrawn, not replaced.** `--port-forwarder grpc` and the `com.apple/nekotui-dns`
    `pf` anchor existed to make a *loopback* publication arrive; with the address as the variable they are
    unnecessary, and both are gone from the product and from the hints a user is shown. That **removes** a
    privileged surface rather than adding one.
  - **the address is discovered once and threaded.** `neko_runtime::dns::endpoint::publish_address()`
    answers loopback where the runtime binds the published port on this machine (Linux, Windows — unchanged
    behaviour) and the runtime's own address where the runtime is a VM (macOS, from `colima status
    --json`'s `ip_address`), with loopback as a **supported** fallback rather than an error. The answer is
    remembered for the life of the process — the discovery is a process spawn, ~0.5 s against the ~0.01 s
    `docker inspect` a refresh already runs — and dropped at the two moments a fresh answer matters:
    `DnsService::enable`, which is about to create a mapping, and `DnsService::guard_once`, which runs
    after a boot. A *failed* discovery is not remembered, so a runtime that is not up yet is asked again.
    One value then flows from `DnsEffects::resolver_endpoint()` through the port mapping
    (`DnsRun::dns_host`), the OS write (`apply_system(&[endpoint.ip()], …)`), both canaries, the coverage
    count and the reported snapshot — the mapping and the endpoint are read from the same `DnsRun`, so
    they cannot disagree.
  - **and the two sentences that misled are fixed.** The header flash no longer claims the machine points
    at `127.0.0.1:53` — it names the endpoint the apply actually produced. A readiness failure is reported
    against the endpoint that was tried, and the `Listening` branch no longer says "the container is
    reachable": `nc -z 127.0.0.1 53` succeeds because **`mDNSResponder`** answers there, which is where
    the original message's false conclusion came from. The coverage count compares **parsed addresses**
    rather than strings, because `networksetup` and `resolvectl` echo whatever spelling was written to
    them.
- **stopped one dropped datagram from being read as a dead resolver** (ADR-0072). Found while verifying
  the address fix above, and it is a second, independent defect in the same path. The product's own
  `health()` reported the resolver as `Unanswered { "example.com/A -> Timeout" }` against a mapping that
  had just been published, and `Serving` on the next run with nothing changed in between — while `dig`
  answered throughout.
  - **what was measured.** Recreating the container and sending one query per fresh socket: **three
    rounds out of three, the first datagram was lost** (4 s timeout, no answer) and the second answered
    in 106–204 ms. The mapping comes up within about a tenth of a second of the datagram that creates it:
    a second query 50 ms later also failed, while 100 ms, 200 ms and 400 ms all worked. It is a property
    of the mapping's creation, not of a new source port — eight fresh sockets all answered in 2–6 ms once
    the mapping was warm.
  - **why it matters more here than elsewhere.** `health()` is the *single* observation behind two
    decisions: the status line's `Degraded`, and the guard's rollback rule
    (`enabled_by_us && !health.is_serving()`). The guard's own cheap repair is `engine_start_existing()`,
    which starts a stopped container and asks `engine_health()` immediately — a freshly created mapping
    by construction. So a false `Unanswered` there does not mislabel a status line, it makes the guard put
    the machine's resolver **back** while the resolver is working: the subsystem silently turning itself
    off, which is the outcome `guard`'s documentation says it exists to prevent. `wait_until_ready` was
    never exposed to this — it polls until a 20 s deadline, so a lost first datagram costs it one
    iteration — and the two must not be confused.
  - **the fix is a budget, not a longer wait.** `HEALTH_BUDGET` is `SWEEP_TIMEOUT` — the *same* as the
    single probe it replaces, because this runs on the status-refresh path and on every pass of the
    guard's loop — spent as several questions of `HEALTH_PROBE_SLICE` (1000 ms) with a `HEALTH_PROBE_PAUSE`
    (200 ms) between them, the pause being the measured one. A silent resolver therefore costs what it
    always cost; a lost first datagram costs one extra question of about 100 ms. The budget is *spent*,
    every pause is clamped to what is left, and a budget smaller than one slice still buys one question —
    reporting silence that was never listened for is a claim this module may not make (ADR-0037). The
    policy lives in `probe_until_answered(budget, slice, pause, probe)` so it is a unit test with a fake
    rather than something only a live runtime could exercise, and the accepted cost is named: a local
    resolver whose *warm* answer takes longer than 1000 ms is now reported `Unanswered` where the old
    single 1500 ms probe might have said `Serving`.
  - **verified live.** Three cold mappings in a row after the change reported `Serving`.
- **stopped the canary from refusing to enable a resolver that was answering correctly** (ADR-0073). With
  the address and the datagram fixed, the resolver answered every probe and *still* could not be turned
  on: pressing `Z` showed `canary_failed — 192.168.64.2:53 discord.com/AAAA -> NOERROR with nothing usable
  (no answers, or only bogons)` and the transaction refused at step 4, so the machine was never pointed at
  it. The verdict was wrong twice over, and both halves are the same mistake — treating an honest empty
  answer as a failure.
  - **`discord.com` has `A` records and no `AAAA` records at all.** Measured against this machine's
    resolver, `1.1.1.1` and `8.8.8.8`: `NOERROR`, an empty ANSWER, and `discord.com. 30 IN SOA
    gabe.ns.cloudflare.com. …` in AUTHORITY — the zone saying "the name is mine and has no data of this
    type". That is a working resolver answering the question it was asked. The canary asked about a type
    the name need not have and called the answer a fault, so the only way to make it pass would have been
    for the resolver to lie.
  - **the negative control could not pass on any resolver on the internet.** `example.com` and
    `example.org` — IANA's reserved zones, served by Cloudflare — answer a name that does not exist with
    the same empty `NOERROR` and a SOA, never `NXDOMAIN`. Measured identically from our resolver, `1.1.1.1`
    and `8.8.8.8`, while `zzz-4711.google.com` and `zzz-4711.invalid` do return `NXDOMAIN`. `NXDOMAIN` is
    what a zone returns for a name it does **not** host; an empty `NOERROR` with a SOA is what it returns
    for a name it *does* host that has no data of the type asked about. Both are honest negatives, and the
    control accepted only one of them.
  - **an empty `NOERROR` with a SOA is now `CanaryVerdict::NoData`, and the `AUTHORITY` section is the
    whole of the distinction.** A SOA is a zone answering; an empty `NOERROR` with nothing behind it is a
    resolver that answered without resolving, and stays `Unusable` — so the forgery the verdict catches is
    not weakened. `is_honest()` (`Ok | NoData`) is added beside `is_ok()`, which keeps its stronger
    meaning of "this came back with addresses", because the two callers need different things.
  - **the canary asks three questions, and `Acceptance` states which one each probe is.** `A` for a
    positive name and the control accept only `Ok` — that is the probe that proves the resolver returns
    *addresses*, and it carries the burden so the forgery probes need not. `AAAA` for a positive name
    accepts `Ok` or `NoData`: it is the **forgery probe** (one Moscow provider forged only `AAAA`), and a
    fabricated `AAAA` is a bogon address or `NXDOMAIN` with `aa`, neither of which is `NoData`. The
    negative control accepts only `Ok`, which for a negative question means an honest negative answer of
    either shape; a resolver that answers a name that cannot exist **with addresses** is still refused.
  - **§D7 step 4's letter is kept where it is satisfiable, and the departure is recorded.** Every positive
    name here has `A` records, so an empty answer to the `A` question is still a fault. What is dropped is
    extending that demand to a record type a name need not have.
  - **the names are not changed.** `discord.com` stays, because it is a blocked site that is not a second
    `youtube.com`. A canary built on "this name has `AAAA` today" would be the same defect with a longer
    fuse.
  - **verified live.** `nekotui dns doctor` reports all six probes `ok`, including `discord.com/AAAA` —
    "NOERROR with no records of this type — the name exists and has none, which is an answer rather than a
    fault" — and the negative control. The accepted cost is named: a resolver that *suppresses* `AAAA` by
    answering `NoData` is not caught by the `AAAA` probe, though the control must still return real
    addresses and step 8 resolves both positive names through the operating system.

## Unreleased — iteration 17

- **stopped a child process from wrecking the frame, stopped the background from asking for a password,
  gave the 208x pool one owner, made the zapret storage partition stop posing as a group, and made a
  SIP003 alias a working server** (ADR-0057, ADR-0058, ADR-0059, ADR-0060, ADR-0061, ADR-0062). Seven
  reports from one session, and three pairs of them turned out to be one defect seen from two sides.
  - **no child of the TUI ever inherits the terminal** (ADR-0057). The report was that pressing `d` —
    install or change the service — wrecked the interface: rows shifted and duplicated, the header and
    hotkey bar were lost, the server list ended up where the header had been, and the string
    `Could not find service "app.nekotui.nekotuid" in domain for user gui: 501` appeared in the middle of
    the frame. The service itself installed and stopped correctly. The cause is one line of Rust that is
    right in every other program and wrong in this one: `Command::status()` **inherits** stdin, stdout and
    stderr, and the TUI renders on the **alternate screen** with **raw mode** on, so the terminal is a
    canvas `ratatui` owns and repaints by computing a **diff** — one byte from a child invalidates the
    premise of the diff and every later repaint lands in the wrong place. The reported string is
    `launchctl`'s own, produced by the *poll*: `launchctl print` answers a not-loaded job on stderr, and
    the service-status poll runs it. Fifteen call sites across seven files shared the defect — the
    `launchctl`/`systemctl` calls, the `sudo -n -v` probes, the askpass, the 60-second lease keepalive,
    `pkexec setcap`, `gsettings set`, the Windows `cmd /C exit 0`, and three `/bin/kill` calls — so the
    fix is one helper rather than fifteen edits: `process::run_quiet` runs a child with `stdin(null)`,
    `stdout(piped)`, `stderr(piped)`
    and returns the captured output, and every site now goes through it. The diagnosis is not discarded,
    it is *moved*: `process::stderr_text` returns the trimmed stderr and the callers put it in the
    error's `detail`, which is where a diagnostic belongs. `stdin` is `/dev/null` for a second reason
    that is not about rendering at all — a child that inherits stdin can eat the user's keystrokes. The
    interactive askpass is captured too: the dialog is `osascript`, which is what `SUDO_ASKPASS` exists
    for, so nothing user-facing is lost and a *denied* authorization can no longer scribble `sudo:`
    diagnostics into the frame.
  - **a background reconcile never asks for a password** (ADR-0058). The report was that the TUN-once
    work made the sudo prompt *more* frequent and random in the background. Two causes. The reconcile
    authorized **before it knew it had work**: `sync_container_bypass` called `tun_bypass_commands`, and
    *building the commands is what raises the prompt*, before it consulted
    `bypass::packet_filter_document()` — so a TUN with no container router to keep out of it, which is
    the common case, opened a dialog and then wrote nothing; the `!tun_running` branch authorized in order
    to flush an anchor that was already empty. And it is called from the runtime **health tick**, which
    runs about once a second whether or not anyone is at the keyboard, so the prompt could appear while
    the user was doing nothing. The keepalive's `sudo -n -v` printing `sudo: a password is required` into
    the frame every minute is the other half, and is the terminal defect above. `elevation::Prompt` is now
    a **required** argument — `Allowed` for a user action, `Never` for a background caller — because a
    default is a decision made once and silently inherited by the next caller, and the compiler now asks
    every new caller the question the defect was made of. `sync_container_bypass` decides *first* and
    authorizes second, and both no-work paths record the watch, which is what stops the next tick from
    asking again. The three call sites are named: the health tick is `Never`, the TUN apply the user
    caused is `Allowed`, and `stop_all` is `Never` because a shutdown is not a place to ask. A
    non-interactive caller may still spend a **live** authorization — the setuid helper needs no prompt
    and `sudo -n` succeeds on a valid lease — and when it cannot it returns `TunAuthorizationRequired`,
    which the tick logs; the next user action asks.
  - **the AUX pool is one pool, and its occupants displace each other** (ADR-0059). Two reports, one
    defect. (a) "With more than three groups sing-box does not fully start and writes a lot of open
    ports", and (b) "`shift+<n>` replaces another *server* on 208N, but when a **zapret strategy's exit**
    is on 208N it says the port is busy by a foreign process and does nothing" — the user's own statement
    of the invariant is the fix: *the pool is one pool; take the slot whichever kind of occupant is on
    it*. The pool is `2081..=2095`, fifteen ports, one per AUX slot, and the runtime's own AUX
    connections live on **the same ports**. The reservation was one-directional: `exit_port_reservations`
    already made the **exit** allocator avoid the runtime's applied *and* desired ports, but the
    **runtime** allocator did not return the favour — `find_available_port` searched **128 ports upward**,
    straight out of the pool, and could not see an exit that was planned but not yet listening. So the
    two writers raced: the runtime planned an AUX where an exit was published and
    `validate_requested_ports` reported `PortBusy: port 208N is busy by a foreign process` about a port
    this product owns; or the exit published first and the AUX sing-box inbound logged
    `bind: address already in use` for every collision, which is the ">3 groups" and the "open ports".
    The pool now has **one owner in the layer that can see both occupants** — `neko-control` — and the
    runtime's fallback search is bounded to the pool (`AUX_POOL_SPAN`, taken from `exit::HOST_PORT_SPAN`
    so the two cannot drift) and reports a full pool as `PortBusy` instead of escaping it; the primary
    keeps its wide search because it is not an AUX channel. A pinned slot is now an **eviction in both
    directions**: a server→slot key stops the exit publishing there before applying, and a strategy→slot
    key takes the connection off the slot first and *re-checks* the post-condition, failing with a message
    naming the holder rather than a collision one layer away. A **probe** exit is the one occupant not
    displaced — it is a measurement's instrument, not a channel, and stopping it would silently end a
    test — so it is refused by name. The container layer is only asked when the port is genuinely held,
    because these are keystrokes.
  - **a zapret group is deleted only when it holds no strategies, and it never reads as empty**
    (ADR-0060, decision 1 superseded by ADR-0062). Deleting the real-but-apparently-empty `zapret` group
    the `zapret-ctr-setup` recipe
    creates wiped every strategy from the virtual `Zapret` group. Two causes, and both are fixed because
    either alone leaves the report true. The group modal rendered every group as `{server_count} srv`, and
    `server_count` is **`0` for a zapret group by construction** — it holds strategies, not servers — so
    the row did not omit the count, it *asserted* the wrong one, and the user believed it. And
    `delete_group` removed the row after only the "last group" guard, so
    `zapret_strategies.group_id ON DELETE CASCADE` took the catalog with it — which emptied the virtual
    `Zapret` view, because that view is a view over exactly those strategies. It now refuses a
    `GroupKind::Zapret` group that still holds strategies, with the count in the message and a `detail`
    that says why; that is the same rule `update_group` already applied one function away. A genuinely
    empty zapret group still deletes cleanly and touches nothing, which is what the report asked for. No
    schema change and no migration: the count was already stored and already on the summary. **The row
    half of this entry was re-decided the same session** — see the ADR-0062 bullet below: making the row
    honest made the wrong row *more* convincing, so the row is now not listed at all.
  - **a SIP003 plugin is judged by its canonical name, after its value is decoded** (ADR-0061). `ss://`
    links with `simple-obfs` or `v2ray-plugin` were marked
    `sing-box • unsupported • shadowsocks_sip003_plugin`. The real cause was ours, twice. `simple-obfs`
    is the *project* name of the plugin whose SIP003 binary is `obfs-local`, and `obfs` is another
    spelling of the same thing — both are emitted in the wild, and both name a plugin sing-box already
    supports, so the fix is to **translate** the alias rather than call the server unsupported. And
    `parse_ss` split the plugin value on `;` *before* decoding it, so a value percent-encoded twice —
    common when a subscription re-encodes a whole URI — arrived with `%3b` where the separator should be,
    the whole option string became the "plugin name", and the allowlist rejected it. That is exactly the
    reported message. `neko_domain::canonical_sip003_plugin` now owns the mapping (one home, because the
    importer and the compiler must agree on it), the stored name is canonical while a message quotes the
    original spelling, and the decode is applied **only when it is what introduces the separator**, so an
    ordinary `%xx` in an option string is left alone. **The sing-box pin does not move.** The user allowed
    1.14 if it had something 1.13.21 lacks; it does not — sing-box implements SIP003 internally with
    exactly two supported values, `obfs-local` and `v2ray-plugin`, in both versions — so the bump would
    have been a large unrelated change bought to fix a defect that was not there.
  - **the raw tier's storage partition is not a group the user manages** (ADR-0062, superseding
    ADR-0060 decision 1). The report came back after the ADR-0060 work, in the user's own words: *the
    zapret group is **again** added by the zapret ecosystem install script into the list of groups as an
    ordinary group … it is a special **virtual** group which sits next to `default` and is virtual.*
    ADR-0060 had made the stored row *readable* — it printed `22 strategies` instead of `0 srv` — and a
    readable row is a more convincing row, not a less dangerous one: the defect was not that the row said
    the wrong number, it was that the row **existed**. `just zapret-ctr-setup` → `nekotui zapret import`
    → `ZapretService::ensure_group` creates a `GroupKind::Zapret` row because
    `zapret_strategies.group_id` is a **`NOT NULL`** foreign key, so the strategies need a parent to hang
    from — call it the raw tier's **storage partition**. It is storage, not a group. The user's surface
    for those strategies is the **virtual `Zapret` entry** ADR-0036 built, which §4 of the work notes
    specifies as *"first in the group list, next to `default`"*. So the fix is a **boundary**, not a
    renderer: `GroupKind::is_user_group()` (`Manual | Subscription`) is the one predicate, and
    `neko-control` is the one place it is applied, because that is the layer the TUI, the CLI and
    `GET /v1/groups` / `GET /v1/bootstrap` all read. `AppService::groups` and `AppService::bootstrap`
    filter through it — the bootstrap matters most, because it is how the TUI gets its **first** list, and
    a partition left in it would be a row the `G` modal renders before any reload could take it away.
    `create_group`/`update_group` refuse a non-user `kind`, `rename_group`/`update_group`/`delete_group`
    refuse a non-user target, and `reorder_groups` completes the visible permutation with the partitions
    (`complete_group_reorder`) so the store's strict "every group exactly once" contract holds without the
    caller knowing they exist. The TUI then **asserts** the invariant rather than trusting it:
    `UiState::groups` is documented as holding only managed groups and `UiState::set_groups` is the single
    funnel every assignment goes through, so a daemon of an older build cannot reintroduce the row. With
    that stated, `group_manager_rows`' `match` on the kind is **deleted** — the strategies appear exactly
    once, and a net that catches an invariant violation by rendering it legibly is how this defect
    survived an iteration. No schema change and no migration: the partition keeps its meaning and its
    `NOT NULL` FK; what changed is who is allowed to *see* the row.

- **made the Primary a role the plan may hold zero times, gave the distribution block one base port, and
  stopped opening the virtual `Zapret` group from waiting on two reads** (ADR-0063, ADR-0064, ADR-0065).
  Three more reports on the same iteration.
  - **the Primary is a role, not an axiom** (ADR-0064). `+` / `shift+<n>` on a server row while nothing
    was connected **promoted** the server to Primary on the base port instead of putting it on an AUX
    slot, because `toggle_aux` opened with `if applied.connections.is_empty() { connect_primary() }` —
    and `shift+1`, which names `base+1`, then landed on `base`. The shortcut was removed, but that alone
    was not enough: `DesiredRuntime::normalize` **forced** index 0 to be the Primary, so an AUX-only set
    was not representable and the shortcut was what hid it. `normalize` now **preserves** the role —
    moving a flagged member to the front if one carries the flag and promoting nothing otherwise — and
    the type answers the question through `primary()`, `aux()` and `has_primary()`. Every reader that
    wrote `connections[0]` now asks one of them: the compiler renders a Primary slot only when the role
    is held and iterates `aux()` for the AUX channels (`.skip(1)` would drop a real AUX on an AUX-only
    set), and the coordinator's port preservation, allocation, applied mapping and Xray guard all read
    the flag. The ceiling follows the block rather than a flat 16: one Primary plus `ports::AUX_SLOTS`
    auxiliaries, so a plan with no Primary has one fewer member, not the same count. `toggle_aux` never
    changes the role in either direction — dropping the Primary member leaves an AUX-only set instead of
    quietly promoting another member, which was the other half of the same defect. TUN and the system
    proxy need a Primary (its config carries the bridge; the proxy dials its port), and the two now
    **resolve** one through a shared `ensure_primary` instead of refusing: the persisted selection
    (`profile.selected_server_id`, what the last connected server left behind — remembered across a
    restart) is promoted if already in the set and added if not, else the first connection already up is
    promoted, else the action names itself in a "select a server" refusal. Refusing was the regression the
    AUX-only model introduced: before it, "nothing connected" was the only no-Primary state and enabling
    TUN or `o` started that remembered server; an AUX-only runtime added a second such state and lost the
    behaviour. A promoted connection's port is cleared so the role lands on the block's **base**, and
    `compile_plan` keeps its own refusal because it is a pure function with no access to a selection. And
    the header gets its **sixth** state: `UiState::aux_only_active()`
    is `!primary_active() && runtime_slot_ready(Aux)`, painted with its own label (`AUX`) on
    `theme::HEADER_AUX_SURFACE` — a deliberate step **lighter** than `HEADER_IDLE_SURFACE`, `neutral`,
    because there is no mode colour to borrow. Before it, an AUX-only runtime fell through to `SERVER
    SELECTED` or `RUNTIME OFF` — the screen said nothing was running while a listener was answering.
  - **the distribution block has one base port** (ADR-0063). The block — Primary on `base`, AUX slots
    `base+1 ..= base+15` — was spelled in four places, and the two that mattered were literals: the
    runtime's AUX search derived from `socks_port` correctly, but `exit::HOST_PORT_BASE = 2081` did not,
    so setting `socks_port = 3055` moved the AUX listeners to 3056 while every zapret exit stayed on
    2081 — two subsystems silently published into two different pools. `neko_domain::ports` now owns the
    block: `DEFAULT_BASE_PORT`, `AUX_SLOTS`/`AUX_SPAN`, `aux_port`/`aux_range`/`is_aux_port`, the
    environment variable's name and `parse_base_port`, all pure and all in one place, because
    `DesiredRuntime::normalize` states the ceiling in terms of the same count. `AppConfig::socks_port` is
    documented as **the base port** and defaulted from it, and `load_or_create` applies
    `NEKOTUI_BASE_PORT` **in memory, never written back** — a launcher flag is not a configuration
    change, and a malformed value is a refusal rather than a fallback to the default, because a user who
    asked for 3055 and got 2080 would read the wrong ports off a screen that looks like it is working.
    `exit::HOST_PORT_BASE` is **deleted**, not re-pointed (a second literal *is* the defect):
    `HOST_PORT_SPAN` derives from `ports::AUX_SPAN`, the exit allocator takes `ZapretService::base_port`,
    and `neko_control::exit_slot_port(base, slot)` is a thin call to `ports::aux_port`, so the mapping the
    TUI uses for a server row and the one an exit slot uses are the same function. The TUI never invents
    a port: it reads the owner's base from `InfoSnapshot::base_port` (`serde(default)` for older daemons),
    which is also the only honest answer in remote mode, where it has no local configuration at all. And
    `just run-package-port base="2080"` runs the staged bundle with the block moved, defaulting to 2080
    and passing a written number through.
  - **opening the virtual `Zapret` group is a read, not a wait** (ADR-0065). The view entry called
    `refresh_zapret_state` **synchronously** before flipping `zapret_view`, and that function is two
    `rt.block_on(client.…)` calls — a catalog read (a store query plus a catalog read) and an engine
    snapshot — so the keystroke waited for two round trips, which is the reported half-second; an
    ordinary group switch is one `set_current_group` and is under 100 ms. The rule was already written
    two functions away, on the container-router check, whose asynchrony exists precisely because opening
    the view must not wait. `enter_zapret_view` now flips the view first and requests one `PendingZapret`
    on the Tokio runtime, polled in `run_blocking` exactly like `PendingImport`/`PendingPlane`/
    `PendingRouter`. The two halves are one task returning `ZapretReads { catalog, engine }`, so a finished
    read writes both surfaces together rather than at two different moments; both are best-effort, because
    a transient failure must not stop the view from opening. `place_zapret_cursor` is shared by the entry
    (from whatever the TUI already held) and the late catalog, and is a no-op when a cursor exists. The
    startup read stays synchronous on purpose: it is once, before the first frame, where there is no
    frame to delay.

## Unreleased — iteration 16

- **made the strategy tester agree with reality, made a sweep stop turning the tier off, and made a
  strategy row say `testing…` while it is being measured** (ADR-0050, ADR-0051, ADR-0052). Four reports
  from one session, and the first two turned out to be the same defect seen from two ends: the tester
  was measuring `rustls` rather than the strategy, and a sweep was arming strategies it was only
  supposed to measure.
  - **the probe now uses the platform TLS stack** (ADR-0050). The user's report was a direct
    contradiction — a Windows box running `general-alt9` served `YouTube` through a SOCKS proxy, and
    the tester called `general-alt9` broken at `6/9` with `d+g+c`. Resolved by measurement, not
    inference: the same nine endpoints issued as a `curl` script answered **all nine** through that
    proxy *and* through our own exit on `127.0.0.1:2081`, while the product's probe through that same
    exit cut `youtube-web`, `youtube-short` and `youtube-video-redirect` at the 5.0 s budget, and
    `sing-box`'s debug log from inside the exit showed the SOCKS inbound and the outbound connection to
    `www.youtube.com:443` starting and then only `connection upload finished` — **no server bytes**.
    `hostfakesplit` finds the hostname in the `ClientHello` and cuts at it, so it is a manipulation of a
    specific byte string at a specific offset, and `rustls` does not send the string `curl` sends. The
    three endpoints that failed were exactly the SNIs whose desync mattered, which is why a probe
    problem read as a strategy failure. `reqwest` is now built with `native-tls` — SecureTransport on
    macOS, SChannel on Windows, OpenSSL on Linux, the family `curl` uses — and the same exit scores
    **9/9 in twelve runs out of thirteen** (one 7/9 and one 8/9 are recorded in the ADR rather than
    rounded away). `craftls` was considered and rejected: it is a git-only fork and `deny.toml` sets
    `unknown-git = "deny"`, and it would be the wrong compatibility target anyway, because the corpus
    is tuned against what real clients send. `HttpsProbe::DESCRIPTION` names the stack that is actually
    linked on the running platform, so the report states the limit instead of hiding it;
  - **an endpoint that does not answer is retried, and redirects are not followed** (ADR-0051). Both
    are accuracy mechanisms borrowed from the reference tester, which issues three variants per host
    (`--http1.1`, `--tlsv1.2`, `--tlsv1.3`) and passes no `-L`. `reqwest` builds one client and cannot
    pin a TLS or HTTP version per request, so the reference's *variants* are not expressible; what is
    expressible is the mechanism they implement — **do not decide an endpoint's fate on one
    handshake**. `ATTEMPTS_PER_TARGET = 2` retries each target while it has not answered, inside that
    target's own future so a retry costs one endpoint's budget and never delays the endpoints that
    answered, and it stops at the first attempt that answered. A machine-level failure (`Dns`,
    `Connect`) is retried too, deliberately: the rule is "an endpoint that did not answer is tried
    again", and carving out exceptions would make the retry a judgement about *why*. `build_client` now
    sets `redirect::Policy::none()`: `youtu.be` answers `303 → www.youtube.com`, so following it made
    one endpoint's row a claim about another host. `TargetProbe` carries `attempts` and the CLI shows
    `attempt N` only when `N != 1` — "answered on the second try" is a fact about the path that a bare
    `answered` hides, and `attempt 1` on every healthy line would be noise;
  - **a sweep measures and no longer arms, so it cannot turn the tier off** (ADR-0052, amending
    ADR-0040 decision 1 and enforcing ADR-0045). `sweep_step` was `enable` then `test`, and that pair
    was correct only while the engine was a **host process**, where arming was the only way to put it
    in the path. The container placement moved the activation *into* the test, and keeping the `enable`
    on top was three defects at once: it **leaked a container per strategy** (`enable` starts an exit
    on the first free pool port and nothing tore it down, so a sweep of twenty-two strategies exhausted
    the fifteen-slot pool and died with `PortBusy`); it **overwrote the engine row** once per step, and
    `z` reads that row; and it **turned the tier off at the end**, because the sweep's caller restored
    the engine by calling `disable` when nothing had been active before it, and `disable` stops every
    exit. That is the reported *"zapret режим сам отключается и группа виртуальная пропадает"* with no
    keystroke behind it. `sweep_step` now resolves, calls `test`, and re-reads the row; `restore_after_sweep`
    and the `activated`/`restored` bookkeeping are deleted. A sweep leaves the tier, the exits that were
    already running and the engine's record exactly as it found them;
  - **an exit records *whose* it is, and a probe is not a channel.** A new container label,
    `nekotui.zapret.role` (`transport` / `probe`), written by `ExitRun::labels` and asked for by
    `LIST_FORMAT`, is the one fact that distinguishes a test's instrument from a connection the user
    established — a probe exit is a `Running` container running a strategy and publishing a port, which
    is *every* field the `C` column's reader could check. That is why the report read *"тестовые
    прошедшие помечаются как `-` (подключены) … прошедшие зелёным помечены"*: `zapret_exit_connected`,
    `zapret_exit_marker`, `zapret_exit_shared` and `zapret_exit_port` matched on the strategy's name and
    then on `running && host_port.is_some()`, so a strategy that was merely **being measured** was drawn
    as connected and its row painted green — the claim ADR-0037 exists to keep out. Every per-strategy
    reader in the TUI is now transport-only, `ZapretExitRow::is_connected_channel()` is the conjunction
    asked once rather than restated at each site, `zapret_strategy_steering()` no longer counts a probe
    (so a sweep cannot paint the header purple), and `ZapretService::exit_share` skips probe rows so the
    service and the UI agree on what "connected" means. The default is `Transport`: an absent or
    unrecognised label is one this build cannot claim is a probe, and calling a channel a probe would
    hide a connection the user established. `parse_records` reads the role **before** `.Status` so a
    field this build does not know cannot shift the one after it, and the row's `probe` field is
    `#[serde(default)]` for the same reason. The `m` window still lists a probe — it is a real container
    and that window is a list of what is running — labelled `· test probe`;
  - **and the row says `testing…` in the present tense while it is being measured.** The latency test
    has always patched the server it is about to probe to `TestStatus::Running`;
    `TestOutcome::Testing`, its `testing…` rendering and the store's round trip of it have existed since
    the domain types landed and **nothing has ever set it**, so a sweep was silent for its whole
    duration and only finished verdicts appeared. `AppService::announce_zapret_test` emits
    `Event::ZapretStrategyChanged` with `outcome: Some(Testing)` **before** the step measures, and
    `restore_zapret_row` puts the row back if the step fails before any observation replaced the
    announcement — the cancellation path needs no restore, because a cancelled probe returns `Unknown`
    and `probe_and_record` writes nothing, so the step's own patch re-emits the row unchanged. The
    announcement carries the row's **own** revision, not a new one: nothing is written, so moving it
    would make the row claim a change no store made, and `apply_zapret_strategy_patch`'s `>=` guard is
    what lets an equal revision through at all. It clears the degree, because the previous run's `x/y`
    beside `testing…` is the disagreement the degree exists to remove. A row §9.4's window answers from
    cache is announced too — whether the window will answer a step is a decision only the service
    makes, and asking it in advance in the event layer would be a second implementation of that rule;
  - **documentation.** ADR-0050, ADR-0051 and ADR-0052 are new. `docs/architecture/zapret-open-work.md`
    §3.1 is rewritten from "open question" to the measured resolution, and §3's seven defects are
    re-stated as five closed and two deliberate divergences. `docs/zapret-dev-runbook.md`'s "a `cut` on
    a Google host is not yet proof" section becomes the history of a fixed divergence.
    `docs/architecture/zapret-tester-ctl-ref.md` gains a status block saying both of its findings are
    closed, and a closing section naming the three parts of the fix. `zapret-embed-tui-work-notes.md`
    §8.2 closes **O2** and **O3** and updates the at-a-glance count.
    `implementation-foundation-handbook-v1.md`'s two dependency lines stop saying `rustls`;
  - **tests.** `neko-runtime`: `a_probe_exit_writes_the_probe_role_and_a_channel_the_transport_one`,
    and `records_are_parsed_from_the_listing_and_unknown_rows_are_skipped` /
    `a_container_without_the_labels_is_reported_without_them` extended for the role. `neko-control`:
    `a_probe_exit_is_not_a_connected_channel_and_a_transport_exit_is`,
    `the_in_flight_announcement_moves_nothing_and_clears_the_numbers`. `neko-tui`:
    `a_probe_exit_claims_nothing_the_user_did_not_establish` (both halves — the probe claims nothing,
    and the same container carrying the user's role is a channel in every one of those readers),
    `an_announcement_at_the_rows_own_revision_is_accepted_and_clears_the_numbers`, the `m` window's
    probe row, and `a_strategy_is_located_by_the_exit_that_names_it` extended with a probe row on the
    only port that would otherwise answer;
  - **gates, in order**: `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets
    --all-features --locked` clean; `cargo test --workspace --locked --no-fail-fast` — **586 passed,
    0 failed, 1 ignored** (`neko-tui` lib 96, `neko-control` lib 64, `neko-runtime` lib 203); the count
    in the stage above is that stage's, and this one adds eight (three retry tests and five
    role/announcement tests). `python3 scripts/verify-static.py` 79 pass / 1 known fail ("no generated
    build caches"). Clippy is unchanged: `neko-tui` 28 lib warnings, `neko-control` 9, `neko-runtime`
    28 — the same as the baseline the stage above recorded, and no warning lands in any line this stage
    added.
- **the TUN plane and the zapret raw tier now coexist — the `PlaneSwitch` confirmation and the
  auto-disable behind it are gone, and the `z` control distinguishes the two states "on" can mean**
  (ADR-0048, superseding ADR-0034 decision 2 / ADR-0039 decision 1 / ADR-0035 decision 2 and the
  client half of ADR-0030). The premise those records were built on was a measurement about a **host**
  engine sharing the host's packet path with a TUN interface; the container placement (ADR-0041/0044)
  puts `nfqws` inside a network namespace the host's route is not on, so the conflict cannot happen and
  every prompt about it was a prompt about nothing. The user's report — *"после включения tun пропали
  все zapret стратегии из виртуальной группы"* — is the same fact seen from the other side: `t` →
  confirm → `SwitchToTun` → `zapret_disable` → engine `Idle` → the virtual group left the navigation
  order, taking the strategies with it. Nothing was deleted; the group is a view over a plane the TUN
  toggle was switching off. What changed:
  - **one key moves one plane.** `ModalState::PlaneSwitch`, `PlaneIntent::{SwitchToZapret,
    SwitchToTun}` and `PlaneMessage::{SwitchToZapret, SwitchToTun}` are deleted, and `PlaneIntent` is
    left with four arms — there is deliberately **no arm that moves two planes**, because the ordered
    stop-then-start exchange was the only reason such an arm existed and an interface that can express
    it invites the next reader to believe the two are coupled. `Action::Tun` issues `TunToggle`
    directly, `zapret_aux_toggle` (`+`/`shift+<n>`) issues `ZapretOn` directly, and `zapret_sweep` no
    longer refuses while TUN holds the path — ADR-0046 had already moved the probe *into* the exit, so
    that refusal was a lock on an open door;
  - **`UiState::tun_plane_held()` is deleted with the rule it served**, rather than left as an unused
    public method: a live-looking predicate is how a deleted rule gets reinstated. It existed only to
    raise the confirmation in the window the user acts in (ADR-0039 decision 1), and nothing asks
    "which plane holds the path" any more. `UiState::zapret_plane_held()` **stays** with its doc
    rewritten — its one remaining caller is `zapret_toggle_stops`, which needs "a tier in
    `Starting`/`Stopping` must still be told to stop rather than armed again", a question about the
    tier alone. Its test module is renamed `raw_tier_held_tests` and the TUN half removed;
  - **the backend refusal is narrowed, not deleted.** `mutual_exclusion_error` and
    `tun_and_raw_tier_are_mutually_exclusive()` keep their behaviour; what changed is what they can
    reach. `enable_host_engine` — the deprecated macOS/Windows path (ADR-0044 decision 2) — is the only
    code that starts an engine the coordinator can see, so it is the only code the refusal fires for. A
    container exit is started by the control layer, never touches `ZapretPlane::health`, and leaves
    `raw_tier_is_live` false, so a TUN apply is admitted alongside it by construction. Making the
    policy `false` would have broken the no-Docker fallback, where the two really do contend; the
    asymmetry is recorded in the ADR rather than left to be rediscovered;
  - **`ZapretControl` gains a state and loses one: `{Off, Armed, Active, Lost}`.** `Off` keeps the
    inactive pair, `Armed` is **blue** (tier on, placement can serve, nothing steering), `Active` is
    **purple** (tier on and at least one strategy's exit up), `Lost` stays **red** (tier on but the
    container router is known unavailable). Arming (ADR-0045 decision 5) made "the tier is enabled" and
    "an engine is running" different facts, and one lit colour for both read as "a strategy is running"
    over a tier steering nothing — the claim ADR-0037 forbids. `Lost` keeps priority: a router that has
    gone away takes any running exit with it;
  - **"is anything steering" is read from the live exit list, not the engine row.**
    `UiState::zapret_strategy_steering()` reads `zapret_exits` plus this process's own runtime slot for
    the deprecated host placement (which has no exit to report). The engine row cannot answer it:
    several exits run at once (Р9), each is a container the runtime journal knows nothing about, and
    the row is a **last write** rather than a live report — `exit_down` does not rewrite it, so stopping
    the last exit leaves `status = Running` with an `active_strategy_id` that no container is serving,
    and a colour derived from it would stay purple over a tier doing nothing. Reading the exit list is
    also what keeps the header agreeing with the table: the `C` column and the `m` window read the same
    list. `None` (never read this session) is *not* "nothing is running" — it is "not known", and the
    control paints `Armed` rather than a purple it cannot back up;
  - **the `G` groups modal grew a sort control, and the order is a view rather than a stored fact**
    (ADR-0049, extending ADR-0002). `s` cycles `GroupSort` through `added → name ↑ → name ↓ → servers ↑
    → servers ↓ → added`; the mode is in the modal's **title** (` Groups · sort: name ↑ `) and not only
    in the expiring flash. Nothing is written to the database, which is what makes "стандартное …
    запомнить порядок до применения сортировки" cost nothing: `Original` **is** the database's order,
    untouched, so clearing the sort restores the hand-arranged order by never having disturbed it. The
    rejected alternative — writing through `reorder_groups` — would have sent one UPDATE per group,
    invalidated every `updated_at`, and *destroyed* the user's arrangement, because `reorder_groups`
    renumbers rows from the list it is handed;
  - **the order is computed, never cached.** `UiState::group_order()` returns the permutation on demand;
    there is deliberately no `group_order: Vec<usize>` field, because `groups` is assigned from six
    places (bootstrap, reload, reorder, delete, refresh, import) and a cached permutation would have to
    be invalidated at every one of them — the failure mode being a cursor that points at one row while
    `Enter` acts on another, the class of bug the virtual entry's offset already had to be written out
    of the code once. `sort_by` is stable so equal keys keep the database's order, and name comparison
    is case-insensitive and allocation-free (`flat_map(char::to_lowercase)`) because `str::cmp` is a
    byte comparison that would put every uppercase name above every lowercase one;
  - **`Default` is pinned first inside the sorted part, and only there.** It is where a new user's
    servers land and where an import goes unless a group is named, so a sort that buried it would hide
    the one group that always has something in it; `Original` does not pin it, because there the user's
    own arrangement is the answer. Matched by name, case-insensitively — the schema has no "this is the
    default group" column, and a rename un-pins it, which degrades to "sorted like any other group"
    rather than to a wrong row. The virtual `Zapret` entry needs no rule: it is not a row in `groups` at
    all, and `group_ref_at` places it ahead of position 0 in every mode;
  - **every surface that numbers or walks the list reads one permutation.** `group_ref_at`,
    `group_ref_position`, `group_manager_rows` and the group bar all go through `group_order()`; the bar
    reads `current_stored_group_position()` rather than `current_group_index()`, because `]` steps
    through the sorted order and a bar numbering the database's order would count `3/40` then `37/40` on
    the next press. Three call sites had to stop treating a `groups` index as a modal position — the
    `G` modal's opening cursor and the three places that reopen it after creating, editing or deleting a
    group — which is a bug this change surfaces rather than creates; they now convert through
    `group_manager_position` / `clamp_group_position`, and the clamp is against `group_count()` (the walk
    order's length) rather than `groups.len()`, so the cursor is no longer pulled off the virtual row by
    one. A manual move (`K`/`J`) is **refused** while a sort is active, with the message naming the key
    that clears it: `reorder_groups` writes the database order, which is exactly what the view is not
    showing;
  - **tests.** `group_sort_tests` pins the cycle (a ring that visits each mode once), `Original` as the
    database order *including* an unpinned `Default`, case-insensitive name sort with the pin, stable
    size sort with the pin, the `[`/`]` walk following the sorted order with the inverse holding at every
    position, and the virtual entry staying first in every mode;
    `the_zapret_control_separates_the_tier_from_the_traffic` walks all four header states and ends on the
    reported lie — an engine row still saying `Running` over zero running exits, which must read
    `Armed`;     `the_zapret_control_paints_its_four_states_distinctly` pins the four colour pairs; and
    `the_modal_lists_the_stored_groups_in_the_sorted_walk_order` pins the modal's numbering against the
    walk order with the pinned group leading; `a_tun_connection_and_an_armed_tier_coexist` is the
    regression guard for the reported symptom — with TUN up, the virtual entry is still present, the
    walk still counts it, and the header still reads `Armed` rather than claiming traffic;
  - **gates, in order**: `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets
    --all-features --locked` clean; `cargo test --workspace --locked --no-fail-fast` — 578 passed,
    0 failed, 1 ignored (`neko-tui` lib 94); `python3 scripts/verify-static.py` 79 pass / 1 known fail
    ("no generated build caches"). Clippy is unchanged (measured by `git stash push -- crates/`,
    counting, `git stash pop`): `neko-tui` 28 lib warnings and `neko-control` 9, both equal to the
    baseline at `08123cc`, so this stage adds none.

## Unreleased — iteration 15

- **cut the direct host-engine track out of the tree — the recipes, the scripts, the macOS `zapretd`
  path and the winws scaffolding around it — leaving the container exit as the raw tier's one path**
  (ADR-0044 executed; the compiler targets and the upstream pins stay as deprecated, tested code).
  The stage follows the record `docs/iteration_reports/nekotui-rs-iteration-14-report.md` §8 left as
  "next", and every gate was run before anything was deleted:
  - **`just`: the two host-engine recipe families are gone.** All 13 `zapret-dev-*` and all 10
    `zapret-pkg-*` recipes, plus `zapret_env`, `proxy_env` and `zapret_cli_env` — they prepared a host
    engine and a sandboxed home the container replaced. What is left is one raw-tier surface:
    `zapret-ctr-*` (ecosystem + the product's `exit up|down|status` wrappers), the repository-level
    `test-zapret` / `test-zapret-golden` / `zapret-check` / `zapret-ref-check`, and `run-package`.
    `just setup`'s hint now names `just zapret-ctr-setup`. The fetch itself survives where the
    container needs it: `cargo run -p xtask -- zapret-engine --target <linux-triple>` is exactly what
    `scripts/zapret-ctr.sh build` calls, and the Flowseal corpus import is `zapret-ctr-import`;
  - **`scripts/stage-zapret-engine.sh` deleted** (it existed only for `zapret-pkg-*`), and the
    `run-package.sh` / `run-package.ps1` "the engine is absent, run `zapret-pkg-setup`" signposts
    replaced with the container's story — a bundle is complete as staged and the raw tier reaches it
    through an exit. `scripts/archive-release.py` keeps its refuse-to-archive guard (ADR-0031 still
    forbids shipping engine bytes) but no longer names a recipe that does not exist;
  - **the macOS `zapretd` path is deleted**: `neko-runtime::zapret::engines::zapretd`,
    `neko-runtime::zapret::ctl` and `neko-platform::zapret_daemon` are gone, and with them the
    macOS arms of `host.rs` (which now falls through to the refusing placeholder),
    `coordinator.rs`'s `daemon_datapath_running`/`stop_orphan_daemon`/`remove_daemon_jobs`/
    `install_zapret_jobs`, `recovery.rs`'s `stop_raw_tier`, `capabilities::foreign_install`, the
    `zapret_daemon_commands`/`zapretd_foreground_command`/`zapretd_guard_command` elevation
    builders and their tests, `ZapretService::macos_socket_path`'s lookup, and the whole
    placement report of `nekotui zapret status` — one line now: the raw tier runs in a container
    exit. The refusal a macOS host gets from the deprecated fallback names the retirement rather
    than a bootstrap step. `ZapretPlacement`/`Install service` remain but are inert (`Ok(())`
    everywhere), because the type is threaded through spawn signatures and no longer decides
    anything;
  - **the winws scaffolding on the way to a binary is gone**: the staged-engine script's Windows
    branch, the `run-package` signpost, and every `just zapret-dev-*` reference in `xtask`, the
    installers' comments and the scripts' prose. What deliberately **stays** — marked DEPRECATED in
    the manifest, the installer headers and `docs/upstream-pinning.md` — is the pin surface:
    `upstream/zapret-for-mac.toml`, the Windows members of `upstream/zapret.toml` and
    `scripts/install-zapret.sh`/`.ps1`, because they are the published ADR-0031 release asset and
    the xtask test asserts their digests against the manifests. The **Linux `nfqws`** target is the
    live one: `zapret-ctr.sh build` fetches it for the carrier's architecture;
  - **kept on purpose (not sure enough to delete)**: the compiler's `ZapretdToml` and `WinwsArgv`
    targets with `zapret_toml_golden` — pure, tested functions with no path leading to them — the
    Linux host `nfqws` engine as ADR-0044's fallback (`HostEngine { engine, reason }`),
    `capabilities::probe_all`'s three-engine report, and `archive-release.py`'s forbidden-member
    guard. Each is one `Deprecated (ADR-0044)` header away from being obvious to the next reader;
  - **the `G` groups modal now lists the virtual Zapret group while the tier is enabled.** The user's
  report: pressing `G` with `z` on did not show the group they had just armed, because the modal
  rendered `state.groups` (the stored rows) while the virtual entry exists only in the navigation
  order. The row list is now one function, `group_manager_rows`, used by the render **and** mirrored
  by the input handler, so the cursor and Enter act on the row the user reads: position 0 is the
  virtual entry when it is present (the same position `[`/`]` walks), it is typed `Zapret` where a
  stored row prints `Manual`/`Subscription`, it carries the strategy count instead of `srv`/`rev`,
  and its `*` marker follows `zapret_view` rather than `current_group_id`. Enter goes through
  `switch_group_position`, so it enters the view (no API call — a view is not a selection) or selects
  the stored group the position maps to after the offset; `N`/`e`/`D` and reorder answer "the Zapret
  entry is virtual" on position 0 instead of acting on the *shifted* stored row, which is the bug an
  un-offset `state.groups.get(*index)` would have been. Three tests pin the row order, the fallback
  with the tier off, and the two independent markers;  - **gates, in order**: `cargo fmt --check`, `cargo check --workspace --all-targets --locked`
    (warning-free), `cargo test --workspace --locked` (all suites, 0 failed), then the deletions and
    the gates again. `scripts/verify-static.py` reports one pre-existing failure unrelated to this
    work (`check_archive_hygiene` bans `.git`/`target`/`dist` inside any checkout, so it fails
    everywhere it runs); the 79 real checks pass.

## Unreleased — iteration 14

- **made the strategy tester measure the strategy again, moved an exit's published port into the shared
  AUX pool, and gave the virtual group a `C` column, a graded verdict colour and a router check of its
  own** (ADR-0046 and ADR-0047; ADR-0047 supersedes ADR-0045 decision 3). Seven reports from one session
  on the container exit, and the first is the one that explains the other six.
  - **the tester was judging every strategy on the host's direct path.** The probe was an ordinary HTTPS
    GET through this process's stack, and its whole value rested on an assumption inherited from the
    reference: the request is direct *and* the engine under test is in the same stack. `Flowseal` can
    assume that because `winws` desyncs the machine's own traffic through WinDivert, and our deprecated
    host engine worked the same way. ADR-0041/0044 ended it — a container exit's netns **is** the scope,
    so a request issued from here never meets an engine. The probe kept answering: it measured the
    direct path under every strategy's name, a stable **2/9** ("two of the nine endpoints answer from
    this machine unproxied"), stable because nothing the sweep did could change it. The variation the
    user remembered — including 9/9 — came from the host engine actually being in the path;
  - **a probe is now routed, and the route is part of the claim.** `ZapretProbe::probe` takes a
    `ProbeRoute::{Host, Socks(u16)}`, `HttpsProbe` builds the client per route, and the route rides on
    `ZapretTestReport::route` — "this strategy scores 2 of 9" and "…measured through the exit at
    `127.0.0.1:2081`" are different claims. The SOCKS route is `socks5h://` and the `h` is load-bearing:
    it makes the exit resolve the name, so the DNS query travels the path the connection does; `socks5`
    would resolve on the host and hand the exit an address, leaking the query onto the very path this
    subsystem exists to repair. The client is built per probe, because an exit's published port is an
    identity that gets re-pointed between strategies. `plan_test_route` uses a running exit when one
    exists, starts one when the tier can serve, and falls back to `Host` only when it genuinely
    cannot — and `test` consults §9.4's rate-limit window **before** planning, so a cached answer costs
    no container. The reference sends a ranged **POST** of 64 KiB where we send a ranged GET; the route
    is the load-bearing fix and the method is orthogonal, recorded in ADR-0046 so it is not
    rediscovered;
  - **an exit publishes from the pool the AUX listeners use.** `HOST_PORT_BASE` goes **12081 → 2081**.
    The user's report is that the separate range cost more than it bought — a strategy reachable only on
    `12081` is a second class of foot-out, and a client is configured with the ports it already uses for
    AUX. The `exit.rs` "three disjoint ranges" contract is **replaced, not amended**: one pool, two
    writers, and the safety is `ports::allocate_reserved(preferred, span, reserved)` whose reserved set
    is the runtime's applied **and planned** AUX ports ∪ the ports other exits publish on. The planned
    half is the one a bind probe cannot see — between "the runtime decided on 2083" and "sing-box is
    listening on 2083" the port is free to bind and must still be reserved. The runtime's side needs no
    change: `find_available_port` already binds, and a LAN-shared exit binds `0.0.0.0`, which fails the
    loopback probe as well. The honest cost, recorded in ADR-0047, is that exits and VPN AUX servers now
    compete for the same fifteen slots, and a full pool is a `PortBusy` rather than a silently chosen
    port;
  - **an exit can be shared to the LAN like any other AUX.** `shift+-` on a strategy row re-points the
    container's publish mapping from `127.0.0.1:<port>` to `0.0.0.0:<port>` on the **same** port, so
    every client already pointing at it keeps working. The fact is the container label
    `nekotui.zapret.lan` (`1`/`0`) rather than a host-side field, because the container **is** the state:
    `exit status` reads it back from the runtime, so a restart preserves it and the reported fact cannot
    drift from the mapping. `exit_share` refuses a strategy that is not connected — a share key does not
    connect, and starting one there would be a second, hidden way to bring a datapath up;
  - **the `m` window names the address a user can actually dial.** A LAN-shared listener carries
    `0.0.0.0:<port>`, which is a bind address and not something anyone pastes into a client on another
    machine, so the window shows the machine's real LAN address at the top
    (`neko_platform::net::local_ipv4`, the UDP-connect trick, no new dependency) and prints
    `<lan_ip>:<port>` in place of the wildcard on every shared row. When the address cannot be
    discovered the loopback endpoint is printed rather than a fabricated one, because a wrong address is
    worse than an obviously-unresolved one;
  - **the virtual group's table is about the channel, not the platform.** The `S` column with `*` marks
    becomes **`C` (connected)**: `-` while the exit is connected, `=` while it is also shared to the
    network, blank otherwise — the same flag the `m` window and the carrier read, so the three surfaces
    cannot disagree. The `platforms` column is **removed**: every host now runs the same Linux container,
    so a per-row platform list was a claim about a distinction the product had stopped making;
  - **the verdict colour became a gradient over the numbers** (the user's rule): `≤2` of 9 is grey, a
    full house is green, anything between is blue. It is computed from the **answered count** rather than
    the outcome and from `total` rather than a hard-coded nine, so a changed target set does not silently
    change the meaning;
  - **the `z` button distinguishes "on" from "the router is there".** `ZapretControl::{Off, On, Lost}`:
    purple when the tier is enabled **and** the container router is available, red when it is enabled but
    the router is known-unavailable, header-muted otherwise. *Unknown* counts as `On`, deliberately — a
    control that flashes red because a read has not landed yet would teach the user to ignore the colour;
  - **entering the group checks the engine asynchronously**, because the edge case is "the subsystem was
    enabled and then the user closed Docker". The switch requests a router check instead of blocking a
    render, a **2 s** timeout counts as unavailable, and the result is a modal naming the engine state
    and the ecosystem commands to start it (`container_router_guidance`, the same guidance the CLI and
    the carrier print). The check is re-requested every 5 s while the tier is enabled, so the red state is
    reachable without reopening the window, and nothing here ever `block_on`s a container CLI;
  - **new surface.** `ports::allocate_reserved` (with `allocate` delegating to it);
    `ZapretService::exit_share`, `exit_up_with(selector, port, share_lan)` and `exit_port_reservations`;
    `ZapretExitRow::dial_endpoint(lan_ip)`; `neko_platform::net::local_ipv4`; `POST /v1/zapret/exit/lan`
    with `ZapretExitLan`, and `Client::zapret_exit_lan` / `AppService::zapret_exit_lan`. `ToggleLan` in the
    zapret view now reaches `zapret_lan_toggle` rather than being swallowed by `is_server_row_action` —
    exactly the guard-order bug ADR-0045 documents for `ToggleAux`;
  - **still open, and unchanged here.** ADR-0045's list stands: the deprecated host engine ignores the
    pinned port; `exit_up` still does not reach the coordinator, so the TUN exclusion is enforced by the
    UI and not by the backend; `stop_runtime` versus the containers is undecided; and an exit is still not
    registered as a stored server, so the `C` column and the `m` window read the container labels rather
    than a database row.

  Verified: `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets --all-features
  --locked` warning-free; `cargo test --workspace --locked --no-fail-fast` green; `scripts/verify-static.py`
  79 passed with its one pre-existing build-cache failure.

## Unreleased — iteration 13

- **stopped the `Zapret` group from activating a strategy nobody named, made `Enter` refuse instead of
  starting one, and gave the AUX keys something to start** (ADR-0045, superseding ADR-0040 decision 2).
  Three reports from one session on the now-live virtual group, and the first one is a **reversal**
  rather than a preference:
  - **the remembered strategy is gone, and so is the first-row fallback.** ADR-0040 added the memory
    because `disable` clears the catalog's `active` column and the chain ended at `strategies.first()`,
    so a user with 74 strategies was always given the first. That reasoning stopped holding when
    ADR-0044 changed what "activating a strategy" *is*: enabling one now starts a **container exit**, a
    per-strategy traffic path on an AUX channel — so a plane that picks a strategy on the user's behalf
    picks a **path** on their behalf, and the memory was strictly worse than the first-row default it
    replaced because it re-armed the *previous session's* choice. `active_zapret_selector` is now
    "the cursor's row, else the row the engine reports as active, else `None`", and `None` is an
    answer rather than a failure: the caller turns it into a notice that distinguishes an **empty
    catalog** (import one) from a **catalog nobody has chosen from** (choose one), because collapsing
    those two sent a user who had already imported seventy strategies looking for a missing import;
  - **`Enter` on a strategy row now refuses, with a modal that names the keys which work.** ADR-0042
    decision 1 made a zapret exit AUX-only and said the refusal must be visible; what it did not settle
    is *which key* it sits on, and `Enter` had been a working alias for "start this strategy". Keeping
    it was the worse option — `Enter` means "make this the Primary", so the alias would have made **the
    one key that must never promote a strategy the quickest way to start one**. The modal is dismissed
    by `Enter` as well as `Esc`: nothing is being confirmed, and an `Esc`-only modal traps the user in
    the one interaction where the obvious key does nothing;
  - **`+` and `shift+<n>` in the view now start and stop a container exit.** They mean on a strategy row
    exactly what they mean on a server row — "make this reachable as an AUX channel", pressed again to
    take it away — so the two views do not teach different hands. `shift+<n>` names the n-th **published**
    port (slot 1 is `HOST_PORT_BASE`, 12081, and the span is 15 ports, one per AUX slot the runtime can
    hold). The mapping is `neko_control::exit_slot_port` rather than arithmetic at the call site, for the
    same reason the other two ranges are allocated in the control layer — a caller that re-derives a port
    range is a second source of truth for it and the failure is silent — and `exit_up` now **refuses** a
    caller-supplied port outside the range, because the three ranges abut and this is the one door that
    takes a number from a keystroke. The toggle re-reads the exit list before deciding, since starting a
    *second* exit for one strategy is the one outcome it must not have, and a move between slots is a
    stop-then-start because `exit_up` only removes the container at the target name;
  - **the `m` window's AUX list now carries the exits**, as `AUX 127.0.0.1:<port> → <strategy>`. An exit
    has **no outbound address** — its traffic leaves through its own container — so the remote
    `host:port` a *server* row carries would be a lie here; what it does have is a **local listener**,
    and that is the string a user pastes into a universal SOCKS client. The bare port was shown first
    and the user corrected it: `12081` is not something a client can be pointed at, and `127.0.0.1` is
    not invented — it is the address the port is actually published on. The string comes from
    `ZapretExitRow::endpoint`, the sibling of `ZapretExit::endpoint`, so the CLI's `endpoint` line and
    this row cannot drift apart. Three states are kept distinct rather than collapsed: *not read yet*,
    *read and empty* (with the carrier's guidance when there is no runtime), and *rows* (with the
    runtime's own state word when an exit is stopped). Collapsing the first into the second would have
    the window claim "no exits" on a machine whose container daemon is simply stopped — the one reading
    a user would act on by rebuilding something that was never broken;
  - **`z`-on now arms the tier rather than activating a strategy, and `z`-off stops every exit.** The
    container placement broke the assumption that "the tier is on" and "an engine is running" are the
    same fact: there is no host-side engine process at all, so the tier can legitimately be on with
    nothing steering. `ZapretEngineStatus::Armed` names that state (`0008` adds `armed` to the `status`
    CHECK), and `zapret_enabled()` is the wide predicate that drives the group's presence and the
    toggle, while `zapret_active()` stays the narrow "is a packet being touched" that the header and the
    reset prompt ask — folding the two together would make the virtual group vanish the instant the user
    armed it, taking the strategies with it. Arming **verifies the container-router subsystem** first
    and refuses with `ZapretExitStatus::advice` when it cannot serve, so a lit control is never a
    control with nothing behind it. It starts no exit and names no strategy: `armed_snapshot` clears
    `active_strategy_id` and deliberately **keeps** `last_strategy_id`, because arming is not a choice
    and forgetting the user's strategy there would be a `disable`'s job done by the wrong operation.
    `z`-off is `disable`, which already tears down **both** placements and treats "no container runtime"
    as the proof that there are no exits rather than as a failure;
  - **fixed the AUX keys being unreachable inside the view they were written for.** `+` and `shift+<n>`
    were given an arm in the view's dispatch and left on `is_server_row_action`, whose guard runs
    *before* the dispatch — so the keys answered "that acts on a server row · ] to go back to a server
    group first" and the handler was dead code. They are no longer server-row actions: on a strategy row
    they mean what they mean on a server row, with a container exit as the channel. `shift+l` stays
    refused — a strategy has no LAN to share — and `l` stays on the list but is spared by the caller,
    because inside the view it is the sweep;
  - **repaired a migration that deleted a column, and the version counter that was never bumped.**
    `0008` rebuilds `zapret_engine_state` to widen its `status` CHECK, and a rebuild restates the table
    in full — so its `CREATE TABLE`, written from the schema as it stood *before* `0007`, silently
    dropped `last_strategy_id` and the copy could not save it. Every read of the engine slot then failed
    with `no such column: last_strategy_id`, which took `z` down with it. `0008` is corrected, and
    `CURRENT_SCHEMA_VERSION` goes from **7** to **9** — it had been left at 7 when `0008` was added,
    which also meant the pre-migration backup was skipped. Because a migration is applied once and never
    revisited, fixing the file cannot help a database that already ran it, so
    `repairs/0009_zapret_last_strategy_restored.sql` adds the column back behind a `PRAGMA table_info`
    probe: SQLite has no `ADD COLUMN IF NOT EXISTS`, and an unguarded one would break every *correct*
    database. The batch lives in `repairs/` rather than `migrations/` because the files there are the
    recipe for building the current schema from empty — which `scripts/verify-static.py` does as a gate
    — and a repair for one broken shape is not part of it. A test asserts that a repaired table and a
    freshly created one are `PRAGMA table_info`-identical;
  - **new surface.** `ZapretService::enable_at(selector, port)` beside `enable`, and `ZapretService::arm`
    beside them; `ZapretExitRow::endpoint`; `AppService::zapret_exits` / `zapret_exit_down` /
    `zapret_arm`; `GET /v1/zapret/exit`, `POST /v1/zapret/exit/down` and `POST /v1/zapret/arm`; an
    optional `port` on the wire's `ZapretEnable` (`serde(default)`, so an older payload stays valid).
    The separate `exit/down` route exists because several exits run at once (ADR-0042 decision 2, Р9),
    so turning one strategy off must not be `zapret_disable`, which stops the whole raw tier.
    `ZapretExitStatus`/`ZapretExitRow` and `ZapretExitTarget` gained `Serialize`/`Deserialize`, without
    which a TUI talking to a daemon would silently show an empty exit list — the worst outcome, because
    it reads as "nothing is running";
  - **recorded what is still open** in ADR-0045: the deprecated host engine ignores the pinned port; the
    exit path still does not consult the TUN exclusion (`exit_up` never reaches the coordinator — the TUI
    guards it, the backend does not); `stop_runtime` versus the containers is still undecided (§7.2); and
    an exit is **not yet registered as a stored server**, so the `m` window lists the exits beside the
    runtime slots rather than *as* them — that is the plan's Ф5 "binding the AUX slot".

## Unreleased — iteration 12

- **made the container exit the raw tier's main path, and demoted the per-platform engines to a
  labelled deprecated fallback** (ADR-0044, narrowing ADR-0041 decision 2). The report was one line
  long: on a machine where `just zapret-ctr-setup` had already built the whole ecosystem, pressing `z`
  said *"the zapretd raw-tier engine is unavailable … fetch it with `just zapret-dev-setup`"*.
  - **the defect was in the control flow, not the wording.** `ZapretService::enable` resolved the
    **host** engine — `CompileTarget::host()` → `zapretd` on macOS, `nfqws` on Linux, `winws` on
    Windows — and failed when that binary was absent, even though the placement the project had just
    chosen was ready to run the same strategy. Rewording the error first was tried and was not enough:
    it still returned an *error*, so the raw tier still did not come up on a machine that could run it;
  - **`enable` now goes to the exit, and the host engine is only the fallback.** `enable` →
    `enable_exit` → `exit_up`, so the strategy is compiled for `exit_target()` = `nfqws` on **every**
    platform and the host needs no engine at all: no `zapretd`, no `launchd` job, no `pf` anchor, no
    `nfnetlink_queue` on the host. On macOS this is a change of compile target — the host path would
    have produced a `zapretd` TOML document — so a strategy only the Darwin daemon could express is
    now refused on the main path. `enable` also **returns immediately** and prints the endpoint, since
    a container outlives the command and the Ctrl-C wait only ever existed for a child process;
  - **the fallback is real and it is not silent.** The host engine is still tried when the container
    tier cannot serve, so a machine with no container runtime keeps a working product — but
    `ZapretEnableOutcome::placement` says which one took the strategy (`Exit { container, endpoint,
    strategy }` or `HostEngine { engine, reason }`), the CLI prints it, and the deprecated path also
    prints why it was reached and what would move the user off it. When **both** fail — now the only
    way a raw-tier error reaches a user — the detail carries both failures, so the message stops
    under-reporting what was attempted;
  - **`disable` tears down both placements**, and reads `UnsupportedEnvironment` from the exit half as
    *success*: "there is no container runtime" is the proof that there are no exits, not a failure to
    stop them, and treating it otherwise would make `z`-off fail on every machine without Docker. The
    host half is best effort for the same reason — a service with no coordinator handle still has
    exits to stop — and a genuine failure is reported *after* the host half ran, so a user who cannot
    stop the exits still learns the host engine is down;
  - **"deprecated" is now a label in the code, not only in the docs.** `host`, `capabilities`,
    `engines`, `supervisor` and `capture` each carry a `Deprecated (ADR-0044)` notice in their own
    header, and the runtime module table marks `exit`/`carrier` as the main path with the per-platform
    rows beside them — because a doc-only demotion leaves the code looking like two equal options.
    `capture` is deprecated **as a host rule only**: the renderer is the same function that produces
    the batch the container's entrypoint applies. Nothing was deleted — ADR-0028's pins still resolve
    and `just zapret-dev-*` still works — they are simply no longer on the way to a running strategy;
  - **still open, and stated rather than inherited:** `zapret_plane_held()` is still true while an
    exit runs, so starting TUN is still refused. That is conservative rather than wrong (ADR-0041: a
    host TUN still carries the container's packets) but handbook §7.4 claims the rule-level conflict
    disappears, so it needs re-examining. Handbook §7.2's fork — whether a reset stops the containers
    — remains undecided, as does binding an AUX slot to an exit (handbook §7.1), which is what turns a
    running exit into routed traffic.
- **built the zapret container exit, and then moved its lifecycle out of the build tier into the
  product where it belongs** (ADR-0041, handbook §3-§5; checklist
  `docs/architecture/zapret-ctr-checklist.md`). Two halves, and the second is a correction of the
  first: the exit was built and measured, and building it that way turned out to put the *strategy
  choice* in a shell script.
  - **the exit works, and the measurement is the point.** A container whose netns *is* the scope: a
    TCP connection terminates at its SOCKS listener, `sing-box` exits directly inside it, `nfqws`
    desynchronises that exit, and the host sees a SOCKS server on loopback. Through it, `youtube` and
    `discord` return **200** while the same URLs fail directly from the host; the control — the same
    image, the same resolver, SOCKS **without** `nfqws` or the rule — fails the same way the direct
    path does, which holds everything constant except the desync. The capture rule lives inside the
    container's netns; the host owns none;
  - **the host half is in the product, not in a pipeline.** `neko-runtime::zapret::exit` renders a
    strategy into exactly what the container mounts — `argv.txt` (one token per line, `--qnum`
    first), `rule.nft` (`capture::ruleset`, so the batch the container installs is the batch the host
    would), `singbox.json`, and the materialised assets — and `exit_target()` is spelled out as
    `NfqwsArgv` rather than derived, because on macOS `CompileTarget::host()` is a `zapretd` document
    that a Linux container can run *nothing* from. `--qnum` is added in **one** function shared with
    the host engine, since the queue number is also rendered into the rule and a second spelling could
    disagree with it — an engine bound to a queue nothing feeds, alive and desynchronising nothing.
    A token containing whitespace is **refused** rather than written, because the entrypoint reads the
    file with `$(cat …)`;
  - **the correction: `just` and the script now build the ecosystem and nothing else.** The first
    version had `up`/`down`/`export` in `scripts/zapret-ctr.sh`, which rendered a strategy, published
    a port and started a container — so the build tier chose which strategy ran and where, and the
    product could not answer "what is this AUX slot pointing at" at all. What gave it away was the
    port: the container published `127.0.0.1:2081->2081/tcp`, i.e. **into the 208x range nekotui
    allocates AUX listeners from**. There are now three ranges with three owners and a test that fails
    if they overlap: **208x** the AUX listener (nekotui's `cfg.socks_port`), **12081+** the port the
    exit is published on (nekotui's choice, `HOST_PORT_BASE`), **1080** the container's own listener
    (the image's contract). `docker ps` now shows `12081->1080/tcp`;
  - **the lifecycle is `nekotui zapret exit up|down|status`**, over `neko-runtime::zapret::carrier` —
    a thin adapter across the runtime's own CLI, because Р8 says there is no protocol between host and
    container. `up` resolves the strategy, **chooses the port** (the one an exit already running that
    strategy publishes, else the first free above the base through the same collision-checked
    `ports::allocate` the AUX slots use, which is what makes a repeat idempotent instead of piling up
    containers), removes the previous container **before** rewriting the bundle it has mounted,
    publishes `127.0.0.1:<host>:1080`, and then **verifies the bundle is visible inside the
    container** — because a bind mount of a path the carrier does not share yields an empty directory
    rather than an error, and the symptom is "the strategy is doing nothing". `down --all` filters on
    the `nekotui.zapret.exit=1` **label**, not the name, so a container a user named by hand is
    reported and never claimed; verified against a leftover container from the old recipe. With no
    runtime at all, `exit status` prints the ecosystem commands to run instead of failing — and the
    same guidance is in the error's detail, so the CLI, the TUI and the message say one thing;
  - **the `just` recipes lost `zapret-ctr-up`/`zapret-ctr-down`** and gained three that are the
    product's commands with `NEKOTUI_HOME` filled in; the script's removed subcommands answer with
    where they went rather than "unknown command", since that is the message a user following an older
    instruction will see. The script's state directory moved to `AppPaths::zapret_ctr_dir()`
    (`<home>/data/zapret-ctr`) and is derived from `$home` rather than spelled out, so the two tiers
    cannot disagree about where a bundle is;
  - **still open, and named rather than implied:** binding an AUX slot to an exit. The mechanism
    exists and works — an exit is a SOCKS server on loopback and `+` makes it AUX like any other
    server — but the server has to be added by hand today; registering it from `exit up` is the next
    step, along with Р9 (several exits at once), Р10 (a zapret exit is AUX-only) and the `l`-sweep.
- **made `Enter` change only the Primary role, and gave "reset everything" its own confirmed key**
  (ADR-0043, reversing handbook §9.3 item 3's `sole active Primary -> stop SOCKS/TUN runtime` and
  narrowing §9.4's key list). One reported symptom — *"I pressed Enter and the AUX servers fell off"*
  — turned out to be **two** defects in one branch, and the second was worse than the report.
  - **the set was destroyed before the coordinator saw it.** `connect_primary` built `vec![one]`, so the
    incoming connection set was never read and the coordinator was handed a plan with no AUX
    connections in it — it then correctly stopped the AUX slot. The method now rebuilds the set from
    `current.desired`, the way `toggle_aux` already did, through a **pure** `with_primary` helper, so
    the invariant is testable without a store, a coordinator and a process spawn;
  - **and in the common case the key was a full teardown.** The same branch fell through to
    `stop_runtime()` when the cursor server was the sole active Primary, and that stops *everything* —
    the system proxy, TUN, AUX, Xray and the zapret raw tier. `Enter` on the already-active Primary is
    now a **no-op with a notice** naming the reset key, and `Enter` never stops a plane;
  - **the former Primary is released, not demoted** (`Р2 = B` of the aux-scoping plan). One in, one
    out: the set never grows on a switch, so the 16-connection limit cannot be reached by pressing
    Enter repeatedly, and no SOCKS port is handed to a server the user did not put there. The Primary
    **port is a role, not an identity** — the incoming server inherits the outgoing Primary's port and
    LAN exposure, so applications pointed at that port keep working across a switch;
  - **reset is `Shift+Enter`, with `\` as the half that always arrives.** `\` is not a fallback: the
    module already documented that most terminals drop the modifier on Enter and deliver a plain
    `Enter`, which would silently turn the reset key into "change the Primary role". Both keys are in
    the footer, because `BINDINGS` is the single source for input, help and footer. The AUX toggle
    loses nothing — `+` stays and `Alt+Enter` is kept — but it **gives up `Shift+Enter`**, or the
    destructive and the additive action would share one keystroke;
  - **the confirmation names what will stop.** Planes are read from the *held* predicates (ADR-0039),
    and the AUX line is a count of live AUX connections rather than the word "everything". With
    nothing running there is no modal at all, only a notice. Handbook §9.3, §9.4 and §15.12 are
    amended in the same change, so code and contract cannot diverge;
- **made the zapret capture rule exclude the engine's own desync mark** (Ф1 of
  `zapret-aux-scoping-implementation-plan.md` §2.4; a prerequisite of the container track, not part of
  it). `nfqws` marks the packets it injects with `0x40000000` (`--dpi-desync-fwmark`'s default) and
  upstream's own rules exclude that mark — ours did not, so the engine's fakes could come back to the
  queue that produced them. The clause now renders **before** the transport match, in the order
  upstream uses, because a clause after the match would mean "handed to the engine, then decided
  against". The value lives in one place, `zapret::capture::DESYNC_MARK`; the compiler gained
  `RESERVED_PASSTHROUGH_FLAGS` so an imported strategy cannot cancel the contract through
  `Technique::Unknown`'s escape hatch — such a flag is **reported in `dropped`** (the strategy still
  runs) rather than passed through or rejected wholesale.
- **fixed a silent desync failure that made every `fake`-family strategy do nothing, and answered the
  container track's gate** (Ф2 of `zapret-aux-scoping-implementation-plan.md`; record:
  `docs/architecture/zapret-container-carrier-verdict.md`). The container spike found the bug, and then
  the gate turned out to be a different question than the one written down.
  - **the mode was never emitted.** `collect_fake`, `collect_host_fake_split` and `collect_faked_split`
    built their knobs but never pushed the `--dpi-desync` mode, so `general-alt9` compiled to
    `--dpi-desync-repeats=6 … --dpi-desync-hostfakesplit-mod=host=…` with **no `--dpi-desync=`**:
    `nfqws` started, read its profiles, bound its queue and desynchronised nothing. Silent, and
    indistinguishable from "this strategy does not work on this network". The mode is now derived in
    one place (`desync_mode`, called from `collect_op`), which removes the class rather than the three
    instances, and the new `zapret_argv_parity.rs` checks the invariant **per profile** over all 21
    strategies of the parity corpus — a strategy-level "the argv contains a mode somewhere" would have
    passed on a nine-profile strategy with eight of them broken;
  - **the gate is carrier forwarding, not NFQUEUE.** `nfnetlink_queue` is present on *both* carriers
    tested, so Р6's question was the wrong one. What decides the outcome is whether the carrier
    forwards packets at L3 or terminates the container's TCP in userspace and re-opens it: Docker
    Desktop does the latter (the host socket belongs to `com.docker.backend`), in **all three** network
    modes, and there the desync does not exist — `split`/`disorder` are reassembled away, and
    `hostfakesplit`'s fake is consumed as stream data, which is the `bad record mac` that was observed.
    Colima with `--network-address --network-preferred-route` forwards (the VM's route goes out `col0`,
    the vzNAT interface, and the host owns no socket), and there ALT9 opens YouTube **and** Discord,
    with the ablation failing and passing as the engine is stopped and started. Default Colima is
    `user-v2` — the same gvproxy as Docker Desktop — and fails identically, so the flags are
    load-bearing, and `podman machine` uses the same proxy and does not help;
  - **one diagnostic predicts it.** Holding a connection from a container and looking for a host socket
    to the same address named the outcome correctly on all three carriers. That is the criterion
    `zapret-ctr-doctor` should test (plan §4 item 11), and it needs neither a DPI nor a strategy;
  - **the exit has a DNS obligation nobody had written down.** On this network `8.8.8.8` answers
    `NXDOMAIN` for `www.youtube.com` while resolving `discord.com` normally, and `nfqws` has no DNS
    handling at all — so a container that inherits a poisoned resolver cannot be fixed by any desync
    mode. With a resolver that answers truthfully, the same engine and rule opened YouTube unchanged;
  - **`just zapret-ref-check`** asks a known-good reference (a Windows host on this LAN running ALT9
    over SOCKS) what the network is doing right now, so a failure of ours can be told apart from an
    unwinnable link — the distinction whose absence is what made the compiler bug above look like a
    network problem.
- **made a strategy test reachable, as a sweep, and made `z` remember the strategy the user chose**
  (ADR-0040, extending ADR-0037 decision 3 and ADR-0036 decision 2, and superseding ADR-0035
  decision 4's interim rule as far as a bare `z` is concerned). Two asks from one session; the first
  one's reconnaissance changed its shape.
  - **the tester was complete and unreachable.** §9.4's prober — the fixed endpoint set, the 60 s
    per-strategy rate limit that survives a process boundary, the persisted verdict — was already
    built, and there was no way to reach it: no `Client::zapret_test`, no route, no binding. That is
    why the feature read as absent;
  - **so `l` in the virtual `Zapret` group is a *sweep*, not a probe.** The probe is an ordinary HTTPS
    GET through the OS stack, so it measures **whatever datapath is currently steering** — it cannot
    address a strategy, and a "test this strategy" that did not activate it would report the
    *incumbent's* result under the candidate's name. `ZapretService::sweep_step` is therefore
    `enable` → `test(refresh = false)` → re-`resolve`, and `run_zapret_sweep` walks it from the cursor
    row to the end of the catalog. `refresh = false` because the rate limit exists to stop a *process*
    re-probing inside a minute, and a 74-row walk whose second half was answered from the first half's
    cache would be measuring nothing. The **first failure ends the walk** — continuing would measure
    the remaining rows against a datapath the failed step never established — and the pre-sweep
    datapath is restored on every exit path including cancellation, with the restore's own outcome in
    the closing message (`restored` / `left stopped` / `untouched`), because "it worked" and "the
    machine is where you left it" are different facts;
  - **it is an operation, with a scope of its own.** `OperationKind::ZapretTest` on `zapret:sweep`, so
    progress, cancellation and `TestBusy` come from the registry that already does those; two sweeps
    would each be pulling the datapath out from under the other's measurement. The TUI finds it to
    cancel by *kind*, not through `operation_matches_action`, because `l` means a server latency test
    everywhere else and one action naming both operations would let the two cancel paths reach for
    each other's work. `l` is refused, with a notice, while a plane transition is in flight and while
    TUN holds the packet path — the second because every step would be measuring TUN and the backend
    refuses the activation for exactly that reason, so the alternative is an operation the user
    watches fail on step one;
  - **the verdict is now a degree.** `x/y` alone cannot distinguish "all of YouTube missed" from "one
    endpoint of each of four services missed", so `ZapretTestReport::degree()` computes
    `ZapretTestDegree { answered, total, clear_groups }` while the runtime still holds the probe
    results, and the row stores it in the *same* statement as the verdict (`test_answered` /
    `test_total` / `test_clear_groups`, migration `0006`). `clear_groups` names only the services where
    **every** endpoint answered — the report's `Y+D` — and is a comma-separated run of names rather
    than a bitmask so the target set is not duplicated; the runtime's own test pins that the names are
    distinct, start with distinct letters and contain no comma, which is what makes the encoding safe.
    The `test` cell renders `7/9 D+G`, its colour follows the **verdict** rather than the ratio (a
    strategy the engine calls unreachable while some endpoints answered is still one that does not
    work), and the row is patched as each step lands through `Event::ZapretStrategyChanged` — the
    strategy-row half of §13.3, defined when the domain types landed and never emitted until now —
    under the same `update_rev` guard `ServerPatched` uses. The footer shows the sweep's progress;
  - **`z`-on re-activates the strategy the user last chose.** The engines are configured *from* a
    strategy document (`Daemon.Run` loads it before binding the socket), so a strategy-less "zapret
    mode" does not exist to enable — which the user accepted; what was unacceptable was the *choice*,
    and the cause was structural: `disable` clears the catalog's `active` column, so the fallback
    chain ended at the first row and the memory had nowhere to live.
    `zapret_engine_state.last_strategy_id` (migration `0007`) is that place. It is written by
    `zapret_set_active(Some(id))` — the only place a strategy is chosen, so choosing *is* remembering
    and no caller can forget — as an upsert, because it must not depend on the engine-state row
    already existing; it is **not** cleared by `zapret_set_active(None)`, because surviving a stop is
    the whole point; `zapret_save_engine_state` omits the column on purpose and that omission is
    load-bearing (it is the write a `disable` performs, and a "completed" column list there would
    erase the memory on every stop); the FK is `ON DELETE SET NULL`. A store test pins both halves —
    survives a stop, cleared by a delete. `UiState::active_zapret_selector()` reads cursor →
    remembered (validated against the catalog, since the row can be gone) → the catalog's `active` row
    → the first; the catalog's flag stays as the rung *below* rather than being dropped, because it is
    what carries an upgrade forward from a database written before `0007`;
  - **one hole found while wiring the reader.** The engine event bridge forwards the *runtime's*
    snapshot, and the runtime owns no preference — it answers `last_strategy_id: None`, because the
    column belongs to the store. Forwarding that unchanged would erase the remembered choice on every
    transition, *including the stop that must not erase it*, and every subscriber would inherit the
    erasure. The bridge now completes the snapshot from the store before emitting, at the one place
    all readers pass through, rather than leaving each reader to patch it;
  - new API: `POST /v1/zapret/test` and `Client::start_zapret_test_from`;
- verified: `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets
  --all-features --locked` clean; `cargo test --workspace --locked --no-fail-fast`
  **575 passed / 0 failed / 1 ignored** (`neko-tui` 66, up from 59 — the sweep lookup, the state
  patch, the remembered selector and the degree cell; `neko-api` 5; `neko-runtime` 217;
  `neko-control` 39 + 1 ignored; `neko-store` 23); `scripts/verify-static.py` 79 passed with its one
  pre-existing build-cache failure; clippy adds no finding in any touched crate — the sweep's own
  three findings in `neko-control` (`single_match_else` twice, `redundant_closure` once) were
  **rewritten rather than allowed**, and the one new finding in `neko-tui`
  (`match_wildcard_for_single_variants`, because adding the `ZapretStrategyChanged` arm left the `_`
  covering only `BackendReady`) was fixed by **naming** the variant, so the match is now exhaustive
  and a future event cannot be dropped from the repaint path by accident. `ADR-0040` records the four
  decisions.
- **made the plane switch be decided on the plane that is *held*, and stopped awaiting it on the
  render thread** (ADR-0039, amending ADR-0034 decision 2 and extending ADR-0037 decision 3). Three
  reports from the next session; the third was the substantive one.
  - **the confirmation modal was absent in exactly the window it exists for.** ADR-0034 decision 2
    asserted the property that makes the modal trustworthy — "the modal appears exactly when the
    backend would have refused" — and **that was never true in the code**. The two sides asked
    different questions: the backend refuses coexistence on a *held* plane (`tun.is_some()`,
    `raw_tier_is_live()`), while the TUI decided on `tun_active()`/`zapret_active()`, which are built
    on `runtime_slot_ready()` = `applied == Running && observed.ready`, with `tun_active()`
    additionally requiring a ready primary connection. The health observation arrives on a tick, so
    from a plane's apply until its first observation the TUI said "not live" while the backend would
    have refused — and that interval is precisely the one in which a user who has just watched the
    button change presses the other key. The modal was skipped where it was required and the user got
    a backend refusal (`ZapretMutualExclusionTun`) or a no-op, which is the "state is tracked
    incorrectly" the report names. `UiState::tun_plane_held()` / `UiState::zapret_plane_held()` are
    now the exclusion's own predicates — wider than the header's (a plane that is starting, stopping
    or degraded still holds the packet path, and `desired` is consulted for TUN because the toggle
    flips the request before any apply reports back), narrower than "the engine exists" (`Idle` and
    `Failed` hold nothing and raise no modal) — and all three entry points plus the confirm handler
    use them. The engine's own snapshot is re-read immediately before the decision, because it is the
    only reader that survives a process boundary. No switch happens without confirmation in either
    direction; `Esc` still leaves both planes exactly as they were, and the backend still refuses
    coexistence as defence in depth;
  - **plane transitions no longer block the interface.** `zapret_enable`/`zapret_disable`/`toggle_tun`
    and the confirmed exchange ran through `rt.block_on` **inside the event loop**, so input and
    repaint stopped for the whole duration — and bringing the raw tier up means a privileged process
    and a control socket. A transition is now a spawned task behind a polled handle (the
    `PendingImport` idiom: `is_finished()` then `rt.block_on(finished_handle)`, which returns at
    once), described by `PlaneIntent` and applied by `apply_pending_plane`. The two pending slots
    live in one `PendingWork`; `PlaneOutcome` carries the runtime snapshot, the engine snapshot and
    the catalog, and **the catalog re-read happens inside the task**, so the render thread does no
    I/O on this path at all. `apply_pending_plane` writes all three from the one outcome, because the
    reported confusion was three readers updated at three different moments. A second plane control
    is refused while one is in flight — they are *flips*, so `toggle_tun` issued twice cancels itself
    out — and the refusal is announced. One client-shape consequence is carried rather than
    re-derived: `Client` has `toggle_tun`, not `set_tun(bool)`, so a TUN already going down still
    holds the path but must not be flipped; `PlaneIntent::SwitchToZapret` carries `stop_tun`;
  - **the virtual group's counter is a name, not a position.** The bar read `1/75` on a machine whose
    last real group is `74/74` — a total no `]` walk reaches — because it numbered the virtual entry
    with `group_ref_position(..) + 1` over `group_count()`, which includes that entry. It now reads
    `G:Zapret  Z/74`, with the denominator the count `[`/`]` actually visits. The entry stays *in* the
    navigation order; only the counter stops numbering it, and the test asserts both halves so the
    denominator cannot later hide a real entry;
- verified: `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets
  --all-features --locked` clean; `cargo test --workspace --locked --no-fail-fast`
  **560 passed / 0 failed / 1 ignored** (`neko-tui` 59, up from 54 — the five new
  `plane_exclusion_tests`, each written as a pair that pins the *width* of the new predicate against
  the header's); `scripts/verify-static.py` 79 passed with its one pre-existing build-cache failure;
  clippy adds no finding in `app.rs`/`state.rs`/`render.rs`. `ADR-0039` records the four decisions.
  The macOS embed spawn/reap path remains unexecuted on this host — this work changes *where* it runs
  (a spawned task rather than the render loop), not what it does.
- **made the raw tier's UI stop claiming a state the machine is not in** (ADR-0037). Four reports
  from a real session — «при закрытии nekotui не закрывается zapretd», «звездочка … а написано
  внизу что отключено», «нажатие на стратегию отключает сиреневую кнопку», «виртуальная группа
  видна даже когда мы не включили zapret подсистему» — were four faces of one failure, and all four
  are fixed at their cause:
  - **the embedded runtime's quit path counted the wrong planes.** `QuitRuntime` — the only path
    that calls `stop_runtime()`, and so the only one that *awaits* `Command::Stop` → `stop_all` —
    was shown only when `effective_connection_count() > 0`, which counts **proxy** connections. The
    raw tier owns none, so a session whose only live plane was a zapret strategy fell through to
    `break`, and the actor's own teardown is a task nothing awaits: an embedded `zapretd
    --foreground` child outlived the TUI with its `pf` anchor loaded. `UiState::runtime_owns_live_plane()`
    is now `connections || tun_active() || zapret_active()`, and the modal's body names the planes.
    `stop_all` already stopped the raw tier first and `stop_inner` already reaped the child — the
    call simply never happened;
  - **the `*` marker read a database column instead of the engine.** `table::zapret_table` drew the
    star and the green row from `ZapretStrategySummary::active`, which `ZapretService::enable`/
    `disable` write and the TUI re-reads only when it asks — so after a disable the star stayed on a
    strategy that had just been stopped, while the bar said `engine: off`. The marker, the green
    style and `zapret_row_select`'s "is this the row already running?" now go through
    `UiState::zapret_running_strategy()`, which answers only when the snapshot is `Running` *and*
    names a strategy;
  - **the engine's state was never pushed.** `Event::ZapretEngineChanged` has existed since the
    domain types landed and **nothing has ever emitted it**, so the TUI learned of a zapret change
    only when it had caused one. `AppService::spawn_zapret_event_bridge` now reads the watch channel
    that already existed (`RuntimeHandle::subscribe_zapret`) and emits it, the TUI handles it, and
    the group bar's `engine:` field reads the same snapshot as the star — with `zapret_engine_label`
    taking the whole snapshot rather than its `status` alone, so a `Running` engine carrying a
    `last_error` reads `degraded` (upstream's alive-but-not-desynchronising case) instead of
    "running". The catalog is re-read after every toggle, and `run_blocking` reads the zapret state
    **once before the first frame**, because the bootstrap carries the runtime the coordinator knows
    about — which on a fresh process is nothing, while the raw tier can be live from a previous
    session;
  - **the virtual `Zapret` entry's presence now follows the plane** (ADR-0037 decision 2,
    **reversing ADR-0036 decision 2**). `zapret_entry_present()` = `zapret_active()` gates
    `group_count`/`group_ref_at`/`group_ref_position`/`current_group_ref`, so the order is
    `[Zapret] + groups` only while the raw tier is live; `switch_group_position` switches on the
    `GroupRef` rather than re-deriving a real index by subtracting a constant (with the offset
    conditional, that would select the wrong group the moment the plane stopped), and
    `UiState::reconcile_zapret_view()` — called once per loop iteration, where the `z` control, the
    switch modal, the engine event and the health tick all converge — leaves the view when the entry
    goes. Leaving the view *is* §4's focus handoff: the view never touched
    `status.current_group_id`, so the bar and table return to the real group already selected, with
    no round trip and no fabricated `GroupId`. ADR-0036's reasoning was sound as far as it went; what
    it got wrong is the size of the window — the only thing that moves this predicate is a plane
    transition, and every one of those is either an explicit user action or a health tick reporting a
    real failure. A consequence is accepted rather than hidden: with no strategies imported `z` never
    brings a plane up, so the empty strategy list is no longer reachable *inside* the group (the
    toggle's notice and `nekotui zapret list` still render it);
- verified: `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets
  --all-features --locked` clean; `cargo test --workspace --locked --no-fail-fast`
  **555 passed / 0 failed / 1 ignored** (`neko-tui` 54, up from 50 — the presence/absence round
  trip, the reconcile, the engine-not-catalog marker, the degraded label and the wider
  `runtime_owns_live_plane` predicate); `scripts/verify-static.py` 79 passed with its one
  pre-existing build-cache failure; clippy's warning count unchanged, with every finding in code
  this work did not touch. `ADR-0037` records the three decisions and amends ADR-0036 decision 2 and
  ADR-0033 decision 3.

- **gave the raw tier's recipes one environment axis, and made the engine arrive with its strategies**
  (ADR-0038). A second report from the same session: `just run-package` said there was no engine, and
  nothing in that failure named the command that fixes it — because the recipe that did
  (`zapret-engines-package`) was named for what it did to the repository rather than for the
  environment it prepared.
  - **every environment-scoped recipe now names its environment as its second segment.** `zapret-dev-*`
    acts on the `target/dev-home` sandbox plus the `target/nekotui-tools` engine overrides;
    `zapret-pkg-*` acts on the staged bundle in `dist/<platform>` through `scripts/run-package.sh`,
    which is the single definition of "a packaged run", so the preparers and the launcher cannot
    drift about which home counts. `just --list | grep zapret-dev` and `grep zapret-pkg` therefore
    print two complete surfaces. The surface had drifted into a `-package` suffix on four recipes, no
    marker at all on five (`list`, `enable`, `stop`, `test`, `capture` had no packaged counterpart),
    and a mixture everywhere else — with the dev/packaged distinction expressed **twice**, as that
    suffix *and* as the `NEKOTUI_ZAPRET_*` overrides being set or cleared per recipe. `test-zapret`,
    `test-zapret-golden`, `zapret-check` and `run-package` stay unprefixed on purpose: they are
    repository-level, or they run a bundle without preparing anything inside it;
  - **`zapret-pkg-setup` is now the one command that completes a bundle.** It stages this host's
    engine into `dist/<platform>/bin/`, imports the committed corpus into the packaged application
    directory, and reports. The strategies come with the engine because they are already on disk in
    `fixtures/zapret`, and an engine that resolves with an empty catalog reads as a broken raw tier —
    so a third command would be ceremony rather than a choice. The five missing packaged counterparts
    (`-list`, `-enable`, `-stop`, `-test`, `-capture`) now exist, plus `zapret-pkg-teardown`, and
    `scripts/stage-zapret-engine.sh` gained `--uninstall` so the staging and removal directions cannot
    drift;
  - **`just package` deliberately still stages no engine.** A bundle that carries one cannot be
    archived — `scripts/archive-release.py` refuses it by design, because the engine is fetched at
    install time and never redistributed (ADR-0031) — so staging it in the default packaging path
    would produce an unarchivable bundle and make that guard's own remedy text false; and the
    bundle's contents would then depend on whether the developer happened to have run
    `zapret-dev-engines` earlier, which is implicit local state deciding what an artifact contains;
  - **`run-package` names the fix instead of dead-ending.** `scripts/run-package.sh` and
    `run-package.ps1` print one line naming `just zapret-pkg-setup` when the bundle has no raw-tier
    engine. It is a signpost, not a requirement: the bundle is complete without the engine, the VPN
    half is unaffected, `z` reports the engine as absent rather than as broken, and the check reads
    the bundle and nothing else — no network, no privilege, no runtime. The same treatment went to the
    message a dev build prints when the engine is missing, which now names the entry point rather than
    the primitive;
  - **recorded, because the question was asked: the three layers stay separated, and only one of them
    is a preference.** The engine *bytes* are fetched rather than bundled because `bol-van/zapret`
    ships no licence file at all and the MIT grant we rely on rests on the redistribution notices; the
    macOS *system integration* installs itself on the first `Enable` because upstream's daemon loads
    its active strategy before it binds the control socket, so a job installed any earlier is a job
    that cannot come up; and the *runtime* starts only when the user asks. A VPN-only user therefore
    gets no engine byte, no rule, no job and no privilege prompt. The daemon is still never installed
    by a script — an installer could only duplicate `job_install_steps()` in shell, a second source of
    truth for a privileged operation — and the product's own *Install service* action is the right
    place because it is reachable only once a strategy exists;
  - historical records (`CHANGELOG.md` and `project.json`'s `done[]` entries) keep the names they were
    written with; current-state fields were renamed. `docs/architecture/zaprs-implementation-…` and
    `zaprs-terrain-map-v1.md` are the normative plan and its landmarks map and are **not** rewritten:
    their forward-looking `just zapret-engines` references are superseded by ADR-0038 decision 1 when
    those items are implemented.
- verified: `cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets
  --all-features --locked` clean; `cargo test --workspace --locked --no-fail-fast` **555 passed /
  0 failed / 1 ignored**; `scripts/verify-static.py` 79 passed with its one pre-existing build-cache
  failure; `just --list` parses the renamed surface; clippy's warning count unchanged. `ADR-0038`
  records the four decisions.

- **made `stop` actually stop, from any process, and turned it into a teardown.** This is the root of
  two of the four user reports («`just zapret-stop` не помогает» and «демон zapretd остаётся
  работать»). `Command::ZapretStop` matched "no in-memory slot" to `Ok(())`, and `zapret` is a
  per-process field — so a *fresh* process, which is what every `just zapret-stop` and every second
  TUI is, sent **no `stop` at all** and the daemon kept its datapath, straight contrary to
  `ZapretdEngine::stop_inner`'s own "Always sent, even when `active` is `None`" comment, which only
  ever held once a slot existed. It now reaches the daemon without one. Added
  `Command::ZapretTeardown` / `RuntimeHandle::zapret_teardown` / `ZapretService::teardown`, which
  adds the other half — `zapret_daemon::uninstall_steps`, booting both launchd jobs out and removing
  both plists: that function existed, was tested, and had **no production caller at all** before this
  (ADR-0033 decision 4);
- **made the raw tier owned by whatever owns the runtime — embed by default, service on request**
  (ADR-0033, which amends ADR-0029 rather than reversing it silently). `ZapretPlacement::{Embed,
  Service}` is threaded `RuntimeManager::spawn` → `HostEngine::new` → `ZapretdEngine`: the TUI and
  the CLI now default to **embed**, meaning `zapretd --foreground` as a child of the runtime on
  **app-owned** `--data`/`--socket`/`--anchor` under `AppPaths` (anchor `nekotui-zapret-embed`), not
  `/Library/...` or `/var/run/...`, reaped when the owner exits — reached through the same
  `elevation::zapretd_foreground_command` / `authorize_macos_sudo` shape macOS TUN already uses, so
  no new elevation mechanism was needed. `--no-wait` selects the service (only a service survives the
  command) and `nekotuid` keeps the root `LaunchDaemon`, because a user agent cannot spawn a rooted
  packet interceptor headlessly. Off macOS the placement is a no-op: `nfqws`/`winws` are already
  runtime-owned children, so Linux and Windows need no daemon at all;
- **taught the TUN exclusion to read the machine instead of the process** (ADR-0034, amending
  ADR-0030's liveness input, not its conclusion). Both sides of `mutual_exclusion_error` were fed
  in-process state (`plane.health.is_alive()`, `tun.is_some()`), which on macOS is exactly the wrong
  authority — the daemon outlives the process, so a fresh TUI saw `plane = idle` while a rooted
  interceptor was steering and enabling TUN went ahead: the reported «zapretd всё перехватывает».
  The raw side now consults `ZapretCtlClient::status` → `status.running` (`raw_tier_is_live`), and
  only when TUN is actually being requested, so a disable pays no round trip;
- **gave the header a `z` control and the plane switch a modal** (ADR-0035, extending ADR-0031
  decision 2, whose four missing links had all closed). `ControlKind::Zapret` sits between `TUN` and
  `Service`, is painted `theme::PURPLE` whenever live **whatever the header's mode is** (the raw tier
  is orthogonal to the port-owning planes, so borrowing the mode accent would say "this is how the
  current mode is served" in exactly the state where that is false), and is bound `z`/`я` — `z` was
  unbound. `zapret_active()` is `runtime_slot_ready(Zapret) || snapshot.status == Running`, both
  sources because they answer different questions and can disagree in a window the user can be in.
  Pressing `t` while zapret is live, or `z` while TUN is live, sets `ModalState::PlaneSwitch`:
  confirm stops the plane holding the runtime and starts the other, `Esc` does nothing — the
  symmetric D2 rule, and the backend still refuses coexistence underneath it;
- **made "Install service" install both agents without autostarting either** (ADR-0033 decision 5).
  `AppService::service_action(Install)` → `RuntimeHandle::zapret_install_jobs` →
  `ZapretdEngine::install_jobs` writes **both** launchd job *definitions* and loads nothing, because
  `zapretd` loads its strategy before it binds its socket and there is no strategy document yet — so
  the first daemon-mode enable is what bootstraps, and that is exactly why `install_steps` and
  `bootstrap_steps` are separate functions. It is split out as `job_install_steps()` so "what would
  this authorize?" is answerable **without** authorizing: an engine whose plists are current, and an
  embed engine, both return an empty plan and spend nothing. A failure is folded into
  `ServiceSnapshot.message` rather than raised, because the service *is* installed and refusing it
  over an optional engine would hide the half that worked. Off macOS the command answers `Ok(())`, so
  the caller is the same code on every platform;
- **gave embed mode a dead-man's switch and a mouth** — the `SIGKILL`-orphan problem, for which
  macOS has no `PR_SET_PDEATHSIG`. Embed refuses a launchd guard *job* by construction, so the
  one-shot `zapretd guard --data <app-owned> --anchor nekotui-zapret-embed` runs at embed start:
  `elevation::zapretd_guard_command`, `sudo -n` on purpose, riding the sudo lease the spawn was
  already buying so it costs no second password prompt, and best effort because it can only improve
  on the state we found. The child's stderr is now **piped and drained for its whole life** into a
  4 KB cap: reading it is what keeps a chatty daemon from blocking on a full pipe *and* what lets
  `describe_embed_failure` report upstream's own reason ("another instance is running (pid N)") in
  place of a socket timeout, with the manual remedy named. What is still uncovered — a *live* orphan
  holding the instance lock — is reported rather than masked;
- **`nekotui zapret status` now says which placement owns the tier**, which is the question the split
  created: a `placement` line reading `service` / `embedded` / `none`, from the socket liveness of
  both placements, with `placement_label` giving the service priority when both look present (upstream
  `flock`s the instance, so at most one daemon is real and a stale embedded socket left by a
  `SIGKILL`ed child must not be reported as the live one). The "not installed (installed on the first
  enable)" line was corrected too — it claimed an enable installs the job, and an enable that stays
  embedded never does;
- **the virtual `Zapret` group is built, as a view in the navigation order rather than a `groups` row**
  (ADR-0036). The navigation order became `enum GroupRef { Zapret, Real(usize) }` behind
  `group_count`/`group_ref_at`/`group_ref_position`/`current_group_ref`, **derived** so the virtual
  member cannot drift out of `groups` — `UiState::groups` is a `Vec<GroupSummary>` that ~60 call
  sites index into, and fabricating one would mint a `GroupId` no row backs, which is the collision
  §4.2 exists to prevent. The group itself is a view flag (`UiState::zapret_view`) plus its own
  `zapret_cursor` and `zapret_viewport_start`: entering makes no API call, leaving restores the
  server catalog with no round trip, `status.current_group_id` is never touched and nothing is
  written to SQLite. `table::zapret_table` is a **sibling** of `server_table` (same viewport window,
  cursor/marker columns and selection rule; columns `> * # strategy platforms tier test`), the group
  bar keeps its `G:Zapret  i/n` shape and swaps the two fields a view has no answer for —
  subscription and per-group traffic — for `engine: <status>`, `header_line` counts the table it is
  showing, and `reducer::row_count()` gives both tables one set of bindings while
  `is_server_row_action` makes server-row actions inert **and announced** inside the view (acting on
  an invisible server row is the same class of lie the rest of this work exists to prevent). `Enter`
  → `zapret_row_select` activates, switches (one `ZapretEngineSlot::start`, never stop-then-start)
  or stops — and stops only when the cursor row *is* the strategy already running;
- **ADR-0035 decision 4's interim selector now yields where the group can answer instead.**
  `active_zapret_selector()` prefers the view's cursor while the view is current and keeps the old
  "persisted active, else first" rule outside it (the bare `z` has no cursor to consult), with a
  cursor pointing at a re-imported strategy — `zapret_insert` mints a fresh id — falling back rather
  than being offered to the engine as a selector;
- **two deliberate departures from `zapret-open-work.md` §4, recorded rather than taken quietly**
  (ADR-0036 decision 2): the virtual entry is **always** in the navigation order, because presence
  conditioned on liveness would make `[`/`]`, the group bar's `i/n` and the header counter move under
  the user whenever the plane stopped; and therefore `z`-off does **not** make the group disappear or
  hand focus to a neighbour, which is what §4 asks for. What `z`-off does do is tear the plane down
  (`zapret_disable`, which sends `stop` on every stop);
- **recorded the decisions instead of leaving them in a working file:** `ADR-0033`
  (placement/lifecycle + `stop` = teardown, amending ADR-0029), `ADR-0034` (the exclusion's
  liveness input and the confirmed switch, amending ADR-0030), `ADR-0035` (the header control and
  the interim pick, extending ADR-0031) and `ADR-0036` (the virtual group), with
  `docs/architecture/zapret-embed-tui-work-notes.md` carrying the root causes RC-1…RC-6, the
  cross-platform lifecycle table and the per-slice log;
- **stated what this round did *not* build:** the wedge watchdog of D4, the group-list badge, a
  strategy details modal, the §13.3 SSE event for zapret changes (the TUI polls
  `GET /v1/zapret/catalog` and `GET /v1/zapret/engine` until it exists), §4's focus handoff on
  `z`-off, and the capture-window exposure of `zapret-open-work.md` §5.2 (still no fix chosen, by
  design). The macOS embed spawn/reap/install path is **code-complete and unexecuted** — it needs
  one privileged run on a real machine, and this host's tests deliberately never reach a password
  prompt;
- verified: `cargo fmt --check` clean; `cargo check --workspace --all-targets --locked` clean;
  `cargo test --workspace` **551 passed / 0 failed / 1 ignored** (`neko-tui` 50, up from 34 — the
  virtual-group cursor, order, bar and table tests; `neko-runtime` 215, `neko-platform` 49, `nekotui`
  7, `zapret_slice` 3); `scripts/verify-static.py` 79 passed with its one pre-existing build-cache
  failure; clippy's warning count unchanged, with every finding in code these slices did not touch.
  `project.json`'s `untouchedCrates` no longer names `neko-tui`, and its `activeSlice` records this
  work under `done`/`remaining`.

- **answered the two steering questions with measurements rather than assurances, and found one real defect doing it.** *Does zapret coexist with the TUN?* No, by decision: `tun_and_raw_tier_are_mutually_exclusive()` returns `true` on every platform (ADR-0030), because the pinned upstream's `divert` transport refuses to start when a tunnel holds the IPv4 default route unless `--allow-vpn` accepts the breakage and `transport=auto` then falls back to the **proxy** transport, which cannot honour `fake`/`rst`/`seqovl` — and our own TUN profile compiles `auto_route: true`, so it *is* that case. The second half of the requirement holds by construction: with zapret off there is nothing of ours left on the packet path (`delete table inet nekotui-zapret` on Linux, a flushed anchor on macOS), so target traffic reaches the TUN through the TUN's own routing decision and nothing we install can divert it. *Does zapret stay out of SOCKS traffic?* **Only partly, and by luck**, which is the defect. `capture.rs`'s rule matches `dport` on the `postrouting` hook, so it steers every packet this host *sends* whose destination port is in the window — not only the flows the host initiates. Three consequences, none of which the existing tests could see (they assert only that the hook is `postrouting` and not `prerouting`/`input`, which is necessary and nowhere near sufficient):
  - **a reply to a local client is in scope whenever the client's source port is in the window**, because our reply is a locally-generated packet whose `dport` is the client's ephemeral port;
  - **the committed corpus makes that happen today, on UDP**: every one of the 22 strategies carries `udp = ["443", "19294-19344", "50000-50100", "12"]`, and `50000-50100` sits **inside the ephemeral range on both targets** (Linux 32768–60999, macOS 49152–65535), so a UDP reply to a local client whose source port lands there is handed to `nfqws` and desynced. A SOCKS5 `UDP ASSOCIATE` relay is squarely in that set;
  - **enabling the game filter makes the window "everything"**: `GAME_FILTER_DEFAULT_PORTS` is `1024-65535`, so a user who turns it on in `service.bat` — a setting the importer supports deliberately — gets `tcp dport { 80, 443, …, 1024-65535 }`, i.e. the entire ephemeral range and therefore every TCP packet this host sends.
  
  The outbound leg of a SOCKS-proxied flow cannot be excluded by port at all: our proxy connecting to `:443` and a browser connecting to `:443` are the same `(host, dport)` pair, so excluding SOCKS-origin traffic needs a uid/socket-mark/interface match the rule does not have. Five options are enumerated with their costs — including why the obvious one (`ct state new`) is **wrong**, because `--dpi-desync=fake,hostfakesplit` acts on the ClientHello rather than the flow's first packet. A new test pins the exposure so it cannot be forgotten: `a_window_that_reaches_the_ephemeral_range_steers_our_own_replies` computes which corpus ports overlap the ephemeral range and asserts the rendered rule carries no restriction that would prevent the match. No fix is chosen, and the document says so;
- **completed the raw tier's backend for the TUI, leaving only the view.** `neko-control` gains `AppService::{zapret_catalog, zapret_engine, zapret_enable, zapret_disable}`, each building a `ZapretService` over the same handles the rest of `AppService` uses — the three are `Arc` clones, so a stored service would only make every process pay for a §9.4 prober it may never use. `enable`/`disable` reach the engine **only** through `RuntimeHandle::zapret_apply`, so §1 п.11's TUN exclusion is enforced on this path too. `ZapretService::enable` was relaxed from `&mut self` to `&self` (nothing on the activation path touches the tester), which is what makes it callable from a shared handle and is the shape a TUI holds it in;
- added the four routes `GET /v1/zapret/catalog`, `GET /v1/zapret/engine`, `POST /v1/zapret/enable`, `POST /v1/zapret/disable` and the matching `Client` methods on **both** arms (embedded and remote), so the TUI reaches the raw tier through `neko-api` exactly as it reaches every other subsystem. The paths are named once as `wire::ZAPRET_*_PATH` and used by the router and the client, because the failure that prevents is a silent one: a typo on either side yields a `404` that reads like "the daemon does not support this" rather than like a bug. `ZapretCatalog`/`ZapretGroup`/`ZapretEnableOutcome` became `Serialize`/`Deserialize`, and four new tests pin the contract — the routes are distinct and namespaced, the catalog round-trips (including the **empty** case, which is how the UI keeps "nothing is installed" distinguishable from "the subsystem is broken"), and an enable request carries its selector;
- **recorded that "zapret is only reachable through `just`" is no longer true, and has not been since the CLI landed.** `nekotui zapret {status,import,list,enable,stop,test,capture}` is the same service a UI will call, and the HTTP API now is too; what `just` adds is only the *environment* (`NEKOTUI_HOME`, the `NEKOTUI_ZAPRET_*` engine paths, the proxy binaries) plus the corpus paths. Nothing about the raw tier is reachable **only** from a recipe. The remaining work is the TUI view, and `zapret-open-work.md` §4.2 now says precisely why it is a slice of its own rather than a rendering detail: the virtual group is a new member of the **navigation order**, so `UiState.groups` (a `Vec<GroupSummary>` that roughly 60 call sites index into) has to become something like `GroupRef::{Zapret, Real(GroupId)}` rather than a fabricated `GroupSummary` — fabricating one would give the virtual group a `GroupId` no `groups` row backs, which is the collision the "must not be a `groups` row" rule exists to prevent — and the table has to render strategies rather than servers while it is current;

- **fixed the defect that made a working strategy look broken: `use` is not `start_nekotui`.** Found by running the thing on a real machine rather than by reading it, and it is the exact failure the user reported — YouTube worked after `Enable`, then stopped, and re-enabling did not help. Upstream keeps two flags and only one of them is about traffic: `enabled` means "the user wants the datapath" and is set by `start_nekotui` / cleared by `stop`, while `running` means "the datapath is actually steering" and is owned by the datapath goroutine. `use` — the command that selects a strategy — touches **neither**, and answers with a `warnings` entry saying so (`"the datapath is not running, so this takes effect when it starts"`). `ZapretdEngine::start_inner` sent `use` and then only *read* `status`, so a datapath that a previous `stop`, crash or reboot had left down could never be brought back: the slot reported `running` (the daemon process was up) with a degraded note (nothing was being desynchronised), and the machine was unprotected while the product claimed a strategy was active. `ZapretCtlClient` gains `start_nekotui` and `start_inner` becomes **stage → ensure the launchd job → `use` → `start_nekotui`**, taking the status from the `start_nekotui` reply — which costs no extra round trip, because upstream answers `start_nekotui` with the whole status. A `start_nekotui` that cannot come up propagates the daemon's own reason instead of leaving the slot `running` with a footnote. This also explains the *first* `Enable` of a session reporting the same note: `use` returned 323 ms before `datapath divert is running (auto)`, and `start_nekotui` blocks until `running` is true (bounded at 12 s, idempotent when already up), so no client-side polling or grace period is needed;
- **proved Z4's exit criterion, which had never been demonstrated.** A real `zapretd` v0.2.0 activated `general-alt9`, brought the datapath up on `divert` (`desyncs 95, matched 101, degraded 0, errors 0`; pf anchor `com.apple/nekotui-zapret`, 13 rule lines), and direct `curl` reached `www.youtube.com`, `youtu.be` and `i.ytimg.com` in under 0.6 s **only while it was up** — with the datapath down the same three time out. The two A/B measurements were taken over the daemon's own control socket, which is a real machine-wide change: stopping the datapath to take the "down" measurement is what took the user's browser offline mid-session, and it was restored with `{"cmd":"start"}` before anything else was done. Z3's exit criterion is still **not** demonstrated and is not affected by this — this host is not Linux;
- **reworked the §9.4 tester so it tests the way the reference tester does.** The reference is Flowseal's `utils/test zapret.ps1` + `utils/targets.txt`, and comparing against it found seven concrete defects, of which four changed behaviour: the budget was **spent twice** (`timeout` applied to the request and then a *fresh* `timeout` to the body drain, so one probe could take 2× the documented budget); probes ran **sequentially** (nine targets cost the sum of their budgets, up to 72 s, where the reference costs one round in parallel); the DPI signature was **not reported** (the reference's `LIKELY_BLOCKED` is exactly "the budget was spent with nothing coming back", which we labelled a generic `failed`); and the stored `detail` was **useless**, because `reqwest::Error`'s `Display` is `error sending request for url (…)` and the cause lives in `source()`. Now: `PROBE_TIMEOUT` is 5 s to match `$dpiTimeoutSeconds`, `default_max_parallel()` is the reference's `min(16, max(8, ProcessorCount*2))`, a whole-budget stall **after the connection was established** classifies as `Cut` (the reference's `LIKELY_BLOCKED`) with `Timeout` narrowed to "the peer was never reached, or a response arrived and its body then stalled", `detail` carries the full `source()` chain joined with `": "` so a report line can be diagnosed from, and the drain runs inside the *remaining* budget rather than a fresh one. Probes go out through `futures_util`'s `buffered(parallel)`, which preserves target order — a report is read line by line against the target list. Measured on the live path: 9 targets sequential 13.7 s, concurrent 3.1 s;
- **measured a `connect_timeout` and deliberately did not ship one.** The reference sets `--connect-timeout 2`/`3`, and mirroring it looked obviously right, so it was implemented and measured: with a 3 s connect budget `gateway.discord.gg` — normally 350 ms — was reported **cut at 3002 ms**, because `reqwest`'s connect budget also covers the desynced TLS handshake rather than the TCP connect alone. Reverted, and the residual imprecision is recorded rather than hidden: `reqwest` folds the handshake into its connector, so `is_connect()`/`is_timeout()` cannot separate a blocked host from a black-holed one (both read `timeout=true connect=true`), and a connect that *hangs* rather than being refused therefore lands in `Cut`. The three measurements that decided it are in the commit;
- **recorded a divergence that a `cut` verdict must not be read as proof of.** With the datapath up and all three probes direct, our `reqwest`+rustls probe times out on `www.youtube.com`, `youtu.be` and `redirector.googlevideo.com` while `curl` (LibreSSL) and `python ssl` (OpenSSL) answer all of them in under 0.6 s; `i.ytimg.com` works for all three, and with the datapath **down** all three agree. So the probe is not broken in general — it diverges only on the desynced path, and the likely cause is that the desync (`fake`, `tlsrec`, `segment`) is tuned against a browser/`curl` ClientHello and rustls's differs in cipher list, extension set and length, so it is split at a different offset. The three options (probe another strategy, pin the probe to the platform TLS stack, or accept and document it) are left open on purpose and named in the working document; the runbook now tells the reader to cross-check with `curl` before believing a `cut` on a Google host;
- added **`docs/architecture/zapret-open-work.md`**, a working document rather than an ADR, because the findings above arrived faster than decisions could be taken about them and the alternative was losing them to a context boundary. It records what is proven on a real machine, both defects with the upstream source and the measured wire traffic, the reference-vs-ours comparison table, the rustls divergence, **the specified TUI integration** (§4: the `z` control, the virtual `Zapret` group first next to `default`, `Enter` to activate/deactivate/switch atomically, `z` again to tear the whole subsystem down and move focus to the neighbour, and why the group must be a **view** rather than a `groups` row), the two open steering questions (§5), and a reproduce section that includes the proxy trap below. `docs/zapret-dev-runbook.md` gained the operational half: what `enabled`/`running` mean, the one-line check that the datapath is really steering, the rustls caveat, and a symptom-table row for "the engine reads `running` but nothing is unblocked";
- **a trap that invalidated a whole round of evidence, recorded so it cannot do it twice.** This agent session runs behind a proxy (`HTTPS_PROXY=http://127.0.0.1:62679`), so any `curl` without `env -u HTTP_PROXY -u HTTPS_PROXY -u http_proxy -u https_proxy` measures *that proxy* and reports a fully blocked machine as nine healthy endpoints. `HttpsProbe::new`'s `.no_proxy()` is correct and must stay; the runbook's reproduce section now carries the `env -u` form;
- made **re-importing a release update the catalog instead of doubling it** (`neko-store`): a strategy's name is how a user selects it, so a name is the identity within a group and `zapret_insert` now rewrites the group's row of that name in place, reporting which of the two happened as `ZapretInsertOutcome`. The row **keeps its own id** rather than the freshly minted one, which is what keeps a replaced strategy addressable — `zapret_engine_state` refers to strategies by id, so a re-import of the active strategy must not orphan that reference, and `zapret_get_spec(row.id)` must not return a spec naming a row that does not exist. The lookup is by `(group_id, name)` inside the same transaction as the write, because "is this name taken?" followed by "then write it" is a race in any other arrangement; the index it reads is deliberately **not** unique, so a catalog written before the rule existed is *reported* by `ZapretCatalog::duplicated_names` rather than silently repaired by a migration that would have to delete rows. A probe result survives a replacement only when the strategy really is the same, compared with the id normalised away — a byte comparison cannot answer it, because the importer mints a fresh id per conversion and every re-import would look like a change;
- added `neko-platform::zapret_daemon::installed_program`, which reads the `Program` key out of the **installed** plist to answer "which build installed this job?". It is not the same question as "which daemon is running", and that is the point: replacing a plist under an already-loaded label does not change the loaded job — launchd keeps the program it started until the job is booted out and bootstrapped again — so a machine can hold one build's plist and another build's process, and a diagnostic has to be able to see that divergence rather than paper over it. Reading the plist rather than `launchctl print` is deliberate: the plist is the file a future bootstrap will read and it needs no root. `None` means *unknown* (absent, unreadable, or no `Program` key), and every caller reports that as unknown rather than as a match. The parse is a text scan of the plists this crate writes, matching `<key>Program</key>` and not `Program` alone so that it cannot read `ProgramArguments`, whose value is an array;
- fixed the `justfile`'s dev environment so a zapret command cannot fail on the *proxy* binaries: `NEKOTUI_SING_BOX`/`NEKOTUI_XRAY` are now set for **every** zapret subcommand (`zapret_cli_env`) rather than only for `enable`/`stop`, which are the two that spawn a runtime. A recipe that set them per-command worked everywhere except the commands that needed them, which is how this went wrong once already — the comment in the recipe says so;

- made the raw tier **runnable end to end on a developer's machine**, and audited the claim rather than asserting it: the whole chain below the UI — import, catalog, enable, probe, capture — is now implemented and drivable from a shell, and `docs/zapret-dev-runbook.md` is the step-by-step procedure for doing it. The audit is what produced the work, because the honest answer before it was "no": §4 assigned the §9.4 tester to Z5 and it did not exist, `neko-control` never called the already-tested `RuntimeHandle::zapret_apply`, and no strategy could be imported at all (see the third bullet). What the audit also settled is *how far* it can be taken: `enable` on macOS installs a system launchd job behind one authorization dialog, so the runbook walks up to that boundary and stops, and the boundary is named rather than crossed quietly;
- implemented the §9.4 tester, `neko-runtime::zapret::tester`, whose endpoint set mirrors Flowseal's own `utils/test zapret.ps1` / `utils/targets.txt` (Discord, YouTube including `redirector.googlevideo.com` and `i.ytimg.com`, Google, Cloudflare) with one deliberate difference: the upstream script's lightest checks stop at connect, and the failure this subsystem exists to defeat happens *after* the handshake, so every probe issues a real ranged GET. Each probe is `answered`/`cut`/`failed` and the strategy's outcome is derived from the set, so "nothing answered and nothing was cut" is `error` (the network is unreachable) rather than `unreachable` (the strategy was defeated) — two states with different fixes. Probes go out with `no_proxy()`, because a probe that travelled through the system proxy would report the proxy's health and call it the strategy's. §9.4's 60-second rate-limit is enforced with jitter, and the command exits non-zero for `unreachable`/`error` so it can drive a loop over the catalog;
- **found and closed the gap no component owned: a released strategy set could not be imported.** All 22 strategies in the pinned Flowseal corpus reference `list-general-user.txt`, `list-exclude-user.txt` and `ipset-exclude-user.txt`, and **the upstream release does not ship them** — `service.bat`'s `load_user_lists` creates them on first run, because they hold the lists the *user* is meant to edit — while the importer refuses a `.bat` whose asset it cannot resolve, by design. The measured result was 22 failures for the same three names and an empty catalog. `neko-control` now materialises them before converting, into `AppPaths::zapret_user_lists_dir()`, **empty**, never overwriting an existing file, searched *last* so a user's own copy wins, and **announced** when it creates them; the names are one public constant shared with the golden tests, so the product and the tests cannot drift about which three files are meant. The importer itself was deliberately left strict — an importer that invents asset bytes would be one rule away from doing it for all of them, which is the silent loss §14.1 refuses (ADR-0032 decision 1);
- added `neko-control::ZapretService`, the layer §14.1 assigns to "the control layer", and `nekotui zapret {status,import,list,enable,stop,test,capture}` over it. The service reaches the engine **only** through `RuntimeHandle::zapret_apply`, because the coordinator is the only thing that can enforce §1 п.11's exclusion against TUN; it also has a `read_only` constructor with no runtime, so a diagnostic runs while a TUI owns the runtime — which is the only moment a diagnostic is worth having. `nekotui zapret test` therefore needs no owner lock and works beside a running TUI. The CLI is this slice's delivery vehicle precisely because it makes the same calls a UI will, so the chain is testable on a real machine without spending the header-control and `neko-api` work first;
- made a strategy group **populatable in one command**: `nekotui zapret import DIR` imports every `.bat` in a directory into one group, in sorted order, reporting per file and **exiting non-zero if any file failed** — continuing on a bad file is right because the corpus is 22 scripts of varying vintage and the user wants the ones that work plus a list of the ones that do not, while a non-zero exit is right because a script that imports a folder must not read a half-done job as done. A directory with no `.bat` is an error rather than an empty success, and `--name` is **refused** for a directory rather than silently dropped. `--assets DIR` was added for the same flow, **appended** to the search path and never prepended: the committed corpus keeps scripts and payloads in separate directories on purpose (one copy of each payload serves every strategy that names it), so no path derived from the script's location can find them — while a real upstream checkout needs no `--assets` at all, because it ships `lists/` and `bin/` beside the scripts;
- recorded the decisions in **ADR-0032** (upstream defaults belong to the layer that owns paths; a batch is one import per file through the same converter; the probe rate-limit is persisted so it survives a process boundary; capture is reported and never switched; the CLI is the delivery vehicle for this slice) and the evidence in `zapret-bootstrap-z5.md` §8, which also corrects §1's table — two of its five rows said "not started" and are now done;
- added `crates/neko-control/tests/zapret_slice.rs`, the first test that drives the **chain** rather than the pieces: it imports the whole committed corpus through the same service the CLI uses, asserts all 22 convert, and checks the group kind, the catalog, resolution by id *and* by name, and the capture report. It stops at the engine boundary deliberately — a test must not install a system daemon — and the `--assets`-plus-user-list path it exercises is the one that was broken until this slice. Also fixed a real diagnostic defect found by running the thing: `nekotui zapret` reported *every* owner-lock failure as "another NekoTUI runtime owns this installation", so a process probe that could not run sent the user looking for a process that did not exist; only `RuntimeOwnedElsewhere` says that now, and anything else says what actually happened;
- verified on this host: `just zapret-engines` fetched and SHA-256-verified the macOS engine (`zapretd v0.2.0`), `nekotui zapret status` resolved it through the dev override and correctly reported the daemon `not installed`, and the corpus imports all 22 strategies. **Not** executed: `enable`, and therefore the daemon install, the engine start, the probe and the capture report against a live engine — that is the privileged boundary and it is the user's to cross. Z3's and Z4's exit criteria therefore remain undemonstrated, which is unchanged by this slice and still the largest outstanding risk on the track;

- corrected the **TUN ⇄ raw-tier arbitration before writing any UI against it** (ADR-0030), because §1 п.11's macOS carve-out turned out to rest on a flag that does not exist: §1 п.11 exempted Darwin from the exclusion on the strength of `zapretd`'s `--exclude-if`, which would have let a TUN profile and the raw tier run together. Measured against the pinned upstream (`naladwepo/zapret-for-mac` v0.2.0): no such flag appears anywhere in the repository, and the daemon's real gate is a different one — `internal/transport/divert/divert.go:436-446` refuses to start when a tunnel interface holds the IPv4 default route unless `--allow-vpn` accepts the breakage, and `transport=auto` then silently falls back to the **proxy** transport, which cannot honour `fake`/`rst`/`seqovl`. Our own TUN profile compiles `auto_route: true` (`singbox/compiler.rs:253`), so it *is* that case: the carve-out licensed precisely the silent degradation §9.3 forbids;
- so `tun_and_raw_tier_are_mutually_exclusive()` now returns `true` on **every** platform, macOS included. The exclusion was already enforced in both directions through one parameterised predicate, so only the policy value changed and no call site moved; the permissive branch is kept in the predicate and kept tested, because split-tunnel TUN plus `--allow-vpn`/`--iface` is a real upstream-supported combination and is where a future relaxation would go. The old test asserted the policy *followed* the handbook; the new one (`the_coexistence_policy_refuses_the_combination_everywhere`) asserts it refuses everywhere, so the platform can no longer be the thing that decides. The handbook row, ADR-0027 decision 5 and the Z3 record carry correction notes rather than silent edits;
- shipped the engine to users through **its own opt-in installer, never inside the main package** (ADR-0031 decision 1). `scripts/install-zapret.sh` (Linux, macOS) and `scripts/install-zapret.ps1` (Windows) fetch the pinned engine from the copyright holder's release, verify the archive digest **and** every member's digest, and install into the active version directory's `bin/` — next to `sing-box` and `xray`, which is where `ZapretEngineResolver` already looks (`install_root()` = `current_exe().parent()`). Idempotent, with `--force`, `--uninstall` and `--dry-run`. `scripts/install.sh` is **untouched**, so a default install cannot acquire zapret even by accident, which is the property the separation exists for. The scripts are self-contained by necessity — a `curl | sh` one-liner cannot run `xtask` — so each carries its own per-platform pin table, and a member whose digest does not match is never written;
- the scripts refuse rather than guess where the upstream has nothing to offer: `darwin-amd64` reports "no zapret engine is published for Intel macOS" instead of fetching an arm64 binary that cannot run, and a host without an installed application is told which directory was looked in. On macOS the installer places the `zapretd` **binary only** — the LaunchDaemon is deliberately not installed by it (ADR-0031 decision 3), because upstream's `Daemon.Run` loads its strategy *before* binding the socket, so a job bootstrapped at install time is a job that cannot come up, and the strategy document does not exist until the first `Enable`;
- `scripts/prepare-release-metadata.sh` now publishes the pair as release assets (`install-zapret`, `install-zapret.sh`, `install-zapret.ps1`, mode `0755`) and lists all three in `checksums.txt`, so the documented one-liner is `curl -fsSL <release>/install-zapret | sh`. They carry **no** `@REPOSITORY@` placeholder, unlike the other release scripts, because the fetch is from the copyright holder rather than from us;
- added `nekotui zapret status` — a read-only, unprivileged report of all three engines plus (on macOS) the daemon's own state. It reuses `ZapretEngineResolver::probe_all` and `zapret_daemon::status`, so the installer, the developer recipes and the product cannot disagree about where the engine is; on this host it prints `zapretd available .../bin/zapretd (v0.2.0)`. Paired with `just zapret-setup` / `zapret-status` / `zapret-dev` / `zapret-teardown` for the developer's half of the same flow, and a hint in `just setup` — which still fetches no engine;
- made the **pins central and the duplication impossible to get wrong quietly**: `docs/upstream-pinning.md` is a new runbook that inventories all five third-party inputs (sing-box, Xray, zapret, zapret-for-mac, the Flowseal corpus), says where each pin lives, how to read a new version's digests from the GitHub API or from bol-van's separately published `sha256sum.txt`, and lists **every** file a bump must touch — including the two that are easy to miss, `THIRD_PARTY_NOTICES` (copied into every bundle) and the literal pin assertions in `scripts/verify-static.py`. It covers sing-box and Xray as well as the zapret inputs, which is what the request asked for; the audit it produced also found real drift (`sing-box` pinned `1.13.21` against latest `v1.14.2`) which is recorded rather than acted on, because this slice is scoped to zapret;
- because the installer must repeat the engine pins, `tools/xtask` gained `the_install_scripts_pin_exactly_what_the_manifests_pin`, which asserts the digests each script carries are *exactly* those `upstream/*.toml` pins for the targets that script serves (shell = Linux + macOS, PowerShell = Windows), plus the version strings. It was verified to fail on a single changed hex digit, naming the digest, and to fail when a digest is put in the wrong platform's script. `THIRD_PARTY_NOTICES` was also corrected: it recorded sing-box and Xray but **neither zapret engine** while ADR-0028 referred to it by name — the two engines, WinDivert (LGPL-3.0), the Cygwin runtime (GPL-3.0 + exception) and the strategy corpus are now recorded, with the never-redistributed position stated explicitly;
- settled the **shape of the zapret header control without building it** (ADR-0031 decision 2). It will be one right-side button after `TUN`, bound to `z`, labelled `Zapret`, painted `theme::PURPLE` when live — deliberately **not** a `HeaderMode` variant, because the header states which *port-owning* plane has the runtime and the raw tier owns no port: it is orthogonal, permitted alongside SOCKS and the system proxy and excluded only against TUN, so a mode variant would have to hide either the SOCKS state or the zapret state whenever both are live. It is not added yet because it is unbacked and four links are missing in dependency order — the catalog has a path accessor with no reader, `neko-control` never calls the already-tested `RuntimeHandle::zapret_apply`, `neko-api` has no route, and only then the button. A `z` binding today would be a control with nothing to apply, and this repository's convention is that a placeholder states the step that will fill it rather than silently doing nothing;
- verified the installer→resolver contract **end to end on the Mac** rather than by inspection: fetched the pinned archive, checked the archive and both member digests, installed `zapretd`/`zaprctl` at mode `0755`, confirmed `zapretd v0.2.0 (go1.26.3 darwin/arm64)`, and then the decisive check — a `nekotui` staged inside `versions/<v>/` resolves `<exe_dir>/bin/zapretd` as `available` with version `v0.2.0`. Idempotency, `--uninstall`, `--dry-run` and the not-installed refusal were each exercised. The Windows script has **not** been executed (no PowerShell on this host) and its syntax was reviewed by hand only — recorded rather than implied. `cargo fmt --check` clean, `cargo check` warning-free, `cargo test --workspace --no-fail-fast` green at **476 tests**, `cargo test -p xtask` 15 pass, `scripts/verify-static.py` 79 pass with its one known failure.

- opened **Bootstrap Z5** by closing the gap Z4 handed forward — *nothing selected a `CompileTarget` per platform outside tests*, so the catalog could never have reached the engine at all: added `CompileTarget::host()`, the one place the platform picks a target, whose arms mirror `HostEngine`'s exactly and which deliberately does **not** consult whether an engine is installed (on Windows it answers `WinwsArgv` while the host engine still refuses with Z5, and that pairing is correct — the target is known and the *engine* is what is missing, so the error names the step that will add it instead of blaming the target);
- paired the two halves of that decision with a test, because they live in different files and are otherwise free to drift: `the_host_compile_target_feeds_the_engine_this_build_runs` asserts `CompileTarget::host().engine()` equals the engine `HostEngine` accepts on this host. A mismatch would not fail loudly — `compile` would succeed and `HostEngine::new` would then refuse with `InvalidArgument` ("this build runs X, but the resolver returned Y"), which reads as a broken installation rather than as the wrong target — and a second test in `compiler.rs` pins `host()` against the `cfg!` chain it mirrors, so the mapping is covered even where `host.rs`'s own tests are gated off;
- verified the neighbouring seams instead of assuming they were open: the config/engine mismatch is already refused before anything is staged (`NfqwsEngine::command_line`), and the engine fetch that ADR-0028's install path depends on is already implemented (`just zapret-engines` → `xtask zapret-engine` against `upstream/zapret.toml`), so this slice is the *selection* and not a second guard beside an existing one.

- started the `neko-zapret` feature track with **Bootstrap Z0 (domain + storage)** from `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` §4, delivering the handbook's stated exit criterion end to end: a `GroupKind::Zapret` group can now be created, a `ZapretStrategySpec` inserted, the `ZapretStrategySummary` list read and the strategy deleted entirely through `neko-store`, with no runtime, importer or UI in the loop;
- added `neko-domain::zapret`, the neutral engine-agnostic strategy IR that becomes the single source of truth for a strategy (importers produce it, the store persists it, the runtime will compile it): `ZapretStrategySpec`/`ZapretProfile`/`Technique`/`FilterSet`/`FakePayloads`/`Fooling`/`WindowSpec`/`AssetRef`/`StrategyProvenance`/`ZapretStrategySummary`/`TestOutcome`/`ZapretEngineSnapshot`, plus `CapabilityTier`, `RawEngineKind`, `EngineCompat` and a `PlatformMask` written as a plain `u8` newtype with `BitOr`/`BitOrAssign`/`contains`/`intersects`/`from_bits_truncate` rather than pulling in `bitflags`, which is absent from `workspace.dependencies`;
- grounded that IR against both golden sources §1 п.10 pins instead of trusting §6.3 as written, and found the contract **incomplete**: the Flowseal `general*.bat` corpus at release `1.10.3` (22 strategies, 33 distinct `--flags`) opens `winws.exe` with `--wf-tcp=`/`--wf-udp=` in every file and `general (ALT11).bat` passes `--dpi-desync-fake-tls` **twice** in one profile, while the `zapret-for-mac` `v0.2.0` TOML corpus has no key at all for `--dpi-desync-fake-unknown` (used by 15 of 22 files); §6.3 has no home for the global capture window, for `--filter-l3`, for `--hostlist-exclude-domains` or for the unknown-payload kind, and an `Option`-shaped fake-payload field would silently drop the second `fake-tls` value the Windows argv backend must still emit, so every extension is additive (no §6.3 field was dropped), the two widened types are marked as such, and the whole evidence table plus the deliberate "absent is not the same as default" and "an unrecognised option is preserved and classified raw-required, never dropped" rules are recorded in the module doc and re-asserted by tests;
- added `GroupKind::Zapret`, `GroupSummary::zapret_strategy_count`, `OperationKind::ZapretApply`/`ZapretTest`, `Event::ZapretStrategyChanged`/`ZapretEngineChanged` and the four §9.6 `ErrorCode`s (`ZapretCapabilityUnsupported`, `ZapretEngineUnavailable`, `ZapretAssetMissing`, `ZapretMutualExclusionTun`);
- added migration `0004_zapret.sql` with `zapret_strategies` (including the `idx_zapret_strategies_one_active` partial unique index that makes exactly one strategy active per machine rather than per group), the metadata-only content-addressed `zapret_assets` index and the single-row `zapret_engine_state`, plus `neko-store::zapret` with the compact summary column list that deliberately excludes `ir_json`/`provenance_json`;
- **fixed a schema gap that made the Z0 exit criterion unsatisfiable as written:** `0001_initial.sql` declares `groups.kind` as `CHECK(kind IN ('manual','subscription'))` and §7.1 never widens it, so `create_group(_, GroupKind::Zapret, _)` failed with `CHECK constraint failed` — caught by the Z0 acceptance test rather than by inspection; because SQLite cannot alter a `CHECK` in place, `0004_zapret.sql` rebuilds the table with the documented create/copy/drop/rename sequence, and `migrate()` disables foreign keys around that transaction because `DROP TABLE groups` performs an implicit `DELETE FROM groups` whose `ON DELETE CASCADE` would otherwise delete every server and subscription the user owns, then re-enables enforcement unconditionally afterwards and fails loudly on a dangling reference instead of leaving a catalog pointing at groups that no longer exist; `DROP TABLE` also drops the table's indexes, so `idx_groups_sort_order` from `0002` is recreated;
- added the `DbHandle` zapret commands as typed variants of the existing `DbMsg` enum rather than closures: `zapret_list_summaries`, `zapret_get_spec`, `zapret_insert`, `zapret_delete`, `zapret_set_active`, `zapret_record_test`, `zapret_asset_known`, `zapret_asset_register`, plus `zapret_engine_state`/`zapret_save_engine_state`, which §7.2 omits but §12.3 and §9.7 require so the runtime never has to reach into SQLite directly; `zapret_insert`/`zapret_delete` bump `groups.revision` in the same transaction while `zapret_record_test` bumps only `zapret_strategies.update_rev`, mirroring the existing server latency/speed rule, and `zapret_delete` clears the active-strategy slot before deleting the row so the engine can never point at a strategy that no longer exists;
- tightened the "a group holds either servers or strategies, never both" invariant (§1 п.4) on the paths that only enforced it partially: `create_group` now rejects a `manual`/`zapret` group carrying a subscription URL instead of silently creating a `subscriptions` row for it, `apply_import` refuses servers into a `zapret` group, `update_group` refuses a kind change while the losing side is non-empty, and `restore_config` fails closed with an explicit message rather than dropping zapret groups from a backup;
- added 29 tests: 17 in `neko-domain::zapret` (lossless `spec_json` round trip, repeated `--dpi-desync-fake-tls` survival, absent-vs-default distinguishability, `PortSpec` validation, `PlatformMask` bit operations, `seqovl` flipping a `Multisplit` to `RawRequired`, conservative classification of an unknown technique), 3 in `neko-store::zapret`, 7 store acceptance tests (the Z0 criterion, insertion-order listing, exactly-one-active across two strategies and `set_active(None)`, delete-deactivates, `record_test` leaving `groups.revision` alone, group-kind invariant rejection, assets and engine-state round trip) and 2 migration regressions that upgrade a populated v3 database — one subscription group with two servers plus the `profiles` and `app_state` rows that also reference it — and assert every row survived, that the pragma was restored, that the recreated index is back and that `PRAGMA foreign_key_check` is clean;
- moved the three working documents to the homes the handbook and the terrain map prescribe: `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` (§3 of that handbook requires exactly this path), `docs/architecture/zaprs-terrain-map-v1.md`, and `docs/research/zaprs-foundation-research-v5.md` next to the existing `foundation-research-v1.md`, leaving no untracked documents in the repository root;
- added `docs/architecture/zapret-bootstrap-z0.md`, the audit trail for Z0: the §6.3 deviation table with its corpus evidence, the `groups.kind` gap and why the rebuild is dangerous, the additive store commands §7.2 omits, the tightened invariants, the gate results and the full test inventory, so a reviewer can audit the divergence from the handbook's literal text without reading Rust; it also records that `scripts/verify-static.py` applies migrations on an **empty** database and therefore cannot observe the cascade, so the Rust regression is the only coverage for that path;
- added `project.json` recording the stack, the active slice, the iteration number, the build/run/test commands and the known limitations, so the next iteration does not have to rediscover them.
- delivered **Bootstrap Z1** (`neko-import::zapret`), the input half of the zapret track, and its stated exit criterion end to end: a real Flowseal `.bat` converts to IR, the IR serialises to a `zapret://` string, the string is detected and decodes back to an IR that compares `==` to the original — asserted by `a_converted_strategy_survives_the_zapret_link_round_trip` against `general (ALT11).bat`, where `==` covers the window, every profile's filter, every op and every resolved asset digest;
- added `neko-import::zapret::batconv`, an own `.bat` → IR converter (2605 lines with tests) that reproduces `cmd.exe` tokenisation rather than splitting on whitespace — `^` line continuation, `"` grouping and the `^` escape that makes `--dpi-desync-fake-tls=^!` the single value `!` — discards the `start … winws.exe` prefix, expands `%BIN%`/`%LISTS%`/`%GameFilter*%` exactly as `service.bat` does, and projects each `--dpi-desync-*` knob onto the op that reads it using the attachment table derived from zapret's `nfq/desync.c`, keeping ops in source order because reordering would change what `winws` would have done;
- implemented the handbook's "no silent loss" rule as an exhaustive three-way verdict on every flag — represented, refused with a stated reason (`Unrepresentable`), or refused as unknown — with the reasons kept as data in a 15-entry table so each names the IR field that is actually missing (`--dpi-desync-ttl`/`autottl`, `ts-increment`, `badack-increment`, `start_nekotui`, `fake-syndata`, `hostfakesplit-midhost`, `fakedsplit-mod`, `udplen-increment`/`-pattern`, `ipfrag-pos-tcp`/`-udp`, `wssize-cutoff`, `hostlist-auto`, `--skip`), plus a fourth refusal for a *mismatched* profile: a representable knob that no op in that profile reads is rejected as `UnconsumedKnob` instead of being dropped, so `--dpi-desync=multisplit` cannot silently lose a `--dpi-desync-fake-tls`;
- deliberately did **not** copy upstream's `--skip` behaviour of dropping the profile and noting it in a comment: the IR has no way to say "skipped", so obeying the directive is silent loss; `--skip` is reported as `Unrepresentable` with a reason that says so, and because it carries no `=value` the dispatcher classifies it before raising `FlagNeedsValue` so the operator sees the real reason rather than a misleading "needs a value";
- preserved `--dpi-desync=synack` rather than dropping it, as `Technique::Unknown { key: "dpi-desync", value: "synack" }` through Z0's forward-compatibility escape hatch, which keeps the profile's capability tier `RawRequired` — an option the IR cannot interpret is never claimed to work on the degraded macOS `proxy` transport;
- **closed a second IR gap the corpus exposed:** Z0's `FakePayloads` held bare `AssetRef`s, so 2 of the 22 golden strategies were unrepresentable — `general (FAKE TLS AUTO).bat` writes `--dpi-desync-fake-tls=^!` (winws' built-in template) and `=0x00000000` (literal bytes), and `general (ALT).bat` writes `--dpi-desync-fakedsplit-pattern=0x00`. The seven `FakePayloads` fields are now `Vec<FakePayload>` with `BuiltIn`/`Literal`/`Asset`, an additive §6.3 deviation of the same kind Z0 recorded;
- added `neko-import::zapret::codec` for `zapret://v1/<b64url_no_pad(deflate(json))>#name`, with the fragment treated as **advisory** (the payload wins, so a link mangled by a chat client still imports) and the link version separated from the IR schema version, because the three failure modes need different messages: no version segment at all is `ParseFailed`, a version this build does not speak is `ApiIncompatible`, and a newer `ir_schema_version` inside the payload is also `ApiIncompatible` but names the schema; both size bounds are enforced before allocation, with the 64 KiB decompressed ceiling applied through a `.take(MAX + 1)` so a deflate bomb is refused *while* inflating rather than after the allocation it was trying to cause;
- added `neko-import::zapret::assets`, the §14.3 content-addressed store: an asset lives at `<catalog_dir>/assets/<hex(sha256)>` and never under its own name, so a hostile `.bat` cannot choose where a write lands; `resolve` fails closed with `ZapretAssetMissing`, `verify` re-checks size and digest, and `materialize` is idempotent and repairs a corrupt file at the digest path by staging beside it and renaming, so a reader never observes a half-written asset;
- made the converter's path handling distinguish two shapes that a naive "reduce to the base name" conflates: a **qualified** path is reduced (`C:\zapret\lists\list-general.txt` → `list-general.txt`, which is correct because the loader resolves against its own directories), while a path that **walks upward** (`../../etc/passwd`) and a value that **still contains a batch variable** after expansion (`%MYSTERY%list.txt`) are both refused as `BadValue` — reducing either would launder an authoring mistake into a plausible-looking asset name that later fails as merely "not available", hiding the real problem;
- wired the two routing branches: `detect_format` now classifies a `zapret://` prefix as `ImportFormat::Zapret`, `detect_source` accepts a `.bat` extension, a `zapret://` prefix or a buffer carrying **both** `winws.exe` and `--dpi-desync` (the third signal is an addition to §14.1, needed because §15.2 routes the paste key through this detector and a pasted `.bat` has no path), and the server importer now pushes a `zapret_strategy_not_a_server` **warning** and returns `Ok(())` rather than failing with a parse error about a missing proxy scheme;
- committed the golden corpus as test data instead of fetching it: 22 `.bat` fixtures (CRLF→LF only, each with a `::` provenance header naming upstream and tag `1.10.3`), 15 payload blobs and list files (10 382 bytes), and a `fixtures/zapret/README.md` carrying the provenance table and every digest — so the 55 zapret tests are hermetic and need no network and no upstream checkout, and the three `*-user.txt` lists that upstream does not ship stay absent on purpose because their absence is what proves a missing asset is reported rather than dropped;
- **fixed four real defects and one test defect found by the suite while finishing the slice**, recorded in `docs/architecture/zapret-bootstrap-z1.md` §7: `--skip` reporting `FlagNeedsValue` instead of its reason; a version-less `zapret://` link reporting `ApiIncompatible` instead of `ParseFailed`; and two path-hygiene holes where `asset_name` reduced a traversal and an unexpanded variable into safe-looking names *before* the checks existed, which is the one that was a genuine security hole rather than a message-wording issue — it survived review until a test asserted a *specific* error instead of "some error";
- forced two refactors by the workspace's own lint gate (`clippy::all` + `pedantic` at `-D warnings`): `Consumed` was ten bool fields plus ten duplicated flag strings in `check_consumed`, i.e. one knob name written twice, and is now a set of claimed flag names declared once as associated constants (with `project_fakes` matching the flag instead of a positional index, so `FakeRefs::kinds()`'s order is no longer a hidden contract); and `apply_flag` reached 145 lines and was split by meaning into token parsing, the *what does this profile match* group and the *how is it broken up* group;
- added 55 tests in `neko-import` (120 total, up from 65): 32 in `batconv` (the golden corpus with per-file profile counts, the exit criterion, payload spellings, every refusal class, path hygiene, batch syntax, the game filter, naming bounds), 9 in `codec`, 7 in `assets`, 4 in the module's detector, 2 for the routing branches and 1 for the share-link export;
- added `docs/architecture/zapret-bootstrap-z1.md`, the Z1 audit trail: the measured corpus inventory, the three-verdict strictness policy with its 15-entry refusal table, why `--skip` is refused rather than obeyed, the codec's version and bound semantics, the two different path rules, the five defects with an honest split between implementation and test faults, the two lint-forced refactors, and an explicit caveat that `cargo clippy --workspace -- -D warnings` still does not go green because `neko-domain` fails first on eight pre-existing findings, which means `neko-import` is never linted by that command at all and Z1 was verified with `--no-deps` plus a path filter instead.

- added `neko-runtime::zapret::compiler::to_toml`, **Bootstrap Z2** from §4, the `IR → TOML` backend for `zapretd` (`naladwepo/zapret-for-mac`): a `ZapretStrategySpec` in, a loadable strategy file out, with `CompiledToml { toml, losses }` and an `is_lossless()` that lets a caller tell "the engine will run exactly this" from "the engine will run something close to this" without diffing TOML;
- treated the TOML schema as a **hard contract rather than a convention**, because `zapretd`'s loader inspects `MetaData.Undecoded()` and fails on *any* key its Go structs do not declare: the compiler's serde structs are a field-for-field transcription of `internal/strategy/types.go`, every optional field is declared even where IR v1 has no source for it (a partial transcription would make the guard meaningless), and `every_key_the_serialiser_can_emit_is_one_the_consumer_declares` asserts the emitted key set against a second transcription of the same file — **verified to have teeth** by renaming one key in the table and confirming the test fails, rather than trusting a check that might pass because both sides are empty;
- resolved the three op spellings and knob-attachment rules a plausible guess gets wrong, from the registry and the per-op checks rather than from the reference converter: `Technique::Rst { ack: true }` is `rstack` (there is no `rst_ack`), `checkModKey` whitelists `mod` keys *per op* so a key the op does not read is a load failure, `checkOpNeeds` rejects `ip_id` without a mode, `wssize` without a size and `tamper` without a mod key, and `checkAltOrder` allows `hostfakesplit` only 0..=1;
- **discovered that the two golden corpora are not a matched pair, and proved it instead of assuming it:** `zapret-for-mac` `v0.2.0` does not record which Flowseal revision it converted, and the tag this project pins (`1.10.3`) is not it — running upstream's *own* unmodified `cmd/batconv` over the pinned corpus **fails to parse**, because `a588c78` introduced `--dpi-desync-fake-unknown` and the reference converter has no `case` for it, so `batconv` provably never produced the published documents from that corpus; running the same converter over the tree at `3b6023c` (the parent of `a588c78`) reproduces **all 21** published documents exactly. Committed that revision as a second corpus, `fixtures/zapret/bat-parity/` (21 files), so the parity test is exhaustive against the matched pair while the pinned corpus the product actually ships is still compared against a table of Flowseal's own later edits pinned **by leaf path** — so a future refresh cannot quietly turn "known input drift" into "unknown compiler bug";
- **disagreed with the reference converter in exactly one place, deliberately:** `winws`' `!` fake means "the engine's own built-in ClientHello", and `batconv`'s `blobRef` maps it to the empty string — dropping the fake entirely — because its own `FakeSpec` cannot express it; we write `"!"`, which `zapretd`'s `LoadFake` resolves to the built-in hello. That is one strategy of the 21 in the matched corpus, it is pinned by path with its reason, and matching `batconv` byte for byte would have made our output silently mean something else than the source, which is the failure mode §11.2 forbids;
- split "the schema cannot say this" into two outcomes instead of choosing one and hiding it: the two genuine narrowings (`FakePayloads::tls`/`http`/`quic` collapse to one value per op with the **last** winning, matching the reference, and `FakePayloads::unknown` has no key at all) are written to the document **and** recorded in `CompiledToml::losses` with the strategy, profile, op, count and dropped values, while the six things with no representation at all — `Technique::Unknown`, a bare `Technique::Tamper`, `wssize` size 0/over 65535/scale over 255, a `badseq_increment` that does not fit the schema's `int32`, a `host_mod` key `hostfakesplit` does not read or an `altorder` outside 0..=1, and a fake literal not spelled `0x…` — return `ErrorCode::ZapretIncompatibleField` naming the strategy rather than emitting a file that fails to load;
- measured the projection rather than describing it: across the shipped corpus, 22 strategies / 195 profiles / 269 ops compile, of which 16 are lossy for 45 recorded loss lines; every loss line was cross-checked against the source `.bat`, and the one that looked like a bug — `general-alt`'s last profile reporting the same two payloads as both `--dpi-desync-fake-tls` and `--dpi-desync-fake-unknown` — turned out to be exactly what that profile passes, so the converter was faithful and the duplication is Flowseal's;
- added `Fooling::as_str`, the wire-spelling table the TOML and argv backends both need, with `fooling_as_str_matches_the_serde_spelling` asserting it against the serde spelling — the table is only honest if a `#[serde(rename)]` that it did not follow fails a test instead of putting a token the engines do not know on the wire;
- added 19 tests: 12 in `compiler.rs` (the schema guard, the three `FakePayload` spellings, a non-`0x` literal refusal, loss reporting on both sides, and each refusal class) and 7 in `tests/zapret_toml_golden.rs` (the exhaustive parity run, the pinned run with its drift table, the corpus-shape guard, the strategy upstream never published, the pinned description delta, corpus op coverage, determinism) — all hermetic, with the golden test driving the *whole* pipeline `.bat` → IR → TOML through a dev-dependency on `neko-import` rather than hand-building IR; the op-coverage guard earned its place immediately by catching a helper that hard-coded a `.bat` suffix and was therefore iterating an empty list for the published corpus;
- fixed four `clippy::pedantic` findings the new module introduced, all of them real rather than noise: two match arms with identical bodies in `apply_knobs` (`FakeKnown` and `FakedDisorder` genuinely carry only a repeat count, and are now one arm), four `op.field = other.clone()` assignments turned into `clone_from`, a `scale <= u8::MAX` guard replaced by the `u8::try_from` that *is* the range check, and one `#[allow(clippy::trivially_copy_pass_by_ref)]` on the `skip_serializing_if` predicate, whose signature serde dictates;
- recorded §4's Z2 item 3 honestly instead of claiming it: `CapabilityTier`/`PlatformMask` were already derived from the `v5` §2.3 capability matrix in the Z0 slice and are covered there, while `EngineCompat` stays **empty on purpose** — a strategy converted from a Flowseal `.bat` makes no version claim (the `.bat` files never name a build), the engine version floors this product has are product-level pins that Z3 and Z4 introduce alongside the engines that can enforce them, and inventing a `version_req` here would put a number in the IR that nothing can check;
- added `docs/architecture/zapret-bootstrap-z2.md`, the Z2 audit trail: the consumer contract and its three load-fatal consequences, the corpus-mismatch measurement and the three-fixture design it forced, the deviation tables, the `!` disagreement, the loss/refusal split with the measured census, the two behaviours worth keeping (`any_protocol` spreading over the whole profile, absent staying absent), and an explicit "not done" list;
- corrected `fixtures/zapret/README.md` where the two-corpus finding invalidated it, and removed a trap in the process: the refresh section documented a `just zapret-golden-refresh` recipe that **does not exist in the `justfile`**, so it now describes the manual procedure and states that automating it is Z3+ work, alongside the rule that a candidate revision must first be shown to reproduce the published documents by running upstream's own converter — not by relaxing the parity test.

- wired the **fifth runtime plane** (`RuntimeSlot::Zapret`) into `neko-runtime::coordinator`, completing §4 item 4 of **Bootstrap Z3** and closing the gap that made Z3's exit criterion unreachable: the raw-tier engine is now an independently supervised plane with its own `watch` channel (`RuntimeHandle::subscribe_zapret`), its own commands (`Command::ZapretApply { strategy_id, config, reply }` / `ZapretStop { reply }`), its own `RuntimeHandle::{zapret_apply, zapret_stop, zapret_snapshot}`, and its own slot in `SlotStates` — deliberately *not* a field on `RuntimeSnapshot`, whose slot array is about ports and which this plane does not use, because `WinDivert`/`NFQUEUE`/`pf` capture below the layer where a proxy port exists; `RuntimeManager::spawn` gained a fourth parameter (`ZapretEngineResolver`) and the resolver's engine search stays lazy until the first `ZapretApply`, so an installation that never uses the track pays nothing;
- implemented the §1 п.11 mutual exclusion **in both directions and as a parameterised predicate rather than a `cfg`**: `zapret_apply` refuses to start the engine while TUN is live, and `apply` gained an explicit check that refuses a TUN enable while the engine is alive — a one-directional check would let the conflict in through whichever door the user used second; the platform policy is `cfg!(any(target_os = "linux", windows))` but `mutual_exclusion_error(exclusive, tun_live, raw_live)` takes it as an argument, so both platforms' behaviour is unit-tested from macOS, and `is_alive()` (which includes `Degraded`, since a degraded engine still holds the queue) is what the exclusion consults;
- **resolved a contradiction between §1 п.11 and §9.6 in favour of the specific code:** §1 п.11 says Windows/Linux return `ErrorCode::RuntimeConflict`, while §9.6 defines `ZapretMutualExclusionTun` for the identical situation and points back at §1 п.11 as its justification; the dedicated variant wins because §9.6 is the error *contract*, its description matches verbatim, and returning the general code would leave the specific variant permanently unused — the choice is made in one function and asserted by a test;
- added `ZapretEngineSlot<E>`, the §10.1 owner-actor, **generic over the engine on purpose** so the part with the rollback and the generation counter is exercisable on a machine that has no Linux engine: its rules are each pinned by a test (a failed first start leaves no active strategy, an identical configuration is not restarted, a different one replaces it and rolls back on failure, a failed replacement that cannot roll back says so instead of claiming success, and `stop` clears the strategy but not the generation, because resetting the generation would make two different applications look identical to recovery); the plan hash is a length-prefixed, target-tagged SHA-256, because a naive join lets two different argv vectors collide and the target tag stops the same strategy compiled for two platforms from comparing equal;
- extended the §11.4 supervisor contract from three methods to five and documented the addition as a handbook gap: `pid` is what the journal record writes and what recovery needs in order to reap an orphaned root-owned NFQUEUE holder, and `privileged` is what tells recovery whether an unelevated kill can reach that process — both are load-bearing rather than convenience, and both are now implemented by the `nfqws` engine, which distinguishes a `setcap` capability copy (`privileged: false`) from a `pkexec`/`sudo` fallback (`true`);
- added `neko-runtime::zapret::host::HostEngine`, the one type the coordinator names on every platform: on Linux it is a newtype over the supervised `nfqws` process, and on macOS/Windows it is an **uninhabited enum** whose constructor always refuses with `ZapretEngineUnavailable` naming the bootstrap step that will add the engine (Z4 for macOS, Z5 for Windows) — so `Option<HostEngine>` is provably `None` there, the coordinator keeps a single code path, and the fifth plane stays compilable and testable everywhere instead of being `#[cfg]`-gated out of existence; `HostEngine::new` deliberately does **not** create the engine's run directory, because `nfqws` resolves asset names against its working directory and an empty directory would let the engine start and then fail to open every hostlist it was handed;
- added migration `0005_runtime_journal_zapret_slot.sql`, widening `runtime_journal.slot` to admit `zapret` by rebuilding the table, with a regression test that seeds a populated v4 journal, asserts every row and value survives, and asserts that a **second** `migrate()` is a no-op rather than a second rebuild — a re-run rebuild would silently truncate the journal and disable crash recovery for every live slot; unlike `0004` this needs no `PRAGMA foreign_keys` dance (nothing references `runtime_journal`) and has no index to recreate, both asserted; `neko-store`'s actor maps the slot both ways and orders it last with an explicit fallback, and `neko-control`/`neko-tui` learned the slot in their readiness projections and log badge;
- resolved the one place where the persisted status enum is narrower than the runtime's: `ZapretEngineStatus` has no `Degraded` but `ZapretEngineHealth` does, so `Degraded` projects to `Running` **with the reason preserved in `last_error`** (marking it `Failed` would be wrong and dropping the reason would lose the user's only signal), and `Stopping` projects to `Stopped` because the coordinator's apply/stop are single round-trips and no caller can observe the intermediate; the mapping is total and asserted, so adding a variant to either enum is a compile error rather than a silent fall-through;
- **found that the Z3 exit criterion's «снимает nft-правило» clause has no owner, and that §1 п.11 is factually wrong about why:** §1 п.11's rationale says the interface-aware alternative was skipped because `winws`/`nfqws` accept `--wf-tcp`/`--wf-udp`, but measured against the pinned `v72.13` those options are declared inside `#ifdef __CYGWIN__` (`nfq/nfqws.c:2268-2275`) and are `winws`-only; the Linux branch offers only `--qnum`, which `nfqws` uses solely to `nfq_create_queue` and which it never pairs with any nftables/iptables work (the binary does not link `libnftnl`), so the capture window on Linux is a firewall rule the *caller* must build — Z3's compiler already refuses to pretend otherwise and records the window as a handover rather than a drop, but no consumer of that handover exists yet, so nothing creates the rule and nothing removes it; recorded as a handbook gap and as an open item, together with the asset-materialisation gap that keeps a real `nfqws` from starting at all;
- added 24 tests (13 in `zapret/supervisor.rs`, 10 in `coordinator.rs`, 1 in `neko-store/src/migrations.rs`) and verified the slice with the workspace gates: `fmt --check` clean, `check --workspace --all-targets` clean apart from two pre-existing `unused Result` warnings, `test --workspace --no-fail-fast` green on 20 targets with only the 2 documented pre-existing `neko-tui/traffic.rs` failures, `scripts/verify-static.py` at its 79-pass baseline, and 172 zapret tests passing; three genuinely new `clippy::pedantic` findings were fixed (two `unused_async_trait_impl` on the `match *self {}` impls, silenced by a scoped `#[allow]` with a comment where the trait's `async fn` contract makes the lint unavoidable, and one `field_reassign_with_default` in a test), while three others were left in place as the file's own pervasive pre-existing pattern and recorded as such rather than churned;
- added `docs/architecture/zapret-bootstrap-z3.md`, the Z3 audit trail: the honest split between the exit criterion's four clauses and what is actually implemented, the measured `nfqws`-has-no-`--wf-*` finding, the §1 п.11/§9.6 resolution, why the fifth plane owns no port, the two added trait methods, the slot's state machine, the `Degraded` projection, the journal widening and its no-op-re-run test, the four deliberate deferrals, and the commit state.

- **completed the Z3 live path** by closing the two prerequisites the Z3 record itself named: the assets an argv engine opens by name are now staged where it opens them, and the packet-steering rule that feeds the queue it binds is now created and removed by the code that owns the process — so the exit criterion's «снимает nft-правило» clause, which had no owner at all, now has one;
- added `neko-runtime::zapret::capture`, the Linux capture rule, taking its shape from zapret's own `common/nft.sh` rather than inventing one: a single `inet nekotui-zapret` table (deliberately **not** named `zapret`, because zapret's installer owns that name and an activation beginning with `delete table inet zapret` would silently dismantle a working zapret installation on the same host), a `type filter hook postrouting priority 99` chain matching zapret's own hook priority, and one rule per transport — `tcp dport { … } queue num N bypass` — built from the same `WindowSpec` the compiler handed over, rendered as an nft anonymous set so both `PortSpec` spellings (`443`, `50000-50100`) need no translation; removal is `delete table` rather than a replay of the creation script in reverse, because §12.2 records that MVP keeps no per-rule nft manifest and a table is the only granularity at which "remove what we own" is provably complete — a rule shape added in a later version cannot be left behind by a teardown that never names rules;
- made `bypass` a load-bearing, word-by-word asserted property rather than a detail: without it, a packet arriving while no process holds the queue is **dropped by the kernel**, and the queue is held by a child this crate starts, restarts and kills, so that window is every activation and every stop — with `bypass` it is "the strategy is not filtering yet", without it it is "the network is down";
- added a third `CapabilityRole::ZapretCapture` rather than a second privilege story: a private `nft` copy under `.zapret-capture-capability/`, granted **`cap_net_admin=ep` only** because the rule is written over `NETLINK_NETFILTER` and nothing here sends or rewrites a packet, so `cap_net_raw` would be authority the role has no use for; the ADR-0014 mechanism is reused (authorization once per `nft` source change, not once per activation) with `pkexec`/`sudo` as the same fallback the other two roles use, and the batch travels over stdin (`nft -f -`) so no user-controlled text is ever a file name and no temporary ruleset file exists; the shared shape was extracted into `linux_capability_command` so that "how a capability-granted helper is reached" has one implementation instead of one per helper, and the readiness check became role-aware because a fixed `cap_net_admin,cap_net_raw` pair would have rejected the copy the capture role had just made;
- added `neko-runtime::zapret::assets`, the staging half: every `AssetRef` a strategy references is copied from the content-addressed store into the engine's run directory **under the name the configuration refers to** (the store path is the digest and no engine will ever look at it), digest-verified on the way, with a missing asset reported as `ZapretAssetMissing` rather than carried on without — the strategy says it needs those bytes, and running it without them would produce an engine that is up and not doing what the user asked; the scan lives in one function because an `AssetRef` can hide in four filter fields, seven fake-payload lists and behind `seqovl_pattern` on two techniques, and missing one only ever fails on a live host; two names are refused rather than trusted (an unsafe name is `InvalidArgument` per §23, and two *different* digests claiming one name are refused because the compiled configuration refers to assets by name and both cannot be satisfied — the engine would open whichever was written last for both, which is a strategy silently running something other than what it says);
- gave the compiler a second handover to match the window: `CompiledArgv::assets` carries the files the argv refers to by name, and `CompiledZapretConfig::assets()` exposes them the same way `window()` does (`Some` for every argv target, `None` for `zapretd` TOML, whose paths a daemon resolves against an installer-chosen directory); taking the list from the *configuration* rather than from the spec is what makes the engine's rollback path correct, because `ZapretEngineSlot::restore` re-starts the previous configuration without consulting the caller — staging has to be a function of what is being launched, not of what the user just chose;
- moved staging and steering **into `NfqwsEngine::start`**, in the order stage → steer → spawn, with every failure path after the rule is installed removing it again: this is the same argument as above seen from the engine's side, and it also fixed a real ordering property that a caller-side stage would have had to duplicate — `materialise` is now what creates the run directory the engine is launched in, so `HostEngine::new` no longer creates an empty one that the engine could be launched into while it still held the previous strategy's files; `unstage` is called on *every* stop rather than only on stops that had a live process, because `health` can reap a dead child without going through `stop` at all;
- decided, and recorded as a decision rather than a gap, that an **empty capture window is `Degraded` and not an error**: `WindowSpec` is empty when the strategy declares no `--wf-tcp`/`--wf-udp` window (all 22 pinned Flowseal strategies declare both, so it is degenerate but real), refusing would make a strategy unrunnable for a reason its author may not consider fatal, and installing an empty table would make the engine look configured while nothing reached it — so the engine starts and reports `ZapretEngineHealth::Degraded { reason }`, the variant §11.4 reserved for exactly "alive and not doing its job", which `status_and_error` already projects onto `Running` **with** the reason in `last_error`, and which `supervisor.rs`'s own test double already used as its example reason;
- recorded the outbound-only steering as a **limitation and not as parity**: the rule hooks `postrouting` and matches `dport`, as zapret's own Linux default does (`NFQWS_TCP_PKT_IN`/`NFQWS_UDP_PKT_IN` are `0`), because the desync techniques act on the client's handshake and steering inbound traffic would push every server→client packet through a userspace process for no benefit — but `WindowSpec` has **no direction field**, so an inbound window is not merely unimplemented, it is unrepresentable in the IR, and Z4's `pf` anchor and Z5's WinDivert window both have a direction, which makes this the first IR gap the next slice will hit;
- made `nft` a **requirement** with a typed answer: a host without it gets `ErrorCode::NotFound` naming the tool and the activation fails, with no `iptables` fallback, because the capture mechanism *is* the firewall rule and an engine started without one binds a queue nothing feeds — zapret itself supports both back ends, and supporting the second is post-MVP work rather than a reason to treat a missing firewall tool as a warning;
- un-gated `neko-runtime::zapret::engines::nfqws` from `target_os = "linux"` and declared `capture::CaptureRule` on every platform with a refusing `install` on the others, which is **not** a loosening of ADR-0027 decision 2 (that decision is that a build selects one engine at compile time and never chooses between engines at run time, which stays true — nothing can reach `NfqwsEngine` on macOS because the only production constructor refuses there, and `CaptureRule::install` refuses independently) but the opposite: `NfqwsEngine`'s start/stop state machine is the most intricate logic in the raw-tier track, gating the module made it uncompilable and therefore untestable on the developer's own host, and **11 tests now run on macOS that previously ran nowhere except Linux CI** — the gate was also a lie about where the platform difference lives, since it lives in `CaptureRule::install` and `elevation::zapret_engine_run_command`, both of which already refuse;
- verified the Linux-only paths locally by temporarily rewriting the platform gates (`target_os = "linux"` → `unix`, the `macos`/`windows` arms → `any()`), running clippy and the tests with the Linux branch active, and restoring the files — a pass that found **two genuine defects which would otherwise have reached CI unverified**: `tun_command` still called `linux_capabilities_ready` with one argument after the signature gained a `role` parameter (a hard `E0061` on Linux), and `CaptureRule::install` used an explicit `return` for its Linux arm, which `needless_return` rejects once the other arm is `cfg`-ed away; the relaxation was then re-run against the restored files to confirm the verified text and the committed text are identical;
- strengthened rather than relaxed the static verifier's role invariant when adding the third capability role broke it: `scripts/verify-static.py`'s "TUN paths are absolute and Linux authorization is isolated to private capability copies" check pinned the two-role test name and the two private directories, and now names all three roles, all three directories, all three binaries, the capture role's narrower `cap_net_admin=ep` grant, and both new tests — so a future widening of that grant now fails the check;
- added 26 tests and replaced 2: 8 in `capture.rs`, 10 in `assets.rs`, 4 in `engines/nfqws.rs` (replacing the obsolete "a missing run directory is refused" with "staging creates the run directory the engine is launched in", since staging is now what creates it), 3 in `elevation.rs` (plus the two-role copy test rewritten as the three-role one), and 1 in `compiler.rs` asserting that every file the argv opens is in the handed-over list — which is the direction whose failure mode is quietest, and which pins the documented "the list may carry more than the argv opens" trade-off so it cannot change silently;
- re-verified the whole step: `fmt --check` clean, `check --workspace --all-targets` clean apart from the two pre-existing `unused Result` warnings, `test --workspace --no-fail-fast` green on 21 targets with only the 2 documented pre-existing `neko-tui/traffic.rs` failures, `neko-runtime`'s lib target at **139 passing** — the count rose 127 → 138 purely by un-gating `nfqws`, whose 11 tests had never been compiled on this host, and one more came from `compiler.rs` — the golden parity test green, `verify-static.py` back at its 79-pass baseline, and **no clippy findings in `src/zapret/**`** or in `neko-domain/src/zapret.rs` under `-D warnings`.

- delivered **Bootstrap Z4** (`neko-runtime::zapret::engines::zapretd`, `neko-runtime::zapret::ctl`, `neko-platform::zapret_daemon`), the macOS raw tier, and with it **`HostEngine` became a real type on every platform**: the engine is now a supervised child process on Linux, a system `LaunchDaemon` driven over its control socket on macOS, and an uninhabited refusing type only on Windows, where the engine genuinely is Z5;
- accepted `ADR-0029-zapret-macos-daemon.md`, which exists because four things in the handbook do not survive contact with the pinned upstream (`naladwepo/zapret-for-mac` `v0.2.0`) and all four are blockers rather than preferences: the daemon's data directory is created `root:wheel 0755` while running as root, so an unprivileged process **cannot write** the strategy file §11.4 tells `start_nekotui` to write; the loader **does** accept absolute list and fake paths, which is the way out; upstream's own `install-daemon` ignores its `--label`/`--plist` flags and hard-codes its guard job, so delegating to it would write a **foreign** guard plist and, on uninstall, boot out and delete a foreign installation's guard — violating both §1 п.7 (our label/socket/anchor are ours) and §9.5 (a foreign install is never adopted and never disturbed); and §11.5's version check names a file that does not exist and compares a version **string**, which cannot detect the stale-binary swap the check exists for, whereas the daemon's own `VersionData.Binary` can;
- added `neko-platform::zapret_daemon` with §12.3's constants under our own names (`/Library/Application Support/NekoTUI-Zapret`, `/var/run/nekotui-zapretd.sock`, `dev.nekotui.zapretd.plist`, anchor `nekotui-zapret`) plus both launchd jobs — the daemon and the **guard**, which is not decoration: it is what flushes the pf anchor when no daemon owns it, and its own comment explains why (`pass out quick route-to (utunN peer) … no state` survives the utun, and `pf_route()` drops a packet whose `route-to` interface is gone, so a `kill -9` black-holes every outbound connection in the strategy's window until something flushes the anchor); both plists are rendered as deterministic XML and checked against `/usr/bin/plutil -lint` in a test, which is the same gate upstream applies before writing its own, and every privileged step is **data** (`DaemonStep { what, program, args, required }`) rather than an action, so the whole plan is assertable and can be shown to a user before anything runs; `status()` is decided by **connecting to the socket** rather than by `launchctl print system/<label>`, because reading the system domain needs root and a socket that accepts a connection is better evidence of a working daemon than a job launchd believes is up;
- added `neko-runtime::zapret::ctl`, the §11.5 control client: one request per connection, one JSON object per line, a 1 MiB line cap, typed errors, and `version`/`status`/`use`/`stop`/`caps` — deliberately **not** a wrapper around upstream's `zaprctl`, because a control client that shells out to a third-party CLI cannot be tested without that CLI and cannot report a typed error;
- added `neko-runtime::zapret::engines::zapretd`, the §11.4 supervisor over that socket, whose `start_nekotui` is stage → install document and jobs → bootstrap → `use nekotui-active` in that order because the order is the contract: the job cannot be loaded before a document exists (the daemon loads its strategy before it binds the socket and its own default is not ours, so a job loaded first exits and launchd restarts it in a throttle loop); the installed document is compared **byte for byte** before an authorization is spent, which is what makes re-activating the same strategy — and the slot's rollback to the previous one — prompt-free; and the wait for the socket is bounded at 10 s and names the daemon's error log rather than hanging the caller; `stop` is sent on **every** stop, because a daemon left steering traffic by a previous session or by our own crash is exactly the state a `Disable` exists to clear, and an unreachable daemon is a success rather than an error; `health` is the daemon's own report — the datapath flag, the unsupported-op list, the document path it actually loaded, and whether the answering binary is the one this installation resolved — with no `try_wait` anywhere on the path, and each degradation names a **consequence** ("nothing is being desynchronised") rather than a field;
- added `compiler::rebase_assets`, the step that lets the unprivileged side own the assets while the privileged side reads them: the compiled document's list and fake references are rewritten to absolute paths under the caller's run directory, so the daemon needs no writable data directory and the Z2 load-parity contract keeps comparing bare-name documents instead of directory-dependent ones;
- made `HostEngine` real on macOS, which is what the daemon's own code needed to become reachable at all: `crates/neko-runtime/src/zapret/host.rs` exported an **uninhabited** type there, so the coordinator's `HostEngine::new` returned "the macOS raw-tier engine (`zapretd`) arrives in bootstrap step Z4" after Z4 had arrived; the arm is now a newtype over `ZapretdEngine` that resolves §12.3's constants itself — which is what keeps the coordinator's call site byte-identical across platforms, and those constants are compile-time values, so resolving them reads no file and asks for no privilege — and the two constructor checks say different things on purpose: an **unusable** engine returns the resolver's own `ZapretEngineUnavailable` (rebuilding it here would lose the reason that names the concrete path or the platform mismatch), while an **available engine of the wrong kind** is `InvalidArgument`, because the resolver cannot produce that state and reaching it means the caller compiled for one engine and resolved another; the helper that names an engine in those messages is declared once for the two arms that can build one, because a divergence there would surface only in a diagnostic on one platform, which is exactly the drift review does not catch;
- surfaced §9.5's foreign-install answer instead of leaving it detected and unreported: `ZapretEngineInfo::foreign_install_detected` was hard-coded `false` with a comment deferring it to this slice, and it is now carried from `neko_platform::zapret_daemon` on the record of the engine **this host runs** and on no other — a naive implementation would set it on all three probes and a user would read "a foreign install affects `nfqws`, `winws` and `zapretd`" — and it is set on the **unavailable** records too, because the case the warning exists for is precisely "upstream is installed *and* our engine is missing"; the banner test that used to assert `!foreign_install_detected` now asserts the wiring instead, since a hard-coded `false` passes on a clean machine and fails on a developer's;
- **fixed a hole the new reachability opened, by changing an existing contract rather than extending it:** `recovery::recover_runtime_journal` is written in process terms — a pid, a process-start identity and a config path — because until Z4 every journalled plane was a child process this installation started, and on macOS the raw tier is a root `LaunchDaemon` for which that reading is not merely useless but **actively wrong in both directions**: launchd restarts a `KeepAlive` job and the restarted daemon reloads the strategy its plist names, so a successful `kill` **restores** the datapath while reporting `stopped: 1`, and the kill itself needs `sudo -n /bin/kill`, which fails closed without a cached ticket and turns "you crashed with zapret enabled" into "the application will not start"; `recovery::stop_raw_tier` therefore takes the plane down over the daemon's own control socket on macOS and returns `None` — the untouched identity-checked pid path — for every other slot and every other platform, with two supporting facts **measured** rather than assumed in the pinned upstream: the socket is `0660` owned by group `admin` (fallback gid 80), so an administrator can send `stop` without a prompt (`internal/ctl/proto.go:45`, `internal/ctl/server.go:769`), and `stop` is a top-level ctl command that takes the datapath down **without** unloading the job (`internal/ctl/proto.go:64`, dispatched at `internal/ctl/server.go:449`) — which is strictly better than the `launchctl bootout` the engine's own comment had named, since it leaves the next `Enable` nothing to re-bootstrap;
- moved the host-engine refusal test to where it is true: `supervisor.rs`'s `the_host_engine_refuses_where_the_backend_is_a_later_step` was `cfg(not(target_os = "linux"))`, so on macOS it would have passed for a reason that had just stopped being true; it now lives in `host.rs` next to the `pending` arm it describes, where it is compiled only on the platforms that have that arm, and `supervisor.rs` asserts what it still owns — that the **real** host engine, not a `ScriptedEngine`, answers `pid()` and `health()` the way an idle slot needs — with neither test touching the disk on Linux or macOS;
- added 8 net tests (4 in `zapret/host.rs`, 1 in `zapret/supervisor.rs`, 3 in `zapret/capabilities.rs`, 1 in `recovery.rs`, minus the refusal test that moved into `host.rs`'s Windows-only arm) and re-verified the whole slice: `fmt --check` clean, `check --workspace --all-targets` clean apart from the two pre-existing `unused Result` warnings, `test --workspace --no-fail-fast` green on 21 targets with only the 2 documented pre-existing `neko-tui/traffic.rs` failures, `neko-runtime`'s lib target at **191 passing** (164 of them matching `zapret::`) and `neko-platform`'s 25 `zapret_daemon` tests green, the golden parity test green, `verify-static.py` back at its 79-pass baseline, and **no clippy findings in any file the slice touched** — the six `recovery.rs` findings and two `zapret/ctl.rs` findings it reports are pre-existing and were confirmed so by line rather than by absence;
- recorded the two handbook gaps Z4 found — `z4-install-timing` (the job cannot be installed before the first `start_nekotui`, and the document cannot be written into a root-owned directory, so §12.3's "once, before the first `start_nekotui`" and §11.4's `strategy_file()` are both unimplementable as written) and `recovery-mechanism` (the journal and its recovery contract are defined in process terms only, and the handbook has no place that says a plane may be recovered over its own protocol instead) — and added `docs/architecture/zapret-bootstrap-z4.md`, the Z4 audit trail: the three-clause exit criterion with what is met and what is not, the two slices, the three arms of `HostEngine`, where §9.5's warning belongs and why it is also set on the unavailable records, the recovery contract change with its measured upstream evidence, the four deliberate deferrals, and the numbers.

## Unreleased — iteration 11

- rebuilt the release packaging pipeline around a single platform-addressed layout: `xtask package` now stages a complete, directly runnable bundle into `dist/<platform>/` (`linux-amd64`, `linux-arm64`, `darwin-amd64`, `darwin-arm64`, `windows-amd64`) instead of `dist/nekotui-<version>-<target>`, so the staging directory, the published archive and the installers finally use one name; `PLATFORM_TARGETS` in `tools/xtask/src/main.rs` owns the table and `scripts/archive-release.py` mirrors it, with a new static-verifier check that fails the moment the two disagree, and the workspace version now travels only in `dist/version.txt`;
- added `just package` (host platform), `just package-macos` / `package-linux` / `package-windows` (host-OS-guarded aliases) and `just run-package`, all through a new `scripts/package.sh` plus `scripts/platform.sh` host detection; `package-target <triple>` stays the explicit cross-target entry point;
- added `just run-package`, the packaged counterpart of `just dev`: it launches `dist/<platform>/nekotui` against its own `target/package-home` and deliberately selects no backend, because `nekotui` already prefers a compatible running daemon and otherwise owns the runtime embedded, with the in-engine switch performing the transition; ADR-0018's stable launcher is recreated under `target/nekotui-package/bin/` so a service installed from a staged bundle never points into `dist/`, and on Windows an inherited `NEKOTUI_DAEMON_EXE` is cleared instead because the packaged daemon is already a sibling executable;
- added native Windows entry points `scripts/package.ps1` and `scripts/run-package.ps1` for hosts without the `sh` that the `just` recipes run under, and made the native platform matrix parse-check every PowerShell script on a Windows runner, since none of them can be executed on the maintainer machines;
- made the packaging path fail closed: `scripts/archive-release.py` refuses to archive a staging directory that is missing `nekotui`, `nekotuid`, `bin/sing-box`, `bin/xray` or the Windows helper, and a new `scripts/verify-release-bundle.py` validates the assembled bundle in the release workflow's assembly job (one top-level `nekotui-<platform>` directory per archive, the required members inside it, `version.txt` matching the workspace version, and a `checksums.txt` covering exactly the published assets with matching digests);
- fixed release artifacts carrying no provenance: the release workflow never set `NEKOTUI_GIT_COMMIT`, `NEKOTUI_BUILD_DATE_UTC` or `NEKOTUI_DISTRIBUTION`, which `crates/neko-domain/src/build_meta.rs` reads through `option_env!`, so every downloadable binary would have reported `git_commit: unknown` and `distribution: dev`; the workflow now sets the commit and distribution globally and stamps a per-job UTC build date before compiling;
- made the packaging smoke non-destructive and end-to-end: it stages the five fake bundles into a temporary directory instead of the repository `dist/` (which it used to delete on exit, destroying a real `just package` result), and it now installs the generated bundle through the generated installer from a local `file://` mirror, which is the only check that ties the archive name, the archive's inner directory and `install.sh`'s asset resolution together;
- fixed `scripts/test-install-sh.sh` being Linux-only: it hardcoded `linux-amd64` while `install.sh` derives the asset name from `uname`, so the installer smoke failed on every macOS developer machine with a `curl` 404 instead of testing anything; it now builds its mirror for the host platform and simulates the platform's own service definition (systemd unit on Linux, LaunchAgent plist on macOS);
- fixed `scripts/verify-static.py` crashing with `NameError: name 'app' is not defined` and therefore verifying nothing at all: the mojibake-repair check referenced a variable that never existed, so `just static-check`, the manual CI workflow and the release preflight all aborted before running their checks; the check now reads the warning code from the control plane where it is actually emitted, and the verifier reports 81 passing checks instead of a traceback;
- added ADR-0025 recording the platform-addressed bundle layout, the packaged run path contract, the Windows entry points and the decision that the daemon/embedded choice stays in the application rather than in an external recipe.

- restored a manual-only GitHub Actions surface with primary CI, five-platform native verification, extended upstream/performance/package checks, and an opt-in draft release workflow; all external Actions are full-SHA pinned and no push/PR/tag/schedule trigger is enabled yet;
- completed the `G` group-manager workflow so create, switch, edit, transactional reorder, delete confirmation and reload remain inside the manager with inline API errors and revision-aware persistence;
- implemented lossless sing-box Shadowsocks SIP003 mapping for the runtime-supported `obfs-local` and `v2ray-plugin` plugins, including deterministic Clash `plugin-opts` conversion; unknown plugins and plugin/cipher backend conflicts remain fail-closed instead of being routed heuristically to Xray;
- added the connection-gated Primary/All traffic graph in the upper-right of the log pane with the exact `Off -> Primary -> All -> Off` cycle, narrow-terminal rate fallback, independent bounded histories and no log-geometry reflow; the follow-up aligns it with the Go reference at one history sample per second while retaining the handbook's 600-sample history bound, visible-window peak labels and a `*only primary` note while AUX is active;
- introduced traffic-specific UI invalidation/coalescing with a 100 ms graph frame floor, then tightened the source path so controller accounting can remain at 250 ms while graph events are emitted only once per second; Primary rates use the primary controller only, All adds the independently sampled AUX controller, and stale AUX recovery cannot create a cumulative catch-up spike;
- hardened the iteration-11 graph follow-up around committed samples: published one-second buckets are immutable, visible `↑`/`↓` values are peaks from the exact braille window, partial AUX recovery cannot be annualized into a false spike, and the four-row overlay now shows the connected endpoint plus `[CC, City]` and a compact `(group)` label without per-frame catalog work;
- extended the supplemental static verifier with full-SHA workflow checks and iteration-11 group/graph/SIP003 architecture invariants;
- fixed full configuration restore rejecting exports written by the legacy Go NekoTUI and by pre-iteration-10 Rust builds: `parse_restore` now distinguishes a JSON syntax error, an unsupported schema and the legacy portable shape, and a new adapter converts `"app": "nekotui"` documents (flat groups with `subscription_url`/inline servers, `clash_api_port` settings, name-referenced profile selections, no stable identities) into the same `AppConfig` + `ConfigRestorePlan` the versioned path produces, reusing the compatibility importer's legacy server mapper, synthesizing UUIDv7 identities, collapsing `(group_id, dedupe_key)` collisions, guaranteeing exactly one active profile and reporting skipped servers, unmapped transports and the unresolvable legacy `selected_server_key` as event-log notes; a real 20-group/1135-server legacy export now restores as 1091 servers, 19 subscriptions, 3 profiles and 4 rules instead of failing as "not valid NekoTUI JSON v1", and ADR-0021 records the boundary that keeps `ConfigBackupV1` strict;
- fixed subscription sources being refused outright on a real 2.7 MiB/9,949-entry aggregator dump: the control-character allowance now scales with document size (`chars / 4096`, floor 32) instead of a hard cap of 32, so a valid UTF-8 document carrying 76 damaged characters is no longer reported as binary, and an overlong line is fatal only when overlong lines are a minority so a wrapped single-line payload is accepted while a genuine runaway line still fails; both gates keep their dense-binary and mixed-document regressions;
- added a repair pass for the aggregator artifacts found in that dump, each emitting a stable warning code so no repair changes a server silently: `&amp;`/`&#38;`/`&#x26;` are decoded before query parsing (recovering `pbk=` on 105 lines that were reported as "Reality public key is missing"), a transport kind is read as a bare `[A-Za-z0-9_-]` token so provider channel tags glued onto it (`type=tcp%231%E2%9B%91%EF%B8%8F@channel`, `type=tcp@channel`, `type=tcp,`, a double-decoded `tcp\u{ac}e=…`, and the same shape inside VMess `net`) resolve to the real transport, and a `ss://`/`vmess://` link carrying a UUID credential plus an Xray-style query is reparsed as VLESS under a deliberately narrow condition that leaves genuine Shadowsocks and VMess links untouched; Shadowsocks credentials are percent-decoded before base64 decoding so `%3D` padding works, and a port is read as its leading digit run so a separator left behind by a lost query delimiter no longer discards the endpoint;
- kept the deliberately unrecoverable classes rejected rather than guessed: a credential that is not a UUID is reported with an actionable message instead of being given a placeholder identity; on the reference dump rejections fall from 271 to 220 of 9,949 entries, while the valid count settles at 8,235 because the repairs unify mangled variants with their clean copies; `fixtures/import/aggregator-artifacts` reproduces every shape with synthetic hosts, UUIDs and passwords and ADR-0022 records the decisions (its `xhttp` decision was later reversed by ADR-0023, which added XHTTP as a typed canonical transport rendered by the auxiliary Xray backend);
- added XHTTP as a typed canonical transport following ADR-0015 decision 10: `Transport::Xhttp { path, host, mode }` with a kebab-case `XhttpMode` carrying Xray's exact wire spellings, `splithttp`/`split_http`/`split-http` normalized to the same variant, a shared `transport_requires_xray` predicate that routes VLESS/VMess/Trojan nodes carrying it to the auxiliary Xray sidecar, dedupe/export/round-trip participation, an `xhttpSettings` rendering in the Xray config and a fail-closed error in the sing-box compiler instead of a silent fall-through to raw TCP; on a real 1,000-entry subscription this recovered 51 VLESS nodes (81% of that file's rejections), and a `vmess://<base64>#<name>` link no longer fails as invalid base64 because the fragment is split off before decoding (ADR-0023);
- fixed a real 1.32 MB/4,784-entry subscription being refused as "import source looks binary or uses an unsupported text encoding": the file is valid UTF-8, but a provider had piped it through a single-byte decoder, so every byte of each multi-byte UTF-8 sequence survived as a `U+00xx` character — 2,366 C1 controls in 597 runs, all inside URI fragments, with `ð`+`U+009F`+`U+0087`+`·` reassembling to the exact bytes of `🇷🇺`; a new `repair_latin1_mojibake` pass restores such a run only when it contains a C1 control (which cannot occur in legitimate text, so its presence proves the mis-decode), its bytes re-validate as UTF-8 and the result introduces no new control, which is why the innocent latin-1 pair `é©` — whose bytes happen to spell `U+0269` — is left alone, and every restore is reported through `repaired_mojibake` plus a `repair_latin1_mojibake` warning on both the file and subscription-fetch paths;
- removed the absolute `chars / 4096` cap from the control gate so the relative bound is the only limit: a document at the 0.5% ceiling is still 199/200 clean text, while the cap (322 on that file against 2,366 damaged characters) refused a source the relative bound already passed with a factor of 2.8 to spare; dense binary is still refused because a buffer of repeated `0x01` is 100% controls, and the `rejects_dense_binary_controls` regression plus a new all-C1 case keep that fail-closed; the same file now imports 4,697 of 4,784 entries with 4,509 servers on sing-box and 188 on the auxiliary Xray backend;
- named the third-party redaction behind the largest remaining rejection class: 67 entries carried Cloudflare's email-protection placeholder `[email protected]` in place of the whole `credential@address` pair and were reported as "invalid IPv6 address", which describes the stray `[` rather than the cause, so a check that runs only after URL parsing has already failed now reports that the link no longer names a server; the entries stay rejected because a signature match is not sound — 87 healthy lines shared the exact port/transport/path/host/sni tuple of a single placeholder line while naming 87 different servers, so the tuple identifies a provider profile and not a node; the remaining 14 provider account tokens and 6 Reality links with no public key are likewise unrecoverable, and `fixtures/import/latin1-mojibake` reproduces the whole shape end to end with synthetic credentials while ADR-0024 records the decisions.
- fixed packaged runs losing everything the user keeps: `just run-package` no longer points the application at `target/package-home`, so the catalog, configuration, servers and logs live in the platform's own application directories (`~/Library/Application Support/NekoTUI` and `~/Library/Logs/NekoTUI` on macOS, the `$XDG_CONFIG_HOME`/`$XDG_DATA_HOME`/`$XDG_STATE_HOME` triple on Linux, `%APPDATA%\NekoTUI` and `%LOCALAPPDATA%\NekoTUI` on Windows) exactly like an installed release and survive `rm -rf target` and `just clean`; the shell and PowerShell entry points now clear `NEKOTUI_HOME` instead of setting it, and ADR-0026 supersedes the packaged half of ADR-0025 decision 4 (`just dev` deliberately keeps its disposable `target/dev-home` sandbox);
- removed the packaged daemon launcher and its `target/nekotui-package/bin/nekotuid` entrypoint, which broke a service installed from a staged bundle as soon as the build tree was removed and which nothing regenerated: the bundle's own `nekotuid` is a sibling of `nekotui`, finds the bundled sing-box and Xray through the existing sibling/`bin` resolution and resolves the same platform directories on its own, so `scripts/run-package.sh` now clears an inherited `NEKOTUI_DAEMON_EXE` exactly as the Windows script already did; ADR-0018's launcher keeps its purpose on the `just dev` path, where `target/debug/nekotuid` genuinely cannot find `target/nekotui-tools/bin/*`;
- fixed `config filesystem operation failed / No such file or directory (os error 2)` when exporting a JSON backup from a process whose configuration directory had been deleted underneath it: `AppConfig::store` now creates its own directory (and re-applies the owner-only mode on Unix) instead of assuming that `AppPaths::ensure` ran in the same instant, which is exactly the case for `export_json_v1` re-reading the settings long after startup; the duplicated private-directory helper is now shared as `neko_platform::paths::set_private_dir`, and two regressions cover storing into and re-creating a removed configuration directory;
- unified the header's right-side runtime controls into one `Thing: [state]` shape — `Service: [installed]` / `Service: [not installed]` and the newly bracketed `Engine: [temporary]` / `Engine: [background]` — and replaced their fixed per-button palette with the current header mode accent: bright red while TUN owns the runtime, blue while the system proxy does, green while plain SOCKS does, and white-for-active/gray-for-inactive on the neutral gray header, so the whole title row reads as one state instead of mixing a mode surface with permanent green status labels.

## Unreleased — iteration 10

- fixed the native follow-up reported in `it10_test.md`: the server-details formatter is crate-private and BOM-less short UTF-16 BE/LE is detected before the byte-valid UTF-8 fast path, addressing the two importer regressions without weakening dense-binary rejection;
- made the selected-server details body an explicit aligned two-column `label │ value` view so labels and values each share a stable left edge;
- made footer flash severity semantic (neutral muted gray, success green, error red), made completed latency/speed events retain `tested/total` plus light/full counts, and changed the idle runtime-version segment to muted gray with both sing-box and Xray versions;
- implemented the first deterministic Xray runtime slice from ADR-0015: persisted `RequiredBackend`, `x` protocol badges such as `VLESSx`/`SSx`, configured/bundled/dev Xray resolution, prevalidated owner-only sidecar config, bounded loopback-SOCKS lifecycle, tester/Primary parity, and fail-closed Xray-backed AUX; ordinary nodes remain on sing-box and arbitrary sing-box failures never select Xray;
- aligned the represented classifier subset with the Go reference: legacy VLESS vision-udp443, selected Xray-only Shadowsocks methods and represented Xray-only TLS fingerprints can select Xray, while plain HY2 remains native sing-box until typed FinalMask/XHTTP/mKCP semantics are preserved instead of guessed;
- expanded selected-server `e`/`v` details to protocol/runtime/test/traffic/source/raw-URI fields with in-modal canonical-URI copy, raw-URI edit and delete actions;
- added versioned full configuration JSON backup/restore preserving stable groups/subscriptions/server IDs/profiles/rules/settings while excluding runtime observation/journals/tokens, with owner-only file export, copied-path import, destructive confirmation and stopped-runtime enforcement;
- removed duplicated group/profile/system/TUN actions from the server toolbar, changed service state labels to `Service: [installed]` / `Service: [not installed]`, and made the group-bar hint collapse preserve essential state/actions at narrower widths;
- restored the Go reference GeoIP provider priority (Cloudflare, ip-api.com, ipapi.co, ipwho.is) under a shared three-second budget instead of racing public providers, preserving country-only fallback while preferring a later city-bearing answer;
- reworked import detection around allocation-light early scheme/structured checks with bounded JSON/YAML/Base64/mixed recovery, including malformed structured-config fallback and complete leading-URI line preservation for field configs whose display fragments contain spaces;
- added ADR-0019 for full-backup replacement semantics, stable identity preservation, SQLite transaction scope and the explicit filesystem/SQLite compensating rollback boundary.

## Unreleased — iteration 9

- split persistent service installation from active backend selection in the TUI: Service manages installed/autostart state while Engine explicitly switches Temporary/Background through a disconnect/reconnect confirmation boundary;
- upgraded the footer into a 10-second event surface with idle hotkey/core-version fallback and non-expiring structured latency/speed progress while tests are active;
- added the disabled-by-default `full-parallel-tests` scheduler feature, preserving the existing 32/3 limits while optionally removing chunk-tail idle time;
- made development service control self-contained: `just run`/`just dev` incrementally build `nekotuid`, and Linux/macOS dev launches register a daemon wrapper that preserves the same isolated dev home and pinned sing-box path across service-manager startup;
- added a stable explicit daemon entrypoint for service registration, refreshed existing Unix service definitions through the version-following installer launcher, and strengthened `curl | sh`/archive packaging smoke coverage so released users receive a prebuilt daemon rather than needing Rust/Cargo;
- fixed release-installer repository placeholder validation so baking `@REPOSITORY@` no longer also rewrites the sentinel into an always-invalid repository check;
- fixed short BOM-less UTF-16 BE/LE detection exposed by native iteration-9 tests by replacing integer-divided zero-lane thresholds with direct ratio comparisons.

## Unreleased — iteration 8

- made the current speed test authoritative over older latency evidence: a failed quick+strict speed session now persists `Unavailable` even if the row was previously blue, while a real bounded quick-download proof is blue `Reachable` and full throughput success is green `Available`;
- added Go/Throne-aligned GeoIP collection during speed testing through the same disposable local proxy, with concurrent provider fallback and non-destructive persistence: successful country/city refreshes are shown as `name [CC, City]`, while failed speed/latency/Geo probes never erase previously known GeoIP;
- fixed the iteration-8 sing-box legacy macOS manifest key: TOML keys containing `10.13` are now quoted so serde sees one flat target entry; added schema-level upstream-manifest verification and an xtask regression that deserializes both sing-box and Xray manifests, preventing the `missing field url` bootstrap regression;
- fixed local sing-box bootstrap on Intel macOS 10.15/11 by selecting the upstream legacy macOS 10.13 compatibility asset; cache stamps now include the concrete upstream asset and failed version checks report process status/stdout/stderr instead of a generic error;
- hardened the existing `Reachable` status contract with domain/store regressions and exact DB round-trip coverage; destructive `u` cleanup now removes only strict `unavailable` rows and preserves blue reachable/transient-error evidence;
- fixed macOS TUN generation to leave `interface_name`/stack unset so sing-box allocates a valid `utun*` device, matching the Go and Throne references instead of forcing invalid `nekotui0`;
- added pinned Xray 26.3.27 bootstrap/release fetching beside sing-box, target-specific verified asset selection, package inclusion, third-party notices and advisory upstream checks while leaving runtime backend selection gated by ADR-0015;
- made all GitHub workflows manual-only for the pre-stable phase and expanded the release workflow into a five-target native build/package/archive/metadata pipeline with SHA-pinned Actions, pinned `cargo-deny 0.20.2`, network-free packaging smoke, and no automatic publication;
- added versioned GitHub release installers for Unix and Windows, archive/checksum metadata generation, a network-free Unix installer smoke, and release documentation;
- changed `just dev` to be a direct run recipe and added `just xray`, `just upstreams`, `just upstream-check` and `just xray-check`;
- moved file diagnostics into shared bounded non-blocking platform logging with 10 MiB rotation, five-file retention, full/lite separation, reduced sing-box chatter, queue/write-error counters, and a private import-pipeline stream with encoding/count/timing events; removed the stale unused `tracing-appender` workspace dependency that was absent from the committed lockfile;
- strengthened static verification for the status cleanup, macOS TUN shape, manual workflow policy, Xray packaging, installer and logging invariants.

## Unreleased — iteration 7

- completed group-manager editing for name, manual/subscription kind and subscription URL while preserving revision checks, reorder/switch/delete behavior and refreshing subscription state in both embedded/remote TUI flows;
- made lowercase latency/speed tests start at the current cursor and continue downward in the active sort order, while uppercase all-group tests retain full-scope behavior;
- exposed test operation scope in snapshots so the exact active `l`/`L`/`s`/`S` button can be highlighted and pressing that same action again cancels only that scope;
- added two confidence tiers for server tests: a permissive HTTP/download discovery tier persists as blue `reachable`, while the existing stricter HTTPS/full-throughput tier persists as green `available`;
- added bounded UTF-8 BOM, UTF-16 LE/BE (including BOM-less heuristic), Windows-1251/1252 decoding and sparse-control repair for large textual file/subscription inputs that were previously rejected as non-UTF-8/binary;
- fixed generated TUN paths for relative application/XDG roots, restored stable per-user temporary runtime identity, and reworked Linux one-time TUN authorization around a private TUN-only sing-box copy with file capabilities, keeping Primary/AUX on the original unprivileged executable; macOS sudo authorization is retained for the controller session across TUN restarts;
- completed an Xray fallback spike and ADR: Xray remains a deterministic indirect sidecar only for canonical semantics that cannot be represented losslessly by sing-box; runtime-error-based generic fallback is explicitly rejected until the domain/import migration is implemented;
- removed per-row UUID string allocation from original-order projection/test ordering and expanded static/unit regression coverage for the iteration-7 behavior.

## Unreleased — iteration 6

- aligned latency/speed hotkeys with the Go reference: `l`/`s` test the current group and `L`/`S` test all groups; the TUI no longer routes lowercase speed testing through the selected server;
- made URL and file imports carry source provenance into an atomic subscription-backed group, reuse the same normalized name+source identity on re-import, refresh file-backed subscriptions locally, and preserve Finder-copied files as `file://` URLs on macOS;
- made source re-import update the imported server shape for an existing dedupe key while preserving stable identity and observed latency/speed/traffic/geo state, without deleting source rows that are absent from a one-off re-import;
- normalized terminal-unstable names like the Go UI: country flags become `[CC]`, unstable emoji/pictographs and RTL/bidi runs are removed, with the same guard applied at render time for rows stored by older builds;
- split test-result styling from row styling so available latency/speed values render green while unavailable results remain muted gray;
- added bounded sing-box Clash `/connections` process attribution for Primary/TUN/AUX, including process/path fallback, target/chain/rule projection, TUN bridge de-duplication, and a once-per-flow semantic `conn:` event;
- reused the existing AUX traffic snapshot for AUX process attribution instead of adding a second high-frequency `/connections` request, and recorded the bounded background-observer exception in ADR-0013;
- extended static regression checks for group/all testing, source-backed import groups, source re-import, Finder clipboard files, stable-width names, result palette and process attribution.

## Unreleased — iteration 5

- stopped interactive tracing from writing over Ratatui's alternate screen; normal TUI tracing now goes to the platform log directory while sing-box stdout/stderr is bridged into the bounded public event log;
- rebuilt the event-log presentation around one event per visual row, Go-style severity markers/timestamps, paused unseen-line counts and robust ANSI/runtime-prefix sanitization;
- made runtime connection markers, quit guards, graph activation, system-proxy eligibility and header state require both Applied state and an Observed `ready=true` runtime plane; persisted selection remains a separate `+` marker;
- made system-proxy status re-observe the native OS state against the exact journaled applied snapshot before reporting it active, and tightened recovery to require an observed-ready Primary;
- aligned the full server-header surface with the Go reference: idle gray, SOCKS green, system-proxy blue and TUN red, with TUN > system proxy > SOCKS > idle priority;
- changed embedded startup recovery so stale remembered Desired runtime is not silently reconnected after crash cleanup; daemon mode retains continuity recovery. ADR-0012 records the policy;
- fixed EventHub log sequence allocation to happen inside the single event owner, restored the handbook 5000-line public ring, and added runtime-log lag diagnostics;
- added regression/static checks for observed runtime truth, terminal-safe tracing, header palette state and public runtime logging.

## Unreleased — iteration 4

- fixed generated sing-box 1.12+/1.13 configs to use explicit `domain_resolver` / `route.default_domain_resolver` across disposable tests, Primary, AUX and TUN, and aligned Primary DNS roles with the Go reference so proxied DNS goes through the Primary outbound;
- extended compatibility mapping with runtime-only compact UUID canonicalization, Xray TCP HTTP-header mapping, VLESS packet-encoding parity, malformed hierarchical credential repair, strict uTLS/Reality/Hysteria2/SOCKS validation and additional stable repair diagnostics;
- fixed bounded nested-Base64 recursion so the existing `nested-base64` compatibility fixture reaches its inner URI instead of being rejected after the first decode;
- made latency-test failures retain bounded redacted stdout/stderr from the disposable sing-box and report individual probe target errors, making config/start/probe failures distinguishable instead of collapsing to `unavailable`;
- added cyclic server-list and event-log navigation, correct per-pane page sizes, `Home`/`End` log semantics and paused-log viewport stability while new events arrive;
- removed the reported dead `neko-control::app::io_error` helper and expanded regression tests/static architecture checks for the resolver, mapper, nested-import and navigation fixes;
- fixed the iteration-4 native Ratatui compile regression where `Terminal::size()` returns `Size` but navigation geometry requires `Rect`; the call now uses Ratatui's `Size -> Rect` conversion before `navigation_rows`.

## Unreleased — iteration 3

- added disposable per-server sing-box test processes so latency and speed checks exercise the actual imported protocol without changing the selected Primary/TUN/AUX runtime;
- added bounded all-groups latency/speed operations with cancellation, same-scope `test_busy` protection, and 32/3 concurrency limits;
- added a 500 ms runtime child-health poll; unexpected Primary exit now marks the runtime failed, tears down TUN/AUX dependents and allows owned system-proxy state to be restored;
- made system-proxy enable transactional and added administrator-authorized macOS `networksetup` writes while refusing states that cannot be restored exactly;
- aligned the wide TUI split and decorative timing with the Go reference: half server/half log content, slow star-cohort changes and a periodic upper-right meteor under the 12 FPS handbook cap;
- updated generated sing-box routing for 1.13 ICMP matching and fail closed on enabled legacy GeoIP/Geosite rules pending the ADR-0011 rule-set migration;
- bounded `sing-box check`, strengthened config-error redaction, and restored the five handbook workflow skeletons.

## Unreleased — iteration 2

- fixed the Tokio runtime-event bridge so a `watch::Ref` is not held across an async send, restoring `Send` safety for `tokio::spawn`;
- fixed mixed-text VLESS extraction where the `ss://` suffix inside `vless://` was incorrectly treated as a second URI;
- restored explicit TLS/Reality repair warnings while keeping safe default-port inference for malformed legacy inputs;
- hardened terminal text normalization to remove CSI/OSC/string escape sequences and bidi controls instead of leaking escape payload text;
- reused the shared Base64 container decoder, surfaced WireGuard URIs as explicitly unsupported, and removed the reported dead-code warnings;
- restored handbook CI workflow skeletons and made developer/run/xtask recipes consistently use the committed lockfile with `--locked`;
- fixed the iteration-2 native follow-up compile error in `finish_draft`: `canonical_uri` already returns `Option<String>`, so the invalid `Option::ok()` call was removed;
- removed the now-unused `parse_vmess_object` import that was surfaced by the same native build;
- set the workspace/clippy MSRV to Rust 1.98.0 for the current Homebrew baseline while keeping the preferred rustup/CI toolchain at 1.98.1.

## 0.1.1 — bootstrap iteration 1.1

- expanded compatibility importer and repair/mapping pipeline;
- completed selected-only sing-box compiler for Primary/AUX/TUN profile routing;
- wired TUN/system-proxy/runtime actions through embedded and daemon clients;
- expanded SQLite actor operations for reorder/dedupe/drop-unavailable/profile rules/telemetry;
- rebuilt Ratatui interaction layer around declarative hotkeys, modal states, visible-row virtualization and braille traffic history;
- hardened daemon/embedded ownership and bootstrap recovery flow;
- added deterministic parser/store/TUI fixtures and iteration report.

## 0.1.0 — bootstrap iteration 1

Initial architecture bootstrap and vertical proof of concept.

# ADR-0029: The macOS raw tier owns its launchd jobs, its socket and its anchor, and hands the daemon absolute paths

Status: Accepted
Date: 2026-09-26

## Context

Zapret Handbook §4 schedules Bootstrap **Z4** — the macOS raw tier — after Z3. §12.3 fixes the shape:
`zapretd` is a **system LaunchDaemon**, not a sidecar, so it is not managed by `service.rs` (that file is
about the user-level `LaunchAgent` for `nekotuid`, a different privilege class). §12.3 also fixes the
constants:

| what | value |
|---|---|
| data dir | `/Library/Application Support/NekoTUI-Zapret` |
| control socket | `/var/run/nekotui-zapretd.sock` |
| plist | `/Library/LaunchDaemons/dev.nekotui.zapretd.plist` |
| label | `dev.nekotui.zapretd` |
| pf anchor | `nekotui-zapret` |

§11.4 then describes what `engines::zapretd`'s `start` is: *"write the TOML file to disk (path:
`ZapretSystemPaths::strategy_file()`, §12.3) + send `use <path>` over the ctl socket"*. §11.5 describes the
ctl client, and adds a version check against *"the pin from `upstream/zapret-macos.toml`"*. §9.5 describes
foreign-install detection. §12.3 says `install()` *"generates a plist with its own Label/Program/Arguments
(`--data <data_dir> --socket <socket_path> --anchor <anchor>`), following the exact command from
upstream's `packaging/README.md`, but with our paths"*, and that this runs through a new
`elevation::zapret_engine_install_command()`.

Four things in that text do not survive contact with the pinned upstream (`naladwepo/zapret-for-mac`
v0.2.0, fetched by ADR-0028). Each is a blocker for Z4, so this ADR records the measurement and the
decision, the same way ADR-0028 did for Z3.

### 1. The daemon's data directory is root-owned and cannot be written by us

`cmd/zapretd/install.go:83-89` creates the data directory and its `strategies/`, `lists/` and `fakes/`
subdirectories with `os.MkdirAll(dir, 0o755)` **while running as root**, and `state/` with `0o700`. An
unprivileged `nekotui` process therefore cannot write `strategy_file()` — the handbook's `start()` cannot
do what §11.4 says it does. Making it work by elevating every activation would contradict §12.3's own
"одноразовая, не «на каждый TUN-старт»" requirement for the install path, and would prompt for a password
on every strategy switch.

### 2. The daemon's loader accepts absolute paths, which is the way out

Measured in the same pinned tag:

* `internal/strategy/load.go:578-585` — `resolveList`: *"An absolute name is used as given, mirroring
  `lists.Set`."*
* `internal/strategy/parse.go:488-491` — `LoadFake`: a name that `filepath.IsAbs` is read as given, and
  only a relative name is joined to the fakes directory.

So a strategy document whose list and fake references are **absolute** loads correctly no matter where the
daemon's data directory is, and no privileged write is needed to put it there.

### 3. Upstream's `install-daemon` cannot be delegated to: it hard-codes its own guard job

`zapretd install-daemon` is the route upstream's `packaging/README.md` recommends, and it does more than we
would (it lints the plist with `plutil`, creates the data directories, bootstraps the service). But
`cmd/zapretd/install.go:181-207` (`installGuard`) ignores the `--label` and `--plist` flags entirely:

```go
args := []string{"guard", "--data", o.dataDir}          // no --label, no --plist
...
if err := launchd.WritePlist(launchd.GuardPlistPath, g); err != nil {
```

and `internal/launchd/launchd.go:143-146` fixes both to upstream's own:

```go
const GuardLabel     = DefaultLabel + ".guard"                              // io.zapretmac.zapretd.guard
const GuardPlistPath = "/Library/LaunchDaemons/" + GuardLabel + ".plist"
```

`runUninstall` (`install.go:344-355`) is worse: it unconditionally boots out `launchd.GuardLabel` and
removes `launchd.GuardPlistPath`, again ignoring `--label`/`--plist`.

The guard job is not optional decoration. It is the thing that flushes the pf anchor when no daemon owns
it, and its own comment explains why: the steering rule is `pass out quick route-to (utunN peer) … no
state`, the utun dies with the daemon, the rules do not, and `pf_route()` drops a packet whose `route-to`
interface is gone — so a `kill -9` black-holes every outbound connection in the strategy's port window
until something flushes the anchor.

Consequence: if we delegated install to `zapretd install-daemon`, our installation would **write
upstream's guard plist**; and if we delegated uninstall, we would **boot out and delete a foreign
installation's guard**. Both violate §1 п.7 (our label/socket/anchor are isolated) and §9.5 (a foreign
install must be detected, never adopted and never disturbed).

### 4. §11.5's version check names a file that does not exist, and checks the wrong thing

§11.5 says to compare the daemon's version with *"the pin from `upstream/zapret-macos.toml`"*. The pinned
file is `upstream/zapret-for-mac.toml` (ADR-0028), and the pin is a *release tag*, not the version string
a running daemon reports. More importantly, comparing a version string cannot detect the failure the
check exists for. Upstream's own comment on the field says what can: `VersionData.Binary` is *"the daemon
executable path, so `zaprctl version` can tell a stale `/usr/local/libexec` copy from the one just
built"*.

## Decision

**1. We install and remove both launchd jobs ourselves.** `neko-platform::zapret_daemon` renders the
daemon plist and the guard plist with **our** label, and drives `/bin/launchctl bootstrap system <plist>`
and `/bin/launchctl bootout system/<label>`. `zapretd install-daemon` and `zapretd uninstall-daemon` are
never invoked.

What we do not delegate, we must do: create the data directories, render the plists, and lint them. The
rendering is deterministic XML and is checked against `/usr/bin/plutil -lint` in a test, which is the same
gate upstream applies before writing its own plist. The daemon binary itself stays upstream's, pinned by
ADR-0028 — we are not forking the daemon, only owning the two job definitions that decide what runs, under
what label, against which socket and anchor.

**2. The strategy document is staged into our own run directory and handed over by absolute path.** The
daemon's `--data` stays the handbook's root-owned `/Library/Application Support/NekoTUI-Zapret`, so
`state/` stays root-`0700` and cannot be replaced by an unprivileged user. `engines::zapretd::start`
stages the strategy's assets into the run directory (the same flat layout `nfqws` uses, because absolute
paths make subdirectories unnecessary), rebases the compiled document's list and fake references onto
absolute paths under that directory, writes `active-strategy.toml` there, and sends
`{"cmd":"use","args":{"name":"<absolute path>"}}`.

This deviates from §11.4's literal `ZapretSystemPaths::strategy_file()`, which cannot be written by the
process the handbook tells to write it. `ZapretSystemPaths` therefore does **not** expose a
`strategy_file()`; the staged path is a property of the run directory, and the daemon's own memory of the
last strategy (`<data>/state/active-strategy`) stays the daemon's business.

**3. The version check compares the running daemon's reported binary with the binary we resolved.**
`start` and `health` read `Binary` from the daemon's `version`/`status` payload and compare it with the
path `ZapretEngineResolver` resolved. A mismatch is `ZapretEngineHealth::Degraded` with a message naming
both paths, which is what §11.5 asks for — an explicit message instead of silently speaking a protocol
that may not match — but it detects a *stale or swapped binary*, which a version-string comparison cannot.

**4. The guard job is installed for our anchor, from our label.** Both plists are ours:
`dev.nekotui.zapretd` and `dev.nekotui.zapretd.guard`, the second running
`zapretd guard --data <data> --anchor nekotui-zapret` every 5 seconds, which is upstream's own interval
and its own reason.

## Consequences

**Gained.** Our installation is genuinely isolated: a pre-existing `zapret-for-mac` install keeps its own
label, socket, anchor and guard job untouched, which is what §9.5 promises and what delegating to
upstream's CLI would have broken in both directions. Nothing in the install path asks for a password more
than once. And the part that decides what runs as root — the plist — is ours to read, test and diff,
rather than a side effect of someone else's CLI.

**Paid.** We re-implement about 150 lines of plist rendering and four shell-outs that upstream already
had, and we take on the risk of rendering a plist launchd refuses. That risk is bounded by the `plutil
-lint` test and by rendering the same key set upstream does. We also do not get upstream's data-directory
creation, so our install does it — three `mkdir`s, which is cheaper than the alternative. Finally, a
strategy document we hand the daemon is *not* byte-identical to the published corpus, because its asset
references are absolute; the golden-parity contract in Z2 is preserved by leaving `to_toml` alone and
adding a separate rebasing step, so the parity test still compares bare-name documents.

**Not decided here.** Whether the daemon is installed during setup or on the first `Enable` (§4's Z4
open question) — this ADR only fixes that installation is a one-time operation, separate from `start()`.
`nekotui doctor --repair` (§16.5, Z6) is the natural home for the repair path. The proxy tier (§11.6) is
untouched. `zaprctl` is fetched by ADR-0028 but is deliberately **not** used as a runtime dependency: the
ctl protocol is implemented directly in `neko-runtime::zapret::ctl`, because a control client that shells
out to a third-party CLI cannot be tested without that CLI and cannot report a typed error.

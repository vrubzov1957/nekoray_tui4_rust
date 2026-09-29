set shell := ["sh", "-cu"]

# On Windows the recipes below run through `sh` too (Git Bash / MSYS), which `just dev` already
# requires because the run path is `scripts/run-dev.sh`. Hosts without `sh` can use the native
# PowerShell entry points for the two packaging operations instead:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
#   powershell -NoProfile -File scripts\run-package.ps1

_default:
    @just --list

setup:
    rustc --version
    cargo --version
    just upstreams
    cargo check --workspace --all-targets --locked
    @echo "hint: the zapret raw tier is optional and not fetched above; run 'just zapret-dev-setup' when you need it"

build:
    cargo build --workspace --locked

build-release:
    cargo build --workspace --release --locked

sing-box:
    cargo run -p xtask --locked -- sing-box

xray:
    cargo run -p xtask --locked -- xray

upstreams: sing-box xray

# ── The raw tier: one environment axis, named in every recipe ───────────────────────────────────
#
# Every environment-scoped recipe below names its environment as its second segment. `zapret-dev-*`
# acts on the developer's disposable sandbox — `target/dev-home` plus the engine overrides in
# `zapret_env` — and `zapret-pkg-*` acts on the staged release bundle `dist/<platform>` through
# `scripts/run-package.sh`, which clears those overrides so the engine resolves from `<bundle>/bin/`
# and the state lives in the platform's own application directory, exactly as an installed release.
# `zapret-ctr-*` is the third: the **container exit**, whose state is `target/zapret-ctr`, whose
# catalog is `target/ctr-home` and whose engines are the carrier's Linux builds in
# `target/nekotui-ctr`. See the block above that family for why the three share nothing.
#
# The axis is in the NAME rather than in a trailing suffix, so `just --list | grep zapret-dev` and
# `grep zapret-pkg` each print a complete surface and a reader never has to guess which environment a
# recipe touches (ADR-0038). The `test-*` family, `zapret-check` and `zapret-ref-check` are
# repository-level rather than environment-scoped and stay unprefixed, as does `run-package`, which
# runs the bundle but prepares nothing inside it.
#
# The three layers of the raw tier are opt-in and independent of the VPN, and each is separated for a
# different reason: the engine BYTES are fetched rather than bundled because they are not ours to
# redistribute (ADR-0031); the macOS SYSTEM INTEGRATION is installed lazily by the first `Enable`
# rather than by an installer, because upstream's daemon loads its strategy before it binds the
# control socket and a job installed earlier could not come up (ADR-0031 decision 3); and the
# RUNTIME starts only when the user asks for it with `z`. A VPN-only user therefore gets no engine
# byte, no rule, no job and no privilege prompt.

# Fetch the raw-tier zapret engine for this host into `target/nekotui-tools/bin`. Deliberately not
# part of `upstreams`: it is an ~8 MB download that only the zapret track needs, and an install
# without it stays fully functional because the capability probe reports the engine as absent rather
# than as an error. This is the bytes-only primitive; `zapret-dev-setup` is the entry point.
zapret-dev-engines:
    cargo run -p xtask --locked -- zapret-engine

# The Linux engine: statically linked `nfqws`, fetched from the pinned bol-van release.
zapret-dev-engines-linux:
    cargo run -p xtask --locked -- zapret-engine --target x86_64-unknown-linux-gnu

# The Windows engine: `winws.exe` plus the WinDivert driver/DLL and `cygwin1.dll`.
zapret-dev-engines-windows:
    cargo run -p xtask --locked -- zapret-engine --target x86_64-pc-windows-msvc

# The macOS engine: the `zapretd` PFLOG/BPF daemon and its `zaprctl` control client.
zapret-dev-engines-macos:
    cargo run -p xtask --locked -- zapret-engine --target aarch64-apple-darwin

# Every engine variable this host could need, pointing at what `zapret-dev-engines` fetched.
#
# All three are set on purpose and it is not a mistake: the resolver answers a kind that belongs to
# another platform *before* it reads the environment (`capabilities::resolve` returns early for a
# foreign kind), so exactly one of these is ever consulted and the other two are inert. That is what
# lets one recipe be correct on all three platforms without branching on `uname`.
zapret_env := "NEKOTUI_ZAPRET_NFQWS=target/nekotui-tools/bin/nfqws NEKOTUI_ZAPRET_WINWS=target/nekotui-tools/bin/winws.exe NEKOTUI_ZAPRET_ZAPRETD=target/nekotui-tools/bin/zapretd"

# The proxy binaries, which the *runtime* needs because it owns every plane.
#
# These are separate from `zapret_env` because they answer a different question — not "where is the
# raw-tier engine" but "where is the runtime's own engine" — and they are set for every zapret
# subcommand rather than only for `enable`/`stop`, which are the two that spawn a runtime. A recipe
# that set them per-command would fail with "sing-box not found" on exactly the commands that need
# them and work everywhere else, which is how this went wrong once already.
proxy_env := "NEKOTUI_SING_BOX=target/nekotui-tools/bin/sing-box NEKOTUI_XRAY=target/nekotui-tools/bin/xray"

# Everything a dev-mode `nekotui zapret` invocation could need, for every subcommand.
zapret_cli_env := zapret_env + " " + proxy_env

# One command for the whole dev environment: fetch this host's engine, import the committed strategy
# corpus, then report what the product makes of it.
#
# The strategies arrive with the engine on purpose. They are on disk in the repository, so making the
# user run a third command to see them would be ceremony rather than a choice — and an engine with an
# empty catalog looks broken in the TUI even though nothing is wrong. Every step is idempotent: the
# fetch is cached and a re-import replaces the rows it already owns.
zapret-dev-setup: zapret-dev-engines
    just zapret-dev-import
    just zapret-dev-status

# What the product thinks of the raw tier, through the product's own resolver rather than a shell
# re-derivation of where the engine "should" be: availability and version for each of the three
# engines, and on macOS whether our launchd daemon is up. Read-only and unprivileged — it is the
# "why can't I enable a strategy?" answer, and the same report a packaged install can produce.
zapret-dev-status:
    NEKOTUI_HOME=target/dev-home {{zapret_cli_env}} cargo run -p nekotui --locked -- zapret status

# Import the committed strategy corpus into the `zapret` group.
#
# `--assets` is needed because the corpus keeps scripts and payloads apart on purpose: one copy of
# each payload serves every strategy that names it. The three `*-user.txt` lists the corpus does not
# hold are created by the import itself, exactly as upstream's `service.bat` does on first run — the
# upstream release does not ship them either, and without them all 22 strategies are refused.
#
# Needs no sing-box: importing writes the database and the asset catalog, never the engine.
zapret-dev-import:
    NEKOTUI_HOME=target/dev-home {{zapret_cli_env}} cargo run -p nekotui --locked -- zapret import fixtures/zapret/bat --assets fixtures/zapret/assets --tag 1.10.3

# Every strategy in the catalog, with the active one marked `*`.
zapret-dev-list:
    NEKOTUI_HOME=target/dev-home {{zapret_cli_env}} cargo run -p nekotui --locked -- zapret list

# Bring one strategy up. `--no-wait` because on macOS the engine is a launchd daemon that outlives
# this command; on Linux drop it, so the `nfqws` child and its nftables rule go away with the process.
#
# This one DOES need the proxy binaries: it spawns the runtime.
zapret-dev-enable strategy:
    NEKOTUI_HOME=target/dev-home {{zapret_cli_env}} cargo run -p nekotui --locked -- zapret enable "{{strategy}}" --no-wait

# Take the raw tier down AND remove the macOS launchd daemon (both jobs + plists), so the datapath
# cannot come back at the next boot. Safe when nothing was running, so it is the right first move
# when a previous run left the engine up. Spawns the runtime, so it needs the proxy binaries too.
zapret-dev-stop:
    NEKOTUI_HOME=target/dev-home {{zapret_cli_env}} cargo run -p nekotui --locked -- zapret stop

# Probe the endpoints a strategy exists to unblock (handbook §9.4). No argument tests the active
# strategy. Exits non-zero when the strategy is unreachable, so it can drive a loop over the catalog.
zapret-dev-test strategy="":
    NEKOTUI_HOME=target/dev-home {{zapret_cli_env}} cargo run -p nekotui --locked -- zapret test {{strategy}}

# How this platform captures traffic, and whether it is capturing now.
zapret-dev-capture:
    NEKOTUI_HOME=target/dev-home {{zapret_cli_env}} cargo run -p nekotui --locked -- zapret capture

# The unprivileged half of the end-to-end flow: fetch this host's engine, import the corpus, read it
# back, report capture. Stops short of `enable`, which is the step that asks for privilege — the
# privileged half and what each step proves are in docs/zapret-dev-runbook.md.
zapret-dev-e2e: zapret-dev-engines
    just zapret-dev-import
    just zapret-dev-list
    just zapret-dev-capture
    @echo "next: just zapret-dev-enable '<strategy>'   (installs the launchd daemon on macOS)"

# Run the TUI with this host's engine wired, so the raw tier is exercisable without a packaged
# install. The engine is looked up as a dev override only because `target/debug/bin/` has none;
# `just zapret-dev-setup` is what puts the bytes where this points.
zapret-dev-run: upstreams zapret-dev-engines
    NEKOTUI_HOME=target/dev-home {{zapret_cli_env}} sh scripts/run-dev.sh

# Remove the engines `zapret-dev-setup` fetched, so the "engine is absent" path can be exercised.
#
# The macOS launchd daemon is deliberately *not* touched: it is installed lazily by the first enable
# and removed by the product's own step plan (`zapret_daemon::uninstall_steps`), and duplicating that
# plan here would be a second source of truth for a privileged operation. `just zapret-dev-status`
# says whether it is installed.
zapret-dev-teardown:
    rm -f target/nekotui-tools/bin/zapretd target/nekotui-tools/bin/zaprctl \
        target/nekotui-tools/bin/nfqws target/nekotui-tools/bin/winws.exe \
        target/nekotui-tools/bin/WinDivert.dll target/nekotui-tools/bin/WinDivert64.sys \
        target/nekotui-tools/bin/cygwin1.dll \
        target/nekotui-tools/zapret.stamp target/nekotui-tools/zapret-for-mac.stamp
    @echo "removed the fetched zapret engines; 'just zapret-dev-setup' fetches them again"

# ── The staged bundle's raw tier (`zapret-pkg-*`) ───────────────────────────────────────────────
#
# Every recipe here routes through `scripts/run-package.sh`, which is the single definition of "a
# packaged run": it clears `NEKOTUI_HOME` and the dev engine overrides, so the engine is resolved
# from `<bundle>/bin/` and the state lives in the platform's own application directory. The launcher
# and the preparers therefore cannot drift about which home counts. Every recipe needs `just package`
# to have run first, because the bundle is what they act on.
#
# `just zapret-pkg-setup` is the entry point: it stages the engine AND imports the corpus, so one
# command takes a fresh bundle to a usable raw tier.

# Stage this host's fetched engine into the bundle `run-package` starts — the answer to
# "`zapretd` is not installed at dist/<platform>/bin/zapretd".
#
# `zapret-dev-engines` fetches into `target/nekotui-tools/bin`, where `zapret_env` points the dev
# recipes. A packaged run clears those overrides and resolves the engine from `<install_root>/bin/`
# instead, and `just package` stages `sing-box` and `xray` there but no zapret engine (ADR-0031), so
# the engine is absent until this copies the bytes across. The source directory is read and never
# written: the `target/dev-home` sandbox and the engine the dev recipes use are untouched.
#
# The staging is local by construction rather than by discipline: `scripts/archive-release.py`
# refuses to archive a bundle that carries a raw-tier engine, so these bytes cannot reach a release
# archive — the property ADR-0031 holds of a default install. `just package` re-stages `dist/` from
# scratch and drops them again, so run this after packaging rather than before.
#
# This is the bytes-only primitive; `zapret-pkg-setup` is the entry point.
zapret-pkg-engines: zapret-dev-engines
    sh scripts/stage-zapret-engine.sh

# Import the committed strategy corpus into the catalog a *packaged* run reads — the answer to
# "`z` says there are no strategies" after `just run-package`.
#
# `zapret-dev-import` writes `target/dev-home`, the disposable dev sandbox. The bundle `run-package`
# starts deliberately clears `NEKOTUI_HOME` and keeps its state in the platform's own application
# directory — `~/Library/Application Support/NekoTUI` on macOS, the XDG triple on Linux,
# `%LOCALAPPDATA%\NekoTUI` on Windows — where the database is `catalog-v1.sqlite3` and the corpus
# lands in `zapret-catalog/`. Nothing a dev import wrote is visible from there, which is exactly
# what the empty group is.
#
# `scripts/run-package.sh` performs that switch and is reused here on purpose: it is the single
# definition of "a packaged run", so the script that launches the TUI is also the one that fills it,
# and the two cannot drift about which home counts. Close a running packaged TUI first — this writes
# the database that process holds open.
#
# Importing needs no engine and no proxy binaries: it writes the database and the asset catalog and
# never starts a runtime, which is why none of `zapret_cli_env` is set here. Idempotent — a
# re-import replaces the row it already owns instead of doubling it.
zapret-pkg-import:
    sh scripts/run-package.sh zapret import fixtures/zapret/bat --assets fixtures/zapret/assets --tag 1.10.3

# One command to make a staged bundle raw-tier-complete: fetch this host's engine if it is absent,
# copy it into `dist/<platform>/bin/`, import the corpus into the packaged application directory, and
# report what the product makes of the result.
#
# This is the packaged twin of `zapret-dev-setup`, and it is the one command a person needs after
# `just package`. The strategies come with the engine because they are already on disk in the
# repository: an engine that resolves but has an empty catalog reads as a broken raw tier in the TUI,
# so requiring a third command to reach a usable state would be ceremony. `zapret-pkg-engines` and
# `zapret-pkg-import` stay single-purpose for re-running one half.
#
# It is deliberately NOT a dependency of `just package`: a bundle that carries a raw-tier engine
# cannot be archived (`scripts/archive-release.py` refuses it), so `just package` must stay
# engine-free and the engine must be staged by this second, explicit step (ADR-0031, ADR-0038).
# `just run-package` names this recipe when it finds the bundle without an engine.
zapret-pkg-setup: zapret-pkg-engines
    just zapret-pkg-import
    just zapret-pkg-status

# Read-only report of what a packaged run makes of the raw tier: the engine paths it can reach, the
# placement in force, and the catalog the recipes above filled.
zapret-pkg-status:
    sh scripts/run-package.sh zapret status

# Every strategy in the packaged run's catalog, with the active one marked `*`.
zapret-pkg-list:
    sh scripts/run-package.sh zapret list

# Bring one strategy up in the packaged run. `--no-wait` for the same reason as the dev recipe: on
# macOS the engine is a launchd daemon that outlives this command.
zapret-pkg-enable strategy:
    sh scripts/run-package.sh zapret enable "{{strategy}}" --no-wait

# Take the packaged run's raw tier down, and remove the macOS launchd daemon with it.
zapret-pkg-stop:
    sh scripts/run-package.sh zapret stop

# Probe the endpoints a strategy exists to unblock, in the packaged run.
zapret-pkg-test strategy="":
    sh scripts/run-package.sh zapret test {{strategy}}

# How the packaged run's platform captures traffic, and whether it is capturing now.
zapret-pkg-capture:
    sh scripts/run-package.sh zapret capture

# Remove the staged engine from the bundle, leaving `just package`'s output as it was. `just package`
# re-stages `dist/` from scratch anyway, so this exists for the case where the bundle must be
# archived or copied without re-running the whole release build.
zapret-pkg-teardown:
    sh scripts/stage-zapret-engine.sh --uninstall

# ── The container exit's raw tier (`zapret-ctr-*`) ──────────────────────────────────────────────
#
# A third environment, and the reason ADR-0038 puts the environment in the name rather than in a
# suffix: `zapret-dev-*` acts on the developer's sandbox and this host's engine, `zapret-pkg-*` on a
# staged bundle, and `zapret-ctr-*` on a **container whose netns is the scope** (ADR-0041). The three
# share no state at all — different engine, different state directory, different home — so a reader
# who sees `zapret-ctr-` knows nothing of theirs is touched.
#
# **Every recipe here builds the ecosystem and none of them carries traffic.** That line is drawn on
# purpose, and it was drawn after crossing it: this block used to have `zapret-ctr-up`/`zapret-ctr-down`,
# which rendered a strategy, published a port and started a container — so the *build* tier chose
# which strategy ran and where, and the product could not answer "what is this AUX slot pointing at"
# at all. Starting, re-pointing and removing an exit is `nekotui zapret exit up|down|status`, which
# owns the container lifecycle and therefore the traffic. The recipes below answer a different
# question — *can this machine run an exit at all, and does the image exist* — and a capability that
# lives only in a recipe is a gap rather than a feature.
#
# The tiers and the two things that cross between them (Р8: no protocol, only a directory of files
# and a published loopback port):
#
#   ecosystem (here)      doctor · build · import · status        the image and the corpus
#   the product           nekotui zapret exit up|down|status      which strategy, which port
#   the container         packaging/zapret-ctr/entrypoint.sh      the rule, the resolver, nfqws
#
# `zapret-ctr-doctor` is the first one to run and it changes nothing: it answers the question the
# whole track turned on — **does this carrier forward packets at L3, or does it terminate the
# container's TCP in userspace** — because on the answer depends whether an exit can desynchronise
# anything at all. Docker Desktop fails that test in all three of its network modes and Colima passes
# it only with `--vm-type vz --network-address --network-preferred-route`; the full measurement is in
# `docs/architecture/zapret-container-carrier-verdict.md`.

# Whether this machine can run a zapret exit, and what to install if it cannot. Changes nothing and
# needs no image, no catalog and no privileges.
zapret-ctr-doctor:
    sh scripts/zapret-ctr.sh doctor

# Build the exit image from the **carrier's** Linux engines — or reuse it when the pinned binaries
# have not moved.
#
# The engines are fetched into the container tier's own cache root (`target/nekotui-ctr`) rather than
# `target/nekotui-tools`, because both tiers fetch a file called `sing-box` and the second fetch would
# otherwise replace the first: the symptom would be `just zapret-dev-run` starting a Linux binary.
zapret-ctr-build:
    sh scripts/zapret-ctr.sh build

# Convert the committed Flowseal corpus into the container tier's own catalog (`target/ctr-home`), so
# every strategy an exit can run exists before one is started.
#
# A real Flowseal checkout can be passed instead: `sh scripts/zapret-ctr.sh import <dir>`. Needs no
# engine, no image and no carrier — importing writes a database and a catalog, never an engine.
zapret-ctr-import:
    sh scripts/zapret-ctr.sh import

# One command from a fresh checkout to a usable container exit: check the carrier, build the image,
# convert the corpus, then report what the product makes of the result.
#
# Idempotent at every step — the carrier check changes nothing, the build reuses a cached image when
# the binaries are unchanged, and a re-import replaces the rows it already owns — so running it again
# is how a machine is brought back after the carrier was restarted with different flags.
#
# It stops at "the ecosystem is ready". What runs on top of it is the product's decision, and the next
# command is `just zapret-ctr-exit-up <strategy>`.
zapret-ctr-setup: zapret-ctr-doctor
    sh scripts/zapret-ctr.sh build
    sh scripts/zapret-ctr.sh import
    sh scripts/zapret-ctr.sh status

# The exits, the image and the carrier. Prints the digests the image was built from, because "the
# container runs a different engine than the host compiled for" is otherwise undebuggable.
zapret-ctr-status:
    sh scripts/zapret-ctr.sh status

# A shell inside a running exit, for debugging. Not part of the normal flow: the exit has no agent and
# no protocol, so there is nothing to talk to in there — only a rule, a resolver and a process.
zapret-ctr-shell name="":
    sh scripts/zapret-ctr.sh shell {{name}}

# ── The exits themselves: the product's commands, in the container tier's environment ────────────
#
# These three are **not** the ecosystem and are not a second implementation of it: each one runs
# `nekotui zapret exit …` against the container tier's home, and exists only so that a developer does
# not have to spell `NEKOTUI_HOME=target/ctr-home` to talk to the exits this checkout built. The
# decisions — which strategy, which port, which container — are all in the product; deleting these
# recipes would remove convenience and no capability.

# Start an exit for `strategy`, or re-point the existing one at it.
#
# The port is the exit's identity and the product chooses it: the first free one above 2081, in the
# same pool the AUX listeners use (above the Primary 2080 and the TUN bridge 2208 is reserved
# separately), so a port listing shows which role a socket has. `--port` names one explicitly.
zapret-ctr-exit-up strategy port="":
    NEKOTUI_HOME=target/ctr-home cargo run -p nekotui --locked -q -- zapret exit up "{{strategy}}" {{ if port == "" { "" } else { "--port " + port } }}

# Stop and remove exits. Free cleanup by construction: the capture rule lives in the container's
# netns, so it dies with the container and the host is left exactly as it was found.
zapret-ctr-exit-down port="":
    NEKOTUI_HOME=target/ctr-home cargo run -p nekotui --locked -q -- zapret exit down {{ if port == "" { "--all" } else { port } }}

# The exits and the image, from the product's point of view.
zapret-ctr-exit-status:
    NEKOTUI_HOME=target/ctr-home cargo run -p nekotui --locked -q -- zapret exit status

run: upstreams
    sh scripts/run-dev.sh

run-embedded: upstreams
    sh scripts/run-dev.sh --embedded

run-daemon: upstreams
    sh scripts/run-dev.sh --daemon

run-remote: upstreams
    sh scripts/run-dev.sh --remote

dev: run

test:
    cargo test --workspace --locked

test-nextest:
    cargo nextest run --workspace --locked

test-native:
    cargo test --workspace --locked

test-golden:
    cargo test -p neko-tui --locked

test-parser:
    cargo test -p neko-import --locked

test-store:
    cargo test -p neko-store --locked

test-e2e:
    cargo test -p neko-api -p neko-control --locked

# Every zapret test in the workspace: the `.bat` converter, the `zapret://` codec, the capability
# probe, the IR -> TOML/argv compilers and the engine supervisor. Filtered by name rather than by
# crate so a new crate that grows zapret tests is covered without editing this recipe.
test-zapret:
    cargo test --workspace --locked zapret

# Only the golden comparison against the published `zapret-for-mac` documents.
test-zapret-golden:
    cargo test -p neko-runtime --locked --test zapret_toml_golden

bench:
    cargo test --release -p neko-tui --locked virtual_rows -- --ignored --nocapture

bench-large:
    cargo run -p xtask --locked -- generate-perf --count 100000
    cargo test --release -p neko-tui --locked virtual_rows -- --ignored --nocapture

fuzz-smoke:
    @echo "Install cargo-fuzz/nightly to run parser fuzz targets; no privileged commands are run by this recipe."

fmt:
    cargo fmt --all

lint:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

deny:
    cargo deny check

static-check:
    python3 scripts/verify-static.py

check:
    cargo check --workspace --all-targets --locked

verify-fast:
    cargo fmt --all -- --check
    cargo check --workspace --all-targets --locked
    cargo test --workspace --locked
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

verify:
    just verify-fast
    cargo deny check
    cargo doc --workspace --no-deps --locked

upstream-check:
    cargo run -p xtask --locked -- upstream-check

sing-box-check: upstream-check

xray-check: upstream-check

zapret-check: upstream-check

# Ask a known-good reference what the network is doing *right now* — the one check that separates
# "our strategy is broken" from "this network is not defeatable at all".
#
# A strategy test on our own machine cannot tell those two apart, and the container spike is what that
# costs: a compiler that never emitted `--dpi-desync` looked exactly like an unwinnable link
# (`docs/architecture/zapret-container-carrier-verdict.md` §2). A second machine on the same LAN
# running a known-good strategy settles it in one command without touching our own datapath: if the
# blocked targets open through it and not directly, the link is defeatable and the reference is the
# behaviour our exit has to reproduce; if they do not open there either, a failing run of ours says
# nothing and must not be interpreted.
#
# The reference defaults to `192.168.1.100:1080` — a Windows host on this LAN running ALT9 and exposing
# SOCKS — and is overridden with `NEKOTUI_ZAPRET_REFERENCE=<host:port>`. It is one developer's LAN, so
# nothing in the product depends on it. It is repository-level rather than environment-scoped, because
# it touches no sandbox, no bundle and no state of ours.
#
# The exit status is what makes it usable in a pipeline: 0 = the network is defeatable, so a failure of
# ours is our bug; 1 = it is not, so a failure of ours must not be interpreted; 2 = no reference.
zapret-ref-check:
    sh scripts/zapret-ref-check.sh

generate-perf:
    cargo run -p xtask --locked -- generate-perf --count 100000

doctor-dev: upstreams
    NEKOTUI_HOME=target/dev-home NEKOTUI_SING_BOX=target/nekotui-tools/bin/sing-box NEKOTUI_XRAY=target/nekotui-tools/bin/xray cargo run -p nekotui --locked -- doctor

# Stage a complete release bundle for this host into dist/<platform>/
package:
    sh scripts/package.sh

# Stage a bundle for an explicit Rust target triple (cross-compile aware)
package-target T:
    cargo build --workspace --release --locked --target {{T}}
    cargo run -p xtask --locked -- package --target {{T}}

# Same as `package`, but refuse to run unless the host is macOS
package-macos:
    sh scripts/package.sh macos

# Same as `package`, but refuse to run unless the host is Linux
package-linux:
    sh scripts/package.sh linux

# Same as `package`, but refuse to run unless the host is Windows
package-windows:
    sh scripts/package.sh windows

# Run the staged bundle for this host (packaged counterpart of `dev`)
run-package:
    sh scripts/run-package.sh

# Full local release preflight: verify the workspace, then stage a bundle
release-check:
    just verify
    just package

clean:
    cargo clean
    rm -rf dist target/nekotui-tools target/nekotui-package target/package-home target/dev-home

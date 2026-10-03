# Every recipe line runs through `sh` — and through `scripts/lib/just-shell.sh`, which is a
# `sh -cu` with the Rust toolchain put on PATH first. The wrapper is the reason a recipe can say
# `cargo build …` on a Windows host whose `just` was started before `%USERPROFILE%\.cargo\bin`
# was on PATH (`scripts/lib/toolchain.sh` documents that failure); it changes nothing else, so
# the recipe bodies stay plain POSIX sh on macOS and Linux.
set shell := ["sh", "scripts/lib/just-shell.sh"]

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
    @echo "hint: the zapret raw tier runs in a container exit; run 'just zapret-ctr-setup' when you need it"
    @echo "hint: the DNS resolver is a bonus subsystem in a container too; 'just dns-ctr-setup' prepares"
    @echo "      it and 'just net-ctr-setup' prepares both. Neither one starts anything."

build:
    cargo build --workspace --locked

build-release:
    cargo build --workspace --release --locked

sing-box:
    cargo run -p xtask --locked -- sing-box

xray:
    cargo run -p xtask --locked -- xray

upstreams: sing-box xray

# ── The container exit's raw tier (`zapret-ctr-*`) ──────────────────────────────────────────────
#
# The raw tier has ONE environment: a **container whose netns is the scope** (ADR-0041). The two
# families this name used to sit beside — `zapret-dev-*` (the developer's disposable sandbox plus a
# host engine) and `zapret-pkg-*` (a staged bundle in `dist/<platform>`) — are gone: they prepared a
# host engine the container made unnecessary, and `scripts/stage-zapret-engine.sh` went with them.
# What is left is repository-level recipes (`test-zapret`, `zapret-check`, `zapret-ref-check`,
# `run-package`) and this family, so `just --list | grep zapret` prints one complete surface.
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
# **Every recipe that writes or reads a catalog takes `home` (`package`, the default · `dev` · `ctr`),
# and the three names are the three homes this repository has**: the platform's own application
# directories, which is what a packaged or installed run reads; `target/dev-home`, the sandbox
# `just dev` runs in; and `target/ctr-home`, the container's own sandbox. The image is not part of
# this: a docker image is global to the daemon, so `zapret-ctr-build` and `zapret-ctr-status` have no
# `home` and the ecosystem is prepared once. The table of homes lives in `scripts/zapret-ctr.sh`
# ("Where the catalog goes") and nowhere else — the recipes only pass the name through.
#
# `zapret-ctr-doctor` is the first one to run and it changes nothing: it answers the question the
# whole track turned on — **does this carrier forward packets at L3, or does it terminate the
# container's TCP in userspace** — because on the answer depends whether an exit can desynchronise
# anything at all. Docker Desktop fails that test in all three of its network modes and Colima passes
# it only with `--vm-type vz --network-address --network-preferred-route`; the full measurement is in
# `docs/architecture/zapret-container-carrier-verdict.md`.
#
# **On Windows** the container runtime is not the same machine — Docker Desktop's daemon is not
# reachable the way a Lima VM is — so the platform's own script does the platform's own probing, and
# the recipes below pick it up automatically: `ctr` is `scripts/zapret-ctr.ps1` on Windows and
# `scripts/zapret-ctr.sh` everywhere else, with the same commands either way. Windows runs it under
# `powershell` (5.1), which every Windows host has; `pwsh` is not assumed, and the script's UTF-8 BOM
# is what lets 5.1 parse it on a machine whose ANSI codepage is not UTF-8.

# The container exit's own script for this platform — see the block above.
ctr := if os() == "windows" { "powershell -NoProfile -ExecutionPolicy Bypass -File scripts/zapret-ctr.ps1" } else { "sh scripts/zapret-ctr.sh" }

# Bring up the **carrier** the exits need on this platform.
#
# On Linux and macOS the container runtime is already the carrier and this starts nothing. On Windows
# it is the step without which every other command fails: `docker` on `PATH` is Docker Desktop, which
# terminates the container's TCP in userspace and cannot desynchronise, so this starts a native
# `dockerd` inside a running WSL2 distribution (on its own socket, with the kernel's NFQUEUE modules
# loaded). It is idempotent — an answering daemon is left alone — and the same choice is handed to the
# product, so `nekotui zapret exit up` lands on the daemon `zapret-ctr-doctor` measured rather than on
# `docker` from `PATH`. See `docs/architecture/zapret-container-carrier-verdict.md` §3 and §10.
zapret-ctr-carrier:
    {{ctr}} carrier

# Whether this machine can run a zapret exit, and what to install if it cannot.
#
# Changes nothing on the host, and needs no catalog and no privileges. It does ask the daemon to fetch
# the exit image's base image, which is the one network request the build makes: that is the check the
# whole track was missing, because the daemon is not a host process and a host that can reach the
# registry is not evidence that the daemon can. The request is a manifest check when the image is
# already local and a download the build needs anyway when it is not.
zapret-ctr-doctor:
    {{ctr}} doctor

# Fix the daemon's own proxy and resolver, and verify it can fetch the base image.
#
# For the failure this command exists to answer: a container runtime whose daemon cannot reach the
# registry while the host can. The two faults are described in `scripts/zapret-ctr.sh` under "The
# carrier's own network"; both live inside the VM, both are repairable, and `zapret-ctr-build` runs this
# itself when it needs to — so this is for running it deliberately, and for reading what it found.
#
# It never touches the VM's network mode, a route, or the container's netns: the L3 path an exit needs
# is decided when the VM is started, and that mechanism is not this command's to change.
zapret-ctr-repair:
    {{ctr}} repair

# Build the exit image from the **carrier's** Linux engines — or reuse it when the pinned binaries
# have not moved.
#
# The engines are fetched into the container tier's own cache root (`target/nekotui-ctr`) rather than
# `target/nekotui-tools`, because both tiers fetch a file called `sing-box` and the second fetch would
# otherwise replace the first: the symptom would be a host-tier fetch silently overwriting the Linux
# binaries the image was built from.
zapret-ctr-build:
    {{ctr}} build

# Convert the committed Flowseal corpus into a **home's** catalog, so every strategy an exit can run
# exists before one is started.
#
# `home` names which run's catalog to write, and it defaults to `package` because that is the run a
# user has:
#
#   package   the platform's own application directories — what `just run-package` and an installed
#             build read. `~/Library/Application Support/NekoTUI` on macOS, the `$XDG_*` triple on
#             Linux, `%APPDATA%`/`%LOCALAPPDATA%` on Windows. The database and the strategy assets
#             live in the same directory there (`catalog-v1.sqlite3` and `zapret-catalog/`), so there
#             is one directory to back up and no way for the two to be separated.
#   dev       `target/dev-home`, the sandbox `just dev` runs in.
#   ctr       `target/ctr-home`, the container's own sandbox — the one `zapret-ctr-exit-*` talks to.
#
# **`package` is not a path and is not spelled as one here.** A packaged run resolves the platform's
# application directories itself, and no `NEKOTUI_HOME` can name them, because the variable always
# inserts a `data/` segment (`AppPaths::under`) while the platform layout puts the database, the
# configuration and the state in one directory. So the script is told the home's *name* and asks the
# product where the catalog went — and prints it, because the report this fixes was "no strategies in
# the virtual group" with nothing saying where they had been written.
#
# A real Flowseal checkout can be passed instead: `sh scripts/zapret-ctr.sh import <dir>`. Needs no
# engine, no image and no carrier — importing writes a database and a catalog, never an engine.
zapret-ctr-import home="package":
    NEKOTUI_CTR_HOME={{home}} {{ctr}} import

# The old name for the default home: exactly `zapret-ctr-import package`.
#
# Kept because it is referenced by name in `scripts/run-package.sh`, in the architecture checklist and
# in older instructions, and because a rename would turn "the strategies are missing" into "the recipe
# does not exist". Additive by construction — importing writes the strategy rows, the `zapret` group
# and the asset catalog and touches no other table — so it is safe against an installation that
# already holds servers. The **image** is a docker image and therefore global: `just zapret-ctr-build`
# is what provides it, and nothing about it needs to live in the app's home.
zapret-ctr-import-app:
    NEKOTUI_CTR_HOME=package {{ctr}} import

# One command from a fresh checkout to a usable container exit: check the carrier, build the image,
# convert the corpus into a home's catalog, then report what the product makes of the result.
#
# `home` is the same one `zapret-ctr-import` takes and defaults to the same `package`, so the two
# recipes that prepare a machine agree about which run they are preparing: `just zapret-ctr-setup`
# followed by `just run-package` is the packaged flow, and `just zapret-ctr-setup dev` followed by
# `just dev` is the development one.
#
# Only the **import** step has a home. The carrier check, the build and the status report are about
# the ecosystem, and a docker image is global to the daemon — so they run in the script's own default
# home and are not repeated per home.
#
# Idempotent at every step — the carrier check changes nothing, the build reuses a cached image when
# the binaries are unchanged, and a re-import replaces the rows it already owns — so running it again
# is how a machine is brought back after the carrier was restarted with different flags.
#
# It stops at "the ecosystem is ready". What runs on top of it is the product's decision, and the next
# command is `just zapret-ctr-exit-up <strategy>`. On Windows it starts with `zapret-ctr-carrier`, so the
# setup no longer aborts on a machine whose only daemon is Docker Desktop: the carrier the exits need is
# brought up first, and `zapret-ctr-doctor` then has a daemon it can pass.
zapret-ctr-setup home="package": zapret-ctr-carrier zapret-ctr-doctor
    {{ctr}} build
    NEKOTUI_CTR_HOME={{home}} {{ctr}} import
    {{ctr}} status

# Prepare the **DNS resolver's** ecosystem: the AdGuard Home image the resolver runs in, fetched by
# digest, plus the seed configuration and the two directories the container mounts.
#
# This is the second ecosystem and it is a **bonus** one (`dns-subsystem-decision-v1.md`): nothing
# else in the product depends on it, and a machine that never runs this recipe is a complete
# installation. It is here rather than in a script of its own because it is prepared by the same
# person on the same day as the zapret half, and because a second script would be a second copy of
# the table of homes at the top of `scripts/zapret-ctr.sh` — the copy that drifts the first time a
# home is added.
#
# It **starts nothing**: not the resolver container, and not the machine's resolver change. That is
# the `DNS` control in the TUI (`shift+Z`), and it is the user's decision rather than an installer's —
# the same contract `zapret-ctr-setup` has, for the same reason.
#
# `home` is the same one `zapret-ctr-import` and `zapret-ctr-setup` take and defaults to the same
# `package`, so `just dns-ctr-setup` followed by `just run-package` is the packaged flow and
# `just dns-ctr-setup dev` followed by `just dev` is the development one. Unlike the zapret recipes
# this one accepts the `package` home — the state directory the other half needs is the one thing the
# resolver has no use for, because the image belongs to the daemon and the seed config belongs to the
# home.
#
# Needs no **carrier**, and that is a difference worth knowing: the resolver terminates its own
# queries and answers from a published loopback port, so the L3-forwarding requirement that governs
# every zapret command does not apply. A container runtime is all it needs.
dns-ctr-setup home="package":
    NEKOTUI_CTR_HOME={{home}} {{ctr}} dns-setup

# Both ecosystems, from a fresh checkout, in one command — and neither is activated.
#
# The two halves are prepared in the order that makes a failure legible: the zapret half first, so a
# machine whose container runtime is missing or wedged says so before anything is attempted for the
# resolver. The resolver half is best-effort by construction — a runtime that is installed but not
# running is reported as a warning and does not fail this recipe — so "prepare both" never turns a
# bonus subsystem's problem into a failed setup.
#
# It is the two recipes composed rather than a third copy of them, and as **dependencies** with the
# home forwarded rather than as `just …` calls in the body: that is what keeps `zapret-ctr-setup`'s
# three steps in one place, so a change there reaches this recipe without being repeated.
#
# What it does not do is start anything. The next commands are `just zapret-ctr-exit-up <strategy>`
# for the raw tier and the `DNS` control in the TUI for the resolver.
net-ctr-setup home="package": (zapret-ctr-setup home) (dns-ctr-setup home)

# What the resolver thinks it is: state, backend, endpoint, upstreams, coverage, canary, and the last
# incident — read from the product, in the home the resolver was prepared for.
#
# Read-only and asks for no privilege, so it is safe to run while a TUI is up and safe to paste into a
# bug report. A resolver owns no runtime slot (§D1), which is why this needs no owner lock and why it
# is not a `zapret-ctr-exit-*` command: there is no exit to own.
dns-ctr-status home="package":
    NEKOTUI_CTR_HOME={{home}} {{ctr}} nekotui dns status

# The question that a browser cannot answer: **is the provider forging answers, or is our engine
# down?** They look identical from a page that will not load and they have opposite fixes.
#
# Asks every question §7.6 lists and prints the answers rather than a verdict — the canary's rcode, the
# `NXDOMAIN+aa` shape that reads as a forged answer, whether 853 answers at all. Read-only.
dns-ctr-doctor home="package":
    NEKOTUI_CTR_HOME={{home}} {{ctr}} nekotui dns doctor

# The exits, the image and the carrier. Prints the digests the image was built from, because "the
# container runs a different engine than the host compiled for" is otherwise undebuggable.
zapret-ctr-status:
    {{ctr}} status

# A shell inside a running exit, for debugging. Not part of the normal flow: the exit has no agent and
# no protocol, so there is nothing to talk to in there — only a rule, a resolver and a process.
zapret-ctr-shell name="":
    {{ctr}} shell {{name}}

# ── The exits themselves: the product's commands, in a home's environment ────────────────────────
#
# These three are **not** the ecosystem and are not a second implementation of it: each one runs the
# product's own `zapret exit …` command against a home, and exists only so that a developer does not
# have to spell the home to talk to the exits this checkout built. The decisions — which strategy,
# which port, which container — are all in the product; deleting these recipes would remove
# convenience and no capability.
#
# `home` is the same one `zapret-ctr-import` and `zapret-ctr-setup` take, defaults to the same
# `package`, and is passed **last** so that the existing calls keep their meaning: `… general-alt9
# 2081` is still a strategy and a port, not a strategy and a home. It goes to the script rather than
# being turned into an environment prefix here, because the script is the one place that holds the
# table of homes — a second copy in this file would be the copy that drifts.

# Start an exit for `strategy`, or re-point the existing one at it.
#
# The port is the exit's identity and the product chooses it: the first free one above 2081, in the
# same pool the AUX listeners use (above the Primary 2080 and the TUN bridge 2208 is reserved
# separately), so a port listing shows which role a socket has. `--port` names one explicitly.
zapret-ctr-exit-up strategy port="" home="package":
    NEKOTUI_CTR_HOME={{home}} {{ctr}} nekotui zapret exit up "{{strategy}}" {{ if port == "" { "" } else { "--port " + port } }}

# Stop and remove exits. Free cleanup by construction: the capture rule lives in the container's
# netns, so it dies with the container and the host is left exactly as it was found.
zapret-ctr-exit-down port="" home="package":
    NEKOTUI_CTR_HOME={{home}} {{ctr}} nekotui zapret exit down {{ if port == "" { "--all" } else { port } }}

# The exits and the image, from the product's point of view.
zapret-ctr-exit-status home="package":
    NEKOTUI_CTR_HOME={{home}} {{ctr}} nekotui zapret exit status

run: upstreams
    sh scripts/run-dev.sh

run-embedded: upstreams
    sh scripts/run-dev.sh --embedded

run-daemon: upstreams
    sh scripts/run-dev.sh --daemon

run-remote: upstreams
    sh scripts/run-dev.sh --remote

dev: run

# Ask for the password ONCE and never again: authorize the privileged helper (ADR-0056).
#
# The helper is the binary that runs as root so the application never has to. Without this the TUN
# asks for a password on every launch, because `sudo`'s timestamp is the only lease it offers and
# refreshing it is itself privileged. With it, the kernel — not a password cache — is what grants the
# privilege, so the authorization survives quitting, rebooting and updating.
#
# Run it against the same installation you launch: `just helper-install` authorizes the dev build's
# helper, and a staged bundle has its own (`dist/<platform>/nekotui helper install`).
helper-install:
    cargo build --locked -p nekotui-helper
    cargo run -p nekotui --locked -- helper install

# Where the helper is, and whether it is authorized — read-only, asks for nothing.
helper-status:
    cargo build --locked -p nekotui-helper
    cargo run -p nekotui --locked -- helper status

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
#
# Deprecated with the `ZapretdToml` compile target it exercises (ADR-0044): the target stays in the
# compiler as a pure, tested function, but no path a strategy takes leads to it any more.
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

# Run the staged bundle with the **distribution block** moved to `base` (ADR-0063).
#
# `base` defaults to 2080 and may be written as a number; either way it is passed to the bundle as
# `NEKOTUI_BASE_PORT`, which the binary reads once at startup and applies before any port is chosen.
# The Primary listens on `base` and every AUX port — for a server row and a zapret strategy exit
# alike — is derived from it: `just run-package-port 3055` puts the Primary on 3055 and the first AUX
# on 3056. The override is **not persisted**, so it moves the block for this run only and leaves the
# bundle's stored configuration alone.
run-package-port base="2080":
    NEKOTUI_BASE_PORT={{base}} sh scripts/run-package.sh

# Full local release preflight: verify the workspace, then stage a bundle
release-check:
    just verify
    just package

clean:
    cargo clean
    rm -rf dist target/nekotui-tools target/nekotui-package target/package-home target/dev-home

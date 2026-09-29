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
    @echo "hint: the zapret raw tier runs in a container exit; run 'just zapret-ctr-setup' when you need it"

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
# otherwise replace the first: the symptom would be a host-tier fetch silently overwriting the Linux
# binaries the image was built from.
zapret-ctr-build:
    sh scripts/zapret-ctr.sh build

# Convert the committed Flowseal corpus into the container tier's own catalog (`target/ctr-home`), so
# every strategy an exit can run exists before one is started.
#
# A real Flowseal checkout can be passed instead: `sh scripts/zapret-ctr.sh import <dir>`. Needs no
# engine, no image and no carrier — importing writes a database and a catalog, never an engine.
zapret-ctr-import:
    sh scripts/zapret-ctr.sh import

# Convert the corpus into the **installed app's own** catalog, so a packaged run (`just run-package`)
# or an installed build sees the strategies.
#
# `zapret-ctr-import` writes to the container tier's sandbox (`target/ctr-home`), which is the right
# home for the product's own `exit up|down|status` commands and the wrong one for anything a user
# runs: a packaged run resolves the platform's application directories (`~/Library/Application
# Support/NekoTUI` on macOS), and no `NEKOTUI_HOME` can name those, because the variable always
# inserts a `data/` segment (`AppPaths::under`). Hence the separate recipe: `NEKOTUI_CTR_HOME=platform`
# tells the script to leave `NEKOTUI_HOME` unset so the product resolves them itself.
#
# Additive by construction — importing writes the strategy rows, the `zapret` group and the asset
# catalog and touches no other table — so it is safe against an installation that already holds
# servers. The **image** is a docker image and therefore global: `just zapret-ctr-build` (default
# mode) is what provides it, and nothing about it needs to live in the app's home.
zapret-ctr-import-app:
    NEKOTUI_CTR_HOME=platform sh scripts/zapret-ctr.sh import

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

# Full local release preflight: verify the workspace, then stage a bundle
release-check:
    just verify
    just package

clean:
    cargo clean
    rm -rf dist target/nekotui-tools target/nekotui-package target/package-home target/dev-home

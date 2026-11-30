#!/bin/sh
# Bring up the zapret **container exit** the raw tier needs, on this machine (ADR-0041, handbook §4).
#
# # What this is, in one paragraph
#
# A zapret container exit is a container whose **netns is the scope**: `sing-box` accepts SOCKS inside
# it and exits directly, `nfqws` desynchronises that exit, and the host sees a SOCKS server on
# `127.0.0.1:<port>` that `nekotui` treats as an ordinary server. The host **compiles** the strategy
# and the container **executes** it (Р8); the only two things that cross the boundary are a directory
# of files and a published loopback port, so there is no protocol, no agent and nothing inside the
# image that talks to us.
#
# # What this script is, and — more importantly — what it is not
#
# This script builds the **ecosystem** a zapret exit needs: it answers whether this machine can run
# one, fetches the carrier's Linux engines, builds the image, and converts the Flowseal strategy
# corpus into this environment's own catalog. It starts **nothing** that carries traffic.
#
# That split is a decision, and it was made after getting it wrong. The first version of this script
# also had `up`/`down`/`export`: commands that rendered one strategy, published a port and started a
# container. The effect was that the *build* tier chose which strategy ran and where, and nekotui
# only found out afterwards — so "which exit is this AUX slot pointing at" was answered by a shell
# script, and the product could not answer it at all. The commands are gone; what replaced them is
# `nekotui zapret exit up|down|status`, which owns the container lifecycle, the published port and
# therefore the traffic. A capability reachable only from this script is a gap, not a feature.
#
# The three tiers, and the two things that must never cross:
#
#   ecosystem (here)      carrier · doctor · build · status   what this machine can do, and the image
#   catalog (here)        import · pack-install · pack-install-bobr · import-suppliers
#   the product (nekotui) exit up · exit down · status        which strategy, which port, which container
#   the container (image) entrypoint.sh                        the rule, the resolver, nfqws
#
# The boundary is two things, and neither is a protocol (Р8): a directory of files the host writes
# and the container mounts read-only, and a published loopback port. Everything the two tiers must
# agree about — the image name, the state directory, the resolver — is named in the environment
# (`NEKOTUI_CTR_*`), and the product reads the same names.
#
# # The one requirement, and why the doctor is the first command
#
# > **The carrier must forward packets at L3.** If it terminates the container's TCP in userspace and
# > reopens it from its own address, the desynchronisation inside the container does not exist: DPI
# > sees a connection the *host's* kernel produced.
#
# That is measured, not assumed, and it is the whole finding of `zapret-container-carrier-verdict.md`
# §3: Docker Desktop fails in all three of its network modes, default Colima fails the same way, and
# Colima with `--vm-type vz --network-address --network-preferred-route` works. `nfnetlink_queue` is
# present on **all** of them, so "does the kernel have NFQUEUE" was the wrong question.
#
# `doctor` answers the right one with a probe that needs neither DPI nor a strategy nor any knowledge
# of the carrier's internals: hold a TCP connection from inside a container and look for a host socket
# to the same peer. A socket owned by `limactl`/`com.docker.backend` means the carrier is proxying.
#
# # Commands
#
#   doctor              what this machine can do, and what to install if it cannot
#   repair              fix the daemon's own proxy and resolver, and verify it can fetch the base image
#   pull [image]        fetch the published exit image from GHCR and tag it for the product
#   build               fetch the carrier's Linux engines and build the image (cached by digest)
#   import [source]     convert the Flowseal corpus into the home `NEKOTUI_CTR_HOME` names
#   pack-install        install Flowseal's vendored zapret2 pack into the home
#   import-suppliers    convert the salvaged community profiles, after `pack-install` has run
#   pack-install-bobr   install the one-strategy bobr pack, before the community profiles
#   dns-setup           prepare the DNS resolver's ecosystem — fetch the pinned image, start nothing
#   status              the carrier, the image, and the exits the **product** is running
#   shell [name]        a shell inside a running exit, for debugging
#   nekotui <args…>     run the product in the home `NEKOTUI_CTR_HOME` names
#
# `build` repairs the daemon's network itself when it cannot reach the registry, so a machine whose
# container runtime was started under a proxy that has since gone away needs no separate step. The
# faults it repairs are described under "The carrier's own network" below; it never touches the VM's
# network mode, a route, or the container's netns.
#
# # Where the catalog goes: `NEKOTUI_CTR_HOME` names a **home**
#
# A home is where a run keeps its database and its catalog. This repository has three, and
# `NEKOTUI_CTR_HOME` takes the name of one of them — or a directory, as it always did:
#
#   package   the platform's own application directories — what `just run-package` and an installed
#             build read. **What the recipes pass by default.** Not a path this script can compute,
#             and not one `NEKOTUI_HOME` can name: the variable always inserts a `data/` segment
#             (`AppPaths::under`) while the platform layout puts the database, the configuration and
#             the state in one directory on macOS and splits them three ways on Linux and Windows. So
#             in this home the script leaves `NEKOTUI_HOME` unset and the **product** resolves its own
#             layout — the only authority on it — and the script asks the product where it went
#             (`product_path`) instead of reconstructing it. `platform` is the older spelling and is
#             still accepted.
#   dev       `target/dev-home`, the sandbox `just dev` runs in.
#   ctr       `target/ctr-home`, the container's own sandbox, and this script's default: it is where
#             `nekotui zapret exit up|down|status` keeps its bundles, so a catalog the exits read has
#             to be the one those commands read.
#   <path>    anything else is a directory.
#
# Only `import`, `pack-install`, `pack-install-bobr` and `import-suppliers`,
# `dns-setup` and
# `nekotui` use it. The other commands are about the *ecosystem* — the carrier and the image — which
# has no home: a docker image is global to the daemon, so `build` writes its receipt into this script's
# own default and nothing about the image belongs to a run. `dns-setup` is the mixed case and worth
# naming: the **image** it fetches is global like the zapret one, but the seed config it writes is a
# file in a run, so it takes a home for that half and leaves the other half to the daemon.
#
# **The catalog lives beside the database, and that is the whole answer to "where do the strategies
# go".** The product resolves both from one place — `<data dir>/catalog-v1.sqlite3` and
# `<data dir>/zapret-catalog/` — so the strategy rows, the asset bytes and every other table share a
# directory: one directory to back up, one to move, one to remove, and no way for the two to be
# separated by a path that only one of them was told about. That failure is not hypothetical here
# ("two different directories are two machines that look like one"), and it is why the catalog sits
# under the *data* directory rather than next to `bin/`: the install root is read-only for a packaged
# install while importing a `.bat` must write the assets it references.
#
# Environment (all optional): NEKOTUI_CTR_RUNTIME, NEKOTUI_CTR_IMAGE, NEKOTUI_CTR_STATE,
# NEKOTUI_CTR_TOOLS, NEKOTUI_CTR_HOME, NEKOTUI_CTR_BIN, NEKOTUI_CTR_TAG, NEKOTUI_CTR_RESOLVER,
# NEKOTUI_CTR_RESOLVER_PORT, NEKOTUI_CTR_PROBE_IMAGE, NEKOTUI_CTR_PROBE_PEER.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

# An already-built product binary for the catalog/DNS steps. Empty means `cargo run`, which is always
# the source tree's own binary; the override is for a packaged flow that has a release executable and
# no reason to rebuild the workspace just to import the committed corpus.
product_bin=${NEKOTUI_CTR_BIN:-}

# Several commands here run `cargo run -p nekotui …`, so the toolchain has to be on PATH even when
# this script was started from a shell that predates the rustup install (Windows); see
# `scripts/lib/toolchain.sh`.
. "$root/scripts/lib/toolchain.sh"

runtime=${NEKOTUI_CTR_RUNTIME:-}
image=${NEKOTUI_CTR_IMAGE:-nekotui-zapret-exit:latest}
# The published image (`containers.yml`, ADR-0259). There is no owner/repository written here: the
# installer passes the exact reference in `NEKOTUI_CTR_PUBLISHED_IMAGE`, and a checkout derives it
# from `origin`. `pull` refuses rather than guessing when neither is available.
published_image=${NEKOTUI_CTR_PUBLISHED_IMAGE:-}
# `NEKOTUI_CTR_HOME` names a **home** (see "Where the catalog goes" in the header). Two of the three
# names are
# directories this script can compute; `package` is not a path at all, and that asymmetry is the whole
# reason a home is named rather than spelled: in that home the product resolves its own layout and the
# script asks it where things went (`product_path`), because a script that reconstructed the
# platform's directories would be a second opinion about a decision the product already made, and the
# two would drift.
#
# The default is `ctr` rather than the `package` the recipes pass, and deliberately: `build`,
# `doctor` and `status` are about the ecosystem — the carrier and the image — and a docker image is
# global to the daemon, so they need a *state* directory and no home. Defaulting them to the platform
# layout would make `sh scripts/zapret-ctr.sh build` fail on a machine that has no reason to fail.
home_name=${NEKOTUI_CTR_HOME:-ctr}
case "$home_name" in
    package | platform) platform_paths=1; home="" ;;
    dev) platform_paths=0; home=target/dev-home ;;
    ctr) platform_paths=0; home=target/ctr-home ;;
    *) platform_paths=0; home=$home_name ;;
esac
# The home as it is named in a message. `platform` is the older spelling of `package` and is reported
# under the name the recipes use, so that a reader does not have to hold two vocabularies.
case "$home_name" in
    platform) home_name=package ;;
esac
# The state directory is the **product's** `AppPaths::zapret_ctr_dir()` — `<data dir>/zapret-ctr`,
# which under `NEKOTUI_HOME` is `<home>/data/zapret-ctr`. It is derived from `$home` rather than
# spelled out so that the two cannot disagree about where the bundles are: a script that wrote
# somewhere else would produce an exit the product cannot see, which reads exactly like "the exit did
# not start". In the `package` home it is empty, because the platform layout is not `<home>/data` and
# guessing it is the drift described above; `require_state_dir` refuses the commands that would need
# it, and `product_path zapret-ctr` is how a caller that needs the real path gets it.
if [ "$platform_paths" = 1 ]; then
    state=${NEKOTUI_CTR_STATE:-}
else
    state=${NEKOTUI_CTR_STATE:-$home/data/zapret-ctr}
fi
tools=${NEKOTUI_CTR_TOOLS:-target/nekotui-ctr}
# `NEKOTUI_CTR_RESOLVER` and `NEKOTUI_CTR_RESOLVER_PORT` are deliberately **not** read here. They
# describe how an exit resolves names, which is a decision the product makes when it renders the
# container's `sing-box` document — so the script would only be holding a copy that could disagree.
# They pass through the environment to `nekotui` untouched; the defaults live in `ExitNetwork`.
probe_image=${NEKOTUI_CTR_PROBE_IMAGE:-alpine:3.20}
probe_peer=${NEKOTUI_CTR_PROBE_PEER:-1.1.1.1:80}
context="$state/image"

say() { printf '%s\n' "$*"; }
ok() { printf 'ok       %s\n' "$*"; }
warn() { printf 'warning  %s\n' "$*"; }
die() { printf 'error    %s\n' "$*" >&2; exit 1; }

# Refuse a command that needs a state directory while the `package` home is in force.
#
# `build` stages a context and writes `image.stamp` under the state directory, and `doctor`/`status`
# read that receipt; none of those paths is the script's to invent for the platform layout. Said once
# here rather than inline in four commands.
require_state_dir() {
    [ "$platform_paths" = 0 ] || die "'$command' needs a state directory and the '$home_name' home \
has none: pass 'dev', 'ctr' or a directory instead, or keep 'package' for 'import' and 'nekotui' — the \
catalog is the one thing an installed app reads out of its own home"
}

# Run a product command against the home `NEKOTUI_CTR_HOME` names.
#
# In the `package` home `NEKOTUI_HOME` is **unset** rather than set to something empty: an empty value
# is a path, not "no home" (`AppPaths::resolve` treats it as `Some("")`), and the product would
# resolve it instead of falling back to the platform's application directories.
# Run the product itself — `cargo run` by default, or a prebuilt executable from `NEKOTUI_CTR_BIN`.
run_product() {
    if [ -n "$product_bin" ]; then
        [ -x "$product_bin" ] || die "NEKOTUI_CTR_BIN is not executable: $product_bin"
        "$product_bin" "$@"
    else
        cargo run -p nekotui --locked -q -- "$@"
    fi
}

in_home() {
    if [ "$platform_paths" = 1 ]; then
        unset NEKOTUI_HOME
        run_product "$@"
    else
        NEKOTUI_HOME="$home" run_product "$@"
    fi
}

# One directory the **product** resolves, asked rather than guessed: `product_path db` prints the
# database's path, `product_path zapret-catalog` the asset catalog's.
#
# This is the fix for the report that produced the named homes — "no strategies in the virtual group"
# after `just package-macos` and `just zapret-ctr-setup` — because the *symptom* was that the catalog
# had been written into a home nothing read, and nothing said where it went. Asking the product makes
# the answer true by construction: the path printed is the path the same binary will open.
#
# `paths` emits `key=value` lines, the same shape `carrier_net_health` uses, so the parse is the same
# one-liner. It is called only by `import` and `nekotui`, never by `doctor`: this runs the product,
# and `doctor` must not need a compiled workspace to answer whether the machine can run an exit.
product_path() {
    in_home paths | sed -n "s/^$1=//p" | head -1
}

# Say which home is in force. Printed by the two commands that use one, and printed *before* the work
# rather than after: the report this answers was a catalog written into a home nothing read, and a
# line naming the home is what turns that from a mystery into a message.
describe_home() {
    if [ "$platform_paths" = 1 ]; then
        say "home     package — the platform's own application directories"
    else
        say "home     $home_name — $home"
    fi
}

# The state directory as an absolute path, which is what a bind mount needs.
abs_state() {
    case "$state" in
        /*) printf '%s' "$state" ;;
        *) printf '%s' "$PWD/$state" ;;
    esac
}

# ---------------------------------------------------------------------------------------------
# The carrier
# ---------------------------------------------------------------------------------------------

# The container runtime to drive: an explicit choice, else whichever CLI is present.
find_runtime() {
    if [ -n "$runtime" ]; then
        command -v "$runtime" >/dev/null 2>&1 || die "$runtime is not on PATH"
        return 0
    fi
    for candidate in docker podman; do
        if command -v "$candidate" >/dev/null 2>&1; then
            runtime=$candidate
            return 0
        fi
    done
    die "no container runtime found: install docker (on macOS with Colima, not Docker Desktop — see 'doctor')"
}

# Run one command with a budget, in tenths of a second, and report whether it finished.
#
# `timeout` is not on a default macOS install, so the budget is a background job with a bounded wait
# rather than another tool to require. Output is discarded: every caller here is a probe or a repair
# whose result is a status, and the caller prints its own message. On expiry the command is killed
# and this returns 1, so a CLI that never answers is a *failure* the caller can act on instead of a
# hang the user watches. The common case costs one spawn: the loop's first `kill -0` finds the
# process gone and `wait` returns its status.
run_bounded() {
    run_bounded_budget=$1
    shift
    case $run_bounded_budget in
        '' | *[!0-9]*) run_bounded_budget=100 ;;
    esac
    "$@" >/dev/null 2>&1 &
    run_bounded_pid=$!
    run_bounded_waited=0
    while kill -0 "$run_bounded_pid" 2>/dev/null; do
        if [ "$run_bounded_waited" -ge "$run_bounded_budget" ]; then
            kill "$run_bounded_pid" 2>/dev/null || true
            wait "$run_bounded_pid" 2>/dev/null || true
            return 1
        fi
        sleep 0.1
        run_bounded_waited=$((run_bounded_waited + 1))
    done
    wait "$run_bounded_pid"
}

# Whether the daemon answers. A CLI without a daemon is the state a fresh install is in, and saying
# so is more useful than letting every later command fail with a socket error.
#
# **Bounded**, because the fault this script repairs has a shape in which the CLI does not fail fast.
# When the carrier's VM dies while its host agent's port forwarder survives, that forwarder still
# owns the Unix socket, still accepts the connection, and then holds it open with nothing behind it:
# `docker info` does not return an error, it waits — measured at over seven minutes on this machine.
# A check that can wait forever turns the one diagnosis that needs it into a hang. Ten seconds is the
# budget, and `scripts/test-colima-recovery.sh` may lower it so the bound can be driven in half a
# second instead of waiting out the real ten; nothing else sets it.
daemon_answers() {
    run_bounded "${NEKOTUI_CTR_DAEMON_BUDGET:-100}" "$runtime" info
}

# Whether the daemon answers — or can be made to answer by the one recovery this script knows.
#
# `daemon_answers` first, because that is the ordinary case (a fresh install, a VM nobody started)
# and it must cost exactly one `docker info`.
#
# The recovery exists for a fault this machine actually had, on macOS with Colima: the carrier's VM
# dies while the host agent that owns it keeps running. Lima then still reports the instance as
# `Running`, the forwarded SSH port still accepts a connection, and `colima status` fails with
# `error retrieving current runtime: empty value` — the daemon socket is the only thing that is
# silent. Every command downstream reports "the daemon is not answering" and advises
# `colima start`, which cannot help: Colima believes the VM is up, so its own status call fails and
# it will not start one until the instance has been killed first. The advice the doctor printed was
# therefore advice this machine could not follow.
#
# All three conditions are required, in this order, because the cheap failure (no VM at all, or one
# that is merely stopped) is what the printed advice already covers, while restarting a carrier that
# is healthy would be this script doing what `cmd_carrier` says it does not do:
#
#   1. the daemon does not answer                — the symptom, and the only one that is cheap;
#   2. Lima reports an instance                   — there is a carrier here to recover at all;
#   3. that instance's guest answers nothing on SSH — it is dead, not slow and not busy.
#
# With all three, the instance is stopped with `-f` and started again. With 1 and 2 but a guest that
# answers, nothing is touched: the daemon has some other cause and the printed advice stands.
#
# Every step that touches the guest or the daemon is **bounded** (`run_bounded`), for the reason
# `daemon_answers` gives: against a forwarder whose VM is dead these calls do not fail, they wait.
# And the two slow ones announce themselves first, because a doctor that falls silent for a minute is
# indistinguishable from a doctor that has hung — which is exactly how this recovery was first
# reported to us. A line that says what is happening turns a perceived hang into a wait.
#
# `colima start` needs no flags here on purpose: the recommended ones (`--vm-type vz`,
# `--network-address`, `--network-preferred-route`) are one-time settings and this profile already
# carries them in `colima.yaml`, so a plain start reproduces them rather than overriding them.
#
# There is no PowerShell twin. Colima does not exist on Windows, where the daemon is Docker Desktop
# or the WSL distribution this script's `carrier` half already knows, and a recovery for a platform
# nobody is on would be an untested branch in both files instead of one in the only file that needs it.
ensure_daemon() {
    daemon_answers && return 0

    [ "$(uname -s)" = "Darwin" ] || return 1
    command -v colima >/dev/null 2>&1 || return 1
    command -v limactl >/dev/null 2>&1 || return 1

    # Lima reads `LIMA_HOME`, and Colima keeps its instances under `.colima/_lima` rather than
    # `~/.lima`: without this, `limactl` reports no instance at all and condition 2 never holds.
    lima_home=${LIMA_HOME:-"$HOME/.colima/_lima"}
    [ -d "$lima_home" ] || return 1

    say "         the daemon is silent; checking the carrier's VM (every step is bounded)…"

    # `<name> <status>`, first line. Instance names are file names, so the split on the first space
    # is exact, and a `limactl` that fails leaves both halves empty rather than half an answer.
    # `list` reads local state and is deliberately not bounded: it is the one call here that cannot
    # reach a dead guest, and bounding it would only add a background job to a `printf`.
    instance_status=$(LIMA_HOME="$lima_home" limactl list --format '{{.Name}} {{.Status}}' 2>/dev/null | sed -n '1p')
    instance=${instance_status%% *}
    status=${instance_status#* }
    [ -n "$instance" ] || return 1

    # Condition 3. Ten seconds: an SSH handshake against a live forwarder either completes or does
    # not, and one that never does is the same fault as everything else here.
    if run_bounded "${NEKOTUI_CTR_GUEST_BUDGET:-100}" env LIMA_HOME="$lima_home" limactl shell "$instance" -- true; then
        return 1
    fi

    if [ "$status" = "Running" ]; then
        how="'$instance' was reported running while its guest answered nothing"
        did="stopped it with 'limactl stop -f' and started it again"
    else
        how="its VM was not running (status: ${status:-unknown})"
        did="started it again"
    fi
    # The guest answers nothing, so the instance is unusable whatever its state file says, and a
    # plain `colima start` refuses while the file says `Running`. On an instance that is already
    # stopped the forced stop is a no-op whose error is ignored — which is what lets one path cover
    # both the corpse and the merely-off carrier.
    run_bounded 300 env LIMA_HOME="$lima_home" limactl stop -f "$instance" || true
    say "         restarting '$instance' — 'colima start' may take a minute and prints nothing here"
    run_bounded "${NEKOTUI_CTR_START_BUDGET:-1200}" colima start || return 1
    daemon_answers || return 1

    ok "recovered the carrier: $how"
    say "         $did; the daemon answers now"
}

# The daemon's architecture, normalised to a Rust target triple.
#
# Taken from the **daemon**, not from `uname`: the container runs on the carrier's kernel, and on a
# remote or VM-backed daemon those differ. This is the §3.4 trap — on Apple Silicon the container is
# `linux/arm64` while the host's own engine is a Darwin binary, and fetching the wrong one produces an
# image whose `nfqws` cannot execute.
carrier_target() {
    arch=$("$runtime" info --format '{{.Architecture}}' 2>/dev/null || true)
    case "$arch" in
        aarch64|arm64) echo "aarch64-unknown-linux-gnu" ;;
        x86_64|amd64) echo "x86_64-unknown-linux-gnu" ;;
        *) die "the daemon reports an architecture this script does not know: ${arch:-<none>}" ;;
    esac
}

# The carrier's own route to the outside, when the carrier is one we can introspect.
#
# This is the verdict's *other* piece of evidence and it is deterministic where the socket probe is
# statistical: Colima with `--network-preferred-route` sends the VM's traffic out `col0` (vzNAT, a
# kernel NAT), and without it out `eth0` (Lima's user-v2, a userspace stack). Printing it means a
# failing probe can be explained rather than only reported.
carrier_route() {
    if command -v colima >/dev/null 2>&1 && colima status >/dev/null 2>&1; then
        colima ssh -- ip route get 1.1.1.1 2>/dev/null | head -1
    elif command -v limactl >/dev/null 2>&1; then
        limactl shell --true 2>/dev/null >/dev/null || return 0
        limactl shell -- ip route get 1.1.1.1 2>/dev/null | head -1
    fi
}

# How many host sockets point at `peer` (host:port).
#
# `lsof` is the only tool that is present on both targets by default — `ss` is Linux-only and `netstat`
# is gone from modern macOS — so it is tried first and `ss` is the fallback for a Linux box without it.
# Neither needs root for this: the process that owns the socket on a proxying carrier is the
# user-launched VM helper (`limactl`, `com.docker.backend`), which runs as the invoking user.
host_sockets_to() {
    peer=$1
    if command -v lsof >/dev/null 2>&1; then
        lsof -nP -iTCP 2>/dev/null | grep -cF "$peer" || true
    elif command -v ss >/dev/null 2>&1; then
        ss -tn 2>/dev/null | grep -cF "$peer" || true
    else
        echo "-1"
    fi
}

# Does the carrier forward at L3?
#
# Returns 0 (forwards), 1 (proxies), 2 (could not tell). The probe is the verdict's, made repeatable:
#
#   * a container holds a TCP connection to a well-known peer. It holds it with a FIFO rather than
#     with `/dev/zero`, because writing to a real server makes it close the connection and a closed
#     connection proves nothing — the peer here is an HTTP port that waits for a request that never
#     comes, so the connection stays ESTABLISHED for as long as the probe needs;
#   * the host is asked for sockets to that same peer, before and after.
#
# A rise means the carrier opened the connection **itself**, which is exactly the userspace stream
# proxy that makes desynchronisation impossible. The baseline is subtracted rather than assumed zero,
# because a desktop that already talks to the peer (a browser using the same resolver, say) would
# otherwise be reported as a broken carrier.
probe_forwarding() {
    before=$(host_sockets_to "$probe_peer")
    if [ "$before" = "-1" ]; then
        return 2
    fi

    name="nekotui-ctr-probe-$$"
    "$runtime" rm -f "$name" >/dev/null 2>&1 || true
    if ! "$runtime" run -d --name "$name" "$probe_image" sh -c "
            peer_host=\${1%%:*}
            peer_port=\${1##*:}
            mkfifo /tmp/hold
            nc \"\$peer_host\" \"\$peer_port\" < /tmp/hold > /dev/null 2>&1 &
            exec 3> /tmp/hold
            sleep 30
        " sh "$probe_peer" >/dev/null 2>&1; then
        "$runtime" rm -f "$name" >/dev/null 2>&1 || true
        return 2
    fi

    sleep 4
    held=$("$runtime" exec "$name" sh -c 'grep -c "" /proc/net/tcp' 2>/dev/null || echo 0)
    during=$(host_sockets_to "$probe_peer")
    "$runtime" rm -f "$name" >/dev/null 2>&1 || true

    if [ "$held" -le 1 ]; then
        # The probe container never established anything, so the measurement is about the peer or the
        # network rather than about the carrier. Saying "unknown" is the honest answer.
        return 2
    fi
    if [ "$during" -gt "$before" ]; then
        return 1
    fi
    return 0
}

# Whether the carrier can see the state directory through a bind mount.
#
# This is a second, independent requirement, and it fails **silently**: for a host path the carrier
# does not share, Docker creates an empty directory inside the container instead of refusing the
# mount. The exit then starts with no `argv.txt` — or, worse, with a stale one from a path that *is*
# shared — and the failure surfaces as "the strategy is not doing anything" rather than as a mount
# error. Measured on Colima: `$HOME` is shared and `/tmp` is not, which is why the state directory
# lives under the repository rather than in a temporary directory.
probe_sharing() {
    dir=$(abs_state)
    mkdir -p "$dir"
    marker="$dir/.mount-probe"
    printf 'nekotui\n' > "$marker"
    seen=$("$runtime" run --rm -v "$dir:/probe:ro" "$probe_image" \
        sh -c 'cat /probe/.mount-probe 2>/dev/null' 2>/dev/null || true)
    rm -f "$marker"
    [ "$seen" = "nekotui" ]
}

# ---------------------------------------------------------------------------------------------
# The carrier's own network — the machine the daemon actually runs on
# ---------------------------------------------------------------------------------------------
#
# # Why this section exists, and the failure that put it here
#
# Every check above this line answers a question about a *different* network from the one the build
# uses. `probe_forwarding` asks about the container network, `probe_sharing` about bind mounts, and the
# host's own `curl` about the host. The registry, though, is fetched by the **daemon**, and the daemon
# is not a host process on either desktop platform: on macOS it is a Linux VM (Colima, or Lima under
# something else), on Windows it is Docker Desktop's or WSL2's.
#
# The gap was not theoretical. A machine reported `docker build` dying with
#
#     failed to resolve source metadata for docker.io/library/debian:bookworm-slim:
#     proxyconnect tcp: dial tcp 192.168.5.2:54245: connect: connection refused
#
# while `doctor` said the machine could run an exit and the host could reach the registry perfectly
# well. Two faults, both inside the VM, neither visible from outside it:
#
# 1. **A proxy pinned at boot that no longer exists.** Lima copies the host's `*_proxy` variables into
#    the VM when it starts — into `/etc/environment` and into `/etc/docker/daemon.json` — rewriting a
#    loopback address to the host-gateway one. The port is whatever the host's proxy happened to be
#    listening on that day, and a session-scoped proxy port changes; the pinned value cannot follow it.
#    `192.168.5.2` is the host *as the VM sees it*, so the address looked plausible and the port was
#    simply gone.
#
# 2. **A dangling `/etc/resolv.conf`.** A stock Debian/Ubuntu image points `/etc/resolv.conf` at
#    systemd-resolved's stub, and **systemd-resolved does not run under Lima**, so the symlink resolves
#    to nothing and the VM has no resolver at all. This is invisible while a proxy is configured (a
#    proxy resolves names on its client's behalf) and fatal the moment it is not — which is why the two
#    faults together read as one.
#
# So the daemon's own network is probed and, where it is wrong, repaired. The repair touches **only**
# the daemon's proxy and DNS: never the VM's network mode, never a route, never `--network host`,
# nothing that reaches the container's netns. The routing mechanism the exit depends on — a real L3
# path, which `probe_forwarding` measures — is a property of how the VM was *started*, and this script
# does not start VMs.

# Which VM the daemon runs in, when it is one this script can reach into.
carrier_vm_kind() {
    if command -v colima >/dev/null 2>&1 && colima status >/dev/null 2>&1; then
        printf 'colima'
    elif command -v limactl >/dev/null 2>&1 && limactl shell --true >/dev/null 2>&1; then
        printf 'lima'
    fi
}

# Write a script from stdin to a scratch file, and print the file's path.
#
# The scripts below run on **another machine**, and the way they get there matters. Piping them into
# `sh -s` is the obvious thing and it is wrong: a shell reading its program from stdin shares that one
# stream with every heredoc inside it, so the repair script's own `python3 - <<'PY'` block desynchronises
# the reader. The failure is not an error but a **truncation** — the proxy removal ran, the resolver
# repair did not, and the machine was left half-fixed with the output saying otherwise. That was
# measured, not reasoned about; hence a file.
carrier_net_scratch() {
    file=$(mktemp 2>/dev/null) || file="/tmp/nekotui-ctr-net-$$"
    cat > "$file"
    printf '%s' "$file"
}

# Run a script on the machine that owns the daemon's network, fed on **stdin**.
#
# The fallback arm is the daemon that runs on the host — a native Linux `dockerd` — where "another
# machine" is simply here.
carrier_net_run() {
    carrier_net_exec "" "$1"
}

# The same, as root: the two files that need repairing are root-owned, and so is the daemon.
#
# `sudo -n` locally rather than `sudo`, so a machine with no passwordless sudo fails here rather than
# blocking on a prompt inside a script that is supposed to run unattended.
carrier_net_root() {
    carrier_net_exec "sudo" "$1"
}

carrier_net_exec() {
    as_root=$1
    file=$2
    remote=/tmp/nekotui-ctr-net.sh
    case "$(carrier_vm_kind)" in
        colima)
            colima ssh -- sh -c "cat > $remote" < "$file" 2>/dev/null || return 1
            colima ssh -- $as_root sh "$remote" 2>/dev/null
            ;;
        lima)
            limactl shell -- sh -c "cat > $remote" < "$file" 2>/dev/null || return 1
            limactl shell -- $as_root sh "$remote" 2>/dev/null
            ;;
        *) $as_root sh "$file" ;;
    esac
}

# Whether this script can repair the daemon's network at all, and why not when it cannot.
carrier_net_repairable() {
    case "$(carrier_vm_kind)" in
        colima|lima) return 0 ;;
    esac
    if [ "$(uname -s)" = "Linux" ]; then
        sudo -n true >/dev/null 2>&1
        return $?
    fi
    return 1
}

# The base image the build needs, taken from the Dockerfile rather than repeated here.
#
# It is the registry request that matters: everything else the build does is local once the engines
# are fetched, so this one line is the whole of the build's dependence on the network.
build_base_image() {
    sed -n 's/^FROM[[:space:]][[:space:]]*\([^[:space:]]*\).*/\1/p' packaging/zapret-ctr/Dockerfile | tail -1
}

# Can the **daemon** reach the registry?
#
# Asked by making the daemon do it. `docker manifest inspect` would be a *client* call — it uses the
# host's network and would have passed on the broken machine — and there is no `docker info` field for
# this, so the probe is the real request. It is also the cheapest honest one: a manifest check when the
# base image is already local, and the download the build needs anyway when it is not.
#
# Returns 0 (reached), 1 (did not), 2 (could not tell).
carrier_registry_ok() {
    base=$(build_base_image)
    [ -n "$base" ] || return 2
    "$runtime" pull "$base" >/dev/null 2>&1
}

# What the daemon's machine looks like, as `key=value` lines.
#
# Four facts, and each is one of the two faults above or the check that they are gone. Printed as
# lines rather than composed into a sentence so the caller decides what is a warning and what is not —
# a host with a proxy that *works* is a perfectly ordinary machine.
carrier_net_health() {
    file=$(carrier_net_scratch <<'CARRIER_NET'
proxy=$(grep -hoE '"(https?)-proxy"[[:space:]]*:[[:space:]]*"[^"]*"' /etc/docker/daemon.json 2>/dev/null \
    | head -1 | sed 's/.*"\(http[^"]*\)".*/\1/')
if [ -z "$proxy" ]; then
    proxy=$(grep -hoE 'https?_proxy=[^ ]+' /etc/environment 2>/dev/null | head -1 | cut -d= -f2-)
fi
echo "proxy=$proxy"
if [ -n "$proxy" ]; then
    if command -v curl >/dev/null 2>&1; then
        # From *here*, which is the only place the question means anything: the host's `127.0.0.1` and
        # this machine's view of the host are different addresses.
        if curl -sS -o /dev/null --max-time 5 -x "$proxy" http://1.1.1.1/ >/dev/null 2>&1; then
            echo "proxy_reachable=yes"
        else
            echo "proxy_reachable=no"
        fi
    else
        echo "proxy_reachable=unknown"
    fi
fi
if [ -L /etc/resolv.conf ] && [ ! -e /etc/resolv.conf ]; then
    echo "resolv=dangling"
elif [ -e /etc/resolv.conf ]; then
    echo "resolv=ok"
else
    echo "resolv=missing"
fi
if getent hosts registry-1.docker.io >/dev/null 2>&1; then
    echo "dns=ok"
else
    echo "dns=no"
fi
exit 0
CARRIER_NET
)
    carrier_net_run "$file"
    rm -f "$file"
}

# One value out of a [`carrier_net_health`] report: `carrier_net_value proxy "$health"`.
carrier_net_value() {
    printf '%s\n' "$2" | sed -n "s/^$1=//p" | head -1
}

# Put the daemon's machine back the way the build needs it, and report what was done on stdout.
#
# Idempotent and conservative: it removes a proxy that does not answer and repairs a resolver that
# resolves nothing, and it does **nothing at all** to a machine whose proxy works. A working proxy is
# left exactly where it is, because on a network that genuinely needs one the proxy is the only reason
# the build works, and removing it would trade one failure for another.
#
# Nothing is removed without a copy being kept first, and the copy is named on the way out: this edits
# files a user never wrote, on a machine the user may not think of as theirs, and a repair that cannot
# be undone is not a repair.
carrier_net_repair() {
    file=$(carrier_net_scratch <<'CARRIER_REPAIR'
changed=0
bak=/root/nekotui-ctr-repair-$(date +%Y%m%d-%H%M%S)

proxy=$(grep -hoE '"(https?)-proxy"[[:space:]]*:[[:space:]]*"[^"]*"' /etc/docker/daemon.json 2>/dev/null \
    | head -1 | sed 's/.*"\(http[^"]*\)".*/\1/')
if [ -z "$proxy" ]; then
    proxy=$(grep -hoE 'https?_proxy=[^ ]+' /etc/environment 2>/dev/null | head -1 | cut -d= -f2-)
fi

dead_proxy=0
if [ -n "$proxy" ]; then
    if command -v curl >/dev/null 2>&1 \
        && curl -sS -o /dev/null --max-time 5 -x "$proxy" http://1.1.1.1/ >/dev/null 2>&1; then
        echo "kept     the proxy $proxy, which answers"
    else
        dead_proxy=1
    fi
fi

if [ "$dead_proxy" = 1 ]; then
    mkdir -p "$bak"
    cp /etc/environment "$bak/" 2>/dev/null || true
    cp /etc/docker/daemon.json "$bak/" 2>/dev/null || true
    echo "removed  the proxy $proxy, which does not answer from this machine"
    # Lima's block, then anything that survived outside it — a proxy assignment is recognisable on its
    # own, and leaving one behind would leave the fault in place with the report saying otherwise.
    sed -i '/^#LIMA-START$/,/^#LIMA-END$/d' /etc/environment 2>/dev/null || true
    sed -i -e '/^[Hh][Tt][Tt][Pp][Ss]*_[Pp][Rr][Oo][Xx][Yy]=/d' \
           -e '/^[Nn][Oo]_[Pp][Rr][Oo][Xx][Yy]=/d' /etc/environment 2>/dev/null || true
    if command -v python3 >/dev/null 2>&1; then
        python3 /tmp/nekotui-ctr-daemon-json.py 2>/dev/null || true
    else
        # The daemon writes this object pretty-printed, so a range delete over it is enough when there
        # is no interpreter to parse it with.
        sed -i '/"proxies"[[:space:]]*:/,/^[[:space:]]*}/d' /etc/docker/daemon.json 2>/dev/null || true
    fi
    changed=1
fi

dangling=0
if [ -L /etc/resolv.conf ] && [ ! -e /etc/resolv.conf ]; then
    mkdir -p "$bak"
    ln -sfn "$(readlink /etc/resolv.conf)" "$bak/resolv.conf.symlink" 2>/dev/null || true
    echo "removed  the dangling /etc/resolv.conf -> $(readlink /etc/resolv.conf 2>/dev/null)"
    rm -f /etc/resolv.conf
    dangling=1
    changed=1
fi

if [ "$dangling" = 1 ] || [ ! -e /etc/resolv.conf ]; then
    # Every default gateway this machine has, then a public resolver. Both gateways answer under
    # Colima — the Lima host-gateway and the bridge — and glibc reads at most three nameservers, which
    # is why the list is capped rather than extended.
    gateways=$(ip route show default 2>/dev/null | awk '{print $3}' | sort -u | head -2)
    : > /etc/resolv.conf
    for gateway in $gateways; do
        printf 'nameserver %s\n' "$gateway" >> /etc/resolv.conf
    done
    printf 'nameserver 1.1.1.1\n' >> /etc/resolv.conf
    echo "wrote    /etc/resolv.conf with $(tr '\n' ' ' < /etc/resolv.conf)"
    changed=1
fi

if [ "$changed" = 1 ]; then
    # The daemon reads its proxy once, at start, so the file edit alone changes nothing.
    daemon_up=0
    if command -v systemctl >/dev/null 2>&1; then
        # `reset-failed` first, and this is not belt-and-braces: systemd refuses to start a unit that
        # has been restarted several times in quick succession ("Start request repeated too quickly",
        # `start-limit-hit`), and a repair that follows a repair is exactly that shape. Without this the
        # files come out right and the daemon comes out **down**, which is worse than either — and it
        # was measured, on the second consecutive repair.
        systemctl reset-failed docker >/dev/null 2>&1 || true
        systemctl restart docker >/dev/null 2>&1 || true
        i=0
        while [ "$i" -lt 30 ]; do
            if docker info >/dev/null 2>&1; then break; fi
            sleep 1
            i=$((i + 1))
        done
        if docker info >/dev/null 2>&1; then
            daemon_up=1
            echo "restarted the daemon"
        else
            # The distinction the caller needs: the files were repaired and the daemon did not come
            # back. Saying "repaired" here would be the report lying about the machine.
            echo "FAILED   the daemon did not come back: $(systemctl is-active docker 2>&1)"
            systemctl status docker --no-pager -n 6 2>&1 | sed 's/^/         /'
        fi
    else
        daemon_up=1
        echo "note     no systemctl here, so the daemon was not restarted"
    fi
    echo "backup=$bak"
    [ "$daemon_up" = 1 ] || exit 1
else
    echo "nothing to repair"
fi
exit 0
CARRIER_REPAIR
)
    # The `daemon.json` edit is a separate file because the repair script may not have a `python3` to
    # hand — and a repair that half-runs is the failure this whole section exists to avoid.
    python3_edit=$(carrier_net_scratch <<'DAEMON_JSON'
import json

path = "/etc/docker/daemon.json"
try:
    data = json.load(open(path))
except Exception:
    raise SystemExit(0)
if data.pop("proxies", None) is not None:
    with open(path, "w") as fh:
        json.dump(data, fh, indent=2)
        fh.write("\n")
DAEMON_JSON
)
    remote=/tmp/nekotui-ctr-daemon-json.py
    case "$(carrier_vm_kind)" in
        colima) colima ssh -- sh -c "cat > $remote" < "$python3_edit" 2>/dev/null || true ;;
        lima) limactl shell -- sh -c "cat > $remote" < "$python3_edit" 2>/dev/null || true ;;
        *) cp "$python3_edit" "$remote" 2>/dev/null || true ;;
    esac
    rm -f "$python3_edit"

    carrier_net_root "$file"
    rm -f "$file"
}

# ---------------------------------------------------------------------------------------------
# doctor
# ---------------------------------------------------------------------------------------------

cmd_doctor() {
    require_state_dir
    say "zapret container exit — what this machine can do"
    say ""

    if [ -n "$runtime" ] && ! command -v "$runtime" >/dev/null 2>&1; then
        die "$runtime is not on PATH"
    fi
    if [ -z "$runtime" ]; then
        for candidate in docker podman; do
            command -v "$candidate" >/dev/null 2>&1 && runtime=$candidate && break
        done
    fi
    if [ -z "$runtime" ]; then
        warn "no container runtime: neither docker nor podman is on PATH"
        say ""
        say "advice   install one and re-run this command. On macOS that is Colima, not Docker"
        say "         Desktop: 'brew install colima' then"
        say "         'colima start --vm-type vz --network-address --network-preferred-route'."
        say "         Docker Desktop is measured not to work (verdict §3), and podman machine uses"
        say "         the same userspace stack, so it does not help either."
        return 1
    fi
    ok "runtime: $runtime ($("$runtime" --version 2>/dev/null | head -1))"

    if ! ensure_daemon; then
        warn "the $runtime daemon is not answering"
        say ""
        say "advice   start it. With Colima the flags matter:"
        say "         colima start --vm-type vz --network-address --network-preferred-route"
        return 1
    fi
    ok "daemon: $("$runtime" info --format '{{.ServerVersion}} · {{.OperatingSystem}} · {{.Architecture}}' 2>/dev/null)"

    target=$(carrier_target)
    ok "engines: the container is Linux, so it needs $target (not this host's own engine)"

    route=$(carrier_route || true)
    if [ -n "$route" ]; then
        say "         carrier route: $route"
    fi

    say ""
    say "probing whether the carrier forwards at L3 (holding a connection to $probe_peer)…"
    verdict=0
    probe_forwarding || verdict=$?

    say ""
    case "$verdict" in
        0)
            ok "the carrier forwards at L3 — packets reach the wire as packets"
            say "         this is the requirement, and it is the one that decides whether the exit"
            say "         can desynchronise anything at all"
            ;;
        1)
            warn "the carrier TERMINATES the container's TCP in userspace and reopens it"
            say "         a host socket to $probe_peer appeared while the container held one, which"
            say "         means DPI sees the host's connection, not the container's: the desync inside"
            say "         the container does not exist."
            say ""
            say "advice   on macOS use Colima with a real route:"
            say "         colima stop && colima start --vm-type vz --network-address --network-preferred-route"
            say "         Docker Desktop cannot be fixed — all three of its network modes terminate"
            say "         (bridge, --network host, macvlan); podman machine uses the same stack."
            say "         On Windows the candidate is dockerd **inside** WSL2, not Docker Desktop."
            verdict=1
            ;;
        *)
            warn "could not tell whether the carrier forwards"
            say "         the probe container never established a connection to $probe_peer, so this"
            say "         says nothing about the carrier. Override the peer with"
            say "         NEKOTUI_CTR_PROBE_PEER=<host:port> and re-run."
            verdict=1
            ;;
    esac

    say ""
    if probe_sharing; then
        ok "state directory is shared with the carrier: $(abs_state)"
    else
        warn "the carrier cannot see $(abs_state) through a bind mount"
        say "         Docker creates an *empty* directory for a host path the carrier does not share"
        say "         rather than refusing the mount, so the exit would start with no command line and"
        say "         report a missing argv.txt instead of a mount error."
        say ""
        say "advice   put the state under your home directory. On Colima \$HOME is shared and /tmp is"
        say "         not; set NEKOTUI_CTR_STATE to a path under \$HOME."
        verdict=1
    fi

    say ""
    # The daemon's own network, which is the check this doctor was missing. Everything above measures
    # the *container* network or the host; the build fetches its base image from neither, and the
    # reported failure was exactly that gap — a VM whose daemon could not reach the registry on a host
    # that could.
    health=$(carrier_net_health || true)
    proxy=$(carrier_net_value proxy "$health")
    resolv=$(carrier_net_value resolv "$health")
    dns=$(carrier_net_value dns "$health")

    if [ -n "$proxy" ]; then
        if [ "$(carrier_net_value proxy_reachable "$health")" = "yes" ]; then
            ok "the daemon's proxy answers: $proxy"
        else
            warn "the daemon is configured to use $proxy, and it does not answer"
            say "         this is a proxy the VM was started with, copied in from this host's"
            say "         environment at boot. The host's proxy ports are per-session, so the pinned"
            say "         value cannot follow the port it names, and every registry request from the"
            say "         daemon then fails — which is what"
            say "         'proxyconnect tcp: dial tcp …: connect: connection refused' means."
            say ""
            say "advice   run 'zapret-ctr-repair', or just 'zapret-ctr-build', which repairs first"
            verdict=1
        fi
    else
        ok "the daemon has no proxy configured"
    fi

    case "$resolv" in
        dangling)
            warn "the daemon's machine has no resolver: /etc/resolv.conf is a dangling symlink"
            say "         a stock image points it at systemd-resolved's stub, and systemd-resolved does"
            say "         not run under Lima — so nothing in that machine can resolve a name. This is"
            say "         invisible while a proxy is configured, because a proxy resolves names for its"
            say "         client, and fatal the moment there is not one."
            say ""
            say "advice   run 'zapret-ctr-repair', or just 'zapret-ctr-build', which repairs first"
            verdict=1
            ;;
        missing)
            warn "the daemon's machine has no /etc/resolv.conf"
            say ""
            say "advice   run 'zapret-ctr-repair', or just 'zapret-ctr-build', which repairs first"
            verdict=1
            ;;
        *) [ "$dns" = "ok" ] || warn "the daemon's machine cannot resolve registry-1.docker.io" ;;
    esac

    say ""
    say "probing the daemon's own route to the registry (the base image, which the build needs)…"
    registry=0
    carrier_registry_ok || registry=$?
    case "$registry" in
        0) ok "the daemon reached the registry — it can fetch $(build_base_image)" ;;
        2) warn "could not tell whether the daemon can reach the registry" ;;
        *)
            warn "the daemon CANNOT reach the registry"
            say "         the base image $(build_base_image) could not be fetched, and that fetch is"
            say "         the whole of the build's dependence on the network. It is made by the"
            say "         daemon rather than by this host, so a host that can pull is not evidence."
            say ""
            say "advice   run 'zapret-ctr-repair'. If it reports nothing to repair, the daemon's"
            say "         machine has no route to the registry rather than a broken one. The container"
            say "         VM reaches the network through this host, so whatever tunnel the host needs"
            say "         to reach it — the TUN control, or the system VPN — has to be up before the"
            say "         base image can be fetched. A host that can pull is not evidence that the VM"
            say "         can: the two fail independently, and the host's own success is exactly what"
            say "         makes this read as a broken daemon. Bring the tunnel up and retry."
            verdict=1
            ;;
    esac

    say ""
    if [ -f "$state/image.stamp" ]; then
        ok "image: $image (built; stamp $(cat "$state/image.stamp"))"
    elif "$runtime" image inspect "$image" >/dev/null 2>&1; then
        warn "image: $image exists but carries no stamp from this script"
        say "         run 'zapret-ctr-build' so the image and the pinned binaries agree"
    else
        say "image    $image — not built yet (run 'zapret-ctr-build')"
    fi

    say ""
    if [ "$verdict" = 0 ]; then
        say "verdict  this machine can run a zapret exit; next is 'zapret-ctr-build'"
    else
        say "verdict  this machine cannot run a zapret exit as configured — see the advice above"
    fi
    return "$verdict"
}

# ---------------------------------------------------------------------------------------------
# repair
# ---------------------------------------------------------------------------------------------

# Fix the daemon's own network, so that the one network request the build makes can succeed.
#
# # Why this is a command and not only a step inside `build`
#
# Because it is the thing a user needs *after* a failure they did not cause and cannot see: the build
# dies inside the daemon, with a message about a `proxyconnect` to an address the user never wrote, and
# the natural next move is to ask the machine what is wrong. `build` runs this itself, so nobody has to
# know it exists — but a diagnostic that cannot be run on its own is not a diagnostic, and this one
# changes the machine, which is exactly the thing a user should be able to do deliberately rather than
# as a side effect of a build.
#
# What it will not do: it does not touch the container's netns, the VM's network mode, any route, or
# any `--network` flag. The routing the exit depends on is decided when the VM is *started*, and a
# script that silently restarted a VM with different flags would be breaking the very mechanism this
# tier is for. `doctor` measures that mechanism; this repairs only the daemon's proxy and resolver.
cmd_repair() {
    require_state_dir
    find_runtime
    say "repairing the container daemon's own network"
    say ""
    if ! ensure_daemon; then
        warn "the $runtime daemon is not answering, so there is nothing to probe through"
        say ""
        say "advice   start the container runtime, then re-run this"
        return 1
    fi

    if ! carrier_net_repairable; then
        warn "this script cannot repair the daemon's network on this machine"
        say "         the daemon is not one this script can reach into (no Colima or Lima VM, and no"
        say "         passwordless sudo on this host), so the files that need changing are not the"
        say "         script's to change."
        say ""
        say "advice   if the daemon runs in a VM, start that VM from a shell with no proxy variables"
        say "         set: the proxy Lima copies in is the fault. On Windows, Docker Desktop's proxy"
        say "         is in its own settings, not in a file this script can edit."
        return 1
    fi

    repaired=0
    carrier_net_repair || repaired=$?
    say ""

    # Verified with the same request the build makes, because "the files were edited" is not the
    # property anyone wants — "the daemon can fetch the base image" is.
    say "verifying with the request the build makes…"
    if carrier_registry_ok; then
        ok "the daemon reached the registry — run 'zapret-ctr-build'"
        return 0
    fi
    if [ "$repaired" != 0 ]; then
        warn "the repair left the $runtime daemon down"
        say "         its output above says why. Nothing can be built until it is back; the files"
        say "         this script edited are correct, and a copy of what they were is in the backup"
        say "         directory named above."
        return 1
    fi
    warn "the daemon still cannot reach $(build_base_image)"
    say "         the proxy and the resolver are now correct as far as this script can see, so the"
    say "         network the daemon sits on cannot reach docker.io at all."
    return 1
}

# ---------------------------------------------------------------------------------------------
# build
# ---------------------------------------------------------------------------------------------

# Fetch the carrier's Linux engines into the container tier's own tools root.
#
# A **separate root** rather than `target/nekotui-tools`, and that is not tidiness: both tiers fetch a
# file called `sing-box` (or `nfqws`) and would overwrite each other, so a second fetch would silently
# replace the first — the symptom would be the host tier's Linux/ Darwin binaries being exchanged.
# `NEKOTUI_TOOLS_DIR` moves the cache and its stamp together, which is why the two caches cannot be
# mistaken for one another.
#
# Both engine families are fetched, not one. `nfqws2` and the `lua/` directory it loads are one unit
# (ADR-0076): the engine resolves every `--lua-desync` name against those modules at start and does
# not complain when a name is missing, so a binary from one release with Lua from another is an
# engine that starts and desynchronises nothing. Fetching family 2 is therefore not optional for a
# user who only runs z1 — it is what makes the image able to answer a z2 exit at all, and the image
# is shared by every exit on the machine.
fetch_engines() {
    target=$1
    say "fetching the Linux engines for $target"
    NEKOTUI_TOOLS_DIR="$tools" cargo run -p xtask --locked -q -- zapret-engine --target "$target"
    NEKOTUI_TOOLS_DIR="$tools" cargo run -p xtask --locked -q -- zapret-engine --family 2 --target "$target"
    NEKOTUI_TOOLS_DIR="$tools" cargo run -p xtask --locked -q -- sing-box --target "$target"
    zapret2_lua_compat=$(cargo run -p xtask --locked -q -- zapret-lua-index --compat-only | tail -1)
    for binary in nfqws nfqws2 sing-box; do
        [ -x "$tools/bin/$binary" ] || die "$tools/bin/$binary was not fetched"
    done
    [ -d "$tools/zapret2/lua" ] || die "$tools/zapret2/lua was not fetched"
    # Six modules, and the count is asserted rather than globbed: an empty directory would otherwise
    # stage a context the Dockerfile accepts and the engine cannot use, because the compiler's
    # `--lua-init` paths would name files that are not there.
    lua_modules=$(find "$tools/zapret2/lua" -name '*.lua' | wc -l | tr -d ' ')
    [ "$lua_modules" = 6 ] || die "$tools/zapret2/lua holds $lua_modules modules, expected 6"
}

digest_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

# One digest standing for the whole `lua/` directory, over the files in sorted name order.
#
# It is part of the image cache key because the alternative is the failure ADR-0076 decision 3 names:
# a cache keyed on the engine digest alone would happily reuse an image whose Lua no longer matches
# the index this product's compiler was built against, and the engine would run the new Lua against
# the old index without ever saying so. Sorted because an unsorted walk would make the key depend on
# the filesystem's idea of directory order, which differs between a macOS host and a Windows one for
# no reason a user could see.
digest_of_lua_dir() {
    dir=$1
    if command -v sha256sum >/dev/null 2>&1; then
        find "$dir" -name '*.lua' -type f | LC_ALL=C sort | xargs sha256sum | sha256sum | cut -d' ' -f1
    else
        find "$dir" -name '*.lua' -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256 | cut -d' ' -f1
    fi
}

# Run the image's zapret2 engine and require the banner to report the pinned `lua_compat`.
#
# This is the one check that can only happen **here**: `nfqws2` is a Linux binary, so `xtask` on a
# macOS or Windows host verifies digests but cannot run it. Inside the image the platform is Linux by
# construction, so the banner is readable, and the number it prints is what ties the Lua the image
# carries to the Lua the product's compiler was built against (ADR-0076 decision 5).
#
# It is a build-time gate rather than a doctor's: an image whose engine disagrees with its own pin is
# not worth having, and the failure is legible at build time rather than at 2 a.m. in an exit.
verify_engine_banner() {
    image=$1
    banner=$("$runtime" run --rm --entrypoint /opt/zapret2/nfqws2 "$image" --version 2>&1 | head -3)
    case "$banner" in
        *lua_compat_ver\ *) ;;
        *)
            say "         the engine printed no banner: ${banner:-<nothing>}"
            return 1
            ;;
    esac
    case "$banner" in
        *"lua_compat_ver $zapret2_lua_compat"*)
            ok "zapret2 engine banner confirms lua_compat $zapret2_lua_compat"
            ;;
        *)
            say "         the engine reports a different Lua level than upstream/zapret2.toml pins:"
            say "         image: $(printf '%s' "$banner" | tr -d '\n')"
            say "         pinned: lua_compat=$zapret2_lua_compat"
            say "         every --lua-desync name this product compiled would resolve against a"
            say "         different Lua, silently. Rebuild after 'just zapret-ctr-setup'."
            return 1
            ;;
    esac
    return 0
}

# The GHCR reference a checkout publishes to, derived from `origin` rather than written here.
#
# A published subsystem bundle has no `.git`; its caller (`install.sh --subsystems`) always passes
# `NEKOTUI_CTR_PUBLISHED_IMAGE`, so this fallback exists for a developer running the script from a
# checkout. Guessing an owner would be worse than refusing: a wrong name is a pull failure with a
# misleading cause.
default_published_image() {
    command -v git >/dev/null 2>&1 || return 1
    origin=$(git config --get remote.origin.url 2>/dev/null) || return 1
    case "$origin" in
        https://github.com/*/*|http://github.com/*/*) repo=${origin#*github.com/} ;;
        git@github.com:*/*) repo=${origin#*github.com:} ;;
        ssh://git@github.com/*/*) repo=${origin#*github.com/} ;;
        *) return 1 ;;
    esac
    repo=${repo%.git}
    printf 'ghcr.io/%s/zapret-exit:latest\n' "$repo"
}

# Fetch the image the repository publishes instead of building one here.
#
# The published image is the same container contract as a local build, minus the engine bytes: it
# carries the pins and fetches the engines into the product's host-mounted cache on first start
# (ADR-0031, ADR-0259). This command is what `install.sh --subsystems` runs; `build` remains for a
# developer who changed the Dockerfile or wants the engines baked into the image.
#
# The reference is tagged as `$image` so the product keeps starting one name everywhere. A release tag
# is preferred, with `latest` as the caller's fallback — this function does not guess.
cmd_pull() {
    find_runtime
    ensure_daemon || die "the $runtime daemon is not answering; start it (on macOS: 'colima start')"
    ref=${1:-$published_image}
    if [ -z "$ref" ]; then
        ref=$(default_published_image) || die "the published image reference is unknown; set NEKOTUI_CTR_PUBLISHED_IMAGE or pass an image"
    fi
    say "pulling $ref"
    if "$runtime" image inspect "$ref" >/dev/null 2>&1; then
        say "using the local image $ref (no registry request)"
    else
        "$runtime" pull "$ref" || die "could not pull $ref; check that the container workflow published this tag"
    fi
    if [ "$ref" != "$image" ]; then
        "$runtime" tag "$ref" "$image"
    fi
    say "tagged  $ref -> $image"
    if "$runtime" image inspect "$image" >/dev/null 2>&1; then
        version=$("$runtime" image inspect "$image" \
            --format '{{index .Config.Labels "org.opencontainers.image.version"}}' 2>/dev/null || true)
        [ -n "$version" ] && say "version $version"
        say "the first exit fetches the pinned engines into the product's cache; later exits reuse them"
    fi
}

cmd_build() {
    require_state_dir
    find_runtime
    ensure_daemon || die "the $runtime daemon is not answering; run 'zapret-ctr-doctor'"
    target=$(carrier_target)
    fetch_engines "$target"

    nfqws_digest=$(digest_of "$tools/bin/nfqws")
    nfqws2_digest=$(digest_of "$tools/bin/nfqws2")
    sing_box_digest=$(digest_of "$tools/bin/sing-box")
    zapret2_lua_digest=$(digest_of_lua_dir "$tools/zapret2/lua")
    stamp="$target $nfqws_digest $nfqws2_digest $sing_box_digest $zapret2_lua_digest"

    if [ -f "$state/image.stamp" ] && [ "$(cat "$state/image.stamp")" = "$stamp" ] \
        && "$runtime" image inspect "$image" >/dev/null 2>&1; then
        ok "using the cached image $image (same $target engines)"
        return 0
    fi

    # The one network request this build makes, made *before* the context is staged and the engines are
    # copied, so a machine that cannot fetch a manifest finds out in one second rather than after a
    # 64 MB context transfer and a build that dies on its first instruction.
    #
    # Repaired rather than only reported, because the faults this catches are not the user's doing and
    # have no visible cause: a proxy port that a VM captured from a previous session, and a resolver
    # symlink that points at a service Lima does not run. Both are inside the daemon's machine, both are
    # safely fixable, and neither is worth a manual step — `setup` is supposed to be one command.
    #
    # A machine whose proxy *works* is left alone, and so is a machine that needs no repair at all: the
    # probe is skipped entirely when the image is cached, which is every run after the first.
    say "checking the daemon's own route to the registry"
    if ! carrier_registry_ok; then
        warn "the daemon could not fetch $(build_base_image) — attempting a repair"
        repaired=0
        if carrier_net_repairable; then
            carrier_net_repair || repaired=$?
            say ""
        else
            warn "the daemon's network is not one this script can repair"
        fi
        if ! carrier_registry_ok; then
            if [ "$repaired" != 0 ]; then
                die "the repair left the $runtime daemon down, so nothing can be built. \
Its output above says why; 'zapret-ctr-doctor' reports the same facts"
            fi
            die "the daemon cannot reach the registry, so the image cannot be built. \
Run 'zapret-ctr-repair' for what was found and what could not be fixed, or 'zapret-ctr-doctor'. \
If neither has anything to repair, the daemon's machine has no route to the registry rather than a \
broken one: the container VM reaches the network through this host, so whatever tunnel the host \
needs to reach it — the TUN control, or the system VPN — has to be up before the base image can be \
fetched"
        fi
        ok "the daemon reached the registry after the repair"
    else
        ok "the daemon reached the registry"
    fi

    say "staging the build context in $context"
    rm -rf "$context"
    mkdir -p "$context/bin" "$context/zapret2"
    cp packaging/zapret-ctr/Dockerfile packaging/zapret-ctr/entrypoint.sh "$context/"
    cp "$tools/bin/nfqws" "$tools/bin/sing-box" "$context/bin/"
    # The zapret2 engine and its Lua travel together, and land at the paths
    # `neko-runtime::zapret::lua_index::CONTAINER_LUA_DIR` names in every compiled argv.
    cp "$tools/bin/nfqws2" "$context/zapret2/nfqws2"
    cp -R "$tools/zapret2/lua" "$context/zapret2/lua"

    arch=${target%%-*}
    say "building $image for linux/$arch"
    # The platform is passed explicitly so the build cannot silently pick the daemon's default and
    # produce an image the carrier cannot run. The two labels are the §4.2 digest stamp: without them
    # "the container is running a different engine than the host compiled for" is undebuggable.
    #
    # The `zapret2` and `lua_compat` labels are what make a running z2 exit checkable from the host:
    # `nekotui doctor` compares the image's `lua_compat` against `upstream/zapret2.toml`, and a
    # mismatch is the difference between an engine that resolves every `--lua-desync` name and one
    # that silently desynchronises nothing (ADR-0076).
    "$runtime" build \
        --platform "linux/$arch" \
        --label "nekotui.zapret.nfqws=$nfqws_digest" \
        --label "nekotui.zapret.nfqws2=$nfqws2_digest" \
        --label "nekotui.zapret.zapret2-lua=$zapret2_lua_digest" \
        --label "nekotui.zapret.lua_compat=$zapret2_lua_compat" \
        --label "nekotui.zapret.sing-box=$sing_box_digest" \
        --label "nekotui.zapret.target=$target" \
        -t "$image" \
        "$context"

    mkdir -p "$state"
    printf '%s\n' "$stamp" > "$state/image.stamp"
    verify_engine_banner "$image" || die "$image could not confirm the zapret2 engine banner"
    ok "built $image (nfqws ${nfqws_digest%????????????????????????????????????????????????}…, nfqws2 ${nfqws2_digest%????????????????????????????????????????????????}…, sing-box ${sing_box_digest%????????????????????????????????????????????????}…)"
}

# ---------------------------------------------------------------------------------------------
# import
# ---------------------------------------------------------------------------------------------

# Convert the strategy corpus into the **container tier's own** sandbox.
#
# `NEKOTUI_CTR_HOME` rather than a developer's disposable sandbox, because the two are two
# environments (ADR-0038): the container track must not change what a repository-level run sees, and a
# sandbox that happens to hold an active strategy should not be a precondition for starting an exit.
# `export` and `up` read the same home, so the two cannot disagree about which catalog counts.
#
# `NEKOTUI_CTR_HOME=<name>` writes into that **home** instead of this script's own sandbox (`ctr`),
# which is what the recipes pass. The home that matters is `package`: a packaged or installed run
# resolves the platform's application directories, so a catalog under `target/` is invisible to it —
# see "Where the catalog goes" in the header for the report that produced this, and `product_path`
# for why the path is asked of the product rather than computed here.
#
# Needs no engine and no proxy binary — importing writes the database and the asset catalog and never
# starts a runtime — which is why this is the one command that works on a machine with no carrier.
#
# **Flowseal's z1 corpus only.** The other suppliers' z1 corpora are `import-suppliers`, which runs
# after `pack-install` so that Flowseal's z1 and z2 both come first in the catalog (ADR-0090).
cmd_import() {
    source=${1:-fixtures/zapret/bat}
    tag=${NEKOTUI_CTR_TAG:-1.10.3}
    describe_home
    # Where it actually lands, asked of the product: the database and the asset catalog share this
    # directory, and naming it is the difference between "no strategies in the virtual group" and
    # "the strategies are in the wrong home".
    say "database $(product_path db)"
    say "catalog  $(product_path zapret-catalog)"
    say ""
    in_home zapret import "$source" --assets fixtures/zapret/assets --tag "$tag"
    say ""
    in_home zapret list
}

# Convert the **other suppliers'** z1 corpora — every directory under `fixtures/zapret/profile/`.
#
# # Why this is a command of its own rather than a second half of `import`
#
# `zapret_insert` assigns `sort_order` as `MAX(sort_order) + 10` inside the group
# (`neko-store/src/actor.rs`), so an imported strategy is ordered by **when it was imported**. The
# `sort_order` bands in `packaging/zapret-pack/flowseal/curated.toml` are checked for pack entries only,
# because the pack writes its own values; everything the importer inserts simply appends. The
# catalog's order is therefore the order of these calls, and that is a property of the pipeline
# rather than of the data — recorded as ADR-0090.
#
# So the requested order — Flowseal's z1, then Flowseal's z2, then another supplier's z1 — is
# produced by running `import`, then `pack-install`, then this. Folding this into `import` would put
# another supplier's z1 ahead of Flowseal's z2, because `import` runs first.
#
# # What it imports
#
# Every directory under `fixtures/zapret/profile/`, one supplier per directory. This is the small
# curated community set that survived iteration 72's dedup — a preset is here only when its recipe is
# absent from Flowseal's corpus and it measured reachable. The directory name is the supplier, and the
# importer is told it explicitly; `profile_supplier` panics on an unknown directory rather than
# guessing.
#
# Supplier is not inferred from a file name any more. The old flat `winws1` corpus was quarantined in
# iteration 72: it was ZapretGUI's installer tree, mostly renamed Flowseal strategies, and the
# `original_bolvan*` files were ZapretGUI-authored despite their name.
#
# The **tag** is the installer's version for the salvaged profiles, not a git tag: the tree came out of
# an installer and there is no commit to pin. A caller may pass a directory explicitly; in that mode
# only that directory is imported, under its own name.
cmd_import_suppliers() {
    source_root=${1:-fixtures/zapret/profile}
    tag=${NEKOTUI_CTR_PROFILE_TAG:-21.1.1.7}
    describe_home
    say "database $(product_path db)"
    say "catalog  $(product_path zapret-catalog)"
    for dir in "$source_root"/*/; do
        dir=${dir%/}
        [ -d "$dir" ] || continue
        supplier=$(basename "$dir")
        say ""
        say "the $supplier corpus (nfqws profiles, tag $tag)"
        if ! in_home zapret import "$dir" --assets fixtures/zapret/assets --tag "$tag" --supplier "$supplier"; then
            say "rejected supplier directory $dir"
        fi
    done
    say ""
    in_home zapret list
}

# Install the one strategy of the `bobr` pack: `general ALT13 mod+TIMER [bobr]`.
#
# A pack of its own because its provenance is not Flowseal's: the preset is the Flowseal `general ALT13`
# body plus a Lua module authored in this repository (`upstream/bobr.toml` states both halves). It is
# **not** embedded in the binary — only the Flowseal pack is — so it needs `--file`, and it runs
# *before* `import-suppliers` so that its band (1200–1299) is still free when it is installed:
# `zapret_insert` appends an imported row at `MAX(sort_order)+10`, so a pack installed after the
# community rows would land on top of them.
#
# The strategy carries `--in-range=a` in its first profile, which makes `WindowSpec::inbound` true and
# the container's capture rule steer inbound packets too. Without that half the idle watchdog arms a
# timer it can never cancel, and every healthy connection is reset three seconds in — the reason this
# strategy could not be shipped before the IR carried a direction.
cmd_pack_install_bobr() {
    pack=${NEKOTUI_BOBR_Z2_PACK:-packaging/zapret-pack/bobr/bobr-v1.jsonl.deflate}
    [ -f "$pack" ] || die "bobr pack is missing: $pack (run just bobr-pack-build)"
    describe_home
    say "database $(product_path db)"
    say ""
    in_home zapret pack install --file "$pack"
}

# Install the **zapret2 pack** into the home `NEKOTUI_CTR_HOME` names.
#
# This is the z2 half of "the strategies are in the group", and it is a separate command from
# `import` because the two tiers have separate sources of truth (`packaging/zapret-pack/README.md`):
# `import` converts the z1 `.bat` corpus, and this installs the pack `xtask zapret-pack` built and
# this binary carries (`include_bytes!`, §20.2). Both write rows into the **same** `zapret` group,
# and neither can affect the other's rows — the pack reconciles by `provenance.slug` and touches
# only rows whose provenance is `Pack` (§22.8), the importer's rows keep their ids.
#
# It is a *step of the pipeline* rather than an extra manual command because without it a home holds
# only the Flowseal-z1 strategies: `zapret-ctr-setup` and `zapret-ctr-import` both call it, which is
# what makes "the strategies are missing" stop meaning "the z2 half was never installed".
#
# No network and no `--file`: the pack is inside the binary (§20.2), so this works on a machine that
# has never seen the upstream corpus and needs no release artifact beside the executable. Idempotent
# — a second run reports `0 added, 0 replaced` — so it is safe on every setup.
cmd_pack_install() {
    describe_home
    # Where it lands, asked of the product, for the same reason `import` asks: the report this
    # answers was "the strategies are missing" with nothing saying where they had been written.
    say "database $(product_path db)"
    say ""
    in_home zapret pack install
}

# ---------------------------------------------------------------------------------------------
# status / shell — read-only, and about the *ecosystem*
# ---------------------------------------------------------------------------------------------

# The exits the **product** is running, read back through the same label the product filters on.
#
# This is reporting, not ownership. The script cannot start or stop an exit any more; it can only say
# what it finds, and it says who started it. The label rather than the name prefix, because a name is
# something a user can reproduce by hand: a container called `nekotui-zapret-exit-2081` that nekotui
# did not start is not an exit, and reporting it as one would be the script inventing a fact.
cmd_status_exits() {
    names=$("$runtime" ps -a --filter "label=nekotui.zapret.exit=1" --format '{{.Names}}' 2>/dev/null || true)
    if [ -z "$names" ]; then
        say "exits    none — start one with 'nekotui zapret exit up <strategy>'"
        return 0
    fi
    say "exits    (started by the product; the script only reports them)"
    printf '%s\n' "$names" | while read -r name; do
        strategy=$("$runtime" inspect "$name" \
            --format '{{index .Config.Labels "nekotui.zapret.strategy"}}' 2>/dev/null || echo "?")
        line=$("$runtime" ps -a --filter "name=^$name$" \
            --format '{{.Status}} · {{.Ports}}' 2>/dev/null || true)
        say "  $name  [$strategy]  $line"
        # The rule lives in the container's own netns, which is the whole point: asking the host
        # for it would be asking the wrong machine, and the answer would always be "none".
        if "$runtime" exec "$name" nft list table inet nekotui-zapret >/dev/null 2>&1; then
            say "           capture rule: installed (inside the container's netns)"
        elif "$runtime" ps --filter "name=^$name$" --filter "status=running" \
            --format '{{.Names}}' 2>/dev/null | grep -q .; then
            say "           capture rule: NOT installed — the exit is not steering anything"
        fi
        if "$runtime" exec "$name" sh -c 'grep -q . /proc/net/tcp' >/dev/null 2>&1; then
            say "           nfqws: running"
        fi
    done
}

cmd_status() {
    require_state_dir
    find_runtime
    ensure_daemon || die "the $runtime daemon is not answering"

    say "carrier  $runtime $("$runtime" info --format '{{.ServerVersion}} · {{.Architecture}}' 2>/dev/null)"
    route=$(carrier_route || true)
    [ -n "$route" ] && say "         route: $route"
    if "$runtime" image inspect "$image" >/dev/null 2>&1; then
        say "image    $image"
        "$runtime" image inspect "$image" \
            --format '         nfqws {{index .Config.Labels "nekotui.zapret.nfqws"}}' 2>/dev/null || true
        "$runtime" image inspect "$image" \
            --format '         sing-box {{index .Config.Labels "nekotui.zapret.sing-box"}}' 2>/dev/null || true
    else
        say "image    $image — not present; run 'zapret-ctr.sh pull' (published) or 'zapret-ctr.sh build' (local)"
    fi

    say ""
    cmd_status_exits
    say ""
    say "on the host, the exit owns no rule:  nft list table inet nekotui-zapret  →  not found"
}

cmd_shell() {
    require_state_dir
    find_runtime
    name=$1
    if [ -z "$name" ]; then
        # No default port: the port is the product's choice now, so guessing one would send the user
        # into a container that does not exist. The first exit is a better guess than a fixed number.
        name=$("$runtime" ps --filter "label=nekotui.zapret.exit=1" --format '{{.Names}}' 2>/dev/null | head -1)
    fi
    [ -n "$name" ] || die "no running exit to enter; 'nekotui zapret exit up <strategy>' starts one"
    "$runtime" exec -it "$name" sh
}

# Run the **product** in the home `NEKOTUI_CTR_HOME` names, with the arguments given verbatim.
#
# This exists so that the home is resolved in exactly one place. The recipes that drive an exit
# (`zapret-ctr-exit-*`) are the product's own `zapret exit …` commands pointed at a home, and a
# justfile that spelled the home itself would be a second copy of the table below — the copy that
# drifts the first time a home is renamed or added. Nothing is decided here: the command, its
# arguments and its output are the product's, and this function only chooses the environment.
cmd_nekotui() {
    [ $# -gt 0 ] || die "'nekotui' needs a command: 'nekotui zapret exit status'"
    describe_home
    in_home "$@"
}

# The carrier: on Linux and macOS the container runtime *is* the carrier.
#
# On Windows `docker` on PATH is Docker Desktop, which terminates the container's TCP in userspace and
# cannot desynchronise, so the Windows script starts a native `dockerd` inside a WSL2 distribution and
# hands that choice to the product. There is nothing to start here: the daemon the other commands
# already talk to is the carrier, and `zapret-ctr-doctor` is what proves it forwards at L3. The command
# exists so every platform's `zapret-ctr-setup` can depend on the same step.
cmd_carrier() {
    find_runtime
    say "carrier  $runtime is the carrier on this platform"
    say "         nothing to start; 'zapret-ctr-doctor' is what proves it forwards at L3"
    return 0
}

# ---------------------------------------------------------------------------------------------
# dns-setup — the second ecosystem, and the one command here that needs no carrier
# ---------------------------------------------------------------------------------------------

# Prepare the DNS resolver's ecosystem: the AdGuard Home image the resolver runs in
# (`dns-subsystem-decision-v1.md` §D1, §D7).
#
# # Why it is here, in a script named after zapret
#
# Because the two ecosystems are prepared the same way and by the same person, and because the second
# one is a **bonus** subsystem that nothing else may depend on. Keeping it in this script rather than a
# parallel `dns-ctr.sh` means one place decides what a "home" is and one place knows how to run the
# product against one — a second script would be a second copy of the table at the top of this file,
# and the copy that drifts the first time a home is added. The recipe that prepares **both**
# (`just net-ctr-setup`) is then two calls rather than two vocabularies.
#
# # What it does *not* do, and why that is the whole point
#
# It starts **nothing**. Not the resolver container, and not the system resolver change — that is the
# `DNS` control in the TUI (shift+Z), and it is the user's decision rather than an installer's. This is
# the same contract the zapret half has, for the same reason: a preparation step that also activated
# would make "which strategy/which resolver is running" a question answered by a shell script.
#
# # No `require_state_dir`, deliberately
#
# The commands that need a state directory need it because they stage a build context and write a
# receipt into it. This one does neither: the image it fetches belongs to the **daemon** (global, like
# the zapret image) and the seed config belongs to the **home** (a run's own file, resolved by the
# product through `in_home`). So the `package` home — the one the recipes pass by default, and the one
# `build`/`doctor`/`status` refuse — is exactly the right home for this command.
#
# # No carrier check either
#
# `doctor` exists because a zapret exit needs a carrier that forwards at L3, and most container
# runtimes do not (§3 of the carrier verdict). The resolver needs none of that: it terminates its own
# DNS and answers from a published loopback port, so a userspace-proxying runtime serves it as well as
# a routed one. Gating this on the carrier would refuse to prepare a resolver on a machine where the
# resolver would work perfectly — so the only thing checked here is that a runtime exists at all.
#
# # Best-effort after that check
#
# A runtime that is present but not running is the ordinary state of a fresh macOS install, and it must
# not turn "prepare both" into a failure: the zapret engine the other half installed is unaffected, and
# the resolver is a bonus. So a failed preparation is reported as a `warning` and this command returns
# success — with the retry spelled out, because a warning that does not say what to do next is just a
# second failure. A runtime that is not installed at all is different and still an error: there is
# nothing to try, and `find_runtime` already says what to install.
cmd_dns_setup() {
    find_runtime
    describe_home
    say ""
    say "Preparing the DNS resolver's ecosystem: the pinned image is fetched by digest and the seed"
    say "config is written. Nothing is started, and the machine's resolver is not touched."
    say ""
    if in_home dns setup; then
        ok "the resolver's ecosystem is ready and not running"
        return 0
    fi
    warn "the resolver's ecosystem was not prepared"
    say "         This is a bonus subsystem and the zapret engine is unaffected, so this is not a"
    say "         failed setup. The usual cause is a container runtime that is installed but not"
    say "         running (on macOS: 'colima start'); 'zapret-ctr.sh doctor' explains the rest."
    say "         Retry with: NEKOTUI_CTR_HOME=$home_name sh scripts/zapret-ctr.sh dns-setup"
    return 0
}

usage() {
    sed -n '2,/^set -eu/p' "$0" | sed 's/^# \{0,1\}//' | sed '$d'
}

command=${1:-doctor}
[ $# -gt 0 ] && shift
case "$command" in
    carrier) cmd_carrier "$@" ;;
    doctor) cmd_doctor "$@" ;;
    repair) cmd_repair "$@" ;;
    build) cmd_build "$@" ;;
    # The published image, fetched rather than built. `install.sh --subsystems` uses this on every
    # platform; `build` stays for a developer who changed the Dockerfile.
    pull) cmd_pull "$@" ;;
    import) cmd_import "$@" ;;
    # The z2 half of the catalog: the vendored pack the binary carries. Separate from `import`
    # because the two have separate sources of truth, and composed by the recipes so that a
    # prepared home holds both engines' strategies rather than only the z1 corpus.
    pack-install) cmd_pack_install "$@" ;;
    # The other suppliers' z1 corpora. A command of its own because the catalog's order is the order
    # of the calls (ADR-0090): this one has to run *after* `pack-install` for Flowseal's z1 and z2 to
    # come first, which folding it into `import` would prevent.
    import-suppliers) cmd_import_suppliers "$@" ;;
    # The one-strategy pack whose preset is the Flowseal body plus a local Lua module. Runs before
    # `import-suppliers` for the band reason in its own comment.
    pack-install-bobr) cmd_pack_install_bobr "$@" ;;
    # The second ecosystem, prepared and not activated — the same contract as the zapret half, and the
    # other half of `just net-ctr-setup`.
    dns-setup) cmd_dns_setup "$@" ;;
    status) cmd_status "$@" ;;
    shell) cmd_shell "$@" ;;
    # The product, in the home `NEKOTUI_CTR_HOME` names. Not a second implementation of anything: it
    # is `nekotui` with a chosen environment, and it is what `zapret-ctr-exit-*` runs.
    nekotui) cmd_nekotui "$@" ;;
    # The strategy-activating commands were removed rather than renamed: a rename would leave the
    # capability here. Saying where it went is more useful than "unknown command", because this is
    # the message a user sees after following an older instruction.
    export|up|down)
        die "'$command' is not this script's business any more: the product owns the exits. \
Run 'nekotui zapret exit up <strategy>' (or 'exit down --all'), and see 'zapret-ctr.sh help'"
        ;;
    -h|--help|help) usage ;;
    *) die "unknown command '$command' (try 'zapret-ctr.sh help')" ;;
esac

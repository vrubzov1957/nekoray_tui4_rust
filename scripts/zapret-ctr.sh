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
#   ecosystem (here)      doctor · build · import        what this machine can do, and the image
#   the product (nekotui) exit up · exit down · status   which strategy, which port, which container
#   the container (image) entrypoint.sh                  the rule, the resolver, nfqws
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
#   build               fetch the carrier's Linux engines and build the image (cached by digest)
#   import [source]     convert the Flowseal corpus into this environment's own catalog
#   status              the carrier, the image, and the exits the **product** is running
#   shell [name]        a shell inside a running exit, for debugging
#
# Environment (all optional): NEKOTUI_CTR_RUNTIME, NEKOTUI_CTR_IMAGE, NEKOTUI_CTR_STATE,
# NEKOTUI_CTR_TOOLS, NEKOTUI_CTR_HOME, NEKOTUI_CTR_TAG, NEKOTUI_CTR_RESOLVER,
# NEKOTUI_CTR_RESOLVER_PORT, NEKOTUI_CTR_PROBE_IMAGE, NEKOTUI_CTR_PROBE_PEER.
#
# `NEKOTUI_CTR_HOME=platform` is a value rather than a path: it makes `import` write into the
# platform's own application directories, which is the catalog an installed or packaged run reads.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

runtime=${NEKOTUI_CTR_RUNTIME:-}
image=${NEKOTUI_CTR_IMAGE:-nekotui-zapret-exit:latest}
home=${NEKOTUI_CTR_HOME:-target/ctr-home}
# `platform` is the one `NEKOTUI_CTR_HOME` value that is **not** a directory: it means "the platform's
# own application directories", i.e. run the product with `NEKOTUI_HOME` *unset* and let it resolve
# them. It is the only way to reach the home an **installed or packaged** run reads, and it is not a
# convenience: on macOS that home is `~/Library/Application Support/NekoTUI`, which no `NEKOTUI_HOME`
# can name, because the variable always inserts a `data/` segment (`AppPaths::under`) while the
# platform layout puts the catalog, the config and the state in one directory.
#
# The symptom of not having this was reported as "no strategies, and turning zapret on or off changes
# nothing": `setup` wrote the catalog into `target/ctr-home`, which no run reads — not `just dev`
# (`target/dev-home`) and not `just run-package` (the platform directories) — so the raw tier was
# installed, armed, and empty.
#
# Only `import` accepts it. A build writes receipts into a state directory, and that path is the
# product's to resolve rather than a shell script's to guess, which is the drift this file exists to
# avoid.
case "$home" in
    platform) platform_paths=1 ;;
    *) platform_paths=0 ;;
esac
# The state directory is the **product's** `AppPaths::zapret_ctr_dir()` — `<data dir>/zapret-ctr`,
# which under `NEKOTUI_HOME` is `<home>/data/zapret-ctr`. It is derived from `$home` rather than
# spelled out so that the two tiers cannot disagree about where the bundles are: a script that wrote
# somewhere else would produce an exit the product cannot see, which reads exactly like "the exit did
# not start".
state=${NEKOTUI_CTR_STATE:-$home/data/zapret-ctr}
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

# Refuse a command that needs a state directory while `NEKOTUI_CTR_HOME=platform` is in force.
#
# `build` stages a context and writes `image.stamp` under the state directory, and `doctor`/`status`
# read that receipt; none of those paths is the script's to invent for the platform layout. Said once
# here rather than inline in four commands.
require_state_dir() {
    [ "$platform_paths" = 0 ] || die "'$command' needs a state directory and NEKOTUI_CTR_HOME=platform \
has none: pass a directory instead, or use platform mode for 'import' alone — the catalog is the one \
thing an installed app reads out of its own home"
}

# Run a product command against this environment's home.
#
# In `platform` mode `NEKOTUI_HOME` is **unset** rather than set to something empty: an empty value is
# a path, not "no home", and the product would resolve it instead of falling back to the platform's
# application directories.
in_home() {
    if [ "$platform_paths" = 1 ]; then
        unset NEKOTUI_HOME
        cargo run -p nekotui --locked -q -- "$@"
    else
        NEKOTUI_HOME="$home" cargo run -p nekotui --locked -q -- "$@"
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

# Whether the daemon answers. A CLI without a daemon is the state a fresh install is in, and saying
# so is more useful than letting every later command fail with a socket error.
daemon_answers() {
    "$runtime" info >/dev/null 2>&1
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

    if ! daemon_answers; then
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
# build
# ---------------------------------------------------------------------------------------------

# Fetch the carrier's Linux engines into the container tier's own tools root.
#
# A **separate root** rather than `target/nekotui-tools`, and that is not tidiness: both tiers fetch a
# file called `sing-box` (or `nfqws`) and would overwrite each other, so a second fetch would silently
# replace the first — the symptom would be the host tier's Linux/ Darwin binaries being exchanged.
# `NEKOTUI_TOOLS_DIR` moves the cache and its stamp together, which is why the two caches cannot be
# mistaken for one another.
fetch_engines() {
    target=$1
    say "fetching the Linux engines for $target"
    NEKOTUI_TOOLS_DIR="$tools" cargo run -p xtask --locked -q -- zapret-engine --target "$target"
    NEKOTUI_TOOLS_DIR="$tools" cargo run -p xtask --locked -q -- sing-box --target "$target"
    for binary in nfqws sing-box; do
        [ -x "$tools/bin/$binary" ] || die "$tools/bin/$binary was not fetched"
    done
}

digest_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

cmd_build() {
    require_state_dir
    find_runtime
    daemon_answers || die "the $runtime daemon is not answering; run 'zapret-ctr-doctor'"

    target=$(carrier_target)
    fetch_engines "$target"

    nfqws_digest=$(digest_of "$tools/bin/nfqws")
    sing_box_digest=$(digest_of "$tools/bin/sing-box")
    stamp="$target $nfqws_digest $sing_box_digest"

    if [ -f "$state/image.stamp" ] && [ "$(cat "$state/image.stamp")" = "$stamp" ] \
        && "$runtime" image inspect "$image" >/dev/null 2>&1; then
        ok "using the cached image $image (same $target engines)"
        return 0
    fi

    say "staging the build context in $context"
    rm -rf "$context"
    mkdir -p "$context/bin"
    cp packaging/zapret-ctr/Dockerfile packaging/zapret-ctr/entrypoint.sh "$context/"
    cp "$tools/bin/nfqws" "$tools/bin/sing-box" "$context/bin/"

    arch=${target%%-*}
    say "building $image for linux/$arch"
    # The platform is passed explicitly so the build cannot silently pick the daemon's default and
    # produce an image the carrier cannot run. The two labels are the §4.2 digest stamp: without them
    # "the container is running a different engine than the host compiled for" is undebuggable.
    "$runtime" build \
        --platform "linux/$arch" \
        --label "nekotui.zapret.nfqws=$nfqws_digest" \
        --label "nekotui.zapret.sing-box=$sing_box_digest" \
        --label "nekotui.zapret.target=$target" \
        -t "$image" \
        "$context"

    mkdir -p "$state"
    printf '%s\n' "$stamp" > "$state/image.stamp"
    ok "built $image (nfqws ${nfqws_digest%????????????????????????????????????????????????}…, sing-box ${sing_box_digest%????????????????????????????????????????????????}…)"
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
# `NEKOTUI_CTR_HOME=platform` writes into the **installed** app's own directories instead, which is
# what a packaged run reads. That is the mode an end user needs: a packaged run resolves the
# platform's application directories, so a catalog under `target/` is invisible to it — see the note
# on `platform_paths` above for the report that produced this.
#
# Needs no engine and no proxy binary — importing writes the database and the asset catalog and never
# starts a runtime — which is why this is the one command that works on a machine with no carrier.
cmd_import() {
    source=${1:-fixtures/zapret/bat}
    tag=${NEKOTUI_CTR_TAG:-1.10.3}
    if [ "$platform_paths" = 1 ]; then
        say "converting $source into the platform's own application directories"
    else
        say "converting $source into $home"
    fi
    in_home zapret import "$source" --assets fixtures/zapret/assets --tag "$tag"
    say ""
    in_home zapret list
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
    daemon_answers || die "the $runtime daemon is not answering"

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
        say "image    $image — not built; run 'zapret-ctr.sh build'"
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

usage() {
    sed -n '2,/^set -eu/p' "$0" | sed 's/^# \{0,1\}//' | sed '$d'
}

command=${1:-doctor}
[ $# -gt 0 ] && shift
case "$command" in
    doctor) cmd_doctor "$@" ;;
    build) cmd_build "$@" ;;
    import) cmd_import "$@" ;;
    status) cmd_status "$@" ;;
    shell) cmd_shell "$@" ;;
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

#!/bin/sh
# Ask a known-good reference what the network is doing *right now*.
#
#   sh scripts/zapret-ref-check.sh                 # reference from NEKOTUI_ZAPRET_REFERENCE
#   sh scripts/zapret-ref-check.sh 192.168.1.100:1080
#
# # Why this exists
#
# A strategy test on our own machine answers one of two very different questions and cannot tell them
# apart: "our strategy is broken" or "this network is not defeatable at all". The first is our bug, the
# second is a property of the link, and a run that reports FAIL without saying which one it is invites
# exactly the wrong conclusion — the one the container spike walked into, where a compiler bug looked
# identical to an unwinnable network (see `docs/architecture/zapret-container-carrier-verdict.md` §2).
#
# A second machine on the same subnet running a known-good strategy settles it in one command, without
# touching our own datapath: if YouTube opens through it and not directly, the network is defeatable and
# that reference is what our exit has to reproduce. If it does not open there either, nothing we change
# here will help, and a container run is not worth interpreting.
#
# # The reference
#
# Default `192.168.1.100:1080` — a Windows host on this LAN running the ALT9 strategy and exposing SOCKS.
# Override with `NEKOTUI_ZAPRET_REFERENCE=<host:port>`. The value is deliberately not in the repository
# as a promise: it is one developer's LAN, so the script works without it (reporting "not configured")
# rather than failing, and the environment variable is the supported way to point it somewhere else.
#
# # Exit status
#
#   0  the reference distinguishes a blocked target from a reachable control — it is usable as a
#      reference, and a container run that fails while this says OK is our bug
#   1  the reference does not distinguish them, or the network is not currently blocking: a green
#      container result right now would prove nothing
#   2  the reference is not configured or `curl` is missing
set -eu

# `-` rather than `:-` on purpose: an explicitly empty argument or variable must stay empty so the
# guard below can fire. With `:-` a deliberate "no reference" would silently become the default one.
reference="${1-${NEKOTUI_ZAPRET_REFERENCE-192.168.1.100:1080}}"
# The blocked direct probes are timeouts, so this is paid per blocked target and bounds the whole run.
timeout="${NEKOTUI_ZAPRET_REFERENCE_TIMEOUT:-10}"

# One blocked target per family we care about, plus a control that must be reachable either way. The
# control is what makes the table readable: without it, three FAILs cannot be told apart from a dead
# interface.
blocked="https://www.youtube.com/ https://discord.com/"
control="https://example.com/"

if ! command -v curl >/dev/null 2>&1; then
    echo "zapret-ref-check: curl is required" >&2
    exit 2
fi

if [ -z "$reference" ]; then
    echo "zapret-ref-check: no reference configured" >&2
    echo "  set NEKOTUI_ZAPRET_REFERENCE=<host:port>, or pass it as the first argument" >&2
    exit 2
fi

# A failed transfer still prints the `-w` format (`000`), so the exit status is what has to be
# consulted — appending a default with `||` would concatenate two codes instead of replacing one.
probe() {
    code=$(curl -s -o /dev/null -w '%{http_code}' --max-time "$timeout" "$@" 2>/dev/null) || code=""
    echo "${code:-000}"
}

# `--noproxy '*'` is the direct leg. It is not the same as unsetting the proxy variables: curl also
# reads them from a config file, and a run that silently measured an HTTP proxy would report a blocked
# machine as healthy — the trap `docs/zapret-dev-runbook.md` records for this very repository.
probe_direct() {
    probe --noproxy '*' "$1"
}

# The SOCKS option overrides the proxy environment rather than adding to it, so the reference leg does
# not need the variables cleared.
probe_reference() {
    probe --socks5-hostname "$reference" "$1"
}

printf 'reference: %s\n\n' "$reference"
printf '%-28s %-8s %s\n' "" "direct" "via reference"

# `200` anywhere in the blocked set means "not blocked right now"; a non-`200` via the reference means
# the reference is not doing its job. Both are recorded rather than short-circuited, so the table above
# stays complete — it is the only evidence a reader gets.
blocked_open_direct=0
blocked_closed_via_reference=0
control_direct=000
control_via=000

for url in $blocked $control; do
    direct=$(probe_direct "$url")
    via=$(probe_reference "$url")
    printf '%-28s %-8s %s\n' "$url" "$direct" "$via"

    if [ "$url" = "$control" ]; then
        control_direct="$direct"
        control_via="$via"
        continue
    fi
    [ "$direct" = "200" ] && blocked_open_direct=1
    [ "$via" = "200" ] || blocked_closed_via_reference=1
done

echo

if [ "$control_direct" != "200" ] || [ "$control_via" != "200" ]; then
    echo "VERDICT: the control is unreachable ($control: direct $control_direct, via reference $control_via)."
    echo "  The link or the reference is down; nothing here can be interpreted. Check the LAN first."
    exit 1
fi

if [ "$blocked_closed_via_reference" -eq 1 ]; then
    echo "VERDICT: the reference does NOT open the blocked targets."
    echo "  Either the network is not defeatable right now, or the reference is not running its strategy."
    echo "  Do not read anything into a failing run of ours while this is the case."
    exit 1
fi

if [ "$blocked_open_direct" -eq 1 ]; then
    echo "VERDICT: a blocked target is already reachable directly."
    echo "  Nothing is being blocked on this link at the moment, so a strategy that 'works' proves nothing."
    echo "  Re-run when the direct column is FAIL."
    exit 1
fi

echo "VERDICT: the network is defeatable, and this is the behaviour our exit must reproduce."
echo "  Direct: blocked. Through the reference: open. A container run that fails while this says OK is our bug."
exit 0

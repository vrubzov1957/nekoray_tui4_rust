#!/bin/sh
# Contract test for the carrier's self-recovery in `scripts/zapret-ctr.sh` (`ensure_daemon`).
#
# The recovery exists because of one incident, and a fault that is absent is invisible: on this macOS
# machine the carrier's VM died while the host agent that owns it kept running, so `limactl` still
# reported the instance as `Running`, the forwarded socket still accepted a connection, and every
# command printed "the daemon is not answering" with the advice `colima start` — advice that could
# not work, because Colima believed the VM was up and refused until the instance was killed. Reading
# the function does not show that it fires, that it does not fire when it should not, or that none of
# its steps can hang, so those are driven here against fakes.
#
# Five properties are worth a test rather than a reading:
#
#   * the corpse case (`Running` + a guest that answers nothing) is stopped with `-f` and started
#     again, which is the only thing that fixed it the first time;
#   * the diagnosis needs **all three** conditions: a live guest, a non-macOS host, no instance at
#     all and a working daemon each leave the carrier alone. Those are the negative controls — a
#     recovery that fires on a healthy carrier is this script doing what `cmd_carrier` promises not
#     to, and one that fires on a machine with no carrier would be provisioning one;
#   * **every step that can wait, waits only its budget.** A port forwarder whose VM is dead accepts
#     the connection and then holds it, so `docker info`, the SSH probe and `colima start` all return
#     a status instead of never returning — measured here, `docker info` waited over seven minutes
#     and the SSH probe hung outright. The two "hang" cases would never finish without the bound;
#   * the user is **told** what is happening before the slow part, because a doctor that falls silent
#     for a minute was reported to us as a doctor that had hung;
#   * an instance that is merely **stopped** is started without claiming a force-stop, because the
#     message is what tells the user which thing actually happened.
#
# Everything below is fake: `docker`, `colima`, `limactl` and `uname` are scripts in a sandbox `PATH`,
# each appending its own line to one log, so the assertions are about *which* command ran and never
# touch a real VM. The functions under test are **extracted from the real script** rather than copied,
# so a change to them is what this test tests — and the extraction asserts it found them, because a
# test that silently tests nothing is worse than no test.
set -eu

root="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
ctr="$root/scripts/zapret-ctr.sh"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-carrier-recovery.XXXXXX")"
cleanup() {
    rm -rf "$tmp"
}
trap cleanup EXIT HUP INT TERM

failures=0
checks=0

fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}

# The functions under test, taken verbatim from the script under test. A function body ends at the
# first line that is exactly `}`, which holds because every continuation line is indented — and if
# that stops holding, `extract` returns something that does not define the function, and the harness
# below fails loudly instead of testing a stub.
extract() {
    awk -v fn="$1" '$0 == fn"() {" { on = 1 } on { print } on && $0 == "}" { exit }' "$ctr"
}

fns="$tmp/fns.sh"
extract run_bounded > "$fns"
extract daemon_answers >> "$fns"
extract ensure_daemon >> "$fns"
checks=$((checks + 1))
if grep -q '^run_bounded() {' "$fns" && grep -q '^daemon_answers() {' "$fns" &&
    grep -q '^ensure_daemon() {' "$fns"; then
    :
else
    fail "could not extract run_bounded/daemon_answers/ensure_daemon from scripts/zapret-ctr.sh"
fi

# The sandbox binaries. Each records its own name and argv, separated by `|` so the assertions below
# never depend on a literal tab. The daemon's state is a marker file that `colima start` creates —
# that is the real dependency (the daemon answers *because* the VM was started) without which the
# recovery could never report success. The two `hang` modes reproduce the measured faults: a CLI that
# never returns, watched by a budget that must kill it.
mkdir -p "$tmp/bin" "$tmp/lima" "$tmp/state"

cat > "$tmp/bin/docker" <<'EOF_FAKE'
#!/bin/sh
printf '%s|%s\n' "$(basename "$0")" "$*" >> "$FAKE_LOG"
if [ -e "$FAKE_STATE/running" ]; then
    exit 0
fi
case "${FAKE_DAEMON:-down}" in
    ok) exit 0 ;;
    hang)
        while [ ! -e "$FAKE_STATE/never" ]; do sleep 0.2; done
        ;;
    *) exit 1 ;;
esac
EOF_FAKE

cat > "$tmp/bin/colima" <<'EOF_FAKE'
#!/bin/sh
printf '%s|%s\n' "$(basename "$0")" "$*" >> "$FAKE_LOG"
case "$1" in
    start)
        if [ "${FAKE_START_MODE:-ok}" = "hang" ]; then
            while [ ! -e "$FAKE_STATE/never" ]; do sleep 0.2; done
        fi
        touch "$FAKE_STATE/running"
        ;;
esac
exit 0
EOF_FAKE

cat > "$tmp/bin/limactl" <<'EOF_FAKE'
#!/bin/sh
printf '%s|%s\n' "$(basename "$0")" "$*" >> "$FAKE_LOG"
case "$1" in
    list)
        if [ -n "${FAKE_LIMA_NAME:-}" ]; then
            printf '%s %s\n' "$FAKE_LIMA_NAME" "${FAKE_LIMA_STATUS:-Stopped}"
        fi
        exit 0
        ;;
    shell)
        if [ "${FAKE_GUEST_RC:-1}" = "hang" ]; then
            while [ ! -e "$FAKE_STATE/never" ]; do sleep 0.2; done
        fi
        exit "${FAKE_GUEST_RC:-1}"
        ;;
    *) exit 0 ;;
esac
EOF_FAKE

cat > "$tmp/bin/uname" <<'EOF_FAKE'
#!/bin/sh
printf '%s\n' "${FAKE_UNAME:-Darwin}"
EOF_FAKE

chmod +x "$tmp/bin/docker" "$tmp/bin/colima" "$tmp/bin/limactl" "$tmp/bin/uname"

# The harness the scenarios run: the script's own helper vocabulary, the runtime it would have
# chosen, and the extracted functions. `ensure_daemon` is the last command, so the scenario's exit
# status is the function's — which is what every assertion below reads.
cat > "$tmp/harness.sh" <<'EOF_HARNESS'
set -eu
say() { printf '%s\n' "$*"; }
ok() { printf 'ok       %s\n' "$*"; }
warn() { printf 'warning  %s\n' "$*"; }
die() { printf 'error    %s\n' "$*" >&2; exit 1; }
runtime=docker
. "$FAKE_FNS"
ensure_daemon
EOF_HARNESS

# Run one scenario and leave `$rc`, `$out` and `$log` for the assertions.
#
# `run_case <label> [key=value …]`, with the keys: daemon (ok|down|hang), name ("" for no instance),
# status, guest (0 = answers, 1 = silent, hang = never returns), os, dbudget/gbudget/sbudget (the
# three budgets, in tenths of a second) and startmode (ok|hang). Defaults are the reported fault.
#
# The budgets exist precisely so this test can drive the bounds without waiting out the real ones
# (ten seconds for the daemon and the guest, two minutes for `colima start`); nothing else sets them.
run_case() {
    label=$1
    shift
    daemon=down
    name=colima
    status=Running
    guest=1
    os=Darwin
    dbudget=100
    gbudget=100
    sbudget=1200
    startmode=ok
    for kv in "$@"; do
        case $kv in
            daemon=*) daemon=${kv#daemon=} ;;
            name=*) name=${kv#name=} ;;
            status=*) status=${kv#status=} ;;
            guest=*) guest=${kv#guest=} ;;
            os=*) os=${kv#os=} ;;
            dbudget=*) dbudget=${kv#dbudget=} ;;
            gbudget=*) gbudget=${kv#gbudget=} ;;
            sbudget=*) sbudget=${kv#sbudget=} ;;
            startmode=*) startmode=${kv#startmode=} ;;
            *) fail "$label: unknown scenario key '$kv'" ;;
        esac
    done

    : > "$tmp/log"
    rm -f "$tmp/state/running"
    if [ "$daemon" = "ok" ]; then
        touch "$tmp/state/running"
    fi

    set +e
    out=$(PATH="$tmp/bin:$PATH" \
        FAKE_LOG="$tmp/log" \
        FAKE_FNS="$fns" \
        FAKE_STATE="$tmp/state" \
        FAKE_DAEMON="$daemon" \
        FAKE_LIMA_NAME="$name" \
        FAKE_LIMA_STATUS="$status" \
        FAKE_GUEST_RC="$guest" \
        FAKE_UNAME="$os" \
        FAKE_START_MODE="$startmode" \
        LIMA_HOME="$tmp/lima" \
        NEKOTUI_CTR_DAEMON_BUDGET="$dbudget" \
        NEKOTUI_CTR_GUEST_BUDGET="$gbudget" \
        NEKOTUI_CTR_START_BUDGET="$sbudget" \
        sh "$tmp/harness.sh" 2>&1)
    rc=$?
    set -e
    log=$(cat "$tmp/log" 2>/dev/null || true)
}

# `check_log` asserts a command ran, `check_no_log` that it did not, `check_out` that the message the
# user is shown says the right thing, `check_rc` the status. All four count checks, so the summary
# line at the bottom is the whole test.
check_log() {
    checks=$((checks + 1))
    if printf '%s\n' "$log" | grep -qF "$2"; then
        :
    else
        fail "$1: expected '$2' to run; log was: ${log:-<nothing ran>}"
    fi
}

check_no_log() {
    checks=$((checks + 1))
    if printf '%s\n' "$log" | grep -qF "$2"; then
        fail "$1: '$2' must not run; log was: $log"
    fi
}

check_out() {
    checks=$((checks + 1))
    if printf '%s\n' "$out" | grep -qF "$2"; then
        :
    else
        fail "$1: expected the message to contain '$2'; out: ${out:-<nothing printed>}"
    fi
}

check_not_out() {
    checks=$((checks + 1))
    if printf '%s\n' "$out" | grep -qF "$2"; then
        fail "$1: the message must not claim '$2'; out: $out"
    fi
}

check_rc() {
    checks=$((checks + 1))
    case $2 in
        0)
            if [ "$rc" -ne 0 ]; then
                fail "$1: expected status 0, got $rc; out: $out"
            fi
            ;;
        *)
            if [ "$rc" -eq 0 ]; then
                fail "$1: expected a non-zero status, got 0; out: $out"
            fi
            ;;
    esac
}

echo "== the corpse: the instance is reported running and its guest answers nothing =="

# The incident itself. Condition 2 says `Running`, condition 3 says the guest is gone, so the
# instance is killed first — a plain `colima start` refuses while it looks running — and started.
run_case "corpse"
check_rc "corpse" 0
check_log "corpse" "limactl|stop -f colima"
check_log "corpse" "colima|start"
check_out "corpse" "reported running while its guest answered nothing"
check_out "corpse" "stopped it with 'limactl stop -f' and started it again"
# The user must be told before the slow part: silence for a minute was reported as a hang.
check_out "corpse" "every step is bounded"
check_out "corpse" "may take a minute and prints nothing here"

echo "== a daemon that hangs, with the same dead VM =="

# The shape that makes the daemon bound necessary: with the host agent dead and its forwarder alive,
# the forwarder owns the socket and accepts the connection, so `docker info` waits instead of
# failing. Budget five tenths of a second; without a bound this case would never finish.
run_case "hang daemon" daemon=hang dbudget=5
check_rc "hang daemon" 0
check_log "hang daemon" "colima|start"

echo "== an SSH probe that hangs, with the same dead VM =="

# The same shape one step further in: `limactl shell` against a forwarder whose guest is gone never
# returns either. If the probe were unbounded, the diagnosis would stall *before* it could fire.
run_case "hang guest" guest=hang gbudget=5
check_rc "hang guest" 0
check_log "hang guest" "colima|start"

echo "== a colima start that hangs =="

# The repair itself must be bounded too: a start that never returns would leave the doctor silent
# forever. Budget five tenths, so this case finishes instead of becoming the bug it is testing for.
run_case "hang start" startmode=hang sbudget=5
check_rc "hang start" 1
check_not_out "hang start" "recovered the carrier"

echo "== a hanging daemon with nothing to recover =="

# The bound must also *stop*: if the recovery cannot fire (here: not macOS), the call returns
# instead of waiting on the CLI that is not answering.
run_case "bounded" daemon=hang os=Linux dbudget=5
check_rc "bounded" 1
check_no_log "bounded" "colima|start"
check_no_log "bounded" "limactl|list"

echo "== negative controls: the diagnosis must not fire =="

# A live guest means condition 3 fails: whatever is wrong with the daemon, it is not this fault, and
# nothing is restarted.
run_case "live guest" guest=0
check_rc "live guest" 1
check_log "live guest" "limactl|shell"
check_no_log "live guest" "colima|start"

# Not macOS: Colima is not a carrier this script drives there.
run_case "not macOS" os=Linux
check_rc "not macOS" 1
check_no_log "not macOS" "limactl|list"
check_no_log "not macOS" "colima|start"

# No instance at all: there is nothing to recover and the printed advice stands. Starting a carrier
# that was never created here would be this script provisioning a machine.
run_case "no instance" name=""
check_rc "no instance" 1
check_log "no instance" "limactl|list"
check_no_log "no instance" "colima|start"

# The common case: the daemon answers, so nothing is inspected and nothing is touched.
run_case "healthy" daemon=ok
check_rc "healthy" 0
check_no_log "healthy" "limactl|list"
check_no_log "healthy" "colima|start"
check_not_out "healthy" "every step is bounded"

echo "== an instance that is simply stopped =="

# The ordinary failure the printed advice already covers: the state file agrees the VM is off, so the
# message must say "started" and must not claim a force-stop that changed nothing.
run_case "stopped" status=Stopped
check_rc "stopped" 0
check_log "stopped" "colima|start"
check_out "stopped" "not running (status: Stopped)"
check_out "stopped" "started it again"
check_not_out "stopped" "stopped it with 'limactl stop -f'"

echo
if [ "$failures" -eq 0 ]; then
    echo "carrier self-recovery: $checks checks, all passed"
    exit 0
fi
echo "carrier self-recovery: $failures of $checks checks FAILED"
exit 1

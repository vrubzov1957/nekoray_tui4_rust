#!/bin/sh
# Contract test for the container exit's engine selection (`packaging/zapret-ctr/entrypoint.sh`).
#
# The entrypoint's only new decision is *which* binary to start, and it is a decision the script
# cannot make from `argv.txt` — `nfqws` and `nfqws2` take the same shape of command line and differ
# in nearly every flag. It therefore reads the bundle's `engine` file, and three things about that are
# worth a test rather than a reading:
#
#   * a bundle with **no** `engine` file starts `nfqws`, so an exit written before zapret2 (or an
#     image built before it) behaves exactly as it did;
#   * `engine=nfqws2` starts `/opt/zapret2/nfqws2` and nothing else;
#   * an **unknown** engine name is refused rather than silently falling back to `nfqws`.
#
# That last one is the point of the test. A catch-all branch would produce a container that is up,
# holding the queue, and desynchronising with the wrong engine for the chosen strategy — and no
# other layer can see it, because everything the host knows says the bundle was written correctly.
#
# The engines here are fake: each records the argv it was handed and then sleeps, so the test
# observes *which binary ran* without needing NFQUEUE, root, or a real exit. The real thing is
# exercised by `just zapret-ctr-build` and the acceptance checklist (handbook §20.6).
#
# The paths the script uses are absolute (`/etc/zapret`, `/usr/local/bin`, `/opt/zapret2`, `/zapret`)
# because it is an image entrypoint, so this test runs the script with those four directories pointed
# at a sandbox through the environment overrides below. The overrides are read **only** by this test
# harness — the entrypoint takes them as `${VAR:-default}`, so an unset variable in a real container
# yields the real paths, and a maliciously-set variable cannot shorten a path it already owns.
set -eu

root="$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)"
entrypoint="$root/packaging/zapret-ctr/entrypoint.sh"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-entrypoint-test.XXXXXX")"
# shellcheck disable=SC2329  # invoked indirectly, through the EXIT trap below
cleanup() {
    # The fakes `sleep 30`; they are children of the entrypoint, which the case functions already
    # killed, so a leftover would be a leaked process rather than a leftover directory.
    pkill -f "$tmp/fakebin" 2>/dev/null || true
    rm -rf "$tmp"
}
trap cleanup EXIT HUP INT TERM

failures=0
checks=0

fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}

# The fake engines. Each appends its own name, its argument **count**, and then one line per
# argument, to a log; then it sleeps long enough that the entrypoint's liveness loop is still polling
# when we kill it.
#
# One line per argument rather than `"$*"`, because `"$*"` joins the arguments with a space and so
# cannot tell "one token containing a space" from "two tokens" — which is exactly the distinction the
# argv transport turns on, and the reason this file has a case for it at all.
make_fakes() {
    mkdir -p "$tmp/fakebin" "$tmp/opt/zapret2" "$tmp/etc/zapret" "$tmp/zapret"
    for name in nfqws sing-box; do
        cat > "$tmp/fakebin/$name" <<'EOF_FAKE'
#!/bin/sh
{
    printf '%s\targc=%s\n' "$(basename "$0")" "$#"
    for arg in "$@"; do printf 'ARG[%s]\n' "$arg"; done
} >> "$NEKOTUI_TEST_LOG"
sleep 30
EOF_FAKE
        chmod +x "$tmp/fakebin/$name"
    done
    # `nfqws2` lives at the container's real location under the override, so the test proves the
    # *path* the script chose, not just that some binary ran.
    cat > "$tmp/opt/zapret2/nfqws2" <<'EOF_FAKE'
#!/bin/sh
{
    printf '%s\targc=%s\n' "$(basename "$0")" "$#"
    for arg in "$@"; do printf 'ARG[%s]\n' "$arg"; done
} >> "$NEKOTUI_TEST_LOG"
sleep 30
EOF_FAKE
    chmod +x "$tmp/opt/zapret2/nfqws2"
}

# Run the entrypoint against a bundle and return the name the fake engine logged.
#
# `NEKOTUI_TEST_*` are read by the fakes and by this function only. `PATH` is left alone: the script
# calls the engines by absolute path, which is exactly the property the fake layout tests.
run_case() {
    label=$1
    engine=$2
    # The command line, one token per line, as the host writes it. The default is the ordinary shape;
    # the whitespace case passes its own.
    argv=${3:-'--qnum=200
--filter-tcp=80,443'}
    log="$tmp/log-$label"
    : > "$log"

    rm -f "$tmp/etc/zapret/engine"
    if [ "$engine" != "__absent__" ]; then
        printf '%s' "$engine" > "$tmp/etc/zapret/engine"
    fi
    printf '%s\n' "$argv" > "$tmp/etc/zapret/argv.txt"
    printf '{"log":{"level":"warn"},"inbounds":[{"type":"socks","tag":"socks-in","listen_port":2080}]}' \
        > "$tmp/etc/zapret/singbox.json"

    NEKOTUI_TEST_LOG="$log" \
        NEKOTUI_ZAPRET_MOUNT_DIR="$tmp/etc/zapret" \
        NEKOTUI_ZAPRET_WORK_DIR="$tmp/zapret" \
        NEKOTUI_ZAPRET_BIN_DIR="$tmp/fakebin" \
        NEKOTUI_ZAPRET_ZAPRET2_BIN_DIR="$tmp/opt/zapret2" \
        NEKOTUI_ZAPRET_NFT="$tmp/fakebin/nft" \
        sh "$entrypoint" > "$tmp/out-$label" 2> "$tmp/err-$label" &
    child=$!

    # The script starts sing-box first and the engine second, so the case is only observable once the
    # log holds a banner from **both** children. Counting banners rather than lines is what makes that
    # true now that each fake writes one line per argument: sing-box alone writes several, so a line
    # count would let the poll return before the engine had even been started.
    waited=0
    while [ "$waited" -lt 200 ]; do
        banners=$(grep -c 'argc=' "$log" 2>/dev/null || true)
        if [ "${banners:-0}" -ge 2 ]; then
            break
        fi
        sleep 0.05
        waited=$((waited + 1))
    done

    # Kill the entrypoint and everything it started. `sh` here is a session, so killing the process
    # group is what actually stops the sleeping fakes.
    kill "$child" 2>/dev/null || true
    pkill -P "$child" 2>/dev/null || true
    wait "$child" 2>/dev/null || true

    cat "$log" 2>/dev/null || true
}

make_fakes
# `nft` is absent on the test host, and the script only runs it when a rule exists — which these
# cases never provide, so nothing has to stand in for it.
:

echo "== engine selection =="

# The assertions read the log one line at a time. `case` cannot be used here: the log is two lines
# (`sing-box`, then the engine), and a glob anchored at the start of a multi-line string matches only
# the first line — which is how "must start nfqws" came to be answered by the sing-box line.

# Assert that `name` ran, and that `other` did not, in one call.
check_engine() {
    label=$1
    expected=$2
    forbidden=$3
    out=$4
    checks=$((checks + 1))
    if printf '%s\n' "$out" | grep -q "^$expected	"; then
        :
    else
        fail "$label: expected $expected to start, log was: ${out:-<nothing ran>}"
    fi
    checks=$((checks + 1))
    if printf '%s\n' "$out" | grep -q "^$forbidden	"; then
        fail "$label: $forbidden must not start alongside $expected, log was: $out"
    fi
}

# 1. No `engine` file: the pre-zapret2 shape, which must behave exactly as it did before.
out=$(run_case absent __absent__)
check_engine "absent engine file" nfqws nfqws2 "$out"
checks=$((checks + 1))
if printf '%s\n' "$out" | grep -q -- '--qnum=200'; then
    :
else
    fail "the argv must reach the engine verbatim, log was: ${out:-<nothing ran>}"
fi

# 2. `engine=nfqws`: the explicit z1 case, unchanged from before this file existed.
out=$(run_case nfqws nfqws)
check_engine "engine=nfqws" nfqws nfqws2 "$out"

# 3. `engine=nfqws2`: the zapret2 case, and the binary must be the one under the zapret2 directory.
out=$(run_case nfqws2 nfqws2)
check_engine "engine=nfqws2" nfqws2 nfqws "$out"

# The sing-box child is launched in every case, and must still be running — an exit whose listener is
# gone is "up and unreachable", which the script's supervision exists to prevent.
checks=$((checks + 1))
if printf '%s\n' "$out" | grep -q '^sing-box	'; then
    :
else
    fail "the SOCKS listener must start alongside either engine, log was: $out"
fi

echo "== an unknown engine name is refused =="

# 4. The refusal case. A catch-all branch would pass case 1 and 2 and silently break this one, which
# is why it is asserted separately rather than folded into the dispatch cases above.
rm -f "$tmp/etc/zapret/engine"
printf 'nfqws3' > "$tmp/etc/zapret/engine"
printf -- '--qnum=200\n' > "$tmp/etc/zapret/argv.txt"
printf '{"inbounds":[{"listen_port":2080}]}' > "$tmp/etc/zapret/singbox.json"
set +e
NEKOTUI_TEST_LOG="$tmp/log-bogus" \
    NEKOTUI_ZAPRET_MOUNT_DIR="$tmp/etc/zapret" \
    NEKOTUI_ZAPRET_WORK_DIR="$tmp/zapret" \
    NEKOTUI_ZAPRET_BIN_DIR="$tmp/fakebin" \
    NEKOTUI_ZAPRET_ZAPRET2_BIN_DIR="$tmp/opt/zapret2" \
    sh "$entrypoint" > "$tmp/out-bogus" 2> "$tmp/err-bogus"
status=$?
set -e
checks=$((checks + 1))
if [ "$status" -eq 0 ]; then
    fail "an unknown engine name must exit non-zero, got status 0"
fi
checks=$((checks + 1))
if grep -q "unknown engine" "$tmp/err-bogus"; then
    :
else
    fail "an unknown engine name must say so on stderr; got: $(cat "$tmp/err-bogus")"
fi
checks=$((checks + 1))
if [ -s "$tmp/log-bogus" ]; then
    fail "an unknown engine name must start no engine at all, got: $(cat "$tmp/log-bogus")"
fi

echo "== a z2 request against a z1-only image is refused =="

# 5. The image without zapret2. `just zapret-ctr-build` always produces one with it, so this is the
# state of an image built before ADR-0076 — and a z2 exit pointed at it must fail loudly rather than
# run under nfqws.
rm -f "$tmp/opt/zapret2/nfqws2"
rm -f "$tmp/etc/zapret/engine"
printf 'nfqws2' > "$tmp/etc/zapret/engine"
set +e
NEKOTUI_TEST_LOG="$tmp/log-noz2" \
    NEKOTUI_ZAPRET_MOUNT_DIR="$tmp/etc/zapret" \
    NEKOTUI_ZAPRET_WORK_DIR="$tmp/zapret" \
    NEKOTUI_ZAPRET_BIN_DIR="$tmp/fakebin" \
    NEKOTUI_ZAPRET_ZAPRET2_BIN_DIR="$tmp/opt/zapret2" \
    sh "$entrypoint" > "$tmp/out-noz2" 2> "$tmp/err-noz2"
status=$?
set -e
checks=$((checks + 1))
if [ "$status" -eq 0 ]; then
    fail "a z2 exit against an image without nfqws2 must exit non-zero, got status 0"
fi
checks=$((checks + 1))
if [ -s "$tmp/log-noz2" ]; then
    fail "a z2 exit against an image without nfqws2 must start no engine, got: $(cat "$tmp/log-noz2")"
fi

echo "== a token is a token, whatever is in it =="

# 7. The argv transport, which is the reason this case exists at all (ADR-0094).
#
# `$(cat argv.txt)` word-split the file and then pathname-expanded it. ZapretGUI's own zapret2 presets
# name their profiles in prose, so `--name=Все сайты (айпи)` reached the engine as three arguments and
# the strategy was refused — two shipped presets became unrunnable, and the refusal aborted the sweep
# that met them. A `*` in a token was worse: it expanded against the working directory, which holds
# the strategy's own assets, so the engine was handed a list of files nobody asked for.
#
# Both are asserted here against the real script, because both are silent: the container comes up and
# the engine desynchronises something, just not what the strategy said.
# The working directory holds the strategy's own assets, so a bare glob token is what the old reader
# would have replaced with them. The decoy makes that visible instead of a no-op: an unmatched glob
# stays literal, so without a file to match, both readers would have agreed.
: > "$tmp/zapret/decoy.txt"
prose_argv='--qnum=200
--name=Все сайты (айпи)
*.txt'
out=$(run_case transport nfqws "$prose_argv")
checks=$((checks + 1))
if printf '%s\n' "$out" | grep -q '^ARG\[--name=Все сайты (айпи)\]$'; then
    :
else
    fail "a token with spaces must arrive as one argument, log was: $out"
fi
checks=$((checks + 1))
if printf '%s\n' "$out" | grep -q '^ARG\[\*\.txt\]$'; then
    :
else
    fail "a glob token must arrive verbatim, not expanded, log was: $out"
fi
checks=$((checks + 1))
if printf '%s\n' "$out" | grep -q '^ARG\[decoy\.txt\]$'; then
    fail "a glob token must not be pathname-expanded against the working directory, log was: $out"
fi
checks=$((checks + 1))
if printf '%s\n' "$out" | grep -q '^nfqws	argc=3$'; then
    :
else
    fail "three lines of argv must be exactly three arguments, log was: $out"
fi

echo "== a missing argv is still refused =="

# 6. The pre-existing contract, kept here so the engine work cannot quietly have broken it.
rm -f "$tmp/etc/zapret/argv.txt"
set +e
NEKOTUI_TEST_LOG="$tmp/log-noargv" \
    NEKOTUI_ZAPRET_MOUNT_DIR="$tmp/etc/zapret" \
    NEKOTUI_ZAPRET_WORK_DIR="$tmp/zapret" \
    NEKOTUI_ZAPRET_BIN_DIR="$tmp/fakebin" \
    NEKOTUI_ZAPRET_ZAPRET2_BIN_DIR="$tmp/opt/zapret2" \
    sh "$entrypoint" > "$tmp/out-noargv" 2> "$tmp/err-noargv"
status=$?
set -e
checks=$((checks + 1))
if [ "$status" -eq 0 ]; then
    fail "a bundle with no argv.txt must exit non-zero, got status 0"
fi

echo
if [ "$failures" -eq 0 ]; then
    echo "entrypoint engine selection: $checks checks, all passed"
    exit 0
fi
echo "entrypoint engine selection: $failures of $checks checks FAILED"
exit 1
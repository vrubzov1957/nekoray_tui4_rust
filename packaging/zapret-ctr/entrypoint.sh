#!/bin/sh
# The container exit's entrypoint (handbook §3.3, §5).
#
# It does three things and nothing else: install the capture rule the host rendered, start the SOCKS
# listener, and start the engine. There is no agent and no protocol (Р8): everything this needs is a
# file in `/etc/zapret`, and everything the host needs is the published loopback port.
#
# # Why the rule is optional and the argv is not
#
# A strategy that declares no capture window is a legitimate strategy — the host renders no rule for
# it and reports it as degraded rather than refusing it — so a missing `rule.nft` means "nothing to
# steer" rather than "the mount failed". A missing `argv.txt` is the other case: without it there is
# no engine to start, and starting nothing while staying up would be a container that looks healthy
# and is not.
#
# # Why both halves are supervised here
#
# Either half alone is a lie. A container whose SOCKS listener is gone but whose engine still holds
# the queue is "up and unreachable"; one whose engine died is "up and not desynchronising". Both must
# read as **stopped**, which is why this script exits as soon as either child does and takes the other
# with it. `--restart` is deliberately not used by the launcher for the same reason: a crashed exit
# should be visible, not silently resurrected (handbook §5.4).
#
# It starts exactly one engine, and which one is **stated by the bundle** rather than guessed from the
# argv — `nfqws` and `nfqws2` take the same shape of command line and differ in nearly every flag, so
# nothing in `argv.txt` identifies the binary. See ADR-0076.
set -eu

# The four locations this script touches. They are overridable only so that
# `scripts/test-zapret-entrypoint.sh` can run the real script — not a paraphrase of it — in a
# sandbox, with fake engines, on a machine with no `/etc/zapret` and no NFQUEUE. Each default is the
# real container path, so an image that sets nothing (which is every image) is unaffected, and a
# value can only ever point the script *within* a tree the caller already controls.
mount_dir=${NEKOTUI_ZAPRET_MOUNT_DIR:-/etc/zapret}
work_dir=${NEKOTUI_ZAPRET_WORK_DIR:-/zapret}
bin_dir=${NEKOTUI_ZAPRET_BIN_DIR:-/usr/local/bin}
zapret2_bin_dir=${NEKOTUI_ZAPRET_ZAPRET2_BIN_DIR:-/opt/zapret2}

if [ ! -s "$mount_dir/argv.txt" ]; then
    echo "zapret-exit: $mount_dir/argv.txt is missing or empty" >&2
    echo "zapret-exit: the product renders it, so this container was not started by it —" >&2
    echo "zapret-exit: start one with 'nekotui zapret exit up <strategy>'" >&2
    exit 2
fi

# The published image carries no bol-van bytes (ADR-0031); it fetches them into the host-mounted
# cache on first use. A locally built image has them already and sets no `NEKOTUI_ZAPRET_FETCH`.
if [ "${NEKOTUI_ZAPRET_FETCH:-0}" = "1" ]; then
    fetch_script=${NEKOTUI_ZAPRET_FETCH_SCRIPT:-/usr/local/bin/fetch-engines.sh}
    if [ ! -x "$bin_dir/nfqws" ] || [ ! -x "$zapret2_bin_dir/nfqws2" ]; then
        if [ ! -x "$fetch_script" ]; then
            echo "zapret-exit: this image has no engines and no $fetch_script" >&2
            exit 2
        fi
        "$fetch_script" || {
            echo "zapret-exit: the pinned engines could not be fetched; the exit cannot start" >&2
            exit 2
        }
    fi
fi

# **Which engine runs** is the one thing this script cannot infer. `nfqws` and `nfqws2` take the same
# shape of argv and differ in almost every flag, so the name of the binary is chosen from the bundle's
# `engine` file, not guessed from the argv. `nfqws` is the default when the file is absent, which is
# what an image or a bundle predating zapret2 sees — so this cannot alter the behaviour of an existing
# z1 exit (ADR-0076).
#
# It is resolved **here, before anything is started**, and that ordering is a fix rather than a
# preference. It used to sit after the listener was launched, so a bundle asking for an engine this
# image does not have left a `sing-box` running behind the refusal — a SOCKS listener on a netns
# nothing steers, which is the "up and unreachable" state this script's own supervision exists to
# prevent. In a container the entrypoint's exit takes the child with it, so the leak was invisible;
# the contract test caught it, which is what it is for.
engine=nfqws
if [ -s "$mount_dir/engine" ]; then
    # Newline-free by contract (`exit::write` writes it without one), so `cat` is the whole read.
    engine=$(cat "$mount_dir/engine")
fi

# A dispatch on an explicit list, with no catch-all that starts `nfqws`. Falling back would turn a
# corrupt or unexpected value into a container that is up, bound to the queue, and running the
# **wrong** engine for the chosen strategy — a state no other layer could detect, and the exact
# silent-degradation shape this whole exit track exists to remove. Refusing is loud and immediate,
# and now it is immediate in the literal sense too: nothing has been started yet.
case "$engine" in
    nfqws) engine_bin="$bin_dir/nfqws" ;;
    nfqws2)
        engine_bin="$zapret2_bin_dir/nfqws2"
        if [ ! -x "$engine_bin" ]; then
            echo "zapret-exit: the strategy asks for the zapret2 engine but this image has no" >&2
            echo "zapret-exit: $engine_bin — rebuild it with 'just zapret-ctr-build'" >&2
            exit 2
        fi
        ;;
    *)
        echo "zapret-exit: $mount_dir/engine names an unknown engine: $engine" >&2
        echo "zapret-exit: expected 'nfqws' or 'nfqws2'" >&2
        exit 2
        ;;
esac

if [ -s "$mount_dir/rule.nft" ]; then
    # NET_ADMIN is what this needs; the launcher grants it. A failure here is fatal on purpose: an
    # exit that cannot steer is an exit that cannot do the one thing it exists for, and continuing
    # would produce the "enabled but nothing happens" state this whole track was opened to remove.
    nft -f "$mount_dir/rule.nft"
    echo "zapret-exit: capture rule installed"
else
    echo "zapret-exit: no capture rule — the strategy declares no window, so nothing is steered"
fi

# The engine's working directory, which is where it opens the names in its argv.
cd "$work_dir"

"$bin_dir/sing-box" run -c "$mount_dir/singbox.json" &
sing_box_pid=$!

# The command line is **one token per line**, and it is read as lines.
#
# It used to be read with `$(cat …)`, which is word-splitting and then pathname expansion, and that
# was a lie about the format the host writes (ADR-0094). Two ways it broke a strategy, both silent:
#
# * A token containing whitespace arrived as two arguments. ZapretGUI's own zapret2 presets name
#   their profiles in prose — `--name=Все сайты (айпи)` — so the engine was handed a command line
#   nobody compiled, which is exactly the failure this whole exit track exists to stop producing.
# * A token containing `*`, `?` or `[` was **expanded against the working directory**, which holds
#   the strategy's own assets. A `--hostlist=*.txt` would have become a list of every list file.
#
# `IFS= read -r` takes the whole line and nothing but the line, and `"$@"` hands each token on
# unmodified — no splitting, no expansion, no quote removal. The `|| [ -n "$token" ]` is what keeps a
# last line with no trailing newline: `read` reports end-of-file *and* fills the variable, and
# without the test that final token would be dropped.
#
# Which binary reads it was resolved above, before anything was started — `$engine_bin` is already
# the path this bundle asked for, or this script has already exited.
set --
while IFS= read -r token || [ -n "$token" ]; do
    set -- "$@" "$token"
done < "$mount_dir/argv.txt"

"$engine_bin" "$@" &
engine_pid=$!

echo "zapret-exit: socks on :$(sed -n 's/.*"listen_port": *\([0-9]*\).*/\1/p' "$mount_dir/singbox.json")" \
     "· $engine pid $engine_pid"

# `wait -n` is not in POSIX `sh` and Debian's is `dash`, so the liveness of both children is polled
# instead. One second is well below the time a user notices, and the alternative would be a shell
# dependency the image does not have.
while kill -0 "$sing_box_pid" 2>/dev/null && kill -0 "$engine_pid" 2>/dev/null; do
    sleep 1
done

echo "zapret-exit: a child exited; stopping the other" >&2
kill "$sing_box_pid" "$engine_pid" 2>/dev/null || true
exit 1

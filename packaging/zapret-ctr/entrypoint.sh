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
set -eu

mount_dir=/etc/zapret

if [ ! -s "$mount_dir/argv.txt" ]; then
    echo "zapret-exit: $mount_dir/argv.txt is missing or empty" >&2
    echo "zapret-exit: the product renders it, so this container was not started by it —" >&2
    echo "zapret-exit: start one with 'nekotui zapret exit up <strategy>'" >&2
    exit 2
fi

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
cd /zapret

sing-box run -c "$mount_dir/singbox.json" &
sing_box_pid=$!

# The command line is one token per line and is word-split here, which is why the host refuses to
# write a token containing whitespace (`zapret::exit`'s module docs). Quoting the whole thing would
# pass it to `nfqws` as a single argument.
# shellcheck disable=SC2046
nfqws $(cat "$mount_dir/argv.txt") &
nfqws_pid=$!

echo "zapret-exit: socks on :$(sed -n 's/.*"listen_port": *\([0-9]*\).*/\1/p' "$mount_dir/singbox.json")" \
     "· nfqws pid $nfqws_pid"

# `wait -n` is not in POSIX `sh` and Debian's is `dash`, so the liveness of both children is polled
# instead. One second is well below the time a user notices, and the alternative would be a shell
# dependency the image does not have.
while kill -0 "$sing_box_pid" 2>/dev/null && kill -0 "$nfqws_pid" 2>/dev/null; do
    sleep 1
done

echo "zapret-exit: a child exited; stopping the other" >&2
kill "$sing_box_pid" "$nfqws_pid" 2>/dev/null || true
exit 1

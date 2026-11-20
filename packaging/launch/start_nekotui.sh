#!/bin/sh
# Launch the bundle this script sits in — the portable counterpart of the installed launcher.
#
# A staged bundle (`just package` → `dist/<platform>/`, or an unpacked release archive) carries
# `nekotui`, `nekotuid`, both engines in `bin/` and this pair of scripts. The product already
# knows how to find all of them; what a person needs is one file to run.
#
# **The name carries the product on purpose.** A bundle is meant to be copied wherever it is
# convenient — including a directory on `PATH` — and a bare `start` is a name the world has already
# taken: it is a **cmd builtin** on Windows (which is why `start.cmd` there would never run as typed),
# and a generic verb anywhere else. `start_nekotui` cannot be shadowed by a shell and cannot shadow
# somebody else's tool.
#
# **No engine path is set here, on purpose.** The product resolves `<exe dir>/bin/sing-box`,
# `bin/sing-box-lx` and `bin/xray` beside itself and prefers them over anything the environment says —
# `NEKOTUI_SING_BOX` and its siblings are only the fallback for a build that has no bundle around it
# (`ADR-0018`) — so a launcher that exported paths could only disagree with the directory it was
# shipped in. What *is* cleared is the pair a development shell leaves behind: `NEKOTUI_HOME` (which
# would point this bundle at `target/dev-home`) and `NEKOTUI_DAEMON_EXE` (which would point it at a
# daemon from a build tree).
#
# `NEKOTUI_RESTORE` is deliberately **not** touched. It is the one variable a launch may legitimately
# carry, and `start_nekotui_sticky.sh` exists to set it for this script rather than to duplicate the
# launch.
#
# Everything else — which backend, which ports, the in-engine switch — is the product's decision, not
# a launcher's (`ADR-0063`). Arguments are passed through untouched.
set -eu

here="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
ui="$here/nekotui"
if [ ! -x "$ui" ]; then
    echo "start_nekotui: no nekotui next to this script in $here" >&2
    echo "start_nekotui: run it from a staged dist/<platform> or an unpacked release archive" >&2
    exit 1
fi

unset NEKOTUI_HOME
unset NEKOTUI_DAEMON_EXE
exec "$ui" "$@"

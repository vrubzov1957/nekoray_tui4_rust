#!/bin/sh
# Launch the staged release bundle for the current platform.
#
# This runs the release build from `dist/<platform>/` instead of the development build in
# `target/debug/`, and it deliberately behaves exactly like an installed release: the platform's own
# application directories hold the state, and the daemon/embedded choice is made in-app. The script
# selects no backend. `nekotui` started without flags prefers a compatible running daemon and
# otherwise owns the runtime in embedded mode, and the in-app Engine switch moves between the two
# while the TUI is running, so an external daemon flag here would only fight that logic.
#
# `NEKOTUI_RESTORE` passes through untouched, like every variable this script does not name. It is
# not a flag for this run either: the restore is the **daemon's** (`ADR-0166`), and the value is
# recorded by the install (`d`) rather than by the launch. `just run-package-dar` is the recipe that
# sets it; `docs/release.md` explains the three values.
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$root"

platform="$(sh scripts/platform.sh host-platform)"
dir="$root/dist/$platform"

exe=""
case "$platform" in
    windows-*) exe=".exe" ;;
esac

ui="$dir/nekotui$exe"
daemon="$dir/nekotuid$exe"
sing_box="$dir/bin/sing-box$exe"
sing_box_lx="$dir/bin/sing-box-lx$exe"
xray="$dir/bin/xray$exe"
mieru="$dir/bin/mieru$exe"

if [ ! -d "$dir" ]; then
    echo "no staged release bundle for $platform: $dir" >&2
    echo "run: just package" >&2
    exit 1
fi
for required in "$ui" "$daemon" "$sing_box" "$sing_box_lx" "$xray" "$mieru"; do
    if [ ! -f "$required" ]; then
        echo "staged bundle is incomplete: missing $required" >&2
        echo "run: just package" >&2
        exit 1
    fi
done

# `nekotuid-background.exe` is Windows-only — it is the windowless daemon the service registration
# starts (`ADR-0162`), and a bundle without it would install a service whose action is a closable
# console window again. The list above is shared by every platform, so this is its one
# platform-specific member.
if [ "$exe" = ".exe" ] && [ ! -f "$dir/nekotuid-background.exe" ]; then
    echo "staged bundle is incomplete: missing $dir/nekotuid-background.exe" >&2
    echo "run: just package" >&2
    exit 1
fi

# No raw-tier engine check here any more. The bundle never carries a host engine (ADR-0031) and the
# `just zapret-pkg-*` recipes that used to stage one for a local preflight are gone: the raw tier runs
# in a container exit and its lifecycle belongs to the product (`nekotui zapret exit up|down|status`).
# A packaged run is complete as staged.
#
# The **catalog** is the one thing that is not staged, and cannot be: this script unsets
# `NEKOTUI_HOME` below so the app resolves the platform's own application directories, which is where
# an installed release keeps its database. `just zapret-ctr-setup` prepares the *container tier's own
# sandbox* (`target/ctr-home`) and therefore does **not** populate them, so a packaged run that only
# ran `setup` starts with an empty strategy list — the raw tier toggles over nothing and it reads as
# "zapret is broken" rather than as a missing import. `just zapret-ctr-import-app` is the recipe that
# writes into this home. The image needs no such step: a docker image is global to the daemon, and the
# product probes it with `image inspect` rather than looking for a receipt in the app's home.

# A packaged run stores its catalog, configuration and logs in the platform's own application
# directories, exactly like an installed release: `~/Library/Application Support/NekoTUI` and
# `~/Library/Logs/NekoTUI` on macOS, the `$XDG_CONFIG_HOME`/`$XDG_DATA_HOME`/`$XDG_STATE_HOME`
# triple on Linux, `%APPDATA%\NekoTUI` and `%LOCALAPPDATA%\NekoTUI` on Windows. Nothing is written
# into the build tree, so the state survives `rm -rf target` and `just clean`. (`just dev` keeps its
# deliberately disposable `target/dev-home` sandbox instead.) An inherited `NEKOTUI_HOME` from a dev
# shell would silently reintroduce the build-tree home, so it is cleared rather than merely unset
# for the child.
unset NEKOTUI_HOME || true
export NEKOTUI_SING_BOX="$sing_box"
export NEKOTUI_SING_BOX_LX="$sing_box_lx"
export NEKOTUI_XRAY="$xray"

# The packaged daemon needs no launcher wrapper: it is a sibling of `nekotui`, it discovers the
# bundled sing-box/Xray in the bundle's own `bin/` directory, and it resolves the same platform
# application directories on its own. Registering the bundle's `nekotuid` directly also keeps a
# service installed from a packaged run working after the build tree is removed, which a launcher
# generated under `target/` could not. An inherited `NEKOTUI_DAEMON_EXE` from an earlier dev shell
# would only point at a path this bundle does not own, so it is cleared.
unset NEKOTUI_DAEMON_EXE || true

exec "$ui" "$@"

#!/bin/sh
# Launch the staged release bundle for the current platform.
#
# This runs the release build from `dist/<platform>/` instead of the development build in
# `target/debug/`, and it deliberately behaves exactly like an installed release: the platform's own
# application directories hold the state, and the daemon/embedded choice is made in-app. The script
# selects no backend. `nekotui` started without flags prefers a compatible running daemon and
# otherwise owns the runtime in embedded mode, and the in-app Engine switch moves between the two
# while the TUI is running, so an external daemon flag here would only fight that logic.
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
xray="$dir/bin/xray$exe"

if [ ! -d "$dir" ]; then
    echo "no staged release bundle for $platform: $dir" >&2
    echo "run: just package" >&2
    exit 1
fi
for required in "$ui" "$daemon" "$sing_box" "$xray"; do
    if [ ! -f "$required" ]; then
        echo "staged bundle is incomplete: missing $required" >&2
        echo "run: just package" >&2
        exit 1
    fi
done

# No raw-tier engine check here any more. The bundle never carries a host engine (ADR-0031) and the
# `just zapret-pkg-*` recipes that used to stage one for a local preflight are gone: the raw tier runs
# in a container exit, whose ecosystem is prepared by `just zapret-ctr-setup` and whose lifecycle the
# product owns (`nekotui zapret exit up|down|status`). A packaged run is complete as staged.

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
export NEKOTUI_XRAY="$xray"

# The packaged daemon needs no launcher wrapper: it is a sibling of `nekotui`, it discovers the
# bundled sing-box/Xray in the bundle's own `bin/` directory, and it resolves the same platform
# application directories on its own. Registering the bundle's `nekotuid` directly also keeps a
# service installed from a packaged run working after the build tree is removed, which a launcher
# generated under `target/` could not. An inherited `NEKOTUI_DAEMON_EXE` from an earlier dev shell
# would only point at a path this bundle does not own, so it is cleared.
unset NEKOTUI_DAEMON_EXE || true

exec "$ui" "$@"

#!/bin/sh
# Launch the staged release bundle for the current platform.
#
# This is the packaged counterpart of `just dev`: the same application, but the binaries come from
# `dist/<platform>/` (the release build) instead of `target/debug/`. The script deliberately does
# not select a backend. `nekotui` started without flags prefers a compatible running daemon and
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

# A packaged run gets its own home so it never mixes state with `just dev` or with an installed
# release. NEKOTUI_HOME is the only value the application truly needs: the bundled sing-box and
# Xray are discovered next to the binaries, and the daemon/embedded choice is made in-app.
package_home="$root/target/package-home"

export NEKOTUI_HOME="$package_home"
export NEKOTUI_SING_BOX="$sing_box"
export NEKOTUI_XRAY="$xray"

# ADR-0018: a service installed from this bundle must register a stable entrypoint instead of a
# path inside `dist/`, which the next `just package` replaces. The launcher therefore lives under
# `target/` and pins both the packaged daemon and the packaged home.
#
# Windows takes the other branch: `nekotuid.exe` is already a sibling of `nekotui.exe`, so daemon
# discovery succeeds on its own and an inherited `NEKOTUI_DAEMON_EXE` from an earlier dev shell
# would only point at a path this bundle does not own.
case "$(uname -s)" in
    Darwin|Linux)
        launcher="$root/target/nekotui-package/bin/nekotuid"
        mkdir -p "$(dirname -- "$launcher")"
        home_escaped="$(printf '%s' "$package_home" | sed "s/'/'\\''/g")"
        daemon_escaped="$(printf '%s' "$daemon" | sed "s/'/'\\''/g")"
        cat > "$launcher" <<LAUNCHER
#!/bin/sh
set -eu
export NEKOTUI_HOME='$home_escaped'
exec '$daemon_escaped' "\$@"
LAUNCHER
        chmod 0755 "$launcher"
        export NEKOTUI_DAEMON_EXE="$launcher"
        ;;
    *)
        unset NEKOTUI_DAEMON_EXE || true
        ;;
esac

exec "$ui" "$@"

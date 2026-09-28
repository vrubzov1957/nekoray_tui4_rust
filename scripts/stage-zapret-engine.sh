#!/bin/sh
# Stage this host's fetched zapret engine into the release bundle that `just run-package` starts.
#
# The bundle resolves the engine the way an installed app does — `<install_root>/bin/<engine>`,
# where `install_root` is the directory the executable sits in — and `just package` stages
# `sing-box` and `xray` there but deliberately stages no zapret engine (ADR-0031), so a packaged
# local run reports `zapretd is not installed at ...` until the bytes `just zapret-dev-engines`
# already fetched are copied across.
#
# The source is `target/nekotui-tools/bin` and it is only ever read: `zapret_env` points the dev
# recipes at that same directory, so the temporary `target/dev-home` sandbox and the engine it uses
# stay exactly as they were. Only what the resolver asks for travels — `zaprctl` does not, because
# the product speaks the control socket itself rather than shelling out to upstream's CLI.
#
# `--uninstall` is the inverse, for a bundle that has to be archived or copied as `just package` left
# it. It removes exactly the names the staging direction installs, so the two cannot drift.
#
# Nothing here can reach a release archive: `scripts/archive-release.py` refuses to archive a bundle
# that carries a raw-tier engine, and `just package` re-stages `dist/` from scratch, which drops
# these files again.
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$root"

uninstall=0
case "${1:-}" in
    "") ;;
    --uninstall) uninstall=1 ;;
    *) echo "unknown option: $1" >&2; echo "usage: $0 [--uninstall]" >&2; exit 2 ;;
esac

platform="$(sh scripts/platform.sh host-platform)"
os="$(sh scripts/platform.sh host-os)"
dir="$root/dist/$platform"
tools="$root/target/nekotui-tools/bin"

if [ ! -d "$dir" ]; then
    echo "no staged release bundle for $platform: $dir" >&2
    echo "run: just package" >&2
    exit 1
fi

# The files the resolver looks for, per host OS: `binary_name(RawEngineKind)` on the Rust side.
# Windows carries WinDivert next to `winws.exe` because the engine loads it from its own directory.
case "$os" in
    macos) members="zapretd" ;;
    linux) members="nfqws" ;;
    windows) members="winws.exe WinDivert.dll WinDivert64.sys cygwin1.dll" ;;
    *) echo "unsupported operating system: $os" >&2; exit 2 ;;
esac

if [ "$uninstall" -eq 1 ]; then
    removed=""
    for member in $members; do
        if [ -f "$dir/bin/$member" ]; then
            rm -f "$dir/bin/$member"
            removed="$removed $member"
        fi
    done
    if [ -z "$removed" ]; then
        echo "nothing to remove: dist/$platform/bin carries no raw-tier engine"
    else
        echo "removed from dist/$platform/bin:$removed"
    fi
    echo "the bundle is back to what 'just package' staged; 'just zapret-pkg-engines' puts it back"
    exit 0
fi

for member in $members; do
    if [ ! -f "$tools/$member" ]; then
        echo "engine not fetched: $tools/$member" >&2
        echo "run: just zapret-dev-engines" >&2
        exit 1
    fi
done

mkdir -p "$dir/bin"
staged=""
for member in $members; do
    if [ -f "$dir/bin/$member" ] && cmp -s "$tools/$member" "$dir/bin/$member"; then
        staged="$staged $member=unchanged"
        continue
    fi
    cp "$tools/$member" "$dir/bin/$member"
    chmod 755 "$dir/bin/$member"
    staged="$staged $member=copied"
done

echo "staged for $platform into dist/$platform/bin:$staged"
echo "the bundle resolves them as an install would; run: just zapret-pkg-status"
echo "re-run after every 'just package', which re-stages dist/ without them"

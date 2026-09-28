#!/bin/sh
# Stage this host's fetched zapret engine into the release bundle that `just run-package` starts.
#
# The bundle resolves the engine the way an installed app does — `<install_root>/bin/<engine>`,
# where `install_root` is the directory the executable sits in — and `just package` stages
# `sing-box` and `xray` there but deliberately stages no zapret engine (ADR-0031), so a packaged
# local run reports `zapretd is not installed at ...` until the bytes `just zapret-engines` already
# fetched are copied across.
#
# The source is `target/nekotui-tools/bin` and it is only ever read: `zapret_env` points the dev
# recipes at that same directory, so the temporary `target/dev-home` sandbox and the engine it uses
# stay exactly as they were. Only what the resolver asks for travels — `zaprctl` does not, because
# the product speaks the control socket itself rather than shelling out to upstream's CLI.
#
# Nothing here can reach a release archive: `scripts/archive-release.py` refuses to archive a bundle
# that carries a raw-tier engine, and `just package` re-stages `dist/` from scratch, which drops
# these files again.
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$root"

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

for member in $members; do
    if [ ! -f "$tools/$member" ]; then
        echo "engine not fetched: $tools/$member" >&2
        echo "run: just zapret-engines" >&2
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
echo "the bundle resolves them as an install would; run: just zapret-status-package"
echo "re-run after every 'just package', which re-stages dist/ without them"

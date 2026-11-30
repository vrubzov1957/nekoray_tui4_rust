#!/bin/sh
# Assemble the **subsystem bundle** the installer fetches with `--subsystems`.
#
# The application archive carries the binaries and nothing else (ADR-0031, ADR-0168). The ecosystem
# script and the strategy corpus are not needed to run the TUI, and putting them in the main archive
# would make every user download 3.5 MB of strategy fixtures they may never use. They are a second,
# versioned release asset instead: `install.sh --subsystems` downloads it into
# `<install_root>/subsystems/<version>/` and runs `scripts/zapret-ctr.sh` from there with
# `NEKOTUI_CTR_BIN` pointing at the installed product.
#
# The bundle is deliberately a flat copy of the paths the script already uses, rooted at the bundle
# directory: `zapret-ctr.sh` resolves its repository root as `dirname $0/..`, so the script finds
# `packaging/`, `fixtures/` and `upstream/` exactly as it does in a checkout.
#
# Usage: package-subsystems.sh <vX.Y.Z> [output-dir]
set -eu

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "usage: $0 <vX.Y.Z> [output-dir]" >&2
    exit 2
fi

version=$1
out=${2:-dist}
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
case "$out" in
    /*) ;;
    *) out="$root/$out" ;;
esac
case "$version" in
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "invalid version: $version; expected vX.Y.Z" >&2; exit 2 ;;
esac

stage="$out/.subsystems-stage.$$"
bundle="$stage/nekotui-subsystems"
rm -rf "$stage"
mkdir -p "$bundle/scripts/lib" "$bundle/packaging/zapret-ctr" \
    "$bundle/packaging/zapret-pack/bobr" "$bundle/upstream" "$bundle/fixtures"
cleanup() { rm -rf "$stage"; }
trap cleanup EXIT HUP INT TERM

cp "$root/scripts/zapret-ctr.sh" "$bundle/scripts/"
cp "$root/scripts/zapret-ctr.ps1" "$bundle/scripts/"
cp "$root/scripts/lib/toolchain.sh" "$bundle/scripts/lib/"
cp "$root/scripts/lib/toolchain.ps1" "$bundle/scripts/lib/"
cp "$root/packaging/zapret-ctr/Dockerfile" \
    "$root/packaging/zapret-ctr/Dockerfile.published" \
    "$root/packaging/zapret-ctr/entrypoint.sh" \
    "$root/packaging/zapret-ctr/fetch-engines.sh" \
    "$root/packaging/zapret-ctr/engine-pins.sh" \
    "$bundle/packaging/zapret-ctr/"
cp "$root"/packaging/zapret-pack/bobr/* "$bundle/packaging/zapret-pack/bobr/"
cp "$root/upstream/zapret.toml" "$root/upstream/zapret2.toml" "$bundle/upstream/"
cp -R "$root/fixtures/zapret" "$bundle/fixtures/zapret"
printf '%s\n' "$version" > "$bundle/VERSION"

chmod 0755 "$bundle/scripts/zapret-ctr.sh"
chmod 0755 "$bundle/packaging/zapret-ctr/entrypoint.sh" \
    "$bundle/packaging/zapret-ctr/fetch-engines.sh"

archive="$out/nekotui-subsystems.tar.gz"
rm -f "$archive"
# `COPYFILE_DISABLE` stops macOS tar from adding `._*` AppleDouble members, which would make the
# bundle's top level two directories instead of one.
COPYFILE_DISABLE=1 tar -czf "$archive" -C "$stage" nekotui-subsystems
echo "wrote $archive"

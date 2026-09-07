#!/bin/sh
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$root"
version="$(python3 - <<'PY'
import re
from pathlib import Path
text = Path('Cargo.toml').read_text(encoding='utf-8')
match = re.search(r'(?ms)^\[workspace\.package\]\s*$.*?^version\s*=\s*"([^"]+)"\s*$', text)
if match is None:
    raise SystemExit('workspace version not found')
print(match.group(1))
PY
)"

created=""
cleanup() {
    for path in $created; do
        rm -rf "$path"
    done
    rmdir dist 2>/dev/null || true
}
trap cleanup EXIT HUP INT TERM

stage_target() {
    target="$1"
    platform="$2"
    suffix="$3"
    stage="dist/nekotui-$version-$target"
    mkdir -p "$stage/bin"
    created="$created $stage"
    for name in "nekotui$suffix" "nekotuid$suffix" "bin/sing-box$suffix" "bin/xray$suffix"; do
        printf 'fake %s %s\n' "$name" "$version" > "$stage/$name"
    done
    if [ "$suffix" = ".exe" ]; then
        printf 'fake helper %s\n' "$version" > "$stage/nekotui-win-helper.exe"
    fi
    python3 scripts/archive-release.py "$target" >/dev/null
    case "$platform" in
        windows-*) archive="dist/nekotui-$platform.zip" ;;
        *) archive="dist/nekotui-$platform.tar.gz" ;;
    esac
    [ -s "$archive" ] || { echo "archive smoke failed: $archive" >&2; exit 1; }
    case "$platform" in
        windows-*) python3 - "$archive" <<'PY_ARCHIVE'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as archive:
    names = set(archive.namelist())
if not any(name.endswith('/nekotuid.exe') for name in names):
    raise SystemExit('packaged Windows archive is missing nekotuid.exe')
PY_ARCHIVE
            ;;
        *) tar -tzf "$archive" | grep -Eq '/nekotuid$' || { echo "packaged archive is missing nekotuid: $archive" >&2; exit 1; } ;;
    esac
    created="$created $archive"
}

mkdir -p dist
stage_target x86_64-unknown-linux-gnu linux-amd64 ""
stage_target aarch64-unknown-linux-gnu linux-arm64 ""
stage_target x86_64-apple-darwin darwin-amd64 ""
stage_target aarch64-apple-darwin darwin-arm64 ""
stage_target x86_64-pc-windows-msvc windows-amd64 ".exe"

sh scripts/prepare-release-metadata.sh example/nekotui "v$version" dist >/dev/null
for name in install install.sh install.ps1 version.txt checksums.txt; do
    [ -s "dist/$name" ] || { echo "metadata smoke failed: dist/$name" >&2; exit 1; }
    created="$created dist/$name"
done
[ "$(wc -l < dist/checksums.txt | tr -d ' ')" = "9" ]
! grep -q '@REPOSITORY@' dist/install dist/install.sh dist/install.ps1

# The baked repository must be accepted by the generated Unix installer. This catches accidental
# replacement of both the placeholder default and the placeholder-validation sentinel.
smoke_home="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-release-installer.XXXXXX")"
created="$created $smoke_home"
HOME="$smoke_home" \
NEKOTUI_INSTALL_ROOT="$smoke_home/app" \
NEKOTUI_BIN_DIR="$smoke_home/bin" \
sh dist/install --uninstall >/dev/null

echo "release packaging smoke: PASS"

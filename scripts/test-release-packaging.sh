#!/bin/sh
# Non-destructive release packaging smoke.
#
# Fabricates the five platform staging directories that `xtask package` produces, archives them
# with the real `scripts/archive-release.py`, generates the real installer/checksum metadata with
# `scripts/prepare-release-metadata.sh`, and finally installs the generated Linux bundle through
# the generated `install` script from a local `file://` mirror. Everything happens inside a
# temporary directory, so a real `dist/` produced by `just package` is never touched.
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$root"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-packaging.XXXXXX")"
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT HUP INT TERM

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

work="$tmp/dist"
mkdir -p "$work"

stage_target() {
    target="$1"
    platform="$2"
    stage="$work/$platform"
    suffix=""
    case "$platform" in
        windows-*) suffix=".exe" ;;
    esac
    mkdir -p "$stage/bin"
    # Executable stubs, so the generated launcher contract can actually be exercised below.
    for name in nekotui nekotuid; do
        cat > "$stage/$name$suffix" <<EOF_BIN
#!/bin/sh
printf '$name fake %s sing=%s xray=%s lx=%s daemon=%s\n' "v$version" "\${NEKOTUI_SING_BOX:-}" "\${NEKOTUI_XRAY:-}" "\${NEKOTUI_SING_BOX_LX:-}" "\${NEKOTUI_DAEMON_EXE:-}"
EOF_BIN
    done
    for name in sing-box xray sing-box-lx mieru; do
        cat > "$stage/bin/$name$suffix" <<EOF_BIN
#!/bin/sh
printf '$name fake %s\n' "v$version"
EOF_BIN
    done
    if [ -n "$suffix" ]; then
        cat > "$stage/nekotui-win-helper.exe" <<EOF_BIN
#!/bin/sh
printf 'helper fake %s\n' "v$version"
EOF_BIN
        # The windowless daemon the Windows service registration starts (`ADR-0162`). The archive
        # and bundle verifiers require it, so the smoke must stage it to stay honest.
        cat > "$stage/nekotuid-background.exe" <<EOF_BIN
#!/bin/sh
printf 'background daemon fake %s\n' "v$version"
EOF_BIN
        chmod 0755 "$stage/nekotui-win-helper.exe" "$stage/nekotuid-background.exe"
    fi
    # The launch pair every bundle carries (iteration 64): `start_nekotui` and `start_nekotui_sticky`, of which only
    # the spelling differs per platform. Stubs for the same reason as the binaries above — what this
    # smoke exercises is the archive and the bundle verifier, and both now require these members.
    if [ -n "$suffix" ]; then
        for name in start_nekotui.cmd start_nekotui_sticky.cmd; do
            printf '@echo off\r\n' > "$stage/$name"
        done
    else
        for name in start_nekotui.sh start_nekotui_sticky.sh; do
            cat > "$stage/$name" <<'EOF_LAUNCH'
#!/bin/sh
printf 'launch stub\n'
EOF_LAUNCH
            chmod 0755 "$stage/$name"
        done
    fi
    chmod 0755 "$stage/nekotui$suffix" "$stage/nekotuid$suffix" \
        "$stage/bin/sing-box$suffix" "$stage/bin/xray$suffix" "$stage/bin/sing-box-lx$suffix" "$stage/bin/mieru$suffix"

    # `install.sh` requires the packaged defaults beside the binaries (`ADR-0203`): a bundle without
    # them installs an app whose first run has no seed. `xtask package` copies the real file, so the
    # smoke stages the same member — its absence here was why this check failed on a bundle the
    # archivist considered complete.
    cp packaging/defaults/nekotui-defaults.toml "$stage/nekotui-defaults.toml"

    python3 scripts/archive-release.py "$target" "$work" >/dev/null

    case "$platform" in
        windows-*) archive="$work/nekotui-$platform.zip" ;;
        *) archive="$work/nekotui-$platform.tar.gz" ;;
    esac
    [ -s "$archive" ] || { echo "archive smoke failed: $archive" >&2; exit 1; }
}

stage_target x86_64-unknown-linux-gnu linux-amd64
stage_target aarch64-unknown-linux-gnu linux-arm64
stage_target x86_64-apple-darwin darwin-amd64
stage_target aarch64-apple-darwin darwin-arm64
stage_target x86_64-pc-windows-msvc windows-amd64

sh scripts/prepare-release-metadata.sh example/nekotui "v$version" "$work" >/dev/null
for name in install install.sh install.ps1 nekotui-subsystems.tar.gz version.txt checksums.txt; do
    [ -s "$work/$name" ] || { echo "metadata smoke failed: $work/$name" >&2; exit 1; }
done
! grep -q '@REPOSITORY@' "$work/install" "$work/install.sh" "$work/install.ps1"

# The same content contract the release workflow's assembly job enforces: one top-level
# `nekotui-<platform>` directory per archive, the required members inside it, and a checksums.txt
# that covers exactly the published assets with matching digests.
python3 scripts/verify-release-bundle.py "$work"

# The baked repository must be accepted by the generated Unix installer. This catches accidental
# replacement of both the placeholder default and the placeholder-validation sentinel.
smoke_home="$tmp/home"
mkdir -p "$smoke_home"
HOME="$smoke_home" \
NEKOTUI_INSTALL_ROOT="$smoke_home/app" \
NEKOTUI_BIN_DIR="$smoke_home/bin" \
sh "$work/install" --uninstall >/dev/null

# End-to-end: install the real generated bundle through the real generated installer. This is the
# only check that ties the archive name, the archive's inner directory and `install.sh`'s asset
# resolution together, so a rename anywhere in the packaging path cannot silently break users.
mirror_root="$tmp/releases"
mirror="$mirror_root/latest/download"
mkdir -p "$mirror"
cp "$work/version.txt" "$work/checksums.txt" "$mirror/"
cp "$work"/nekotui-*.tar.gz "$work"/nekotui-*.zip "$mirror/"
HOME="$smoke_home" \
NEKOTUI_INSTALL_ROOT="$smoke_home/app" \
NEKOTUI_BIN_DIR="$smoke_home/bin" \
NEKOTUI_DOWNLOAD_BASE="file://$mirror_root" \
sh "$work/install" --force >/dev/null

installed="$smoke_home/app/versions/v$version"
for file in nekotui nekotuid bin/sing-box bin/xray bin/sing-box-lx; do
    [ -x "$installed/$file" ] || { echo "installed bundle is incomplete: $file" >&2; exit 1; }
done
[ "$(tr -d '\r\n ' < "$smoke_home/app/current")" = "v$version" ]
output="$(HOME="$smoke_home" "$smoke_home/bin/nekotui")"
printf '%s\n' "$output" | grep -Fq "sing=$installed/bin/sing-box"
printf '%s\n' "$output" | grep -Fq "xray=$installed/bin/xray"
printf '%s\n' "$output" | grep -Fq "lx=$installed/bin/sing-box-lx"
printf '%s\n' "$output" | grep -Fq "daemon=$smoke_home/bin/nekotuid"

echo "release packaging smoke: PASS"

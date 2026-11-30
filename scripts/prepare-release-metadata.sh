#!/bin/sh
set -eu

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "usage: $0 <vX.Y.Z> [output-dir]" >&2
    exit 2
fi

version="$1"
out="${2:-dist}"
root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
case "$out" in
    /*) ;;
    *) out="$root/$out" ;;
esac

if ! printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$'; then
    echo "invalid release version: $version; expected vX.Y.Z" >&2
    exit 2
fi

mkdir -p "$out"
for name in checksums.txt nekotui-subsystems.tar.gz; do
    rm -f "$out/$name"
done

# The release carries only the platform archives, the subsystem bundle and their checksums. The
# installers live in the repository (`scripts/install.sh`, `scripts/install.ps1`) and are fetched
# from `raw.githubusercontent.com`; they are not release assets and are not baked here.

# The subsystem bundle is what `--subsystems` fetches. It is built from this checkout (the corpus,
# the ecosystem script and the container files) and named without a version in the file name: the
# release itself carries the version, and the installer stores it under `subsystems/<version>/`.
sh "$root/scripts/package-subsystems.sh" "$version" "$out" >/dev/null

required_assets="
nekotui-darwin-arm64.tar.gz
nekotui-darwin-amd64.tar.gz
nekotui-linux-amd64.tar.gz
nekotui-linux-arm64.tar.gz
nekotui-windows-amd64.zip
"
for asset in $required_assets; do
    if [ ! -f "$out/$asset" ]; then
        echo "required release archive is missing: $out/$asset" >&2
        exit 1
    fi
done

hash_file() {
    path="$1"
    name="$(basename "$path")"
    if command -v sha256sum >/dev/null 2>&1; then
        hash="$(sha256sum "$path" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        hash="$(shasum -a 256 "$path" | awk '{print $1}')"
    elif command -v openssl >/dev/null 2>&1; then
        hash="$(openssl dgst -sha256 "$path" | awk '{print $NF}')"
    else
        echo "sha256sum, shasum or openssl is required" >&2
        exit 1
    fi
    printf '%s  %s\n' "$hash" "$name" >> "$out/checksums.txt"
}

: > "$out/checksums.txt"
for asset in $required_assets; do
    hash_file "$out/$asset"
done
hash_file "$out/nekotui-subsystems.tar.gz"

echo "prepared release assets in $out"

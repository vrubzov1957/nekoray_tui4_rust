#!/bin/sh
set -eu

if [ "$#" -lt 2 ] || [ "$#" -gt 3 ]; then
    echo "usage: $0 <owner/repo> <vX.Y.Z> [output-dir]" >&2
    exit 2
fi

repository="$1"
version="$2"
out="${3:-dist}"
root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
case "$out" in
    /*) ;;
    *) out="$root/$out" ;;
esac

case "$repository" in
    ""|*://*|*/*/*) echo "invalid GitHub repository: $repository; expected owner/name" >&2; exit 2 ;;
    */*) ;;
    *) echo "invalid GitHub repository: $repository; expected owner/name" >&2; exit 2 ;;
esac
if printf '%s\n' "$repository" | grep -q '\.\.' || ! printf '%s\n' "$repository" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$'; then
    echo "invalid GitHub repository: $repository; expected owner/name" >&2
    exit 2
fi
if ! printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$'; then
    echo "invalid release version: $version; expected vX.Y.Z" >&2
    exit 2
fi

mkdir -p "$out"
for name in install install.sh install.ps1 version.txt checksums.txt; do
    rm -f "$out/$name"
done

sed "s|@REPOSITORY@|$repository|g" "$root/scripts/install.sh" > "$out/install.sh"
cp "$out/install.sh" "$out/install"
sed "s|@REPOSITORY@|$repository|g" "$root/scripts/install.ps1" > "$out/install.ps1"
chmod 0755 "$out/install" "$out/install.sh"
printf '%s\n' "$version" > "$out/version.txt"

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
for path in "$out/install" "$out/install.sh" "$out/install.ps1" "$out/version.txt"; do
    hash_file "$path"
done

echo "prepared release metadata in $out"

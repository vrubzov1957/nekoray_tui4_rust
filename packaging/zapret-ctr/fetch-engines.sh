#!/bin/sh
# Fetch the zapret engines into a cache the host owns, for the **published** exit image.
#
# The image we publish carries no bol-van bytes: ADR-0031 keeps the licence between the user and the
# copyright holder, so the engines are downloaded here, from the copyright holder's own release, and
# verified against `engine-pins.sh` (generated from `upstream/zapret.toml` and
# `upstream/zapret2.toml`).
#
# The cache is bind-mounted from the host by the product (`<data>/zapret-ctr/engines`).  That is what
# makes the fetch a one-time cost: the first exit on a machine downloads three files, every later exit
# reuses them, and a locally built image never reaches this script at all because its engines are
# already in the image.
#
# Nothing here is interactive and nothing is left half-written: each archive and each member is
# verified before it is moved into the cache, and the cache is only marked ready after every file is
# in place.
set -eu

pins=${NEKOTUI_ZAPRET_PINS:-/usr/local/bin/engine-pins.sh}
cache=${NEKOTUI_ZAPRET_CACHE_DIR:-/var/cache/nekotui-zapret}
nfqws_target=${NEKOTUI_ZAPRET_NFQWS_TARGET:-/usr/local/bin/nfqws}
nfqws2_dir=${NEKOTUI_ZAPRET_NFQWS2_DIR:-/opt/zapret2}
sing_box_target=${NEKOTUI_ZAPRET_SING_BOX_TARGET:-/usr/local/bin/sing-box}

say() { printf 'zapret-fetch: %s\n' "$*"; }
die() { printf 'zapret-fetch: %s\n' "$*" >&2; exit 1; }

command -v curl >/dev/null 2>&1 || die "curl is missing from this image"
command -v tar >/dev/null 2>&1 || die "tar is missing from this image"
command -v sha256sum >/dev/null 2>&1 || die "sha256sum is missing from this image"

arch=$(uname -m)
case "$arch" in
    x86_64 | aarch64) ;;
    *) die "no pinned engine for this container architecture: $arch" ;;
esac

[ -f "$pins" ] || die "the pin table is missing: $pins"
# shellcheck disable=SC1090
. "$pins"

eval "nfqws_url=\$nfqws_url_$arch"
eval "nfqws_archive_sha=\$nfqws_archive_sha_$arch"
eval "nfqws_member=\$nfqws_member_$arch"
eval "nfqws_member_sha=\$nfqws_member_sha_$arch"
eval "nfqws2_url=\$nfqws2_url_$arch"
eval "nfqws2_archive_sha=\$nfqws2_archive_sha_$arch"
eval "nfqws2_member=\$nfqws2_member_$arch"
eval "nfqws2_member_sha=\$nfqws2_member_sha_$arch"
eval "lua_members=\$lua_members_$arch"
eval "sing_box_url=\$sing_box_url_$arch"
eval "sing_box_archive_sha=\$sing_box_archive_sha_$arch"
eval "sing_box_member=\$sing_box_member_$arch"

for value in "$nfqws_url" "$nfqws_archive_sha" "$nfqws_member" "$nfqws_member_sha" \
    "$nfqws2_url" "$nfqws2_archive_sha" "$nfqws2_member" "$nfqws2_member_sha" \
    "$sing_box_url" "$sing_box_archive_sha" "$sing_box_member"; do
    [ -n "$value" ] || die "the pin table is incomplete for $arch"
done

# Install verified cache files at the paths the entrypoint and every compiled argv expect.
install_files() {
    mkdir -p "$(dirname "$nfqws_target")" "$nfqws2_dir/lua"
    cp "$cache/nfqws" "$nfqws_target"
    chmod 0755 "$nfqws_target"
    cp "$cache/sing-box" "$sing_box_target"
    chmod 0755 "$sing_box_target"
    cp "$cache/zapret2/nfqws2" "$nfqws2_dir/nfqws2"
    chmod 0755 "$nfqws2_dir/nfqws2"
    cp "$cache"/zapret2/lua/*.lua "$nfqws2_dir/lua/"
}

if [ -f "$cache/.ready" ] \
    && [ -x "$cache/nfqws" ] \
    && [ -x "$cache/sing-box" ] \
    && [ -x "$cache/zapret2/nfqws2" ] \
    && [ -d "$cache/zapret2/lua" ] \
    && [ -n "$(ls -A "$cache/zapret2/lua" 2>/dev/null || true)" ]; then
    say "using the verified engines cached in $cache"
    install_files
    say "installed zapret $zapret_version and zapret2 $zapret2_version"
    exit 0
fi

mkdir -p "$cache"
work="$cache/.fetch.$$"
rm -rf "$work"
mkdir -p "$work/extract"
cleanup() { rm -rf "$work"; }
trap cleanup EXIT HUP INT TERM

sha256_of() {
    sha256sum "$1" | cut -d' ' -f1
}

download() {
    url=$1
    expected=$2
    destination=$3
    say "fetching $url"
    curl -fsSL --retry 3 --retry-delay 1 --proto '=https' --tlsv1.2 \
        "$url" -o "$destination" || die "could not fetch $url"
    actual=$(sha256_of "$destination")
    [ "$actual" = "$expected" ] || die "checksum mismatch for $url: expected $expected, got $actual"
}

# Extract the one member named by `suffix` and verify its own digest. The archive digest proves the
# container; the member digest names the bytes that will later run with NET_ADMIN.
extract_member() {
    archive=$1
    suffix=$2
    expected=$3
    destination=$4
    suffix=${suffix#/}
    tar -tzf "$archive" > "$work/members.txt" || die "cannot list $archive"
    escaped=$(printf '%s' "$suffix" | sed 's/\./\\./g')
    member=$(grep -E "(^|/)$escaped\$" "$work/members.txt" | head -n 1 || true)
    [ -n "$member" ] || die "$archive does not contain $suffix"
    tar -xzf "$archive" -C "$work/extract" "$member" || die "cannot extract $member"
    if [ -n "$expected" ]; then
        actual=$(sha256_of "$work/extract/$member")
        [ "$actual" = "$expected" ] || die "checksum mismatch for $member: expected $expected, got $actual"
    fi
    mkdir -p "$(dirname "$destination")"
    mv "$work/extract/$member" "$destination"
    chmod 0755 "$destination"
}

download "$nfqws_url" "$nfqws_archive_sha" "$work/zapret.tar.gz"
extract_member "$work/zapret.tar.gz" "$nfqws_member" "$nfqws_member_sha" "$work/nfqws"

download "$nfqws2_url" "$nfqws2_archive_sha" "$work/zapret2.tar.gz"
extract_member "$work/zapret2.tar.gz" "$nfqws2_member" "$nfqws2_member_sha" "$work/nfqws2"

download "$sing_box_url" "$sing_box_archive_sha" "$work/sing-box.tar.gz"
# sing-box's upstream archive publishes an archive digest but no per-file digest; the archive pin is
# the content pin here, which is the same evidence `xtask` uses for this engine (`ADR-0028`).
extract_member "$work/sing-box.tar.gz" "$sing_box_member" "" "$work/sing-box"
mkdir -p "$work/lua"
printf '%s\n' "$lua_members" | while IFS='|' read -r from expected; do
    [ -n "$from" ] || continue
    extract_member "$work/zapret2.tar.gz" "$from" "$expected" \
        "$work/lua/$(basename "$from")"
done

# Move the verified set into the cache directory. `nfqws` and the zapret2 tree are replaced together
# so a second exit never sees a half-updated pair.
rm -rf "$cache/zapret2" "$cache/nfqws" "$cache/sing-box"
mkdir -p "$cache/zapret2"
cp "$work/nfqws" "$cache/nfqws"
cp "$work/sing-box" "$cache/sing-box"
cp "$work/nfqws2" "$cache/zapret2/nfqws2"
cp "$work/lua"/*.lua "$cache/zapret2/lua/" 2>/dev/null || {
    mkdir -p "$cache/zapret2/lua"
    cp "$work/lua"/*.lua "$cache/zapret2/lua/"
}
printf '%s %s %s %s\n' "$arch" "$zapret_version" "$zapret2_version" "$sing_box_version" > "$cache/.ready"

install_files
say "installed zapret $zapret_version and zapret2 $zapret2_version from their pinned releases"

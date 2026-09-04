#!/bin/sh
set -eu
archive_root=${1:-.}
version=${2:-0.1.0}
root=${NEKOTUI_INSTALL_ROOT:-"$HOME/.local/lib/nekotui"}
mkdir -p "$root/versions/$version" "$HOME/.local/bin"
cp -R "$archive_root"/. "$root/versions/$version/"
ln -sfn "$root/versions/$version" "$root/current"
ln -sfn "$root/current/nekotui" "$HOME/.local/bin/nekotui"
ln -sfn "$root/current/nekotuid" "$HOME/.local/bin/nekotuid"
printf 'Installed NekoTUI %s into %s\n' "$version" "$root"

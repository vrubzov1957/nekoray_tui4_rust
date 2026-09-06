#!/bin/sh
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-install-test.XXXXXX")"
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT HUP INT TERM

platform="linux-amd64"
release_dir="$tmp/releases/latest/download"
bundle="$tmp/nekotui-$platform"
mkdir -p "$release_dir" "$bundle/bin" "$tmp/home" "$tmp/bin"
for file in nekotui nekotuid bin/sing-box bin/xray; do
    cat > "$bundle/$file" <<EOF
#!/bin/sh
printf '%s\\n' '$file fake v0.1.2'
EOF
    chmod 0755 "$bundle/$file"
done
(
    cd "$tmp"
    tar -czf "$release_dir/nekotui-$platform.tar.gz" "nekotui-$platform"
)
printf '%s\n' 'v0.1.2' > "$release_dir/version.txt"
if command -v sha256sum >/dev/null 2>&1; then
    hash="$(sha256sum "$release_dir/nekotui-$platform.tar.gz" | awk '{print $1}')"
else
    hash="$(shasum -a 256 "$release_dir/nekotui-$platform.tar.gz" | awk '{print $1}')"
fi
printf '%s  %s\n' "$hash" "nekotui-$platform.tar.gz" > "$release_dir/checksums.txt"

HOME="$tmp/home" \
NEKOTUI_INSTALL_ROOT="$tmp/app" \
NEKOTUI_BIN_DIR="$tmp/bin" \
NEKOTUI_DOWNLOAD_BASE="file://$tmp/releases" \
sh "$root/scripts/install.sh" --repo example/nekotui --force >/dev/null

[ -x "$tmp/bin/nekotui" ]
[ -x "$tmp/app/versions/v0.1.2/bin/sing-box" ]
[ -x "$tmp/app/versions/v0.1.2/bin/xray" ]
output="$(HOME="$tmp/home" "$tmp/bin/nekotui")"
printf '%s\n' "$output" | grep -q 'nekotui fake v0.1.2'

mkdir -p "$tmp/home/.config/nekotui"
printf 'keep\n' > "$tmp/home/.config/nekotui/user-data"
HOME="$tmp/home" \
NEKOTUI_INSTALL_ROOT="$tmp/app" \
NEKOTUI_BIN_DIR="$tmp/bin" \
sh "$root/scripts/install.sh" --repo example/nekotui --uninstall >/dev/null
[ ! -e "$tmp/app" ]
[ ! -e "$tmp/bin/nekotui" ]
[ -f "$tmp/home/.config/nekotui/user-data" ]

echo "install.sh smoke: PASS"

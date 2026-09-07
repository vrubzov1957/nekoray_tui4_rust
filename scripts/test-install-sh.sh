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

cat > "$bundle/nekotui" <<'EOF_UI'
#!/bin/sh
printf 'nekotui fake v0.1.2 daemon=%s sing=%s\n' "${NEKOTUI_DAEMON_EXE:-}" "${NEKOTUI_SING_BOX:-}"
EOF_UI

cat > "$bundle/nekotuid" <<'EOF_DAEMON'
#!/bin/sh
if [ -n "${NEKOTUI_TEST_LOG:-}" ]; then
    printf '%s\n' "$*" >> "$NEKOTUI_TEST_LOG"
fi
if [ "${1:-}" = "service" ] && [ "${2:-}" = "install" ]; then
    mkdir -p "$HOME/.config/systemd/user"
    printf 'fake unit\n' > "$HOME/.config/systemd/user/nekotuid.service"
elif [ "${1:-}" = "service" ] && [ "${2:-}" = "uninstall" ]; then
    rm -f "$HOME/.config/systemd/user/nekotuid.service"
fi
printf 'nekotuid fake v0.1.2 daemon=%s\n' "${NEKOTUI_DAEMON_EXE:-}"
EOF_DAEMON

for file in bin/sing-box bin/xray; do
    cat > "$bundle/$file" <<EOF_RUNTIME
#!/bin/sh
printf '%s\n' '$file fake v0.1.2'
EOF_RUNTIME
done
chmod 0755 "$bundle/nekotui" "$bundle/nekotuid" "$bundle/bin/sing-box" "$bundle/bin/xray"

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

# Exercise the actual documented pipeline form rather than only executing a checked-out script.
sed 's|@REPOSITORY@|example/nekotui|g' "$root/scripts/install.sh" > "$tmp/install"
HOME="$tmp/home" \
NEKOTUI_INSTALL_ROOT="$tmp/app" \
NEKOTUI_BIN_DIR="$tmp/bin" \
NEKOTUI_DOWNLOAD_BASE="file://$tmp/releases" \
sh -c 'curl -fsSL "file://$1" | bash -s -- --force' sh "$tmp/install" >/dev/null

[ -x "$tmp/bin/nekotui" ]
[ -x "$tmp/bin/nekotuid" ]
[ -x "$tmp/app/versions/v0.1.2/nekotuid" ]
[ -x "$tmp/app/versions/v0.1.2/bin/sing-box" ]
[ -x "$tmp/app/versions/v0.1.2/bin/xray" ]
output="$(HOME="$tmp/home" "$tmp/bin/nekotui")"
printf '%s\n' "$output" | grep -Fq "daemon=$tmp/bin/nekotuid"
printf '%s\n' "$output" | grep -Fq "sing=$tmp/app/versions/v0.1.2/bin/sing-box"

# Simulate an older installed service definition. Reinstall must refresh it through the stable
# launcher, so future version switches do not pin the service to an obsolete version directory.
mkdir -p "$tmp/home/.config/systemd/user"
printf 'old unit\n' > "$tmp/home/.config/systemd/user/nekotuid.service"
: > "$tmp/service-calls.log"
HOME="$tmp/home" \
NEKOTUI_INSTALL_ROOT="$tmp/app" \
NEKOTUI_BIN_DIR="$tmp/bin" \
NEKOTUI_DOWNLOAD_BASE="file://$tmp/releases" \
NEKOTUI_TEST_LOG="$tmp/service-calls.log" \
sh "$tmp/install" --force >/dev/null
grep -Fxq 'service install' "$tmp/service-calls.log"

mkdir -p "$tmp/home/.config/nekotui"
printf 'keep\n' > "$tmp/home/.config/nekotui/user-data"
HOME="$tmp/home" \
NEKOTUI_INSTALL_ROOT="$tmp/app" \
NEKOTUI_BIN_DIR="$tmp/bin" \
NEKOTUI_TEST_LOG="$tmp/service-calls.log" \
sh "$tmp/install" --uninstall >/dev/null
[ ! -e "$tmp/app" ]
[ ! -e "$tmp/bin/nekotui" ]
[ ! -e "$tmp/home/.config/systemd/user/nekotuid.service" ]
[ -f "$tmp/home/.config/nekotui/user-data" ]
grep -Fxq 'service uninstall' "$tmp/service-calls.log"

echo "install.sh smoke: PASS"

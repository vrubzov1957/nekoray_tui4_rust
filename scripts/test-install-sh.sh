#!/bin/sh
# Network-free smoke for the generated Unix installer (`scripts/install.sh`).
#
# The mirror is built for the *host* platform, because `install.sh` derives the asset name from
# `uname` and would otherwise request an archive this mirror never served. The service-definition
# simulation is platform-aware for the same reason: `install.sh` checks a systemd unit on Linux and
# a LaunchAgent plist on macOS.
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-install-test.XXXXXX")"
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT HUP INT TERM

case "$(uname -s)" in
    Darwin) os="darwin" ;;
    Linux) os="linux" ;;
    *) echo "install.sh smoke supports macOS and Linux only (got $(uname -s))" >&2; exit 1 ;;
esac
case "$(uname -m)" in
    x86_64|amd64) arch="amd64" ;;
    arm64|aarch64) arch="arm64" ;;
    *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac
platform="$os-$arch"

# Must match `service_definition_exists` in scripts/install.sh.
case "$os" in
    darwin) unit="$tmp/home/Library/LaunchAgents/app.nekotui.nekotuid.plist" ;;
    *) unit="$tmp/home/.config/systemd/user/nekotuid.service" ;;
esac

release_dir="$tmp/releases/download/v0.1.2"
bundle="$tmp/nekotui-$platform"
mkdir -p "$release_dir" "$bundle/bin" "$tmp/home" "$tmp/bin"

cat > "$bundle/nekotui" <<'EOF_UI'
#!/bin/sh
printf 'nekotui fake v0.1.2 daemon=%s sing=%s xray=%s lx=%s mieru=%s\n' "${NEKOTUI_DAEMON_EXE:-}" "${NEKOTUI_SING_BOX:-}" "${NEKOTUI_XRAY:-}" "${NEKOTUI_SING_BOX_LX:-}" "${NEKOTUI_MIERU:-}"
EOF_UI

cat > "$bundle/nekotuid" <<'EOF_DAEMON'
#!/bin/sh
if [ -n "${NEKOTUI_TEST_LOG:-}" ]; then
    printf '%s\n' "$*" >> "$NEKOTUI_TEST_LOG"
fi
case "$(uname -s)" in
    Darwin) unit="$HOME/Library/LaunchAgents/app.nekotui.nekotuid.plist" ;;
    *) unit="$HOME/.config/systemd/user/nekotuid.service" ;;
esac
if [ "${1:-}" = "service" ] && [ "${2:-}" = "install" ]; then
    mkdir -p "$(dirname "$unit")"
    printf 'fake unit\n' > "$unit"
elif [ "${1:-}" = "service" ] && [ "${2:-}" = "uninstall" ]; then
    rm -f "$unit"
fi
printf 'nekotuid fake v0.1.2 daemon=%s\n' "${NEKOTUI_DAEMON_EXE:-}"
EOF_DAEMON

for file in bin/sing-box bin/xray bin/sing-box-lx bin/mieru; do
    cat > "$bundle/$file" <<EOF_RUNTIME
#!/bin/sh
printf '%s\n' '$file fake v0.1.2'
EOF_RUNTIME
done
# `install.sh` requires the packaged defaults (`ADR-0203`), so the fake bundle carries one. The
# content is irrelevant to this smoke; only the member's presence is contractual.
printf 'format = 1\n' > "$bundle/nekotui-defaults.toml"
chmod 0755 "$bundle/nekotui" "$bundle/nekotuid" "$bundle/bin/sing-box" "$bundle/bin/xray" "$bundle/bin/sing-box-lx" "$bundle/bin/mieru"

(
    cd "$tmp"
    tar -czf "$release_dir/nekotui-$platform.tar.gz" "nekotui-$platform"
)
if command -v sha256sum >/dev/null 2>&1; then
    hash="$(sha256sum "$release_dir/nekotui-$platform.tar.gz" | awk '{print $1}')"
else
    hash="$(shasum -a 256 "$release_dir/nekotui-$platform.tar.gz" | awk '{print $1}')"
fi
printf '%s  %s\n' "$hash" "nekotui-$platform.tar.gz" > "$release_dir/checksums.txt"

# A second release so upgrade, `previous` and `--rollback` are exercised, not just described.
mkdir -p "$tmp/releases/download/v0.1.3"
cp "$release_dir/nekotui-$platform.tar.gz" "$tmp/releases/download/v0.1.3/"
cp "$release_dir/checksums.txt" "$tmp/releases/download/v0.1.3/"

# Exercise the actual documented pipeline form rather than only executing a checked-out script.
# The mirror has no GitHub `/releases/latest` redirect, so `NEKOTUI_RELEASE_VERSION` supplies the
# version that `latest` would resolve to.
HOME="$tmp/home" \
NEKOTUI_INSTALL_ROOT="$tmp/app" \
NEKOTUI_BIN_DIR="$tmp/bin" \
NEKOTUI_DOWNLOAD_BASE="file://$tmp/releases" \
NEKOTUI_RELEASE_VERSION="v0.1.2" \
sh -c 'curl -fsSL "file://$1" | bash -s -- --repo example/nekotui --force' sh "$root/scripts/install.sh" >/dev/null

[ -x "$tmp/bin/nekotui" ]
[ -x "$tmp/bin/nekotuid" ]
[ -x "$tmp/app/versions/v0.1.2/nekotuid" ]
[ -x "$tmp/app/versions/v0.1.2/bin/sing-box" ]
[ -x "$tmp/app/versions/v0.1.2/bin/xray" ]
[ -x "$tmp/app/versions/v0.1.2/bin/sing-box-lx" ]
output="$(HOME="$tmp/home" "$tmp/bin/nekotui")"
printf '%s\n' "$output" | grep -Fq "daemon=$tmp/bin/nekotuid"
printf '%s\n' "$output" | grep -Fq "sing=$tmp/app/versions/v0.1.2/bin/sing-box"
printf '%s\n' "$output" | grep -Fq "xray=$tmp/app/versions/v0.1.2/bin/xray"
printf '%s\n' "$output" | grep -Fq "lx=$tmp/app/versions/v0.1.2/bin/sing-box-lx"
printf '%s\n' "$output" | grep -Fq "mieru=$tmp/app/versions/v0.1.2/bin/mieru"

# PATH setup is idempotent: one marker block, not one per install, and uninstall removes it.
profile=""
for candidate in "$tmp/home/.zshrc" "$tmp/home/.bashrc" "$tmp/home/.bash_profile" "$tmp/home/.profile" "$tmp/home/.config/fish/config.fish"; do
    if [ -f "$candidate" ] && grep -Fq '# >>> NekoTUI launchers >>>' "$candidate"; then
        profile="$candidate"
    fi
done
[ -n "$profile" ] || { echo "install.sh did not add the launcher directory to a shell profile" >&2; exit 1; }
[ "$(grep -Fc '# >>> NekoTUI launchers >>>' "$profile")" -eq 1 ] || {
    echo "install.sh duplicated the PATH block" >&2; exit 1;
}

# `--check` is read-only, and `--list` reports what the pointer says.
HOME="$tmp/home" NEKOTUI_INSTALL_ROOT="$tmp/app" NEKOTUI_BIN_DIR="$tmp/bin" \
    sh "$root/scripts/install.sh" --check > "$tmp/check.txt"
grep -Fq "active version  v0.1.2" "$tmp/check.txt"
HOME="$tmp/home" NEKOTUI_INSTALL_ROOT="$tmp/app" NEKOTUI_BIN_DIR="$tmp/bin" \
    sh "$root/scripts/install.sh" --list > "$tmp/list.txt"
grep -Fq "v0.1.2 (current)" "$tmp/list.txt"

# Upgrade keeps the old version directory and records it as `previous`; rollback switches back.
HOME="$tmp/home" NEKOTUI_INSTALL_ROOT="$tmp/app" NEKOTUI_BIN_DIR="$tmp/bin" \
    NEKOTUI_DOWNLOAD_BASE="file://$tmp/releases" \
    sh "$root/scripts/install.sh" --version v0.1.3 >/dev/null
[ -x "$tmp/app/versions/v0.1.2/nekotui" ]
[ -x "$tmp/app/versions/v0.1.3/nekotui" ]
[ "$(cat "$tmp/app/previous")" = "v0.1.2" ]
[ "$(cat "$tmp/app/current")" = "v0.1.3" ]
HOME="$tmp/home" NEKOTUI_INSTALL_ROOT="$tmp/app" NEKOTUI_BIN_DIR="$tmp/bin" \
    sh "$root/scripts/install.sh" --rollback >/dev/null
[ "$(cat "$tmp/app/current")" = "v0.1.2" ]
[ "$(cat "$tmp/app/previous")" = "v0.1.3" ]

# Simulate an older installed service definition. Reinstall must refresh it through the stable
# launcher, so future version switches do not pin the service to an obsolete version directory.
mkdir -p "$(dirname "$unit")"
printf 'old unit\n' > "$unit"
: > "$tmp/service-calls.log"
HOME="$tmp/home" \
NEKOTUI_INSTALL_ROOT="$tmp/app" \
NEKOTUI_BIN_DIR="$tmp/bin" \
NEKOTUI_DOWNLOAD_BASE="file://$tmp/releases" \
NEKOTUI_RELEASE_VERSION="v0.1.2" \
NEKOTUI_TEST_LOG="$tmp/service-calls.log" \
sh "$root/scripts/install.sh" --force >/dev/null
grep -Fxq 'service install' "$tmp/service-calls.log"
[ "$(grep -Fc '# >>> NekoTUI launchers >>>' "$profile")" -eq 1 ] || {
    echo "reinstall duplicated the PATH block" >&2; exit 1;
}

mkdir -p "$tmp/home/.config/nekotui"
printf 'keep\n' > "$tmp/home/.config/nekotui/user-data"
HOME="$tmp/home" \
NEKOTUI_INSTALL_ROOT="$tmp/app" \
NEKOTUI_BIN_DIR="$tmp/bin" \
NEKOTUI_TEST_LOG="$tmp/service-calls.log" \
sh "$root/scripts/install.sh" --uninstall >/dev/null
[ ! -e "$tmp/app" ]
[ ! -e "$tmp/bin/nekotui" ]
[ ! -e "$unit" ]
[ -f "$tmp/home/.config/nekotui/user-data" ]
grep -Fxq 'service uninstall' "$tmp/service-calls.log"
! grep -Fq '# >>> NekoTUI launchers >>>' "$profile"

echo "install.sh smoke: PASS"

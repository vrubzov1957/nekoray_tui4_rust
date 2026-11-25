#!/bin/sh
set -eu

repository="@REPOSITORY@"
repository_placeholder="@""REPOSITORY@"
version="latest"
force=0
uninstall=0
purge_config=0
download_base="${NEKOTUI_DOWNLOAD_BASE:-}"
install_root="${NEKOTUI_INSTALL_ROOT:-}"
bin_dir="${NEKOTUI_BIN_DIR:-$HOME/.local/bin}"

usage() {
    cat <<'EOF'
Usage: install.sh [options]
  --repo owner/name       GitHub repository (normally baked into release installer)
  --version vX.Y.Z        Install a specific release; default: latest
  --force                 Reinstall even when the same version is active
  --uninstall             Remove application releases and launchers
  --purge-config          With --uninstall, also remove NekoTUI config/data/state
  -h, --help              Show this help
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --repo) [ "$#" -ge 2 ] || { echo "--repo requires a value" >&2; exit 2; }; repository="$2"; shift 2 ;;
        --version) [ "$#" -ge 2 ] || { echo "--version requires a value" >&2; exit 2; }; version="$2"; shift 2 ;;
        --force) force=1; shift ;;
        --uninstall) uninstall=1; shift ;;
        --purge-config) purge_config=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
done

case "$(uname -s)" in
    Darwin)
        os="darwin"
        [ -n "$install_root" ] || install_root="$HOME/Library/Application Support/NekoTUI/App"
        ;;
    Linux)
        os="linux"
        [ -n "$install_root" ] || install_root="$HOME/.local/lib/nekotui"
        ;;
    *) echo "unsupported operating system; Windows users should run install.ps1" >&2; exit 1 ;;
esac

absolutize() {
    case "$1" in
        /*) printf '%s\n' "$1" ;;
        *) printf '%s/%s\n' "$(pwd)" "$1" ;;
    esac
}
install_root="$(absolutize "$install_root")"
bin_dir="$(absolutize "$bin_dir")"

service_definition_exists() {
    case "$os" in
        linux) [ -f "$HOME/.config/systemd/user/nekotuid.service" ] ;;
        darwin) [ -f "$HOME/Library/LaunchAgents/app.nekotui.nekotuid.plist" ] ;;
        *) return 1 ;;
    esac
}

service_is_running() {
    case "$os" in
        linux)
            command -v systemctl >/dev/null 2>&1 && systemctl --user is-active --quiet nekotuid.service >/dev/null 2>&1
            ;;
        darwin)
            uid="$(id -u 2>/dev/null || true)"
            [ -n "$uid" ] && /bin/launchctl print "gui/$uid/app.nekotui.nekotuid" >/dev/null 2>&1
            ;;
        *) return 1 ;;
    esac
}

service_installed_before=0
service_running_before=0
if service_definition_exists; then
    service_installed_before=1
    if service_is_running; then
        service_running_before=1
    fi
fi

if [ -z "$repository" ] || [ "$repository" = "$repository_placeholder" ]; then
    echo "invalid GitHub repository: $repository; pass --repo owner/name" >&2
    exit 2
fi
case "$repository" in
    *://*|*/*/*) echo "invalid GitHub repository: $repository; pass --repo owner/name" >&2; exit 2 ;;
    */*) ;;
    *) echo "invalid GitHub repository: $repository; expected owner/name" >&2; exit 2 ;;
esac
if printf '%s\n' "$repository" | grep -q '\.\.' || ! printf '%s\n' "$repository" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$'; then
    echo "invalid GitHub repository: $repository; expected owner/name" >&2
    exit 2
fi

current_file="$install_root/current"
current_version=""
if [ -f "$current_file" ]; then
    current_version="$(tr -d '\r\n ' < "$current_file")"
fi

if [ "$uninstall" -eq 1 ]; then
    if [ "$service_installed_before" -eq 1 ] && [ -x "$bin_dir/nekotuid" ]; then
        if ! "$bin_dir/nekotuid" service uninstall >/dev/null 2>&1; then
            echo "warning: could not unregister the existing background service; remove it manually before the next login" >&2
        fi
    fi
    rm -f "$bin_dir/nekotui" "$bin_dir/nekotuid"
    rm -rf "$install_root"
    if [ "$purge_config" -eq 1 ]; then
        case "$(uname -s)" in
            Darwin)
                rm -rf "$HOME/Library/Application Support/NekoTUI" "$HOME/Library/Logs/NekoTUI"
                ;;
            Linux)
                rm -rf \
                    "${XDG_CONFIG_HOME:-$HOME/.config}/nekotui" \
                    "${XDG_DATA_HOME:-$HOME/.local/share}/nekotui" \
                    "${XDG_STATE_HOME:-$HOME/.local/state}/nekotui"
                ;;
        esac
        echo "Removed NekoTUI application files and user configuration."
    else
        echo "Removed NekoTUI application files; user configuration was kept."
    fi
    exit 0
fi

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || { echo "missing required command: $1" >&2; exit 1; }
}
need_cmd curl
need_cmd tar
need_cmd awk
need_cmd grep
need_cmd tr
need_cmd sed

case "$(uname -m)" in
    x86_64|amd64) arch="amd64" ;;
    arm64|aarch64) arch="arm64" ;;
    *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac
platform="$os-$arch"
asset="nekotui-$platform.tar.gz"

case "$version" in
    latest|"") release_ref="latest/download" ;;
    v*) release_ref="download/$version" ;;
    *) version="v$version"; release_ref="download/$version" ;;
esac
if [ -n "$download_base" ]; then
    base_url="${download_base%/}/$release_ref"
else
    base_url="https://github.com/$repository/releases/$release_ref"
fi

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-install.XXXXXX")"
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT HUP INT TERM

curl -fsSL --retry 3 --retry-delay 1 "$base_url/version.txt" -o "$tmp/version.txt"
release_version="$(tr -d '\r\n ' < "$tmp/version.txt")"
if ! printf '%s\n' "$release_version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$'; then
    echo "release returned an invalid version: $release_version" >&2
    exit 1
fi
if [ "$version" != "latest" ] && [ "$version" != "" ] && [ "$version" != "$release_version" ]; then
    echo "requested $version but release metadata reports $release_version" >&2
    exit 1
fi
if [ "$force" -eq 0 ] && [ "$current_version" = "$release_version" ]; then
    echo "NekoTUI is already up to date: $release_version"
    exit 0
fi

curl -fsSL --retry 3 --retry-delay 1 "$base_url/checksums.txt" -o "$tmp/checksums.txt"
curl -fsSL --retry 3 --retry-delay 1 "$base_url/$asset" -o "$tmp/$asset"
expected="$(awk -v name="$asset" '$2 == name { print $1; exit }' "$tmp/checksums.txt")"
[ -n "$expected" ] || { echo "checksums.txt does not contain $asset" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$tmp/$asset" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$tmp/$asset" | awk '{print $1}')"
elif command -v openssl >/dev/null 2>&1; then
    actual="$(openssl dgst -sha256 "$tmp/$asset" | awk '{print $NF}')"
else
    echo "sha256sum, shasum or openssl is required to verify the release" >&2
    exit 1
fi
[ "$actual" = "$expected" ] || { echo "checksum mismatch for $asset" >&2; exit 1; }

tar -xzf "$tmp/$asset" -C "$tmp"
bundle="$tmp/nekotui-$platform"
for file in nekotui nekotuid bin/sing-box bin/xray bin/sing-box-lx bin/mieru nekotui-defaults.toml; do
    [ -f "$bundle/$file" ] || { echo "release archive is incomplete: missing $file" >&2; exit 1; }
done

mkdir -p "$install_root/versions" "$bin_dir"
release_dir="$install_root/versions/$release_version"
staged="$install_root/versions/.${release_version}.tmp.$$"
rm -rf "$staged"
mkdir -p "$staged"
cp -R "$bundle/." "$staged/"
chmod 0755 "$staged/nekotui" "$staged/nekotuid" "$staged/bin/sing-box" "$staged/bin/xray" "$staged/bin/sing-box-lx" "$staged/bin/mieru"
rm -rf "$release_dir"
mv "$staged" "$release_dir"

write_launcher() {
    name="$1"
    target="$bin_dir/$name"
    tmp_launcher="$target.tmp.$$"
    root_escaped="$(printf '%s' "$install_root" | sed "s/'/'\\''/g")"
    daemon_escaped="$(printf '%s' "$bin_dir/nekotuid" | sed "s/'/'\\''/g")"
    cat > "$tmp_launcher" <<LAUNCHER
#!/bin/sh
set -eu
root='$root_escaped'
version=\$(tr -d '\\r\\n ' < "\$root/current")
export NEKOTUI_SING_BOX="\$root/versions/\$version/bin/sing-box"
export NEKOTUI_XRAY="\$root/versions/\$version/bin/xray"
export NEKOTUI_SING_BOX_LX="\$root/versions/\$version/bin/sing-box-lx"
export NEKOTUI_DAEMON_EXE='$daemon_escaped'
exec "\$root/versions/\$version/$name" "\$@"
LAUNCHER
    chmod 0755 "$tmp_launcher"
    mv "$tmp_launcher" "$target"
}
write_launcher nekotui
write_launcher nekotuid

current_tmp="$install_root/.current.tmp.$$"
printf '%s\n' "$release_version" > "$current_tmp"
mv "$current_tmp" "$current_file"

# Existing service definitions from older builds may point directly at a versioned `nekotuid`.
# Re-register them through the stable launcher so future upgrades follow `current` automatically.
# If the daemon was already running, restart it after the pointer switch so the active service and
# installed application cannot silently remain on different versions.
if [ "$service_installed_before" -eq 1 ]; then
    echo "Refreshing existing background service definition..."
    "$bin_dir/nekotuid" service install >/dev/null
    if [ "$service_running_before" -eq 1 ]; then
        echo "Restarting background service to activate $release_version; active proxy/TUN connections may be interrupted."
        "$bin_dir/nekotuid" service stop >/dev/null
        "$bin_dir/nekotuid" service start >/dev/null
    fi
fi

echo "Installed NekoTUI: ${current_version:-none} -> $release_version"
echo "Application files: $release_dir"
echo "Launchers: $bin_dir"
case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) echo "Add to PATH: export PATH=\"$bin_dir:\$PATH\"" ;;
esac
echo "Run: nekotui doctor"

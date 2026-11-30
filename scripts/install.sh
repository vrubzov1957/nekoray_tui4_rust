#!/bin/sh
# NekoTUI installer, updater and subsystem preparer for macOS and Linux.
#
# The documented one-liners are:
#
#   curl -fsSL https://raw.githubusercontent.com/OWNER/THIS_REPO/main/scripts/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/OWNER/THIS_REPO/main/scripts/install.sh | sh -s -- --subsystems
#
# The script lives in the repository, not in the release; the release carries only the platform
# archives, the subsystem bundle and `checksums.txt`. The `releases/latest` page is used solely to
# discover the latest tag and to download those assets.
#
# What an upgrade does, and does not do:
#   * every release unpacks into `versions/<vX.Y.Z>/`, so the previous release stays on disk;
#   * `current` is a pointer, and `--rollback` moves it back to `previous`;
#   * the database is **outside** the application root on every platform, so it is never replaced by
#     an upgrade; before switching versions this script also takes a consistent SQLite backup;
#   * a running background service is re-registered through the stable launcher and restarted only
#     when it was already running.
set -eu

# ---------------------------------------------------------------------------------------------
# Release source
# ---------------------------------------------------------------------------------------------
# The download repository is named **once**, on the next line. This script is fetched from the
# repository itself (`raw.githubusercontent.com`), so this line is the only place the owner/name
# lives; the PowerShell twin carries the same single default. When the project moves, edit these two
# lines. `NEKOTUI_REPOSITORY` and `--repo` override the default without editing the file.
repository="vrubzov1957/nekoray_tui4_rust"

version="latest"
force=0
uninstall=0
purge_config=0
subsystems=0
check_only=0
rollback=0
rollback_to=""
list_versions=0
assume_yes=0
repository_from_flag=0
download_base="${NEKOTUI_DOWNLOAD_BASE:-}"
install_root="${NEKOTUI_INSTALL_ROOT:-}"
bin_dir="${NEKOTUI_BIN_DIR:-$HOME/.local/bin}"

usage() {
    cat <<'EOF'
Usage: install.sh [options]
  --repo owner/name       GitHub repository (normally baked into release installer)
  --version vX.Y.Z        Install a specific release; default: latest
  --force                 Reinstall even when the same version is active
  --subsystems            Also prepare Colima/Docker, the exit image, the strategy catalog and
                          the AdGuard Home image. Prepares; starts no exit and enables no resolver.
  --check                 Report what this machine has and what --subsystems would do; change nothing
  --rollback              Switch back to the previous installed version
  --rollback-to VERSION   Switch to a named installed version (vX.Y.Z or X.Y.Z)
  --list                  List installed versions and the active one
  --yes                   Answer yes to installation prompts (Homebrew/Colima/package manager)
  --uninstall             Remove application releases and launchers
  --purge-config          With --uninstall, also remove NekoTUI config/data/state and backups
  -h, --help              Show this help

Environment:
  NEKOTUI_INSTALL_ROOT    Application root (macOS: ~/Library/Application Support/NekoTUI/App)
  NEKOTUI_BIN_DIR         Where the launchers go (default: ~/.local/bin)
  NEKOTUI_DOWNLOAD_BASE   Mirror prefix for tests; normally unset
  NEKOTUI_RELEASE_VERSION Version to use when NEKOTUI_DOWNLOAD_BASE is set
  NEKOTUI_REPOSITORY      Override owner/name for this run
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --repo) [ "$#" -ge 2 ] || { echo "--repo requires a value" >&2; exit 2; }; repository="$2"; repository_from_flag=1; shift 2 ;;
        --version) [ "$#" -ge 2 ] || { echo "--version requires a value" >&2; exit 2; }; version="$2"; shift 2 ;;
        --force) force=1; shift ;;
        --subsystems) subsystems=1; shift ;;
        --check) check_only=1; shift ;;
        --rollback) rollback=1; shift ;;
        --rollback-to) [ "$#" -ge 2 ] || { echo "--rollback-to requires a value" >&2; exit 2; }; rollback_to="$2"; rollback=1; shift 2 ;;
        --list) list_versions=1; shift ;;
        --yes|-y) assume_yes=1; shift ;;
        --uninstall) uninstall=1; shift ;;
        --purge-config) purge_config=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
done

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

# A prompt that works through `curl | sh`: the script owns stdin, so a question is read from the
# terminal when there is one. Without a terminal the answer is no unless `--yes` was passed.
confirm() {
    [ "$assume_yes" -eq 1 ] && return 0
    if [ -r /dev/tty ]; then
        printf '%s [y/N] ' "$1" > /dev/tty
        answer=""
        IFS= read -r answer < /dev/tty || true
        case "$answer" in y|Y|yes|YES) return 0 ;; esac
    fi
    return 1
}

case "$(uname -s)" in
    Darwin)
        os="darwin"
        [ -n "$install_root" ] || install_root="$HOME/Library/Application Support/NekoTUI/App"
        default_data="$HOME/Library/Application Support/NekoTUI"
        ;;
    Linux)
        os="linux"
        [ -n "$install_root" ] || install_root="$HOME/.local/lib/nekotui"
        default_data="${XDG_DATA_HOME:-$HOME/.local/share}/nekotui"
        ;;
    *) die "unsupported operating system; Windows users should run install.ps1" ;;
esac

case "$(uname -m)" in
    x86_64|amd64) arch="amd64" ;;
    arm64|aarch64) arch="arm64" ;;
    *) die "unsupported architecture: $(uname -m)" ;;
esac
platform="$os-$arch"

absolutize() {
    case "$1" in
        /*) printf '%s\n' "$1" ;;
        *) printf '%s/%s\n' "$(pwd)" "$1" ;;
    esac
}
install_root="$(absolutize "$install_root")"
bin_dir="$(absolutize "$bin_dir")"
if [ -n "${NEKOTUI_HOME:-}" ]; then
    data_dir="$(absolutize "$NEKOTUI_HOME")"
else
    data_dir="$(absolutize "$default_data")"
fi
backup_dir="$data_dir/installer-backups"

path_block_start="# >>> NekoTUI launchers >>>"
path_block_end="# <<< NekoTUI launchers <<<"

shell_profile() {
    shell_name="${SHELL:-}"
    shell_name="${shell_name##*/}"
    case "$shell_name" in
        zsh) printf '%s\n' "$HOME/.zshrc" ;;
        bash)
            if [ "$os" = "darwin" ] && [ -f "$HOME/.bash_profile" ]; then
                printf '%s\n' "$HOME/.bash_profile"
            else
                printf '%s\n' "$HOME/.bashrc"
            fi
            ;;
        fish) printf '%s\n' "$HOME/.config/fish/config.fish" ;;
        sh|dash|ksh) printf '%s\n' "$HOME/.profile" ;;
        *) printf '%s\n' "" ;;
    esac
}

path_instruction() {
    say "Add to PATH for this terminal: export PATH=\"$bin_dir:\$PATH\""
}

remove_path_block() {
    profile="$(shell_profile)"
    [ -n "$profile" ] && [ -f "$profile" ] || return 0
    grep -Fqx "$path_block_start" "$profile" || return 0
    tmp_profile="$profile.tmp.$$"
    awk -v start="$path_block_start" -v end="$path_block_end" '
        $0 == start { skip = 1; next }
        $0 == end { skip = 0; next }
        !skip { print }
    ' "$profile" > "$tmp_profile" && mv "$tmp_profile" "$profile"
}

ensure_bin_dir_on_path() {
    case ":$PATH:" in
        *":$bin_dir:"*) return 0 ;;
    esac
    profile="$(shell_profile)"
    if [ -z "$profile" ]; then
        path_instruction
        return 0
    fi
    case "$profile" in
        */config.fish)
            line="set -gx PATH \"$bin_dir\" \$PATH"
            ;;
        *)
            line="export PATH=\"$bin_dir:\$PATH\""
            ;;
    esac
    if [ -f "$profile" ] && grep -Fqx "$line" "$profile"; then
        # The shell profile already carries exactly this entry; a new terminal will find the
        # launcher, so there is nothing to change and no reason to ask for a restart.
        return 0
    fi
    if [ -f "$profile" ] && grep -Fqx "$path_block_start" "$profile"; then
        # Refresh an older block so a moved NEKOTUI_BIN_DIR takes effect, without duplicating it.
        remove_path_block
        say "Updated the PATH entry in $profile; restart the terminal to apply it."
    else
        say "Adding $bin_dir to PATH in $profile."
    fi
    mkdir -p "$(dirname "$profile")"
    {
        printf '\n%s\n%s\n%s\n' "$path_block_start" "$line" "$path_block_end"
    } >> "$profile" || {
        path_instruction
        return 0
    }
    say "Restart the terminal (or open a new tab) so 'nekotui' is found."
}

if [ "$repository_from_flag" -eq 0 ] && [ -n "${NEKOTUI_REPOSITORY:-}" ]; then
    repository="$NEKOTUI_REPOSITORY"
fi
if [ -z "$repository" ]; then
    die "the download repository is empty; set repository= in this script or pass --repo owner/name"
fi
case "$repository" in
    *://*|*/*/*) die "invalid GitHub repository: $repository; pass --repo owner/name" ;;
    */*) ;;
    *) die "invalid GitHub repository: $repository; expected owner/name" ;;
esac
if printf '%s\n' "$repository" | grep -q '\.\.' || ! printf '%s\n' "$repository" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$'; then
    die "invalid GitHub repository: $repository; expected owner/name"
fi

current_file="$install_root/current"
previous_file="$install_root/previous"
current_version=""
if [ -f "$current_file" ]; then
    current_version="$(tr -d '\r\n ' < "$current_file")"
fi
previous_version=""
if [ -f "$previous_file" ]; then
    previous_version="$(tr -d '\r\n ' < "$previous_file")"
fi

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || die "missing required command: $1"
}

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    elif command -v openssl >/dev/null 2>&1; then
        openssl dgst -sha256 "$1" | awk '{print $NF}'
    else
        die "sha256sum, shasum or openssl is required to verify the release"
    fi
}

# ---------------------------------------------------------------------------------------------
# Preflight: what this machine is, and what the subsystems half still needs
# ---------------------------------------------------------------------------------------------

container_runtime() {
    if command -v docker >/dev/null 2>&1; then
        printf 'docker'
    elif command -v podman >/dev/null 2>&1; then
        printf 'podman'
    fi
    return 0
}

daemon_answers() {
    runtime="$1"
    [ -n "$runtime" ] || return 1
    # A broken daemon can hold the CLI open for minutes; `docker info` in a subshell with a short
    # leash is enough for a preflight and never hangs the installer.
    "$runtime" info >/dev/null 2>&1 &
    pid=$!
    waited=0
    while kill -0 "$pid" 2>/dev/null; do
        [ "$waited" -ge 10 ] && { kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; return 1; }
        sleep 1
        waited=$((waited + 1))
    done
    wait "$pid"
}

preflight_subsystems() {
    say ""
    say "Subsystem preflight"
    runtime="$(container_runtime)"
    if [ "$os" = "darwin" ]; then
        if command -v brew >/dev/null 2>&1; then
            say "  Homebrew        ok ($(command -v brew))"
        else
            say "  Homebrew        missing — --subsystems installs it with the official installer"
        fi
        if command -v colima >/dev/null 2>&1; then
            say "  Colima          ok ($(colima version 2>/dev/null | head -1 || echo present))"
        else
            say "  Colima          missing — --subsystems installs it with Homebrew"
        fi
        case "$(uname -m)" in
            arm64)
                if [ "$(sw_vers -productVersion 2>/dev/null | cut -d. -f1)" -ge 13 ] 2>/dev/null; then
                    say "  Virtualization  ok (macOS $(sw_vers -productVersion), vz available)"
                else
                    say "  Virtualization  needs macOS 13+ for --vm-type vz"
                fi
                ;;
            *)
                say "  Virtualization  Intel macOS uses qemu; L3 forwarding is not guaranteed"
                ;;
        esac
    else
        if command -v docker >/dev/null 2>&1; then
            say "  Docker CLI      ok ($(command -v docker))"
        elif command -v podman >/dev/null 2>&1; then
            say "  Podman CLI      ok ($(command -v podman))"
        else
            say "  Container CLI   missing — --subsystems tries docker.io through the system package manager"
        fi
        if [ -n "$runtime" ]; then
            if daemon_answers "$runtime"; then
                say "  Daemon          ok ($runtime)"
            else
                say "  Daemon          not answering ($runtime)"
            fi
        fi
    fi
    if command -v curl >/dev/null 2>&1; then
        say "  curl            ok"
    else
        say "  curl            missing"
    fi
    if [ "$os" = "darwin" ]; then
        say "  Runtime         Colima only; Docker Desktop cannot forward at L3 (doctor explains)"
    else
        say "  Runtime         native docker/podman; rootless userspace networking may fail the L3 probe"
    fi
}

if [ "$check_only" -eq 1 ]; then
    say "NekoTUI installer check"
    say "  platform        $platform"
    say "  install root    $install_root"
    say "  launchers       $bin_dir"
    say "  data            $data_dir"
    say "  repository      $repository"
    say "  active version  ${current_version:-none}"
    say "  previous        ${previous_version:-none}"
    preflight_subsystems
    exit 0
fi

if [ "$list_versions" -eq 1 ]; then
    say "Application root: $install_root"
    if [ ! -d "$install_root/versions" ]; then
        say "no versions installed"
        exit 0
    fi
    for dir in "$install_root"/versions/*; do
        [ -d "$dir" ] || continue
        name="$(basename "$dir")"
        marker=""
        [ "$name" = "$current_version" ] && marker=" (current)"
        [ "$name" = "$previous_version" ] && marker="$marker (previous)"
        say "  $name$marker"
    done
    exit 0
fi

# ---------------------------------------------------------------------------------------------
# Database backup and rollback — both about keeping what a user already has
# ---------------------------------------------------------------------------------------------

fallback_db() {
    if [ -n "${NEKOTUI_HOME:-}" ]; then
        printf '%s\n' "$NEKOTUI_HOME/data/catalog-v1.sqlite3"
        return 0
    fi
    case "$os" in
        darwin) printf '%s\n' "$HOME/Library/Application Support/NekoTUI/catalog-v1.sqlite3" ;;
        linux) printf '%s\n' "${XDG_DATA_HOME:-$HOME/.local/share}/nekotui/catalog-v1.sqlite3" ;;
    esac
}

resolve_db() {
    if [ -x "$bin_dir/nekotui" ]; then
        path="$("$bin_dir/nekotui" paths 2>/dev/null | sed -n 's/^db=//p' | head -1 || true)"
        if [ -n "$path" ]; then
            printf '%s\n' "$path"
            return 0
        fi
    fi
    fallback_db
}

backup_database() {
    from="$1"
    [ -n "$from" ] || return 0
    db="$(resolve_db)"
    [ -f "$db" ] || return 0
    mkdir -p "$backup_dir"
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    destination="$backup_dir/catalog-v1-${from}-${stamp}.sqlite3"
    if command -v sqlite3 >/dev/null 2>&1; then
        if ! sqlite3 "$db" ".backup '$destination'" >/dev/null 2>&1; then
            warn "sqlite3 could not take a consistent backup; copying the file instead"
            cp "$db" "$destination" || { warn "the database could not be backed up"; return 0; }
        fi
    else
        cp "$db" "$destination" || { warn "the database could not be backed up"; return 0; }
    fi
    say "Database backup: $destination"
    # Three is enough to recover from a bad upgrade without letting the backup directory grow without
    # bound. `-t` is the order that matters: a lexical glob would delete the newest and keep the three
    # oldest.
    ls -1t "$backup_dir"/catalog-v1-*.sqlite3 2>/dev/null | sed -n '4,$p' | while IFS= read -r old; do
        rm -f "$old"
    done
}

service_definition_exists() {
    case "$os" in
        linux) [ -f "$HOME/.config/systemd/user/nekotuid.service" ] ;;
        darwin) [ -f "$HOME/Library/LaunchAgents/app.nekotui.nekotuid.plist" ] ;;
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

switch_version() {
    target="$1"
    [ -n "$target" ] || die "no version to switch to"
    target_dir="$install_root/versions/$target"
    [ -x "$target_dir/nekotui" ] || die "version $target is not installed at $target_dir"
    old="$current_version"
    if [ "$old" = "$target" ]; then
        say "NekoTUI is already on $target"
        return 0
    fi
    [ -n "$old" ] && printf '%s\n' "$old" > "$previous_file.tmp.$$" && mv "$previous_file.tmp.$$" "$previous_file"
    printf '%s\n' "$target" > "$current_file.tmp.$$"
    mv "$current_file.tmp.$$" "$current_file"
    current_version="$target"
    if [ "$service_installed_before" -eq 1 ] && [ -x "$bin_dir/nekotuid" ]; then
        "$bin_dir/nekotuid" service install >/dev/null 2>&1 || warn "could not refresh the background service definition"
        if [ "$service_running_before" -eq 1 ]; then
            say "Restarting the background service on $target; active proxy/TUN connections may be interrupted."
            "$bin_dir/nekotuid" service stop >/dev/null 2>&1 || true
            "$bin_dir/nekotuid" service start >/dev/null 2>&1 || warn "the background service did not restart"
        fi
    fi
    say "Active version: ${old:-none} -> $target"
}

if [ "$rollback" -eq 1 ]; then
    target="$rollback_to"
    if [ -z "$target" ]; then
        target="$previous_version"
    fi
    case "$target" in
        v*) ;;
        "") ;;
        *) target="v$target" ;;
    esac
    [ -n "$target" ] || die "no previous version is recorded; use --rollback-to vX.Y.Z"
    say "Rolling back keeps the database in place. A newer release may have migrated it; if the older"
    say "release refuses to open it, restore a backup from $backup_dir or reinstall the newer release."
    switch_version "$target"
    exit 0
fi

if [ "$uninstall" -eq 1 ]; then
    if [ "$service_installed_before" -eq 1 ] && [ -x "$bin_dir/nekotuid" ]; then
        if ! "$bin_dir/nekotuid" service uninstall >/dev/null 2>&1; then
            warn "could not unregister the existing background service; remove it manually before the next login"
        fi
    fi
    rm -f "$bin_dir/nekotui" "$bin_dir/nekotuid"
    remove_path_block
    rm -rf "$install_root"
    if [ "$purge_config" -eq 1 ]; then
        rm -rf "$data_dir" "$backup_dir"
        if [ -z "${NEKOTUI_HOME:-}" ]; then
            case "$os" in
                darwin)
                    rm -rf "$HOME/Library/Application Support/NekoTUI" "$HOME/Library/Logs/NekoTUI"
                    ;;
                linux)
                    rm -rf \
                        "${XDG_CONFIG_HOME:-$HOME/.config}/nekotui" \
                        "${XDG_DATA_HOME:-$HOME/.local/share}/nekotui" \
                        "${XDG_STATE_HOME:-$HOME/.local/state}/nekotui"
                    ;;
            esac
        fi
        say "Removed NekoTUI application files and user configuration."
    else
        say "Removed NekoTUI application files; user configuration and installer backups were kept."
        say "Backups: $backup_dir"
    fi
    exit 0
fi

# ---------------------------------------------------------------------------------------------
# The subsystems half
# ---------------------------------------------------------------------------------------------

install_homebrew() {
    say "Homebrew is missing; installing it from the official installer."
    say "This may ask for your password (sudo) and for the Xcode command line tools."
    NONINTERACTIVE=1 /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)" \
        || die "Homebrew could not be installed; install it from https://brew.sh and re-run --subsystems"
    if [ -x /opt/homebrew/bin/brew ]; then
        eval "$(/opt/homebrew/bin/brew shellenv)"
    elif [ -x /usr/local/bin/brew ]; then
        eval "$(/usr/local/bin/brew shellenv)"
    fi
}

ensure_macos_runtime() {
    if ! command -v brew >/dev/null 2>&1; then
        confirm "Homebrew is required to install Colima and Docker. Install it now?" || \
            die "Homebrew is required. Install it from https://brew.sh, then re-run --subsystems"
        install_homebrew
    fi
    need_cmd brew
    missing=""
    command -v colima >/dev/null 2>&1 || missing="$missing colima"
    command -v docker >/dev/null 2>&1 || missing="$missing docker"
    if [ -n "$missing" ]; then
        say "Installing through Homebrew:$missing"
        HOMEBREW_NO_AUTO_UPDATE=1 brew install $missing || die "Homebrew could not install:$missing"
    fi
    if ! colima status >/dev/null 2>&1; then
        say "Starting Colima. The first start downloads a VM image and can take several minutes."
        case "$(uname -m)" in
            arm64)
                colima start --vm-type vz --network-address --network-preferred-route \
                    || die "Colima could not start. Run 'colima start' by hand and read its output."
                ;;
            *)
                colima start --vm-type qemu \
                    || die "Colima could not start. Intel macOS needs qemu; read 'colima start' output."
                ;;
        esac
    fi
    runtime="$(container_runtime)"
    waited=0
    while ! daemon_answers "$runtime"; do
        [ "$waited" -ge 120 ] && die "Docker did not answer through Colima after two minutes; run 'colima status'"
        sleep 2
        waited=$((waited + 2))
    done
    # `colima start` sets the context, but a machine that already had Colima and later switched to
    # another runtime has a *running* Colima and a *different* current context. The product and this
    # installer both use the CLI's current context, so naming it is part of preparing the carrier.
    context="$(docker context show 2>/dev/null || true)"
    case "$context" in
        colima*) ;;
        *)
            warn "the docker context is '$context', not Colima; switching it so the zapret exit lands on the L3 carrier"
            docker context use colima >/dev/null 2>&1 || warn "could not switch the docker context to colima"
            ;;
    esac
    say "Container runtime: $runtime (Colima)"
}

ensure_linux_runtime() {
    runtime="$(container_runtime)"
    if [ -z "$runtime" ]; then
        say "No docker or podman found; trying the system package manager."
        if command -v apt-get >/dev/null 2>&1; then
            confirm "Install docker.io with apt-get (needs sudo)?" || \
                die "install docker.io by hand, add your user to the docker group, then re-run --subsystems"
            sudo apt-get update
            sudo DEBIAN_FRONTEND=noninteractive apt-get install -y docker.io
        elif command -v dnf >/dev/null 2>&1; then
            confirm "Install docker with dnf (needs sudo)?" || die "install docker by hand, then re-run --subsystems"
            sudo dnf install -y docker
        elif command -v pacman >/dev/null 2>&1; then
            confirm "Install docker with pacman (needs sudo)?" || die "install docker by hand, then re-run --subsystems"
            sudo pacman -S --noconfirm docker
        else
            die "no supported package manager; install docker or podman by hand, then re-run --subsystems"
        fi
        runtime="$(container_runtime)"
    fi
    [ -n "$runtime" ] || die "the container runtime was not installed"
    if ! daemon_answers "$runtime"; then
        if command -v systemctl >/dev/null 2>&1; then
            say "Starting the container daemon."
            sudo systemctl enable --now docker >/dev/null 2>&1 || sudo systemctl start docker >/dev/null 2>&1 || true
        fi
    fi
    if ! daemon_answers "$runtime"; then
        if [ "$runtime" = "docker" ] && ! docker info >/dev/null 2>&1; then
            die "the docker daemon is not reachable. Add your user to the docker group (sudo usermod -aG docker $USER), log out and back in, then re-run."
        fi
        die "the $runtime daemon is not answering; start it and re-run --subsystems"
    fi
    say "Container runtime: $runtime"
}

fetch_subsystems_bundle() {
    version="$1"
    destination="$install_root/subsystems/$version"
    if [ -x "$destination/scripts/zapret-ctr.sh" ]; then
        say "Subsystem bundle already present: $destination"
        return 0
    fi
    asset="nekotui-subsystems.tar.gz"
    [ -f "$tmp/checksums.txt" ] \
        || curl -fsSL --retry 3 --retry-delay 1 "$base_url/checksums.txt" -o "$tmp/checksums.txt" \
        || die "the release metadata (checksums.txt) could not be downloaded"
    curl -fsSL --retry 3 --retry-delay 1 "$base_url/$asset" -o "$tmp/$asset" \
        || die "this release has no $asset; use a release built after iteration 103"
    expected="$(awk -v name="$asset" '$2 == name { print $1; exit }' "$tmp/checksums.txt")"
    [ -n "$expected" ] || die "checksums.txt does not contain $asset"
    actual="$(sha256_of "$tmp/$asset")"
    [ "$actual" = "$expected" ] || die "checksum mismatch for $asset"
    staged="$install_root/subsystems/.${version}.tmp.$$"
    rm -rf "$staged"
    mkdir -p "$staged"
    tar -xzf "$tmp/$asset" -C "$staged"
    [ -x "$staged/nekotui-subsystems/scripts/zapret-ctr.sh" ] \
        || die "$asset does not contain nekotui-subsystems/scripts/zapret-ctr.sh"
    mkdir -p "$install_root/subsystems"
    rm -rf "$destination"
    mv "$staged/nekotui-subsystems" "$destination"
    rm -rf "$staged"
    say "Subsystem bundle: $destination"
}

install_subsystems() {
    release_version="$1"
    preflight_subsystems
    case "$os" in
        darwin) ensure_macos_runtime ;;
        linux) ensure_linux_runtime ;;
    esac
    fetch_subsystems_bundle "$release_version"
    script="$install_root/subsystems/$release_version/scripts/zapret-ctr.sh"
    [ -x "$script" ] || die "subsystem bundle is incomplete: $script"
    NEKOTUI_CTR_BIN="$install_root/versions/$release_version/nekotui"
    ctr_home="${NEKOTUI_CTR_HOME:-package}"
    if [ "$ctr_home" = "package" ] && [ -n "${NEKOTUI_HOME:-}" ]; then
        ctr_home="$NEKOTUI_HOME"
    fi
    export NEKOTUI_CTR_BIN NEKOTUI_CTR_HOME="$ctr_home"
    image_ref="${NEKOTUI_CTR_PUBLISHED_IMAGE:-ghcr.io/$repository/zapret-exit:$release_version}"
    if ! NEKOTUI_CTR_PUBLISHED_IMAGE="$image_ref" sh "$script" pull "$image_ref"; then
        warn "the exit image for $release_version was not published; falling back to latest"
        fallback_image="${NEKOTUI_CTR_PUBLISHED_IMAGE_FALLBACK:-ghcr.io/$repository/zapret-exit:latest}"
        NEKOTUI_CTR_PUBLISHED_IMAGE="$fallback_image" \
            sh "$script" pull "$fallback_image" \
            || die "no published exit image could be pulled; run the 'Container images' workflow once"
    fi
    say ""
    say "Installing the strategy catalog into the application's own home"
    NEKOTUI_CTR_HOME="$ctr_home" sh "$script" import || die "the Flowseal z1 catalogue could not be imported"
    NEKOTUI_CTR_HOME="$ctr_home" sh "$script" pack-install || die "the zapret2 pack could not be installed"
    NEKOTUI_CTR_HOME="$ctr_home" sh "$script" pack-install-bobr || die "the bobr pack could not be installed"
    NEKOTUI_CTR_HOME="$ctr_home" sh "$script" import-suppliers || warn "the community z1 profiles were not imported"
    say ""
    say "Preparing the AdGuard Home image and seed configuration (starts nothing)"
    if NEKOTUI_CTR_HOME="$ctr_home" sh "$script" dns-setup; then
        say "DNS resolver prepared; turn it on with shift+Z in the TUI."
    else
        warn "the resolver's ecosystem was not prepared; the zapret half is ready and this is a bonus subsystem"
    fi
    say ""
    NEKOTUI_CTR_HOME="$ctr_home" sh "$script" status || true
}

# ---------------------------------------------------------------------------------------------
# Download, verify and stage the application
# ---------------------------------------------------------------------------------------------

need_cmd curl
need_cmd tar
need_cmd awk
need_cmd grep
need_cmd tr
need_cmd sed

resolve_latest_version() {
    # GitHub redirects `/releases/latest` to `/releases/tag/vX.Y.Z`. Reading the final URL avoids
    # the GitHub API and its rate limit; the installer still needs no JSON parser.
    effective="$(curl -fsSIL -o /dev/null -w '%{url_effective}' \
        "https://github.com/$repository/releases/latest")" \
        || die "could not discover the latest release for $repository; pass --version vX.Y.Z"
    resolved="$(printf '%s\n' "$effective" | sed -n 's|.*/releases/tag/\(v[0-9][^/]*\)$|\1|p')"
    if ! printf '%s\n' "$resolved" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$'; then
        die "could not parse the latest release tag from $effective; pass --version vX.Y.Z"
    fi
    printf '%s\n' "$resolved"
}

asset="nekotui-$platform.tar.gz"
case "$version" in
    latest|"")
        if [ -n "$download_base" ]; then
            [ -n "${NEKOTUI_RELEASE_VERSION:-}" ] \
                || die "with NEKOTUI_DOWNLOAD_BASE set, pass --version vX.Y.Z (or NEKOTUI_RELEASE_VERSION)"
            release_version="$NEKOTUI_RELEASE_VERSION"
        else
            release_version="$(resolve_latest_version)"
        fi
        ;;
    v*) release_version="$version" ;;
    *) release_version="v$version" ;;
esac
if ! printf '%s\n' "$release_version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$'; then
    die "invalid release version: $release_version"
fi
release_ref="download/$release_version"
if [ -n "$download_base" ]; then
    base_url="${download_base%/}/$release_ref"
else
    base_url="https://github.com/$repository/releases/$release_ref"
fi

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-install.XXXXXX")"
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT HUP INT TERM

if [ "$force" -eq 0 ] && [ "$current_version" = "$release_version" ]; then
    say "NekoTUI is already up to date: $release_version"
    if [ "$subsystems" -eq 1 ]; then
        install_subsystems "$current_version"
    fi
    exit 0
fi

curl -fsSL --retry 3 --retry-delay 1 "$base_url/checksums.txt" -o "$tmp/checksums.txt"
curl -fsSL --retry 3 --retry-delay 1 "$base_url/$asset" -o "$tmp/$asset"
expected="$(awk -v name="$asset" '$2 == name { print $1; exit }' "$tmp/checksums.txt")"
[ -n "$expected" ] || die "checksums.txt does not contain $asset"
actual="$(sha256_of "$tmp/$asset")"
[ "$actual" = "$expected" ] || die "checksum mismatch for $asset"

tar -xzf "$tmp/$asset" -C "$tmp"
bundle="$tmp/nekotui-$platform"
for file in nekotui nekotuid bin/sing-box bin/xray bin/sing-box-lx bin/mieru nekotui-defaults.toml; do
    [ -f "$bundle/$file" ] || die "release archive is incomplete: missing $file"
done

# Take the database backup while the old release is still the active one, so it is the database the
# old process actually had, not one a half-started new process may have touched.
backup_database "$current_version"

mkdir -p "$install_root/versions" "$bin_dir"
release_dir="$install_root/versions/$release_version"
staged="$install_root/versions/.${release_version}.tmp.$$"
rm -rf "$staged"
mkdir -p "$staged"
cp -R "$bundle/." "$staged/"
chmod 0755 "$staged/nekotui" "$staged/nekotuid" \
    "$staged/bin/sing-box" "$staged/bin/xray" "$staged/bin/sing-box-lx" "$staged/bin/mieru"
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
export NEKOTUI_MIERU="\$root/versions/\$version/bin/mieru"
export NEKOTUI_DAEMON_EXE='$daemon_escaped'
exec "\$root/versions/\$version/$name" "\$@"
LAUNCHER
    chmod 0755 "$tmp_launcher"
    mv "$tmp_launcher" "$target"
}
write_launcher nekotui
write_launcher nekotuid

if [ -n "$current_version" ] && [ "$current_version" != "$release_version" ]; then
    printf '%s\n' "$current_version" > "$previous_file.tmp.$$"
    mv "$previous_file.tmp.$$" "$previous_file"
    previous_version="$current_version"
fi

current_tmp="$install_root/.current.tmp.$$"
printf '%s\n' "$release_version" > "$current_tmp"
mv "$current_tmp" "$current_file"
current_version="$release_version"

# Existing service definitions from older builds may point directly at a versioned `nekotuid`.
# Re-register them through the stable launcher so future upgrades follow `current` automatically.
if [ "$service_installed_before" -eq 1 ]; then
    say "Refreshing existing background service definition..."
    "$bin_dir/nekotuid" service install >/dev/null 2>&1 || warn "could not refresh the service definition"
    if [ "$service_running_before" -eq 1 ]; then
        say "Restarting background service to activate $release_version; active proxy/TUN connections may be interrupted."
        "$bin_dir/nekotuid" service stop >/dev/null 2>&1 || true
        "$bin_dir/nekotuid" service start >/dev/null 2>&1 || warn "the background service did not restart"
    fi
fi

say "Installed NekoTUI: ${previous_version:-none} -> $release_version"
say "Application files: $release_dir"
say "Launchers: $bin_dir"
say "Database: $(resolve_db)"
ensure_bin_dir_on_path
say "Run: nekotui doctor"

if [ "$subsystems" -eq 1 ]; then
    install_subsystems "$release_version"
fi

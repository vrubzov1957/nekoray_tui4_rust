#!/bin/sh
set -eu

# Install the zapret raw tier for an existing NekoTUI installation.
#
# DEPRECATED (ADR-0044): the raw tier's main path is a **container exit** — its ecosystem is prepared
# by `just zapret-ctr-setup` / `scripts/zapret-ctr.sh`, and no host engine is on the way to a running
# strategy any more. This script stays published as the ADR-0031 release asset (the one-liner that
# acquires engine bytes for a host install) and is kept in step with `upstream/*.toml`; do not build
# anything new on it.
#
# Why this is a separate script and not part of install.sh (ADR-0031): the engine is not ours to
# redistribute. bol-van/zapret — the Linux `nfqws` and Windows `winws` engine — ships no licence file
# at all, so the bytes are downloaded here, from the copyright holder's own release, and never
# carried in one of our archives. Keeping the fetch out of install.sh makes "a default install
# acquires no zapret" a property of the code rather than a matter of discipline, and it is why the
# strategy collection is not fetched here either.
#
# Nothing in this script needs root. The engine is written into the user's own application
# directory; the macOS launchd daemon is installed later, by the first Enable, because upstream's
# daemon loads its strategy *before* it binds the control socket and would be a job that cannot come
# up until a strategy exists (ADR-0029, ADR-0031).

zapret_version="72.13"
zapret_for_mac_version="0.2.0"

install_root="${NEKOTUI_INSTALL_ROOT:-}"
force=0
uninstall=0
dry_run=0

usage() {
    cat <<'EOF'
Usage: install-zapret.sh [options]
  --install-root PATH     NekoTUI application root (normally auto-detected)
  --force                 Reinstall even when the same engine is already in place
  --uninstall             Remove the zapret engine from the active release
  --dry-run               Print what would be downloaded and installed, then stop
  -h, --help              Show this help

The engine is fetched from the copyright holder's release and verified by SHA-256 before it is
installed. No strategy collection is downloaded: strategies arrive through the application.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --install-root) [ "$#" -ge 2 ] || { echo "--install-root requires a value" >&2; exit 2; }; install_root="$2"; shift 2 ;;
        --force) force=1; shift ;;
        --uninstall) uninstall=1; shift ;;
        --dry-run) dry_run=1; shift ;;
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
    *) echo "unsupported operating system; Windows users should run install-zapret.ps1" >&2; exit 1 ;;
esac

case "$(uname -m)" in
    x86_64|amd64) arch="amd64" ;;
    arm64|aarch64) arch="arm64" ;;
    *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac
platform="$os-$arch"

# The pinned engine for this platform, as `member suffix|installed name|file sha256` lines.
#
# The digests are the ones `upstream/zapret.toml` and `upstream/zapret-for-mac.toml` pin, and
# `tools/xtask` asserts that agreement in `the_install_scripts_pin_exactly_what_the_manifests_pin`,
# so this table cannot drift from the manifest `tools/xtask`'s `zapret-engine` fetch uses.
#
# The member is named by *suffix* rather than by full path because the archive's top-level directory
# carries its version (`zapret-v72.13/`), which changes with every upstream release.
engine_url=""
engine_sha256=""
engine_members=""
case "$platform" in
    linux-amd64)
        engine_url="https://github.com/bol-van/zapret/releases/download/v$zapret_version/zapret-v$zapret_version.tar.gz"
        engine_sha256="25c74e6c5f48963fa244c2955e76694a07c39447245a0457e2efdc74b3317e68"
        engine_members="binaries/linux-x86_64/nfqws|nfqws|f34615964d7321650197cd69d3f7cbfdaabe8118b5a0d57c6e41dccdff658999"
        ;;
    linux-arm64)
        engine_url="https://github.com/bol-van/zapret/releases/download/v$zapret_version/zapret-v$zapret_version.tar.gz"
        engine_sha256="25c74e6c5f48963fa244c2955e76694a07c39447245a0457e2efdc74b3317e68"
        engine_members="binaries/linux-arm64/nfqws|nfqws|75fc3d6352eb9ebf510dfa470797c5ea079c475755ae3c0a79b1e9aaaf0c37a6"
        ;;
    darwin-arm64)
        engine_url="https://github.com/naladwepo/zapret-for-mac/releases/download/v$zapret_for_mac_version/zapret-for-mac_v${zapret_for_mac_version}_darwin_arm64.tar.gz"
        engine_sha256="af77f149aff2c8d6e1319af1cbe7fbf6b975474ea641f610ccbb3dc011811090"
        # `zaprctl` is the upstream control client. This product speaks the control protocol itself
        # (`neko-runtime::zapret::ctl`), so it is not required at runtime — it is installed because
        # it is the documented way to inspect the daemon by hand, and it comes out of the same
        # archive for no extra download.
        engine_members="zapretd|zapretd|08309e71f4667b06ef117a30d27da95582fd542f2d43295635e78b60d2a8caed
zaprctl|zaprctl|90dac1a368d906c6388cebc2d4020b840c37b9429667a2b2a1c04cae0ae80e3d"
        ;;
    darwin-amd64)
        # Not an oversight: upstream publishes no Intel-macOS asset, so there is nothing to fetch.
        # Absence is a fact the capability probe reports rather than an error (§12.4), and a strategy
        # whose tier makes it fatal is refused with a reason that names the platform.
        echo "no zapret engine is published for Intel macOS (darwin-amd64); nothing to install" >&2
        exit 1
        ;;
    *)
        echo "no zapret engine is published for $platform" >&2
        exit 1
        ;;
esac

absolutize() {
    case "$1" in
        /*) printf '%s\n' "$1" ;;
        *) printf '%s/%s\n' "$(pwd)" "$1" ;;
    esac
}
install_root="$(absolutize "$install_root")"
current_file="$install_root/current"

if [ ! -f "$current_file" ]; then
    echo "NekoTUI is not installed at $install_root" >&2
    echo "install it first, or pass --install-root PATH if it lives elsewhere" >&2
    exit 1
fi
active_version="$(tr -d '\r\n ' < "$current_file")"
engine_dir="$install_root/versions/$active_version/bin"
if [ ! -d "$engine_dir" ]; then
    echo "the active release directory is missing: $engine_dir" >&2
    echo "re-run the NekoTUI installer, then run this script again" >&2
    exit 1
fi

# The names this script owns, derived from the table so `--uninstall` cannot forget one.
installed_names=""
old_ifs="$IFS"
IFS='
'
for entry in $engine_members; do
    rest="${entry#*|}"
    name="${rest%%|*}"
    installed_names="$installed_names $name"
done
IFS="$old_ifs"
installed_names="${installed_names# }"

if [ "$uninstall" -eq 1 ]; then
    if [ "$dry_run" -eq 1 ]; then
        echo "would remove from $engine_dir: $installed_names"
        exit 0
    fi
    for name in $installed_names; do
        rm -f "$engine_dir/$name"
    done
    echo "Removed the zapret engine for $active_version from $engine_dir"
    echo "The macOS launchd daemon, if it was installed, is left in place: remove it from the application."
    exit 0
fi

if [ "$dry_run" -eq 1 ]; then
    echo "would fetch: $engine_url"
    echo "would verify archive sha256: $engine_sha256"
    echo "would install into: $engine_dir"
    old_ifs="$IFS"
    IFS='
'
    for entry in $engine_members; do
        suffix="${entry%%|*}"
        rest="${entry#*|}"
        name="${rest%%|*}"
        sha="${rest#*|}"
        echo "  $suffix -> $name (sha256 $sha)"
    done
    IFS="$old_ifs"
    exit 0
fi

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || { echo "missing required command: $1" >&2; exit 1; }
}
need_cmd curl
need_cmd tar
need_cmd awk
need_cmd grep
need_cmd head
need_cmd sed
need_cmd tr

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    elif command -v openssl >/dev/null 2>&1; then
        openssl dgst -sha256 "$1" | awk '{print $NF}'
    else
        echo "sha256sum, shasum or openssl is required to verify the engine" >&2
        exit 1
    fi
}

tmp="$(mktemp -d "${TMPDIR:-/tmp}/nekotui-zapret.XXXXXX")"
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT HUP INT TERM

echo "Fetching the zapret engine for $platform (upstream $zapret_version / $zapret_for_mac_version)"
curl -fsSL --retry 3 --retry-delay 1 "$engine_url" -o "$tmp/engine.tar.gz"

actual="$(sha256_of "$tmp/engine.tar.gz")"
if [ "$actual" != "$engine_sha256" ]; then
    echo "checksum mismatch for the engine archive" >&2
    echo "expected $engine_sha256" >&2
    echo "got      $actual" >&2
    exit 1
fi

tar -tzf "$tmp/engine.tar.gz" > "$tmp/members.txt"
mkdir -p "$tmp/extract"

# Every member is verified by its own digest, not only by the archive's. The archive digest proves
# the container; the per-file pin names the exact bytes that will later run with CAP_NET_ADMIN or as
# a root daemon, which is the stronger claim and the one worth making.
old_ifs="$IFS"
IFS='
'
for entry in $engine_members; do
    suffix="${entry%%|*}"
    rest="${entry#*|}"
    name="${rest%%|*}"
    expected="${rest#*|}"
    escaped="$(printf '%s' "$suffix" | sed 's/\./\\./g')"
    member="$(grep -E "(^|/)$escaped\$" "$tmp/members.txt" | head -n 1)"
    if [ -z "$member" ]; then
        echo "the engine archive does not contain $suffix" >&2
        exit 1
    fi
    tar -xzf "$tmp/engine.tar.gz" -C "$tmp/extract" "$member"
    actual="$(sha256_of "$tmp/extract/$member")"
    if [ "$actual" != "$expected" ]; then
        echo "checksum mismatch for $member" >&2
        echo "expected $expected" >&2
        echo "got      $actual" >&2
        exit 1
    fi
    target="$engine_dir/$name"
    if [ "$force" -eq 0 ] && [ -f "$target" ] && [ "$(sha256_of "$target")" = "$expected" ]; then
        echo "  $name already installed and unchanged"
        continue
    fi
    mv "$tmp/extract/$member" "$target"
    chmod 0755 "$target"
    echo "  installed $name"
done
IFS="$old_ifs"

echo "Installed the zapret engine for NekoTUI $active_version into $engine_dir"
echo "Check it with: nekotui zapret status"
case "$os" in
    darwin)
        echo "The zapretd launchd daemon installs itself on the first strategy you enable."
        ;;
esac

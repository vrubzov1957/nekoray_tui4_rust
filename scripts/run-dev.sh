#!/bin/sh
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$root"

# `cargo` may not be on the PATH this script inherited (a Windows host where the toolchain was
# installed after the launching shell started); see `scripts/lib/toolchain.sh`.
. "$root/scripts/lib/toolchain.sh"
nekotui_require_cargo

daemon_foreground=0
if [ "${1:-}" = "--daemon" ]; then
    daemon_foreground=1
    shift
fi

sing_box="$root/target/nekotui-tools/bin/sing-box"
sing_box_lx="$root/target/nekotui-tools/bin/sing-box-lx"
xray="$root/target/nekotui-tools/bin/xray"
daemon_bin="$root/target/debug/nekotuid"
launcher="$root/target/nekotui-dev/bin/nekotuid"

case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*)
        sing_box="$root/target/nekotui-tools/bin/sing-box.exe"
        sing_box_lx="$root/target/nekotui-tools/bin/sing-box-lx.exe"
        xray="$root/target/nekotui-tools/bin/xray.exe"
        daemon_bin="$root/target/debug/nekotuid.exe"
        launcher="$daemon_bin"
        ;;
esac

if [ ! -f "$sing_box" ]; then
    echo "pinned sing-box is missing: $sing_box" >&2
    echo "run: just upstreams" >&2
    exit 1
fi
if [ ! -f "$sing_box_lx" ]; then
    echo "pinned sing-box-lx is missing: $sing_box_lx" >&2
    echo "run: just upstreams" >&2
    exit 1
fi
if [ ! -f "$xray" ]; then
    echo "pinned Xray is missing: $xray" >&2
    echo "run: just upstreams" >&2
    exit 1
fi

# `cargo run -p nekotui` only guarantees the TUI binary is built. Service installation is a
# first-class UI action, so the development launch path must also materialize `nekotuid` before
# the TUI starts. Cargo remains incremental, therefore this is cheap when the daemon is unchanged.
cargo build -p nekotuid --locked
[ -f "$daemon_bin" ] || { echo "daemon build did not produce $daemon_bin" >&2; exit 1; }

case "$(uname -s)" in
    Darwin|Linux)
        mkdir -p "$(dirname -- "$launcher")"
        cat > "$launcher" <<'LAUNCHER'
#!/bin/sh
set -eu
root="$(CDPATH= cd -- "$(dirname -- "$0")/../../.." && pwd)"
: "${NEKOTUI_HOME:=$root/target/dev-home}"
export NEKOTUI_HOME
export NEKOTUI_SING_BOX="$root/target/nekotui-tools/bin/sing-box"
export NEKOTUI_SING_BOX_LX="$root/target/nekotui-tools/bin/sing-box-lx"
export NEKOTUI_XRAY="$root/target/nekotui-tools/bin/xray"
# The first-run seed (`ADR-0203`): a `NEKOTUI_HOME` without a `config-v1.json` yet is seeded from the
# repository's packaged defaults, so `just dev` starts with the same name a package would. This is a
# path, not a value — an existing configuration is never touched.
export NEKOTUI_DEFAULTS_FILE="$root/packaging/defaults/nekotui-defaults.toml"
# A dev run inherits the shell's MASQUE SNI. The persistent home is `config-v1.json`; this is the
# per-run level (`ADR-0203`), and it is forwarded explicitly so a daemon this launcher starts sees it
# too. A service registered with launchd/systemd does **not** inherit it — for that, set
# `warp_masque_sni` in the configuration file.
if [ -n "${NEKOTUI_WARP_MASQUE_SNI:-}" ]; then
    export NEKOTUI_WARP_MASQUE_SNI
fi
exec "$root/target/debug/nekotuid" "$@"
LAUNCHER
        chmod 0755 "$launcher"
        ;;
esac

# `NEKOTUI_HOME` is **defaulted**, not forced. Forcing it overwrote whatever the caller had set, which
# made the container tier's catalog unreachable from a dev run: that catalog lives in
# `target/ctr-home` (the home the product's `zapret exit up|down|status` commands read), while this
# launcher pinned every run to the disposable `target/dev-home` sandbox. Defaulting keeps the sandbox
# the behaviour for anyone who does not ask for something else, and
# `NEKOTUI_HOME=target/ctr-home just dev` now works.
: "${NEKOTUI_HOME:=$root/target/dev-home}"
export NEKOTUI_HOME
export NEKOTUI_SING_BOX="$sing_box"
export NEKOTUI_SING_BOX_LX="$sing_box_lx"
export NEKOTUI_XRAY="$xray"
# The first-run seed (`ADR-0203`), the same file the bundle stages beside its binaries. Only a
# configuration that does not exist yet is seeded; a daemon attached to an existing home keeps it.
export NEKOTUI_DEFAULTS_FILE="$root/packaging/defaults/nekotui-defaults.toml"
# The per-run MASQUE SNI (`ADR-0203`). The shell's value reaches the embedded runtime and the
# foreground daemon; a daemon later registered as a system service reads `warp_masque_sni` from
# `config-v1.json` instead, because a service does not inherit this shell.
if [ -n "${NEKOTUI_WARP_MASQUE_SNI:-}" ]; then
    export NEKOTUI_WARP_MASQUE_SNI
fi
export NEKOTUI_DAEMON_EXE="$launcher"
if [ "$daemon_foreground" -eq 1 ]; then
    exec "$daemon_bin" run "$@"
fi
exec cargo run -p nekotui --locked -- "$@"

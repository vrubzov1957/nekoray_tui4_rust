#!/bin/sh
# Build the release binaries and stage a complete bundle into `dist/<platform>/`.
#
#   sh scripts/package.sh            # host platform
#   sh scripts/package.sh macos      # explicit OS family; the CPU comes from the host
#   sh scripts/package.sh linux
#   sh scripts/package.sh windows
#
# The staged directory carries everything the application needs at runtime: `nekotui`,
# `nekotuid`, the Windows TUN helper and the windowless service daemon (`nekotuid-background`)
# on Windows, and the digest-verified sing-box + Xray + sing-box-lx + mieru quartet in `bin/` (Xray is
# also the WARP engine for both transports, `ADR-0203`; lx is the AmneziaWG engine only, `ADR-0209`;
# mieru is its own protocol, `ADR-0251`). Cross-compiling to another OS needs a real toolchain, so that stays on
# `just package-target <rust-triple>`.
set -eu

root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$root"

# `cargo` may not be on the PATH this script inherited (a Windows host where the toolchain was
# installed after the launching shell started); see `scripts/lib/toolchain.sh`.
. "$root/scripts/lib/toolchain.sh"
nekotui_require_cargo

requested="${1:-host}"
host_os="$(sh scripts/platform.sh host-os)"
if [ "$requested" != "host" ] && [ "$requested" != "$host_os" ]; then
    echo "package: $requested requested but this host is $host_os" >&2
    echo "cross-OS packaging needs a real toolchain; use: just package-target <rust-triple>" >&2
    exit 2
fi

platform="$(sh scripts/platform.sh host-platform)"

# Native build on purpose: no `--target` keeps cargo's shared target directory and the
# incremental cache, and `xtask package` resolves the same host triple itself.
cargo build --workspace --release --locked
cargo run -p xtask --locked -- package

if [ ! -x "dist/$platform/nekotui" ] && [ ! -f "dist/$platform/nekotui.exe" ]; then
    echo "packaging did not produce a runnable dist/$platform bundle" >&2
    exit 1
fi

echo "release bundle staged in dist/$platform (run it with: just run-package)"

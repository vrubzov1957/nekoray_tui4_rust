#!/bin/sh
# Resolve the host OS family, the published platform directory and the Rust target triple.
#
#   sh scripts/platform.sh host-os        -> macos | linux | windows
#   sh scripts/platform.sh host-platform  -> darwin-amd64 | darwin-arm64 | linux-amd64 | ...
#   sh scripts/platform.sh host-target    -> x86_64-apple-darwin | aarch64-unknown-linux-gnu | ...
#
# `host-platform` is the directory name `xtask package` stages into `dist/` and the name the
# release archive is built from. It mirrors `PLATFORM_TARGETS` in `tools/xtask/src/main.rs` and
# `PLATFORMS` in `scripts/archive-release.py`; `scripts/verify-static.py` fails when they drift.
set -eu

case "$(uname -s)" in
    Darwin) os="darwin" ;;
    Linux) os="linux" ;;
    MINGW*|MSYS*|CYGWIN*) os="windows" ;;
    *) echo "unsupported operating system: $(uname -s)" >&2; exit 1 ;;
esac

case "$(uname -m)" in
    x86_64|amd64) arch="amd64" ;;
    arm64|aarch64) arch="arm64" ;;
    *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

platform="$os-$arch"

case "${1:-}" in
    host-os)
        case "$os" in
            darwin) echo macos ;;
            *) echo "$os" ;;
        esac
        ;;
    host-platform)
        echo "$platform"
        ;;
    host-target)
        case "$platform" in
            darwin-amd64) echo x86_64-apple-darwin ;;
            darwin-arm64) echo aarch64-apple-darwin ;;
            linux-amd64) echo x86_64-unknown-linux-gnu ;;
            linux-arm64) echo aarch64-unknown-linux-gnu ;;
            windows-amd64) echo x86_64-pc-windows-msvc ;;
            *) echo "no Rust target for host platform $platform" >&2; exit 1 ;;
        esac
        ;;
    *)
        echo "usage: $0 host-os | host-platform | host-target" >&2
        exit 2
        ;;
esac

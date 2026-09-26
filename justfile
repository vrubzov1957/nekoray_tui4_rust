set shell := ["sh", "-cu"]

# On Windows the recipes below run through `sh` too (Git Bash / MSYS), which `just dev` already
# requires because the run path is `scripts/run-dev.sh`. Hosts without `sh` can use the native
# PowerShell entry points for the two packaging operations instead:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
#   powershell -NoProfile -File scripts\run-package.ps1

_default:
    @just --list

setup:
    rustc --version
    cargo --version
    just upstreams
    cargo check --workspace --all-targets --locked

build:
    cargo build --workspace --locked

build-release:
    cargo build --workspace --release --locked

sing-box:
    cargo run -p xtask --locked -- sing-box

xray:
    cargo run -p xtask --locked -- xray

upstreams: sing-box xray

# Fetch the raw-tier zapret engine for this host. Deliberately not part of `upstreams`: it is an
# ~8 MB download that only the zapret track needs, and an install without it stays fully functional
# because the capability probe reports the engine as absent rather than as an error.
zapret-engines:
    cargo run -p xtask --locked -- zapret-engine

# The Linux engine: statically linked `nfqws`, fetched from the pinned bol-van release.
zapret-engine-linux:
    cargo run -p xtask --locked -- zapret-engine --target x86_64-unknown-linux-gnu

# The Windows engine: `winws.exe` plus the WinDivert driver/DLL and `cygwin1.dll`.
zapret-engine-windows:
    cargo run -p xtask --locked -- zapret-engine --target x86_64-pc-windows-msvc

# The macOS engine: the `zapretd` PFLOG/BPF daemon and its `zaprctl` control client.
zapret-engine-macos:
    cargo run -p xtask --locked -- zapret-engine --target aarch64-apple-darwin

run: upstreams
    sh scripts/run-dev.sh

run-embedded: upstreams
    sh scripts/run-dev.sh --embedded

run-daemon: upstreams
    sh scripts/run-dev.sh --daemon

run-remote: upstreams
    sh scripts/run-dev.sh --remote

dev: run

test:
    cargo test --workspace --locked

test-nextest:
    cargo nextest run --workspace --locked

test-native:
    cargo test --workspace --locked

test-golden:
    cargo test -p neko-tui --locked

test-parser:
    cargo test -p neko-import --locked

test-store:
    cargo test -p neko-store --locked

test-e2e:
    cargo test -p neko-api -p neko-control --locked

# Every zapret test in the workspace: the `.bat` converter, the `zapret://` codec, the capability
# probe, the IR -> TOML/argv compilers and the engine supervisor. Filtered by name rather than by
# crate so a new crate that grows zapret tests is covered without editing this recipe.
test-zapret:
    cargo test --workspace --locked zapret

# Only the golden comparison against the published `zapret-for-mac` documents.
test-zapret-golden:
    cargo test -p neko-runtime --locked --test zapret_toml_golden

bench:
    cargo test --release -p neko-tui --locked virtual_rows -- --ignored --nocapture

bench-large:
    cargo run -p xtask --locked -- generate-perf --count 100000
    cargo test --release -p neko-tui --locked virtual_rows -- --ignored --nocapture

fuzz-smoke:
    @echo "Install cargo-fuzz/nightly to run parser fuzz targets; no privileged commands are run by this recipe."

fmt:
    cargo fmt --all

lint:
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

deny:
    cargo deny check

static-check:
    python3 scripts/verify-static.py

check:
    cargo check --workspace --all-targets --locked

verify-fast:
    cargo fmt --all -- --check
    cargo check --workspace --all-targets --locked
    cargo test --workspace --locked
    cargo clippy --workspace --all-targets --all-features --locked -- -D warnings

verify:
    just verify-fast
    cargo deny check
    cargo doc --workspace --no-deps --locked

upstream-check:
    cargo run -p xtask --locked -- upstream-check

sing-box-check: upstream-check

xray-check: upstream-check

zapret-check: upstream-check

generate-perf:
    cargo run -p xtask --locked -- generate-perf --count 100000

doctor-dev: upstreams
    NEKOTUI_HOME=target/dev-home NEKOTUI_SING_BOX=target/nekotui-tools/bin/sing-box NEKOTUI_XRAY=target/nekotui-tools/bin/xray cargo run -p nekotui --locked -- doctor

# Stage a complete release bundle for this host into dist/<platform>/
package:
    sh scripts/package.sh

# Stage a bundle for an explicit Rust target triple (cross-compile aware)
package-target T:
    cargo build --workspace --release --locked --target {{T}}
    cargo run -p xtask --locked -- package --target {{T}}

# Same as `package`, but refuse to run unless the host is macOS
package-macos:
    sh scripts/package.sh macos

# Same as `package`, but refuse to run unless the host is Linux
package-linux:
    sh scripts/package.sh linux

# Same as `package`, but refuse to run unless the host is Windows
package-windows:
    sh scripts/package.sh windows

# Run the staged bundle for this host (packaged counterpart of `dev`)
run-package:
    sh scripts/run-package.sh

# Full local release preflight: verify the workspace, then stage a bundle
release-check:
    just verify
    just package

clean:
    cargo clean
    rm -rf dist target/nekotui-tools target/nekotui-package target/package-home target/dev-home

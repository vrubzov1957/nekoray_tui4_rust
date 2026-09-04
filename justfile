set shell := ["sh", "-cu"]

_default:
    @just --list

setup:
    rustc --version
    cargo --version
    cargo metadata --locked --no-deps > /dev/null
    just sing-box

build:
    cargo build --workspace --locked

build-release:
    cargo build --workspace --release --locked

sing-box:
    cargo run -p xtask --locked -- sing-box

run: sing-box
    NEKOTUI_HOME=target/dev-home NEKOTUI_SING_BOX=target/nekotui-tools/bin/sing-box cargo run -p nekotui --locked --

run-embedded: sing-box
    NEKOTUI_HOME=target/dev-home NEKOTUI_SING_BOX=target/nekotui-tools/bin/sing-box cargo run -p nekotui --locked -- --embedded

run-daemon: sing-box
    NEKOTUI_HOME=target/dev-home NEKOTUI_SING_BOX=target/nekotui-tools/bin/sing-box cargo run -p nekotuid --locked -- run

run-remote:
    NEKOTUI_HOME=target/dev-home cargo run -p nekotui --locked -- --remote

dev:
    cargo fmt --all -- --check
    cargo test -p neko-domain -p neko-import -p neko-store --locked
    just run-embedded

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

bench:
    cargo test --release -p neko-tui virtual_rows --locked -- --ignored --nocapture

bench-large:
    cargo run -p xtask --locked -- generate-perf --count 100000
    cargo test --release -p neko-tui virtual_rows --locked -- --ignored --nocapture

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
    RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked

sing-box-check:
    cargo run -p xtask --locked -- upstream-check

generate-perf:
    cargo run -p xtask --locked -- generate-perf --count 100000

doctor-dev:
    NEKOTUI_HOME=target/dev-home NEKOTUI_SING_BOX=target/nekotui-tools/bin/sing-box cargo run -p nekotui --locked -- doctor

package:
    cargo build --workspace --release --locked
    cargo run -p xtask --locked -- package

package-target T:
    cargo build --workspace --release --locked --target {{T}}
    cargo run -p xtask --locked -- package --target {{T}}

release-check:
    just verify
    just build-release
    just package

clean:
    cargo clean
    rm -rf dist target/nekotui-tools

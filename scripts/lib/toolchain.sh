# Put the Rust toolchain on PATH when the process that started us did not have it.
#
# Source it before running any Rust tool from a script:
#
#     . "$(dirname -- "$0")/lib/toolchain.sh"
#
# rustup installs into `$CARGO_HOME/bin` (default `$HOME/.cargo/bin`) and registers that
# directory on the **user** PATH — but a `just` started by an editor, a task runner or a shell
# that predates the install still carries the older PATH. The symptom is
# `scripts/package.sh: line 30: cargo: command not found` on a host where `cargo --version`
# works in a fresh terminal, and it showed up first on Windows because that is where the
# toolchain is installed after the shell is already running. Every repository script and every
# `just` recipe therefore comes through this file, so the fix lives in one place; on a host that
# already resolves cargo it does nothing.

if [ -z "${NEKOTUI_TOOLCHAIN_SH:-}" ]; then
    NEKOTUI_TOOLCHAIN_SH=1

    # A Windows-style `%USERPROFILE%\.cargo\bin` has to be rewritten as `/c/Users/...` before it
    # can be spliced into the POSIX PATH this shell is using.
    nekotui_win_path_to_posix() {
        printf '%s\n' "$1" | sed -e 's|\\|/|g' -e 's|^\([A-Za-z]\):|/\1|'
    }

    # The repository pins its compiler in `rust-toolchain.toml`, and only a rustup shim reads that
    # pin. A Homebrew or distro `cargo` that happens to come first on PATH is a plain binary: it
    # compiles with whatever version it is, silently, so `just test` and `just lint` would measure a
    # different compiler than the one the repository pins (`ADR-0177`). Ask rustup for the cargo the
    # pin resolves to and put its directory first; `rustup which` honours `RUSTUP_TOOLCHAIN` and
    # `rust-toolchain.toml`, so an explicit choice is still the one that wins.
    if command -v rustup >/dev/null 2>&1; then
        nekotui_pinned_cargo="$(rustup which cargo 2>/dev/null || true)"
        if [ -n "$nekotui_pinned_cargo" ]; then
            PATH="$(dirname -- "$nekotui_pinned_cargo"):$PATH"
            export PATH
        fi
        unset nekotui_pinned_cargo
    fi

    if ! command -v cargo >/dev/null 2>&1; then
        nekotui_cargo_dirs=""
        if [ -n "${CARGO_HOME:-}" ]; then
            case "$CARGO_HOME" in
                [A-Za-z]:*) nekotui_cargo_dirs="$nekotui_cargo_dirs $(nekotui_win_path_to_posix "$CARGO_HOME")/bin" ;;
                *) nekotui_cargo_dirs="$nekotui_cargo_dirs $CARGO_HOME/bin" ;;
            esac
        fi
        if [ -n "${HOME:-}" ]; then
            nekotui_cargo_dirs="$nekotui_cargo_dirs $HOME/.cargo/bin"
        fi
        if [ -n "${USERPROFILE:-}" ]; then
            nekotui_cargo_dirs="$nekotui_cargo_dirs $(nekotui_win_path_to_posix "$USERPROFILE")/.cargo/bin"
        fi

        for nekotui_dir in $nekotui_cargo_dirs; do
            if [ -d "$nekotui_dir" ]; then
                PATH="$nekotui_dir:$PATH"
                break
            fi
        done
        export PATH

        unset nekotui_dir nekotui_cargo_dirs
    fi
    unset -f nekotui_win_path_to_posix 2>/dev/null || true
fi

# Fail with the actual remedy instead of `cargo: command not found`, for scripts that cannot
# continue without the toolchain.
nekotui_require_cargo() {
    if ! command -v cargo >/dev/null 2>&1; then
        echo "cargo: not found on PATH" >&2
        echo "install it with rustup (https://rustup.rs) and make sure its bin directory is on PATH:" >&2
        echo "  ${CARGO_HOME:-\$HOME/.cargo}/bin" >&2
        exit 127
    fi
}

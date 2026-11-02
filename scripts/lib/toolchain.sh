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

    # `cargo` honours `[profile.release] strip` by running `rust-objcopy` out of the *same*
    # toolchain, and on macOS the `rustc` component has been shipping that tool broken since 1.98:
    # it is linked against `@rpath/libLLVM.dylib`, its only `LC_RPATH` is `@loader_path/../lib`
    # (`<sysroot>/lib/rustlib/<triple>/lib`), and the dylib itself is installed one level up, in
    # `<sysroot>/lib`. dyld aborts the process before it starts, cargo downgrades that to a
    # `warning:` and links anyway, so a release build quietly ships binaries that still carry their
    # whole symbol table (`nekotui` was 2.6 MB and 21 000 symbols heavier than it should be, and it
    # looked like a clean build the whole time — iteration 68).
    #
    # This is an upstream packaging slip, not a layout to be worked around: `rust-lld`, in the same
    # directory, carries the extra `@loader_path/../../../` rpath that `rust-objcopy` is missing.
    # The repair is one symlink, so it is made here — once per toolchain, silently when the
    # toolchain is already sound. When it cannot be made (a read-only toolchain, a layout this does
    # not recognise), the build says what is wrong and keeps going: an unstripped binary still runs,
    # and refusing to build over a helper the compiler may not even call would be worse than a
    # bundle a few megabytes heavier.
    nekotui_repair_rust_objcopy() {
        [ "$(uname -s 2>/dev/null)" = Darwin ] || return 0
        nekotui_sysroot="$(dirname -- "$(dirname -- "$1")")"
        nekotui_objcopy=""
        for nekotui_candidate in "$nekotui_sysroot"/lib/rustlib/*/bin/rust-objcopy; do
            if [ -x "$nekotui_candidate" ]; then
                nekotui_objcopy="$nekotui_candidate"
                break
            fi
        done
        nekotui_objcopy_lib=""
        if [ -n "$nekotui_objcopy" ]; then
            nekotui_objcopy_lib="$(dirname -- "$(dirname -- "$nekotui_objcopy")")/lib"
            # Nothing to do when the dylib already resolves — a repaired toolchain, a fixed one, or
            # a static build (1.97.1 and older linked no LLVM at all, so they never had this bug).
            if [ ! -e "$nekotui_objcopy_lib/libLLVM.dylib" ] &&
                command -v otool >/dev/null 2>&1 &&
                otool -L "$nekotui_objcopy" 2>/dev/null | grep -q libLLVM; then
                if [ -f "$nekotui_sysroot/lib/libLLVM.dylib" ] &&
                    ln -sfn ../../../libLLVM.dylib "$nekotui_objcopy_lib/libLLVM.dylib" 2>/dev/null &&
                    "$nekotui_objcopy" --version >/dev/null 2>&1; then
                    echo "toolchain: rust-objcopy could not find libLLVM.dylib (packaged wrong upstream);" >&2
                    echo "           repaired its search path in $nekotui_sysroot — release binaries will be stripped" >&2
                else
                    echo "toolchain: rust-objcopy cannot load libLLVM.dylib. The toolchain itself was" >&2
                    echo "           packaged incorrectly upstream; nothing in this repository is wrong." >&2
                    echo "           Release binaries will be built and packaged WITHOUT stripping (a few MB" >&2
                    echo "           larger). The build continues. Repair it with:" >&2
                    echo "             ln -sfn ../../../libLLVM.dylib \"$nekotui_objcopy_lib/libLLVM.dylib\"" >&2
                fi
            fi
        fi
        unset nekotui_sysroot nekotui_objcopy nekotui_objcopy_lib nekotui_candidate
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
            nekotui_repair_rust_objcopy "$nekotui_pinned_cargo"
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
    unset -f nekotui_win_path_to_posix nekotui_repair_rust_objcopy 2>/dev/null || true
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

#!/bin/sh
# The shell every `just` recipe line runs under — see `set shell` in the justfile.
#
# `just` invokes it as `sh scripts/lib/just-shell.sh '<recipe line>'`, so all this does is put
# the toolchain on PATH (see `scripts/lib/toolchain.sh`) and then hand the line to the same
# `sh -cu` that the recipes were written for. That is what lets a recipe say `cargo build …`
# on a Windows host whose `just` was started with a PATH that predated the rustup install,
# while leaving the recipe body — and the behaviour on macOS and Linux — untouched.
set -eu

here="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
. "$here/toolchain.sh"

exec sh -cu "$1"

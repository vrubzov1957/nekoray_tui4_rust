#!/bin/sh
# Start the bundle with the restore policy set: the daemon this session installs will bring the
# previous runtime back after the machine restarts (`ADR-0166`).
#
# **Everything else is `start_nekotui.sh`**, which this delegates to instead of copying. One
# launcher, one place where the bundle is found and the development overrides are cleared; the
# variable below is the whole difference between the two scripts.
#
# What "sticky" means in practice, because the name promises more than a launch can: **this run
# restores nothing by itself.** A packaged run owns its runtime embedded and an embedded runtime dies
# with the process, so the restore is the daemon's. Press `d` in the session and the policy is
# recorded in the configuration; the daemon the login item starts — or the one `b` starts right now —
# is what brings the exits, the resolver and the tunnels back.
#
# The value is set unconditionally so that the file means what it says. A launch that wants the
# container half only runs `start_nekotui.sh` with `NEKOTUI_RESTORE=containers` in its environment.
set -eu

here="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
NEKOTUI_RESTORE=full
export NEKOTUI_RESTORE

# `sh <script>` rather than `<script>`: a bundle can arrive as a zip whose entries carry no execute
# bit, and a launcher that refuses to run because of a permission bit is not a launcher.
exec sh "$here/start_nekotui.sh" "$@"

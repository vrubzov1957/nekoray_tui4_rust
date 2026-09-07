# ADR-0018: Stable daemon entrypoint for development and versioned installs

Status: Accepted  
Date: 2026-09-07

## Context

Service installation was resolved from `std::env::current_exe()` by assuming `nekotuid` was a
sibling of the running `nekotui` binary. That assumption is true for a completed release bundle but
not for `cargo run -p nekotui`: Cargo only builds the selected package, so `target/debug/nekotuid`
may not exist. A second mismatch exists in development: a daemon started by launchd/systemd must use
the same isolated `NEKOTUI_HOME` and pinned sing-box path as the interactive TUI, otherwise the
engine handoff cannot discover the daemon it just started.

Versioned user installs also need a stable service target. Registering a raw
`versions/<version>/nekotuid` path makes an installed service silently stay on an old release after
the `current` pointer changes.

## Decision

1. `neko-platform::service::default_daemon_exe` accepts the explicit, validated
   `NEKOTUI_DAEMON_EXE` entrypoint and otherwise falls back to a real sibling `nekotuid` binary.
   Service installation still requires an absolute existing file before any OS service definition is
   written.
2. `just run`, `just run-embedded`, `just run-daemon`, and therefore `just dev` use `scripts/run-dev.sh`.
   The script incrementally builds `nekotuid` before launching the TUI/foreground daemon. On Linux/macOS it also creates an
   executable dev daemon launcher under `target/nekotui-dev/bin/` which re-establishes the same
   isolated dev home and pinned sing-box path when started by the service manager.
3. Unix release installers keep versioned application payloads, but the generated stable launchers
   export `NEKOTUI_DAEMON_EXE` pointing at the stable `nekotuid` launcher. Existing service
   definitions are refreshed on reinstall/upgrade so they follow the `current` version pointer.
4. Release packaging always ships a prebuilt `nekotuid`; end-user install scripts never compile Rust
   or fetch an unreviewed daemon at install time.
5. `nekotuid service install` delegates to the same platform service action used by the TUI so CLI
   and TUI installation cannot diverge on autostart or daemon-entrypoint resolution.

## Consequences

`just dev` remains an interactive run path rather than a verification gate, but service installation
is now a supported part of that run path instead of depending on a previous workspace build. Unix
release upgrades no longer pin the background service to an obsolete version directory. The stable
launcher adds one intentional indirection, which is preferable to copying binaries into service
manager directories or teaching the application to invoke Cargo dynamically.

Windows keeps the packaged sibling executable contract in this slice; its release installer still
ships `nekotuid.exe`, but the stable Task Scheduler launcher/update migration needs native Windows
validation before adopting the same indirection there.

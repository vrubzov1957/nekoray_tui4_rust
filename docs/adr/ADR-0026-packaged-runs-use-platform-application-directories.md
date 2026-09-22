# ADR-0026: Packaged runs store state in the platform application directories

Status: Accepted  
Date: 2026-09-22

## Context

ADR-0025 decision 4 gave `just run-package` its own `target/package-home` and recreated ADR-0018's
daemon launcher under `target/nekotui-package/bin/`, so a packaged run would never mix state with
`just dev` or with an installed release. Both paths sit inside the build tree, and that turned out to
be the wrong place for anything the user expects to keep:

- `target/` is a build output. `cargo clean`, `just clean` and a plain `rm -rf target` all remove it,
  and the user reported exactly that: a packaged session's catalog, configuration, servers and
  profiles were gone the next time the bundle was started. The database, the configuration file and
  the logs had all lived under `target/package-home`.
- A background service installed from a packaged run registered
  `target/nekotui-package/bin/nekotuid`. Removing `target/` therefore broke the installed service
  permanently, and nothing regenerated the launcher: it was written only by `scripts/run-package.sh`.
  A launcher that protects a service against `dist/` being replaced but not against `target/` being
  removed protects against the less likely of the two events.

A second, independent defect was exposed by the same removal. `AppConfig::store` never created its
own directory, and `AppPaths::ensure` runs at process start only. The export path re-reads the
settings much later — `AppControl::export_json_v1` embeds `AppConfig::load_or_create(..)` into the
backup — so a running process whose configuration directory had been deleted underneath it failed
with `config filesystem operation failed / No such file or directory (os error 2)` instead of
writing a fresh default configuration. Pressing `E` in a packaged session produced exactly that
error, while `just dev` did not reproduce it because its `target/dev-home` still existed.

## Decision

1. `scripts/run-package.sh` and `scripts/run-package.ps1` no longer override `NEKOTUI_HOME`. They
   clear it, so a packaged run resolves the same per-OS directories an installed release resolves:
   `~/Library/Application Support/NekoTUI` and `~/Library/Logs/NekoTUI` on macOS, the
   `$XDG_CONFIG_HOME` / `$XDG_DATA_HOME` / `$XDG_STATE_HOME` triple on Linux, and
   `%APPDATA%\NekoTUI` / `%LOCALAPPDATA%\NekoTUI` on Windows. Nothing the user keeps is written into
   the build tree, so `rm -rf target` and `just clean` are safe.
2. `scripts/run-package.sh` no longer generates a daemon launcher and no longer sets
   `NEKOTUI_DAEMON_EXE`; it clears an inherited value, exactly as the Windows script already did. The
   packaged daemon is a sibling of `nekotui`, discovers the bundle's `bin/sing-box` and `bin/xray`
   through the sibling/`bin` resolution in `SingBoxResolver`/`XrayResolver`, and resolves the same
   platform directories on its own, so a wrapper has nothing left to pin. A service installed from a
   packaged run now registers the bundle's own `nekotuid`. ADR-0018's stable launcher keeps its
   purpose on the development path (`scripts/run-dev.sh`), where it is genuinely required because
   `target/debug/nekotuid` cannot find `target/nekotui-tools/bin/*` on its own.
3. `just dev` deliberately keeps `target/dev-home`. A development sandbox is meant to be disposable
   and must not overwrite a real installation, so the two paths intentionally differ: `dev` is
   isolated and lossy, `run-package` is the installed-user behaviour.
4. `AppConfig::store` creates its configuration directory (and re-applies the owner-only mode on
   Unix) before writing, so every caller is safe even when `AppPaths::ensure` ran long ago. The
   duplicated private-directory helper moves to `neko_platform::paths::set_private_dir`, which the
   configuration and transfer writers now share.

## Consequences

A packaged run and an installed release share one set of platform directories. That is the intended
semantics — `just run-package` now reproduces what a user of the published archive gets, including
where the state lives — but it also means a packaged test session reads and writes the same catalog
as an installation of the same application on that machine. Developers who want a throwaway
environment use `just dev`, which remains isolated under `target/dev-home`.

The bundle itself is still a build output: `dist/<platform>/` is replaced by the next `just package`
and must exist for the staged binaries and the installed service entrypoint to resolve. What changed
is that no *user data* depends on the build tree any more.

`just clean` now also removes `target/dev-home` and the retired `target/package-home` /
`target/nekotui-package` directories, and `scripts/verify-static.py` asserts that neither packaged
run script reintroduces a `NEKOTUI_HOME` override.

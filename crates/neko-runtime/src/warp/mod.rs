//! The WARP subsystem's runtime half (handbook §4, W-1 and W-2).
//!
//! # What is here, and what is not
//!
//! **W-1** brought the account file and the registration client. **W-2** brings the sidecar: the
//! resolver that finds `usque`, the compile-time variant table, the rendered `config.json`, the process
//! that runs it, and the probe that decides whether traffic is really going through the tunnel. What
//! remains is W-3 — `WarpService` in the control layer, the `warp_state` table, and the `w`/Primary
//! algorithm — and W-4/W-5 after that.
//!
//! # The four rules this module exists to hold
//!
//! **Secrets live in one file.** [`account::AccountStore`] writes the legacy `account.json` to exactly
//! one path, at mode `0600`; it is not in `SQLite`, a backup, an export, an event or an API response
//! (rule §22.11). The credential *type* is [`neko_domain::MasqueAccount`], whose `Debug` and `Display`
//! are written by hand and print `<redacted>` for both secrets (rule §22.12).
//!
//! **Everything that could carry a secret passes through [`redact::redact`].** One function, four
//! fixtures, one boundary — handbook §15.2 asks for a rule that is *testable*, and a rule that lives in
//! review comments is not.
//!
//! **The engine's config outlives nothing.** [`spec::write_config`] writes the private key to disk
//! before the spawn, and [`engine::RunningWarp`] removes it on every exit including the error paths
//! (handbook §13.4).
//!
//! **`Up` is never claimed from a listening port.** [`engine::RunningWarp::wait_ready`] answers
//! "alive and bound"; [`probe::probe`] answers "tunnelled"; the phase that means `Up` requires both
//! (rule §22.18, and the same discipline as `ADR-0037`/`0052`).
//!
//! # The variant table lists transports, and the probe decides
//!
//! [`variants::VARIANTS`] holds the two transports the pinned engine documents, `h3` and `h2`
//! (`ADR-0083`). Whether the **network** lets either of them through is a runtime fact, and it is the
//! probe — not the table — that turns a bound-but-silent sidecar into `Up` (rule §22.18).
//! `warp_state.last_ok_variant` is written only by a probe that saw `warp=on`. See `ADR-0079` for why
//! a variant is a transport and not a host, and iteration 27's live measurement in
//! `warp-w0-findings.md` for why the table is no longer gated on a compile-time probe.

pub mod account;
pub mod decoy;
pub mod engine;
pub mod probe;
pub mod profile;
pub mod profile_store;
pub mod redact;
pub mod register;
pub mod resolver;
pub mod sni;
pub mod spec;
pub mod variants;
pub mod wgconf;
pub mod xray_masque;
pub mod xray_wg;

pub use account::AccountStore;
pub use decoy::{DecoyPart, NoiseEntry, WarpDecoy, noise_entries};
pub use engine::{
    LOG_NAME, RunningWarp, WarpRuntimePaths, ephemeral_loopback_port, sweep_all, sweep_orphans,
};
pub use probe::{parse_trace, probe};
pub use profile::{
    MASQUE_DIAL_PORT, WarpAttempt, WarpSecrets, WireGuardMaterial, attempts_for, dial_endpoint,
    without_quic_over_hop,
};
pub use profile_store::ProfileStore;
pub use redact::redact;
pub use register::{RegisterOptions, register, register_wg};
// Deprecated for one release: `UsqueInfo`/`UsqueResolver` stay reachable so the rollback wiring in
// the binaries compiles without a path change (`ADR-0203`).
#[allow(deprecated)]
pub use resolver::{UsqueInfo, UsqueResolver};
pub use sni::{DEFAULT_MASQUE_SNI, SniChoice, SniInputs, SniSource};
// The deprecated `usque` renderer stays re-exported for one release so the rollback path is reachable
// through the same name it had (`ADR-0203`).
#[allow(deprecated)]
pub use spec::{WarpLaunch, render, render_for};
pub use variants::{VARIANTS, WarpTransport, WarpVariant, variants_for};
pub use wgconf::{WgImport, WgRegistration};

/// Test-only: build a `SecretString` for a fixture account.
///
/// A function rather than an import because `SecretString` is `neko_domain`'s, not this module's, and
/// three test modules each needing a two-line wrapper is a wrapper that eventually gets inlined into
/// a field assignment and bypasses whatever check it stood for.
#[cfg(test)]
fn secret(text: &str) -> neko_domain::SecretString {
    neko_domain::SecretString::new(text)
}

/// Test-only: write a stand-in for the `usque` binary and return its path.
///
/// Shared because "a fake engine" is needed by the resolver's version parsing, by the engine's
/// lifecycle tests and by anything added later that has to start a process. It writes a shell (or
/// batch) script, so it is portable to whatever shell the host has and needs no build step.
#[cfg(test)]
fn fake_usque(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).expect("the fake engine's directory");
    let path = dir.join(if cfg!(windows) { "usque.cmd" } else { "usque" });
    let script = if cfg!(windows) {
        format!("@echo off\r\n{body}\r\n")
    } else {
        format!("#!/bin/sh\n{body}\n")
    };
    std::fs::write(&path, script).expect("the fake engine");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("the fake engine must be executable");
    }
    path
}

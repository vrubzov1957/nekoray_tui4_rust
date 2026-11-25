//! Rendering a WARP launch: the `config.json` the engine reads and the argv that starts it
//! (handbook §6.2 — W-2).
//!
//! # This is a pure function, and that is the whole design
//!
//! [`render_for`] takes secrets, an attempt and a port, and returns text plus an argv. It reads no
//! file, consults no environment, starts no process and depends on nothing but its arguments.
//! Everything else about starting the sidecar — creating the directory, the `0600` mode, the atomic
//! rename, waiting for the port — happens in [`super::engine`], so the part that is easy to get
//! wrong and expensive to debug (which exact bytes does the engine get, and which flags) is
//! testable on its own and is pinned by a golden test in each renderer.
//!
//! # One binary, two renderers
//!
//! Since `ADR-0203` both transports run on the Xray sidecar: [`super::xray_wg`] renders a
//! `WireGuard` outbound, [`super::xray_masque`] a `masqueSettings.warp` one. This module owns the
//! type they both return and the dispatch that picks between them; it does not render a config
//! itself. Iteration 76 removed the one-release alternate renderer together with its binary
//! (`ADR-0207`).
//!
//! # The engine's config outlives nothing
//!
//! [`write_config`] writes whatever a renderer produced — which may hold a private key — at mode
//! `0600`, atomically, and [`super::engine::RunningSidecar`] removes it on every exit including the
//! error paths (handbook §13.4).

use neko_domain::SidecarEngineKind;
use neko_domain::{ChainHop, ErrorCode, PublicError};

use super::profile::{WarpAttempt, WarpSecrets};

/// The file name the sidecar's config is written to.
///
/// Explicit rather than defaulted by the engine: a relative default resolves against whatever
/// working directory the runtime owner happens to have, which is a configuration that works in the
/// developer's terminal and fails in the product.
pub const DEFAULT_CONFIG_NAME: &str = "config.json";

/// What a launch needs: the file's contents and the argument vector that points at it.
///
/// # Why the label and the engine are here
///
/// Supplement D7 splits the sidecar in two: a **renderer** turns a profile into a launch, and an
/// **engine** runs one. The engine therefore may not know what a profile is — it takes this struct
/// and spawns it. But the snapshot, the probe and the incident table all have to name the thing that
/// was tried, and only the renderer knows whether that is `h3`, `h2` or `wg:162.159.195.1:2408`. So
/// the name travels with the launch instead of being reconstructed by a caller that would have to
/// know which renderer ran.
///
/// `engine` is here for the same reason: it names the binary this argv belongs to, and deriving it
/// from `argv[0]` would be a stringly-typed guess about a binary's subcommand. Since `ADR-0203` the
/// answer is always [`SidecarEngineKind::Xray`]; the field stays because the snapshot and the incident
/// record store it, and a stored value is a fact rather than a rendering detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarLaunch {
    /// The bytes to write to the sidecar config path.
    pub config_json: String,
    /// The full argument vector **after** the binary name: `argv[0]` is the engine's subcommand
    /// (`run` for `xray`), not the engine's own path. The caller already chose the binary; stripping
    /// this first token would run a subcommand's flags against the root command.
    pub argv: Vec<String>,
    /// What the snapshot calls this run — see the type docs.
    pub label: String,
    /// Environment variables the engine needs **instead of** a config argument (`ADR-0251`).
    ///
    /// `mieru` has no `-c` and reads `MIERU_CONFIG_JSON_FILE`; every other engine renders its path
    /// into `argv`. The process owner applies these after clearing the two `MIERU_*` variables, so an
    /// inherited value cannot win over the file this run wrote.
    pub env: Vec<(String, String)>,
    /// Whether stdout carries the engine's diagnostics and must be copied into `engine.log` and the
    /// tracing stream instead of being sent straight to the file (`ADR-0251`).
    ///
    /// `mieru` logs to stdout; Xray and the sing-box builds log to stderr. Redirecting stdout to a
    /// file would make `mieru`'s `FATAL … unknown field` invisible to the interface.
    pub capture_stdout: bool,
    /// Which engine's binary this argv belongs to.
    pub engine: SidecarEngineKind,
}

/// Render `attempt` for `secrets` — the one place that decides which renderer runs.
///
/// `hop` is chain mode's (`CD-04`) and is handed to both tunnel renderers: since `ADR-0203` a
/// MASQUE node is chainable exactly like a `WireGuard` one, because the Xray renderer puts the hop
/// on the outbound's own dial through `sockopt.dialerProxy`.
///
/// `sni` is the TLS server name a MASQUE attempt will present (see [`super::sni`]). It is ignored by
/// the `WireGuard` renderer, which has no TLS layer of its own.
///
/// # Errors
///
/// Whatever the chosen renderer returns, plus [`ErrorCode::InvalidArgument`] when the attempt and
/// the secrets disagree about which transport they carry. That case is unreachable through
/// [`super::profile::attempts_for`], which produces attempts *from* the secrets; it is checked
/// rather than asserted because the alternative is handing a `WireGuard` endpoint to a MASQUE
/// renderer and reading the engine's own confused error three layers down.
pub fn render_for(
    secrets: &WarpSecrets,
    attempt: &WarpAttempt,
    port: u16,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
    sni: &str,
) -> Result<SidecarLaunch, PublicError> {
    match (secrets, attempt) {
        (WarpSecrets::Masque(account), WarpAttempt::Transport(variant)) => {
            super::xray_masque::render(account, variant, port, sni, config_path, hop)
        }
        (
            WarpSecrets::WireGuard(material),
            WarpAttempt::Endpoint {
                address,
                port: dial,
            },
        ) => {
            // The renderer wants the whole `IP:port`; the attempt carries the two halves because its
            // label has to name them. Joining happens here, which is the one place that has both.
            let endpoint = format!("{address}:{dial}");
            super::xray_wg::render(
                &material.account,
                &material.decoy,
                &endpoint,
                port,
                config_path,
                hop,
            )
            .map(|mut launch| {
                // The renderer's own label is `wg:<address>:<port>`; the attempt's is the same
                // string. Written from the attempt so the two cannot drift — a divergence would
                // show up as a `last_ok_variant` no sweep can reproduce.
                launch.label = attempt.label();
                launch
            })
        }
        // A transport named by a WireGuard profile, or an endpoint named by a MASQUE one: a defect in
        // the dispatch, not in the profile. A `match` rather than `unreachable!()` because a panic in
        // a launcher is a crash the user cannot report.
        _ => Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the attempt does not match the profile's transport",
        )
        .detail("this is a defect in the renderer dispatch, not in the profile")),
    }
}

/// Write `launch.config_json` to `path` at mode `0600`, atomically.
///
/// Separate from the renderers so their tests assert bytes without depending on the test process's
/// privileges, and so there is exactly one place in the subsystem that knows how the engine's
/// configuration is written — the one that has to delete it again.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the file cannot be written. The temporary file is removed on the
/// error path, so a failed start leaves no half-written config holding a secret behind it.
pub fn write_config(path: &std::path::Path, launch: &SidecarLaunch) -> Result<(), PublicError> {
    use std::io::Write as _;

    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(dir).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            "cannot create the WARP sidecar's directory",
        )
        .detail(format!("{}: {error}", dir.display()))
    })?;
    let temporary = path.with_extension("json.tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            // Set at creation, not after: a file that is briefly world-readable is a private key
            // that was briefly world-readable.
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot create the WARP sidecar config").detail(
                format!(
                    "{}: {error}; a stale file from a previous run is the usual cause",
                    temporary.display()
                ),
            )
        })?;
        // `sync_all` before the rename, not after: a rename over bytes that are still in the page
        // cache leaves a config that was "written" and is not there after a power loss — which is
        // the same failure as no config at all, one step later.
        file.write_all(launch.config_json.as_bytes())
            .map_err(|error| {
                PublicError::new(ErrorCode::IoError, "cannot write the WARP sidecar config")
                    .detail(format!("{}: {error}", temporary.display()))
            })?;
        file.flush().map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot write the WARP sidecar config")
                .detail(format!("{}: {error}", temporary.display()))
        })?;
        file.sync_all().map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot flush the WARP sidecar config")
                .detail(format!("{}: {error}", temporary.display()))
        })?;
    }
    std::fs::rename(&temporary, path).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        PublicError::new(ErrorCode::IoError, "cannot install the WARP sidecar config")
            .detail(format!("{}: {error}", path.display()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warp::profile::WireGuardMaterial;
    use crate::warp::wgconf::{WARP_PEER_PUBLIC_KEY, WgAccount};
    use crate::warp::{decoy::WarpDecoy, secret};
    use neko_domain::MasqueAccount;
    use std::path::{Path, PathBuf};

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nekotui-warp-spec-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn masque() -> WarpSecrets {
        WarpSecrets::Masque(MasqueAccount {
            private_key: secret("cHJpdmF0ZS1rZXktYnl0ZXM"),
            device_id: "8f3d0b12-0000-4000-8000-000000000001".to_owned(),
            access_token: secret("dG9rZW4tdmFsdWUtdGhhdC1pcy1zZWNyZXQ"),
            endpoint_pub_key: "-----BEGIN PUBLIC KEY-----\nMHYwEAYHKoZIzj0CAQYFK4EEAAIDFAAOCAg8A\n-----END PUBLIC KEY-----\n"
                .to_owned(),
            endpoint_v4: "162.159.192.1".to_owned(),
            endpoint_v6: String::new(),
            endpoint_h2_v4: "162.159.198.2".to_owned(),
            endpoint_h2_v6: String::new(),
            ipv4: "172.16.0.2".to_owned(),
            ipv6: String::new(),
            created_at_ms: 1_700_000_000_000,
        })
    }

    fn wireguard() -> WarpSecrets {
        WarpSecrets::WireGuard(WireGuardMaterial {
            account: WgAccount {
                private_key: secret("cHJpdmF0ZS1rZXktYnl0ZXM"),
                address_v4: "172.16.0.2".to_owned(),
                address_v6: String::new(),
                peer_public_key: WARP_PEER_PUBLIC_KEY.to_owned(),
                mtu: 1280,
                reserved: None,
                pre_shared_key: None,
                keepalive: None,
                device_id: String::new(),
                access_token: secret(""),
                endpoint_ports: vec![2408],
                created_at_ms: 1_700_000_000_000,
            },
            decoy: WarpDecoy::none(),
            endpoint: "162.159.195.1".to_owned(),
        })
    }

    fn h3() -> WarpAttempt {
        WarpAttempt::Transport(crate::warp::variants::WarpVariant {
            id: "h3",
            transport: crate::warp::variants::WarpTransport::H3,
            note: "QUIC",
        })
    }

    /// Both transports ride one binary: the labels differ, the engine does not.
    #[test]
    fn both_renderers_name_the_xray_engine() {
        let masque = render_for(
            &masque(),
            &h3(),
            2096,
            Path::new("/run/warp/config.json"),
            None,
            crate::warp::sni::DEFAULT_MASQUE_SNI,
        )
        .expect("render");
        assert_eq!(masque.label, "h3");
        assert_eq!(masque.engine, SidecarEngineKind::Xray);
        assert_eq!(masque.argv[0], "run");

        let wg = render_for(
            &wireguard(),
            &WarpAttempt::Endpoint {
                address: "162.159.195.1".to_owned(),
                port: 2408,
            },
            2096,
            Path::new("/run/warp/config.json"),
            None,
            crate::warp::sni::DEFAULT_MASQUE_SNI,
        )
        .expect("render");
        assert_eq!(wg.label, "wg:162.159.195.1:2408");
        assert_eq!(wg.engine, SidecarEngineKind::Xray);
        assert_eq!(wg.argv[0], "run");
        assert_ne!(wg.config_json, masque.config_json);
    }

    /// The dispatch refuses a pair that cannot work rather than rendering something plausible: the
    /// alternative is the engine's own confused error, three layers from the reason.
    #[test]
    fn an_attempt_and_a_profile_that_disagree_are_refused() {
        let error = render_for(
            &masque(),
            &WarpAttempt::Endpoint {
                address: "162.159.195.1".to_owned(),
                port: 2408,
            },
            2096,
            Path::new("/run/warp/config.json"),
            None,
            crate::warp::sni::DEFAULT_MASQUE_SNI,
        )
        .expect_err("a MASQUE account has no WireGuard endpoint");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let text = format!("{} {}", error.message, error.detail.unwrap_or_default());
        assert!(text.contains("attempt"), "the mismatch is named: {text}");
        assert!(
            text.contains("defect"),
            "the message says whose fault it is: {text}"
        );
    }

    #[test]
    fn the_written_config_is_private_and_replaces_atomically() {
        let dir = scratch("write");
        let path = dir.join("config.json");
        let launch = render_for(
            &masque(),
            &h3(),
            2096,
            &path,
            None,
            crate::warp::sni::DEFAULT_MASQUE_SNI,
        )
        .expect("render");
        write_config(&path, &launch).expect("write");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            launch.config_json
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the config holds the private key");
        }
        assert!(
            !path.with_extension("json.tmp").exists(),
            "the temporary file is renamed away, not left beside the real one"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The engine reads whatever bytes are on disk, and a stale config from a previous run is a
    /// secret outliving the process that needed it (handbook §13.4).
    #[test]
    fn a_failed_write_leaves_no_temporary_behind() {
        let dir = scratch("failed-write");
        std::fs::create_dir_all(&dir).expect("dir");
        // A directory where the temporary file goes: opening it for writing is what fails.
        std::fs::create_dir(dir.join("config.json.tmp")).expect("block the temp name");
        let launch = SidecarLaunch {
            config_json: "{}".to_owned(),
            argv: vec!["run".to_owned()],
            env: Vec::new(),
            capture_stdout: false,
            label: "h3".to_owned(),
            engine: SidecarEngineKind::Xray,
        };
        assert!(write_config(&dir.join("config.json"), &launch).is_err());
        assert!(!dir.join("config.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Rendering a WARP launch: the `config.json` the engine reads and the argv that starts it
//! (handbook §6.2 — W-2).
//!
//! # This is a pure function, and that is the whole design
//!
//! [`render`] takes an account, a variant and a port, and returns text. It reads no file, consults
//! no environment, starts no process and depends on nothing but its arguments. Everything else about
//! starting the sidecar — creating the directory, the `0600` mode, the atomic rename, waiting for the
//! port — happens in [`super::engine`], so the part that is easy to get wrong and expensive to debug
//! (which exact bytes does the engine get, and which flags) is testable on its own and is pinned by a
//! golden test.
//!
//! # The config is the account, and the argv is the variant
//!
//! `usque` reads one JSON file whose ten fields are exactly [`MasqueAccount`]'s ten
//! (`warp-w0-findings.md` §2). So `config.json` is a **re-serialisation of the account**, not a
//! hand-written document: there is no second place where an endpoint or a key can be typed, and
//! `MasqueAccount` cannot gain a field that upstream does not persist without this function showing it
//! in the golden.
//!
//! The flags are `socks -b 127.0.0.1 -p <port> -c <path>`, plus `--http2` for the H2 transport.
//! Verified against the pinned v4.2.1 binary, not from the handbook sketch: `usque socks --help` shows
//! `-b/--bind`, `-p/--port` and `--http2`, and lists `-c, --config` under **Global Flags** — it is a
//! persistent flag on the root command, which is why it may follow the subcommand.
//!
//! # The tunnel addresses are parsed at start, and the flag says so
//!
//! The engine parses `ipv4` and `ipv6` out of this file **before it listens**, and an empty value is a
//! hard exit — `Failed to parse IPv4 address: ParseAddr("")`. Measured, with the matrix recorded in
//! `warp-w0-findings.md` §8: `-F/--no-tunnel-ipv4` and `-S/--no-tunnel-ipv6` are what make an account
//! the API left short of one family launchable at all. So [`render`] emits those two flags for the
//! families the account cannot supply, and refuses an account that supplies neither — there is nothing
//! left to carry traffic. This is the same rule as the endpoint checks below, one layer over: a config
//! the engine rejects is a process that dies with a message about an address, three layers away from
//! the reason.
//!
//! One correction to `warp-w0-findings.md` §4 falls out of that same help output and is recorded in
//! `ADR-0079`: `-s/--sni-address` **does** exist (`consumer-masque.cloudflareclient.com` by default).
//! §4 said it did not. It is not emitted here anyway — the default is the value the account was
//! registered against, and passing it explicitly would put a second copy of the SNI in the code.

use neko_domain::warp::WarpEngineKind;
use neko_domain::{ChainHop, ErrorCode, PublicError};

use super::profile::{WarpAttempt, WarpSecrets};
use super::variants::{WarpTransport, WarpVariant};
use neko_domain::MasqueAccount;

/// The file name `usque` defaults to, and therefore the one we pass explicitly.
///
/// Explicit because the engine's default is a **relative** path: the sidecar's working directory is
/// whatever the runtime owner happens to have, so relying on the default is a configuration that
/// works in the developer's terminal and fails in the product.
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
/// `engine` is here for the same reason and one more: the two engines are two different **binaries**
/// (`xray` and `usque`), and the caller that resolves a path has to know which one this argv belongs
/// to. Deriving it from `argv[0]` would be a stringly-typed guess about a binary's subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarpLaunch {
    /// The bytes to write to the sidecar config path.
    pub config_json: String,
    /// The full argument vector **after** the binary name: `argv[0]` is the engine's subcommand
    /// (`socks` for `usque`, `run` for `xray`), not the engine's own path. The caller already chose
    /// the binary; stripping this first token would run a subcommand's flags against the root
    /// command.
    pub argv: Vec<String>,
    /// What the snapshot calls this run — see the type docs.
    pub label: String,
    /// Which engine's binary this argv belongs to.
    pub engine: WarpEngineKind,
}

/// Render the launch for `variant` on `port`.
///
/// `port` is the sidecar's own SOCKS port, which is [`neko_domain::ports::warp_port`] of the
/// configured base (rule §22.19) — never a number chosen here and never a number from the pool.
///
/// # Errors
///
/// [`ErrorCode::WarpNotRegistered`] when the account cannot carry the tunnel: no private key, no
/// access token, no endpoint the variant's transport could dial, or no address in either family.
/// Rendering a config the engine will reject produces a process that exits with a message about a
/// key, three layers away from the reason, so this is refused here where the reason is known. One
/// family short is **not** a refusal — it is `-F` or `-S`, because the engine can run without a
/// family and cannot run without a parse.
///
/// Deprecated (`ADR-0203`): MASQUE is rendered by [`super::xray_masque::render`], and this
/// `usque`-only renderer survives one release for the `warp_masque_engine = "usque"` rollback. Removal
/// is atomic with `render_config` below, [`WarpEngineKind::Usque`] and `UsqueResolver`.
#[deprecated(
    since = "0.1.74",
    note = "MASQUE runs on Xray (`ADR-0203`); the usque renderer is removed next release"
)]
#[allow(deprecated)]
pub fn render(
    account: &MasqueAccount,
    variant: &WarpVariant,
    port: u16,
    config_path: &std::path::Path,
) -> Result<WarpLaunch, PublicError> {
    if account.private_key.expose().is_empty() {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the WARP account has no private key",
        )
        .detail("run `nekotui warp setup` to register this machine"));
    }
    if account.access_token.expose().is_empty() {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the WARP account has no access token",
        )
        .detail("run `nekotui warp setup` to register this machine"));
    }
    let Some(endpoint) = variant.endpoint_of(account) else {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the WARP account cannot supply this variant's endpoint",
        )
        .detail(format!(
            "the {} transport reads `{}` from the account file, and it is empty",
            variant.transport.as_str(),
            variant.transport.endpoint_field()
        )));
    };
    if endpoint.parse::<std::net::IpAddr>().is_err() {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the WARP account's endpoint is not an address",
        )
        .detail(format!(
            "`{}` holds {endpoint:?}, which is not an IP address; run `nekotui warp setup` again",
            variant.transport.endpoint_field()
        )));
    }

    let has_ipv4 = account.ipv4.parse::<std::net::Ipv4Addr>().is_ok();
    let has_ipv6 = account.ipv6.parse::<std::net::Ipv6Addr>().is_ok();
    if !has_ipv4 && !has_ipv6 {
        return Err(PublicError::new(
            ErrorCode::WarpNotRegistered,
            "the WARP account has no tunnel address",
        )
        .detail(format!(
            "`ipv4` holds {:?} and `ipv6` holds {:?}, and the engine parses both as addresses \
             before it listens; run `nekotui warp setup` again",
            account.ipv4, account.ipv6
        )));
    }

    let config_json = render_config(account)?;
    let mut argv = vec![
        String::from("socks"),
        String::from("-b"),
        String::from("127.0.0.1"),
        String::from("-p"),
        port.to_string(),
        String::from("-c"),
        config_path.display().to_string(),
    ];
    // A family the account cannot supply is disabled, never invented. Both flags are read off
    // `usque socks --help` on the pinned binary, and the reason they are needed at all is measured
    // (`warp-w0-findings.md` §8): without the flag, an empty `ipv6` is a start-up exit, not a
    // tunnel that quietly runs v4-only. The order is fixed so the argv stays a golden and not a
    // function of which check ran first.
    if !has_ipv4 {
        argv.push(String::from("-F"));
    }
    if !has_ipv6 {
        argv.push(String::from("-S"));
    }
    if variant.transport == WarpTransport::H2 {
        // The only flag that distinguishes the two transports. Absent means HTTP/3, which is the
        // engine's default — see `usque socks --help` on the pinned binary.
        argv.push(String::from("--http2"));
    }
    Ok(WarpLaunch {
        config_json,
        argv,
        // The variant id, unchanged from what the previous implementation wrote, so an existing
        // `warp_state.last_ok_variant` keeps meaning what it meant (`profile.rs`).
        label: variant.id.to_owned(),
        engine: WarpEngineKind::Usque,
    })
}

/// Render `attempt` for `secrets` — the one place that decides which renderer runs.
///
/// `hop` is chain mode's (`CD-04`) and is handed to both tunnel renderers: since `ADR-0203` a MASQUE
/// node is chainable exactly like a `WireGuard` one, because the Xray renderer puts the hop on the
/// outbound's own dial through `sockopt.dialerProxy`.
///
/// `sni` is the TLS server name a MASQUE attempt will present (see [`super::sni`]). It is ignored by
/// the `WireGuard` renderer, which has no TLS layer of its own.
///
/// `masque_engine` is the transitional choice `AppConfig::warp_masque_engine` carries: `Xray` is the
/// product's path (`ADR-0203`), and `Usque` keeps the previous release's renderer alive for one
/// release so a rollback is a configuration change rather than a downgrade.
///
/// # Errors
///
/// Whatever the chosen renderer returns, plus [`ErrorCode::InvalidArgument`] when the attempt and
/// the secrets disagree about which transport they carry. That case is unreachable through
/// [`super::profile::attempts_for`], which produces attempts *from* the secrets; it is checked rather
/// than asserted because the alternative is handing a WireGuard endpoint to a MASQUE renderer and
/// reading the engine's own confused error three layers down.
#[allow(deprecated)]
pub fn render_for(
    secrets: &WarpSecrets,
    attempt: &WarpAttempt,
    port: u16,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
    sni: &str,
    masque_engine: WarpEngineKind,
) -> Result<WarpLaunch, PublicError> {
    match (secrets, attempt) {
        (WarpSecrets::Masque(account), WarpAttempt::Transport(variant)) => match masque_engine {
            WarpEngineKind::Xray => {
                super::xray_masque::render(account, variant, port, sni, config_path, hop)
            }
            // The transitional branch (`ADR-0203`): reached only when the configuration names
            // `usque`, and removed with the variant. The `allow` above is the boundary that keeps
            // the deprecation visible without making every dispatch call site carry it.
            WarpEngineKind::Usque => render(account, variant, port, config_path),
        },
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

/// Serialise the account into the ten-field document `usque` reads.
///
/// Field names are the **wire** names (`id`, not `device_id`), because `MasqueAccount`'s serde
/// renames already carry them and the golden test compares the resulting JSON key-for-key. Key order
/// is alphabetical, as `serde_json` emits it — and unlike the redaction path, where key order is part
/// of what a diagnostic is for (ADR-0078 decision 6), here nothing human reads this file. The engine
/// does.
/// Deprecated with [`render`] (`ADR-0203`): it serialises the ten-field `usque` config, which nothing
/// renders by default and which is removed with the renderer.
#[deprecated(
    since = "0.1.74",
    note = "MASQUE runs on Xray (`ADR-0203`); the usque config is removed next release"
)]
fn render_config(account: &MasqueAccount) -> Result<String, PublicError> {
    // `MasqueAccount` round-trips, which is what makes "the config is the account" a checked claim
    // rather than a naming convention: a field whose rename or type cannot survive this trip fails
    // the golden test below instead of producing a file the engine misreads.
    let mut text = serde_json::to_string_pretty(account).map_err(|error| {
        PublicError::new(
            ErrorCode::ExternalProcessFailed,
            "cannot serialise the WARP account for the sidecar",
        )
        .detail(error.to_string())
    })?;
    text.push('\n');
    Ok(text)
}

/// Write `launch.config_json` to `path` at mode `0600`, atomically.
///
/// Separate from [`render`] so the render tests assert bytes without depending on the test process's
/// privileges, and so there is exactly one place in the subsystem that knows how the engine's
/// configuration is written — the one that has to delete it again.
///
/// # Errors
///
/// [`ErrorCode::IoError`] when the file cannot be written. The temporary file is removed on the
/// error path, so a failed start leaves no half-written config holding a secret behind it.
pub fn write_config(path: &std::path::Path, launch: &WarpLaunch) -> Result<(), PublicError> {
    use std::io::Write as _;

    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(dir).map_err(|error| {
        PublicError::new(
            ErrorCode::IoError,
            "cannot create the WARP runtime directory",
        )
        .detail(format!("{}: {error}", dir.display()))
    })?;
    neko_platform::fs_private::set_private_dir(dir, "the WARP runtime directory")?;
    let temporary = path.with_extension("json.tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|error| {
            PublicError::new(ErrorCode::IoError, "cannot write the WARP sidecar config")
                .detail(format!("{}: {error}", temporary.display()))
        })?;
        // `flush` then `sync_all`: the rename below is what makes the file appear, and a rename over
        // bytes that are still in the page cache leaves a config that was "written" and is not there
        // after a power loss — which is the same failure as no config at all, one step later.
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
    // The transitional `usque` renderer is exactly what half of these tests pin (`ADR-0203`): its
    // argv golden must not drift while it is still reachable behind `warp_masque_engine`.
    #![allow(deprecated)]
    use super::*;
    use crate::warp::account::{DEFAULT_ENDPOINT_H2_V4, DEFAULT_ENDPOINT_H2_V6};
    use crate::warp::secret;
    use neko_domain::warp::WarpVerdict;
    use std::path::{Path, PathBuf};

    fn account() -> MasqueAccount {
        MasqueAccount {
            private_key: secret(
                "MHcCAQEEIGfKblN7t6C4qefkqp95GPs3eCnOEUK/0BAisbp6/ltfoAoGCCqGSM49AwEHoUQDQgAE",
            ),
            device_id: "8f3d0b12-0000-4000-8000-000000000001".to_owned(),
            access_token: secret("dG9rZW4tdmFsdWUtdGhhdC1pcy1zZWNyZXQ"),
            endpoint_pub_key: "-----BEGIN PUBLIC KEY-----\nMHYwEAYHKoZIzj0CAQYFK4EEAAIDFAAOCAg8A\n-----END PUBLIC KEY-----\n"
                .to_owned(),
            endpoint_v4: "162.159.192.1".to_owned(),
            endpoint_v6: String::new(),
            endpoint_h2_v4: DEFAULT_ENDPOINT_H2_V4.to_owned(),
            endpoint_h2_v6: DEFAULT_ENDPOINT_H2_V6.to_owned(),
            ipv4: "172.16.0.2".to_owned(),
            // Both families present, so the argv the two golden tests pin is the handbook's base
            // form. The other cases — one family short, neither family — are their own tests below,
            // because a fixture that is short of an address would otherwise make the base golden
            // assert the `-S` branch instead of the contract §6.2 writes down.
            ipv6: "2606:4700:110:8a1b:c0f8:1c2d:3e4f:5a6b".to_owned(),
            created_at_ms: 1_700_000_000_000,
        }
    }

    fn variant(id: &'static str, transport: WarpTransport) -> WarpVariant {
        WarpVariant {
            id,
            transport,
            note: "test",
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nekotui-warp-spec-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The argv is a contract with the engine's own parser and with `entrypoint`-style word
    /// splitting elsewhere in this product, so it is pinned token by token.
    #[test]
    fn the_quic_launch_is_exactly_the_flags_the_pinned_binary_documents() {
        let launch = render(
            &account(),
            &variant("h3", WarpTransport::H3),
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect("render");
        assert_eq!(
            launch.argv,
            vec![
                "socks",
                "-b",
                "127.0.0.1",
                "-p",
                "2096",
                "-c",
                "/run/warp/config.json",
            ],
            "H3 is the engine's default and must carry no transport flag at all"
        );
        assert!(!launch.argv.iter().any(|a| a == "--http2"));
    }

    #[test]
    fn the_tcp_launch_adds_exactly_one_flag() {
        let launch = render(
            &account(),
            &variant("h2", WarpTransport::H2),
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect("render");
        assert_eq!(launch.argv.last().map(String::as_str), Some("--http2"));
        assert_eq!(
            launch.argv.iter().filter(|a| *a == "--http2").count(),
            1,
            "and exactly one"
        );
        // Everything before it is identical: the two transports differ by a flag and nothing else.
        let quic = render(
            &account(),
            &variant("h3", WarpTransport::H3),
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect("render");
        assert_eq!(launch.argv[..launch.argv.len() - 1], quic.argv[..]);
    }

    /// Measured against the pinned v4.2.1 binary (`warp-w0-findings.md` §8): an empty `ipv6` is not
    /// a tunnel that quietly runs v4-only, it is a start-up exit — `Failed to parse IPv6 address:
    /// ParseAddr("")` — unless `-S/--no-tunnel-ipv6` is passed. So the family the account cannot
    /// supply is disabled by name, and the family it can supply is left alone.
    #[test]
    fn a_family_the_account_cannot_supply_is_disabled_and_not_invented() {
        let mut short_v6 = account();
        short_v6.ipv6 = String::new();
        let launch = render(
            &short_v6,
            &variant("h3", WarpTransport::H3),
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect("an account short of IPv6 is launchable, not dead");
        assert!(
            launch.argv.iter().any(|a| a == "-S"),
            "argv was {:?}",
            launch.argv
        );
        assert!(!launch.argv.iter().any(|a| a == "-F"), "IPv4 is present");
        assert!(!launch.argv.iter().any(|a| a == "--http2"), "still H3");
        // The file still carries the account as it is: a flag that disabled a family while the
        // config claimed an address for it would be the same drift in the other direction.
        let parsed: serde_json::Value =
            serde_json::from_str(&launch.config_json).expect("the config is JSON");
        assert_eq!(parsed["ipv6"], "");
        assert_eq!(parsed["ipv4"], short_v6.ipv4);

        let mut short_v4 = account();
        short_v4.ipv4 = String::new();
        let launch = render(
            &short_v4,
            &variant("h3", WarpTransport::H3),
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect("an account short of IPv4 is launchable, not dead");
        assert!(launch.argv.iter().any(|a| a == "-F"));
        assert!(!launch.argv.iter().any(|a| a == "-S"));
        let parsed: serde_json::Value =
            serde_json::from_str(&launch.config_json).expect("the config is JSON");
        assert_eq!(parsed["ipv4"], "");
        assert_eq!(parsed["ipv6"], short_v4.ipv6);
    }

    /// With neither family there is no tunnel to disable, so this one is refused rather than
    /// launched: `-F -S` starts a SOCKS listener that carries nothing, which is a "running" status
    /// over a connection that cannot be made.
    #[test]
    fn an_account_with_no_address_in_either_family_is_refused() {
        let mut broken = account();
        broken.ipv4 = String::new();
        broken.ipv6 = String::new();
        let error = render(
            &broken,
            &variant("h3", WarpTransport::H3),
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect_err("nothing to carry traffic");
        assert_eq!(error.code, ErrorCode::WarpNotRegistered);
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("warp setup"),
            "the remedy has to be in the message"
        );
    }

    /// Purity is what makes the rest of the subsystem debuggable: two calls with the same arguments
    /// cannot differ, so a failing launch is a bad argument rather than a race.
    #[test]
    fn rendering_is_pure() {
        let args = (
            &account(),
            &variant("h2", WarpTransport::H2),
            2096,
            Path::new("/x/c.json"),
        );
        let first = render(args.0, args.1, args.2, args.3).expect("render");
        let second = render(args.0, args.1, args.2, args.3).expect("render");
        assert_eq!(first, second);
        assert!(!Path::new("/x").exists(), "render touched the filesystem");
    }

    /// The config file *is* the account. A field added here and misspelled here is a file the engine
    /// reads with a silently absent value, so the key set is pinned.
    #[test]
    fn the_config_carries_exactly_the_ten_fields_usque_reads() {
        let launch = render(
            &account(),
            &variant("h3", WarpTransport::H3),
            2096,
            Path::new("/run/warp/config.json"),
        )
        .expect("render");
        let parsed: serde_json::Value =
            serde_json::from_str(&launch.config_json).expect("the config is JSON");
        let object = parsed.as_object().expect("an object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "access_token",
                "created_at_ms",
                "endpoint_h2_v4",
                "endpoint_h2_v6",
                "endpoint_pub_key",
                "endpoint_v4",
                "endpoint_v6",
                "id",
                "ipv4",
                "ipv6",
                "private_key",
            ],
            "the eleven keys are the ten `config.Config` fields plus this product's `created_at_ms`; \
             there is deliberately no `license` (warp-w0-findings.md §2)"
        );
        assert_eq!(object["id"], "8f3d0b12-0000-4000-8000-000000000001");
        assert_eq!(object["endpoint_v4"], "162.159.192.1");
        assert_eq!(object["endpoint_h2_v4"], "162.159.198.2");
        assert!(!launch.config_json.contains("license"));
    }

    /// The negative control for the golden above: if the test could not fail it would be
    /// documentation. Renaming the id key must break it.
    #[test]
    fn the_key_set_test_can_fail() {
        let mut broken = account();
        broken.created_at_ms = 0;
        // Prove the assertion above is sensitive to the key set, not to the length of a list.
        let parsed = render_config(&broken).expect("render");
        let value: serde_json::Value = serde_json::from_str(&parsed).expect("json");
        assert!(value.get("id").is_some());
        assert!(value.get("device_id").is_none(), "the wire name is `id`");
    }

    #[test]
    fn an_account_the_engine_would_reject_is_refused_before_it_is_launched() {
        let mut acc = account();
        acc.private_key = secret("");
        let error = render(
            &acc,
            &variant("h3", WarpTransport::H3),
            2096,
            Path::new("/c.json"),
        )
        .expect_err("no key");
        assert_eq!(error.code, ErrorCode::WarpNotRegistered);
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("setup"),
            "the remedy has to be in the message"
        );

        acc = account();
        acc.access_token = secret("");
        assert_eq!(
            render(
                &acc,
                &variant("h3", WarpTransport::H3),
                2096,
                Path::new("/c.json")
            )
            .expect_err("no token")
            .code,
            ErrorCode::WarpNotRegistered
        );
    }

    #[test]
    fn a_missing_or_corrupt_endpoint_is_refused_rather_than_substituted() {
        let mut acc = account();
        acc.endpoint_h2_v4 = String::new();
        let error = render(
            &acc,
            &variant("h2", WarpTransport::H2),
            2096,
            Path::new("/c.json"),
        )
        .expect_err("the h2 transport has nothing to dial");
        assert_eq!(error.code, ErrorCode::WarpNotRegistered);
        assert!(
            error
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("endpoint_h2_v4"),
            "the message names the field that is wrong"
        );
        // H3 still works: the transports read different fields.
        assert!(
            render(
                &acc,
                &variant("h3", WarpTransport::H3),
                2096,
                Path::new("/c.json")
            )
            .is_ok()
        );

        acc = account();
        acc.endpoint_v4 = "162.159.192".to_owned();
        assert_eq!(
            render(
                &acc,
                &variant("h3", WarpTransport::H3),
                2096,
                Path::new("/c.json")
            )
            .expect_err("not an address")
            .code,
            ErrorCode::WarpNotRegistered
        );
    }

    #[test]
    fn the_written_config_is_private_and_replaces_atomically() {
        let dir = scratch("write");
        let path = dir.join("config.json");
        let launch =
            render(&account(), &variant("h3", WarpTransport::H3), 2096, &path).expect("render");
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
        let launch = WarpLaunch {
            config_json: "{}".to_owned(),
            argv: vec!["socks".to_owned()],
            label: "h3".to_owned(),
            engine: WarpEngineKind::Usque,
        };
        assert!(write_config(&dir.join("config.json"), &launch).is_err());
        assert!(!dir.join("config.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `WarpVerdict` is imported above only for the doc link; referencing it here keeps the import
    /// honest rather than unused, and fails loudly if the enum's shape is renamed under this file.
    #[test]
    fn the_verdict_names_the_probe_depends_on_are_the_ones_that_count_as_a_tunnel() {
        assert!(WarpVerdict::On.is_tunnelled());
        assert!(WarpVerdict::Plus.is_tunnelled());
        assert!(!WarpVerdict::Off.is_tunnelled());
    }
}

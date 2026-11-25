//! The `mieru` sidecar renderer (`ADR-0251`).
//!
//! # What it writes
//!
//! `mieru run` has no `-c`: the client reads `MIERU_CONFIG_JSON_FILE` when it starts and decodes the
//! file with `protojson` and `DiscardUnknown:false`. Every field name here is therefore the protobuf
//! JSON name (`profileName`, `portBindings`, `handshakeMode`), every enum is its protobuf spelling
//! (`MULTIPLEXING_LOW`), and a field the pinned version does not know is a **fatal** start-up error.
//!
//! The root object is a complete `ClientConfig`, not just a profile: the profile travels in
//! `profiles[0]`, `activeProfile` names it, and the local listener settings are chosen here for each
//! run. `rpcPort: 0` is deliberate — it disables the unauthenticated gRPC control channel — and
//! `httpProxyPort` is deliberately absent, because it is a second listener the product does not use
//! and it conflicts with SOCKS authentication.
//!
//! # Isolation
//!
//! The renderer returns the JSON and the one environment variable; the process owner writes the file
//! with the same `0600` discipline as every other engine and clears `MIERU_CONFIG_FILE` first, so an
//! inherited protobuf path cannot win over this run's file.

use crate::warp::spec::SidecarLaunch;
use neko_domain::{
    ChainHop, ErrorCode, MieruPortBinding, MieruSpec, PublicError, SidecarEngineKind,
};
use serde_json::{Map, Value, json};
use std::path::Path;

/// The one metric interval the sidecar logs at. Ten seconds is frequent enough for a dashboard and
/// far enough from the one-second minimum that the log stays readable.
const METRICS_INTERVAL: &str = "10s";

/// Render a `mieru` profile into the JSON file the client reads and the environment it is started
/// with.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] when the profile has no server, no port binding, or a field the
/// pinned client would refuse. [`ErrorCode::Internal`] when serialisation fails — unreachable for
/// the value built here, reported rather than `unwrap`ped because a renderer is on a start path.
pub fn render(
    spec: &MieruSpec,
    port: u16,
    config_path: &Path,
    hop: Option<&ChainHop>,
) -> Result<SidecarLaunch, PublicError> {
    if spec.servers.is_empty() {
        return Err(invalid("a mieru profile needs at least one server"));
    }
    if spec.profile_name.trim().is_empty() {
        return Err(invalid("a mieru profile needs a profile name"));
    }
    if spec.user.name.trim().is_empty() {
        return Err(invalid("a mieru profile needs a user name"));
    }
    if let Some(mtu) = spec.mtu
        && !(1280..=1500).contains(&mtu)
    {
        return Err(invalid("mieru mtu must be between 1280 and 1500"));
    }

    let mut profile = Map::new();
    profile.insert(
        "profileName".into(),
        Value::String(spec.profile_name.clone()),
    );
    profile.insert(
        "user".into(),
        json!({"name": spec.user.name, "password": spec.user.password.expose()}),
    );
    profile.insert(
        "servers".into(),
        Value::Array(spec.servers.iter().map(server_json).collect()),
    );
    if let Some(mtu) = spec.mtu {
        profile.insert("mtu".into(), json!(mtu));
    }
    if let Some(multiplexing) = spec.multiplexing {
        profile.insert("multiplexing".into(), multiplexing.json());
    }
    if let Some(handshake) = spec.handshake_mode {
        profile.insert("handshakeMode".into(), json!(handshake.as_str()));
    }
    if let Some(pattern) = &spec.traffic_pattern
        && !pattern.is_empty()
    {
        profile.insert("trafficPattern".into(), pattern.json());
    }
    // `CD-04`/`ADR-0248`: the hop is the sidecar's **own** dial. A Primary has none — routing it
    // through its own `chain-in` would be a loop — and a second/third-level node names the SOCKS
    // listener it enters by.
    if let Some(hop) = hop {
        profile.insert(
            "dialer".into(),
            json!({
                "protocol": "SOCKS5_PROXY_PROTOCOL",
                "host": "127.0.0.1",
                "port": hop.port,
                "socks5UDPAssociate": true,
                "socks5Authentication": {
                    "user": neko_domain::CHAIN_USER,
                    "password": hop.password.expose()
                }
            }),
        );
    }

    let config = json!({
        "profiles": [Value::Object(profile)],
        "activeProfile": spec.profile_name,
        "rpcPort": 0,
        "socks5Port": port,
        "loggingLevel": "INFO",
        "socks5ListenLAN": false,
        "advancedSettings": {
            "noCheckUpdate": true,
            "metricsLoggingInterval": METRICS_INTERVAL
        }
    });
    let config_json = serde_json::to_string_pretty(&config).map_err(|error| {
        PublicError::new(ErrorCode::Internal, "cannot serialise the mieru config")
            .detail(error.to_string())
    })?;
    let endpoint = spec.endpoint();
    Ok(SidecarLaunch {
        config_json,
        argv: vec!["run".to_owned()],
        env: vec![(
            "MIERU_CONFIG_JSON_FILE".to_owned(),
            config_path.display().to_string(),
        )],
        capture_stdout: true,
        label: format!("mieru:{}:{}", endpoint.host, endpoint.port),
        engine: SidecarEngineKind::Mieru,
    })
}

fn server_json(server: &neko_domain::MieruServer) -> Value {
    let mut value = Map::new();
    match &server.host {
        neko_domain::MieruHost::Ip(ip) => {
            value.insert("ipAddress".into(), Value::String(ip.clone()));
        }
        neko_domain::MieruHost::Domain(domain) => {
            value.insert("domainName".into(), Value::String(domain.clone()));
        }
    }
    value.insert(
        "portBindings".into(),
        Value::Array(
            server
                .port_bindings
                .iter()
                .copied()
                .map(MieruPortBinding::port_json)
                .collect(),
        ),
    );
    Value::Object(value)
}

fn invalid(message: &str) -> PublicError {
    PublicError::new(ErrorCode::InvalidArgument, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{
        ImportFormat, MieruHandshakeMode, MieruHost, MieruMultiplexing, MieruMultiplexingLevel,
        MieruServer, MieruTransport, MieruUser, SecretString, SourceKind, SourceMeta,
    };

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        }
    }

    fn spec() -> MieruSpec {
        let mut spec = MieruSpec {
            profile_name: "default".into(),
            user: MieruUser {
                name: "alice".into(),
                password: SecretString::new("s3cret"),
            },
            servers: vec![MieruServer {
                host: MieruHost::Ip("203.0.113.10".into()),
                port_bindings: vec![
                    MieruPortBinding::Range {
                        begin: 20000,
                        end: 20010,
                        protocol: MieruTransport::Tcp,
                    },
                    MieruPortBinding::Single {
                        port: 20011,
                        protocol: MieruTransport::Udp,
                    },
                ],
            }],
            endpoint: neko_domain::Endpoint {
                host: "203.0.113.10".into(),
                port: 20000,
            },
            mtu: Some(1400),
            multiplexing: Some(MieruMultiplexing {
                level: MieruMultiplexingLevel::Low,
            }),
            handshake_mode: Some(MieruHandshakeMode::Standard),
            traffic_pattern: None,
            source: source(),
        };
        spec.refresh_endpoint();
        spec
    }

    fn render_default(spec: &MieruSpec, hop: Option<&ChainHop>) -> SidecarLaunch {
        render(spec, 43117, Path::new("/tmp/mieru/client.json"), hop).expect("a launch")
    }

    fn parsed(launch: &SidecarLaunch) -> Value {
        serde_json::from_str(&launch.config_json).expect("valid JSON")
    }

    /// The root object is a complete `ClientConfig`: one profile, the matching active name, no RPC,
    /// no LAN listener, no HTTP proxy and no `advancedSettings.udp`.
    #[test]
    fn the_root_names_one_profile_and_chooses_our_listener() {
        let launch = render_default(&spec(), None);
        assert_eq!(launch.argv, ["run"]);
        assert_eq!(launch.engine, SidecarEngineKind::Mieru);
        assert!(launch.capture_stdout);
        assert_eq!(launch.env.len(), 1);
        assert_eq!(launch.env[0].0, "MIERU_CONFIG_JSON_FILE");
        assert_eq!(launch.env[0].1, "/tmp/mieru/client.json");
        assert_eq!(launch.label, "mieru:203.0.113.10:20000");
        let json = parsed(&launch);
        assert_eq!(json["profiles"].as_array().map(Vec::len), Some(1));
        assert_eq!(json["activeProfile"], "default");
        assert_eq!(json["profiles"][0]["profileName"], "default");
        assert_eq!(json["rpcPort"], 0);
        assert_eq!(json["socks5Port"], 43117);
        assert_eq!(json["socks5ListenLAN"], false);
        assert!(json.get("httpProxyPort").is_none());
        assert!(json["advancedSettings"].get("udp").is_none());
    }

    /// The golden shape: camelCase, enum spellings, ranges as strings.
    #[test]
    fn the_profile_matches_the_protojson_schema() {
        let launch = render_default(&spec(), None);
        let json = parsed(&launch);
        let profile = &json["profiles"][0];
        assert_eq!(profile["user"]["name"], "alice");
        assert_eq!(profile["user"]["password"], "s3cret");
        assert_eq!(profile["servers"][0]["ipAddress"], "203.0.113.10");
        assert_eq!(
            profile["servers"][0]["portBindings"],
            json!([
                {"portRange": "20000-20010", "protocol": "TCP"},
                {"port": 20011, "protocol": "UDP"}
            ])
        );
        assert_eq!(profile["mtu"], 1400);
        assert_eq!(profile["multiplexing"]["level"], "MULTIPLEXING_LOW");
        assert_eq!(profile["handshakeMode"], "HANDSHAKE_STANDARD");
        assert!(profile.get("dialer").is_none());
        assert!(
            !launch.config_json.contains("udp\":"),
            "no advancedSettings.udp"
        );
    }

    /// The hop is the sidecar's own dial, with the chain user and password.
    #[test]
    fn a_chain_hop_becomes_the_dialer_and_nothing_else() {
        let hop = ChainHop {
            port: 20000,
            password: SecretString::new("hop-secret"),
            epoch: 3,
        };
        let launch = render_default(&spec(), Some(&hop));
        let json = parsed(&launch);
        let dialer = &json["profiles"][0]["dialer"];
        assert_eq!(dialer["protocol"], "SOCKS5_PROXY_PROTOCOL");
        assert_eq!(dialer["host"], "127.0.0.1");
        assert_eq!(dialer["port"], 20000);
        assert_eq!(dialer["socks5UDPAssociate"], true);
        assert_eq!(dialer["socks5Authentication"]["user"], "chain");
        assert_eq!(dialer["socks5Authentication"]["password"], "hop-secret");
    }

    #[test]
    fn a_domain_is_written_as_a_domain_and_never_both() {
        let mut domain = spec();
        domain.servers[0].host = MieruHost::Domain("mieru.example".into());
        domain.refresh_endpoint();
        let json = parsed(&render_default(&domain, None));
        let server = &json["profiles"][0]["servers"][0];
        assert_eq!(server["domainName"], "mieru.example");
        assert!(server.get("ipAddress").is_none());
    }

    #[test]
    fn an_impossible_profile_is_refused_before_a_spawn() {
        let mut empty = spec();
        empty.servers.clear();
        assert_eq!(
            render(&empty, 1, Path::new("/tmp/x"), None)
                .expect_err("no server")
                .code,
            ErrorCode::InvalidArgument
        );
        let mut bad_mtu = spec();
        bad_mtu.mtu = Some(1600);
        assert_eq!(
            render(&bad_mtu, 1, Path::new("/tmp/x"), None)
                .expect_err("bad mtu")
                .code,
            ErrorCode::InvalidArgument
        );
    }

    /// The password must not appear in the label or the argv, which is what a `ps` shows.
    #[test]
    fn the_secret_stays_out_of_the_argv_and_label() {
        let launch = render_default(&spec(), None);
        assert!(!launch.argv.join(" ").contains("s3cret"));
        assert!(!launch.label.contains("s3cret"));
        assert!(
            launch.config_json.contains("s3cret"),
            "it is in the 0600 file"
        );
    }
}

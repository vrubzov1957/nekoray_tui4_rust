//! Rendering an ordinary node as a `sing-box-lx` sidecar (`ADR-0212`).
//!
//! # Why an ordinary node has an lx renderer at all
//!
//! Iteration 78 proved the Xray sidecar can chain a node Xray can render, and the live sweep then
//! found the engine's own limit: Xray 26.10.31 refuses **VLESS without TLS** (`vless without TLS or
//! other encryption is prohibited`), which is the shape of 281 rows in the catalogue. `sing-box-lx`
//! accepts them and speaks XHTTP in all four modes over TLS, REALITY and h2c.
//!
//! The renderer is deliberately thin: the outbound is the **stock sing-box outbound builder** with
//! its XHTTP arm enabled ([`crate::singbox::compiler::lx_sidecar_config`]), wrapped in the same
//! loopback SOCKS listener every sidecar has. There is no second description of a VLESS/VMess/Trojan
//! outbound and no Xray shape here; the only difference from the plan is the engine binary and the
//! transport the other engine cannot start.
//!
//! # The chain hop
//!
//! In chain mode the proxy outbound carries `detour: "chain-hop"` and the config carries a `socks`
//! outbound under that tag pointing at the Primary's `chain-in` — the same pair
//! [`crate::chain::set_detour`] writes for the plan's own AUX. The sidecar is a proxy, so the plan
//! dials its listener and the hop lives inside the sidecar's config, exactly as it does for AWG.

use crate::warp::SidecarLaunch;
use neko_domain::{ChainHop, ErrorCode, PublicError, ServerSpec, SidecarEngineKind};

/// Render `spec` into a launch the lx binary can start.
///
/// # Errors
///
/// The outbound builder's refusal — an unsupported field, a bad UUID, a transport lx cannot express.
/// A config that cannot be rendered must not reach a spawn: the engine would either refuse it at
/// start with a message about a field the user never chose, or start and carry nothing.
pub fn render(
    spec: &ServerSpec,
    port: u16,
    config_path: &std::path::Path,
    hop: Option<&ChainHop>,
) -> Result<SidecarLaunch, PublicError> {
    let config =
        crate::singbox::compiler::lx_sidecar_config(spec, port, hop).map_err(|reason| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "the node cannot be rendered by sing-box-lx",
            )
            .detail(reason)
        })?;
    let config_json = serde_json::to_string_pretty(&config).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "cannot serialise the sing-box-lx sidecar config",
        )
        .detail(error.to_string())
    })?;
    let endpoint = spec.endpoint();
    Ok(SidecarLaunch {
        config_json,
        argv: vec![
            "run".to_owned(),
            "-c".to_owned(),
            config_path.display().to_string(),
        ],
        label: format!("lx:{}:{}", endpoint.host, endpoint.port),
        env: Vec::new(),
        capture_stdout: false,
        engine: SidecarEngineKind::SingBoxLx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{
        Endpoint, ImportFormat, SecretString, SourceKind, SourceMeta, TlsMode, TlsOptions,
        Transport, VlessSpec, XhttpMode,
    };
    use serde_json::Value;

    fn source() -> SourceMeta {
        SourceMeta {
            source_kind: SourceKind::Manual,
            source_name: None,
            imported_at_ms: 0,
            original_format: ImportFormat::Uri,
        }
    }

    fn xhttp_vless(mode: TlsMode) -> ServerSpec {
        ServerSpec::Vless(VlessSpec {
            endpoint: Endpoint {
                host: "cdn.example.com".into(),
                port: 443,
            },
            uuid: SecretString::new("11111111-1111-4111-8111-111111111111"),
            flow: None,
            encryption: None,
            transport: Transport::Xhttp {
                path: "/assets/v1/sync".into(),
                host: Some("front.example.com".into()),
                mode: XhttpMode::PacketUp,
                extra: None,
            },
            tls: TlsOptions {
                mode,
                ..TlsOptions::default()
            },
            packet_encoding: None,
            source: source(),
        })
    }

    fn launch(spec: &ServerSpec, hop: Option<&ChainHop>) -> SidecarLaunch {
        render(
            spec,
            21000,
            std::path::Path::new("/tmp/does-not-matter.json"),
            hop,
        )
        .expect("render")
    }

    #[test]
    fn an_xhttp_node_is_an_lx_process_with_a_socks_listener_and_the_right_transport() {
        let launch = launch(&xhttp_vless(TlsMode::Disabled), None);
        assert_eq!(launch.engine, SidecarEngineKind::SingBoxLx);
        assert_eq!(launch.label, "lx:cdn.example.com:443");
        assert_eq!(launch.argv[0], "run");
        let value: Value = serde_json::from_str(&launch.config_json).expect("json");
        assert_eq!(value["inbounds"][0]["listen_port"], 21000);
        let outbound = &value["outbounds"][0];
        assert_eq!(outbound["type"], "vless");
        assert_eq!(outbound["transport"]["type"], "xhttp");
        assert_eq!(outbound["transport"]["path"], "/assets/v1/sync");
        assert_eq!(outbound["transport"]["host"], "front.example.com");
        assert_eq!(outbound["transport"]["mode"], "packet-up");
        assert!(
            outbound.get("tls").is_none(),
            "security=none must stay no TLS block"
        );
        assert_eq!(value["route"]["final"], "proxy");
    }

    /// The hop is the plan's own pair, not a second spelling: `detour` on the proxy and a `socks`
    /// outbound named `chain-hop` (`CD-04`, `CD-08`).
    #[test]
    fn a_chained_node_carries_the_hop_and_loses_its_local_resolver() {
        let hop = ChainHop {
            port: 24000,
            password: SecretString::new("session-password"),
            epoch: 7,
        };
        let launch = launch(&xhttp_vless(TlsMode::Tls), Some(&hop));
        let value: Value = serde_json::from_str(&launch.config_json).expect("json");
        let outbound = &value["outbounds"][0];
        assert_eq!(outbound["detour"], "chain-hop");
        assert!(outbound.get("domain_resolver").is_none());
        let hop_out = &value["outbounds"][1];
        assert_eq!(hop_out["type"], "socks");
        assert_eq!(hop_out["tag"], "chain-hop");
        assert_eq!(hop_out["server_port"], 24000);
        assert_eq!(hop_out["password"], "session-password");
    }

    /// The stock path must still refuse XHTTP: a plan config that names the transport is a caller
    /// bug, and lx is the only engine that may render it.
    #[test]
    fn the_plan_builder_still_refuses_xhttp_without_the_lx_flag() {
        let reason = crate::singbox::compiler::compile_test_config(
            &xhttp_vless(TlsMode::Disabled),
            21001,
            None,
        )
        .expect_err("stock sing-box has no xhttp");
        assert!(reason.contains("xhttp transport cannot be rendered by sing-box"));
    }
}

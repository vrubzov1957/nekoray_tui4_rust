#![allow(clippy::doc_markdown)]

//! The ephemeral Xray that reaches one HTTPS origin with the TLS shape the caller asked for.
//!
//! # The measured shape
//!
//! `tmp/proton-api-transport-assessment.md` §2.2 verified this config on the project's Xray
//! 26.10.31: a `freedom` outbound with `streamSettings.tls`, `verifyPeerCertByName` set to the API
//! host, **no** `serverName`, and `alpn: ["http/1.1"]`. A local TLS server saw `SNI=None`, the real
//! Proton API answered `401`/`Code 1000`, and a wrong `verifyPeerCertByName` failed the handshake.
//! That is true no-SNI, not domain fronting, and the certificate is still checked.
//!
//! # Fake-SNI is one field, and it stays a reserve
//!
//! `serverName` makes the ClientHello carry another name while `verifyPeerCertByName` still validates
//! the certificate for the real host. It is rendered only when the caller passes a name; the product
//! never does by default, because true no-SNI already works and fake-SNI is closer to fronting.
//!
//! # What this renderer refuses to do
//!
//! It does not disable certificate verification. `allowInsecure` was removed from current Xray, and
//! the entire point of `verifyPeerCertByName` is that the handshake still fails closed. It also
//! refuses an empty host or an unspecified address, because both produce an engine that starts and
//! answers a handshake error three layers from the cause.

use crate::warp::spec::SidecarLaunch;
use neko_domain::{ErrorCode, PublicError, SidecarEngineKind};
use serde_json::{Value, json};
use std::net::IpAddr;
use std::path::Path;

/// The inbound that `reqwest` dials: loopback SOCKS, no auth, no UDP. `reqwest` speaks TCP for
/// HTTPS, so UDP would only widen the surface.
const INBOUND_TAG: &str = "api-in";

/// The outbound that carries the TLS handshake.
const OUTBOUND_TAG: &str = "api-out";

/// Render the launch for `address:port`, presenting `host` in the certificate and (unless `fake_sni`
/// is set) no SNI at all.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] for an empty host, an unspecified address, or a fake-SNI value that
/// is not a DNS name; [`ErrorCode::Internal`] if the JSON cannot be serialized, which cannot happen
/// for a value built here but is not worth an `unwrap` in a renderer.
pub fn render(
    host: &str,
    address: IpAddr,
    socks_port: u16,
    fake_sni: Option<&str>,
    config_path: &Path,
) -> Result<SidecarLaunch, PublicError> {
    let host = host.trim();
    if host.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the API transport has no certificate name",
        ));
    }
    if address.is_unspecified() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the API transport resolved to an unspecified address",
        )
        .detail(format!("{host} → {address}")));
    }
    let fake_sni = fake_sni.map(str::trim).filter(|value| !value.is_empty());
    if let Some(name) = fake_sni
        && (name.parse::<IpAddr>().is_ok() || !name.contains('.'))
    {
        return Err(
            PublicError::new(ErrorCode::InvalidArgument, "the fake SNI is not a DNS name").detail(
                format!("{name}: use a dotted name, or leave it unset for true no-SNI"),
            ),
        );
    }

    let mut tls = json!({
        // The certificate is verified for the real origin even when `serverName` is absent; Xray
        // sets `InsecureSkipVerify` only to run this explicit `x509.Verify`, not to skip it.
        "verifyPeerCertByName": host,
        // HTTP/1.1 because the request the caller sends is a plain HTTP/1.1 request; advertising h2
        // would negotiate a protocol the loopback client is not speaking.
        "alpn": ["http/1.1"],
    });
    if let Some(name) = fake_sni {
        tls["serverName"] = Value::String(name.to_owned());
    }
    let config = json!({
        "log": { "loglevel": "warning" },
        "inbounds": [{
            "tag": INBOUND_TAG,
            "listen": "127.0.0.1",
            "port": socks_port,
            "protocol": "socks",
            "settings": { "auth": "noauth", "udp": false },
        }],
        "outbounds": [{
            "tag": OUTBOUND_TAG,
            "protocol": "freedom",
            // The SOCKS request already carries a literal address resolved over DoH/DoT. `AsIs`
            // keeps Xray from resolving it a second time with the system resolver.
            "settings": { "domainStrategy": "AsIs" },
            "streamSettings": {
                "security": "tls",
                "tlsSettings": tls,
            },
        }],
        "routing": {
            "rules": [{
                "type": "field",
                "inboundTag": [INBOUND_TAG],
                "outboundTag": OUTBOUND_TAG,
            }],
        },
    });
    let config_json = serde_json::to_string_pretty(&config).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "cannot render the API transport config",
        )
        .detail(error.to_string())
    })?;
    Ok(SidecarLaunch {
        config_json,
        // The same invocation every project renderer uses, and the one the measurement used.
        argv: vec![
            String::from("run"),
            String::from("-c"),
            config_path.display().to_string(),
        ],
        label: match fake_sni {
            Some(name) => format!("api:{host}:sni={name}"),
            None => format!("api:{host}:no-sni"),
        },
        env: Vec::new(),
        capture_stdout: false,
        engine: SidecarEngineKind::Xray,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn config(fake_sni: Option<&str>) -> Value {
        let launch = render(
            "vpn-api.proton.me",
            "203.0.113.10".parse().expect("address"),
            18096,
            fake_sni,
            Path::new("/tmp/config.json"),
        )
        .expect("render");
        serde_json::from_str(&launch.config_json).expect("valid JSON")
    }

    #[test]
    fn true_no_sni_verifies_the_real_name_and_names_no_server() {
        let value = config(None);
        let tls = &value["outbounds"][0]["streamSettings"]["tlsSettings"];
        assert_eq!(tls["verifyPeerCertByName"], "vpn-api.proton.me");
        assert!(tls.get("serverName").is_none(), "{tls}");
        assert!(tls.get("allowInsecure").is_none(), "{tls}");
        assert_eq!(tls["alpn"], json!(["http/1.1"]));
        assert_eq!(value["inbounds"][0]["port"], 18096);
        assert_eq!(value["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(
            value["routing"]["rules"][0]["outboundTag"],
            value["outbounds"][0]["tag"]
        );
    }

    #[test]
    fn fake_sni_sets_the_hello_name_and_keeps_the_real_verification() {
        let value = config(Some("example.com"));
        let tls = &value["outbounds"][0]["streamSettings"]["tlsSettings"];
        assert_eq!(tls["verifyPeerCertByName"], "vpn-api.proton.me");
        assert_eq!(tls["serverName"], "example.com");
        assert!(tls.get("allowInsecure").is_none(), "{tls}");
    }

    #[test]
    fn the_argv_points_at_the_config_path() {
        let launch = render(
            "vpn-api.proton.me",
            "203.0.113.10".parse().expect("address"),
            18096,
            None,
            Path::new("/tmp/nekotui-api/config.json"),
        )
        .expect("render");
        assert_eq!(
            launch.argv,
            vec![
                "run".to_owned(),
                "-c".to_owned(),
                "/tmp/nekotui-api/config.json".to_owned()
            ]
        );
        assert_eq!(launch.engine, SidecarEngineKind::Xray);
    }

    #[test]
    fn a_non_name_fake_sni_is_refused() {
        for name in ["1.1.1.1", "localhost", ""] {
            let fake = if name.is_empty() { None } else { Some(name) };
            if fake.is_none() {
                continue;
            }
            let error = render(
                "vpn-api.proton.me",
                "203.0.113.10".parse().expect("address"),
                18096,
                fake,
                Path::new("/tmp/config.json"),
            )
            .expect_err("not a DNS name");
            assert_eq!(error.code, ErrorCode::InvalidArgument);
        }
    }

    #[test]
    fn an_unspecified_address_is_refused() {
        let error = render(
            "vpn-api.proton.me",
            "0.0.0.0".parse().expect("address"),
            18096,
            None,
            Path::new("/tmp/config.json"),
        )
        .expect_err("unspecified");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
}

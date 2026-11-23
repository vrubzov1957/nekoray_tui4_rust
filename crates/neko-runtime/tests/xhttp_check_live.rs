//! The XHTTP integral-float fix, checked against the real `sing-box-lx` binary.
//!
//! # What this file is
//!
//! The live catalogue stores some XHTTP string options as JSON numbers: the reported row carried
//! `"scMaxEachPostBytes":1000000.0`. `json_as_string` used to render that as `"1000000.0"`, and lx
//! refuses the config with `parse sc_max_each_post_bytes: strconv.Atoi: parsing "1000000.0":
//! invalid syntax` — a red `error` for a node whose link was fine.
//!
//! A unit test can assert the rendered JSON, but only the engine decides whether the **config** is
//! acceptable. This test renders the exact shape of that row through the product's own
//! `sidecar::lx::render`, writes the config, and runs `sing-box-lx check` on it.
//!
//! # Why it is ignored
//!
//! It starts a real binary. An ordinary `cargo test` may not depend on `dist/<platform>/bin`, so the
//! recipe is explicit:
//!
//! ```text
//! cargo test -p neko-runtime --test xhttp_check_live -- --ignored --nocapture
//! ```
//!
//! `NEKOTUI_SING_BOX_LX` overrides the binary path, the same variable the product's resolver reads.

use std::path::PathBuf;

use neko_domain::{
    Endpoint, ImportFormat, SecretString, ServerSpec, SourceKind, SourceMeta, TlsMode, TlsOptions,
    Transport, VlessSpec, XhttpMode,
};
use neko_runtime::sidecar::lx;

/// The pinned engine: `NEKOTUI_SING_BOX_LX`, else the release bundle's own binary.
fn lx_binary() -> Option<PathBuf> {
    let named = std::env::var_os("NEKOTUI_SING_BOX_LX").map(PathBuf::from);
    let path = named.unwrap_or_else(|| PathBuf::from("dist/darwin-arm64/bin/sing-box-lx"));
    let path = if path.is_absolute() {
        path
    } else {
        // `cargo test` runs an integration test from the package directory.
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    };
    path.is_file().then_some(path)
}

fn source() -> SourceMeta {
    SourceMeta {
        source_kind: SourceKind::Manual,
        source_name: None,
        imported_at_ms: 0,
        original_format: ImportFormat::Uri,
    }
}

/// The reported row's transport, with a placeholder credential.
fn reported_spec() -> ServerSpec {
    ServerSpec::Vless(VlessSpec {
        endpoint: Endpoint {
            host: "plaindune.com".into(),
            port: 8443,
        },
        uuid: SecretString::new("11111111-1111-4111-8111-111111111111"),
        flow: None,
        encryption: None,
        transport: Transport::Xhttp {
            path: "/api/v1/upload".into(),
            host: Some("plaindune.com".into()),
            mode: XhttpMode::Auto,
            // The live value is a **float**, and the xmux ranges are strings that do not parse as
            // integers; `xhttp_extra_fields` must keep the first as `"1000000"` and leave the
            // range-valued fields out rather than guess.
            extra: Some(
                r#"{"scMaxEachPostBytes":1000000.0,"scMinPostsIntervalMs":30.0,"xmux":{"cMaxReuseTimes":"64-128","maxConcurrency":"16-32","maxConnections":0.0},"xPaddingBytes":"100-1000"}"#
                    .into(),
            ),
        },
        tls: TlsOptions {
            mode: TlsMode::Tls,
            server_name: Some("plaindune.com".into()),
            ..TlsOptions::default()
        },
        packet_encoding: None,
        source: source(),
    })
}

#[test]
#[ignore = "gate: starts the real sing-box-lx binary; run `cargo test -p neko-runtime --test xhttp_check_live -- --ignored`"]
fn the_reported_xhttp_float_row_is_a_config_lx_accepts() {
    let Some(binary) = lx_binary() else {
        panic!("no sing-box-lx binary: set NEKOTUI_SING_BOX_LX or build the release bundle");
    };
    let root = std::env::temp_dir().join(format!("nekotui-xhttp-check-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("create the temporary root");
    let config_path = root.join("config.json");
    let launch = lx::render(&reported_spec(), 24080, &config_path, None)
        .expect("the reported row must render for lx");
    assert!(
        launch
            .config_json
            .contains(r#""sc_max_each_post_bytes": "1000000""#),
        "the integral float reached the engine as an integer:\n{}",
        launch.config_json
    );
    std::fs::write(&config_path, &launch.config_json).expect("write the config");

    let output = std::process::Command::new(&binary)
        .arg("check")
        .arg("-c")
        .arg(&config_path)
        .output()
        .expect("run sing-box-lx check");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "sing-box-lx refused the config:\nstdout: {}\nstderr: {stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
}

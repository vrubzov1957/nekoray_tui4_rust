use base64::Engine as _;
use neko_domain::{
    ImportWarning, RuntimeCompatibility, ServerDraft, ServerSpec, SocksVersion, TlsMode, Transport,
};
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub struct MappingOutcome {
    pub name: String,
    pub spec: ServerSpec,
    pub compatibility: RuntimeCompatibility,
    pub warnings: Vec<ImportWarning>,
}

#[must_use]
pub fn normalize_name(input: &str) -> String {
    let value = stable_display_name(input);
    if value.is_empty() {
        "noname".to_owned()
    } else {
        value
    }
}

/// Convert terminal-unstable display fragments to deterministic single-cell text.
/// Regional-indicator flag pairs become `[CC]`; emoji/pictographs, bidi controls and
/// Arabic/Hebrew RTL runs are removed. This mirrors the Go reference policy and avoids
/// terminal-dependent emoji width changing the table columns.
#[must_use]
pub fn stable_display_name(input: &str) -> String {
    let value = terminal_safe_single_line(input);
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    let mut pending_space = false;

    while let Some(ch) = chars.next() {
        if is_regional_indicator(ch) {
            if let Some(next) = chars
                .peek()
                .copied()
                .filter(|next| is_regional_indicator(*next))
            {
                let _ = chars.next();
                push_pending_space(&mut out, &mut pending_space);
                out.push('[');
                out.push(regional_indicator_letter(ch));
                out.push(regional_indicator_letter(next));
                out.push(']');
                pending_space = true;
            } else {
                pending_space = !out.is_empty();
            }
            continue;
        }
        if is_unstable_display_char(ch) || is_bidi_or_rtl_char(ch) || ch.is_control() {
            pending_space = !out.is_empty();
            continue;
        }
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        push_pending_space(&mut out, &mut pending_space);
        out.push(ch);
    }

    let mut result = out.split_whitespace().collect::<Vec<_>>().join(" ");
    while result.contains("| |") {
        result = result.replace("| |", "|");
    }
    result
        .trim_matches(|ch: char| ch == ' ' || ch == '|')
        .trim()
        .to_owned()
}

fn push_pending_space(out: &mut String, pending_space: &mut bool) {
    if *pending_space && !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
    *pending_space = false;
}

fn is_regional_indicator(ch: char) -> bool {
    matches!(ch as u32, 0x1f1e6..=0x1f1ff)
}

fn regional_indicator_letter(ch: char) -> char {
    char::from_u32(u32::from(b'A') + (ch as u32 - 0x1f1e6)).unwrap_or('?')
}

fn is_bidi_or_rtl_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0590..=0x08ff
            | 0xfb1d..=0xfdff
            | 0xfe70..=0xfeff
            | 0x200e..=0x200f
            | 0x202a..=0x202e
            | 0x2066..=0x2069
    )
}

fn is_unstable_display_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x200d | 0xfe0e | 0xfe0f | 0xe0020..=0xe007f | 0x1f000..=0x1faff | 0x2600..=0x27bf
    )
}

// Imported names/addresses are untrusted terminal text. Strip control/OSC/CSI/bidi
// controls, collapse whitespace and preserve ordinary Unicode.
#[must_use]
pub fn terminal_safe_single_line(input: &str) -> String {
    normalize_without_controls(input)
}

pub fn normalize_for_sing_box(name: &str, mut spec: ServerSpec) -> Result<MappingOutcome, String> {
    let mut warnings = Vec::new();
    // A `mieru` profile carries its own server list, and every entry is an endpoint the catalogue
    // may show. Trim and validate each one before the single cached endpoint is derived.
    if let ServerSpec::Mieru(mieru) = &mut spec {
        for server in &mut mieru.servers {
            match &mut server.host {
                neko_domain::MieruHost::Ip(host) | neko_domain::MieruHost::Domain(host) => {
                    *host = host.trim().to_owned();
                }
            }
        }
        mieru.refresh_endpoint();
    }
    normalize_endpoint(&mut spec);
    validate_endpoint(spec.endpoint().host.as_str(), spec.endpoint().port)?;

    // Every arm below either repairs the node or returns `Err`; there is no longer an arm that
    // preserves a row no engine can run (`ADR-0244`).
    let compatibility = RuntimeCompatibility::Supported;
    match &mut spec {
        ServerSpec::Vless(v) => {
            validate_uuid("vless uuid", v.uuid.expose())?;
            warn_compact_uuid("VLESS", v.uuid.expose(), &mut warnings);
            normalize_transport(&mut v.transport, &mut warnings);
            normalize_tls(&mut v.tls, &mut warnings)?;
            normalize_vless_encryption(&mut v.encryption, &mut warnings);
            if let Some(flow) = v.flow.as_mut() {
                *flow = flow.trim().to_ascii_lowercase();
                // A provider that concatenated its channel tag twice produces
                // `xtls-rprx-vision-udp443-udp443`; the duplicate suffix is the same flow.
                while flow.ends_with("-udp443-udp443") {
                    flow.truncate(flow.len() - "-udp443".len());
                    warnings.push(warn(
                        "repair_flow_duplicate_suffix",
                        "removed a duplicated -udp443 suffix from the VLESS flow",
                    ));
                }
                if flow.is_empty() {
                    v.flow = None;
                } else if !matches!(
                    flow.as_str(),
                    "xtls-rprx-vision" | "xtls-rprx-vision-udp443"
                ) {
                    return Err(format!("unsupported VLESS flow: {flow}"));
                }
            }
            if let Some(flow) = v.flow.as_deref() {
                validate_vless_flow_transport(flow, &v.transport, &v.tls, v.encryption.as_deref())?;
            }
            if let Some(packet) = v.packet_encoding.clone() {
                match packet.trim().to_ascii_lowercase().as_str() {
                    "" => v.packet_encoding = None,
                    "none" => {
                        // Empty string is semantically distinct from omission in sing-box:
                        // omitted means the VLESS xudp default, explicit empty disables it.
                        v.packet_encoding = Some(String::new());
                        warnings.push(warn(
                            "repair_packet_encoding_none",
                            "mapped packetEncoding=none to explicit disabled sing-box packet encoding",
                        ));
                    }
                    "xudp" => {
                        v.packet_encoding = None;
                        warnings.push(warn(
                            "repair_packet_encoding_xudp",
                            "dropped explicit packetEncoding=xudp; sing-box uses xudp by default",
                        ));
                    }
                    "packetaddr" => {
                        v.packet_encoding = Some("packetaddr".into());
                    }
                    other => return Err(format!("unsupported VLESS packet encoding: {other}")),
                }
            }
        }
        ServerSpec::Vmess(v) => {
            validate_uuid("vmess uuid", v.uuid.expose())?;
            warn_compact_uuid("VMess", v.uuid.expose(), &mut warnings);
            normalize_transport(&mut v.transport, &mut warnings);
            normalize_tls(&mut v.tls, &mut warnings)?;
            if let Some(security) = &mut v.security {
                *security = security.trim().to_ascii_lowercase();
                if security.is_empty() {
                    v.security = None;
                } else if !matches!(
                    security.as_str(),
                    "auto" | "none" | "zero" | "aes-128-gcm" | "chacha20-poly1305"
                ) {
                    // `null` and `tls` are the two spellings the pinned engine refuses at config
                    // load; providers also leak other cipher names. `auto` is the VMess default
                    // and the only value that cannot make the outbound unusable.
                    let original = security.clone();
                    v.security = Some("auto".into());
                    warnings.push(warn(
                        "repair_vmess_security",
                        &format!(
                            "mapped unsupported VMess security '{original}' to auto; the pinned sing-box refuses the raw value at config load"
                        ),
                    ));
                }
            }
        }
        ServerSpec::Trojan(v) => {
            if v.password.expose().trim().is_empty() {
                return Err("trojan password is empty".into());
            }
            normalize_transport(&mut v.transport, &mut warnings);
            normalize_tls(&mut v.tls, &mut warnings)?;
        }
        ServerSpec::Shadowsocks(v) => {
            v.method = v.method.trim().to_ascii_lowercase();
            if v.method.is_empty() {
                return Err("shadowsocks method is empty".into());
            }
            if v.method == "chacha20" {
                return Err("plain chacha20 cannot be safely mapped to chacha20-ietf".into());
            }
            if !known_shadowsocks_method(&v.method) {
                return Err(format!(
                    "unsupported shadowsocks method: {}",
                    compact(&v.method)
                ));
            }
            if v.password.expose().is_empty() {
                return Err("shadowsocks password is empty".into());
            }
            if has_invalid_printable_text(v.password.expose()) {
                return Err("shadowsocks password contains invalid characters".into());
            }
            if let Some(raw_plugin) = v.plugin.take() {
                let (plugin, inline_opts) = split_shadowsocks_plugin(&raw_plugin);
                if plugin.is_empty() {
                    v.plugin_opts = None;
                } else {
                    let explicit_opts = v
                        .plugin_opts
                        .take()
                        .map(|value| value.trim().to_owned())
                        .filter(|value| !value.is_empty());
                    v.plugin_opts = explicit_opts.or(inline_opts);
                    // The *stored* plugin is the canonical name, so the compiler downstream never has
                    // to know that `simple-obfs` and `obfs-local` are the same binary. The *reported*
                    // name is the original, because a message about a plugin has to quote the spelling
                    // the link used or the user cannot find it in their own subscription.
                    if let Some(canonical) = neko_domain::canonical_sip003_plugin(&plugin) {
                        // Iteration 78 removed the one conflict this arm used to report: a
                        // `chacha20-poly1305`/`xchacha20-poly1305` cipher is the `-ietf-` AEAD under
                        // another name, so it no longer sends the node to Xray and no longer collides
                        // with a plugin sing-box can run (`ADR-0210`).
                        v.plugin = Some(canonical.to_owned());
                    } else {
                        // No pinned engine can run an unknown SIP003 plugin, and Xray has no
                        // lossless SIP003 field at all: there is nothing to normalize and no
                        // backend to hand the node to, so it is **dropped** here rather than stored
                        // as a row that can only ever fail (`ADR-0244`).
                        return Err(format!(
                            "SIP003 plugin '{plugin}' is not supported by any pinned engine: \
                             sing-box has no such plugin and Xray has no SIP003 field"
                        ));
                    }
                }
            } else {
                // Plugin options without a plugin have no SIP003 meaning. Avoid carrying a stale
                // option string into exports or runtime compilation.
                v.plugin_opts = None;
            }
        }
        ServerSpec::Hysteria2(v) => {
            if v.password.expose().trim().is_empty() {
                return Err("hysteria2 password is empty".into());
            }
            if v.tls.mode == TlsMode::Disabled {
                v.tls.mode = TlsMode::Tls;
                warnings.push(warn(
                    "repair_hysteria2_tls",
                    "enabled TLS because Hysteria2 requires TLS",
                ));
            }
            normalize_tls(&mut v.tls, &mut warnings)?;
            if v.tls.certificate_pin_sha256.is_some() {
                if v.tls.allow_insecure {
                    return Err(
                        "hysteria2 pinSHA256 cannot be losslessly mapped while insecure TLS is enabled"
                            .into(),
                    );
                }
                warnings.push(warn(
                    "hysteria2_pin_not_rendered",
                    "Hysteria2 pinSHA256 is preserved for export but is not reinterpreted as a sing-box SPKI pin; normal certificate validation remains enabled",
                ));
            }
            if let Some(obfs) = v.obfs.as_mut() {
                *obfs = obfs.trim().to_ascii_lowercase();
                if obfs.is_empty() || obfs == "none" {
                    if *obfs == "none" {
                        warnings.push(warn(
                            "repair_hysteria2_obfs_none",
                            "dropped obfs=none; it means no obfuscation",
                        ));
                    }
                    v.obfs = None;
                    v.obfs_password = None;
                } else if !matches!(obfs.as_str(), "salamander" | "gecko") {
                    return Err(format!("unsupported hysteria2 obfs: {obfs}"));
                } else if v
                    .obfs_password
                    .as_ref()
                    .is_none_or(|p| p.expose().is_empty())
                {
                    return Err("hysteria2 obfs password is empty".into());
                }
            }
            normalize_server_ports("Hysteria2", &mut v.server_ports, &mut warnings)?;
            normalize_hop_interval(&mut v.hop_interval, &mut warnings);
        }
        ServerSpec::Hysteria(v) => {
            v.auth = neko_domain::SecretString::new(v.auth.expose().trim());
            if v.tls.mode == TlsMode::Disabled {
                v.tls.mode = TlsMode::Tls;
                warnings.push(warn(
                    "repair_hysteria_tls",
                    "enabled TLS because Hysteria v1 requires TLS",
                ));
            }
            normalize_tls(&mut v.tls, &mut warnings)?;
            if let Some(obfs) = v.obfs.as_mut() {
                *obfs = obfs.trim().to_ascii_lowercase();
                if obfs.is_empty() || obfs == "none" {
                    v.obfs = None;
                    v.obfs_password = None;
                }
            }
            normalize_server_ports("Hysteria v1", &mut v.server_ports, &mut warnings)?;
            normalize_hop_interval(&mut v.hop_interval, &mut warnings);
        }
        ServerSpec::Http(v) => {
            if v.username
                .as_ref()
                .is_some_and(|value| has_invalid_printable_text(value.expose()))
                || v.password
                    .as_ref()
                    .is_some_and(|value| has_invalid_printable_text(value.expose()))
            {
                return Err("HTTP proxy credentials contain invalid characters".into());
            }
            if v.tls.mode == TlsMode::Disabled {
                warnings.push(warn(
                    "warn_http_proxy_cleartext",
                    "HTTP proxy is cleartext; there is no TLS layer to protect the connection",
                ));
            } else {
                normalize_tls(&mut v.tls, &mut warnings)?;
            }
        }
        ServerSpec::Tuic(v) => {
            validate_uuid("tuic uuid", v.uuid.expose())?;
            warn_compact_uuid("TUIC", v.uuid.expose(), &mut warnings);
            if v.password.expose().trim().is_empty() {
                return Err("tuic password is empty".into());
            }
            if v.tls.mode == TlsMode::Disabled {
                v.tls.mode = TlsMode::Tls;
                warnings.push(warn(
                    "repair_tuic_tls",
                    "enabled TLS because TUIC requires TLS",
                ));
            }
            normalize_tls(&mut v.tls, &mut warnings)?;
            if let Some(cc) = v.congestion_control.as_mut() {
                *cc = cc.trim().to_ascii_lowercase();
                if cc.is_empty() {
                    v.congestion_control = None;
                } else if !matches!(cc.as_str(), "cubic" | "new_reno" | "bbr") {
                    return Err(format!("unsupported TUIC congestion control: {cc}"));
                }
            }
            if let Some(mode) = v.udp_relay_mode.as_mut() {
                *mode = mode.trim().to_ascii_lowercase();
                if mode.is_empty() {
                    v.udp_relay_mode = None;
                } else if !matches!(mode.as_str(), "native" | "quic") {
                    return Err(format!("unsupported TUIC udp relay mode: {mode}"));
                }
            }
            if v.udp_over_stream && v.udp_relay_mode.is_some() {
                v.udp_relay_mode = None;
                warnings.push(warn(
                    "repair_tuic_udp_mode",
                    "dropped udp_relay_mode because udp_over_stream is enabled",
                ));
            }
        }
        ServerSpec::Socks(v) => {
            if !matches!(v.version, SocksVersion::V5) && v.password.is_some() {
                return Err("SOCKS password requires SOCKS5".into());
            }
            if v.username
                .as_ref()
                .is_some_and(|value| has_invalid_printable_text(value.expose()))
                || v.password
                    .as_ref()
                    .is_some_and(|value| has_invalid_printable_text(value.expose()))
            {
                return Err("SOCKS credentials contain invalid characters".into());
            }
        }
        ServerSpec::AnyTls(v) => {
            if v.tls.mode == TlsMode::Disabled {
                v.tls.mode = TlsMode::Tls;
                warnings.push(warn(
                    "repair_anytls_tls",
                    "enabled TLS because AnyTLS requires TLS",
                ));
            }
            normalize_tls(&mut v.tls, &mut warnings)?;
            if v.password.expose().is_empty() {
                return Err("AnyTLS password is empty".into());
            }
            if has_invalid_printable_text(v.password.expose()) {
                return Err("AnyTLS password contains invalid characters".into());
            }
        }
        ServerSpec::Naive(v) => {
            // NaiveProxy is TLS-only. A link that omitted `security` is still a TLS link, and the
            // repair is reported rather than silently changing the stored spec.
            if v.tls.mode == TlsMode::Disabled {
                v.tls.mode = TlsMode::Tls;
                warnings.push(warn(
                    "repair_naive_tls",
                    "enabled TLS because NaiveProxy requires TLS",
                ));
            }
            normalize_tls(&mut v.tls, &mut warnings)?;
            match (&v.username, &v.password) {
                (None, None) => {}
                (Some(username), Some(password)) => {
                    if username.expose().trim().is_empty() {
                        return Err("NaiveProxy username is empty".into());
                    }
                    if password.expose().is_empty() {
                        return Err("NaiveProxy password is empty".into());
                    }
                    if has_invalid_printable_text(username.expose())
                        || has_invalid_printable_text(password.expose())
                    {
                        return Err("NaiveProxy credentials contain invalid characters".into());
                    }
                }
                _ => {
                    return Err("NaiveProxy username and password must be present together".into());
                }
            }
            // sing-box's naive outbound rejects several TLS fields outright rather than ignoring
            // them (`protocol/naive/outbound.go`), and no other pinned engine speaks NaiveProxy at
            // all. The importer's job is to make the node runnable, so the two kinds are treated
            // differently (`ADR-0244`):
            //
            // * a **client preference with no wire meaning for cronet** — `allowInsecure`, `alpn`,
            //   a uTLS fingerprint — is dropped with a warning, and the node runs. The alternative
            //   is a row that cannot start at all;
            // * **REALITY** and a **certificate pin** are security decisions with no expression in
            //   this engine, and dropping either would silently weaken what the user asked for, so
            //   the node is dropped at import rather than stored as a row that can only fail.
            let mut dropped = Vec::new();
            if v.tls.allow_insecure {
                v.tls.allow_insecure = false;
                dropped.push("allowInsecure");
            }
            if !v.tls.alpn.is_empty() {
                v.tls.alpn.clear();
                dropped.push("alpn");
            }
            if v.tls.utls_fingerprint.take().is_some() {
                dropped.push("uTLS fingerprint");
            }
            if !dropped.is_empty() {
                let fields = dropped.join(", ");
                warnings.push(warn(
                    "repair_naive_tls_fields",
                    &format!(
                        "dropped NaiveProxy TLS field(s) that the pinned sing-box outbound cannot \
                         represent: {fields}"
                    ),
                ));
            }
            if v.tls.mode == TlsMode::Reality {
                return Err(
                    "NaiveProxy over REALITY has no pinned engine: sing-box's naive outbound has \
                     no REALITY and Xray has no NaiveProxy outbound"
                        .into(),
                );
            }
            if v.tls.certificate_pin_sha256.is_some() {
                return Err(
                    "NaiveProxy with a certificate pin cannot run on the pinned sing-box: its \
                     naive outbound has no pin field, and dropping the pin would weaken the \
                     certificate the link asked to enforce"
                        .into(),
                );
            }
        }
        // A `Wg` node is now importable from a `wireguard://` link as well as from WARP. The
        // renderer refuses an unusable account at start; saying so at import is the earlier, more
        // useful answer. The tunnel endpoint is validated above like every other endpoint.
        ServerSpec::Wg(v) => {
            if let Some(reason) = v.account.unusable_because() {
                return Err(format!("WireGuard profile cannot be used: {reason}"));
            }
            if let Some(reserved) = &v.account.reserved
                && !reserved.is_empty()
                && reserved.len() != 3
            {
                return Err("WireGuard reserved must be empty or exactly three bytes".into());
            }
        }
        // AmneziaWG arrives from a `.conf` (or a `vpn://` payload), so it is validated here the way
        // WireGuard is: the engine refuses the same config, and refusing at import is what makes the
        // reason readable before a connect.
        ServerSpec::Awg(v) => {
            if let Some(reason) = v.account.unusable_because() {
                return Err(format!("AmneziaWG profile cannot be used: {reason}"));
            }
            if let Some(reserved) = &v.account.reserved
                && !reserved.is_empty()
                && reserved.len() != 3
            {
                return Err("AmneziaWG reserved must be empty or exactly three bytes".into());
            }
            v.obfuscation
                .validate()
                .map_err(|reason| format!("AmneziaWG profile cannot be used: {reason}"))?;
        }
        // A MASQUE node is not built from a share link; it arrives through the acquire flow or the
        // one-shot fold, and both already validate the account. One `Masque` kind now; the old
        // `mx`/`mu` spellings are aliases, and the renderer validates the node (`ADR-0236`).
        ServerSpec::Masque(_) => {}
        // A `mieru` profile: the upstream client refuses an empty server list, an out-of-range MTU
        // and an empty port binding at start-up, so the same facts are refused here where the
        // message can name the profile.
        ServerSpec::Mieru(v) => {
            if v.servers.is_empty() {
                return Err("a mieru profile needs at least one server".into());
            }
            if v.profile_name.trim().is_empty() {
                return Err("a mieru profile needs a profile name".into());
            }
            if v.user.name.trim().is_empty() {
                return Err("a mieru profile needs a user name".into());
            }
            if v.user.password.expose().is_empty() {
                return Err("a mieru profile needs a password".into());
            }
            if let Some(mtu) = v.mtu
                && !(1280..=1500).contains(&mtu)
            {
                return Err(format!(
                    "mieru mtu must be between 1280 and 1500, got {mtu}"
                ));
            }
            for server in &v.servers {
                if server.port_bindings.is_empty() {
                    return Err(format!(
                        "mieru server {} has no port binding",
                        server.host.as_str()
                    ));
                }
                for binding in &server.port_bindings {
                    if binding.first_port() == 0 {
                        return Err("mieru port binding is invalid".into());
                    }
                }
                validate_endpoint(server.host.as_str(), server.first_port())?;
            }
            v.refresh_endpoint();
        }
    }

    apply_transport_host_as_sni(&mut spec, &mut warnings);
    mark_unrenderable_xray_transport(&spec)?;

    Ok(MappingOutcome {
        name: normalize_name(name),
        spec,
        compatibility,
        warnings,
    })
}

/// A VLESS `flow` is meaningful only for raw TCP with TLS or REALITY directly beneath it.
///
/// `xtls-rprx-vision` is not a transport feature: both engines hand the dialed connection to
/// Vision, and Vision finds the TLS conn in a private registry of concrete types (`crypto/tls`,
/// uTLS, and — in `sing-box-lx` only — the fork's own encryption layer). A WebSocket, gRPC, HTTP,
/// HTTPUpgrade or XHTTP connection is a transport wrapper, not the TLS conn, so the lookup fails:
/// upstream sing-box reports `not a valid supported TLS connection`, and Xray reports `XTLS only
/// supports TLS and REALITY directly for now`. A link carrying the flow on such a transport cannot
/// ever connect, and storing it would make a row that fails with a message about a field the user
/// never chose.
///
/// The importer is the right place for the refusal: it skips the entry and reports why, instead of
/// writing a row that only fails when someone tries to use it.
fn validate_vless_flow_transport(
    flow: &str,
    transport: &Transport,
    tls: &neko_domain::TlsOptions,
    encryption: Option<&str>,
) -> Result<(), String> {
    let encrypted_layer = encryption.is_some_and(|value| {
        let value = value.trim();
        !value.is_empty() && !value.eq_ignore_ascii_case("none")
    });
    // lx documents (and Xray implements) Vision over XHTTP when the VLESS encryption layer is set,
    // and over raw TCP when that layer supplies the security. A flow without either is still
    // refused: Vision looks the TLS connection up in a private registry, and a wrapper is not it.
    let vision_transport = matches!(transport, Transport::Tcp)
        || (encrypted_layer && matches!(transport, Transport::Xhttp { .. }));
    if !vision_transport {
        return Err(format!(
            "VLESS flow '{flow}' requires the tcp transport, but this link uses {}",
            transport_label(transport)
        ));
    }
    if tls.mode == TlsMode::Disabled && !encrypted_layer {
        return Err(format!(
            "VLESS flow '{flow}' requires TLS, REALITY or the VLESS encryption layer, but this link has none"
        ));
    }
    Ok(())
}

/// Store only a real VLESS encryption layer.
///
/// The corpus also contains `encryption=auto`, `chacha20-poly1305`, `aes-128-gcm` and `tls` — `VMess`
/// cipher names leaked into VLESS links — and provider tags glued after `none`. None of those is a
/// VLESS layer: the first family is junk, and the second is "no layer". Both are dropped with a
/// warning rather than handed to lx, which would refuse the config at load.
fn normalize_vless_encryption(encryption: &mut Option<String>, warnings: &mut Vec<ImportWarning>) {
    let Some(value) = encryption.take() else {
        return;
    };
    let value = value.trim();
    if value.is_empty()
        || value
            .get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("none"))
    {
        if !value.is_empty() && !value.eq_ignore_ascii_case("none") {
            warnings.push(warn(
                "warn_vless_encryption_noise",
                "dropped provider text appended to VLESS encryption=none",
            ));
        }
        return;
    }
    if value
        .to_ascii_lowercase()
        .starts_with("mlkem768x25519plus.")
    {
        *encryption = Some(value.to_owned());
        return;
    }
    warnings.push(warn(
        "warn_vless_encryption_ignored",
        "dropped an unsupported VLESS encryption value; the link is imported as plain VLESS",
    ));
}

/// `host` in the transport headers and `sni` in the TLS block are two spellings of the name the
/// certificate is checked against. The corpus has 366 TLS links that name only the former.
fn apply_transport_host_as_sni(spec: &mut ServerSpec, warnings: &mut Vec<ImportWarning>) {
    let (tls, transport) = match spec {
        ServerSpec::Vless(v) => (&mut v.tls, Some(&v.transport)),
        ServerSpec::Vmess(v) => (&mut v.tls, Some(&v.transport)),
        ServerSpec::Trojan(v) => (&mut v.tls, Some(&v.transport)),
        _ => return,
    };
    if tls.mode == TlsMode::Disabled || tls.server_name.is_some() {
        return;
    }
    let Some(host) = transport.and_then(transport_host) else {
        return;
    };
    if host.is_empty() {
        return;
    }
    tls.server_name = Some(host.to_owned());
    warnings.push(warn(
        "repair_tls_sni_from_host",
        "used the transport Host header as the TLS server_name because the link had no sni",
    ));
}

fn transport_host(transport: &Transport) -> Option<&str> {
    match transport {
        Transport::WebSocket { host, .. }
        | Transport::Http { host, .. }
        | Transport::HttpUpgrade { host, .. }
        | Transport::Xhttp { host, .. }
        | Transport::TcpHttpHeader { host, .. } => host.as_deref(),
        Transport::Grpc { .. } | Transport::Tcp | Transport::Mkcp { .. } => None,
    }
}

/// A node whose transport only Xray speaks is imported, and a no-TLS VLESS node is kept exactly
/// when Xray will accept it.
///
/// Xray refuses VLESS without TLS **or another encryption layer** — but only when the endpoint is a
/// **public IP address**. Its own check (`infra/conf/xray.go::requiresTransportSecurity`) lets a
/// private or loopback IP, and *any* domain, through. A domain-addressed node therefore runs on the
/// pinned Xray, and marking it unsupported was a defect: 54 of the 110 rows flagged by the first
/// version of this rule were domain-addressed and could be measured.
///
/// Neither sing-box build has either transport, so there is no second engine to fall back to: the
/// remaining subset — a public IP with no TLS and no encryption layer — has no engine at all, and is
/// kept for export with the reason. (`ADR-0233`, amended.)
fn mark_unrenderable_xray_transport(spec: &ServerSpec) -> Result<(), String> {
    // Xray refuses a plaintext VLESS **and a plaintext Trojan** unless the address is in its private
    // set (`validateOutboundTransportSecurity` in `infra/conf/xray.go`). Both are checked here for
    // the same reason: an Xray-only transport plus a refused security shape is a node no pinned
    // engine can start.
    let (transport, tls_mode, encrypted_layer) = match spec {
        ServerSpec::Vless(vless) => (
            &vless.transport,
            vless.tls.mode,
            vless.encryption_layer().is_some(),
        ),
        ServerSpec::Trojan(trojan) => (&trojan.transport, trojan.tls.mode, false),
        _ => return Ok(()),
    };
    let xray_only = matches!(
        transport,
        Transport::TcpHttpHeader { .. } | Transport::Mkcp { .. }
    );
    if !xray_only || tls_mode != TlsMode::Disabled || encrypted_layer {
        return Ok(());
    }
    if !xray_refuses_without_transport_security(spec.endpoint().host.as_str()) {
        // An address in Xray's private set: the config is accepted, so the node is a normal Xray row
        // and must be measured like one.
        return Ok(());
    }
    // Nothing can run this: Xray refuses it by policy, and neither sing-box build has the transport.
    // A stored row would only ever surface as a red `error` at test or connect time, so the link is
    // dropped here and the import reports why (`ADR-0244`).
    let label = match transport {
        Transport::TcpHttpHeader { .. } => "TCP HTTP-header",
        _ => "mKCP",
    };
    let protocol = match spec {
        ServerSpec::Trojan(_) => "Trojan",
        _ => "VLESS",
    };
    Err(format!(
        "{label} is an Xray-only transport, and Xray refuses {protocol} without TLS unless the \
         server address is a private address or a private domain; neither sing-box build has the \
         transport, so no pinned engine can run this node"
    ))
}

/// Xray's own `requiresTransportSecurity`, mirrored field for field.
///
/// The engine's rule is **not** "IP versus domain": it asks whether the address belongs to its
/// private set (`infra/conf/xray.go`). For an IP that is `IsPrivate`, `IsLoopback` or
/// `IsLinkLocalUnicast`; for a domain it is the bundled private-domain matcher
/// (`common/geodata/consts.go`): `lan`, `localdomain`, `example`, `invalid`, `localhost`, `test`,
/// `local`, `home.arpa`, `internal`, and any **dotless** name (`myserver`).
///
/// This distinction was measured, not assumed: `xray run -test` with VLESS `security=none` and
/// `type=tcp&headerType=http` accepts `10.0.0.5`, `localhost` and `myserver`, and refuses both
/// `203.0.113.10` and `cdn.example.com`. It is the reason a normal provider domain is **dropped**
/// at import rather than sent to Xray: the engine would refuse the config at start, which is exactly
/// the red `error` this policy exists to prevent (`ADR-0244`).
fn xray_refuses_without_transport_security(host: &str) -> bool {
    let host = host.trim();
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    match unbracketed.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            !(v4.is_private() || v4.is_loopback() || v4.is_link_local())
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            !(v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local())
        }
        Err(_) => {
            let domain = unbracketed.trim_end_matches('.').to_ascii_lowercase();
            !xray_private_domain(&domain)
        }
    }
}

/// The private half of Xray's `privateDomainMatcher`.
///
/// `Domain_Domain` rules match the name and its subdomains, which is why `foo.local` and
/// `home.arpa` are accepted while `cdn.example.com` is not. The dotless arm is the engine's own
/// regexp (`^[a-z]([a-z0-9-]{0,61}[a-z0-9])?$`) rather than "anything without a dot", so a name with
/// an underscore is still refused — the same answer the engine gives.
fn xray_private_domain(domain: &str) -> bool {
    const SUFFIXES: &[&str] = &[
        "lan",
        "localdomain",
        "example",
        "invalid",
        "localhost",
        "test",
        "local",
        "home.arpa",
        "internal",
    ];
    if SUFFIXES
        .iter()
        .any(|suffix| domain == *suffix || domain.ends_with(&format!(".{suffix}")))
    {
        return true;
    }
    let bytes = domain.as_bytes();
    if bytes.is_empty() || bytes.len() > 63 || bytes.contains(&b'.') {
        return false;
    }
    let first = bytes[0].is_ascii_lowercase();
    let last = bytes[bytes.len() - 1].is_ascii_alphanumeric();
    let body = bytes
        .iter()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-');
    first && last && body
}

/// Validate Hysteria's `server_ports` list and warn when a range enumerates many ports.
fn normalize_server_ports(
    label: &str,
    ports: &mut [String],
    warnings: &mut Vec<ImportWarning>,
) -> Result<(), String> {
    let mut total = 0u32;
    for entry in ports.iter_mut() {
        let Some((start, end)) = entry.split_once(':') else {
            return Err(format!("{label} server port range is malformed: {entry}"));
        };
        let start: u16 = start
            .parse()
            .map_err(|_| format!("{label} server port start is invalid: {start}"))?;
        let end: u16 = end
            .parse()
            .map_err(|_| format!("{label} server port end is invalid: {end}"))?;
        if start == 0 || end == 0 {
            return Err(format!("{label} server port must be greater than zero"));
        }
        if start > end {
            return Err(format!(
                "{label} server port range starts after it ends: {entry}"
            ));
        }
        *entry = format!("{start}:{end}");
        total = total.saturating_add(u32::from(end - start) + 1);
    }
    if total > 8_192 {
        warnings.push(warn(
            "warn_hysteria_wide_port_range",
            &format!(
                "{label} port hopping enumerates {total} ports; the outbound allocates one port per range entry"
            ),
        ));
    }
    Ok(())
}

fn normalize_hop_interval(hop: &mut Option<String>, warnings: &mut Vec<ImportWarning>) {
    let Some(value) = hop.take() else {
        return;
    };
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    let normalized = if value.chars().all(|ch| ch.is_ascii_digit()) {
        format!("{value}s")
    } else {
        value.to_ascii_lowercase()
    };
    if !normalized
        .trim_end_matches(|ch: char| ch.is_ascii_alphabetic())
        .chars()
        .all(|ch| ch.is_ascii_digit())
    {
        warnings.push(warn(
            "warn_hysteria_hop_interval",
            "dropped an unparseable Hysteria hop interval; the engine default applies",
        ));
        return;
    }
    *hop = Some(normalized);
}

fn transport_label(transport: &Transport) -> &'static str {
    match transport {
        Transport::Tcp => "tcp",
        Transport::WebSocket { .. } => "websocket",
        Transport::Grpc { .. } => "grpc",
        Transport::Http { .. } => "http",
        Transport::HttpUpgrade { .. } => "httpupgrade",
        Transport::Xhttp { .. } => "xhttp",
        Transport::TcpHttpHeader { .. } => "tcp-http-header",
        Transport::Mkcp { .. } => "mkcp",
    }
}

pub fn finish_draft(
    name: &str,
    spec: ServerSpec,
) -> Result<(ServerDraft, Vec<ImportWarning>), String> {
    let mapped = normalize_for_sing_box(name, spec)?;
    let dedupe_key = crate::canonical::dedupe_key_v1(&mapped.spec);
    let canonical_uri = crate::export::canonical_uri(&mapped.spec, &mapped.name);
    Ok((
        ServerDraft {
            name: mapped.name,
            spec: mapped.spec,
            compatibility: mapped.compatibility,
            canonical_uri,
            dedupe_key,
        },
        mapped.warnings,
    ))
}

fn normalize_endpoint(spec: &mut ServerSpec) {
    let endpoint = match spec {
        ServerSpec::Vless(v) => &mut v.endpoint,
        ServerSpec::Vmess(v) => &mut v.endpoint,
        ServerSpec::Shadowsocks(v) => &mut v.endpoint,
        ServerSpec::Trojan(v) => &mut v.endpoint,
        ServerSpec::Hysteria(v) => &mut v.endpoint,
        ServerSpec::Hysteria2(v) => &mut v.endpoint,
        ServerSpec::Tuic(v) => &mut v.endpoint,
        ServerSpec::Socks(v) => &mut v.endpoint,
        ServerSpec::Http(v) => &mut v.endpoint,
        ServerSpec::Naive(v) => &mut v.endpoint,
        ServerSpec::AnyTls(v) => &mut v.endpoint,
        // The endpoint that gets trimmed and validated is the **tunnel**, because that is what
        // `ServerSpec::endpoint()` answers and what the user reads (`ADR-0113`, kept by
        // `ADR-0117`). There is no stored sidecar address to normalize: it is loopback by
        // construction, with a port chosen at start time.
        ServerSpec::Wg(v) => &mut v.tunnel,
        ServerSpec::Awg(v) => &mut v.tunnel,
        ServerSpec::Masque(v) => &mut v.tunnel,
        // The cached endpoint is the first server's; the servers were normalised just above.
        ServerSpec::Mieru(v) => &mut v.endpoint,
    };
    endpoint.host = endpoint
        .host
        .trim()
        .trim_matches(|c| c == '[' || c == ']')
        .to_owned();
}

fn normalize_transport(transport: &mut neko_domain::Transport, warnings: &mut Vec<ImportWarning>) {
    match transport {
        neko_domain::Transport::WebSocket { path, host } => {
            if path.trim().is_empty() {
                *path = "/".into();
            }
            if host.as_ref().is_some_and(|v| v.trim().is_empty()) {
                *host = None;
            }
        }
        neko_domain::Transport::Grpc { service_name } => {
            *service_name = service_name.trim().to_owned();
        }
        neko_domain::Transport::Http { path, host } => {
            if path.as_ref().is_some_and(|v| v.trim().is_empty()) {
                *path = None;
            }
            if host.as_ref().is_some_and(|v| v.trim().is_empty()) {
                *host = None;
            }
        }
        neko_domain::Transport::HttpUpgrade { path, host } => {
            if path.trim().is_empty() {
                *path = "/".into();
            }
            if host.as_ref().is_some_and(|v| v.trim().is_empty()) {
                *host = None;
            }
        }
        neko_domain::Transport::Xhttp {
            path, host, extra, ..
        } => {
            if path.trim().is_empty() {
                *path = "/".into();
            }
            if host.as_ref().is_some_and(|v| v.trim().is_empty()) {
                *host = None;
            }
            *extra = extra
                .take()
                .map(|value| value.trim().to_owned())
                .filter(|v| !v.is_empty());
        }
        neko_domain::Transport::TcpHttpHeader { path, host } => {
            *path = path
                .take()
                .map(|value| value.trim().to_owned())
                .filter(|v| !v.is_empty());
            *host = host
                .take()
                .map(|value| value.trim().to_owned())
                .filter(|v| !v.is_empty());
        }
        neko_domain::Transport::Mkcp { header_type, seed } => {
            *header_type = header_type
                .take()
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|v| !v.is_empty() && v != "none");
            *seed = seed
                .take()
                .map(|value| value.trim().to_owned())
                .filter(|v| !v.is_empty());
        }
        neko_domain::Transport::Tcp => {}
    }
    let _ = warnings;
}

fn normalize_tls(
    tls: &mut neko_domain::TlsOptions,
    warnings: &mut Vec<ImportWarning>,
) -> Result<(), String> {
    if let Some(fp) = tls.utls_fingerprint.as_mut() {
        *fp = fp.trim().to_ascii_lowercase();
        if fp == "randomized" {
            *fp = "random".into();
            warnings.push(warn(
                "repair_fingerprint_randomized",
                "mapped fingerprint=randomized to random",
            ));
        }
        if fp.is_empty() {
            tls.utls_fingerprint = None;
        } else if !known_utls_fingerprint(fp) {
            if let Some(canonical) = canonical_truncated_fingerprint(fp) {
                *fp = canonical.to_owned();
                warnings.push(warn(
                    "repair_fingerprint_truncated",
                    "completed a truncated TLS fingerprint to the canonical engine name",
                ));
            } else {
                return Err(format!("unsupported TLS fingerprint: {}", compact(fp)));
            }
        }
    }
    let mut seen = HashSet::new();
    tls.alpn = tls
        .alpn
        .iter()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty() && seen.insert(v.clone()))
        .collect();
    tls.server_name = tls
        .server_name
        .take()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if let Some(server_name) = tls.server_name.as_deref() {
        if tls_server_name_has_port(server_name) {
            warnings.push(warn(
                "repair_tls_server_name_port_runtime",
                "TLS server_name contains a numeric port; the sing-box mapper will strip the port at render time",
            ));
        } else if server_name.contains("://")
            || server_name.chars().any(|ch| matches!(ch, '/' | '?' | '#'))
        {
            warnings.push(warn(
                "warn_tls_server_name_path",
                "TLS server_name contains URL/path syntax; retained unchanged for diagnostics",
            ));
        }
    }
    tls.certificate_pin_sha256 = tls
        .certificate_pin_sha256
        .take()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if let Some(ech) = tls.ech.as_mut() {
        if tls.mode != TlsMode::Tls {
            tls.ech = None;
            warnings.push(warn(
                "warn_ech_requires_tls",
                "dropped ECH because it is only meaningful beside TLS",
            ));
        } else if let Some(value) = ech.config_list.take() {
            let value = value.trim().to_owned();
            if value.len() < 8 || decode_base64_value(&value).is_none() {
                warnings.push(warn(
                    "warn_ech_invalid",
                    "dropped an unparseable ECHConfigList; the rest of the TLS block is kept",
                ));
                tls.ech = None;
            } else {
                ech.config_list = Some(value);
            }
        }
    }
    if let Some(reality) = tls.reality.as_mut() {
        reality.public_key = reality.public_key.trim().to_owned();
        reality.short_id = reality
            .short_id
            .take()
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty());
        if tls.mode != TlsMode::Reality && !reality.public_key.is_empty() {
            tls.mode = TlsMode::Reality;
            warnings.push(warn(
                "repair_reality_inferred",
                "enabled Reality because a Reality public key is present",
            ));
        }
    }
    if tls.mode == TlsMode::Reality {
        let reality = tls.reality.as_ref().ok_or("Reality options are missing")?;
        if reality.public_key.trim().is_empty() {
            return Err("Reality public key is missing".into());
        }
        if let Some(short) = reality.short_id.as_deref().filter(|v| !v.is_empty())
            && (short.len() > 16
                || short.len() % 2 != 0
                || !short.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("invalid Reality short ID: expected even-length hex up to 16 chars".into());
        }
        if tls.utls_fingerprint.is_none() {
            tls.utls_fingerprint = Some("chrome".into());
            warnings.push(warn(
                "repair_reality_fingerprint",
                "defaulted Reality uTLS fingerprint to chrome",
            ));
        }
    } else if tls.mode == TlsMode::Disabled
        && (tls.server_name.is_some()
            || tls.utls_fingerprint.is_some()
            || !tls.alpn.is_empty()
            || tls.allow_insecure)
    {
        tls.mode = TlsMode::Tls;
        warnings.push(warn(
            "repair_tls_inferred",
            "enabled TLS because TLS-specific fields are present",
        ));
    }
    if tls.mode != TlsMode::Disabled && tls.allow_insecure {
        warnings.push(warn(
            "warn_tls_insecure",
            "TLS certificate verification is disabled (allowInsecure)",
        ));
    }
    Ok(())
}

fn has_invalid_printable_text(value: &str) -> bool {
    value.chars().any(|ch| ch == '\u{fffd}' || ch.is_control())
}

fn validate_endpoint(host: &str, port: u16) -> Result<(), String> {
    let host = host.trim();
    if host.is_empty() {
        return Err("server address is empty".into());
    }
    if port == 0 {
        return Err("server port is invalid".into());
    }
    if host.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("server address contains invalid whitespace/control characters".into());
    }
    Ok(())
}

fn validate_uuid(label: &str, value: &str) -> Result<(), String> {
    uuid::Uuid::parse_str(value.trim())
        .map(|_| ())
        .map_err(|_| {
            // Subscriptions frequently place a channel handle where the credential belongs
            // (`vless://t.me.SomeChannel@host`). There is no recoverable identity in that case, so say
            // what was expected instead of only reporting that the value is wrong.
            format!("{label} is invalid (VLESS, VMess and TUIC credentials must be a UUID)")
        })
}

fn warn_compact_uuid(label: &str, value: &str, warnings: &mut Vec<ImportWarning>) {
    let raw = value.trim();
    if raw.len() == 32 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        warnings.push(warn(
            "repair_uuid_compact_runtime",
            &format!(
                "{label} compact 32-hex UUID will be rendered in canonical hyphenated form for sing-box"
            ),
        ));
    }
}

fn known_utls_fingerprint(value: &str) -> bool {
    matches!(
        value,
        "chrome"
            | "firefox"
            | "edge"
            | "safari"
            | "360"
            | "qq"
            | "ios"
            | "android"
            | "random"
            | "unsafe"
            | "randomizednoalpn"
    ) || value.starts_with("hello")
}

/// Complete a fingerprint the provider truncated (`chrome...`, `chr…`).
///
/// A fingerprint is an engine enum, not free text, so a unique prefix is the canonical value. The
/// three-character floor keeps a one-letter tag from matching half the table, and a prefix that
/// matches two names is left alone rather than guessed.
fn canonical_truncated_fingerprint(value: &str) -> Option<&'static str> {
    const CANONICAL: &[&str] = &[
        "chrome",
        "firefox",
        "edge",
        "safari",
        "360",
        "qq",
        "ios",
        "android",
        "random",
        "unsafe",
        "randomizednoalpn",
    ];
    let cleaned = value.trim_end_matches(|ch: char| !ch.is_ascii_alphanumeric());
    if cleaned.len() < 3 {
        return None;
    }
    if cleaned.starts_with("hel") {
        return Some("hello");
    }
    let mut matches = CANONICAL
        .iter()
        .copied()
        .filter(|candidate| candidate.starts_with(cleaned));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn decode_base64_value(value: &str) -> Option<Vec<u8>> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    STANDARD
        .decode(value)
        .or_else(|_| STANDARD_NO_PAD.decode(value))
        .or_else(|_| URL_SAFE.decode(value))
        .or_else(|_| URL_SAFE_NO_PAD.decode(value))
        .ok()
}

fn tls_server_name_has_port(value: &str) -> bool {
    let value = value.trim();
    if value.starts_with('[') {
        return value
            .rsplit_once("]:")
            .is_some_and(|(_, port)| port.parse::<u16>().is_ok());
    }
    value
        .rsplit_once(':')
        .is_some_and(|(host, port)| !host.contains(':') && port.parse::<u16>().is_ok())
}

/// Split a SIP003 `plugin` value into its name and its options.
///
/// # The double-encoded value, which is the defect this handles
///
/// A SIP003 plugin value is `name;k=v;k=v`. Share links percent-encode it, and `parse_ss` decodes the
/// query value once before splitting — which is correct for the ordinary case. A **subscription** that
/// re-encodes a whole share link, though, produces a value that was encoded *twice*: after one decode
/// the separators are still `%3b`, so the split finds no `;` at all, the entire option string becomes
/// the plugin *name*, and the name is then rejected — which is how an ordinary `v2ray-plugin` server
/// came to be reported as
/// `SIP003 plugin 'v2ray-plugin%3bmode%3dwebsocket%3bpath%3d…' is not supported`.
///
/// The decode is applied **only when it is what introduces the separator**. A value that already has
/// its `;` is left exactly as it arrived, so an option string that legitimately contains a `%xx`
/// escape — `path=/a%20b` — is never rewritten into something else. That precision is the point: an
/// unconditional decode would be right about the defect and quietly wrong about the ordinary case.
fn split_shadowsocks_plugin(value: &str) -> (String, Option<String>) {
    let value = value.trim();
    if value.is_empty() {
        return (String::new(), None);
    }
    let decoded;
    let value = if value.contains(';') {
        value
    } else {
        decoded = percent_decode(value);
        if decoded.contains(';') {
            decoded.as_str()
        } else {
            value
        }
    };
    let (plugin, options) = value
        .split_once(';')
        .map_or((value, None), |(plugin, options)| (plugin, Some(options)));
    let plugin = plugin.trim().to_ascii_lowercase();
    let options = options
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    (plugin, options)
}

/// Percent-decode a plugin value, lossily, the way `parse_ss` decodes the rest of a URI.
///
/// Lossy on purpose: an escape that is not valid UTF-8 is a malformed link, and the replacement
/// character keeps the rest of the value usable instead of failing an import over one byte.
fn percent_decode(value: &str) -> String {
    percent_encoding::percent_decode_str(value)
        .decode_utf8_lossy()
        .into_owned()
}

/// Whether this build's sing-box can run `method` — asked of the one table that answers it.
///
/// The list lives in `neko-domain` (`sing_box_shadowsocks_method`) because the compiler needs the
/// same answer, including the `chacha20-poly1305` → `chacha20-ietf-poly1305` projection. A second
/// copy here would be the "importer accepts, compiler refuses" drift that function's own docs warn
/// about (`ADR-0210`).
fn known_shadowsocks_method(method: &str) -> bool {
    neko_domain::sing_box_shadowsocks_method(method).is_some()
}

fn warn(code: &str, message: &str) -> ImportWarning {
    ImportWarning {
        code: code.into(),
        message: message.into(),
    }
}
fn compact(value: &str) -> String {
    let value = value.trim();
    let mut chars = value.chars();
    let head = chars.by_ref().take(32).collect::<String>();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn normalize_without_controls(input: &str) -> String {
    #[derive(Clone, Copy)]
    enum EscapeState {
        Text,
        Esc,
        Csi,
        Osc,
        OscEsc,
        String,
        StringEsc,
    }

    let mut out = String::with_capacity(input.len());
    let mut pending_space = false;
    let mut state = EscapeState::Text;
    for ch in input.chars() {
        state = match state {
            EscapeState::Esc => match ch {
                '[' => EscapeState::Csi,
                ']' => EscapeState::Osc,
                'P' | 'X' | '^' | '_' => EscapeState::String,
                _ => {
                    push_terminal_char(&mut out, &mut pending_space, ch);
                    EscapeState::Text
                }
            },
            EscapeState::Csi => {
                if matches!(ch as u32, 0x40..=0x7e) {
                    EscapeState::Text
                } else {
                    EscapeState::Csi
                }
            }
            EscapeState::Osc => match ch {
                '\u{0007}' | '\u{009c}' => EscapeState::Text,
                '\u{001b}' => EscapeState::OscEsc,
                _ => EscapeState::Osc,
            },
            EscapeState::OscEsc => {
                if ch == '\\' {
                    EscapeState::Text
                } else if ch == '\u{001b}' {
                    EscapeState::OscEsc
                } else {
                    EscapeState::Osc
                }
            }
            EscapeState::String => match ch {
                '\u{009c}' => EscapeState::Text,
                '\u{001b}' => EscapeState::StringEsc,
                _ => EscapeState::String,
            },
            EscapeState::StringEsc => {
                if ch == '\\' {
                    EscapeState::Text
                } else if ch == '\u{001b}' {
                    EscapeState::StringEsc
                } else {
                    EscapeState::String
                }
            }
            EscapeState::Text => match ch {
                '\u{001b}' => EscapeState::Esc,
                '\u{009b}' => EscapeState::Csi,
                '\u{009d}' => EscapeState::Osc,
                '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}' => EscapeState::String,
                _ => {
                    push_terminal_char(&mut out, &mut pending_space, ch);
                    EscapeState::Text
                }
            },
        };
    }
    out.trim().to_owned()
}

fn push_terminal_char(out: &mut String, pending_space: &mut bool, ch: char) {
    if ch.is_whitespace() {
        *pending_space = !out.is_empty();
        return;
    }
    let bidi = matches!(ch as u32, 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069);
    if ch.is_control() || bidi {
        return;
    }
    if *pending_space && !out.is_empty() {
        out.push(' ');
    }
    *pending_space = false;
    out.push(ch);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strips_terminal_and_bidi_controls() {
        assert_eq!(terminal_safe_single_line("a\u{1b}[31m b\u{202e}c"), "a bc");
    }

    #[test]
    fn strips_osc_and_c1_terminal_sequences() {
        assert_eq!(
            terminal_safe_single_line("safe\u{1b}]0;owned\u{7} text\u{009b}31m!"),
            "safe text!"
        );
    }

    #[test]
    fn finish_draft_keeps_optional_canonical_uri() {
        let spec = ServerSpec::Socks(neko_domain::SocksSpec {
            endpoint: neko_domain::Endpoint {
                host: "127.0.0.1".into(),
                port: 1080,
            },
            version: SocksVersion::V5,
            username: None,
            password: None,
            source: neko_domain::SourceMeta {
                source_kind: neko_domain::SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: neko_domain::ImportFormat::Uri,
            },
        });
        let (draft, warnings) = finish_draft("local", spec).expect("finish draft");
        assert!(warnings.is_empty());
        assert_eq!(
            draft.canonical_uri.as_deref(),
            Some("socks5://127.0.0.1:1080#local")
        );
    }

    fn ss_spec(method: &str, plugin: Option<&str>, plugin_opts: Option<&str>) -> ServerSpec {
        ServerSpec::Shadowsocks(neko_domain::ShadowsocksSpec {
            endpoint: neko_domain::Endpoint {
                host: "ss.example".into(),
                port: 8388,
            },
            method: method.into(),
            password: neko_domain::SecretString::new("secret"),
            plugin: plugin.map(str::to_owned),
            plugin_opts: plugin_opts.map(str::to_owned),
            source: neko_domain::SourceMeta {
                source_kind: neko_domain::SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: neko_domain::ImportFormat::Uri,
            },
        })
    }

    #[test]
    fn supported_sip003_plugin_is_normalized_without_runtime_rejection() {
        let mapped = normalize_for_sing_box(
            "ss",
            ss_spec(
                "aes-128-gcm",
                Some(" ObFs-LoCaL;obfs=http;obfs-host=cdn.example "),
                None,
            ),
        )
        .expect("normalize supported plugin");
        assert!(matches!(
            mapped.compatibility,
            RuntimeCompatibility::Supported
        ));
        let ServerSpec::Shadowsocks(spec) = mapped.spec else {
            panic!("expected Shadowsocks");
        };
        assert_eq!(spec.plugin.as_deref(), Some("obfs-local"));
        assert_eq!(
            spec.plugin_opts.as_deref(),
            Some("obfs=http;obfs-host=cdn.example")
        );
    }

    /// Xray's `requiresTransportSecurity`, pinned against the engine's own two matchers
    /// (`infra/conf/xray.go`, `common/geodata/consts.go`).
    #[test]
    fn xray_needs_transport_security_outside_its_private_set() {
        for host in [
            "10.0.0.5",
            "172.16.4.2",
            "192.168.1.2",
            "127.0.0.1",
            "169.254.1.1",
            "::1",
            "fd00::1",
            "localhost",
            "myserver",
            "foo.local",
            "home.arpa",
            "printer.internal",
        ] {
            assert!(
                !super::xray_refuses_without_transport_security(host),
                "{host} is private on Xray and needs no TLS"
            );
        }
        for host in [
            "203.0.113.10",
            "8.8.8.8",
            "2001:4860:4860::8888",
            "cdn.example.com",
            "a.b",
            "my_server",
        ] {
            assert!(
                super::xray_refuses_without_transport_security(host),
                "{host} is outside Xray's private set and needs TLS"
            );
        }
        // The engine lowercases and strips a trailing dot before matching.
        assert!(!super::xray_refuses_without_transport_security(
            "LOCALHOST."
        ));
        assert!(super::xray_refuses_without_transport_security(
            "CDN.Example.COM."
        ));
    }

    /// No pinned engine runs an unknown SIP003 plugin, and Xray has no SIP003 field at all, so the
    /// node is dropped at import rather than stored as a row that can only fail (`ADR-0244`).
    #[test]
    fn an_unknown_sip003_plugin_is_dropped_at_import() {
        let error = normalize_for_sing_box(
            "ss",
            ss_spec("aes-128-gcm", Some("mystery-plugin;mode=test"), None),
        )
        .expect_err("no pinned engine runs this plugin");
        assert!(error.contains("mystery-plugin"), "{error}");
    }

    /// The reported link: `plugin=simple-obfs;obfs=http;obfs-host=…`.
    ///
    /// `simple-obfs` is the *project* whose SIP003 executable is `obfs-local`, so this is an ordinary
    /// server — and it was being reported as `sing-box • unsupported • shadowsocks_sip003_plugin`,
    /// which is a claim about the runtime made on the strength of a spelling.
    #[test]
    fn a_simple_obfs_alias_is_translated_rather_than_rejected() {
        for alias in ["simple-obfs", "Simple-Obfs", "obfs", "obfs-local"] {
            let mapped = normalize_for_sing_box(
                "ss",
                ss_spec(
                    "aes-128-gcm",
                    Some(&format!("{alias};obfs=http;obfs-host=cdn.example")),
                    None,
                ),
            )
            .expect("normalize alias");
            assert!(
                matches!(mapped.compatibility, RuntimeCompatibility::Supported),
                "{alias} must be runnable, not reported as unsupported"
            );
            let ServerSpec::Shadowsocks(spec) = mapped.spec else {
                panic!("expected Shadowsocks");
            };
            assert_eq!(
                spec.plugin.as_deref(),
                Some("obfs-local"),
                "{alias} is the same binary and must be stored under its SIP003 name"
            );
            assert_eq!(
                spec.plugin_opts.as_deref(),
                Some("obfs=http;obfs-host=cdn.example")
            );
        }
    }

    /// The other half of the report: a value that is percent-encoded **twice**, so its separators are
    /// still `%3b` after the one decode `parse_ss` performs. Without the second decode the whole option
    /// string became the plugin name and the server was rejected.
    #[test]
    fn a_double_encoded_sip003_value_is_split_after_decoding() {
        let mapped = normalize_for_sing_box(
            "ss",
            ss_spec(
                "aes-128-gcm",
                Some("v2ray-plugin%3bmode%3dwebsocket%3bpath%3d%2Fws%3bhost%3Dcdn.example%3btls"),
                None,
            ),
        )
        .expect("normalize double-encoded value");
        assert!(matches!(
            mapped.compatibility,
            RuntimeCompatibility::Supported
        ));
        let ServerSpec::Shadowsocks(spec) = mapped.spec else {
            panic!("expected Shadowsocks");
        };
        assert_eq!(spec.plugin.as_deref(), Some("v2ray-plugin"));
        assert_eq!(
            spec.plugin_opts.as_deref(),
            Some("mode=websocket;path=/ws;host=cdn.example;tls")
        );
    }

    /// The precision that keeps the fix from being a new bug: an option value that legitimately
    /// contains a `%xx` escape is not decoded, because the value already has its `;` separator.
    #[test]
    fn an_ordinary_option_escape_is_left_alone() {
        let (plugin, opts) = split_shadowsocks_plugin("obfs-local;obfs=http;obfs-host=a%2Fb");
        assert_eq!(plugin, "obfs-local");
        assert_eq!(opts.as_deref(), Some("obfs=http;obfs-host=a%2Fb"));
    }

    /// Iteration 78 retired the one backend conflict this normalizer could report (`ADR-0210`): a
    /// `chacha20-poly1305` node is the `-ietf-` AEAD under another name, so both it and its SIP003
    /// plugin run on stock sing-box — and the two no longer need different engines.
    #[test]
    fn a_chacha_alias_with_a_sip003_plugin_is_supported() {
        let mapped = normalize_for_sing_box(
            "ss",
            ss_spec("chacha20-poly1305", Some("obfs-local"), Some("obfs=http")),
        )
        .expect("chacha alias with a plugin is an ordinary node");
        assert!(matches!(
            mapped.compatibility,
            RuntimeCompatibility::Supported
        ));
        let ServerSpec::Shadowsocks(spec) = mapped.spec else {
            panic!("expected Shadowsocks");
        };
        assert_eq!(spec.method, "chacha20-poly1305");
        assert_eq!(spec.plugin.as_deref(), Some("obfs-local"));
    }

    #[test]
    fn stable_display_name_converts_flags_and_strips_emoji() {
        assert_eq!(
            stable_display_name("🇩🇪 Germany | 🌐 | [BL]"),
            "[DE] Germany | [BL]"
        );
        assert_eq!(
            stable_display_name("👨‍💻 Dev Server ⚡ fast"),
            "Dev Server fast"
        );
    }

    #[test]
    fn stable_display_name_strips_rtl_runs_and_keeps_ascii() {
        assert_eq!(
            stable_display_name("🇸🇦 node مرحبا \u{202e}hidden"),
            "[SA] node hidden"
        );
        assert_eq!(normalize_name("🌐⚡"), "noname");
        assert_eq!(normalize_name("🇯🇵 🌐 ⚡"), "[JP]");
    }

    fn naive_spec(tls: neko_domain::TlsOptions) -> ServerSpec {
        ServerSpec::Naive(neko_domain::NaiveSpec {
            endpoint: neko_domain::Endpoint {
                host: "naive.example".into(),
                port: 443,
            },
            username: Some(neko_domain::SecretString::new("alice")),
            password: Some(neko_domain::SecretString::new("secret")),
            quic: false,
            tls,
            source: neko_domain::SourceMeta {
                source_kind: neko_domain::SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: neko_domain::ImportFormat::Uri,
            },
        })
    }

    #[test]
    fn naive_tls_is_enabled_and_a_plain_profile_is_supported() {
        let mapped =
            normalize_for_sing_box("naive", naive_spec(neko_domain::TlsOptions::default()))
                .expect("normalize naive");
        assert!(matches!(
            mapped.compatibility,
            RuntimeCompatibility::Supported
        ));
        let ServerSpec::Naive(spec) = mapped.spec else {
            panic!("expected Naive");
        };
        assert_eq!(spec.tls.mode, TlsMode::Tls);
        assert!(
            mapped
                .warnings
                .iter()
                .any(|warning| warning.code == "repair_naive_tls")
        );
    }

    /// `ADR-0244`: a naive node must be **made runnable**, not stored as a row that can only fail.
    ///
    /// A client preference cronet has no field for (`allowInsecure`, `alpn`, a uTLS fingerprint) is
    /// dropped with a warning and the node runs. The two that are security decisions with no
    /// expression in any pinned engine — REALITY and a certificate pin — are refused at import.
    #[test]
    fn naive_tls_preferences_are_dropped_and_the_node_stays_runnable() {
        for tls in [
            neko_domain::TlsOptions {
                mode: TlsMode::Tls,
                allow_insecure: true,
                ..neko_domain::TlsOptions::default()
            },
            neko_domain::TlsOptions {
                mode: TlsMode::Tls,
                alpn: vec!["h2".into()],
                ..neko_domain::TlsOptions::default()
            },
            neko_domain::TlsOptions {
                mode: TlsMode::Tls,
                utls_fingerprint: Some("chrome".into()),
                ..neko_domain::TlsOptions::default()
            },
        ] {
            let mapped = normalize_for_sing_box("naive", naive_spec(tls.clone()))
                .expect("a droppable preference still yields a node");
            assert!(
                matches!(mapped.compatibility, RuntimeCompatibility::Supported),
                "expected a runnable node for {tls:?}"
            );
            assert!(
                mapped
                    .warnings
                    .iter()
                    .any(|warning| warning.code == "repair_naive_tls_fields"),
                "the drop is reported: {tls:?}"
            );
            let ServerSpec::Naive(spec) = mapped.spec else {
                panic!("expected Naive");
            };
            assert!(!spec.tls.allow_insecure);
            assert!(spec.tls.alpn.is_empty());
            assert!(spec.tls.utls_fingerprint.is_none());
        }
    }

    #[test]
    fn naive_reality_and_a_certificate_pin_are_dropped_at_import() {
        for tls in [
            neko_domain::TlsOptions {
                mode: TlsMode::Reality,
                reality: Some(neko_domain::RealityOptions {
                    public_key: "0123456789abcdef".into(),
                    short_id: None,
                }),
                ..neko_domain::TlsOptions::default()
            },
            neko_domain::TlsOptions {
                mode: TlsMode::Tls,
                certificate_pin_sha256: Some("AAAA".into()),
                ..neko_domain::TlsOptions::default()
            },
        ] {
            assert!(
                normalize_for_sing_box("naive", naive_spec(tls.clone())).is_err(),
                "no pinned engine can express {tls:?}"
            );
        }
    }

    #[test]
    fn naive_credentials_must_be_present_together() {
        let mut spec = naive_spec(neko_domain::TlsOptions::default());
        let ServerSpec::Naive(naive) = &mut spec else {
            unreachable!()
        };
        naive.password = None;
        assert!(normalize_for_sing_box("naive", spec).is_err());
    }

    #[test]
    fn trims_endpoint_brackets_and_whitespace() {
        let mut spec = ServerSpec::Socks(neko_domain::SocksSpec {
            endpoint: neko_domain::Endpoint {
                host: "  [2001:db8::1]  ".into(),
                port: 1080,
            },
            version: SocksVersion::V5,
            username: None,
            password: None,
            source: neko_domain::SourceMeta {
                source_kind: neko_domain::SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: neko_domain::ImportFormat::Uri,
            },
        });
        let mapped = normalize_for_sing_box("x", spec.clone()).expect("normalize");
        assert_eq!(mapped.spec.endpoint().host, "2001:db8::1");
        if let ServerSpec::Socks(v) = &mut spec {
            v.endpoint.host.clear();
        }
        assert!(normalize_for_sing_box("x", spec).is_err());
    }

    fn vless_spec(flow: Option<&str>, transport: Transport, tls: TlsMode) -> ServerSpec {
        ServerSpec::Vless(neko_domain::VlessSpec {
            endpoint: neko_domain::Endpoint {
                host: "example.com".into(),
                port: 443,
            },
            uuid: neko_domain::SecretString::new("00000000-0000-0000-0000-000000000001"),
            flow: flow.map(str::to_owned),
            encryption: None,
            transport,
            tls: neko_domain::TlsOptions {
                mode: tls,
                reality: (tls == TlsMode::Reality).then_some(neko_domain::RealityOptions {
                    public_key: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into(),
                    short_id: None,
                }),
                ..neko_domain::TlsOptions::default()
            },
            packet_encoding: None,
            source: neko_domain::SourceMeta {
                source_kind: neko_domain::SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: neko_domain::ImportFormat::Uri,
            },
        })
    }

    /// Vision needs the TLS conn itself, not a transport wrapper. Both engines reject the
    /// combination at dial time, so the importer refuses the link instead of writing a row that can
    /// never connect (`ADR-0226`).
    #[test]
    fn a_vision_flow_is_refused_on_a_transport_it_cannot_use() {
        let xhttp = vless_spec(
            Some("xtls-rprx-vision"),
            Transport::Xhttp {
                path: "/".into(),
                host: None,
                mode: neko_domain::XhttpMode::default(),
                extra: None,
            },
            TlsMode::Tls,
        );
        let error =
            normalize_for_sing_box("x", xhttp).expect_err("vision over xhttp cannot connect");
        assert!(error.contains("xhttp"), "{error}");

        let grpc = vless_spec(
            Some("xtls-rprx-vision"),
            Transport::Grpc {
                service_name: String::new(),
            },
            TlsMode::Reality,
        );
        let error = normalize_for_sing_box("x", grpc).expect_err("vision over gRPC cannot connect");
        assert!(error.contains("grpc"), "{error}");

        let http = vless_spec(
            Some("xtls-rprx-vision"),
            Transport::Http {
                path: Some("/".into()),
                host: None,
            },
            TlsMode::Disabled,
        );
        let error = normalize_for_sing_box("x", http).expect_err("vision over HTTP cannot connect");
        assert!(error.contains("http"), "{error}");
    }

    #[test]
    fn a_vision_flow_also_needs_tls_or_reality_even_on_tcp() {
        let plain = vless_spec(Some("xtls-rprx-vision"), Transport::Tcp, TlsMode::Disabled);
        let error = normalize_for_sing_box("x", plain).expect_err("vision needs encryption");
        assert!(
            error.contains("TLS, REALITY or the VLESS encryption layer"),
            "{error}"
        );
    }

    #[test]
    fn a_vision_flow_stays_on_tcp_with_tls_or_reality() {
        for mode in [TlsMode::Tls, TlsMode::Reality] {
            let mapped = normalize_for_sing_box(
                "x",
                vless_spec(Some("xtls-rprx-vision"), Transport::Tcp, mode),
            )
            .expect("vision over raw TLS is valid");
            assert!(
                matches!(&mapped.spec, ServerSpec::Vless(v) if v.flow.as_deref() == Some("xtls-rprx-vision"))
            );
        }
    }

    fn trojan_spec(host: &str, tls: TlsMode) -> ServerSpec {
        ServerSpec::Trojan(neko_domain::TrojanSpec {
            endpoint: neko_domain::Endpoint {
                host: host.into(),
                port: 80,
            },
            password: neko_domain::SecretString::new("secret"),
            transport: Transport::TcpHttpHeader {
                path: Some("/".into()),
                host: Some("cdn.example.com".into()),
            },
            tls: neko_domain::TlsOptions {
                mode: tls,
                ..neko_domain::TlsOptions::default()
            },
            source: neko_domain::SourceMeta {
                source_kind: neko_domain::SourceKind::Manual,
                source_name: None,
                imported_at_ms: 0,
                original_format: neko_domain::ImportFormat::Uri,
            },
        })
    }

    /// Xray refuses a plaintext Trojan on an address outside its private set, and neither sing-box
    /// build speaks the Xray-only transport. A structured import (an Xray JSON profile) can still
    /// produce this shape, so the same drop-at-import rule applies as for VLESS (`ADR-0244`).
    #[test]
    fn a_plaintext_trojan_with_an_xray_only_transport_is_dropped_outside_the_private_set() {
        assert!(
            normalize_for_sing_box("t", trojan_spec("cdn.example.com", TlsMode::Disabled)).is_err(),
            "Xray refuses a plaintext Trojan on a public domain, and no other engine has the transport"
        );
        assert!(
            normalize_for_sing_box("t", trojan_spec("10.0.0.5", TlsMode::Disabled)).is_ok(),
            "a private address is in Xray's set and runs"
        );
        assert!(
            normalize_for_sing_box("t", trojan_spec("cdn.example.com", TlsMode::Tls)).is_ok(),
            "Trojan over TLS is what the protocol expects"
        );
    }
}

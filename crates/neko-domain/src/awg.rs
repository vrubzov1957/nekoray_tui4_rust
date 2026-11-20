//! `AmneziaWG` 2.0/3.x: the obfuscation parameters a `.conf` carries on top of `WireGuard`.
//!
//! # Why this is its own node kind
//!
//! An `AmneziaWG` server does not speak plain `WireGuard`. It reshapes the handshake and the transport
//! packets (`S1…S4`, `H1…H4`), may send a controlled packet sequence first (`I1…I5`), and in 3.x
//! encrypts the packet headers (`HeaderProtectionKey`) and pads every datagram
//! (`ContentPaddingAddition`, `RandomTrailers`). Xray's `wireguard` outbound has no field for any of
//! that, so rendering a `.conf` through it would produce a tunnel that looks correct and never comes
//! up. The engine that does speak it is the `sing-box-lx` build; the product reaches it through a
//! loopback SOCKS sidecar exactly as it reaches a `WGx` node through Xray (`ADR-0117`, `ADR-0209`).
//!
//! # What is stored, and why verbatim
//!
//! The `H` and 3.x timing fields are "a number or a `min-max` range" on the wire. They are kept as
//! [`WgRange`] — a validated canonical string — rather than as numbers, because `"3-7"` has no
//! numeric equivalent and an imported profile must not silently lose half of its configuration.
//! `I1…I5` are kept as the original tag strings for the same reason: they are a small language
//! (`<b 0x…>`, `<r N>`, `<t>`, `<c>`) and re-encoding it here would be a second parser.

use crate::server::{Endpoint, SecretString, SourceMeta};
use crate::warp_node::WgAccount;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// A WireGuard/AmneziaWG "number or inclusive `min-max` range".
///
/// The canonical form is what both the `.conf` and the engine's JSON accept: `"N"` for a single
/// value, `"N-M"` for a range. Zero (`"0"`/`"0-0"`) is the same as unset for every field that uses
/// this type, and the parser normalises it to `"0"` rather than dropping it — a caller that wants
/// "unset" tests [`WgRange::is_zero`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WgRange(String);

impl WgRange {
    /// Validate and canonicalise `text`.
    ///
    /// # Errors
    ///
    /// A sentence naming the offending value when it is neither `N` nor `N-M`, has a value above
    /// `u32`, or has `min > max`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("the value is empty".to_owned());
        }
        let mut parts = text.split('-');
        let first = parts.next().unwrap_or_default().trim();
        let start = first
            .parse::<u32>()
            .map_err(|_| format!("{text:?} is not a number or a `min-max` range"))?;
        let end = match parts.next() {
            None => start,
            Some(second) => {
                let second = second.trim();
                let end = second
                    .parse::<u32>()
                    .map_err(|_| format!("{text:?} is not a number or a `min-max` range"))?;
                if end < start {
                    return Err(format!("{text:?} has the range start above its end"));
                }
                end
            }
        };
        if parts.next().is_some() {
            return Err(format!("{text:?} has more than two range parts"));
        }
        let canonical = if end == start {
            start.to_string()
        } else {
            format!("{start}-{end}")
        };
        Ok(Self(canonical))
    }

    /// The canonical text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the value is zero, which every engine treats as "unset".
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.0 == "0"
    }
}

impl fmt::Display for WgRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for WgRange {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for WgRange {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// The `AmneziaWG` fields promoted onto a `wireguard` endpoint by `sing-box-lx`.
///
/// Every field is optional: a profile that sets none of them is plain `WireGuard`, and that is the
/// distinction [`Self::is_set`] makes. The serde names are the engine's JSON names, so a spec is
/// also a faithful record of what the sidecar was asked to launch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwgObfuscation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jc: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jmin: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jmax: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s1: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s2: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s4: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h1: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h2: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h3: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h4: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i3: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i4: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i5: Option<String>,
    /// AWG 3.x header cipher key. A secret: it must match the server's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_protection_key: Option<SecretString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_padding_addition: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rekey_after_time: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rekey_timeout: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reject_after_time: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepalive_timeout: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_handshake_attempts: Option<WgRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub random_trailers: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable_cookies: Option<bool>,
}

impl AwgObfuscation {
    /// Whether any field is set — the difference between a plain `WireGuard` node and an AWG one.
    #[must_use]
    pub fn is_set(&self) -> bool {
        *self != Self::default()
    }

    /// The AWG 3.x rule: with a header-protection key every `S` field is a nonce carrier and must be
    /// at least 12 bytes.
    ///
    /// # Errors
    ///
    /// The field name and the rule when a profile violates it. The engine refuses the config too;
    /// refusing at import is what makes the reason readable before a connect.
    pub fn validate(&self) -> Result<(), String> {
        if self.header_protection_key.is_none() {
            return Ok(());
        }
        for (name, value) in [
            ("S1", self.s1),
            ("S2", self.s2),
            ("S3", self.s3),
            ("S4", self.s4),
        ] {
            if value.unwrap_or(0) < 12 {
                return Err(format!(
                    "{name} = {} is below 12; with `HeaderProtectionKey` every S1…S4 field carries \
                     the header cipher's nonce, so all four must be at least 12",
                    value.unwrap_or(0)
                ));
            }
        }
        Ok(())
    }
}

/// An `AmneziaWG` node: the tunnel, the device, and the parameters that make it `AmneziaWG`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AwgSpec {
    /// The peer endpoint the tunnel is built to.
    pub tunnel: Endpoint,
    /// The device facts `WireGuard` and `AmneziaWG` share.
    pub account: WgAccount,
    /// `PersistentKeepalive` as written — a number or, under 3.x, a `min-max` range.
    ///
    /// Separate from [`WgAccount::keepalive`], which is a plain `u16`: importing `"25-35"` into that
    /// field would truncate it, and the truncation is invisible until the session goes cold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepalive: Option<WgRange>,
    /// `AllowedIPs`, as written. Empty means the usual client route (`0.0.0.0/0`, `::/0`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_ips: Vec<String>,
    /// The AWG parameters. [`AwgObfuscation::is_set`] is true for every node of this type.
    pub obfuscation: AwgObfuscation,
    pub source: SourceMeta,
}

impl fmt::Debug for AwgSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AwgSpec")
            .field("tunnel", &self.tunnel)
            .field("account", &self.account)
            .field("keepalive", &self.keepalive)
            .field("allowed_ips", &self.allowed_ips)
            .field("obfuscation", &self.obfuscation)
            .field("source", &self.source)
            .finish()
    }
}

impl AwgSpec {
    /// Export the node as an `AmneziaWG` `.conf`.
    ///
    /// The product promises that an imported `.conf` can be copied back out (`ADR-0206`); for an AWG
    /// node that means every obfuscation field must be written, not only the `WireGuard` half.
    #[must_use]
    pub fn to_awg_conf(&self) -> String {
        use std::fmt::Write as _;

        let mut out = String::new();
        let _ = writeln!(out, "[Interface]");
        let _ = writeln!(out, "PrivateKey = {}", self.account.private_key.expose());
        let mut addresses = Vec::new();
        if !self.account.address_v4.trim().is_empty() {
            addresses.push(format!("{}/32", self.account.address_v4.trim()));
        }
        if !self.account.address_v6.trim().is_empty() {
            addresses.push(format!("{}/128", self.account.address_v6.trim()));
        }
        let _ = writeln!(out, "Address = {}", addresses.join(", "));
        let _ = writeln!(out, "MTU = {}", self.account.mtu);
        let o = &self.obfuscation;
        for (key, value) in [("Jc", o.jc), ("Jmin", o.jmin), ("Jmax", o.jmax)] {
            if let Some(value) = value {
                let _ = writeln!(out, "{key} = {value}");
            }
        }
        for (key, value) in [("S1", o.s1), ("S2", o.s2), ("S3", o.s3), ("S4", o.s4)] {
            if let Some(value) = value {
                let _ = writeln!(out, "{key} = {value}");
            }
        }
        for (key, value) in [("H1", &o.h1), ("H2", &o.h2), ("H3", &o.h3), ("H4", &o.h4)] {
            if let Some(value) = value {
                let _ = writeln!(out, "{key} = {value}");
            }
        }
        for (key, value) in [
            ("I1", &o.i1),
            ("I2", &o.i2),
            ("I3", &o.i3),
            ("I4", &o.i4),
            ("I5", &o.i5),
        ] {
            if let Some(value) = value.as_ref().filter(|v| !v.trim().is_empty()) {
                let _ = writeln!(out, "{key} = {value}");
            }
        }
        if let Some(key) = &o.header_protection_key {
            let _ = writeln!(out, "HeaderProtectionKey = {}", key.expose());
        }
        for (key, value) in [
            ("ContentPaddingAddition", &o.content_padding_addition),
            ("RekeyAfterTime", &o.rekey_after_time),
            ("RekeyTimeout", &o.rekey_timeout),
            ("RejectAfterTime", &o.reject_after_time),
            ("KeepaliveTimeout", &o.keepalive_timeout),
            ("MaxHandshakeAttempts", &o.max_handshake_attempts),
        ] {
            if let Some(value) = value {
                let _ = writeln!(out, "{key} = {value}");
            }
        }
        if o.random_trailers == Some(true) {
            let _ = writeln!(out, "RandomTrailers = on");
        }
        if o.disable_cookies == Some(true) {
            let _ = writeln!(out, "DisableCookies = on");
        }
        let _ = writeln!(out);
        let _ = writeln!(out, "[Peer]");
        let _ = writeln!(out, "PublicKey = {}", self.account.peer_public_key);
        if let Some(psk) = &self.account.pre_shared_key {
            let _ = writeln!(out, "PresharedKey = {}", psk.expose());
        }
        let allowed = if self.allowed_ips.is_empty() {
            "0.0.0.0/0, ::/0".to_owned()
        } else {
            self.allowed_ips.join(", ")
        };
        let _ = writeln!(out, "AllowedIPs = {allowed}");
        let _ = writeln!(out, "Endpoint = {}:{}", self.tunnel.host, self.tunnel.port);
        if let Some(keepalive) = &self.keepalive {
            let _ = writeln!(out, "PersistentKeepalive = {keepalive}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_validated_and_canonicalised() {
        assert_eq!(WgRange::parse("25").unwrap().as_str(), "25");
        assert_eq!(WgRange::parse("25-35").unwrap().as_str(), "25-35");
        assert_eq!(WgRange::parse(" 3 - 7 ").unwrap().as_str(), "3-7");
        assert_eq!(WgRange::parse("5-5").unwrap().as_str(), "5");
        assert!(WgRange::parse("7-3").is_err());
        assert!(WgRange::parse("1-2-3").is_err());
        assert!(WgRange::parse("").is_err());
        assert!(WgRange::parse("x").is_err());
    }

    #[test]
    fn a_header_protection_key_requires_four_nonce_carriers() {
        let mut o = AwgObfuscation {
            header_protection_key: Some(SecretString::new("key")),
            s1: Some(12),
            s2: Some(20),
            s3: Some(40),
            s4: Some(11),
            ..AwgObfuscation::default()
        };
        let error = o.validate().expect_err("S4 is too short");
        assert!(error.contains("S4 = 11"), "{error}");
        o.s4 = Some(12);
        o.validate().expect("all four are long enough");
    }

    #[test]
    fn debug_does_not_print_the_header_key() {
        let o = AwgObfuscation {
            header_protection_key: Some(SecretString::new("super-secret-key")),
            ..AwgObfuscation::default()
        };
        let rendered = format!("{o:?}");
        assert!(!rendered.contains("super-secret-key"), "{rendered}");
        assert!(rendered.contains("<redacted>"), "{rendered}");
    }
}

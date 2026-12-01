#![allow(clippy::doc_markdown)]

//! ProtonVPN's public vocabulary: the facts a node name, a panel and a diagnostic may show.
//!
//! Nothing here is a secret. The seed, the access/refresh tokens and the WireGuard private key are
//! [`neko_runtime::proton::ProtonAccount`]'s, written to one `0600` file and never carried by these
//! types (research doc §7.2).
//!
//! # Why the port list is a constant
//!
//! Proton's API does not return the WireGuard port; the official export writes `51820` and the
//! alternate list is the one measured to reach the same servers (research doc §6.10). A random port
//! outside this list does not answer, so the UI offers exactly these and no free-form value.

use serde::{Deserialize, Serialize};

/// The official API origin. Constants live here so no small third-party backend can be baked in
/// (research doc §9).
pub const PROTON_API_BASE: &str = "https://vpn-api.proton.me";

/// The port the official Proton WireGuard export uses.
pub const PROTON_DEFAULT_PORT: u16 = 51820;

/// The alternate WireGuard ports measured to answer on Proton's free servers.
///
/// Sorted ascending as the UI lists them. `5061` was measured **not** to answer; random ports
/// outside this list did not either, so this is not "any UDP port".
pub const PROTON_PORTS: &[u16] = &[80, 88, 123, 443, 500, 1194, 1224, 4500, 4569, 5060, 51820];

/// Proton's default `I1`: the 1250-byte QUIC Initial the Android client writes into every exported
/// profile (research doc §6.9). Public packet bytes, not a secret.
///
/// This is the Proton chain rather than the WARP one: both are QUIC Initials, but the measured
/// Proton profile is this exact signature and mixing the recipes would be an invented profile.
pub const PROTON_DEFAULT_I1_HEX: &str = "ce000000010897a297ecc34cd6dd000044d0ec2e2e1ea2991f467ace4222129b5a098823784694b4897b9986ae0b7280135fa85e196d9ad980b150122129ce2a9379531b0fd3e871ca5fdb883c369832f730e272d7b8b74f393f9f0fa43f11e510ecb2219a52984410c204cf875585340c62238e14ad04dff382f2c200e0ee22fe743b9c6b8b043121c5710ec289f471c91ee414fca8b8be8419ae8ce7ffc53837f6ade262891895f3f4cecd31bc93ac5599e18e4f01b472362b8056c3172b513051f8322d1062997ef4a383b01706598d08d48c221d30e74c7ce000cdad36b706b1bf9b0607c32ec4b3203a4ee21ab64df336212b9758280803fcab14933b0e7ee1e04a7becce3e2633f4852585c567894a5f9efe9706a151b615856647e8b7dba69ab357b3982f554549bef9256111b2d67afde0b496f16962d4957ff654232aa9e845b61463908309cfd9de0a6abf5f425f577d7e5f6440652aa8da5f73588e82e9470f3b21b27b28c649506ae1a7f5f15b876f56abc4615f49911549b9bb39dd804fde182bd2dcec0c33bad9b138ca07d4a4a1650a2c2686acea05727e2a78962a840ae428f55627516e73c83dd8893b02358e81b524b4d99fda6df52b3a8d7a5291326e7ac9d773c5b43b8444554ef5aea104a738ed650aa979674bbed38da58ac29d87c29d387d80b526065baeb073ce65f075ccb56e47533aef357dceaa8293a523c5f6f790be90e4731123d3c6152a70576e90b4ab5bc5ead01576c68ab633ff7d36dcde2a0b2c68897e1acfc4d6483aaaeb635dd63c96b2b6a7a2bfe042f6aed82e5363aa850aace12ee3b1a93f30d8ab9537df483152a5527faca21efc9981b304f11fc95336f5b9637b174c5a0659e2b22e159a9fed4b8e93047371175b1d6d9cc8ab745f3b2281537d1c75fb9451871864efa5d184c38c185fd203de206751b92620f7c369e031d2041e152040920ac2c5ab5340bfc9d0561176abf10a147287ea90758575ac6a9f5ac9f390d0d5b23ee12af583383d994e22c0cf42383834bcd3ada1b3825a0664d8f3fb678261d57601ddf94a8a68a7c273a18c08aa99c7ad8c6c42eab67718843597ec9930457359dfdfbce024afc2dcf9348579a57d8d3490b2fa99f278f1c37d87dad9b221acd575192ffae1784f8e60ec7cee4068b6b988f0433d96d6a1b1865f4e155e9fe020279f434f3bf1bd117b717b92f6cd1cc9bea7d45978bcc3f24bda631a36910110a6ec06da35f8966c9279d130347594f13e9e07514fa370754d1424c0a1545c5070ef9fb2acd14233e8a50bfc5978b5bdf8bc1714731f798d21e2004117c61f2989dd44f0cf027b27d4019e81ed4b5c31db347c4a3a4d85048d7093cf16753d7b0d15e078f5c7a5205dc2f87e330a1f716738dce1c6180e9d02869b5546f1c4d2748f8c90d9693cba4e0079297d22fd61402dea32ff0eb69ebd65a5d0b687d87e3a8b2c42b648aa723c7c7daf37abcc4bb85caea2ee8f55bec20e913b3324ab8f5c3304f820d42ad1b9f2ffc1a3af9927136b4419e1e579ab4c2ae3c776d293d397d575df181e6cae0a4ada5d67ecea171cca3288d57c7bbdaee3befe745fb7d634f70386d873b90c4d6c6596bb65af68f9e5121e67ebf0d89d3c909ceedfb32ce9575a7758ff080724e1ab5d5f43074ecb53a479af21ed03d7b6899c36631c0166f9d47e5e1d4528a5d3d3f744029c4b1c190cbfbad06f5f83f7ad0429fa9a2719c56ffe3783460e166de2d8";

/// The junk packet count and size range Proton's exported profiles use (`Jc/Jmin/Jmax`).
pub const PROTON_DEFAULT_JC: u16 = 3;
pub const PROTON_DEFAULT_JMIN: u16 = 1;
pub const PROTON_DEFAULT_JMAX: u16 = 3;

/// The address Proton assigns inside the WireGuard tunnel, and its internal resolver.
pub const PROTON_TUNNEL_ADDRESS_V4: &str = "10.2.0.2";
pub const PROTON_TUNNEL_DNS_V4: &str = "10.2.0.1";
pub const PROTON_TUNNEL_MTU: u16 = 1420;

/// The plan limits the account actually reports.
///
/// `data_limit = None` is **unlimited**, which is what Proton Free is today; a `Some` value is the
/// future format only and is rendered as `10G/acc`. `max_connect` is the API's own number, not the
/// marketing page's "1 device at a time": the two disagree and the API is the per-account truth
/// (research doc §7.4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtonAccountSummary {
    /// `free`, `plus`, … from `/vpn/v2`'s `PlanName`.
    pub plan: String,
    /// `/vpn/v2`'s `MaxConnect`.
    pub max_connect: u32,
    /// `None` is unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_limit: Option<u64>,
    /// The certificate mode the account currently holds: `session`, `persistent`, or empty.
    pub cert_mode: String,
    /// The certificate's expiry, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_expires_at: Option<i64>,
    /// When the certificate should be renewed, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_at: Option<i64>,
    /// The device name registered with the certificate.
    pub device_name: String,
}

/// One free logical server, as the acquire panel selects it.
///
/// The `entry_ip` and `public_key` are the two facts a node needs; both are public. `score` and
/// `load` are the API's ranking inputs and are shown as a hint, not as a promise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtonServerSummary {
    pub id: String,
    pub name: String,
    pub country: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    pub tier: u32,
    pub load: u32,
    pub score: f64,
    pub entry_ip: String,
    pub exit_ip: String,
    pub public_key: String,
    pub status: u32,
}

impl ProtonServerSummary {
    /// The `entry-ip:port` spelling the node and the details window use.
    #[must_use]
    pub fn label(&self, port: u16) -> String {
        format!("{}:{port}", self.entry_ip)
    }
}

/// One catalog snapshot: what the API last answered, and when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtonCatalog {
    /// Unix milliseconds. Shown as "stale" after the TTL; never replaced by a hard-coded list.
    pub fetched_at_ms: i64,
    pub servers: Vec<ProtonServerSummary>,
}

impl ProtonCatalog {
    /// The countries present in this snapshot, in the order the API returned them.
    #[must_use]
    pub fn countries(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for server in &self.servers {
            if !out.iter().any(|country| country == &server.country) {
                out.push(server.country.clone());
            }
        }
        out
    }

    /// The best server of a country (`None` = any country), by the API's score then load.
    #[must_use]
    pub fn best(&self, country: Option<&str>) -> Option<&ProtonServerSummary> {
        self.servers
            .iter()
            .filter(|server| country.is_none_or(|wanted| server.country == wanted))
            .min_by(|left, right| {
                left.score
                    .total_cmp(&right.score)
                    .then_with(|| left.load.cmp(&right.load))
                    .then_with(|| left.name.cmp(&right.name))
            })
    }

    /// The servers for the panel's server selector: a country's servers, best first.
    #[must_use]
    pub fn for_country(&self, country: Option<&str>) -> Vec<&ProtonServerSummary> {
        let mut rows: Vec<&ProtonServerSummary> = self
            .servers
            .iter()
            .filter(|server| country.is_none_or(|wanted| server.country == wanted))
            .collect();
        rows.sort_by(|left, right| {
            left.score
                .total_cmp(&right.score)
                .then_with(|| left.load.cmp(&right.load))
                .then_with(|| left.name.cmp(&right.name))
        });
        rows
    }
}

/// The name a Proton node carries in the unified group.
///
/// The suffix is the certificate's expiry — the one fact a user needs at a glance to know when the
/// node stops working. Plan limits (`10G/acc`, `N conn`) live in the panel's account summary: they
/// are the same for every node made from one account, so repeating them on every row is noise, and
/// the old `unl` arm was pure invention on an API that reports `None`. `None` renders `?`, never a
/// guess (research doc §7.4.1).
#[must_use]
pub fn format_proton_node_name(
    country: &str,
    server: &str,
    cert_expires_at: Option<i64>,
) -> String {
    format!(
        "Proton {country} {server} (est. {})",
        format_unix_date(cert_expires_at)
    )
}

/// `YYYY-MM-DD` from a Unix second count, or `?` when it is absent or cannot be a date.
///
/// Public because the panel shows the same date as the node name; a second formatter would be a
/// second answer.
#[must_use]
pub fn format_unix_date(unix_seconds: Option<i64>) -> String {
    unix_seconds.and_then(civil_date).map_or_else(
        || "?".to_owned(),
        |(year, month, day)| format!("{year:04}-{month:02}-{day:02}"),
    )
}

/// `YYYY-MM-DD` from a Unix second count, without pulling a calendar crate into the domain.
///
/// Howard Hinnant's civil-from-days algorithm, valid for the whole `i64` range a certificate can
/// carry. Returns `None` for a timestamp that cannot be a date (negative or far future is still
/// representable, so the only failure is a value that overflows the day arithmetic).
fn civil_date(unix_seconds: i64) -> Option<(i64, u32, u32)> {
    let days = unix_seconds.checked_div_euclid(86_400)?;
    let z = days.checked_add(719_468)?;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    Some((year, u32::try_from(month).ok()?, u32::try_from(day).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_carries_the_expiry_date_and_no_plan_noise() {
        assert_eq!(
            format_proton_node_name("NL", "NL-FREE#285", Some(1_830_297_600)),
            "Proton NL NL-FREE#285 (est. 2028-01-01)"
        );
        assert_eq!(
            format_proton_node_name("US", "US-FREE#44", None),
            "Proton US US-FREE#44 (est. ?)"
        );
    }

    #[test]
    fn the_catalog_ranks_by_score_then_load_and_keeps_api_order_for_countries() {
        let server = |id: &str, country: &str, score: f64, load: u32| ProtonServerSummary {
            id: id.into(),
            name: format!("{country}-FREE#{id}"),
            country: country.into(),
            city: None,
            tier: 0,
            load,
            score,
            entry_ip: "198.51.100.1".into(),
            exit_ip: "198.51.100.2".into(),
            public_key: "AAAA".into(),
            status: 1,
        };
        let catalog = ProtonCatalog {
            fetched_at_ms: 0,
            servers: vec![
                server("b", "NL", 1.5, 30),
                server("a", "NL", 0.5, 40),
                server("c", "US", 0.1, 10),
            ],
        };
        assert_eq!(catalog.countries(), vec!["NL", "US"]);
        assert_eq!(catalog.best(Some("NL")).expect("NL").id, "a");
        assert_eq!(catalog.best(None).expect("any").id, "c");
        let nl: Vec<&str> = catalog
            .for_country(Some("NL"))
            .into_iter()
            .map(|server| server.id.as_str())
            .collect();
        assert_eq!(nl, vec!["a", "b"]);
    }

    #[test]
    fn the_default_proton_i1_is_a_quic_initial_and_survives_the_wg_grammar() {
        let chain = format!("<b 0x{PROTON_DEFAULT_I1_HEX}>");
        let decoy = crate::WarpDecoy::parse_chain(&chain).expect("a valid chain");
        assert_ne!(decoy.len(), 0);
        assert!(
            chain.len() > 2_400,
            "the measured chain is a full QUIC Initial"
        );
        assert!(PROTON_PORTS.contains(&PROTON_DEFAULT_PORT));
        assert!(
            !PROTON_PORTS.contains(&5061),
            "5061 was measured not to answer"
        );
    }
}

//! The MASQUE TLS server name — a setting, not a constant (`ADR-0203`).
//!
//! # Why it cannot be compiled in
//!
//! Measured on the line this was built for (2026-11-18): `.ru` names pass and foreign names are cut,
//! the certificate presented for a `.ru` name is `CN=masque.cloudflareclient.com`, and its SPKI is
//! byte-for-byte the `endpoint_pub_key` the account already pins. In another network the passing name
//! is different, and the rule can change at any time. So the name is data with a stated priority:
//!
//! 1. the node's own `masque_sni` (a profile tuned for one country or network),
//! 2. `NEKOTUI_WARP_MASQUE_SNI` for one run (support, CI, a quick experiment),
//! 3. `AppConfig::warp_masque_sni` (the user's default),
//! 4. the documented Cloudflare name.
//!
//! `auto` is a fifth value rather than a name: it means "try `candidates` in order", and the chosen
//! name is remembered per node so the next start begins where the last one succeeded. That is the
//! same rule `last_ok_variant` already follows.
//!
//! # What is validated here, and what is not
//!
//! An empty value, an IP literal and a string that is not a DNS name are refused before the sidecar
//! starts, because all three produce an engine that answers "handshake failed" three layers away from
//! the reason. A Cloudflare name is **allowed but reported**: those names are the ones most likely to
//! be blocked on a hostile network, and refusing them would make the product's own default
//! unreachable.
//!
//! The key pin is not checked here. It is checked where it can actually be checked: the sidecar is
//! started and the product's ordinary WARP probe asks `cdn-cgi/trace` for `warp=on` — which only
//! answers that way if the pinned key held. A separate handshake would need a TLS client that exposes
//! the peer certificate, and this workspace has none; the end-to-end probe is the stronger test, and
//! it is the one whose verdict the product already trusts (`ADR-0203` records the deviation).

use neko_domain::{ErrorCode, PublicError};

/// The name Cloudflare's own client presents, and the documented default.
pub const DEFAULT_MASQUE_SNI: &str = "consumer-masque.cloudflareclient.com";

/// The value that means "walk the candidate list".
pub const AUTO: &str = "auto";

/// Where the name in force came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SniSource {
    Profile,
    Environment,
    Config,
    Default,
}

impl SniSource {
    /// The word `doctor` and the WARP status line print for this source.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Environment => "env",
            Self::Config => "config",
            Self::Default => "default",
        }
    }
}

/// The name to present and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SniChoice {
    pub name: String,
    pub source: SniSource,
    /// Whether the value in force was `auto`, i.e. [`auto_candidates`] owns the order from here.
    pub auto: bool,
}

/// The input to [`resolve`], named so a caller cannot pass the three levels in the wrong order.
#[derive(Debug, Clone, Copy, Default)]
pub struct SniInputs<'a> {
    /// The node's own `MasqueWarpSpec::masque_sni`.
    pub profile: Option<&'a str>,
    /// `NEKOTUI_WARP_MASQUE_SNI` for this run.
    pub environment: Option<&'a str>,
    /// `AppConfig::warp_masque_sni`.
    pub config: Option<&'a str>,
    /// The name that tunnelled last time, when `auto` is in force.
    pub last_ok: Option<&'a str>,
    /// `AppConfig::warp_masque_sni_candidates`, in the user's order.
    pub candidates: &'a [String],
}

/// Resolve the name to present, refusing a value the engine could only report as a handshake failure.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] for a value that is neither a DNS name nor `auto`. The detail names
/// the level the value came from, because "which of my four places is wrong" is the question the user
/// actually has.
pub fn resolve(inputs: SniInputs<'_>) -> Result<SniChoice, PublicError> {
    for (value, source) in [
        (inputs.profile, SniSource::Profile),
        (inputs.environment, SniSource::Environment),
        (inputs.config, SniSource::Config),
    ] {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            continue;
        };
        if value.eq_ignore_ascii_case(AUTO) {
            return Ok(SniChoice {
                name: pick_candidate(inputs.candidates, inputs.last_ok),
                source,
                auto: true,
            });
        }
        validate(value).map_err(|error| error_with_source(error, source))?;
        return Ok(SniChoice {
            name: value.to_owned(),
            source,
            auto: false,
        });
    }
    Ok(SniChoice {
        name: DEFAULT_MASQUE_SNI.to_owned(),
        source: SniSource::Default,
        auto: false,
    })
}

/// The ordered names an `auto` value will try, best guess first.
///
/// The remembered name leads when the candidate list still contains it; otherwise the list's own
/// order is kept. An empty list names only the default, which is what an installation with no
/// candidates configured should try.
#[must_use]
pub fn auto_candidates(candidates: &[String], last_ok: Option<&str>) -> Vec<String> {
    let mut ordered: Vec<String> = Vec::new();
    if let Some(last) = last_ok.map(str::trim).filter(|value| !value.is_empty())
        && (candidates.is_empty() || candidates.iter().any(|c| c.trim() == last))
        && validate(last).is_ok()
    {
        ordered.push(last.to_owned());
    }
    for candidate in candidates {
        let candidate = candidate.trim();
        if candidate.is_empty()
            || candidate == DEFAULT_MASQUE_SNI
            || ordered.iter().any(|n| n == candidate)
        {
            continue;
        }
        if validate(candidate).is_ok() {
            ordered.push(candidate.to_owned());
        }
    }
    if ordered.is_empty() {
        ordered.push(DEFAULT_MASQUE_SNI.to_owned());
    }
    ordered
}

/// The first name an `auto` value would try.
fn pick_candidate(candidates: &[String], last_ok: Option<&str>) -> String {
    auto_candidates(candidates, last_ok)
        .into_iter()
        .next()
        .unwrap_or_else(|| DEFAULT_MASQUE_SNI.to_owned())
}

/// Whether `name` is a DNS name this product is willing to put in `tlsSettings.serverName`.
///
/// A dotted label sequence of letters, digits and hyphens, with no scheme, port, path or whitespace.
/// Punycode (`xn--…`) passes because it is letters and hyphens. An IP literal is refused: it is not a
/// name, and the engine would present no SNI at all.
///
/// # Errors
///
/// [`ErrorCode::InvalidArgument`] with the reason in the detail.
pub fn validate(name: &str) -> Result<(), PublicError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the MASQUE SNI is empty",
        )
        .detail("leave it unset for the documented default, or name a host that passes this network"));
    }
    if name.parse::<std::net::IpAddr>().is_ok() {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the MASQUE SNI is an IP address, not a name",
        )
        .detail(format!(
            "{name:?} cannot be a TLS server name; the endpoint address comes from the profile"
        )));
    }
    if name.len() > 253 || name.contains("://") || name.contains('/') || name.contains(':') {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the MASQUE SNI is not a DNS name",
        )
        .detail(format!("{name:?} carries a scheme, a port or a path")));
    }
    let valid = !name.is_empty()
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        && name.rsplit('.').next().is_some_and(|tld| tld.len() >= 2);
    if !valid {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "the MASQUE SNI is not a DNS name",
        )
        .detail(format!(
            "{name:?} is not a dotted host name; use the name the network lets through"
        )));
    }
    Ok(())
}

/// Whether `name` is one of the Cloudflare names that a hostile network blocks first.
///
/// A warning, not a refusal: the documented default is one of them, and a machine on an ordinary
/// network uses it successfully.
#[must_use]
pub fn is_cloudflare_name(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    name == DEFAULT_MASQUE_SNI || name == "cloudflareaccess.com"
}

fn error_with_source(error: PublicError, source: SniSource) -> PublicError {
    let detail = format!(
        "{} (the value came from the {})",
        error.detail.unwrap_or_default(),
        source.as_str()
    );
    PublicError::new(error.code, error.message).detail(detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidates(list: &[&str]) -> Vec<String> {
        list.iter().map(|value| (*value).to_owned()).collect()
    }

    /// The priority is the contract, and each level is tested on its own so a level that stops being
    /// read cannot hide behind another one being present.
    #[test]
    fn the_four_levels_win_in_the_documented_order() {
        let list = candidates(&["mail.ru"]);
        let pick = |profile, env, config| {
            resolve(SniInputs {
                profile,
                environment: env,
                config,
                last_ok: None,
                candidates: &list,
            })
            .expect("a name")
        };

        let choice = pick(Some("ozon.ru"), Some("mail.ru"), Some("yandex.ru"));
        assert_eq!(choice.name, "ozon.ru");
        assert_eq!(choice.source, SniSource::Profile);

        let choice = pick(None, Some("mail.ru"), Some("yandex.ru"));
        assert_eq!(choice.name, "mail.ru");
        assert_eq!(choice.source, SniSource::Environment);

        let choice = pick(Some("  "), None, Some("yandex.ru"));
        assert_eq!(choice.name, "yandex.ru");
        assert_eq!(choice.source, SniSource::Config);

        let choice = pick(None, None, None);
        assert_eq!(choice.name, DEFAULT_MASQUE_SNI);
        assert_eq!(choice.source, SniSource::Default);
    }

    #[test]
    fn auto_prefers_the_remembered_name_and_keeps_the_users_order() {
        let list = candidates(&["yandex.ru", "mail.ru", "ozon.ru"]);
        assert_eq!(
            auto_candidates(&list, Some("mail.ru")),
            vec!["mail.ru", "yandex.ru", "ozon.ru"]
        );
        assert_eq!(
            auto_candidates(&list, Some("gone.example")),
            vec!["yandex.ru", "mail.ru", "ozon.ru"],
            "a remembered name outside the list is ignored"
        );
        assert_eq!(
            auto_candidates(&[], None),
            vec![DEFAULT_MASQUE_SNI.to_owned()],
            "no candidates means the documented default"
        );
        let choice = resolve(SniInputs {
            config: Some("auto"),
            candidates: &list,
            last_ok: Some("ozon.ru"),
            ..SniInputs::default()
        })
        .expect("auto");
        assert_eq!(choice.name, "ozon.ru");
        assert_eq!(choice.source, SniSource::Config);
        assert!(choice.auto);
    }

    #[test]
    fn an_ip_an_empty_value_and_a_url_are_refused_each_with_its_own_reason() {
        let text =
            |error: PublicError| format!("{} {}", error.message, error.detail.unwrap_or_default());
        let ip = validate("162.159.198.2").expect_err("an address is not a name");
        assert_eq!(ip.code, ErrorCode::InvalidArgument);
        assert!(text(ip).contains("IP address"));

        let empty = validate("   ").expect_err("empty");
        assert!(text(empty).contains("empty"));

        for bad in ["https://yandex.ru", "yandex.ru:443", "not a name"] {
            assert!(validate(bad).is_err(), "{bad} is not a DNS name");
        }
    }

    #[test]
    fn punycode_and_ordinary_names_pass_and_the_cloudflare_default_only_warns() {
        assert!(validate("xn--80a1acny.xn--p1ai").is_ok());
        assert!(validate("yandex.ru").is_ok());
        assert!(validate(DEFAULT_MASQUE_SNI).is_ok());
        assert!(is_cloudflare_name(DEFAULT_MASQUE_SNI));
        assert!(is_cloudflare_name("cloudflareaccess.com"));
        assert!(!is_cloudflare_name("yandex.ru"));
    }

    /// A refusal says which level the bad value came from; without that the user has four places to
    /// inspect and no reason to prefer one.
    #[test]
    fn a_refusal_names_the_level_the_value_came_from() {
        let error = resolve(SniInputs {
            environment: Some("https://yandex.ru"),
            ..SniInputs::default()
        })
        .expect_err("not a name");
        assert!(
            error.detail.unwrap_or_default().contains("env"),
            "the source has to be in the message"
        );
    }
}

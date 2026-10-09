//! The compile-time table of WARP transport variants (handbook §2.2 W6, §6.2, §7.2 — W-2).
//!
//! # Why a variant is a transport and not a host
//!
//! Handbook §6.2 sketched `WarpVariant { endpoint: &'static str, .. }`. W-0 measured the pinned
//! client and found that `endpoint_v4` is a **per-account answer** from Cloudflare's registration
//! response while `endpoint_h2_v4` is a **client constant** (`warp-w0-findings.md` §7.2), so a
//! variant cannot carry an address of its own without either duplicating the account field or
//! hardcoding a value that can drift away from what the API handed out. `ADR-0079` records the
//! decision: the variant is the transport, and the transport names the account field to read.
//!
//! # Why `VARIANTS` lists the engine's transports (ADR-0083)
//!
//! Handbook §2.2 W6 and W-0's rule made the table hold **only** variants that produced `warp=on` at
//! least once. Iteration 27 ran the live measurement that rule was waiting for and found it was
//! answering the wrong question: what it protects against — an engine that starts, holds a port, and
//! carries nothing while the interface says `Up` — is already forbidden by rule §22.18, which makes
//! `Up` mean *process alive **and** probe `On|Plus`*. An entry in the table only decides **what to
//! try**; it cannot cause a false `Up`. Gating it on a measurement disabled WARP on every network
//! until the person who pinned it happened to sit on a cooperating one.
//!
//! `ADR-0083` therefore lists the two transports the pinned engine documents — `h3` and `h2` — and
//! keeps the measurement rule where it can be enforced: `warp_state.last_ok_variant` may only be
//! written by a probe that saw `warp=on`, never from this table.
//!
//! A network that blocks WARP now fails honestly and usefully: both variants are tried, both verdicts
//! are shown, and the incident carries the per-variant table. That is strictly more information than
//! "this build has no measured variants", which is what the empty table produced.
//!
//! # What adding a variant later costs
//!
//! One line in [`VARIANTS`] plus what justified it. The endpoint is read from the account, so nothing
//! about a new variant can go stale against a registration.

use neko_domain::{ErrorCode, PublicError, warp::WarpProbeReport};

use neko_domain::MasqueAccount;

/// Which of the two transports a variant uses.
///
/// Two, not a list of hostnames: W-0 measured one SNI (`consumer-masque.cloudflareclient.com`) for
/// both, so the choice a user on a hostile network actually makes is QUIC-over-UDP versus
/// TCP-over-TLS. Networks that drop UDP/443 are the reason the H2 path exists at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WarpTransport {
    /// HTTP/3 over QUIC. The default: no `--http2` flag.
    H3,
    /// HTTP/2 over TCP+TLS. The `--http2` flag, for networks that drop UDP.
    H2,
}

impl WarpTransport {
    /// The stable string stored in `warp_state` and shown in the WARP window.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::H3 => "h3",
            Self::H2 => "h2",
        }
    }

    /// The account field this transport dials, and what an empty one means.
    ///
    /// `H3` reads `endpoint_v4` — the address the registration response gave. `H2` reads
    /// `endpoint_h2_v4`, which upstream fills from its own constant. Neither falls back to a
    /// default here: an empty field means the account file is not what it says to be, and quietly
    /// substituting an address would hide that (handbook §11.3: a corrupt account is reported, not
    /// overwritten around).
    #[must_use]
    pub const fn endpoint_field(self) -> &'static str {
        match self {
            Self::H3 => "endpoint_v4",
            Self::H2 => "endpoint_h2_v4",
        }
    }

    /// The endpoint this transport would dial for `account`, or `None` when the account cannot supply
    /// one.
    ///
    /// `None` is not a reason to substitute a default; it is a reason to skip the variant and say
    /// why.
    #[must_use]
    pub fn endpoint_of<'a>(&self, account: &'a MasqueAccount) -> Option<&'a str> {
        let value = match self {
            Self::H3 => &account.endpoint_v4,
            Self::H2 => &account.endpoint_h2_v4,
        };
        (!value.trim().is_empty()).then_some(value.as_str())
    }

    /// Whether the transport's endpoint is a usable address for a MASQUE connection.
    ///
    /// An address check rather than a string check because an unparseable endpoint would be dialed
    /// and fail with an error that reads like a network problem, when it is a corrupt file.
    #[must_use]
    pub fn endpoint_is_dialable(&self, account: &MasqueAccount) -> bool {
        self.endpoint_of(account)
            .is_some_and(|value| value.parse::<std::net::IpAddr>().is_ok())
    }
}

/// One entry in the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarpVariant {
    /// The identifier stored in `warp_state.last_ok_variant` and shown in the WARP window.
    pub id: &'static str,
    pub transport: WarpTransport,
    /// What this entry is for, in one line, for `doctor` and for the reader of this file.
    pub note: &'static str,
}

impl WarpVariant {
    /// The endpoint this variant dials for `account` (see [`WarpTransport::endpoint_of`]).
    #[must_use]
    pub fn endpoint_of<'a>(&self, account: &'a MasqueAccount) -> Option<&'a str> {
        self.transport.endpoint_of(account)
    }
}

/// Every variant this build knows about, in default order.
///
/// The two transports the pinned engine documents, `h3` first because it is the engine's default and
/// the faster path when UDP is not blocked (see `ADR-0083` for why the table is no longer gated on a
/// compile-time `warp=on` measurement, and for where that rule now lives: the probe writes
/// `last_ok_variant`, this table does not).
pub static VARIANTS: &[WarpVariant] = &[
    WarpVariant {
        id: "h3",
        transport: WarpTransport::H3,
        note: "QUIC over UDP; the engine's default and the faster path when UDP/443 is not blocked",
    },
    WarpVariant {
        id: "h2",
        transport: WarpTransport::H2,
        note: "--http2 over TCP+TLS, for networks that drop UDP/443",
    },
];

/// Whether the table is empty, which is the reason `warp up` cannot do anything.
#[must_use]
pub fn table_is_empty() -> bool {
    VARIANTS.is_empty()
}

/// The variants to try, in order, for a `warp up` that did not name one.
///
/// Two rules shape the order (handbook §7.2): a `preferred` variant the user picked comes first, and
/// a `last_ok` variant that worked before comes before the ones never tried. Neither is honoured when
/// it names a variant this build does not have — a `warp_state` row written by a future version must
/// not resurrect an entry that was removed, and must not fail the call either.
///
/// # Errors
///
/// [`ErrorCode::WarpUnreachable`] when the table is empty, or when every entry in it cannot be
/// dialed with this account. The message says which of the two happened, because "WARP is unreachable
/// with this account" and "this build ships no WARP variants" are different problems with different
/// next steps. Since `ADR-0083` the table is never empty, so the empty branch is a packaging guard
/// rather than the state the product lives in.
///
/// [`ErrorCode::WarpNotRegistered`] is **not** what an empty table produces. "You are not registered"
/// and "you are registered but this build has nothing to try" are different states with different
/// fixes, and the interface shows the difference (handbook §14.5).
pub fn variants_for(
    account: &MasqueAccount,
    preferred: Option<&str>,
    last_ok: Option<&str>,
) -> Result<Vec<WarpVariant>, PublicError> {
    if VARIANTS.is_empty() {
        return Err(PublicError::new(
            ErrorCode::WarpUnreachable,
            "this build ships no WARP variants",
        )
        .detail(
            "the build's WARP variant table is empty, so there is nothing to try; this is a \
             packaging defect rather than a network or account one — check the release notes for a \
             build that carries the engine's transports",
        ));
    }
    let usable: Vec<WarpVariant> = order(VARIANTS, preferred, last_ok)
        .into_iter()
        .filter(|variant| variant.transport.endpoint_is_dialable(account))
        .collect();
    if usable.is_empty() {
        let fields: Vec<&str> = VARIANTS
            .iter()
            .map(|v| v.transport.endpoint_field())
            .collect();
        return Err(PublicError::new(
            ErrorCode::WarpUnreachable,
            "the WARP account has no usable endpoint",
        )
        .detail(format!(
            "every known variant needs one of {}, and the account file has none of them; run \
             `nekotui warp setup` again",
            fields.join(", ")
        )));
    }
    Ok(usable)
}

/// A refusal to try anything, shaped as an incident rather than a bare error.
///
/// Kept next to [`variants_for`] because it is the same decision seen from the interface's side: the
/// status line needs to say *why* there is no attempt, and the empty `per_variant` list is what tells
/// the user nothing was even tried — as opposed to "three variants were tried and all failed", which
/// is a different failure with a different remedy.
#[must_use]
pub fn empty_table_incident() -> neko_domain::warp::WarpIncident {
    neko_domain::warp::WarpIncident {
        code: ErrorCode::WarpUnreachable,
        message: "WARP недоступен: в этой сборке нет измеренных вариантов подключения".to_owned(),
        per_variant: Vec::new(),
    }
}

/// Order `table` for an `up` that named `preferred` and remembers `last_ok`.
///
/// Two rules (handbook §7.2): the user's preference leads, the variant that worked last comes next,
/// and the rest keep their compile-time order. A name this build does not have — from a `warp_state`
/// row written by another version, or a stale preference — is ignored rather than fatal, so a
/// downgrade cannot make `warp up` fail outright.
fn order(
    table: &[WarpVariant],
    preferred: Option<&str>,
    last_ok: Option<&str>,
) -> Vec<WarpVariant> {
    let mut ordered: Vec<WarpVariant> = Vec::with_capacity(table.len());
    for wanted in [preferred, last_ok].into_iter().flatten() {
        if let Some(variant) = table.iter().find(|v| v.id == wanted)
            && !ordered.contains(variant)
        {
            ordered.push(*variant);
        }
    }
    // Collected first because `extend` would hold the borrow of `table` while the closure reads
    // `ordered`, which the borrow checker is right to refuse: the answer depends on both.
    let rest: Vec<WarpVariant> = table
        .iter()
        .filter(|variant| !ordered.contains(variant))
        .copied()
        .collect();
    ordered.extend(rest);
    ordered
}

/// The one line the WARP window shows when the table is empty.
///
/// Present as a function so the wording is written once: the same sentence in a status line and in a
/// notice that says something else is how two interfaces end up disagreeing about what state the
/// machine is in.
#[must_use]
pub fn empty_table_hint(_probe: Option<&WarpProbeReport>) -> String {
    "варианты не измерены: таблица пуста, проба не запускалась".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warp::account::DEFAULT_ENDPOINT_H2_V4;
    use crate::warp::secret;

    fn account() -> MasqueAccount {
        MasqueAccount {
            private_key: secret("c2VjMS1kZXItaWFsLWJ5dGVz"),
            device_id: "8f3d0b12-0000-4000-8000-000000000001".to_owned(),
            access_token: secret("dG9rZW4tdmFsdWUtdGhhdC1pcy1zZWNyZXQ"),
            endpoint_pub_key: "-----BEGIN PUBLIC KEY-----\nMIIB...\n-----END PUBLIC KEY-----\n"
                .to_owned(),
            endpoint_v4: "162.159.192.1".to_owned(),
            endpoint_v6: String::new(),
            endpoint_h2_v4: DEFAULT_ENDPOINT_H2_V4.to_owned(),
            endpoint_h2_v6: String::new(),
            ipv4: "172.16.0.2".to_owned(),
            ipv6: String::new(),
            created_at_ms: 1_700_000_000_000,
        }
    }

    /// ADR-0083: the table lists the engine's two transports, `h3` before `h2`, and it is no longer
    /// empty — WARP must be attemptable on a cooperating network without re-releasing the binary.
    #[test]
    fn the_table_lists_the_engines_two_transports_in_default_order() {
        let ids: Vec<&str> = VARIANTS.iter().map(|variant| variant.id).collect();
        assert_eq!(ids, vec!["h3", "h2"], "QUIC first, then TCP+TLS");
        assert!(!table_is_empty());
        let transports: Vec<WarpTransport> =
            VARIANTS.iter().map(|variant| variant.transport).collect();
        assert_eq!(transports, vec![WarpTransport::H3, WarpTransport::H2]);
    }

    #[test]
    fn an_account_with_no_usable_endpoint_is_an_explained_refusal_not_a_silent_default() {
        let mut acc = account();
        acc.endpoint_v4 = String::new();
        acc.endpoint_h2_v4 = String::new();
        let error = variants_for(&acc, None, None).expect_err("no transport can dial");
        assert_eq!(
            error.code,
            ErrorCode::WarpUnreachable,
            "a corrupt account is unreachable, not 'not registered' and not an invented endpoint"
        );
        let detail = error.detail.as_deref().unwrap_or_default();
        assert!(
            detail.contains("endpoint_v4") && detail.contains("endpoint_h2_v4"),
            "the message names the fields that are empty, got {detail:?}"
        );
        assert!(
            !detail.contains("access_token") && !detail.contains("private_key"),
            "and it must not carry a secret"
        );
    }

    /// The `preferred`/`last_ok` reordering is exercised against an explicit, three-entry table rather
    /// than against `VARIANTS`, so this test does not depend on which transports the build happens to
    /// ship and can still exercise removal, an unknown `preferred`, and a duplicate `last_ok`.
    /// [`variants_for`] calls this same [`order`].
    #[test]
    fn the_preferred_and_last_ok_variants_come_first_and_only_once() {
        let table = [
            WarpVariant {
                id: "h3",
                transport: WarpTransport::H3,
                note: "QUIC",
            },
            WarpVariant {
                id: "h2",
                transport: WarpTransport::H2,
                note: "TCP",
            },
            WarpVariant {
                id: "h2-extra",
                transport: WarpTransport::H2,
                note: "TCP, second try",
            },
        ];
        let ids = |preferred: Option<&str>, last_ok: Option<&str>| -> Vec<&'static str> {
            order(&table, preferred, last_ok)
                .into_iter()
                .map(|variant| variant.id)
                .collect()
        };
        assert_eq!(
            ids(Some("h2"), Some("h3")),
            vec!["h2", "h3", "h2-extra"],
            "preferred, then last known good, then the rest"
        );
        assert_eq!(
            ids(Some("h2"), Some("h2")),
            vec!["h2", "h3", "h2-extra"],
            "the same variant twice must not be tried twice"
        );
        assert_eq!(
            ids(None, Some("h2-extra")),
            vec!["h2-extra", "h3", "h2"],
            "a last-good variant leads when nothing is preferred"
        );
        assert_eq!(ids(None, None), vec!["h3", "h2", "h2-extra"]);
        assert_eq!(
            ids(Some("gone"), None),
            vec!["h3", "h2", "h2-extra"],
            "a preference this build does not have is ignored, not fatal"
        );
        assert_eq!(
            ids(Some("gone"), Some("also-gone")),
            vec!["h3", "h2", "h2-extra"],
            "a state row from another build must not resurrect or block anything"
        );
    }

    #[test]
    fn each_transport_reads_its_own_account_field_and_never_substitutes_one() {
        let mut acc = account();
        assert_eq!(WarpTransport::H3.endpoint_of(&acc), Some("162.159.192.1"));
        assert_eq!(
            WarpTransport::H2.endpoint_of(&acc),
            Some(DEFAULT_ENDPOINT_H2_V4)
        );

        // The corrupt-file case: upstream would fall back to its constant, and this must not,
        // because a fallback hides the fact that the file is wrong.
        acc.endpoint_h2_v4 = String::new();
        assert_eq!(WarpTransport::H2.endpoint_of(&acc), None);
        assert!(!WarpTransport::H2.endpoint_is_dialable(&acc));

        // And the unparseable case, which would otherwise surface as a network error.
        acc.endpoint_v4 = "not-an-address".to_owned();
        assert!(!WarpTransport::H3.endpoint_is_dialable(&acc));
        acc.endpoint_v4 = "162.159.192.1".to_owned();
        assert!(WarpTransport::H3.endpoint_is_dialable(&acc));
    }

    #[test]
    fn the_transport_names_are_the_ones_stored_in_the_state_row() {
        assert_eq!(WarpTransport::H3.as_str(), "h3");
        assert_eq!(WarpTransport::H2.as_str(), "h2");
        assert_eq!(WarpTransport::H3.endpoint_field(), "endpoint_v4");
        assert_eq!(WarpTransport::H2.endpoint_field(), "endpoint_h2_v4");
    }

    #[test]
    fn the_empty_incident_says_nothing_was_tried() {
        let incident = empty_table_incident();
        assert_eq!(incident.code, ErrorCode::WarpUnreachable);
        assert!(
            incident.per_variant.is_empty(),
            "an empty table means nothing was attempted; a populated list would claim otherwise"
        );
        let hint = empty_table_hint(None);
        assert!(
            hint.contains("измерены"),
            "the hint says why, in Russian: {hint:?}"
        );
    }
}

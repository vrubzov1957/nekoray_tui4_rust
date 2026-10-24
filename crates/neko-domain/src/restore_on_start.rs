//! Whether a start brings the previous runtime back, and how much of it (`NEKOTUI_RESTORE`).
//!
//! # Why a policy and not a boolean
//!
//! There are three states a person actually wants, and the middle one is not a compromise but a
//! different question. `containers` says "the resolver and the desynchronising exits are cheap and
//! harmless — bring them back"; `full` says "and the tunnels too". `off` says "the machine came up,
//! leave my traffic alone". A boolean would have to call one of them "not really on", and the two
//! halves are served by different mechanisms with different risks: an exit container steers its own
//! namespace (`ADR-0048`) and cannot leak a user's traffic the way a half-restored chain could.
//!
//! # Why this module is pure
//!
//! `neko-domain` owns the *shape* of the decision and nothing else (`B-1` of the snapshot handbook).
//! Reading the variable is I/O and belongs at the binary's edge; the binary then carries the value
//! into `AppServiceConfig`, exactly as it already carries `recover_runtime` and `zapret_runtime`.
//! That is also what makes every row of [`RestoreOnStart`] testable without an environment.
//!
//! # Why an unreadable value is `Off`
//!
//! A typo is not a request to connect. The alternative — falling back to [`RestoreOnStart::Full`] —
//! would turn `NEKOTUI_RESTORE=flul` into "start every tunnel you remember", which is the one
//! outcome a person who mistyped a policy variable must not get. The binary logs the refusal, so the
//! mistake is visible without being dangerous.

use serde::{Deserialize, Serialize};

/// The environment variable that carries the policy.
///
/// One name, read at the edge of both binaries. Its **main** job is to answer the question the
/// service installation asks — "when this machine comes back, should the previous runtime come back
/// too?" — because the answer has to survive a reboot and a later launch that does not carry the
/// variable. So the value is recorded (in the configuration, next to the base port) at the moment the
/// background service is installed, and a run that sets the variable without installing anything is a
/// one-run override of the recorded value.
pub const RESTORE_ON_START_ENV: &str = "NEKOTUI_RESTORE";

/// How much of the previous runtime a start brings back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreOnStart {
    /// Nothing is restored: no containers, no tunnels, no resolver.
    ///
    /// The default, and deliberately the quiet one: bringing tunnels back is an **action with
    /// consequences** — traffic leaves the machine through a node the user did not pick in this
    /// session — so the product only does it when it was asked to. The ask is recorded at the moment
    /// the background service is installed (`d`), which is the moment the user says "I want this to
    /// keep running without me"; a later launch without the variable keeps the recorded answer.
    #[default]
    Off,
    /// The container half only: the zapret exit containers and the AdGuard resolver.
    Containers,
    /// Everything: containers, the Primary, the chain, the AUX channels, the exits, the proxy.
    Full,
}

impl RestoreOnStart {
    /// Parse the variable's value.
    ///
    /// Accepted spellings are deliberately generous on the words a person would try and strict on
    /// everything else: `None` means "this is not a policy", and the caller answers that by logging
    /// it and using [`Self::Off`].
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "no" | "false" | "0" | "disabled" => Some(Self::Off),
            "containers" | "container" | "ctr" | "resolver" => Some(Self::Containers),
            "full" | "all" | "on" | "yes" | "true" | "1" | "enabled" => Some(Self::Full),
            _ => None,
        }
    }

    /// Whether the tunnel half — Primary, chain, AUX, TUN, system proxy — is in scope.
    #[must_use]
    pub const fn restores_tunnels(self) -> bool {
        matches!(self, Self::Full)
    }

    /// Whether the container half — the zapret exits and the resolver — is in scope.
    #[must_use]
    pub const fn restores_containers(self) -> bool {
        matches!(self, Self::Containers | Self::Full)
    }

    /// The value as the variable spells it, for a log line or a diagnostic.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Containers => "containers",
            Self::Full => "full",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every spelling the parser promises, and the two predicates that decide what a start does.
    #[test]
    fn the_three_policies_parse_and_scope_their_halves() {
        for raw in ["off", "OFF", " none ", "0", "disabled"] {
            assert_eq!(
                RestoreOnStart::parse(raw),
                Some(RestoreOnStart::Off),
                "{raw}"
            );
        }
        for raw in ["containers", "Container", "ctr", "resolver"] {
            assert_eq!(
                RestoreOnStart::parse(raw),
                Some(RestoreOnStart::Containers),
                "{raw}"
            );
        }
        for raw in ["full", "ALL", "on", "true", "1", ""] {
            // The empty string is *not* accepted: it is the value a shell produces for
            // `NEKOTUI_RESTORE=` and reading it as "full" would be the dangerous direction.
            if raw.is_empty() {
                assert_eq!(RestoreOnStart::parse(raw), None);
                continue;
            }
            assert_eq!(
                RestoreOnStart::parse(raw),
                Some(RestoreOnStart::Full),
                "{raw}"
            );
        }

        assert!(!RestoreOnStart::Off.restores_containers());
        assert!(!RestoreOnStart::Off.restores_tunnels());
        assert!(RestoreOnStart::Containers.restores_containers());
        assert!(!RestoreOnStart::Containers.restores_tunnels());
        assert!(RestoreOnStart::Full.restores_containers());
        assert!(RestoreOnStart::Full.restores_tunnels());
    }

    /// A typo is a refusal, not a request to connect, and the default is the quiet one.
    #[test]
    fn an_unreadable_value_is_not_a_policy_and_the_default_is_off() {
        for raw in ["flul", "tru", "container2", "yes please", "да"] {
            assert_eq!(RestoreOnStart::parse(raw), None, "{raw}");
        }
        assert_eq!(RestoreOnStart::default(), RestoreOnStart::Off);
    }

    /// The spelling round-trips through the wire form the diagnostics print.
    #[test]
    fn the_value_names_itself() {
        for policy in [
            RestoreOnStart::Off,
            RestoreOnStart::Containers,
            RestoreOnStart::Full,
        ] {
            assert_eq!(RestoreOnStart::parse(policy.as_str()), Some(policy));
            let json = serde_json::to_string(&policy).expect("serialise");
            assert_eq!(json, format!("\"{}\"", policy.as_str()));
        }
    }
}

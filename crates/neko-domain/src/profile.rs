use crate::{GroupId, ProfileId, RuleId, ServerId};
use serde::{Deserialize, Serialize};

/// A router is a **shuffle table** (`ADR-0247`).
///
/// It names the inbound local SOCKS ports whose traffic it may redirect, and the rules say where a
/// matching domain goes instead. There is deliberately no mode and no default target: a router that
/// does not match a rule does **nothing**, and a client that dialled `:2080` leaves through the node
/// that `:2080` already names. "Shuffle" is the whole feature — a matching flow enters through one
/// channel and leaves through another channel's listener.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    pub selected_group_id: Option<GroupId>,
    pub selected_server_id: Option<ServerId>,
    /// The local SOCKS ports whose traffic the rules may redirect (`ADR-0247`).
    ///
    /// Empty is the base state: the router is stored but applies nothing. A port that is not listed
    /// keeps its own upstream even while the router is active, which is what "routing off is the
    /// default" means at the level of one channel.
    #[serde(default)]
    pub ports: Vec<u16>,
    pub active: bool,
}

/// One shuffle rule: match a domain, then send the flow to another local channel (`ADR-0247`).
///
/// The match is a suffix: `yandex.ru` covers `yandex.ru` and every subdomain, because that is what a
/// user means by "the yandex domain". `negate` flips the condition to "does **not** match", which is
/// the second half of the maintainer's "ЕСТЬ yandex.ru или НЕТ yandex.ru".
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SplitRule {
    pub id: RuleId,
    pub profile_id: ProfileId,
    pub value: String,
    /// `true` means "every domain **except** this one".
    ///
    /// `#[serde(default)]` keeps an older backup readable: the field did not exist, and its absence
    /// is the positive condition.
    #[serde(default)]
    pub negate: bool,
    pub enabled: bool,
    pub sort_order: i64,
    /// The local SOCKS port matching traffic is sent to.
    ///
    /// Required: a rule without a destination is not a shuffle. The window only offers channels the
    /// plan actually has, and the store refuses a target that is one of the router's own inbound
    /// ports because that would send the flow back into the router (a loop).
    #[serde(default)]
    pub target_port: u16,
}

impl Profile {
    /// Whether this router applies its rules to `port`.
    #[must_use]
    pub fn serves(&self, port: u16) -> bool {
        self.ports.contains(&port)
    }

    /// The inbound ports this router shuffles, sorted and unique.
    #[must_use]
    pub fn routed_ports(&self) -> Vec<u16> {
        let mut ports = self.ports.clone();
        ports.sort_unstable();
        ports.dedup();
        ports
    }

    /// The shape the compiler sees while the list's `Off` row is selected (`ADR-0247`).
    ///
    /// The row keeps its id, name, stored port set and remembered node; only the inbound set is
    /// cleared, so no rule can match. The stored row is untouched — switching a router back on must
    /// not require assigning its ports again.
    #[must_use]
    pub fn off_shape(&self) -> Self {
        Self {
            ports: Vec::new(),
            ..self.clone()
        }
    }

    /// Whether a rule points at one of this router's own inbound ports (`ADR-0247`).
    ///
    /// Such a rule is still a real redirect: it moves the **other** inbounds. Only the listener it
    /// names omits it — there it would send the flow back into itself, which is the loop guard. The
    /// window uses this to know that the port is a listener of the router, not a target that could
    /// be missing.
    #[must_use]
    pub fn is_self_target(&self, rule: &SplitRule) -> bool {
        self.serves(rule.target_port)
    }

    /// Every **external** channel an enabled rule sends traffic to, sorted and unique.
    ///
    /// A self-target is a listener of this router, so it is not a channel the window can report as
    /// missing; rules without a pattern or destination are not compiled either.
    #[must_use]
    pub fn shuffle_targets(&self, rules: &[SplitRule]) -> Vec<u16> {
        let mut ports: Vec<u16> = rules
            .iter()
            .filter(|rule| rule.enabled)
            .filter(|rule| !rule.value.trim().is_empty() && rule.target_port != 0)
            .filter(|rule| !self.is_self_target(rule))
            .map(|rule| rule.target_port)
            .collect();
        ports.sort_unstable();
        ports.dedup();
        ports
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProfileId, ServerId};

    fn router() -> Profile {
        Profile {
            id: ProfileId::new(),
            name: "office".into(),
            selected_group_id: None,
            selected_server_id: Some(ServerId::new()),
            ports: vec![2081, 2080],
            active: true,
        }
    }

    fn rule(target_port: u16, negate: bool) -> SplitRule {
        SplitRule {
            id: RuleId::new(),
            profile_id: ProfileId::new(),
            value: "yandex.ru".into(),
            negate,
            enabled: true,
            sort_order: 0,
            target_port,
        }
    }

    /// `ADR-0247`: parking keeps the row and drops every inbound, which is what the `Off` entry of
    /// the list means. The stored row is untouched — the user must not have to re-assign ports.
    #[test]
    fn the_parked_shape_keeps_the_identity_and_stops_matching() {
        let router = router();
        let parked = router.off_shape();
        assert_eq!(parked.id, router.id);
        assert_eq!(parked.name, router.name);
        assert_eq!(parked.selected_server_id, router.selected_server_id);
        assert!(parked.ports.is_empty());
        assert!(parked.routed_ports().is_empty());
        assert!(!parked.serves(2080));
        assert_eq!(
            router.ports,
            vec![2081, 2080],
            "the row itself is not edited"
        );
    }

    /// Ports come back sorted and unique, because the compiler and the list both read them as a set.
    #[test]
    fn a_routers_ports_are_a_sorted_set() {
        let mut router = router();
        router.ports = vec![2082, 2080, 2081, 2081];
        assert_eq!(router.routed_ports(), vec![2080, 2081, 2082]);
        router.ports.clear();
        assert!(router.routed_ports().is_empty());
    }

    /// A target on an inbound port is the router's own listener: not an external target, so the
    /// window must not paint it as missing. The rule itself is still emitted elsewhere.
    #[test]
    fn a_self_target_is_not_a_missing_channel() {
        let router = router();
        assert!(!router.is_self_target(&rule(2082, false)));
        assert!(router.is_self_target(&rule(2081, false)));
        assert_eq!(
            router.shuffle_targets(&[rule(2081, false)]),
            Vec::<u16>::new()
        );
        assert_eq!(router.shuffle_targets(&[rule(2082, false)]), vec![2082]);
        let mut disabled = rule(2082, false);
        disabled.enabled = false;
        assert!(
            router.shuffle_targets(&[disabled]).is_empty(),
            "a rule that is off is not compiled"
        );
    }

    /// Both conditions target the same channel; the flag only decides which domains match.
    #[test]
    fn a_negated_rule_is_still_a_shuffle_to_its_port() {
        let router = router();
        assert_eq!(router.shuffle_targets(&[rule(2082, true)]), vec![2082]);
    }
}

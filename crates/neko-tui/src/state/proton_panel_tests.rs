//! The Proton panel's random default: a country, then a server inside it.
//!
//! The request this exists for is a load question, not a UI one: every installation that accepted
//! the default opened on the same country's first server, so the free tier's measured default all
//! arrived at one endpoint. The pick has to be stable for a seed (a test can then assert it) and
//! has to visit more than one row across seeds (that is the whole point).

use super::ProtonPanel;
use neko_domain::{ProtonCatalog, ProtonServerSummary};

fn server(id: &str, country: &str) -> ProtonServerSummary {
    ProtonServerSummary {
        id: id.to_owned(),
        name: format!("{country}-FREE#{id}"),
        country: country.to_owned(),
        city: None,
        tier: 0,
        load: 10,
        score: 1.0,
        entry_ip: "198.51.100.1".to_owned(),
        exit_ip: "198.51.100.2".to_owned(),
        public_key: "AAAA".to_owned(),
        status: 1,
    }
}

fn panel() -> ProtonPanel {
    let mut panel = ProtonPanel::new();
    panel.catalog = Some(ProtonCatalog {
        fetched_at_ms: 1,
        servers: vec![
            server("a1", "NL"),
            server("a2", "NL"),
            server("a3", "NL"),
            server("b1", "US"),
            server("b2", "US"),
            server("c1", "JP"),
        ],
    });
    panel.clamp();
    panel
}

/// The draw is a country first, so the server it lands on is in that country's own list.
#[test]
fn a_randomised_selection_is_a_country_and_a_server_inside_it() {
    for seed in 0..64 {
        let mut panel = panel();
        panel.randomize(seed);
        let country = panel.country().expect("a catalogue has countries");
        let server = panel.server().expect("the selected country has a server");
        assert_eq!(
            server.country, country,
            "seed {seed} selected a server outside the selected country"
        );
        assert!(panel.country_index < panel.countries().len());
    }
}

/// The same seed is the same pair. Without this the panel could only be tested by drawing many
/// samples and hoping, which is how a flaky test gets written.
#[test]
fn the_same_seed_selects_the_same_pair() {
    let mut first = panel();
    let mut second = panel();
    first.randomize(0x5EED);
    second.randomize(0x5EED);
    assert_eq!(first.country_index, second.country_index);
    assert_eq!(first.server_index, second.server_index);
}

/// The spread is the requirement: across seeds the selection has to visit more than the first row.
#[test]
fn different_seeds_spread_across_the_catalogue() {
    let mut pairs = std::collections::HashSet::new();
    for seed in 0..64 {
        let mut panel = panel();
        panel.randomize(seed);
        pairs.insert((panel.country_index, panel.server_index));
    }
    assert!(
        pairs.len() >= 4,
        "64 seeds selected only {pairs:?}; the default is still pinned"
    );
    let countries: std::collections::HashSet<_> =
        pairs.iter().map(|(country, _)| *country).collect();
    assert!(
        countries.len() >= 2,
        "the default never left one country: {pairs:?}"
    );
}

/// A catalogue with two countries but a single server in one of them must not select past its end.
#[test]
fn a_short_country_keeps_the_server_index_inside_its_list() {
    let mut panel = ProtonPanel::new();
    panel.catalog = Some(ProtonCatalog {
        fetched_at_ms: 1,
        servers: vec![server("a1", "NL"), server("b1", "US")],
    });
    panel.clamp();
    for seed in 0..32 {
        panel.randomize(seed);
        assert_eq!(panel.server_index, 0, "one server per country");
    }
}

/// A panel with no catalogue stays at zero rather than panicking on an empty list.
#[test]
fn an_empty_catalogue_selects_nothing() {
    let mut panel = ProtonPanel::new();
    panel.randomize(0xDEAD);
    assert_eq!(panel.country_index, 0);
    assert_eq!(panel.server_index, 0);
    assert!(panel.country().is_none());
    assert!(panel.server().is_none());
}

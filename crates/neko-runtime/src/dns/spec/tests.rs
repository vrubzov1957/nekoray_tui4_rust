// Tests extracted from `crates/neko-runtime/src/dns/spec.rs` (lines 725-1326) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

fn upstreams() -> Vec<DnsUpstream> {
    [
        "tls://1.1.1.1",
        "https://1.1.1.1/dns-query",
        "tls://9.9.9.9",
    ]
    .iter()
    .map(|value| DnsUpstream::parse(value).expect("a valid upstream"))
    .collect()
}

fn run() -> DnsRun {
    DnsRun {
        conf_dir: PathBuf::from("/state/dns/conf"),
        work_dir: PathBuf::from("/state/dns/work"),
        ui_host_port: UI_PORT,
        dns_host: neko_domain::DNS_LOOPBACK,
    }
}

/// A run whose DNS port is published on a container runtime's own address, as on macOS.
fn run_on_runtime_address() -> DnsRun {
    DnsRun {
        dns_host: "192.168.64.2".parse().expect("a literal address"),
        ..run()
    }
}

#[test]
fn the_resolver_publishes_no_port_on_a_wildcard_address() {
    // The one mistake in this module that a later release cannot undo: a resolver published on
    // `0.0.0.0` is an open resolver for the whole network while it exists. The check is here *and*
    // in `ensure_not_an_open_resolver`, because this test only proves the constructor agrees with
    // itself.
    //
    // The property is "a specific address", not "loopback": where the resolver is reachable is the
    // container runtime's answer (ADR-0071), so a runtime-address run is as correct as a loopback
    // one — and both are checked, so a change that started producing a wildcard fails here.
    for spec in [run(), run_on_runtime_address()] {
        let ports = spec.ports();
        assert!(
            ports.iter().all(|port| !port.is_wildcard()),
            "no published port may name a wildcard address: {ports:?}"
        );
        ensure_not_an_open_resolver(&spec.container_run())
            .expect("a specific address is not an open resolver");
    }
}

#[test]
fn a_runtime_address_moves_the_dns_mapping_and_the_endpoint_together() {
    // The mapping and the endpoint have to move together: the endpoint is what the system
    // resolver is told, and a mapping that moved alone would leave the machine asking a port
    // nothing is published on. The UI mapping is the control: it stays on loopback, because
    // nothing outside this machine needs the resolver's own interface.
    let run = run_on_runtime_address();
    let rendered: Vec<String> = run.ports().iter().map(PortPublish::render).collect();
    assert!(
        rendered.contains(&"192.168.64.2:53:53/udp".to_owned()),
        "{rendered:?}"
    );
    assert!(
        rendered.contains(&"192.168.64.2:53:53".to_owned()),
        "{rendered:?}"
    );
    assert!(
        rendered.contains(&"127.0.0.1:3000:3000".to_owned()),
        "the control interface stays on loopback: {rendered:?}"
    );
    assert_eq!(
        run.endpoint(),
        "192.168.64.2:53".parse().expect("an address"),
        "the endpoint the system resolver is told must be the address the port is published on"
    );
}

#[test]
fn the_loopback_run_still_publishes_and_reports_loopback() {
    // The platforms whose runtime binds the published port itself must not have moved.
    let run = run();
    let rendered: Vec<String> = run.ports().iter().map(PortPublish::render).collect();
    assert!(
        rendered.contains(&"127.0.0.1:53:53/udp".to_owned()),
        "{rendered:?}"
    );
    assert!(
        rendered.contains(&"127.0.0.1:53:53".to_owned()),
        "{rendered:?}"
    );
    assert_eq!(
        run.endpoint(),
        neko_domain::loopback_endpoint(),
        "the default run is the loopback one"
    );
    // A run built from paths alone is loopback until a caller says otherwise, which is what makes
    // the runtime-address case a decision rather than an accident of construction.
    let root = PathBuf::from("/tmp/nekotui-dns-spec-paths");
    let paths = neko_platform::AppPaths {
        config_dir: root.clone(),
        data_dir: root.clone(),
        state_dir: root.clone(),
        runtime_dir: root.clone(),
        log_dir: root,
    };
    assert_eq!(
        DnsRun::from_paths(&paths).dns_host,
        neko_domain::DNS_LOOPBACK
    );
    assert_eq!(
        DnsRun::publishing_on("192.168.64.2".parse().expect("a literal address"), &paths).dns_host,
        "192.168.64.2".parse::<IpAddr>().expect("a literal address"),
        "the builder is the one way an address gets in"
    );
}

#[test]
fn both_transports_of_port_53_are_published() {
    // Docker's `-p` defaults to TCP, so a UDP mapping that was not written separately leaves a
    // resolver that answers `dig +tcp` and never sees what a stub resolver sends.
    let rendered: Vec<String> = run().ports().iter().map(PortPublish::render).collect();
    assert!(
        rendered.contains(&"127.0.0.1:53:53/udp".to_owned()),
        "{rendered:?}"
    );
    assert!(
        rendered.contains(&"127.0.0.1:53:53".to_owned()),
        "{rendered:?}"
    );
    // The UI is on its own host port and the container's fixed one.
    assert!(
        rendered.contains(&"127.0.0.1:3000:3000".to_owned()),
        "{rendered:?}"
    );
}

#[test]
fn a_spec_that_exposes_the_resolver_is_refused_by_name() {
    // The refusal has to name the mapping, because the message is what a maintainer sees when a
    // change to the port list is the bug.
    let mut spec = run().container_run();
    spec.ports[0].host_ip = "0.0.0.0".to_owned();
    let error = ensure_not_an_open_resolver(&spec).expect_err("0.0.0.0 must be refused");
    assert_eq!(error.code, neko_domain::ErrorCode::InvalidArgument);
    let detail = error.detail.unwrap_or_default();
    assert!(detail.contains("0.0.0.0:53:53/udp"), "{detail}");
    // And the v6 wildcard is the same refusal, not a second rule.
    let mut v6 = run().container_run();
    v6.ports[0].host_ip = "::".to_owned();
    assert!(
        ensure_not_an_open_resolver(&v6).is_err(),
        "the v6 wildcard is a wildcard too"
    );
}

#[test]
fn the_container_grants_no_capability_and_inherits_no_resolver() {
    let spec = run().container_run();
    assert!(spec.caps.is_empty());
    assert!(spec.resolver.is_none());
    assert!(spec.env.is_empty());
    // The image's own `CMD` is relied on rather than re-spelled; the digest pin fixes it.
    assert!(spec.command.is_empty());
    assert_eq!(spec.name, CONTAINER_NAME);
    assert_eq!(spec.restart, Some(RestartPolicy::UnlessStopped));
}

#[test]
fn the_labels_mark_the_container_and_record_the_ui_port() {
    let labels = run().labels();
    assert!(labels.contains(&(LABEL_MARK.to_owned(), MARK_VALUE.to_owned())));
    assert!(labels.contains(&(LABEL_UI_PORT.to_owned(), UI_PORT.to_string())));
    // The filter is the marker, never the name — a container a user called `nekotui-dns` must not
    // be adopted and then removed by our own teardown.
    let filter = list_filter();
    assert!(filter.contains(LABEL_MARK));
    assert!(!filter.contains(CONTAINER_NAME));
}

#[test]
fn a_chosen_ui_port_moves_both_the_mapping_and_the_label() {
    // The two have to move together: the label is what `status` reads back, so a mapping that
    // moved alone would make the reported port wrong rather than merely stale.
    let moved = DnsRun {
        ui_host_port: 3333,
        ..run()
    };
    let rendered: Vec<String> = moved.ports().iter().map(PortPublish::render).collect();
    assert!(
        rendered.contains(&"127.0.0.1:3333:3000".to_owned()),
        "{rendered:?}"
    );
    assert!(
        moved
            .labels()
            .contains(&(LABEL_UI_PORT.to_owned(), "3333".to_owned()))
    );
    // The DNS mapping is untouched: only the UI port is a choice.
    assert!(rendered.contains(&"127.0.0.1:53:53/udp".to_owned()));
}

#[test]
fn both_mounts_are_writable_because_the_resolver_rewrites_its_own_config() {
    let mounts = run().mounts();
    assert_eq!(mounts.len(), 2);
    assert!(mounts.iter().all(|mount| !mount.read_only));
    assert_eq!(mounts[0].target, CONF_MOUNT);
    assert_eq!(mounts[1].target, WORK_MOUNT);
    assert_eq!(
        run().conf_file(),
        PathBuf::from("/state/dns/conf/AdGuardHome.yaml")
    );
}

#[test]
fn the_seed_config_is_exactly_the_document_it_is_expected_to_be() {
    // A golden test, because the YAML is the interface between this product and an image we do not
    // build: a change here should be a visible change to this expectation rather than a diff
    // nobody reads. The `$` and `/` in the hash are why the password is quoted.
    let hash = "$2b$12$abcdefghijklmnopqrstuvABCDEFGHIJKLMNOPQRSTUVWXYZ012345";
    let config = seed_config(hash, &upstreams(), DnsFiltering::Security);
    let expected = "\
# Generated by NekoTUI. Do not edit: the file is rewritten from the store on every
# activation, and a hand edit is lost the next time the subsystem is enabled.
schema_version: 34
http:
  address: 0.0.0.0:3000
users:
  - name: nekotui
    password: \"$2b$12$abcdefghijklmnopqrstuvABCDEFGHIJKLMNOPQRSTUVWXYZ012345\"
dns:
  bind_hosts:
    - 0.0.0.0
  port: 53
  serve_plain_dns: true
  upstream_mode: parallel
  upstream_dns:
    - tls://1.1.1.1
    - https://1.1.1.1/dns-query
    - tls://9.9.9.9
  bootstrap_dns:
    - 1.1.1.1
    - 9.9.9.9
  cache_enabled: true
  cache_optimistic: true
# Filtering is ON, scoped to **known-malicious names only**: malware (URLHaus) and phishing
# (PhishTank and OpenPhish). The lists below are the whole of it — the disabled ones are lists this
# product has seen and refused, and the file that decides between the two is
# `upstream/adguardhome-filters.toml`. No ad, tracker, parental-control or safe-search list is
# enabled here or anywhere else: the button promises to unblock DNS, not to curate it.
filters:
  - enabled: true
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_11.txt
    name: Malicious URL Blocklist (URLHaus)
    id: 11
  - enabled: true
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_30.txt
    name: Phishing URL Blocklist (PhishTank and OpenPhish)
    id: 30
  - enabled: false
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_1.txt
    name: AdGuard DNS filter
    id: 1
  - enabled: false
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_2.txt
    name: AdAway Default Blocklist
    id: 2
  - enabled: false
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_12.txt
    name: Dandelion Sprout's Anti-Malware List
    id: 12
  - enabled: false
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_42.txt
    name: ShadowWhisperer's Malware List
    id: 42
  - enabled: false
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_44.txt
    name: HaGeZi's Threat Intelligence Feeds
    id: 44
  - enabled: false
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_52.txt
    name: HaGeZi's Encrypted DNS/VPN/TOR/Proxy Bypass
    id: 52
  - enabled: false
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_56.txt
    name: HaGeZi's The World's Most Abused TLDs
    id: 56
filtering:
  protection_enabled: true
  filtering_enabled: true
  filters_update_interval: 24
#
# Everything above is generated and is rewritten on every activation, so editing it does nothing.
# Which lists are enabled comes from `upstream/adguardhome-filters.toml` in the source tree; the
# switch for filtering as a whole is NEKOTUI_DNS_FILTERING in the environment of the process that
# enables the resolver: `off` disables filtering entirely, `security` (the default) enables it.
querylog:
  enabled: true
  file_enabled: false
statistics:
  enabled: true
  interval: 24h
";
    assert_eq!(config, expected);
}

#[test]
fn the_seed_config_can_be_generated_with_filtering_off() {
    // The other half of the golden pair. `Off` is not an empty `filters:` block: it is the same
    // catalog with every flag down. A list that is named and disabled is a statement; an omitted
    // one is a question — and AdGuard Home's own documentation says that removing an entry "will
    // reset it to the default value", which is not a property to hand the ad list we refuse. The
    // tail comment is identical in both states, because it is about the switches, not the state.
    let config = seed_config("$2b$12$x", &upstreams(), DnsFiltering::Off);
    assert!(config.contains("  - enabled: false\n"));
    assert!(!config.contains("  - enabled: true\n"));
    assert!(config.contains("  protection_enabled: false\n"));
    assert!(config.contains("  filtering_enabled: false\n"));
    assert!(!config.contains("filters_update_interval"));
    assert!(config.contains(FILTER_CATALOG_PATH));
    assert!(config.contains(FILTERING_ENV));
    assert!(
        config
            .contains("# Filtering is OFF: every list below is disabled, and no name is refused.")
    );
}

#[test]
fn the_seed_config_keeps_the_query_log_in_memory_and_the_upstreams_parallel() {
    // The decisions that are *not* about filtering, asserted separately from the golden text so
    // that a deliberate change to one of them has to change a *named* expectation.
    let config = seed_config("$2b$12$x", &upstreams(), DnsFiltering::Security);
    assert!(config.contains("file_enabled: false"));
    assert!(config.contains("upstream_mode: parallel"));
    // And the address is the container's, not the host's: binding loopback inside would be
    // unreachable through the published mapping.
    assert!(config.contains("address: 0.0.0.0:3000"));
}

#[test]
fn the_filter_catalog_parses_and_holds_its_invariants() {
    // ADR-0075. The catalog is the switch, so the properties that make a list admissible have to
    // hold for the *file* rather than for a constant somebody remembers to keep in two places.
    let catalog = filter_catalog();
    assert!(!catalog.is_empty(), "the catalog is empty");

    // AdGuard Home keys a list's on-disk copy by id, and `idGenerator.fix` reassigns a duplicate
    // or a zero — which orphans the cache file. Both are this file's job to get right.
    let mut ids: Vec<u32> = catalog.iter().map(|list| list.id).collect();
    let named = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), named, "two entries share an id");
    assert!(catalog.iter().all(|list| list.id != 0), "an id is zero");

    // Every entry is reasoned, enabled or not: a refusal recorded without its reason is one the
    // next person has to re-litigate.
    for list in catalog {
        assert!(!list.why.trim().is_empty(), "{} has no reason", list.name);
        assert!(
            list.url()
                .starts_with("https://adguardteam.github.io/HostlistsRegistry/assets/filter_"),
            "{} is not a registry list",
            list.url()
        );
        assert!(
            matches!(list.purpose.as_str(), "security" | "general"),
            "{} has an unclassified purpose {:?}",
            list.name,
            list.purpose
        );
    }

    // The enabled set *is* the decision, so it is named rather than counted.
    let enabled: Vec<String> = catalog
        .iter()
        .filter(|list| list.enabled)
        .map(FilterList::url)
        .collect();
    assert_eq!(
        enabled,
        vec![
            "https://adguardteam.github.io/HostlistsRegistry/assets/filter_11.txt".to_owned(),
            "https://adguardteam.github.io/HostlistsRegistry/assets/filter_30.txt".to_owned(),
        ]
    );
    // ... and every one of them is a security list.
    for list in catalog.iter().filter(|list| list.enabled) {
        assert_eq!(
            list.purpose, "security",
            "{} is enabled and is not a security list",
            list.name
        );
    }

    // The two lists AdGuard Home gives a resolver nobody configured — one an ad filter, one the
    // AdAway ad list — are *in the file*, disabled. The refusal is a statement, not an omission.
    let refused: Vec<String> = catalog
        .iter()
        .filter(|list| !list.enabled)
        .map(FilterList::url)
        .collect();
    for ad in [
        "https://adguardteam.github.io/HostlistsRegistry/assets/filter_1.txt",
        "https://adguardteam.github.io/HostlistsRegistry/assets/filter_2.txt",
    ] {
        assert!(
            refused.iter().any(|url| url == ad),
            "{ad} is not named as a refusal"
        );
    }
}

#[test]
fn the_generated_config_enables_exactly_the_catalogs_enabled_lists() {
    // The join between the file and the artifact. The golden test pins the *text*; this pins the
    // rule, so a catalog change that somebody regenerated the golden text for still has to pass.
    let catalog = filter_catalog();

    let security = filter_entries(&seed_config(
        "$2b$12$x",
        &upstreams(),
        DnsFiltering::Security,
    ));
    assert_eq!(security.len(), catalog.len(), "the block names every entry");
    for ((enabled, url), list) in security.iter().zip(catalog) {
        assert_eq!(url, &list.url());
        assert_eq!(*enabled, list.enabled, "{}", list.name);
    }
    assert!(
        security.iter().any(|(enabled, _)| *enabled),
        "nothing is on"
    );

    // `Off` is the same block with every flag down — the same lists, not fewer.
    let off = filter_entries(&seed_config("$2b$12$x", &upstreams(), DnsFiltering::Off));
    assert_eq!(off.len(), catalog.len());
    assert!(
        off.iter().all(|(enabled, _)| !*enabled),
        "Off left a list enabled"
    );
    assert_eq!(
        off.iter().map(|(_, url)| url.as_str()).collect::<Vec<_>>(),
        security
            .iter()
            .map(|(_, url)| url.as_str())
            .collect::<Vec<_>>(),
        "Off must name the same lists"
    );
}

#[test]
fn the_generator_writes_every_key_the_manifest_names() {
    // The other half of the contract. `upstream/adguardhome.toml` records the schema facts this
    // module depends on, so that a **digest bump** is a task with a checklist rather than an
    // archaeology dig. A key recorded there that the generator no longer writes is a stale
    // checklist entry — exactly what the next person would trust and be misled by. This is what
    // makes the record non-vacuous; `verify-static.py` checks the same thing from the outside.
    let schema = config_schema();
    assert_eq!(
        schema.version,
        schema_version(),
        "the manifest's schema version is not the one the generator declares"
    );

    let config = seed_config("$2b$12$x", &upstreams(), DnsFiltering::Security);
    for key in &schema.top_level {
        assert!(
            config
                .lines()
                .any(|line| line.starts_with(&format!("{key}:"))),
            "the manifest names the top-level key {key:?}, which the generator does not write"
        );
    }
    for key in &schema.filtering_keys {
        assert!(
            config.contains(&format!("  {key}: ")),
            "the manifest names the filtering key {key:?}, which the generator does not write"
        );
    }

    // The entry shape is asserted as a whole, so that "the key appears somewhere" cannot be
    // satisfied by an unrelated line: `users:` also has a `name:`.
    let first = filter_catalog().first().expect("a catalog entry");
    let entry = format!(
        "  - enabled: {}\n    url: {}\n    name: {}\n    id: {}\n",
        first.enabled,
        first.url(),
        first.name,
        first.id
    );
    assert!(
        config.contains(&entry),
        "the shape of a filters entry changed:\n{entry}"
    );
    for key in &schema.filter_entry {
        assert!(
            entry.contains(&format!("{key}: ")),
            "the manifest names the filters key {key:?}, which the generator does not write"
        );
    }
}

/// The `(enabled, url)` pairs of the generated `filters:` block, in the order they were written.
fn filter_entries(config: &str) -> Vec<(bool, String)> {
    let block = config
        .split("filters:\n")
        .nth(1)
        .expect("the config has a filters block");
    let mut entries: Vec<(bool, String)> = Vec::new();
    for line in block.lines() {
        if let Some(rest) = line.strip_prefix("  - enabled: ") {
            entries.push((rest == "true", String::new()));
        } else if let Some(rest) = line.strip_prefix("    url: ") {
            entries
                .last_mut()
                .expect("a url follows its enabled flag")
                .1 = rest.to_owned();
        } else if !line.starts_with("    ") {
            break;
        }
    }
    entries
}

#[test]
fn the_filtering_switch_reads_only_off_as_off() {
    // The variable is read on the enable path, so an unrecognised value keeps the default rather
    // than failing an enable: a typo must not be able to stop the machine from resolving. The
    // parse is tested through its own function rather than by setting the variable, because the
    // environment is process-wide and this crate forbids `unsafe`.
    for value in ["off", "OFF", "  off  ", "Off", "oFf"] {
        assert_eq!(parse_filtering(Some(value)), DnsFiltering::Off, "{value:?}");
    }
    for value in ["security", "SECURITY", "on", "true", "", "  ", "no"] {
        assert_eq!(
            parse_filtering(Some(value)),
            DnsFiltering::Security,
            "{value:?}"
        );
    }
    // Unset keeps the default, which is the state a machine with no configuration is in.
    assert_eq!(parse_filtering(None), DnsFiltering::Security);
    // And the variable the parse is wired to is the one the docs and the generated config name.
    assert_eq!(FILTERING_ENV, "NEKOTUI_DNS_FILTERING");
}

#[test]
fn the_bootstrap_list_names_each_host_once_in_the_order_it_was_chosen() {
    // Two upstreams of one operator are one server written twice; the list is servers, not lines.
    let config = seed_config("$2b$12$x", &upstreams(), DnsFiltering::Security);
    let bootstrap = config
        .split("bootstrap_dns:\n")
        .nth(1)
        .expect("the bootstrap block")
        .lines()
        .take_while(|line| line.starts_with("    - "))
        .map(|line| line.trim_start_matches("    - "))
        .collect::<Vec<_>>();
    assert_eq!(bootstrap, vec!["1.1.1.1", "9.9.9.9"]);
}

#[test]
fn the_runtime_is_held_to_the_digest_and_the_tag_is_only_a_label() {
    // The pin and the label are different strings and both are needed: the runtime call uses the
    // digest, the human-readable command uses the tag. Asserting they are the *same* would be the
    // test that let a mutable tag become the pin.
    let reference = image_reference();
    assert_eq!(
        reference,
        "adguard/adguardhome@sha256:aba9e3bf0613be3ba3755e1fc311b126e2c24bec25e18b6483894a88283074f0"
    );
    assert_eq!(image_label(), "adguard/adguardhome:v0.107.79");
    assert!(reference.contains(IMAGE_DIGEST));
    assert!(!reference.contains(IMAGE_TAG));
    // `sha256:` followed by 64 hex characters, and nothing else — the shape `verify-static.py`
    // checks in the manifest, checked here on the constant it compares it against.
    let hex = IMAGE_DIGEST
        .strip_prefix("sha256:")
        .expect("a sha256 digest");
    assert_eq!(hex.len(), 64);
    assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn a_config_is_only_present_when_the_file_is_really_there() {
    let dir = std::env::temp_dir().join(format!("nekotui-dns-spec-{}", std::process::id()));
    let run = DnsRun {
        conf_dir: dir.clone(),
        work_dir: dir.join("work"),
        ui_host_port: UI_PORT,
        dns_host: neko_domain::DNS_LOOPBACK,
    };
    assert!(!config_present(&run));
    assert_eq!(required_dirs(&run).len(), 2);
}

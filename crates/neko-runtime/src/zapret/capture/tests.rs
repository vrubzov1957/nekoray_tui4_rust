// Tests extracted from `crates/neko-runtime/src/zapret/capture.rs` (lines 463-793) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::PortSpec;

fn ports(tokens: &[&str]) -> Vec<PortSpec> {
    tokens
        .iter()
        .map(|token| PortSpec::new(*token).expect("valid port spec"))
        .collect()
}

fn window(tcp: &[&str], udp: &[&str]) -> WindowSpec {
    WindowSpec {
        tcp: ports(tcp),
        udp: ports(udp),
        inbound: false,
    }
}

/// The same window with the strategy asking for inbound packets.
fn two_way(tcp: &[&str], udp: &[&str]) -> WindowSpec {
    WindowSpec {
        inbound: true,
        ..window(tcp, udp)
    }
}

#[test]
fn the_ruleset_creates_our_own_table_and_one_rule_per_transport() {
    let batch = ruleset(200, &window(&["443"], &["50000-50100"])).expect("a window");
    assert_eq!(
        batch,
        "add table inet nekotui-zapret\n\
         add chain inet nekotui-zapret output { type filter hook postrouting priority 99; }\n\
         add rule inet nekotui-zapret output meta mark and 0x40000000 == 0 tcp dport { 443 } queue num 200 bypass comment \"nekotui zapret capture\"\n\
         add rule inet nekotui-zapret output meta mark and 0x40000000 == 0 udp dport { 50000-50100 } queue num 200 bypass comment \"nekotui zapret capture\"\n"
    );
}

#[test]
fn every_rule_excludes_the_engines_own_fwmark() {
    // The rule matches on `dport` alone, so without this clause the engine's own injected
    // packets — which it marks with `DESYNC_MARK` and sends from this same host — come back to
    // it, get desynchronised again, and so on. Upstream excludes the mark in its own rules
    // (`docs/nftables.txt`, `common/nft.sh`); we did not.
    //
    // Asserted per rule rather than once for the batch, because a clause that reached only the
    // first of the two rules would leave the UDP half recursing.
    let batch = ruleset(200, &window(&["80", "443"], &["443", "50000-50100"])).expect("a window");
    let rules: Vec<&str> = batch
        .lines()
        .filter(|line| line.starts_with("add rule"))
        .collect();
    assert_eq!(rules.len(), 2);
    for rule in rules {
        assert!(rule.contains("meta mark and 0x40000000 == 0"), "{rule}");
        // The clause must precede the match, as it does upstream: a rule that steered the packet
        // and then decided the mark was wrong would already have handed it to the engine.
        let mark = rule.find("meta mark").expect("the mark clause");
        let dport = rule.find("dport").expect("the port match");
        assert!(mark < dport, "{rule}");
    }
}

#[test]
fn the_excluded_mark_is_the_one_nfqws_sets_by_default() {
    // The value is not ours to choose: `nfqws` marks its injections with
    // `DPI_DESYNC_FWMARK_DEFAULT` (`nfq/desync.h`), which `config.default` also spells as
    // `DESYNC_MARK=0x40000000`. A rule excluding any other bit would exclude nothing, and the
    // batch would still read as if it were protecting something.
    assert_eq!(DESYNC_MARK, 0x4000_0000);
    assert_eq!(format!("{DESYNC_MARK:#010X}"), "0x40000000");
    assert!(
        ruleset(200, &window(&["443"], &[]))
            .expect("a window")
            .contains("0x40000000")
    );
}

#[test]
fn the_table_is_not_the_one_zaprets_own_installer_owns() {
    // An activation that began with `delete table inet zapret` would dismantle a working zapret
    // installation on the same host. The name is therefore a correctness property.
    assert_eq!(TABLE, "nekotui-zapret");
    assert!(
        ruleset(200, &window(&["443"], &[]))
            .expect("a window")
            .contains("inet nekotui-zapret")
    );
    assert!(
        !ruleset(200, &window(&["443"], &[]))
            .expect("a window")
            .contains("inet zapret ")
    );
    assert!(!teardown().contains("inet zapret "));
}

#[test]
fn every_rule_bypasses_the_queue() {
    // Without `bypass`, a packet arriving while no process holds the queue is dropped by the
    // kernel — i.e. the network goes down in every window between two activations.
    let batch = ruleset(200, &window(&["80", "443"], &["443"])).expect("a window");
    let rules: Vec<&str> = batch
        .lines()
        .filter(|line| line.starts_with("add rule"))
        .collect();
    assert_eq!(rules.len(), 2);
    for rule in rules {
        assert!(rule.contains(" queue num 200 bypass "), "{rule}");
    }
}

#[test]
fn the_queue_number_is_the_one_the_engine_binds() {
    let batch = ruleset(4321, &window(&["443"], &[])).expect("a window");
    assert!(batch.contains("queue num 4321 bypass"), "{batch}");
    assert!(!batch.contains("queue num 200"), "{batch}");
}

#[test]
fn an_empty_window_has_nothing_to_steer() {
    // The engine would bind a queue nothing feeds: alive, and doing nothing. Refusing to render
    // a batch is what keeps the caller from installing an empty table and calling it configured.
    assert!(ruleset(200, &WindowSpec::default()).is_none());
    assert!(WindowSpec::default().is_empty());
    assert!(ruleset(200, &window(&[], &[])).is_none());
}

#[test]
fn a_window_with_only_one_transport_steers_that_one() {
    // `--wf-tcp` and `--wf-udp` are independent in the corpus, so a strategy may declare one.
    let tcp_only = ruleset(200, &window(&["443"], &[])).expect("a window");
    assert!(tcp_only.contains("tcp dport { 443 }"), "{tcp_only}");
    assert!(!tcp_only.contains("udp dport"), "{tcp_only}");

    let udp_only = ruleset(200, &window(&[], &["443"])).expect("a window");
    assert!(udp_only.contains("udp dport { 443 }"), "{udp_only}");
    assert!(!udp_only.contains("tcp dport"), "{udp_only}");
}

#[test]
fn a_full_corpus_window_renders_as_one_set_per_transport() {
    // The exact window all 22 pinned Flowseal strategies declare, with the two `%VAR%`
    // placeholders resolved away as the importer leaves them out.
    let batch = ruleset(
        200,
        &window(
            &["80", "443", "2053", "2083", "2087", "2096", "8443"],
            &["443", "19294-19344", "50000-50100"],
        ),
    )
    .expect("a window");
    assert!(
        batch.contains("tcp dport { 80, 443, 2053, 2083, 2087, 2096, 8443 }"),
        "{batch}"
    );
    assert!(
        batch.contains("udp dport { 443, 19294-19344, 50000-50100 }"),
        "{batch}"
    );
    // Three rules' worth of text, but two rules: the chain and the table are not rules.
    assert_eq!(batch.matches("add rule").count(), 2);
}

#[test]
fn the_teardown_deletes_the_whole_table_and_names_no_rule() {
    // Removal must not depend on knowing the rule shape: a teardown that replayed rules would
    // leave behind anything a later version added.
    assert_eq!(teardown(), "delete table inet nekotui-zapret\n");
    assert!(!teardown().contains("add "));
    assert!(!teardown().contains("rule"));
}

#[test]
fn an_outbound_only_strategy_never_hooks_input() {
    // zapret's own Linux default is outbound-only, and it stays the default here: a strategy
    // that never writes `--in-range` gets exactly the batch it got before the direction became
    // representable. The flag is what adds the second chain, so this test is the guard against
    // every strategy paying for one strategy's feature.
    //
    // Necessary, and **not sufficient** for the claim this test's name makes: the hook is what
    // keeps *arriving* packets out, and it says nothing about which of the packets this host
    // *sends* are in scope. See `a_window_that_reaches_the_ephemeral_range_steers_our_own_replies`
    // for the half the hook cannot cover.
    let batch = ruleset(200, &window(&["443"], &["443"])).expect("a window");
    assert!(batch.contains("hook postrouting"), "{batch}");
    assert!(!batch.contains("hook prerouting"), "{batch}");
    assert!(!batch.contains("hook input"), "{batch}");
    assert!(!batch.contains("sport"), "{batch}");
    assert_eq!(batch.matches("add chain").count(), 1, "{batch}");
}

#[test]
fn an_inbound_window_hooks_input_and_matches_the_source_port() {
    // The whole point of the flag: the peer's port is the *source* port of an arriving packet,
    // so a `dport` match in the `input` chain would steer nothing. Asserted as a shape rather
    // than as a substring, because getting this wrong produces a batch nft accepts and an
    // engine that never sees an inbound byte.
    let batch = ruleset(200, &two_way(&["443"], &["443"])).expect("a window");
    assert_eq!(
        batch,
        "add table inet nekotui-zapret\n\
         add chain inet nekotui-zapret output { type filter hook postrouting priority 99; }\n\
         add rule inet nekotui-zapret output meta mark and 0x40000000 == 0 tcp dport { 443 } queue num 200 bypass comment \"nekotui zapret capture\"\n\
         add rule inet nekotui-zapret output meta mark and 0x40000000 == 0 udp dport { 443 } queue num 200 bypass comment \"nekotui zapret capture\"\n\
         add chain inet nekotui-zapret input { type filter hook input priority -150; }\n\
         add rule inet nekotui-zapret input meta mark and 0x40000000 == 0 tcp sport { 443 } queue num 200 bypass comment \"nekotui zapret capture\"\n\
         add rule inet nekotui-zapret input meta mark and 0x40000000 == 0 udp sport { 443 } queue num 200 bypass comment \"nekotui zapret capture\"\n"
    );
}

#[test]
fn both_directions_feed_one_queue() {
    // One engine binds one queue. Two rules feeding two queues would need two `nfqws`
    // processes, and the second one would desynchronise packets the first had already handled.
    let batch = ruleset(200, &two_way(&["443"], &[])).expect("a window");
    let queues: Vec<&str> = batch
        .lines()
        .filter(|line| line.starts_with("add rule"))
        .collect();
    assert_eq!(queues.len(), 2);
    for rule in queues {
        assert!(rule.contains("queue num 200 bypass"), "{rule}");
    }
}

#[test]
fn the_inbound_chain_runs_before_the_filter_hook() {
    // Upstream's `input_hook` is −150, i.e. before the default `filter` priority. A firewall
    // that drops the packet at priority 0 would otherwise hide it from the queue, and the one
    // strategy that needs inbound packets is precisely the one whose inbound packets a DPI has
    // already made unhelpful — the watchdog has to see the silence, not the drop.
    let batch = ruleset(200, &two_way(&["443"], &[])).expect("a window");
    let chain = batch
        .lines()
        .find(|line| line.contains("hook input"))
        .expect("an input chain");
    assert!(chain.contains("priority -150"), "{chain}");
    assert!(!chain.contains("priority 99"), "{chain}");
}

#[test]
fn the_inbound_rule_bypasses_the_queue_too() {
    // The bypass argument is the same in both directions and is the reason a restart is not an
    // outage: without it, every packet arriving while the engine is down is dropped.
    let batch = ruleset(200, &two_way(&["443"], &["50000-50100"])).expect("a window");
    let inbound: Vec<&str> = batch
        .lines()
        .filter(|line| line.starts_with("add rule") && line.contains(" input "))
        .collect();
    assert_eq!(inbound.len(), 2, "{batch}");
    for rule in inbound {
        assert!(rule.contains(" queue num 200 bypass "), "{rule}");
    }
}

/// The window every strategy in the pinned Flowseal corpus carries, transcribed from
/// `fixtures/zapret/toml/general-alt9.toml`. `"12"` is `GAME_FILTER_DISABLED_PORTS` — the
/// placeholder upstream's `service.bat` writes when the game filter is off — so the corpus is
/// not the whole story: turning that filter on replaces it with `1024-65535`.
const CORPUS_TCP: &[&str] = &["80", "443", "2053", "2083", "2087", "2096", "8443", "12"];
const CORPUS_UDP: &[&str] = &["443", "19294-19344", "50000-50100", "12"];

/// The low end of the range this host's stack hands out to a connecting socket.
///
/// macOS defaults `net.inet.ip.portrange.first`/`last` to 49152–65535 and Linux defaults
/// `ip_local_port_range` to 32768–60999, so 49152 is the narrower of the two lows — a window that
/// reaches it reaches the client's source port on **both** targets.
const EPHEMERAL_LOW: u16 = 49_152;

/// Whether a `PortSpec` token overlaps the ephemeral range.
fn reaches_ephemeral(token: &str) -> bool {
    let high = token.rsplit_once('-').map_or(token, |(_, high)| high);
    high.parse::<u16>().expect("a validated port spec") >= EPHEMERAL_LOW
}

#[test]
fn a_window_that_reaches_the_ephemeral_range_steers_our_own_replies() {
    // The rule matches on `dport` alone, so it cannot tell "this host is connecting out to
    // :443" from "this host is answering a local client that happens to have bound a source port
    // the window names". Both are locally-generated packets leaving through `postrouting`, and
    // only the first is what the module doc claims to steer.
    //
    // This is not theoretical. The corpus's UDP window names `50000-50100`, which is inside the
    // ephemeral range on both targets, so a reply this host sends to a local client whose source
    // port lands there is handed to `nfqws`. A SOCKS5 `UDP ASSOCIATE` relay is squarely in that
    // set, and enabling the game filter widens the window to `1024-65535` — the whole range,
    // i.e. every TCP packet this host sends.
    //
    // **Handed to the engine, and desynchronised only if a profile's own port filter also
    // matches.** `--filter-tcp`/`--filter-udp` is a destination-port filter, so a reply to a
    // client's ephemeral source port reaches the engine and is returned unchanged unless some
    // profile names that port. Measured (iteration 30, §7 of the working doc): widening the
    // window of `z1 general ALT9` — whose profiles are all narrow — to `80,443-65535` changed
    // nothing on seven endpoints, while the netzapret «Universal» presets carry sections with
    // `--filter-tcp=80,443-65535`, where the match is real. So the exposure is a property of the
    // **pair** (window, profile filters), which is why G4 is stated on the window alone: the
    // window is the half a gate can read.
    //
    // The test pins the exposure rather than the fix, because no fix has been chosen:
    // docs/architecture/zapret-open-work.md §5.2 has the options and why the obvious one
    // (`ct state new`) is wrong.
    let corpus = window(CORPUS_TCP, CORPUS_UDP);
    let reaching: Vec<&str> = corpus
        .udp
        .iter()
        .chain(corpus.tcp.iter())
        .map(PortSpec::as_str)
        .filter(|token| reaches_ephemeral(token))
        .collect();
    assert_eq!(
        reaching,
        vec!["50000-50100"],
        "exactly one corpus port reaches a client's source port"
    );

    // And the rendered rule really does match it, with nothing restricting the match to
    // flows this host initiated or excluding our own listeners.
    let batch = ruleset(200, &corpus).expect("a window");
    let udp_rule = batch
        .lines()
        .find(|line| line.contains("udp dport"))
        .expect("a udp rule");
    assert!(udp_rule.contains("50000-50100"), "{udp_rule}");
    assert!(!udp_rule.contains("ct state"), "{udp_rule}");
    assert!(!udp_rule.contains("skuid"), "{udp_rule}");
    assert!(!udp_rule.contains("sport"), "{udp_rule}");
}

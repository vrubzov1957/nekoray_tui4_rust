// Tests extracted from `crates/neko-runtime/src/zapret/exit.rs` (lines 841-1430) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::zapret::{CompiledArgv, CompiledToml};
use neko_domain::{PortSpec, WindowSpec};

fn window(tcp: &[&str], udp: &[&str]) -> WindowSpec {
    let ports = |tokens: &[&str]| -> Vec<PortSpec> {
        tokens
            .iter()
            .map(|token| PortSpec::new(*token).expect("a valid port spec"))
            .collect()
    };
    WindowSpec {
        tcp: ports(tcp),
        udp: ports(udp),
        inbound: false,
    }
}

fn argv_config(argv: &[&str], window: WindowSpec, assets: Vec<AssetRef>) -> CompiledZapretConfig {
    CompiledZapretConfig::Argv(CompiledArgv {
        target: CompileTarget::NfqwsArgv,
        argv: argv.iter().map(OsString::from).collect(),
        window,
        assets,
        dropped: Vec::new(),
    })
}

fn asset(name: &str, bytes: &[u8]) -> AssetRef {
    use sha2::{Digest, Sha256};
    AssetRef {
        sha256: Sha256::digest(bytes).into(),
        name: name.to_owned(),
        size: u64::try_from(bytes.len()).expect("fits"),
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nekotui-exit-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn network() -> ExitNetwork {
    ExitNetwork::default()
}

#[test]
fn the_queue_flag_is_first_and_the_strategy_follows_it_untouched() {
    // The same contract `NfqwsEngine` relies on, asserted here as well because this is now the
    // function both callers go through: a `--qnum` that moved behind the first profile would
    // make `nfqws` read it as a profile flag.
    let config = argv_config(
        &["--filter-tcp=443", "--new"],
        WindowSpec::default(),
        Vec::new(),
    );
    let argv = argv_with_queue(&config, 200).expect("a command line");
    let rendered: Vec<String> = argv
        .iter()
        .map(|token| token.to_string_lossy().into_owned())
        .collect();
    assert_eq!(rendered, vec!["--qnum=200", "--filter-tcp=443", "--new"]);
}

#[test]
fn a_configuration_for_another_engine_is_refused_by_both_entry_points() {
    for config in [
        CompiledZapretConfig::Argv(CompiledArgv {
            target: CompileTarget::WinwsArgv,
            argv: vec![OsString::from("--wf-tcp=443")],
            window: WindowSpec::default(),
            assets: Vec::new(),
            dropped: Vec::new(),
        }),
        CompiledZapretConfig::Toml(CompiledToml {
            toml: String::new(),
            assets: Vec::new(),
            dropped: Vec::new(),
        }),
    ] {
        let error = argv_with_queue(&config, 200).expect_err("wrong engine");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        let error = plan(&config, 200).expect_err("wrong engine");
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
}

#[test]
fn the_plan_carries_the_rule_the_window_and_the_queue() {
    let config = argv_config(
        &["--filter-tcp=443"],
        window(&["443"], &["50000-50100"]),
        Vec::new(),
    );
    let plan = plan(&config, 4321).expect("a plan");
    assert_eq!(plan.queue(), 4321);
    assert_eq!(plan.target(), CompileTarget::NfqwsArgv);
    let rule = plan.rule().expect("the window renders a rule");
    assert!(rule.contains("queue num 4321 bypass"), "{rule}");
    // The batch the container installs is the batch the host would install, including the
    // exclusion that keeps the engine's own injections out of its own queue.
    assert!(rule.contains("meta mark and 0x40000000 == 0"), "{rule}");
    assert!(plan.dropped().is_empty());
}

#[test]
fn a_strategy_without_a_window_plans_no_rule() {
    // Not an error: a strategy with no window is legitimate, and the container installs the rule
    // only if there is one. Reporting it is `ZapretEngineHealth::Degraded`'s job on the host and
    // the recipe's job for an exit.
    let config = argv_config(&["--filter-tcp=443"], WindowSpec::default(), Vec::new());
    let plan = plan(&config, 200).expect("a plan");
    assert!(plan.rule().is_none());
}

#[test]
fn writing_produces_the_three_things_the_container_mounts() {
    let dir = temp_dir("write");
    let store = dir.join("store");
    let bundle_dir = dir.join("exit");
    fs::create_dir_all(&store).expect("the store");
    let bytes = b"1.2.3.4\n";
    let reference = asset("list-general.txt", bytes);
    fs::write(store.join(reference.store_file_name()), bytes).expect("stage the asset");

    let config = argv_config(
        &["--filter-tcp=443", "--hostlist=list-general.txt"],
        window(&["443"], &[]),
        vec![reference],
    );
    let plan = plan(&config, 200).expect("a plan");
    let bundle = write(&plan, &network(), &store, &bundle_dir).expect("a bundle");

    assert_eq!(bundle.dir, bundle_dir);
    assert_eq!(bundle.assets, vec!["list-general.txt".to_owned()]);
    assert_eq!(
        fs::read_to_string(&bundle.argv).expect("read the argv"),
        "--qnum=200\n--filter-tcp=443\n--hostlist=list-general.txt\n"
    );
    assert_eq!(bundle.tokens(), 3);
    // The engine file is written for z1 too, so the container has one format to read.
    assert_eq!(
        fs::read_to_string(&bundle.engine).expect("read the engine file"),
        "nfqws"
    );
    assert_eq!(plan.engine_name(), "nfqws");
    let rule = bundle.rule.expect("a rule");
    assert!(
        fs::read_to_string(rule)
            .expect("read the rule")
            .contains("queue num 200")
    );
    // The engine's working directory holds exactly the name the strategy asked for.
    assert_eq!(
        fs::read_to_string(bundle.assets_dir.join("list-general.txt")).expect("read the asset"),
        "1.2.3.4\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_zapret2_plan_names_nfqws2_in_the_engine_file() {
    use neko_domain::{
        EngineFamily, FilterSet, Nfqws2Call, Nfqws2Profile, Nfqws2Program, Nfqws2Step, Proto,
        ZapretStrategyId, ZapretStrategySpec,
    };
    let spec = ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: "flowseal-z2".to_owned(),
        description: None,
        window: window(&["443"], &[]),
        profiles: Vec::new(),
        hostlists: Vec::new(),
        payloads: Vec::new(),
        provenance: neko_domain::StrategyProvenance::Manual,
        engine_compat: Vec::new(),
        engine: EngineFamily::Nfqws2,
        nfqws2: Some(Nfqws2Program {
            lua: Vec::new(),
            globals: Vec::new(),
            blobs: Vec::new(),
            profiles: vec![Nfqws2Profile {
                name: "tcp443".to_owned(),
                filter: FilterSet {
                    proto: Proto::Tcp,
                    ports: vec![neko_domain::PortSpec::new("443").expect("port")],
                    l3: None,
                    l7: Vec::new(),
                    hostlist: Vec::new(),
                    hostlist_exclude: Vec::new(),
                    hostlist_domains: Vec::new(),
                    hostlist_exclude_domains: Vec::new(),
                    ipset: Vec::new(),
                    ipset_exclude: Vec::new(),
                },
                steps: vec![Nfqws2Step::Desync {
                    call: Nfqws2Call {
                        func: "multisplit".to_owned(),
                        args: Vec::new(),
                    },
                }],
            }],
        }),
        ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
    };
    let config =
        crate::zapret::compile(&spec, CompileTarget::Nfqws2Argv).expect("compile the z2 spec");
    let plan = plan(&config, 200).expect("a plan");
    assert_eq!(plan.target(), CompileTarget::Nfqws2Argv);
    assert_eq!(plan.engine_name(), "nfqws2");
    // `--qnum` precedes the strategy's own tokens — the `--qnum`-first contract.
    assert_eq!(
        plan.argv()[0].to_string_lossy(),
        "--qnum=200",
        "the queue flag is added in exactly one place"
    );
    assert!(
        plan.argv()
            .iter()
            .any(|token| token.to_string_lossy() == "--lua-desync=multisplit"),
        "the compiled program is the strategy's argv"
    );
    let dir = temp_dir("engine-z2");
    let bundle = write(&plan, &network(), &dir, &dir.join("exit")).expect("a bundle");
    assert_eq!(
        fs::read_to_string(&bundle.engine).expect("read the engine file"),
        "nfqws2"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rewriting_a_directory_with_a_windowless_strategy_removes_the_stale_rule() {
    // The bundle directory is keyed by port, not by strategy, so the same directory is written
    // again when the user switches strategy. The entrypoint installs `rule.nft` whether or not
    // the current strategy wants one, so a leftover rule would steer packets into a queue the
    // new engine never binds.
    let dir = temp_dir("stale-rule");
    let store = dir.join("store");
    let bundle_dir = dir.join("exit");
    fs::create_dir_all(&store).expect("the store");

    let with_window = argv_config(&["--filter-tcp=443"], window(&["443"], &[]), Vec::new());
    let bundle = write(
        &plan(&with_window, 200).expect("a plan"),
        &network(),
        &store,
        &bundle_dir,
    )
    .expect("a bundle");
    assert!(bundle.rule.is_some());
    assert!(bundle_dir.join(RULE_FILE).exists());

    let without = argv_config(&["--filter-tcp=443"], WindowSpec::default(), Vec::new());
    let bundle = write(
        &plan(&without, 200).expect("a plan"),
        &network(),
        &store,
        &bundle_dir,
    )
    .expect("a bundle");
    assert!(bundle.rule.is_none());
    assert!(
        !bundle_dir.join(RULE_FILE).exists(),
        "the previous strategy's rule is gone"
    );
    // And the rule's absence is what the entrypoint will see, so the exit is not steering.
    assert!(fs::read_to_string(bundle_dir.join(ARGV_FILE)).is_ok());
    let _ = fs::remove_dir_all(&dir);
}

/// The file is one token per line, so a line break is the one byte a token cannot hold — and an
/// empty token is the one shape that has no meaning.
#[test]
fn only_a_line_break_or_an_empty_token_is_refused() {
    let dir = temp_dir("line-break");
    let config = argv_config(
        &["--hostlist=list\ngeneral.txt"],
        window(&["443"], &[]),
        Vec::new(),
    );
    let exit_plan = plan(&config, 200).expect("a plan");
    let error = write(&exit_plan, &network(), &dir, &dir.join("exit")).expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::ZapretIncompatibleField);
    assert!(
        error
            .detail
            .unwrap_or_default()
            .contains("list\\ngeneral.txt")
    );
    assert!(!dir.join("exit").exists(), "nothing was written");
    let _ = fs::remove_dir_all(&dir);

    let dir = temp_dir("empty-token");
    let config = argv_config(&["--filter-tcp=443", ""], window(&["443"], &[]), Vec::new());
    let exit_plan = plan(&config, 200).expect("a plan");
    let error = write(&exit_plan, &network(), &dir, &dir.join("exit")).expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::ZapretIncompatibleField);
    assert!(!dir.join("exit").exists(), "nothing was written");
    let _ = fs::remove_dir_all(&dir);
}

/// Everything else reaches the file verbatim, which is what the entrypoint's line-oriented read
/// makes possible. The token with a space is the case that used to be refused — and refusing it
/// made two shipped zapret2 presets unrunnable, because ZapretGUI names its profiles in prose.
#[test]
fn a_token_holding_whitespace_quotes_or_a_glob_is_written_verbatim() {
    let dir = temp_dir("verbatim");
    let tokens = [
        "--name=vse-sayty-aypi",
        "--name=a label with spaces",
        "--hostlist=*.txt",
        "--lua-desync=hostfakesplit:host=a\"b'c",
        "--ipset=a$b`c`",
    ];
    let config = argv_config(&tokens, window(&["443"], &[]), Vec::new());
    let plan = plan(&config, 200).expect("a plan");
    let bundle = write(&plan, &network(), &dir, &dir.join("exit")).expect("a bundle");
    let written = fs::read_to_string(&bundle.argv).expect("read the command line");
    let lines = written.lines().collect::<Vec<_>>();
    // `--qnum` is added by the planner and leads, exactly as it does for every other bundle.
    let expected = std::iter::once("--qnum=200")
        .chain(tokens)
        .collect::<Vec<_>>();
    assert_eq!(lines, expected, "one token per line, byte for byte");
    // And the file is newline-terminated, so the entrypoint's `read` loop ends on a clean EOF
    // rather than on a partial line it would have to special-case.
    assert!(written.ends_with('\n'));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_asset_is_reported_rather_than_written_around() {
    // The same rule the host engine follows: the strategy says it needs those bytes, and running
    // it without them would produce an exit that is up and not doing what the user asked.
    let dir = temp_dir("missing-asset");
    let store = dir.join("store");
    fs::create_dir_all(&store).expect("the store");
    let config = argv_config(
        &["--hostlist=list-general.txt"],
        WindowSpec::default(),
        vec![asset("list-general.txt", b"1.2.3.4\n")],
    );
    let plan = plan(&config, 200).expect("a plan");
    let error = write(&plan, &network(), &store, &dir.join("exit")).expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::ZapretAssetMissing);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_pool_span_is_the_aux_block_and_has_no_base_of_its_own() {
    // The contract (ADR-0047): an exit publishes on an *auxiliary* port, not on a range of its
    // own. The base lives in `neko_domain::ports` now, so this module states only the span — and
    // it derives it from the block rather than repeating the number, which is what lets a
    // configured base (3055, say) move both the AUX listeners and the exits together.
    use neko_domain::ports;
    assert_eq!(HOST_PORT_SPAN, ports::AUX_SPAN);
    assert_eq!(HOST_PORT_SPAN + 1, ports::AUX_SLOTS);
    // The first AUX slot is one above the base, never the Primary's port.
    assert_eq!(
        ports::first_aux_port(ports::DEFAULT_BASE_PORT),
        ports::DEFAULT_BASE_PORT + 1
    );
    // The container's own listener stays far below the pool: it is inside the netns and must
    // never be mistaken for a port a client can dial.
    assert!(
        CONTAINER_SOCKS_PORT < ports::first_aux_port(ports::DEFAULT_BASE_PORT),
        "the container's own listener must sit below every AUX slot"
    );
    // A base at the top of the range still yields a block that does not wrap: the last derived
    // port of the largest usable base is `u16::MAX` itself, and it belongs to the third-level run
    // above the AUX run. See `neko_domain::ports::MAX_BASE_PORT`.
    assert!(ports::last_aux_port(ports::MAX_BASE_PORT) < u16::MAX);
    assert_eq!(ports::last_mega_port(ports::MAX_BASE_PORT), u16::MAX);
    // And an exit is still allocated strictly from the AUX run.
    assert!(ports::is_aux_port(
        ports::MAX_BASE_PORT,
        ports::last_aux_port(ports::MAX_BASE_PORT)
    ));
}

#[test]
fn the_container_name_is_the_prefix_and_the_published_port() {
    // The port in the name is what makes `exit down 2081` expressible at all, and the prefix is
    // what makes an exit recognisable in a `docker ps` a user ran themselves.
    assert_eq!(container_name(2081), "nekotui-zapret-exit-2081");
    assert!(container_name(2081).starts_with(NAME_PREFIX));
}

#[test]
fn the_singbox_document_resolves_over_tls_outside_the_capture_window() {
    // The measured decision from the verdict's §5: the carrier's resolver answers NXDOMAIN for
    // the names an exit exists to unblock, and `nfqws` does not handle DNS at all, so an exit
    // that inherited it could not reach the resource however well the desync worked.
    let document = ExitNetwork::default().singbox_document();
    let parsed: serde_json::Value =
        serde_json::from_str(&document).expect("the document is valid JSON");
    assert_eq!(parsed["dns"]["servers"][0]["type"], "tls");
    assert_eq!(parsed["dns"]["servers"][0]["server_port"], 853);
    assert_eq!(parsed["dns"]["final"], "resolver");
    assert_eq!(parsed["inbounds"][0]["listen_port"], CONTAINER_SOCKS_PORT);
    assert_eq!(parsed["inbounds"][0]["type"], "socks");
    assert_eq!(parsed["outbounds"][0]["domain_resolver"], "resolver");
    // The accounting source (`ADR-0208`): the container's own sing-box is the only process that
    // sees every byte, and the product reads the same Clash endpoints it reads for its own.
    assert_eq!(
        parsed["experimental"]["clash_api"]["external_controller"],
        format!("0.0.0.0:{CONTAINER_CONTROLLER_PORT}")
    );
    // The capture window is the set Flowseal's scripts filter on — 80/443/2053 and their
    // neighbours. A resolver on one of those would have its own lookup desynchronised, and the
    // lookup has to succeed before there is anything to desynchronise.
    const CAPTURE_WINDOW: [u16; 3] = [80, 443, 2053];
    let resolver_port = parsed["dns"]["servers"][0]["server_port"]
        .as_u64()
        .expect("a port");
    assert!(
        !CAPTURE_WINDOW.contains(&(resolver_port as u16)),
        "the resolver must not be inside the capture window"
    );
}

#[test]
fn a_custom_network_is_what_the_document_renders() {
    // The resolver is policy, not a constant: a network that blocks 853 needs another one, and
    // the caller that chose it must be the one that shows up in the file.
    let network = ExitNetwork {
        socks_port: 1081,
        resolver: "9.9.9.9".to_owned(),
        resolver_port: 8853,
    };
    let parsed: serde_json::Value =
        serde_json::from_str(&network.singbox_document()).expect("valid JSON");
    assert_eq!(parsed["dns"]["servers"][0]["server"], "9.9.9.9");
    assert_eq!(parsed["dns"]["servers"][0]["server_port"], 8853);
    assert_eq!(parsed["inbounds"][0]["listen_port"], 1081);
}

#[test]
fn writing_produces_the_container_document_beside_the_bundle() {
    let dir = temp_dir("singbox");
    let store = dir.join("store");
    let bundle_dir = dir.join("exit");
    fs::create_dir_all(&store).expect("the store");
    let config = argv_config(&["--filter-tcp=443"], WindowSpec::default(), Vec::new());
    let plan = plan(&config, 200).expect("a plan");
    let bundle = write(&plan, &network(), &store, &bundle_dir).expect("a bundle");
    let written = fs::read_to_string(&bundle.singbox).expect("read the document");
    assert_eq!(written, network().singbox_document());
    assert_eq!(bundle.singbox.file_name().unwrap(), SINGBOX_FILE);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn records_are_parsed_from_the_listing_and_unknown_rows_are_skipped() {
    let listing = "\
nekotui-zapret-exit-2081\t2081\tgeneral-alt9\t200\t1\ttransport\tnfqws\t49152\tUp 2 minutes
nekotui-zapret-exit-2082\t2082\tgeneral-alt11\t200\t0\tprobe\tnfqws2\t49153\tExited (1) 3 seconds ago
";
    let records = parse_records(listing);
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].name, "nekotui-zapret-exit-2081");
    assert_eq!(records[0].host_port, Some(2081));
    assert_eq!(records[0].strategy.as_deref(), Some("general-alt9"));
    // The engine is read beside the strategy, and it is what makes the pair an identity: two
    // containers may carry one strategy name (`ADR-0086`).
    assert_eq!(records[0].engine, Some(EngineFamily::Nfqws1));
    assert_eq!(records[1].engine, Some(EngineFamily::Nfqws2));
    assert_eq!(records[0].queue, Some(200));
    // The accounting API's host port, read from its own label rather than inferred from the
    // channel's — it is a different mapping and may be any free loopback port (`ADR-0208`).
    assert_eq!(records[0].controller_port, Some(49152));
    assert_eq!(records[1].controller_port, Some(49153));
    assert!(
        records[0].share_lan,
        "the `1` label means published on the LAN"
    );
    assert!(
        records[0].is_transport(),
        "a `transport` label is a channel a user can route through"
    );
    assert!(records[0].is_running());
    // `Exited (1)` is not `Up`, and the exit that is not up is not steering anything.
    assert!(!records[1].is_running());
    assert!(!records[1].share_lan, "`0` is loopback-only");
    // The role survives the round trip even for a container that is not up: a test's instrument
    // is a probe whether or not it happens to be running, and the list has to say so.
    assert!(
        records[1].role.is_probe(),
        "a `probe` label is a test's instrument"
    );
    assert!(!records[1].is_transport());
}

#[test]
fn a_container_without_the_labels_is_reported_without_them() {
    // A container this product did not start must not acquire a port or a strategy by being
    // parsed: `None` is the honest answer, and it is what keeps `exit down --all` from claiming
    // it.
    let records = parse_records("nekotui-zapret-exit-2081\t\t\t\t\t\t\t\tUp 1 second\n");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].host_port, None);
    assert_eq!(records[0].strategy, None);
    // Left `None` rather than assumed, which is the whole point: a container with no engine
    // label must not be *matched* as the one a caller had in mind.
    assert_eq!(records[0].engine, None);
    assert_eq!(records[0].queue, None);
    // No controller label is "not accounted", not a guessed port: an exit started by a build
    // before the API existed keeps running and is simply invisible to the graph.
    assert_eq!(records[0].controller_port, None);
    assert!(!records[0].share_lan, "no label is loopback-only");
    // A missing role reads as the channel, which is the conservative direction: an older
    // container is one a user started, not one a measurement started.
    assert!(records[0].is_transport(), "no role label is a channel");
    assert!(records[0].is_running());
}

#[test]
fn an_empty_or_blank_listing_yields_no_records() {
    assert!(parse_records("").is_empty());
    assert!(parse_records("\n \n").is_empty());
}

#[test]
fn reset_clears_a_previous_strategy_and_forgives_a_missing_directory() {
    // The bundle directory is keyed by port, so a strategy switch writes into the same place. A
    // missing directory must be success rather than an error: the first activation on a port has
    // nothing to clear, and reporting that as a failure would make the first `up` refuse.
    let dir = temp_dir("reset");
    let bundle_dir = dir.join("exit");
    assert!(
        reset(&bundle_dir).is_ok(),
        "nothing to clear is not an error"
    );
    let config = argv_config(&["--filter-tcp=443"], WindowSpec::default(), Vec::new());
    let store = dir.join("store");
    fs::create_dir_all(&store).expect("the store");
    let bundle = write(
        &plan(&config, 200).expect("a plan"),
        &network(),
        &store,
        &bundle_dir,
    )
    .expect("a bundle");
    assert!(bundle.argv.exists());
    reset(&bundle_dir).expect("clear");
    assert!(!bundle_dir.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_exits_resolver_is_an_address_so_it_never_needs_the_system_resolver() {
    // The exit resolves through a DoT server named by **address**, not by name, and that is what
    // makes the DNS subsystem's presence or absence irrelevant to it. A name here would have to be
    // resolved by the very resolver the exit is trying to reach, and an exit that inherited the
    // carrier's resolver would inherit the `NXDOMAIN` this whole track exists to get away from —
    // which is why `carrier::run` writes `--dns <spec.resolver>` verbatim rather than letting the
    // runtime choose.
    let network = ExitNetwork::default();
    assert!(
        network.resolver.parse::<std::net::IpAddr>().is_ok(),
        "the resolver must be an address, not a name: {}",
        network.resolver
    );
    // 853 is outside the capture window (80/443/…), so the resolver's own connection is never
    // desynchronised: the lookup has to work *before* anything can be desynchronised.
    assert_eq!(network.resolver_port, 853);
    // The document the container runs names the same server on the same port, so the field and the
    // document cannot drift apart.
    let document = network.singbox_document();
    assert!(
        document.contains(&format!("\"server\": \"{}\"", network.resolver)),
        "{document}"
    );
    assert!(
        document.contains(&format!("\"server_port\": {}", network.resolver_port)),
        "{document}"
    );
}

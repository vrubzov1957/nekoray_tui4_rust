// Tests extracted from `crates/neko-control/src/zapret.rs` (lines 3763-5106) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

/// A catalog row for the report tests. Only the fields the reports read are interesting, and a
/// fresh id per call is what makes "two rows, one name" expressible at all.
fn summary(name: &str) -> ZapretStrategySummary {
    ZapretStrategySummary {
        id: ZapretStrategyId::new(),
        group_id: GroupId::new(),
        name: name.to_owned(),
        tier: CapabilityTier::RawRequired,
        platforms: PlatformMask::ALL,
        active: false,
        engine: neko_domain::EngineFamily::Nfqws1,
        last_test: None,
        last_test_at_ms: None,
        last_test_degree: None,
        update_rev: 1,
    }
}

/// The default group is a name a user can predict, and it is not a reserved word anywhere else.
#[test]
fn the_default_group_is_stable() {
    assert_eq!(DEFAULT_GROUP, "zapret");
    assert_eq!(UNKNOWN_TAG, "user-supplied");
}

/// Every platform names a capture mechanism, and none of them offers a second switch. This is
/// the assertion that keeps a future "capture toggle" from being added without deleting this
/// test — which is the point of writing the answer down.
#[test]
fn capture_is_not_a_separate_switch_on_any_platform() {
    let report = capture_report(false);
    assert!(!report.separate_switch);
    assert!(!report.mechanism.is_empty());
    assert!(!report.owned_by.is_empty());
    assert!(!report.detail.is_empty());
    assert!(
        !report.active,
        "nothing is capturing when nothing is running"
    );
    assert!(capture_report(true).active);
}

/// The host engine is the one the compile target feeds — the pairing ADR-0027 decision 2
/// requires, restated here because this module is where a caller would otherwise guess.
#[test]
fn the_host_engine_is_the_compile_targets_engine() {
    assert_eq!(host_engine(), CompileTarget::host().engine());
}

/// A container exit is compiled for `nfqws` **whatever the host is** — the container is Linux.
///
/// The interesting half is the platform split: on Linux the two answers coincide, which is
/// exactly why the bug would be invisible on the machine most of this work was written on. Off
/// Linux they must not, because the host target there is a `zapretd` document or a `winws` argv,
/// and neither is something a Linux container can run.
#[test]
fn the_export_target_is_the_containers_not_the_hosts() {
    assert_eq!(exit_target(), CompileTarget::NfqwsArgv);
    assert_eq!(exit_target().engine(), RawEngineKind::Nfqws);
    #[cfg(target_os = "linux")]
    assert_eq!(
        exit_target(),
        CompileTarget::host(),
        "on Linux the container's target and the host's are the same answer"
    );
    #[cfg(not(target_os = "linux"))]
    assert_ne!(
        exit_target(),
        CompileTarget::host(),
        "the host compiles for its own engine here, which a Linux container cannot run"
    );
}

/// The exit's compile target follows the **strategy's** engine family, not the host (handbook
/// X2): a zapret2 strategy must reach the container as an `nfqws2` argv, and a zapret one as an
/// `nfqws` argv, in the same image.
#[test]
fn the_exit_target_follows_the_strategy_engine() {
    fn spec(engine: neko_domain::EngineFamily) -> neko_domain::ZapretStrategySpec {
        let program =
            (engine == neko_domain::EngineFamily::Nfqws2).then(|| neko_domain::Nfqws2Program {
                lua: Vec::new(),
                globals: Vec::new(),
                blobs: Vec::new(),
                profiles: Vec::new(),
            });
        neko_domain::ZapretStrategySpec {
            id: neko_domain::ZapretStrategyId::new(),
            name: "s".into(),
            description: None,
            window: neko_domain::WindowSpec::default(),
            profiles: Vec::new(),
            hostlists: Vec::new(),
            payloads: Vec::new(),
            provenance: neko_domain::StrategyProvenance::Manual,
            engine_compat: Vec::new(),
            engine,
            nfqws2: program,
            ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
        }
    }
    assert_eq!(
        exit_target_for(&spec(neko_domain::EngineFamily::Nfqws1)),
        CompileTarget::NfqwsArgv
    );
    assert_eq!(
        exit_target_for(&spec(neko_domain::EngineFamily::Nfqws2)),
        CompileTarget::Nfqws2Argv
    );
}

/// The exit's default queue is the engine's, because one number is rendered into the rule and
/// passed to `--qnum`; two defaults that happened to match would be a queue nothing feeds.
#[test]
fn the_exit_queue_is_the_engine_default() {
    assert_eq!(exit::QUEUE, 200);
    assert_eq!(exit::QUEUE, neko_runtime::zapret::engines::DEFAULT_QUEUE);
}

/// The placement says which path took the strategy, and only the legacy one is deprecated.
///
/// The distinction is load-bearing rather than cosmetic: the two placements need different
/// follow-ups, and ADR-0044 makes the host engine a path the project has stopped developing. A UI
/// that cannot tell them apart cannot warn the user that they are on the road being abandoned.
#[test]
fn only_the_host_engine_placement_is_deprecated() {
    let exit = ZapretEnablePlacement::Exit {
        container: exit::container_name(2081),
        endpoint: "127.0.0.1:2081".to_owned(),
        strategy: "general-alt9".to_owned(),
    };
    // The summary names the endpoint an application connects to — the published port — and
    // never the container's own, which is a number nothing outside the container can use.
    assert_eq!(exit.summary(), "exit at 127.0.0.1:2081");
    assert!(!exit.is_deprecated());

    let host = ZapretEnablePlacement::HostEngine {
        engine: RawEngineKind::Zapretd,
        reason: "no container runtime on this machine".to_owned(),
    };
    assert!(host.is_deprecated());
    // The legacy summary says so in words, because a user reading a status line is the only one
    // who can decide whether to move off it.
    assert!(host.summary().contains("deprecated"));
    assert!(host.summary().contains("zapretd"));
}

/// The exit's endpoint is the **published** port, not the container's own.
///
/// The two are different numbers by design (see `neko_runtime::zapret::exit`'s port table), and
/// this is the line a caller pastes into the runtime's server list. Printing the container's
/// internal port here would produce a connection refused that looks like a broken exit.
#[test]
fn the_exit_endpoint_is_the_published_port() {
    let exit = ZapretExit {
        strategy: summary("general-alt9"),
        host_port: 2081,
        share_lan: false,
        container: exit::container_name(2081),
        queue: exit::QUEUE,
        tokens: 87,
        dropped: Vec::new(),
        assets: 2,
        bundle: PathBuf::from("/state/exits/2081"),
        logs: String::new(),
    };
    assert_eq!(exit.endpoint(), "127.0.0.1:2081");
    assert_ne!(
        exit.host_port,
        exit::CONTAINER_SOCKS_PORT,
        "the published port must not be the container's own, or the two roles would collide"
    );
    assert_eq!(exit.container, "nekotui-zapret-exit-2081");
}

/// A status row computes the same endpoint as the exit it came from, and says nothing when it has
/// no port.
///
/// The two surfaces this pins are the CLI's `endpoint` line and the TUI's `m` window, which read
/// the string from different structs — [`ZapretExit`] while the exit is being started, and
/// [`ZapretExitRow`] when it is listed later. A `format!` duplicated between them would drift, and
/// the failure would be a user pasting a port into a client with no host.
#[test]
fn a_listed_row_names_the_same_endpoint_as_the_exit_it_came_from() {
    let row = |port: Option<u16>| ZapretExitRow {
        name: "nekotui-zapret-exit".to_owned(),
        host_port: port,
        strategy: Some("general-alt9".to_owned()),
        engine: Some(EngineFamily::Nfqws1),
        share_lan: false,
        running: true,
        probe: false,
        state: "Up 1 minute".to_owned(),
        lan_endpoint: None,
        lan_error: None,
    };
    assert_eq!(
        row(Some(2081)).endpoint().as_deref(),
        Some("127.0.0.1:2081")
    );
    assert_eq!(
        row(Some(
            neko_domain::ports::first_aux_port(neko_domain::ports::DEFAULT_BASE_PORT)
                + exit::HOST_PORT_SPAN
                - 1
        ))
        .endpoint()
        .as_deref(),
        Some("127.0.0.1:2094"),
        "the last port of the pool is the last one a slot can name"
    );
    assert_eq!(
        row(None).endpoint(),
        None,
        "a container with no published port has no endpoint — not the container's own 1080"
    );
}

/// A pinned slot names a port inside the exit range, and every port in the range has a slot.
///
/// Both halves matter and they fail differently. A slot that mapped outside the range would have
/// `shift+<n>` publish an exit onto a server AUX listener or onto the image's own port — the
/// collision the shared pool exists to prevent, arriving through the one door that takes a
/// number from a keystroke. A port with no slot would be one the user can only reach by letting
/// nekotui choose, which would make "pinned" mean "sometimes pinnable".
#[test]
fn every_exit_port_has_a_slot_and_no_slot_leaves_the_range() {
    let base = neko_domain::ports::DEFAULT_BASE_PORT;
    let first = neko_domain::ports::first_aux_port(base);
    let last = neko_domain::ports::last_aux_port(base);
    let last_slot = u8::try_from(exit::HOST_PORT_SPAN + 1).expect("the span fits in a slot");
    assert_eq!(
        exit_slot_port(base, 1),
        Some(first),
        "slot 1 is the first exit port"
    );
    assert_eq!(
        exit_slot_port(base, last_slot),
        Some(last),
        "the last slot is the last exit port"
    );
    assert_eq!(exit_slot_port(base, 0), None, "slots are 1-based");
    assert_eq!(
        exit_slot_port(base, last_slot + 1),
        None,
        "there is no slot past the range"
    );

    // Every slot in the range maps to a distinct port inside it, and the set of them is the range
    // itself — which is what makes the mapping a bijection rather than an injection.
    let mut ports = (1..=last_slot)
        .map(|slot| exit_slot_port(base, slot).expect("in range"))
        .collect::<Vec<_>>();
    ports.sort_unstable();
    ports.dedup();
    assert_eq!(ports.len(), usize::from(last_slot));
    assert_eq!(ports.first(), Some(&first));
    assert_eq!(ports.last(), Some(&last));
}

/// The configuration's environment variables are the ecosystem tier's own names.
///
/// Two spellings of the image name would be two machines that look like one: the script builds
/// `nekotui-zapret-exit:latest` and this tier has to start *that*, not a name it invented.
#[test]
fn the_exit_configuration_reads_the_ecosystem_variables() {
    // Not set in the test environment, so the measured defaults stand.
    assert_eq!(ZapretExitConfig::from_env().image, DEFAULT_EXIT_IMAGE);
    assert_eq!(
        ZapretExitConfig::default().network,
        ExitNetwork::default(),
        "the default configuration is the measured one"
    );
    assert_eq!(DEFAULT_EXIT_IMAGE, "nekotui-zapret-exit:latest");
}

/// A status with no runtime is not an error, and it carries the commands to fix it.
///
/// The distinction matters: a fresh machine has no runtime, and reporting that as a failure
/// would make `exit status` unusable exactly when a user needs it to find out what to install.
#[test]
fn a_status_without_a_runtime_is_ready_to_be_unready_and_says_what_to_run() {
    let status = ZapretExitStatus {
        runtime: None,
        daemon: false,
        image: DEFAULT_EXIT_IMAGE.to_owned(),
        image_present: false,
        exits: Vec::new(),
        guidance: Some(neko_runtime::zapret::CARRIER_GUIDANCE.to_owned()),
    };
    assert!(!status.ready());
    let guidance = status.guidance.as_ref().expect("guidance");
    assert!(guidance.contains("zapret-ctr-setup"));
    assert!(guidance.contains("nekotui zapret exit up"));
    assert!(status.advice().contains("zapret-ctr-doctor"));
}

/// A runtime with no image can start nothing, and `ready` has to say so.
///
/// The two halves fail with different fixes — start the daemon versus run the ecosystem setup —
/// so a `ready` that only checked the runtime would send a user down the wrong one.
#[test]
fn an_image_that_is_not_built_is_not_ready() {
    let status = ZapretExitStatus {
        runtime: Some("docker".to_owned()),
        daemon: true,
        image: DEFAULT_EXIT_IMAGE.to_owned(),
        image_present: false,
        exits: Vec::new(),
        guidance: None,
    };
    assert!(!status.ready());
    assert!(
        status.guidance.is_none(),
        "there is a runtime, so nothing to install"
    );
    assert!(status.advice().contains("zapret-ctr-setup"));
}

/// The four readiness states are distinguished, because they have four different fixes.
///
/// This is the message a user reads at the moment the product failed them, and the whole reason
/// it is a check rather than a sentence: "docker is not installed" and "docker is installed and
/// its daemon is stopped" are the same answer to a version check and opposite instructions.
#[test]
fn the_advice_names_the_state_the_machine_is_actually_in() {
    let status = |runtime: Option<&str>, daemon: bool, image_present: bool| ZapretExitStatus {
        runtime: runtime.map(str::to_owned),
        daemon,
        image: DEFAULT_EXIT_IMAGE.to_owned(),
        image_present,
        exits: Vec::new(),
        guidance: None,
    };

    let none = status(None, false, false);
    assert!(none.advice().contains("zapret-ctr-doctor"));

    let stopped = status(Some("docker"), false, false);
    assert!(stopped.advice().contains("docker daemon is not answering"));
    // …and it names a fix the user of an installed product can actually run. A stopped daemon is
    // one carrier command away (`colima start` on the platform that has a carrier to start,
    // ADR-0150), while the ecosystem's `just` recipe needs a repository the user does not have.
    assert!(stopped.advice().contains("colima start"));
    assert!(!stopped.advice().contains("just "));

    let unbuilt = status(Some("docker"), true, false);
    assert!(unbuilt.advice().contains("is not built"));
    assert!(unbuilt.advice().contains(DEFAULT_EXIT_IMAGE));

    let ready = status(Some("docker"), true, true);
    assert!(ready.ready());
    assert!(ready.advice().contains("nekotui zapret exit up"));

    // No two states share a message: collapsing any pair would send a user to the wrong fix.
    let all = [&none, &stopped, &unbuilt, &ready];
    for (index, left) in all.iter().enumerate() {
        for right in all.iter().skip(index + 1) {
            assert_ne!(left.advice(), right.advice());
        }
    }
}

/// The container hint names the product's own command, not the legacy engine.
///
/// It is appended to the message a user sees when the host engine is missing, so a hint that
/// mentioned `zapretd` would undo the point of appending it.
#[test]
fn the_container_hint_points_at_the_exit_and_not_the_host_engine() {
    let hint = container_tier_hint();
    assert!(hint.contains("nekotui zapret exit status"));
    assert!(!hint.contains("zapretd"));
    assert!(!hint.contains("zapret-dev-setup"));
}

/// A missing host engine is reported with the container's failure beside it, not instead of it.
///
/// Before the container track this message was the whole story, and a user on a machine whose
/// exit image was already built was told to fetch `zapretd`. Now the error is only reachable when
/// **both** placements failed, and the test pins that both halves survive the composition — the
/// container's because its fix is the one worth doing, the host engine's because "the deprecated
/// path could not run it either" is a fact about the machine.
#[test]
fn a_double_failure_reports_both_placements() {
    let host = PublicError::new(
        ErrorCode::ZapretEngineUnavailable,
        "the zapretd raw-tier engine is unavailable",
    )
    .detail("the macOS `zapretd` engine is retired (ADR-0044); nothing fetched it for /x");
    let exit = PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "no container runtime on this machine",
    )
    .detail("`just zapret-ctr-doctor` says what to install");

    let out = explain_deprecated_fallback(host, &exit);

    // The terminal failure stays the message, so the error's code still means what the rest of
    // the tree reads it as: there is no engine available on this machine.
    assert_eq!(out.code, ErrorCode::ZapretEngineUnavailable);
    assert_eq!(out.message, "the zapretd raw-tier engine is unavailable");
    // A one-line contract: the TUI footer is one clipped row, and a longer message is cut.
    assert!(
        out.message.chars().count() <= 80,
        "message is {} chars",
        out.message.chars().count()
    );

    let detail = out.detail.expect("both halves are kept");
    assert!(detail.contains("no container runtime on this machine"));
    assert!(detail.contains("`just zapret-ctr-doctor` says what to install"));
    assert!(detail.contains("the macOS `zapretd` engine is retired (ADR-0044)"));
    assert!(detail.contains("nekotui zapret exit status"));
}

/// Every arm of `advice` fits the one clipped footer row the TUI gives it.
#[test]
fn every_advice_line_fits_the_footer() {
    let status = |runtime: Option<&str>, daemon: bool, image_present: bool| ZapretExitStatus {
        runtime: runtime.map(str::to_owned),
        daemon,
        image: DEFAULT_EXIT_IMAGE.to_owned(),
        image_present,
        exits: Vec::new(),
        guidance: None,
    };
    for state in [
        status(None, false, false),
        status(Some("docker"), false, false),
        status(Some("docker"), true, false),
        status(Some("docker"), true, true),
    ] {
        let advice = state.advice();
        assert!(
            advice.chars().count() <= 80,
            "{advice:?} is {} chars and would be clipped",
            advice.chars().count()
        );
    }
}

/// A row keeps the runtime's own vocabulary and adds only what it knows.
#[test]
fn a_row_carries_the_runtime_state_and_its_own_running_flag() {
    let records = exit::parse_records(
        "nekotui-zapret-exit-2081\t2081\tgeneral-alt9\t200\t0\ttransport\tnfqws\t49001\tExited (1) 3 \
             seconds ago\n",
    );
    let row = ZapretExitRow::from_record(&records[0]);
    assert_eq!(row.name, "nekotui-zapret-exit-2081");
    assert_eq!(row.host_port, Some(2081));
    assert_eq!(row.strategy.as_deref(), Some("general-alt9"));
    assert_eq!(row.engine, Some(EngineFamily::Nfqws1));
    assert!(!row.share_lan);
    assert!(!row.running);
    assert_eq!(row.state, "Exited (1) 3 seconds ago");
}

/// The role reaches the row, and it is the difference between a channel and an instrument.
///
/// The row is what the TUI's `C` column, its green paint and its header colour all read, so this
/// is the point where "a measurement started this" has to survive: `probe` is the only field that
/// distinguishes a test's transient exit from a connection the user established, and the two are
/// identical in every other one.
#[test]
fn a_probe_exit_is_not_a_connected_channel_and_a_transport_exit_is() {
    let records = exit::parse_records(
        "nekotui-zapret-exit-2081\t2081\tgeneral-alt9\t200\t0\tprobe\tnfqws\t49001\tUp 3 seconds\n\
             nekotui-zapret-exit-2082\t2082\tgeneral-alt11\t200\t0\ttransport\tnfqws\t49002\tUp 4 minutes\n\
             nekotui-zapret-exit-2083\t2083\tgeneral-alt12\t200\t0\ttransport\tnfqws\t49003\tExited (0)\n",
    );
    let probe = ZapretExitRow::from_record(&records[0]);
    assert!(probe.probe);
    assert!(!probe.is_transport());
    assert!(
        !probe.is_connected_channel(),
        "a running probe is not a channel a user can route through"
    );
    assert!(ZapretExitRow::from_record(&records[1]).is_connected_channel());
    assert!(
        !ZapretExitRow::from_record(&records[2]).is_connected_channel(),
        "a channel that is not running is not connected"
    );
}

/// Asset search directories follow the Flowseal release layout.
#[test]
fn asset_search_dirs_cover_the_release_layout() {
    let dirs = asset_search_dirs(Some(Path::new("/opt/flowseal/general (ALT).bat")), &[]);
    assert_eq!(
        dirs,
        vec![
            PathBuf::from("/opt/flowseal"),
            PathBuf::from("/opt/flowseal/lists"),
            PathBuf::from("/opt/flowseal/bin"),
        ]
    );
    assert!(asset_search_dirs(None, &[]).is_empty());
}

/// A caller-supplied asset directory is appended, never prepended: the copy that shipped beside
/// the script wins, and the extra directory only fills what the neighbourhood lacks.
#[test]
fn extra_asset_dirs_are_appended_not_prepended() {
    let extra = vec![PathBuf::from("/srv/assets")];
    let dirs = asset_search_dirs(Some(Path::new("/opt/flowseal/general.bat")), &extra);
    assert_eq!(dirs.len(), 4);
    assert_eq!(dirs[0], PathBuf::from("/opt/flowseal"));
    assert_eq!(dirs[3], PathBuf::from("/srv/assets"));
    // A pasted `.bat` has no neighbourhood, so the extra directory is all it gets — which is the
    // whole point of the flag for §15.2's paste path.
    assert_eq!(asset_search_dirs(None, &extra), extra);
}

/// A directory with no strategy file is an error, not an empty success: "0 imported, 0 failed"
/// reads like the import worked.
#[test]
fn a_directory_without_strategies_is_refused() {
    let dir = std::env::temp_dir().join(format!("nekotui-empty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the probe directory");
    let error = strategy_files_in(&dir).expect_err("an empty directory is not a batch");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    let _ = std::fs::remove_dir(&dir);
}

/// Both z1 formats are picked up in one pass, and a file that is neither is ignored rather than
/// imported as an empty strategy.
#[test]
fn a_directory_yields_both_bat_and_profile_files() {
    let dir = std::env::temp_dir().join(format!("nekotui-mixed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create the probe directory");
    for name in ["a.bat", "b.txt", "c.BAT", "notes.md", "d.TXT"] {
        std::fs::write(dir.join(name), "--wf-tcp=443\n").expect("write the probe file");
    }
    let found = strategy_files_in(&dir).expect("two formats are found");
    let names: Vec<String> = found
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["a.bat", "b.txt", "c.BAT", "d.TXT"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pasted `.bat` with no path is still classified, and gets no search path — so its missing
/// assets are reported rather than silently dropped.
#[test]
fn a_pasted_bat_has_no_search_path() {
    let request = ZapretImportRequest::from_text(
        "pasted.bat",
        "winws.exe --wf-tcp=80,443 --dpi-desync=fake".to_owned(),
    );
    assert!(request.path.is_none());
    assert!(asset_search_dirs(request.path.as_deref(), &[]).is_empty());
    assert_eq!(
        detect_source(&request.text, request.path.as_deref()),
        Some(ZapretSource::Bat)
    );
    assert_eq!(request.tag(), UNKNOWN_TAG);
}

/// A `.bat` with a path is classified by its extension even when its body looks like nothing.
#[test]
fn a_named_bat_is_classified_by_its_extension() {
    let request =
        ZapretImportRequest::from_path(Path::new("/tmp/general (ALT).bat"), "@echo off".to_owned());
    assert_eq!(request.source_file, "general (ALT).bat");
    assert_eq!(
        detect_source(&request.text, request.path.as_deref()),
        Some(ZapretSource::Bat)
    );
    assert!(matches!(
        provenance_of(&request),
        StrategyProvenance::BatConvert { .. }
    ));
}

/// A `zapret://` link is recorded as `Imported`, not as a `.bat` conversion.
#[test]
fn a_uri_is_recorded_as_imported() {
    let request = ZapretImportRequest::from_text("clipboard", "zapret://v1/AAAA".to_owned());
    assert!(matches!(
        provenance_of(&request),
        StrategyProvenance::Imported
    ));
}

/// The catalog's own arithmetic, so a report cannot disagree with what it prints.
#[test]
fn the_catalog_counts_what_it_holds() {
    let empty = ZapretCatalog::default();
    assert!(empty.is_empty());
    assert_eq!(empty.strategy_count(), 0);
    assert!(empty.duplicated_names().is_empty());
    let catalog = ZapretCatalog {
        groups: vec![
            ZapretGroup {
                id: GroupId::new(),
                name: "zapret".to_owned(),
                strategies: vec![summary("general"), summary("general (ALT)")],
            },
            ZapretGroup {
                id: GroupId::new(),
                name: "extra".to_owned(),
                strategies: vec![summary("alt")],
            },
        ],
    };
    assert!(!catalog.is_empty());
    assert_eq!(catalog.strategy_count(), 3);
    assert_eq!(catalog.strategies().len(), 3);
    assert!(catalog.duplicated_names().is_empty());
}

/// A duplicated name is reported once, in first-appearance order, and the scope is the whole
/// catalog — which is the scope `resolve` searches.
#[test]
fn a_name_held_twice_is_reported_once_across_the_whole_catalog() {
    let catalog = ZapretCatalog {
        groups: vec![
            ZapretGroup {
                id: GroupId::new(),
                name: "zapret".to_owned(),
                // The shape a pre-idempotence import left behind: the corpus twice over.
                strategies: vec![
                    summary("general"),
                    summary("general-alt9"),
                    summary("general"),
                    summary("general-alt9"),
                    summary("general"),
                ],
            },
            ZapretGroup {
                id: GroupId::new(),
                name: "mine".to_owned(),
                // A *different* group holding one of the same names is ambiguous too, because
                // `resolve` does not know about groups.
                strategies: vec![summary("general"), summary("only-here")],
            },
        ],
    };
    assert_eq!(catalog.duplicated_names(), ["general", "general-alt9"]);
}

/// ADR-0086: the same name on two engines is the design — the badge and the engine-qualified
/// selector tell them apart — while the same engine holding one name twice is still the
/// unselectable state `duplicated_names` exists to report.
#[test]
fn the_same_name_on_two_engines_is_not_a_duplicate_but_twice_in_one_engine_is() {
    let mut twin = summary("general ALT11 [flowseal]");
    twin.engine = neko_domain::EngineFamily::Nfqws2;
    let catalog = ZapretCatalog {
        groups: vec![ZapretGroup {
            id: GroupId::new(),
            name: "zapret".to_owned(),
            strategies: vec![summary("general ALT11 [flowseal]"), twin],
        }],
    };
    assert!(
        catalog.duplicated_names().is_empty(),
        "one row per engine is not a duplicate: {:?}",
        catalog.duplicated_names()
    );

    let mut grouped = catalog;
    grouped.groups[0]
        .strategies
        .push(summary("general ALT11 [flowseal]"));
    assert_eq!(grouped.duplicated_names(), ["general ALT11 [flowseal]"]);
}

/// `ADR-0088`: a target that names a strategy also names its engine, because the two engines
/// share strategy names by design (`ADR-0086`). A name-only match selected *both* engines'
/// containers, which is how a probe of the `z1` row stopped the `z2` channel beside it.
#[test]
fn a_strategy_target_selects_one_engine_and_an_unlabelled_container_never_matches() {
    let record = |engine: Option<EngineFamily>, port: u16| exit::ExitRecord {
        name: format!("nekotui-zapret-exit-{port}"),
        host_port: Some(port),
        strategy: Some("general ALT11 [flowseal]".to_owned()),
        engine,
        queue: Some(200),
        controller_port: None,
        share_lan: false,
        state: "Up 1 minute".to_owned(),
        role: exit::ZapretExitRole::Transport,
    };
    let z1 = record(Some(EngineFamily::Nfqws1), 2081);
    let z2 = record(Some(EngineFamily::Nfqws2), 2082);
    let target = ZapretExitTarget::Strategy {
        name: "general ALT11 [flowseal]".to_owned(),
        engine: EngineFamily::Nfqws1,
    };
    assert!(exit_matches(&z1, &target));
    assert!(
        !exit_matches(&z2, &target),
        "the other engine's container is not the one this target names"
    );
    // A container started before the label existed has an unknown engine, and unknown is not a
    // licence to guess: the `z2` exit would otherwise be selected by a `z1` target.
    let legacy = record(None, 2083);
    assert!(!exit_matches(&legacy, &target));
    // The port arm still names exactly one container, and `All` still names every one.
    assert!(exit_matches(&z2, &ZapretExitTarget::Port { port: 2082 }));
    assert!(!exit_matches(&z2, &ZapretExitTarget::Port { port: 2081 }));
    assert!(exit_matches(&z1, &ZapretExitTarget::All));
    assert!(exit_matches(&legacy, &ZapretExitTarget::All));
}

/// `ADR-0160`: a measurement's instrument and a user's channel are two objects even when they
/// run the same strategy on the same kind of port, so the three target names must not be
/// synonyms. `Port` is the physical slot and matches either role; `Probe` is the sweep's
/// instrument and matches only a probe; `Strategy` is the user's channel and matches only a
/// channel. Without the last distinction a `+` toggle stopped a probe the user never started.
#[test]
fn a_probe_target_and_a_strategy_target_name_different_objects() {
    let record = |role: exit::ZapretExitRole, port: u16| exit::ExitRecord {
        name: format!("nekotui-zapret-exit-{port}"),
        host_port: Some(port),
        strategy: Some("general".to_owned()),
        engine: Some(EngineFamily::Nfqws1),
        queue: Some(200),
        controller_port: None,
        share_lan: false,
        state: "Up 1 minute".to_owned(),
        role,
    };
    let probe = record(exit::ZapretExitRole::Probe, 2081);
    let channel = record(exit::ZapretExitRole::Transport, 2081);
    let strategy = ZapretExitTarget::Strategy {
        name: "general".to_owned(),
        engine: EngineFamily::Nfqws1,
    };
    assert!(exit_matches(
        &probe,
        &ZapretExitTarget::Probe { port: 2081 }
    ));
    assert!(!exit_matches(
        &channel,
        &ZapretExitTarget::Probe { port: 2081 }
    ));
    assert!(exit_matches(&channel, &strategy));
    assert!(
        !exit_matches(&probe, &strategy),
        "a `+` toggle must not stop the sweep's instrument"
    );
    assert!(
        exit_matches(&probe, &ZapretExitTarget::Port { port: 2081 })
            && exit_matches(&channel, &ZapretExitTarget::Port { port: 2081 }),
        "the port target is the physical slot and names either role"
    );
}

/// `ADR-0208`: the accounting reader takes only what it can actually read — a running channel
/// with a controller label. A probe is a measurement's instrument, not a user's channel; a
/// container started before the label existed has no API to ask; and a stopped container has no
/// bytes to count.
#[test]
fn only_running_channels_with_a_controller_are_measurable() {
    let record = |port: u16, state: &str, role: exit::ZapretExitRole, controller: Option<u16>| {
        exit::ExitRecord {
            name: format!("nekotui-zapret-exit-{port}"),
            host_port: Some(port),
            strategy: Some("general".to_owned()),
            engine: Some(EngineFamily::Nfqws1),
            queue: Some(200),
            controller_port: controller,
            share_lan: false,
            state: state.to_owned(),
            role,
        }
    };
    let records = vec![
        record(
            2081,
            "Up 1 minute",
            exit::ZapretExitRole::Transport,
            Some(49152),
        ),
        record(
            2082,
            "Up 1 minute",
            exit::ZapretExitRole::Probe,
            Some(49153),
        ),
        record(2083, "Up 1 minute", exit::ZapretExitRole::Transport, None),
        record(
            2084,
            "Exited (0) 1 second ago",
            exit::ZapretExitRole::Transport,
            Some(49154),
        ),
    ];
    let measurable = measurable_exits(records);
    assert_eq!(measurable.len(), 1);
    assert_eq!(measurable[0].host_port, 2081);
    assert_eq!(measurable[0].controller_port, 49152);
    assert_eq!(measurable[0].name, "nekotui-zapret-exit-2081");
}

/// An automatic start reuses a port only when the strategy, the engine **and** the role agree.
/// Strategy alone was enough before the sweep collision: a `+` on a strategy being measured
/// reused the probe's slot, removed the probe by the slot-derived name, and the sweep's
/// teardown then removed the channel that had taken the slot back.
#[test]
fn an_automatic_start_reuses_a_slot_only_for_the_same_strategy_engine_and_role() {
    let record = |port: u16, role: exit::ZapretExitRole| exit::ExitRecord {
        name: format!("nekotui-zapret-exit-{port}"),
        host_port: Some(port),
        strategy: Some("general ALT11 [flowseal]".to_owned()),
        engine: Some(EngineFamily::Nfqws1),
        queue: Some(200),
        controller_port: None,
        share_lan: false,
        state: "Up 1 minute".to_owned(),
        role,
    };
    let existing = vec![
        record(2081, exit::ZapretExitRole::Transport),
        record(2082, exit::ZapretExitRole::Probe),
    ];
    let strategy = summary("general ALT11 [flowseal]");
    assert_eq!(
        reusable_exit_port(&existing, &strategy, exit::ZapretExitRole::Transport),
        Some(2081)
    );
    assert_eq!(
        reusable_exit_port(&existing, &strategy, exit::ZapretExitRole::Probe),
        Some(2082),
        "the sweep reuses its own instrument's slot"
    );
    let mut other_engine = strategy.clone();
    other_engine.engine = EngineFamily::Nfqws2;
    assert_eq!(
        reusable_exit_port(&existing, &other_engine, exit::ZapretExitRole::Transport),
        None,
        "the same name on the other engine is a different container (ADR-0086)"
    );
    assert_eq!(
        reusable_exit_port(
            &existing,
            &summary("another strategy"),
            exit::ZapretExitRole::Transport
        ),
        None
    );
}

/// A **pinned** slot held by a running probe is refused before anything is removed; an exited
/// probe or a channel on the same slot is not, because the ordinary re-point removes a dead
/// container and a channel is the user's own object to replace.
#[test]
fn only_a_running_probe_refuses_a_pinned_slot() {
    let record = |role: exit::ZapretExitRole, state: &str| exit::ExitRecord {
        name: "nekotui-zapret-exit-2081".to_owned(),
        host_port: Some(2081),
        strategy: Some("general".to_owned()),
        engine: Some(EngineFamily::Nfqws1),
        queue: Some(200),
        controller_port: None,
        share_lan: false,
        state: state.to_owned(),
        role,
    };
    assert!(
        pinned_probe_conflict(
            &[record(exit::ZapretExitRole::Transport, "Up 1 minute")],
            2081
        )
        .is_none()
    );
    assert!(
        pinned_probe_conflict(
            &[record(
                exit::ZapretExitRole::Probe,
                "Exited (0) 2 seconds ago"
            )],
            2081
        )
        .is_none(),
        "a stale instrument is removed by the ordinary path"
    );
    let refusal =
        pinned_probe_conflict(&[record(exit::ZapretExitRole::Probe, "Up 4 seconds")], 2081)
            .expect("a running probe holds the slot");
    assert_eq!(refusal.code, ErrorCode::Conflict);
    assert!(refusal.message.contains("2081"), "{}", refusal.message);
    assert!(
        refusal.message.contains("general"),
        "the refusal names the measurement: {}",
        refusal.message
    );
    let detail = refusal.detail.as_deref().unwrap_or_default();
    assert!(
        detail.contains("`+`") && detail.contains("`shift+<n>`"),
        "the refusal has to answer the user's question with the keys that work: {detail}"
    );
    assert!(
        detail.contains("at its top"),
        "the refusal explains why ordinary slots are still free: {detail}"
    );
    assert!(
        pinned_probe_conflict(&[record(exit::ZapretExitRole::Probe, "Up 4 seconds")], 2082)
            .is_none(),
        "another slot is not the probe's"
    );
}

/// The fallback's scope, spelled as one list: a failure the container placement is responsible
/// for may try the deprecated host path; a refused call may not. The negative half is the
/// regression: falling back on a `Conflict` would answer a probe-held slot with a host engine,
/// and on Linux it would start `nfqws` over the user's own tier.
#[test]
fn only_a_placement_failure_is_a_case_for_the_deprecated_host_engine() {
    for code in [
        ErrorCode::UnsupportedEnvironment,
        ErrorCode::ExternalProcessFailed,
        ErrorCode::Timeout,
        ErrorCode::NotFound,
        ErrorCode::ZapretCapabilityUnsupported,
        ErrorCode::ZapretIncompatibleField,
        ErrorCode::ZapretLuaUnknownFunction,
        ErrorCode::ZapretAssetMissing,
    ] {
        assert!(
            host_fallback_applicable(code),
            "{code:?}: the container tier could not serve"
        );
    }
    for code in [
        ErrorCode::Conflict,
        ErrorCode::PortBusy,
        ErrorCode::InvalidArgument,
        ErrorCode::Cancelled,
        ErrorCode::IoError,
        ErrorCode::DatabaseError,
        ErrorCode::Internal,
    ] {
        assert!(
            !host_fallback_applicable(code),
            "{code:?}: the call's answer is not a reason to try another placement"
        );
    }
}

/// The engine half of a selector: only a prefix that *is* an engine qualifies the rest, so a
/// name containing a colon stays a literal match.
#[test]
fn an_engine_qualified_selector_splits_only_on_an_engine_prefix() {
    use neko_domain::EngineFamily::{Nfqws1, Nfqws2};
    assert_eq!(
        engine_selector("2:general ALT11 [flowseal]"),
        Some((Nfqws2, "general ALT11 [flowseal]"))
    );
    assert_eq!(engine_selector("1:general"), Some((Nfqws1, "general")));
    assert_eq!(engine_selector("nfqws2:general"), Some((Nfqws2, "general")));
    assert_eq!(engine_selector("z1:general"), Some((Nfqws1, "general")));
    assert_eq!(
        engine_selector("general (ALT): x"),
        None,
        "a colon inside a name does not make it an engine prefix"
    );
    assert_eq!(engine_selector("2:"), None);
    assert_eq!(engine_selector("2:  "), None);
}

/// A batch reports added and replaced separately, because the two read completely differently:
/// `22 added` against a catalog that already held the corpus is a doubling.
#[test]
fn a_batch_separates_what_it_added_from_what_it_replaced() {
    let outcome = |name: &str, replaced: bool| ZapretImportOutcome {
        id: ZapretStrategyId::new(),
        group_id: GroupId::new(),
        group_name: "zapret".to_owned(),
        group_created: false,
        replaced,
        source_file: format!("{name}.bat"),
        name: name.to_owned(),
        tier: CapabilityTier::RawRequired,
        platforms: PlatformMask::MACOS_DIVERT,
        assets: Vec::new(),
        warnings: Vec::new(),
    };
    let batch = ZapretBatchOutcome {
        group_id: GroupId::new(),
        group_name: "zapret".to_owned(),
        group_created: false,
        imported: vec![
            outcome("general", false),
            outcome("general-alt", true),
            outcome("general-alt2", true),
        ],
        failed: Vec::new(),
        skipped: Vec::new(),
    };
    assert_eq!(batch.total(), 3);
    assert_eq!(batch.added(), 1);
    assert_eq!(batch.replaced(), 2);
}

/// Arming is refused, in the user's own words, whenever the container tier cannot serve.
///
/// This is the "verify the container-router subsystem is available" half of the `z`-on gesture,
/// and the assertion that matters is not *that* it refuses but **what it says**: the message has
/// to be the same one-line advice the CLI prints and the TUI shows as a modal heading, because
/// arming is the moment a user learns their placement is missing and three spellings of "what do
/// I do now" is how they end up doing the wrong one.
#[test]
fn arming_refuses_with_the_advice_when_the_container_tier_cannot_serve() {
    let status = |runtime: Option<&str>,
                  daemon: bool,
                  image_present: bool,
                  guidance: Option<&str>| ZapretExitStatus {
        runtime: runtime.map(str::to_owned),
        daemon,
        image: DEFAULT_EXIT_IMAGE.to_owned(),
        image_present,
        exits: Vec::new(),
        guidance: guidance.map(str::to_owned),
    };

    // The three refusable states, each with a *different* fix — which is the reason `advice`
    // distinguishes them rather than collapsing them into "unavailable".
    for state in [
        status(None, false, false, Some("install a container runtime")),
        status(Some("docker"), false, false, None),
        status(Some("docker"), true, false, None),
    ] {
        assert!(!state.ready(), "{} is not ready", state.advice());
        let error = arm_refusal(&state);
        assert_eq!(error.code, ErrorCode::UnsupportedEnvironment);
        assert_eq!(
            error.message,
            state.advice(),
            "the refusal must be the advice, verbatim"
        );
        assert!(
            error.detail.is_some_and(|detail| !detail.is_empty()),
            "every refusal explains itself in the detail"
        );
    }

    // The guidance block is passed through when the machine has one — it is the list of commands
    // a fresh install needs, and paraphrasing it would lose the commands.
    let guided = status(
        None,
        false,
        false,
        Some("install docker, then `just zapret-ctr-setup`"),
    );
    assert_eq!(
        arm_refusal(&guided).detail.as_deref(),
        Some("install docker, then `just zapret-ctr-setup`")
    );
    // Without one there is still something to say, and it names the two commands that answer the
    // question: the status report and the *strategy* path, which is the only way to the
    // deprecated engine — arming never reaches it.
    let bare = arm_refusal(&status(Some("docker"), false, false, None));
    let detail = bare.detail.expect("the fallback detail");
    assert!(detail.contains("`nekotui zapret exit status`"), "{detail}");
    assert!(detail.contains("choosing a strategy"), "{detail}");
}

/// An arm records that the tier is on, and nothing about *which* strategy.
///
/// Every field here is a decision, and the two that would be easy to get wrong are the pair
/// `active_strategy_id`/`last_strategy_id`: the first must be cleared, because an arm starts no
/// exit and a catalog painting a running row for it would be the claim ADR-0037 forbids; the
/// second must be **kept**, because arming is not a choice and forgetting the user's strategy on
/// a keystroke that only turned the tier on is a `disable`'s job done by the wrong operation.
#[test]
fn an_arm_records_no_strategy_and_keeps_the_remembered_one() {
    let remembered = ZapretStrategyId::new();
    let previous = ZapretEngineSnapshot {
        active_strategy_id: Some(ZapretStrategyId::new()),
        engine: Some(RawEngineKind::Zapretd),
        generation: 4,
        pid: Some(4242),
        status: ZapretEngineStatus::Running,
        last_error: Some("the daemon is up but its datapath is not active".to_owned()),
        updated_at_ms: 1,
        last_strategy_id: Some(remembered),
    };

    let snapshot = armed_snapshot(&previous, 9_000);

    assert_eq!(snapshot.status, ZapretEngineStatus::Armed);
    assert_ne!(
        snapshot.status,
        ZapretEngineStatus::Running,
        "an arm steers nothing, and `Running` is a claim about packets"
    );
    assert_eq!(snapshot.active_strategy_id, None);
    assert_eq!(snapshot.engine, None);
    assert_eq!(snapshot.pid, None);
    assert_eq!(
        snapshot.last_error, None,
        "the transition succeeded, so the previous failure is not the current state"
    );
    assert_eq!(
        snapshot.generation, 5,
        "a new transition is a new generation"
    );
    assert_eq!(snapshot.updated_at_ms, 9_000);
    assert_eq!(snapshot.last_strategy_id, Some(remembered));

    // A machine that never chose a strategy stays that way: an arm must not invent a memory.
    let fresh = armed_snapshot(&ZapretEngineSnapshot::default(), 1);
    assert_eq!(fresh.last_strategy_id, None);
    assert_eq!(fresh.status, ZapretEngineStatus::Armed);
}

/// A connection as the runtime reports it once it is bound.
fn applied(server: ServerId, port: u16) -> neko_domain::AppliedConnection {
    neko_domain::AppliedConnection {
        server_id: server,
        socks_addr: format!("127.0.0.1:{port}").parse().expect("literal addr"),
        primary: false,
        share_lan: false,
    }
}

/// A connection as it is planned, before the coordinator has bound it.
fn planned(server: ServerId, port: u16) -> neko_domain::RuntimeConnection {
    neko_domain::RuntimeConnection {
        group_id: GroupId::new(),
        server_id: server,
        profile_id: neko_domain::ProfileId::new(),
        socks_port: Some(port),
        primary: false,
        share_lan: false,
        parent_port: None,
    }
}

/// The port the runtime has **bound** has an owner, and it is the server serving it. This is the
/// case `shift+<n>` hit: the slot was the runtime's own listener, not a foreign process.
#[test]
fn an_applied_connection_owns_its_port() {
    let server = ServerId::new();
    let mut snapshot = RuntimeSnapshot::default();
    snapshot.applied.connections.push(applied(server, 2083));

    assert_eq!(snapshot_port_holder(&snapshot, 2083), Some(server));
    assert_eq!(
        snapshot_port_holder(&snapshot, 2084),
        None,
        "a slot nobody holds is not held by the neighbour of one that is"
    );
}

/// A port the runtime has **planned** is already taken: the gap between `desired` and `applied` is
/// exactly the window in which a second writer would otherwise be told the port is free.
#[test]
fn a_planned_connection_owns_its_port_before_it_is_bound() {
    let server = ServerId::new();
    let mut snapshot = RuntimeSnapshot::default();
    snapshot.desired = Some(neko_domain::DesiredRuntime {
        generation: 1,
        profile_id: neko_domain::ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: vec![planned(server, 2085)],
        chain: None,
    });

    assert_eq!(snapshot_port_holder(&snapshot, 2085), Some(server));
}

/// When both sides name the same port — a re-point in flight — the **applied** connection answers,
/// because a port that is already bound has an owner even while a newer plan is on its way.
#[test]
fn the_bound_connection_answers_for_a_port_both_sides_name() {
    let bound = ServerId::new();
    let upcoming = ServerId::new();
    let mut snapshot = RuntimeSnapshot::default();
    snapshot.applied.connections.push(applied(bound, 2081));
    snapshot.desired = Some(neko_domain::DesiredRuntime {
        generation: 2,
        profile_id: neko_domain::ProfileId::new(),
        socks_enabled: true,
        tun_enabled: false,
        tun_aux_port: None,
        connections: vec![planned(upcoming, 2081)],
        chain: None,
    });

    assert_eq!(snapshot_port_holder(&snapshot, 2081), Some(bound));
}

/// An empty snapshot holds nothing — and `None` means "no connection", not "free", which is the
/// distinction the caller must not collapse (a foreign process answers `None` here too).
#[test]
fn an_empty_snapshot_holds_no_port() {
    let snapshot = RuntimeSnapshot::default();
    assert_eq!(snapshot_port_holder(&snapshot, 2081), None);
    assert_eq!(snapshot_port_holder(&snapshot, 2080), None);
}

/// The line between "this strategy cannot run here" and "the machine cannot run anything right
/// now" is what decides whether a test that issued no probe is recorded or ends a sweep
/// (ADR-0094). Both halves are asserted, because widening the set would turn a transient daemon
/// failure into a permanent verdict on the strategy.
#[test]
fn only_a_strategy_fault_is_a_strategy_fault() {
    for code in [
        ErrorCode::ZapretIncompatibleField,
        ErrorCode::ZapretLuaUnknownFunction,
        ErrorCode::ZapretAssetMissing,
    ] {
        assert!(is_strategy_fault(code), "{code:?} is about the strategy");
    }
    for code in [
        ErrorCode::ExternalProcessFailed,
        ErrorCode::Timeout,
        ErrorCode::PortBusy,
        ErrorCode::NotFound,
        ErrorCode::InvalidArgument,
        ErrorCode::DatabaseError,
        ErrorCode::Cancelled,
    ] {
        assert!(
            !is_strategy_fault(code),
            "{code:?} is about the machine or the call, and a sweep must still stop on it"
        );
    }
}

/// The seeding filter answers from the list it was given, and carries the verdict and the
/// measurement into the report.
///
/// This is the half of the filter that the two `zapret_slice` integration tests can no longer
/// state, because the committed list is empty by design (ADR-0191…0193 fixed the six defects it
/// recorded). The wiring is still the thing that has to be true, so it is tested here against a
/// list this test owns: a corpus file whose `(supplier, engine, upstream name)` is listed is
/// skipped, and the skip says *why* rather than only *that*.
#[test]
fn the_filter_answers_from_the_list_it_was_given() {
    use neko_import::zapret::known_bad::KnownBad;

    let list = r#"
[[skip]]
source = "flowseal"
engine = "z1"
name = "general ALT11"
verdict = "broken-by-conversion"
reason = "the blob it names was dropped"
evidence = "2026-11-11 13:54 MSK"
"#;
    let known = KnownBad::parse(list).expect("a valid one-entry list");
    let request = ZapretImportRequest {
        source_file: "general ALT11.bat".to_owned(),
        text: "winws.exe --dpi-desync=multisplit\n".to_owned(),
        path: Some(std::path::PathBuf::from("general ALT11.bat")),
        name: Some("general ALT11".to_owned()),
        group: None,
        upstream_tag: None,
        extra_asset_dirs: Vec::new(),
        source: None,
    };

    let skip = SeedFilter::new(known.clone(), false)
        .check_request(&request)
        .expect("the list names this strategy");
    assert_eq!(
        skip.verdict,
        neko_import::zapret::known_bad::Verdict::BrokenByConversion
    );
    assert_eq!(skip.engine, EngineFamily::Nfqws1);
    assert_eq!(skip.reason, "the blob it names was dropped");
    assert!(
        skip.evidence.contains("2026-11-11"),
        "a skip without its measurement is an opinion: {:?}",
        skip.evidence
    );

    // The override is the way back, and it is the only difference between the two calls: the
    // list is the same, so a second run that still skipped would mean the flag is not read.
    assert!(
        SeedFilter::new(known, true)
            .check_request(&request)
            .is_none(),
        "`include_skipped` must put the row back without touching the list"
    );
}

/// A documented near-duplicate is still installed (`ADR-0198`).
///
/// The registry is documentation only; `known-bad.toml` is the sole input that removes a row.
/// This is a guard with a mutation probe: a synthetic one-entry skip list naming one of the
/// registry's rows **must** produce a skip, so the assertion that the committed list produces
/// none is not vacuous. A future change that starts filtering duplicates has to come here and
/// make the decision explicit.
#[test]
fn the_duplicate_registry_does_not_remove_a_row() {
    use neko_import::zapret::known_bad::KnownBad;
    use neko_import::zapret::known_duplicates::KnownDuplicates;

    let registry = KnownDuplicates::embedded();
    assert!(
        !registry.is_empty(),
        "the guard needs at least one documented pair"
    );
    let entry = &registry.entries()[0];
    let decide = |filter: &SeedFilter| {
        filter.check(
            &entry.source,
            entry.engine,
            &entry.name,
            format!("{}.txt", entry.name),
            entry.name.clone(),
        )
    };
    let engine = if entry.engine == EngineFamily::Nfqws1 {
        "z1"
    } else {
        "z2"
    };
    let poisoned = format!(
        "[[skip]]\nsource = \"{}\"\nengine = \"{engine}\"\nname = \"{}\"\n\
             verdict = \"unusable\"\nreason = \"probe\"\nevidence = \"probe\"\n",
        entry.source, entry.name
    );
    assert!(
        decide(&SeedFilter::new(
            KnownBad::parse(&poisoned).expect("a valid one-entry list"),
            false
        ))
        .is_some(),
        "the guard is vacuous: a listed row must be detectable"
    );
    assert!(
        decide(&SeedFilter::embedded(false)).is_none(),
        "a documented duplicate is still seeded"
    );
}

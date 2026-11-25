// Tests extracted from `crates/neko-domain/src/zapret.rs` (lines 1930-2645) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

fn asset(name: &str, seed: u8) -> AssetRef {
    AssetRef {
        sha256: [seed; 32],
        name: name.to_owned(),
        size: 1024,
    }
}

fn port(value: &str) -> PortSpec {
    PortSpec::new(value).expect("valid port spec")
}

fn udp_profile() -> ZapretProfile {
    ZapretProfile {
        name: "p1-udp-443".into(),
        filter: FilterSet {
            proto: Proto::Udp,
            ports: vec![port("443")],
            l3: None,
            l7: Vec::new(),
            hostlist: vec![asset("list-general.txt", 1)],
            hostlist_exclude: vec![asset("list-exclude.txt", 2)],
            hostlist_domains: Vec::new(),
            hostlist_exclude_domains: Vec::new(),
            ipset: Vec::new(),
            ipset_exclude: vec![asset("ipset-exclude.txt", 3)],
        },
        ops: vec![Technique::Fake {
            repeats: Some(11),
            fooling: Vec::new(),
            any_protocol: false,
            tls_mod: None,
            badseq_increment: None,
            fake: FakePayloads {
                quic: vec![FakePayload::Asset {
                    asset: asset("quic_initial_www_google_com.bin", 4),
                }],
                ..FakePayloads::default()
            },
        }],
        cutoff: None,
    }
}

fn tcp_profile() -> ZapretProfile {
    ZapretProfile {
        name: "p2-tcp-443".into(),
        filter: FilterSet {
            proto: Proto::Tcp,
            ports: vec![port("443")],
            l3: Some("ipv4".into()),
            l7: vec!["discord".into(), "stun".into()],
            hostlist: Vec::new(),
            hostlist_exclude: Vec::new(),
            hostlist_domains: vec!["discord.media".into()],
            hostlist_exclude_domains: vec!["fonts.googleapis.com".into()],
            ipset: vec![asset("ipset-all.txt", 5)],
            ipset_exclude: Vec::new(),
        },
        ops: vec![
            Technique::Fake {
                repeats: Some(8),
                fooling: vec![Fooling::Timestamp, Fooling::BadSeq],
                any_protocol: true,
                tls_mod: Some("rnd,dupsid,sni=www.google.com".into()),
                badseq_increment: Some(1000),
                fake: FakePayloads {
                    tls: vec![
                        FakePayload::Asset {
                            asset: asset("stun2.bin", 6),
                        },
                        FakePayload::Asset {
                            asset: asset("tls_clienthello_max_ru.bin", 7),
                        },
                    ],
                    http: vec![FakePayload::Asset {
                        asset: asset("tls_clienthello_max_ru.bin", 7),
                    }],
                    unknown: vec![FakePayload::Asset {
                        asset: asset("stun2.bin", 6),
                    }],
                    ..FakePayloads::default()
                },
            },
            Technique::Multisplit {
                split_pos: vec!["1".into(), "midsld".into()],
                seqovl: Some(681),
                seqovl_pattern: Some(asset("tls_clienthello_www_google_com.bin", 8)),
                any_protocol: true,
            },
            Technique::FakedSplit {
                repeats: Some(2),
                fooling: vec![Fooling::BadSum],
                any_protocol: false,
                badseq_increment: Some(64),
                pattern: Some(FakePayload::Literal {
                    bytes: "0x00".into(),
                }),
                split_pos: vec!["sniext+1".into()],
            },
            Technique::HostFakeSplit {
                repeats: None,
                fooling: vec![Fooling::Timestamp],
                any_protocol: false,
                host_mod: Some("altorder=1,host=www.google.com".into()),
            },
            Technique::IpId {
                mode: IpIdMode::Zero,
            },
            Technique::SynData { any_protocol: true },
            Technique::Unknown {
                key: "--dpi-desync-something-new".into(),
                value: "42".into(),
            },
        ],
        cutoff: Some("n4".into()),
    }
}

fn full_spec() -> ZapretStrategySpec {
    ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: "general-alt11".into(),
        description: Some("converted from general (ALT11).bat".into()),
        window: WindowSpec {
            tcp: vec![port("80"), port("443"), port("8443")],
            udp: vec![port("443"), port("50000-50100")],
            inbound: false,
        },
        profiles: vec![udp_profile(), tcp_profile()],
        hostlists: vec![asset("list-general.txt", 1)],
        payloads: vec![asset("stun2.bin", 6)],
        provenance: StrategyProvenance::BatConvert {
            source_file: "general (ALT11).bat".into(),
            upstream_tag: "1.10.3".into(),
        },
        engine: EngineFamily::Nfqws1,
        nfqws2: None,
        engine_compat: vec![
            EngineCompat {
                engine: RawEngineKind::Winws,
                version_req: ">=72".into(),
            },
            EngineCompat {
                engine: RawEngineKind::Zapretd,
                version_req: ">=0.2.0".into(),
            },
        ],
        ir_schema_version: IR_SCHEMA_VERSION,
    }
}

#[test]
fn spec_json_round_trip_is_lossless() {
    let spec = full_spec();
    let encoded = serde_json::to_string(&spec).expect("serialize spec");
    let decoded: ZapretStrategySpec = serde_json::from_str(&encoded).expect("deserialize spec");
    assert_eq!(spec, decoded);
}

#[test]
fn repeated_fake_tls_values_survive_the_round_trip() {
    // ALT11 passes --dpi-desync-fake-tls twice in one profile; the reference TOML schema keeps
    // only one value, so the IR must not be the place where the second one disappears.
    let spec = full_spec();
    let encoded = serde_json::to_string(&spec).expect("serialize spec");
    let decoded: ZapretStrategySpec = serde_json::from_str(&encoded).expect("deserialize spec");
    let Technique::Fake { fake, .. } = &decoded.profiles[1].ops[0] else {
        panic!("expected a fake technique");
    };
    assert_eq!(fake.tls.len(), 2);
    assert_eq!(
        fake.tls[1],
        FakePayload::Asset {
            asset: asset("tls_clienthello_max_ru.bin", 7)
        }
    );
}

#[test]
fn optional_knobs_are_omitted_so_absent_and_default_stay_distinguishable() {
    // An absent winws knob is not the same as an explicit value, so `None` must survive as an
    // omitted key rather than being flattened into a sentinel like `0` or `""`.
    let technique = Technique::Fake {
        repeats: None,
        fooling: Vec::new(),
        any_protocol: false,
        tls_mod: None,
        badseq_increment: None,
        fake: FakePayloads::default(),
    };
    let encoded = serde_json::to_string(&technique).expect("serialize technique");
    assert!(!encoded.contains("\"repeats\""), "{encoded}");
    assert!(!encoded.contains("\"tls_mod\""), "{encoded}");
    let decoded: Technique = serde_json::from_str(&encoded).expect("deserialize technique");
    assert_eq!(technique, decoded);
}

#[test]
fn fake_payloads_cover_every_spelling_the_corpus_uses() {
    // Grounded in the pinned corpus: `!` appears in `general (FAKE TLS AUTO).bat`, `0x…` in
    // `general (ALT).bat` and `general (FAKE TLS AUTO).bat`, and `@file` in all 22 files. All
    // three must survive a serde round trip, in order, without collapsing into one another.
    let payloads = FakePayloads {
        tls: vec![
            FakePayload::BuiltIn,
            FakePayload::Literal {
                bytes: "0x00000000".into(),
            },
            FakePayload::Asset {
                asset: asset("stun2.bin", 9),
            },
        ],
        ..FakePayloads::default()
    };
    let encoded = serde_json::to_string(&payloads).expect("serialize payloads");
    assert!(encoded.contains("\"source\":\"built_in\""), "{encoded}");
    assert!(encoded.contains("\"source\":\"literal\""), "{encoded}");
    assert!(encoded.contains("\"source\":\"asset\""), "{encoded}");
    let decoded: FakePayloads = serde_json::from_str(&encoded).expect("deserialize payloads");
    assert_eq!(decoded, payloads);
    assert_eq!(decoded.tls.len(), 3, "order and count are significant");
}

#[test]
fn port_spec_accepts_single_and_range_and_rejects_garbage() {
    assert_eq!(port("443").as_str(), "443");
    assert_eq!(port("50000-50100").as_str(), "50000-50100");
    for bad in ["", "0", "65536", "1-", "-1", "a", "5-3", "443 ", "1-2-3"] {
        assert!(
            PortSpec::new(bad).is_err(),
            "{bad:?} should have been rejected"
        );
    }
}

#[test]
fn port_spec_deserialization_is_validated() {
    let parsed: Result<PortSpec, _> = serde_json::from_str("\"8443\"");
    assert_eq!(parsed.expect("valid").as_str(), "8443");
    let rejected: Result<PortSpec, _> = serde_json::from_str("\"0-1\"");
    assert!(rejected.is_err());
}

#[test]
fn asset_ref_serializes_sha256_as_hex() {
    let reference = asset("x.bin", 0xab);
    let encoded = serde_json::to_string(&reference).expect("serialize asset");
    assert!(encoded.contains(&"ab".repeat(32)));
    let decoded: AssetRef = serde_json::from_str(&encoded).expect("deserialize asset");
    assert_eq!(reference, decoded);
}

#[test]
fn asset_ref_rejects_short_or_non_hex_digests() {
    for bad in [
        "\"abc\"",
        "\"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz\"",
    ] {
        let raw = format!("{{\"sha256\":{bad},\"name\":\"x\",\"size\":1}}");
        let decoded: Result<AssetRef, _> = serde_json::from_str(&raw);
        assert!(decoded.is_err(), "{bad} should have been rejected");
    }
}

#[test]
fn store_file_name_is_the_hex_digest_and_never_the_asset_name() {
    let reference = asset("../../etc/passwd", 0x00);
    // The store name is a pure function of the digest, so an untrusted `name` cannot influence
    // where the bytes live even when it is itself unsafe.
    assert_eq!(reference.store_file_name(), "00".repeat(32));
    assert!(!reference.store_file_name().contains("passwd"));
}

#[test]
fn only_plain_file_names_are_accepted_as_asset_names() {
    let accepted = [
        "list-general.txt",
        "quic_initial_4pda.to.bin",
        "a",
        "with space.txt",
    ];
    for name in accepted {
        assert!(is_safe_asset_name(name), "{name:?} must be accepted");
        assert!(asset(name, 1).has_safe_name(), "{name:?} must be accepted");
    }
    let rejected = [
        "",
        ".",
        "..",
        "../x",
        "../../etc/passwd",
        "a/b",
        "a\\b",
        "C:\\x",
        ":",
        "/abs",
        "\\abs",
        ".hidden",
        "trailing/",
        "nul\0byte",
    ];
    for name in rejected {
        assert!(!is_safe_asset_name(name), "{name:?} must be rejected");
        assert!(!asset(name, 1).has_safe_name(), "{name:?} must be rejected");
    }
    // The length bound is on the name, not on the digest.
    assert!(!is_safe_asset_name(&"a".repeat(256)));
    assert!(is_safe_asset_name(&"a".repeat(255)));
}

#[test]
fn platform_mask_ops_behave_like_bitflags() {
    let mask = PlatformMask::WINDOWS | PlatformMask::LINUX;
    assert!(mask.contains(PlatformMask::WINDOWS));
    assert!(!mask.contains(PlatformMask::MACOS_DIVERT));
    assert!(mask.intersects(PlatformMask::LINUX | PlatformMask::MACOS_DIVERT));
    assert!(!mask.is_empty());
    assert!(PlatformMask::NONE.is_empty());
    assert_eq!(PlatformMask::from_bits_truncate(0xff), PlatformMask::ALL);
    let mut assigned = PlatformMask::NONE;
    assigned |= PlatformMask::MACOS_PROXY;
    assert_eq!(assigned.bits(), PlatformMask::MACOS_PROXY.bits());
}

#[test]
fn seqovl_and_fake_make_a_strategy_raw_required() {
    let spec = full_spec();
    assert_eq!(spec.capability_tier(), CapabilityTier::RawRequired);
    assert!(spec.needs_raw_tier());
    // A fake payload is injected, so the degraded proxy transport cannot carry it.
    assert!(!spec.derived_platforms().contains(PlatformMask::MACOS_PROXY));
    assert!(
        spec.derived_platforms()
            .contains(PlatformMask::MACOS_DIVERT)
    );
}

#[test]
fn a_pure_multisplit_strategy_stays_raw_supported_and_proxy_capable() {
    let mut spec = full_spec();
    spec.profiles.truncate(1);
    spec.profiles[0].filter.proto = Proto::Tcp;
    spec.profiles[0].ops = vec![Technique::Multisplit {
        split_pos: vec!["1".into()],
        seqovl: None,
        seqovl_pattern: None,
        any_protocol: false,
    }];
    assert_eq!(spec.capability_tier(), CapabilityTier::RawSupported);
    assert!(!spec.needs_raw_tier());
    assert!(spec.proxy_transport_capable());
    assert!(spec.derived_platforms().contains(PlatformMask::MACOS_PROXY));
}

#[test]
fn seqovl_flips_a_multisplit_to_raw_required() {
    let mut spec = full_spec();
    spec.profiles.truncate(1);
    spec.profiles[0].filter.proto = Proto::Tcp;
    spec.profiles[0].ops = vec![Technique::Multisplit {
        split_pos: vec!["1".into()],
        seqovl: Some(664),
        seqovl_pattern: None,
        any_protocol: false,
    }];
    assert!(spec.needs_raw_tier());
    assert!(!spec.proxy_transport_capable());
}

#[test]
fn whole_protocol_matching_is_never_proxy_capable() {
    let mut spec = full_spec();
    spec.profiles.truncate(1);
    spec.profiles[0].filter.proto = Proto::Any;
    spec.profiles[0].ops = vec![Technique::Tamper];
    assert_eq!(spec.capability_tier(), CapabilityTier::RawSupported);
    assert!(!spec.proxy_transport_capable());
}

#[test]
fn unknown_technique_is_conservatively_raw_required() {
    let mut spec = full_spec();
    spec.profiles.truncate(1);
    spec.profiles[0].filter.proto = Proto::Tcp;
    spec.profiles[0].ops = vec![Technique::Unknown {
        key: "--dpi-desync-brand-new".into(),
        value: "1".into(),
    }];
    assert_eq!(spec.capability_tier(), CapabilityTier::RawRequired);
    assert!(!spec.proxy_transport_capable());
}

#[test]
fn divert_only_techniques_stay_off_the_proxy_transport() {
    let mut spec = full_spec();
    spec.profiles.truncate(1);
    spec.profiles[0].filter.proto = Proto::Udp;
    spec.profiles[0].ops = vec![Technique::Udplen];
    assert_eq!(spec.capability_tier(), CapabilityTier::RawSupported);
    assert!(!spec.proxy_transport_capable());
    assert!(
        spec.derived_platforms()
            .contains(PlatformMask::MACOS_DIVERT)
    );
}

#[test]
fn fooling_uses_the_wire_spellings() {
    let encoded = serde_json::to_string(&Fooling::BadSeq).expect("serialize fooling");
    assert_eq!(encoded, "\"badseq\"");
    let encoded = serde_json::to_string(&Fooling::DataNoAck).expect("serialize fooling");
    assert_eq!(encoded, "\"datanoack\"");
    let decoded: Fooling = serde_json::from_str("\"md5sig\"").expect("deserialize fooling");
    assert_eq!(decoded, Fooling::Md5Sig);
}

#[test]
fn fooling_as_str_matches_the_serde_spelling() {
    // The backends write `Fooling::as_str()` into argv and TOML, so a rename attribute that this
    // table did not follow would put a token the engines do not know on the wire.
    for fooling in [
        Fooling::Timestamp,
        Fooling::Md5Sig,
        Fooling::BadSeq,
        Fooling::BadSum,
        Fooling::DataNoAck,
        Fooling::HopByHop,
        Fooling::HopByHop2,
    ] {
        let encoded = serde_json::to_string(&fooling).expect("serialize fooling");
        assert_eq!(
            encoded,
            format!("{:?}", fooling.as_str()),
            "for {fooling:?}"
        );
    }
}

#[test]
fn catalog_item_kind_is_tagged_by_row_kind() {
    let summary = ZapretStrategySummary {
        id: ZapretStrategyId::new(),
        group_id: GroupId::new(),
        name: "general".into(),
        tier: CapabilityTier::RawRequired,
        platforms: PlatformMask::ALL,
        active: false,
        engine: EngineFamily::Nfqws1,
        last_test: None,
        last_test_at_ms: None,
        last_test_degree: None,
        update_rev: 1,
    };
    let encoded =
        serde_json::to_string(&CatalogItemKind::Zapret(summary)).expect("serialize catalog item");
    assert!(encoded.contains("\"kind\":\"zapret\""));
    let decoded: CatalogItemKind =
        serde_json::from_str(&encoded).expect("deserialize catalog item");
    assert!(matches!(decoded, CatalogItemKind::Zapret(_)));
}

#[test]
fn engine_snapshot_defaults_to_idle() {
    let snapshot = ZapretEngineSnapshot::default();
    assert_eq!(snapshot.status, ZapretEngineStatus::Idle);
    let encoded = serde_json::to_string(&snapshot).expect("serialize snapshot");
    let decoded: ZapretEngineSnapshot =
        serde_json::from_str(&encoded).expect("deserialize snapshot");
    assert_eq!(snapshot, decoded);
}

#[test]
fn provenance_round_trips_every_shape() {
    for provenance in [
        StrategyProvenance::Manual,
        StrategyProvenance::Imported,
        StrategyProvenance::BatConvert {
            source_file: "general.bat".into(),
            upstream_tag: "1.10.3".into(),
        },
    ] {
        let encoded = serde_json::to_string(&provenance).expect("serialize provenance");
        let decoded: StrategyProvenance =
            serde_json::from_str(&encoded).expect("deserialize provenance");
        assert_eq!(provenance, decoded);
    }
}

fn z2_call(func: &str, args: &[(&str, Option<&str>)]) -> Nfqws2Call {
    Nfqws2Call {
        func: func.to_owned(),
        args: args
            .iter()
            .map(|(key, value)| Nfqws2Arg {
                key: (*key).to_owned(),
                value: value.map(str::to_owned),
            })
            .collect(),
    }
}

fn z2_spec(program: Nfqws2Program) -> ZapretStrategySpec {
    ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: "flowseal-z2".into(),
        description: None,
        window: WindowSpec::default(),
        profiles: Vec::new(),
        hostlists: Vec::new(),
        payloads: Vec::new(),
        provenance: StrategyProvenance::Pack {
            pack_id: "2026.10.1".into(),
            slug: "flowseal-z2-alt".into(),
            source: "zapretgui@abc123".into(),
            license: "MIT".into(),
            superseded: false,
        },
        engine_compat: Vec::new(),
        engine: EngineFamily::Nfqws2,
        nfqws2: Some(program),
        ir_schema_version: IR_SCHEMA_VERSION,
    }
}

/// A spec persisted before zapret2 has no `engine`/`nfqws2` keys, and must deserialise as the
/// z1 strategy it was (handbook §6.1, `IR_SCHEMA_VERSION` unchanged).
#[test]
fn an_old_spec_round_trips_as_nfqws1() {
    let mut value = serde_json::to_value(full_spec()).expect("serialize");
    let object = value.as_object_mut().expect("an object");
    object.remove("engine");
    object.remove("nfqws2");
    let decoded: ZapretStrategySpec =
        serde_json::from_value(value).expect("deserialize without the new fields");
    assert_eq!(decoded.engine, EngineFamily::Nfqws1);
    assert!(decoded.nfqws2.is_none());
}

/// `display_name` and `from_display_name` are one spelling, and a container label is matched
/// through them (`ADR-0086`): a value that went out under one engine and came back as the other
/// would make a `z1` probe run through a `z2` exit.
#[test]
fn the_engine_display_name_reads_back_to_the_family_it_came_from() {
    for engine in [EngineFamily::Nfqws1, EngineFamily::Nfqws2] {
        assert_eq!(
            EngineFamily::from_display_name(engine.display_name()),
            Some(engine)
        );
    }
    // Anything else is unknown rather than a default: the two engines are not interchangeable.
    assert_eq!(EngineFamily::from_display_name("nfqws3"), None);
    assert_eq!(EngineFamily::from_display_name("NFQWS"), None);
    assert_eq!(EngineFamily::from_display_name(""), None);
}

#[test]
fn engine_badges_and_platforms_follow_the_family() {
    assert_eq!(EngineFamily::Nfqws1.badge(), '1');
    assert_eq!(EngineFamily::Nfqws2.badge(), '2');
    assert_eq!(EngineFamily::Nfqws2.column_value(), "nfqws2");
    let spec = z2_spec(Nfqws2Program {
        lua: Vec::new(),
        globals: Vec::new(),
        blobs: Vec::new(),
        profiles: vec![Nfqws2Profile {
            name: "p".into(),
            filter: FilterSet {
                proto: Proto::Tcp,
                ports: vec![port("443")],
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
                call: z2_call("multisplit", &[]),
            }],
        }],
    });
    assert!(spec.validate().is_ok());
    assert_eq!(spec.capability_tier(), CapabilityTier::RawRequired);
    assert_eq!(spec.derived_platforms(), PlatformMask::LINUX);
}

#[test]
fn validate_refuses_each_shape_the_compiler_must_not_see() {
    let program = || Nfqws2Program {
        lua: Vec::new(),
        globals: Vec::new(),
        blobs: Vec::new(),
        profiles: vec![Nfqws2Profile {
            name: "p".into(),
            filter: FilterSet {
                proto: Proto::Tcp,
                ports: vec![port("443")],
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
                call: z2_call("multisplit", &[]),
            }],
        }],
    };

    // V1: engine is nfqws2 but no program.
    let mut spec = z2_spec(program());
    spec.nfqws2 = None;
    assert_eq!(spec.validate().unwrap_err().rule, StrategyRule::EngineShape);

    // V1: engine is nfqws1 but a program is present.
    let mut spec = z2_spec(program());
    spec.engine = EngineFamily::Nfqws1;
    assert_eq!(spec.validate().unwrap_err().rule, StrategyRule::EngineShape);

    // V3: an argument value with a colon.
    let mut program_v3 = program();
    program_v3.profiles[0].steps = vec![Nfqws2Step::Desync {
        call: z2_call("multisplit", &[("pos", Some("1:2"))]),
    }];
    assert_eq!(
        z2_spec(program_v3).validate().unwrap_err().rule,
        StrategyRule::ArgumentValue
    );

    // V4: duplicate blob names.
    let mut program_v4 = program();
    program_v4.blobs = vec![
        Nfqws2Blob {
            name: "b".into(),
            source: Nfqws2BlobSource::Hex { hex: "0x00".into() },
        },
        Nfqws2Blob {
            name: "b".into(),
            source: Nfqws2BlobSource::Hex { hex: "0x01".into() },
        },
    ];
    assert_eq!(
        z2_spec(program_v4).validate().unwrap_err().rule,
        StrategyRule::BlobUnique
    );

    // V5: `blob` names an undeclared blob.
    let mut program_v5 = program();
    program_v5.profiles[0].steps = vec![Nfqws2Step::Desync {
        call: z2_call("fake", &[("blob", Some("missing"))]),
    }];
    assert_eq!(
        z2_spec(program_v5).validate().unwrap_err().rule,
        StrategyRule::BlobReference
    );

    // V6: `--out-range` outside the manual's grammar.
    let mut program_v6 = program();
    program_v6.profiles[0].steps = vec![Nfqws2Step::OutRange {
        range: "nonsense".into(),
    }];
    assert_eq!(
        z2_spec(program_v6).validate().unwrap_err().rule,
        StrategyRule::RangeGrammar
    );
    // …and the valid spellings are accepted. Every token here was run through the pinned
    // `nfqws2` and accepted; every token in the refusal list was run through it and rejected.
    for range in [
        "a", "x", "d1-d1", "-d10", "d1-", "d5<d25", "n1-n3", "b1-d2", "n5-s2",
    ] {
        assert!(is_range_token(range), "{range} should be accepted");
    }
    // A single `dN` is **not** a range. The engine returns `invalid packet range value` for it,
    // so accepting it here would produce a bundle that starts and then dies — measured, not
    // inferred from the manual.
    for range in ["", "q1", "1-2", "d1-d2-d3", "d1", "d", "d-d", "d1-d", "n-d"] {
        assert!(!is_range_token(range), "{range} should be refused");
    }
}

#[test]
fn hex_bytes_are_bounded_and_typed() {
    assert!(is_hex_bytes("0x00"));
    assert!(is_hex_bytes("0Xff"));
    assert!(!is_hex_bytes("0x"));
    assert!(!is_hex_bytes("00"));
    assert!(!is_hex_bytes(&format!("0x{}", "a".repeat(130))));
}

/// The tier is engaged in four of the six states, and the two it is not are the two in which
/// nothing is steering. `Stopping` counts, because the packet filter is loaded for part of that
/// window and a caller asking "is it still in the path?" has to be allowed to say yes.
#[test]
fn the_tier_is_engaged_in_every_state_but_idle_and_failed() {
    assert!(!ZapretEngineStatus::Idle.is_engaged());
    assert!(!ZapretEngineStatus::Failed.is_engaged());
    for status in [
        ZapretEngineStatus::Armed,
        ZapretEngineStatus::Starting,
        ZapretEngineStatus::Running,
        ZapretEngineStatus::Stopping,
    ] {
        assert!(status.is_engaged(), "{status:?} holds the path");
    }
}

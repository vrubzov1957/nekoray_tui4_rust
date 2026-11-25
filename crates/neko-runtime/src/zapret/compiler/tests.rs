// Tests extracted from `crates/neko-runtime/src/zapret/compiler.rs` (lines 2476-4329) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{WindowSpec as DomainWindow, ZapretStrategyId};
use std::collections::BTreeSet;
use std::path::PathBuf;
use toml::Value;

/// An asset root that is absolute **on this host**: `/run` on Unix, and a drive-qualified
/// path on Windows, where `/run` has a root but no prefix and `is_absolute()` is false —
/// which `rebase_assets` correctly refuses. Rebasing is a pure function and has to stay
/// testable on every platform the workspace builds for, so the root is derived rather than
/// spelled with one platform's syntax.
fn staged_root() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\run")
    } else {
        PathBuf::from("/run")
    }
}

/// Whether `document` carries `root` joined with `name`. Backslashes in a TOML string are
/// either kept (a literal string) or doubled (a basic string), so both spellings are
/// accepted: the assertion is about *which path the reference points at*, not about how the
/// serializer chose to escape it.
fn rebased_in(document: &str, root: &Path, name: &str) -> bool {
    let path = root.join(name).display().to_string();
    document.contains(&path) || document.contains(&path.replace('\\', "\\\\"))
}

// -----------------------------------------------------------------------------------------
// Fixtures
// -----------------------------------------------------------------------------------------

fn asset(name: &str) -> AssetRef {
    AssetRef {
        sha256: [0_u8; 32],
        name: name.to_owned(),
        size: 1,
    }
}

fn ports(values: &[&str]) -> Vec<PortSpec> {
    values
        .iter()
        .map(|value| PortSpec::new(*value).expect("a valid port token"))
        .collect()
}

fn empty_filter() -> FilterSet {
    FilterSet {
        proto: Proto::Tcp,
        ports: Vec::new(),
        l3: None,
        l7: Vec::new(),
        hostlist: Vec::new(),
        hostlist_exclude: Vec::new(),
        hostlist_domains: Vec::new(),
        hostlist_exclude_domains: Vec::new(),
        ipset: Vec::new(),
        ipset_exclude: Vec::new(),
    }
}

fn profile(name: &str, filter: FilterSet, ops: Vec<Technique>) -> ZapretProfile {
    ZapretProfile {
        name: name.to_owned(),
        filter,
        ops,
        cutoff: None,
    }
}

/// A one-profile, one-filter spec carrying `ops`, with everything else at its default.
fn spec_of(ops: Vec<Technique>) -> ZapretStrategySpec {
    spec_with(vec![profile("p1", empty_filter(), ops)])
}

fn spec_with(profiles: Vec<ZapretProfile>) -> ZapretStrategySpec {
    ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: "probe".to_owned(),
        description: None,
        window: DomainWindow::default(),
        profiles,
        hostlists: Vec::new(),
        payloads: Vec::new(),
        provenance: StrategyProvenance::Manual,
        engine: neko_domain::EngineFamily::Nfqws1,
        nfqws2: None,
        engine_compat: Vec::new(),
        ir_schema_version: 1,
    }
}

fn fake_op(payloads: FakePayloads) -> Technique {
    Technique::Fake {
        repeats: None,
        fooling: Vec::new(),
        any_protocol: false,
        tls_mod: None,
        badseq_increment: None,
        fake: payloads,
    }
}

/// Compile for `target` and return the argv as plain strings.
fn argv_of(spec: &ZapretStrategySpec, target: CompileTarget) -> Vec<String> {
    match compile(spec, target).expect("compile") {
        CompiledZapretConfig::Argv(compiled) => compiled
            .argv
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
        other @ CompiledZapretConfig::Toml(_) => panic!("expected an argv, got {other:?}"),
    }
}

fn toml_of(spec: &ZapretStrategySpec) -> CompiledToml {
    match compile(spec, CompileTarget::ZapretdToml).expect("compile") {
        CompiledZapretConfig::Toml(compiled) => compiled,
        other @ CompiledZapretConfig::Argv(_) => panic!("expected a document, got {other:?}"),
    }
}

/// Compile for `target` and return the refusal.
fn refusal_of(spec: &ZapretStrategySpec, target: CompileTarget) -> CompileError {
    compile(spec, target).expect_err("the compiler must refuse this spec")
}

fn refusal(ops: Vec<Technique>) -> CompileError {
    refusal_of(&spec_of(ops), CompileTarget::ZapretdToml)
}

/// Every reported field, joined, so a test can assert on a substring without caring which field
/// carried it.
fn report_text(error: &CompileError) -> String {
    assert!(
        error.internal.is_none(),
        "this spec is refused by the input, not by a defect: {error}"
    );
    assert!(
        !error.fields().is_empty(),
        "a refusal must carry at least one field: {error}"
    );
    error
        .fields()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The flag names in an argv, with any `=value` stripped.
fn flag_names(argv: &[String]) -> BTreeSet<&str> {
    argv.iter()
        .map(|arg| arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag))
        .collect()
}

/// Descend to the table at `path`, taking the first element of every array of tables, so
/// `profile.ops.fake` means "the `fake` table of the first op of the first profile".
fn table_at<'a>(root: &'a Value, path: &str) -> &'a toml::value::Table {
    let first = |value: &'a Value| {
        value
            .as_array()
            .expect("an array of tables")
            .first()
            .expect("the maximal document has at least one element")
            .as_table()
            .expect("elements of a strategy array are tables")
    };
    let mut current = root;
    for step in path.split('.').filter(|step| !step.is_empty()) {
        let table = match current {
            Value::Array(_) => first(current),
            Value::Table(table) => table,
            other => panic!("{path}: cannot descend into {other:?}"),
        };
        current = table
            .get(step)
            .unwrap_or_else(|| panic!("{path}: no key {step}"));
    }
    match current {
        Value::Array(_) => first(current),
        Value::Table(table) => table,
        other => panic!("{path}: {other:?} is not a table"),
    }
}

// -----------------------------------------------------------------------------------------
// The target/engine correspondence
// -----------------------------------------------------------------------------------------

#[test]
fn each_target_names_exactly_one_engine() {
    // ADR-0027 decision 2: the two enums are in 1:1 correspondence by decision, so a target
    // that quietly stopped naming a distinct engine would be a second, drifting mapping.
    assert_eq!(CompileTarget::WinwsArgv.engine(), RawEngineKind::Winws);
    assert_eq!(CompileTarget::NfqwsArgv.engine(), RawEngineKind::Nfqws);
    assert_eq!(CompileTarget::ZapretdToml.engine(), RawEngineKind::Zapretd);
    assert!(CompileTarget::WinwsArgv.is_argv());
    assert!(CompileTarget::NfqwsArgv.is_argv());
    assert!(!CompileTarget::ZapretdToml.is_argv());
}

#[test]
fn the_host_target_is_the_one_this_platform_compiles_for() {
    // `host` is the only place the platform picks a target, so it is pinned here rather than
    // inferred. This duplicates the `cfg!` chain on purpose: it fails if `host` and the
    // platform disagree, which is the whole risk of writing the mapping in two shapes.
    //
    // `host`'s answer is *not* a claim that an engine is installed — on Windows it is
    // `WinwsArgv` while the host engine still refuses with bootstrap step Z5. `zapret::host`
    // asserts the other half of the pairing (target -> engine).
    let expected = if cfg!(target_os = "linux") {
        CompileTarget::NfqwsArgv
    } else if cfg!(target_os = "macos") {
        CompileTarget::ZapretdToml
    } else {
        CompileTarget::WinwsArgv
    };
    assert_eq!(CompileTarget::host(), expected);
}

#[test]
fn the_reported_target_matches_the_one_asked_for() {
    // `CompiledZapretConfig::target` is what a supervisor switches on to pick a binary, so an
    // argv that reported the wrong engine would spawn the wrong program. The op has to be one
    // all three targets accept, otherwise the loop would stop at the first refusal instead of
    // comparing the three targets.
    let spec = spec_of(vec![Technique::Rst { ack: false }]);
    for target in [
        CompileTarget::WinwsArgv,
        CompileTarget::NfqwsArgv,
        CompileTarget::ZapretdToml,
    ] {
        let compiled = compile(&spec, target).expect("compile");
        assert_eq!(compiled.target(), target);
    }
}

// -----------------------------------------------------------------------------------------
// The schema guard
// -----------------------------------------------------------------------------------------

/// The key set `zapretd` declares, transcribed from `internal/strategy/types.go` at `v0.2.0`.
///
/// Paths join table names with `.` and resolve through arrays of tables by taking the first
/// element. `""` is the document root.
const DECLARED: &[(&str, &[&str])] = &[
    ("", &["name", "description", "source", "window", "profile"]),
    ("window", &["tcp", "udp"]),
    (
        "profile",
        &["name", "filter", "cutoff", "start", "on_unsupported", "ops"],
    ),
    (
        "profile.filter",
        &[
            "proto",
            "ports",
            "l3",
            "l7",
            "hostlist",
            "hostlist_domains",
            "hostlist_exclude",
            "hostlist_exclude_domains",
            "hostlist_auto",
            "ipset",
            "ipset_exclude",
        ],
    ),
    (
        "profile.ops",
        &[
            "op",
            "repeats",
            "ttl",
            "fooling",
            "badseq_increment",
            "badack_increment",
            "ts_increment",
            "pos",
            "seqovl",
            "seqovl_pattern",
            "pattern",
            "tls_mod",
            "udplen_increment",
            "udplen_pattern",
            "wssize",
            "mode",
            "frag_pos",
            "any_protocol",
            "fake",
            "mod",
        ],
    ),
    (
        "profile.ops.fake",
        &[
            "tls",
            "http",
            "quic",
            "discord",
            "stun",
            "unknown_udp",
            "syndata",
        ],
    ),
];

/// A [`File`] with every field populated, so the serialiser emits every key it can emit.
///
/// These are struct literals rather than a `Default` plus assignments on purpose: adding a field
/// to any mirror below then fails to compile here, which is the point. The schema is a contract
/// with a Go consumer whose loader rejects undeclared keys outright, so widening it has to be a
/// deliberate decision that also updates [`DECLARED`], not something that slips through.
fn maximal_file() -> File {
    File {
        name: "probe".to_owned(),
        description: "probe".to_owned(),
        source: Some("probe.bat".to_owned()),
        window: WindowSpec {
            tcp: vec!["443".to_owned()],
            udp: vec!["443".to_owned()],
        },
        profile: vec![ProfileSpec {
            name: "p1".to_owned(),
            cutoff: Some("n3".to_owned()),
            start: Some("n2".to_owned()),
            on_unsupported: Some("degrade".to_owned()),
            filter: FilterSpec {
                proto: "tcp".to_owned(),
                ports: vec!["443".to_owned()],
                l3: Some("ipv4".to_owned()),
                l7: vec!["discord".to_owned()],
                hostlist: vec!["list.txt".to_owned()],
                hostlist_domains: vec!["example.com".to_owned()],
                hostlist_exclude: vec!["exclude.txt".to_owned()],
                hostlist_exclude_domains: vec!["example.org".to_owned()],
                hostlist_auto: Some("auto.txt".to_owned()),
                ipset: vec!["ipset.txt".to_owned()],
                ipset_exclude: vec!["ipset-exclude.txt".to_owned()],
            },
            ops: vec![OpSpec {
                op: "fake".to_owned(),
                repeats: Some(1),
                ttl: Some("5".to_owned()),
                fooling: vec!["ts".to_owned()],
                badseq_increment: Some(1),
                badack_increment: Some(1),
                ts_increment: Some(1),
                pos: vec!["1".to_owned()],
                seqovl: Some(1),
                seqovl_pattern: Some("pattern.bin".to_owned()),
                pattern: Some("0x00".to_owned()),
                tls_mod: Some("rnd".to_owned()),
                udplen_increment: Some(1),
                udplen_pattern: Some("0x00".to_owned()),
                wssize: Some("128:6".to_owned()),
                mode: Some("zero".to_owned()),
                frag_pos: Some(32),
                any_protocol: true,
                fake: FakeSpec {
                    tls: Some("tls.bin".to_owned()),
                    http: Some("http.bin".to_owned()),
                    quic: Some("quic.bin".to_owned()),
                    discord: vec!["discord.bin".to_owned()],
                    stun: vec!["stun.bin".to_owned()],
                    unknown_udp: vec!["unknown.bin".to_owned()],
                    syndata: Some("syndata.bin".to_owned()),
                },
                r#mod: Some(BTreeMap::from([("host".to_owned(), "1".to_owned())])),
            }],
        }],
    }
}

#[test]
fn every_key_the_serialiser_can_emit_is_one_the_consumer_declares() {
    // `zapretd`'s loader inspects `MetaData.Undecoded()` and fails on any key its Go structs do
    // not declare, so one stray key is not a warning but a strategy that will not load.
    let document = toml::to_string(&maximal_file()).expect("serialise the maximal document");
    let value: Value = toml::from_str(&document).expect("the maximal document parses");

    for (path, declared) in DECLARED {
        let actual: BTreeSet<&str> = table_at(&value, path).keys().map(String::as_str).collect();
        let declared: BTreeSet<&str> = declared.iter().copied().collect();
        assert_eq!(
            actual,
            declared,
            "the key set of `{}` drifted from types.go; emitted document:\n{document}",
            if path.is_empty() { "<root>" } else { path }
        );
    }
}

// -----------------------------------------------------------------------------------------
// Fake payload spellings
// -----------------------------------------------------------------------------------------

#[test]
fn the_three_fake_payload_spellings_reach_the_document_verbatim() {
    let payloads = FakePayloads {
        tls: vec![FakePayload::BuiltIn],
        http: vec![FakePayload::Literal {
            bytes: "0xDEADBEEF".to_owned(),
        }],
        quic: vec![FakePayload::Asset {
            asset: asset("quic_initial.bin"),
        }],
        ..FakePayloads::default()
    };
    let compiled = toml_of(&spec_of(vec![fake_op(payloads)]));
    assert!(
        compiled.is_lossless(),
        "nothing was projected away here: {:?}",
        compiled.dropped
    );

    let value: Value = toml::from_str(&compiled.toml).expect("parse");
    let fake = table_at(&value, "profile.ops.fake");
    assert_eq!(
        fake.get("tls").and_then(Value::as_str),
        Some("!"),
        "the built-in template keeps the loader's own spelling"
    );
    assert_eq!(
        fake.get("http").and_then(Value::as_str),
        Some("0xDEADBEEF"),
        "a literal goes out undecoded"
    );
    assert_eq!(
        fake.get("quic").and_then(Value::as_str),
        Some("quic_initial.bin"),
        "an asset goes out as its plain file name"
    );
}

#[test]
fn a_fake_literal_that_is_not_hex_is_refused() {
    // Anything that is not `0x…` is read as a file name resolved against the fakes directory, so
    // writing it verbatim would have the loader look for a blob that does not exist.
    let error = refusal(vec![fake_op(FakePayloads {
        tls: vec![FakePayload::Literal {
            bytes: "deadbeef".to_owned(),
        }],
        ..FakePayloads::default()
    })]);
    assert!(report_text(&error).contains("0x"), "{error}");
}

// -----------------------------------------------------------------------------------------
// Dropped fields
// -----------------------------------------------------------------------------------------

#[test]
fn a_multi_valued_fake_keeps_the_last_and_reports_the_rest() {
    // The engine cycles every value a `--dpi-desync-fake-*` flag was given; the schema keeps one
    // `String` per kind. The last one wins, matching the reference converter, and the drop is
    // reported rather than silent.
    let payloads = FakePayloads {
        tls: vec![
            FakePayload::Asset {
                asset: asset("first.bin"),
            },
            FakePayload::Asset {
                asset: asset("last.bin"),
            },
        ],
        unknown: vec![FakePayload::Asset {
            asset: asset("mystery.bin"),
        }],
        ..FakePayloads::default()
    };
    let compiled = toml_of(&spec_of(vec![fake_op(payloads)]));

    let value: Value = toml::from_str(&compiled.toml).expect("parse");
    let fake = table_at(&value, "profile.ops.fake");
    assert_eq!(
        fake.get("tls").and_then(Value::as_str),
        Some("last.bin"),
        "the last value wins, as in the reference converter"
    );
    assert!(
        !fake.contains_key("unknown"),
        "the schema has no key for unknown-protocol payloads"
    );

    assert_eq!(
        compiled.dropped.len(),
        2,
        "one field per dropped knob: {:?}",
        compiled.dropped
    );
    for dropped in ["first.bin", "mystery.bin"] {
        assert!(
            compiled
                .dropped
                .iter()
                .any(|field| field.reason.contains(dropped)),
            "{dropped} was dropped without being reported: {:?}",
            compiled.dropped
        );
    }
    // Every field has to locate the drop, or a user cannot tell which profile to look at.
    for field in &compiled.dropped {
        assert_eq!(field.profile, "probe / profile 0 (p1)");
        assert_eq!(field.op, "0 (fake)");
    }
}

#[test]
fn a_lossless_projection_reports_nothing_dropped() {
    // The other side of the same contract: `is_lossless` has to mean something, so a strategy
    // with nothing to project away must not accumulate a spurious entry.
    let compiled = toml_of(&spec_of(vec![Technique::Block]));
    assert!(compiled.is_lossless());
    assert!(compiled.dropped.is_empty(), "{:?}", compiled.dropped);
}

// -----------------------------------------------------------------------------------------
// Refusals, per target
// -----------------------------------------------------------------------------------------

#[test]
fn an_unknown_technique_is_refused_by_zapretd() {
    // zapretd resolves `op` through a registry, so passing the name through would produce a file
    // that fails to load.
    let error = refusal(vec![Technique::Unknown {
        key: "--dpi-desync-frobnicate".to_owned(),
        value: "7".to_owned(),
    }]);
    let text = report_text(&error);
    assert!(text.contains("--dpi-desync-frobnicate"), "{text}");
    assert!(text.contains("(unknown)"), "{text}");
}

#[test]
fn a_bare_tamper_is_refused_by_zapretd_but_is_a_mode_on_argv() {
    // The clearest target difference there is. `checkOpNeeds` rejects a `tamper` op with no mod
    // key and IR v1 has nowhere to put one, so the TOML backend must refuse — while `tamper` is
    // an ordinary entry in `desync_mode_from_string`, so argv runs it as written.
    let spec = spec_of(vec![Technique::Tamper]);
    let error = refusal_of(&spec, CompileTarget::ZapretdToml);
    assert!(report_text(&error).contains("(tamper)"), "{error}");

    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert!(argv.contains(&"--dpi-desync=tamper".to_owned()), "{argv:?}");
}

#[test]
fn a_wssize_the_loader_would_reject_is_refused_here_instead() {
    // `parseWSSize` bounds the size at 65535 and the scale at 255, and `checkOpNeeds` rejects a
    // zero size. All three would otherwise surface as a load failure in a file the user never
    // wrote.
    for (size, shift) in [(0_u32, None), (65_536, None), (128, Some(256))] {
        let error = refusal(vec![Technique::WsSize { size, shift }]);
        assert!(report_text(&error).contains("wssize"), "{error}");
    }

    // The values the loader does accept go out in its own `size[:scale]` spelling.
    let compiled = toml_of(&spec_of(vec![Technique::WsSize {
        size: 128,
        shift: Some(6),
    }]));
    let value: Value = toml::from_str(&compiled.toml).expect("parse");
    assert_eq!(
        table_at(&value, "profile.ops")
            .get("wssize")
            .and_then(Value::as_str),
        Some("128:6")
    );
}

#[test]
fn the_two_backends_disagree_on_a_zero_wssize_size() {
    // `zapretd` rejects size 0 because the op would leave the window alone; `nfqws`'s
    // `parse_ws_scale_factor` accepts it, because `v < 0` is its only lower bound. Encoding one
    // bound for both would either refuse a valid Linux strategy or emit a file that cannot load.
    let spec = spec_of(vec![Technique::WsSize {
        size: 0,
        shift: None,
    }]);
    assert!(compile(&spec, CompileTarget::ZapretdToml).is_err());
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert!(argv.contains(&"--wssize=0".to_owned()), "{argv:?}");
}

#[test]
fn a_badseq_increment_that_does_not_fit_a_signed_int32_is_refused() {
    let error = refusal(vec![Technique::Fake {
        repeats: None,
        fooling: vec![Fooling::BadSeq],
        any_protocol: false,
        tls_mod: None,
        badseq_increment: Some(u32::MAX),
        fake: FakePayloads::default(),
    }]);
    assert!(report_text(&error).contains("signed 32-bit"), "{error}");
}

#[test]
fn a_host_mod_entry_hostfakesplit_does_not_read_is_refused() {
    // `checkModKey` is per-op: `hostcase` is a tamper-only key, so attaching it to
    // `hostfakesplit` is a load failure even though the key exists in the registry.
    let host = |raw: &str| {
        vec![Technique::HostFakeSplit {
            repeats: None,
            fooling: Vec::new(),
            any_protocol: false,
            host_mod: Some(raw.to_owned()),
        }]
    };

    let error = refusal(host("hostcase=1"));
    assert!(report_text(&error).contains("hostcase"), "{error}");

    // `altorder` is read by this op, but `checkAltOrder` only allows 0 and 1 for it.
    let error = refusal(host("altorder=2"));
    assert!(report_text(&error).contains("0..=1"), "{error}");

    // And the keys the op does read become the schema's `mod` table.
    let compiled = toml_of(&spec_of(host("host=1,altorder=1,midhost=0")));
    let value: Value = toml::from_str(&compiled.toml).expect("parse");
    let table = table_at(&value, "profile.ops.mod");
    for (key, expected) in [("host", "1"), ("altorder", "1"), ("midhost", "0")] {
        assert_eq!(
            table.get(key).and_then(Value::as_str),
            Some(expected),
            "mod key {key} in {table:?}"
        );
    }
}

#[test]
fn rst_with_ack_is_spelled_rstack() {
    // zapretd's registry has no `rst_ack`; the acknowledgement variant is registered as
    // `rstack`. A plausible-looking wrong spelling here would be a load failure.
    let compiled = toml_of(&spec_of(vec![Technique::Rst { ack: true }]));
    let value: Value = toml::from_str(&compiled.toml).expect("parse");
    assert_eq!(
        table_at(&value, "profile.ops")
            .get("op")
            .and_then(Value::as_str),
        Some("rstack")
    );
}

#[test]
fn the_any_protocol_flag_spreads_over_every_op_in_the_profile() {
    // winws gates the flag on the whole profile while the schema carries it per op, so an `ip_id`
    // op sitting beside an any-protocol `fake` has to carry it too — otherwise the compiled
    // profile would match strictly less than the source did.
    let ops = vec![
        Technique::IpId {
            mode: IpIdMode::Zero,
        },
        Technique::Fake {
            repeats: None,
            fooling: Vec::new(),
            any_protocol: true,
            tls_mod: None,
            badseq_increment: None,
            fake: FakePayloads::default(),
        },
    ];
    let compiled = toml_of(&spec_of(ops));
    let value: Value = toml::from_str(&compiled.toml).expect("parse");

    let ops = value
        .get("profile")
        .and_then(Value::as_array)
        .and_then(|profiles| profiles.first())
        .and_then(|profile| profile.get("ops"))
        .and_then(Value::as_array)
        .expect("the compiled document has a profile with ops");
    assert_eq!(ops.len(), 2, "both ops survive: {ops:?}");
    for op in ops {
        assert_eq!(
            op.get("any_protocol").and_then(Value::as_bool),
            Some(true),
            "every op carries the profile's flag: {op:?}"
        );
    }
}

// -----------------------------------------------------------------------------------------
// The all-at-once contract
// -----------------------------------------------------------------------------------------

#[test]
fn every_incompatible_field_is_reported_not_just_the_first() {
    // The caller decides refuse-versus-warn and cannot do that from a truncated list, so the
    // compiler must keep walking after a refusal. Three independently broken ops must yield
    // three fields.
    let ops = vec![
        Technique::Unknown {
            key: "dpi-desync".to_owned(),
            value: "frobnicate".to_owned(),
        },
        Technique::Tamper,
        Technique::WsSize {
            size: 0,
            shift: None,
        },
    ];
    let error = refusal(ops);
    assert_eq!(error.fields().len(), 3, "one field per broken op: {error}");
}

#[test]
fn a_refusal_names_the_strategy_profile_and_op_it_came_from() {
    // A report that cannot locate itself is unusable in a list, so the location is part of the
    // contract rather than decoration.
    let error = refusal(vec![Technique::Tamper]);
    let field = error.fields().first().expect("one field");
    assert_eq!(field.profile, "probe / profile 0 (p1)");
    assert_eq!(field.op, "0 (tamper)");
    assert_eq!(
        field.to_string(),
        format!("probe / profile 0 (p1), op 0 (tamper): {}", field.reason)
    );
}

#[test]
fn a_refusal_becomes_a_public_error_carrying_every_field() {
    // The API layer answers 422 from this conversion, so the code and the detail both matter.
    // All three ops are refused by the *document* backend: `Tamper` has no op name there, an
    // unknown technique is not a declared op, and a zero `wssize` size is what the loader
    // rejects. `Block`/`TlsRec` would be the wrong choice here — argv refuses those, not TOML.
    let error = refusal(vec![
        Technique::Tamper,
        Technique::Unknown {
            key: "frobnicate".to_owned(),
            value: "1".to_owned(),
        },
        Technique::WsSize {
            size: 0,
            shift: None,
        },
    ]);
    let public: PublicError = error.into();
    assert_eq!(public.code, ErrorCode::ZapretIncompatibleField);
    let detail = public.detail.as_ref().expect("a refusal carries detail");
    assert_eq!(
        detail.matches(" | ").count(),
        0,
        "the joined detail is one string: {detail}"
    );
    assert_eq!(
        detail.matches(": ").count(),
        3,
        "every field is in the detail: {detail}"
    );
}

// -----------------------------------------------------------------------------------------
// argv: the window and the profile boundaries
// -----------------------------------------------------------------------------------------

#[test]
fn the_window_reaches_winws_but_not_nfqws() {
    // `--wf-tcp`/`--wf-udp` are inside `#ifdef __CYGWIN__` in nfqws.c. On Linux the window is an
    // nftables rule the supervisor installs, so emitting the flag there would be a hard startup
    // failure. The window is not *lost* for nfqws — it changes hands.
    let mut spec = spec_of(vec![Technique::Tamper]);
    spec.window = DomainWindow {
        tcp: ports(&["443", "8443"]),
        udp: ports(&["443"]),
        inbound: false,
    };

    let winws = argv_of(&spec, CompileTarget::WinwsArgv);
    assert!(winws.contains(&"--wf-tcp=443,8443".to_owned()), "{winws:?}");
    assert!(winws.contains(&"--wf-udp=443".to_owned()), "{winws:?}");

    let nfqws = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert!(
        !flag_names(&nfqws)
            .iter()
            .any(|flag| flag.starts_with("--wf-")),
        "no --wf-* flag exists on Linux: {nfqws:?}"
    );
    // And the window is not reported as a drop either: nothing was lost.
    let compiled = compile(&spec, CompileTarget::NfqwsArgv).expect("compile");
    assert!(compiled.is_lossless(), "{:?}", compiled.dropped());
    // It changed hands instead — which is only true if the caller can actually reach it. Without
    // this field the handover would be a promise no caller could keep: `compile` is the last
    // place that sees the spec the window came from.
    assert_eq!(compiled.window(), Some(&spec.window));
}

#[test]
fn the_window_field_agrees_with_the_windows_argv() {
    // `WinwsArgv` carries the window twice — once as `--wf-tcp`/`--wf-udp` and once in the
    // handover field. Two spellings of one fact are only safe while something checks they agree,
    // and this is that check: if the field were ever populated from a different source than
    // `emit_window` reads, the two would drift and a caller could build a rule for a window the
    // engine was not told to capture.
    let mut spec = spec_of(vec![Technique::Tamper]);
    spec.window = DomainWindow {
        tcp: ports(&["443", "8443"]),
        udp: ports(&["443", "53"]),
        inbound: false,
    };

    let winws = argv_of(&spec, CompileTarget::WinwsArgv);
    let compiled = compile(&spec, CompileTarget::WinwsArgv).expect("compile");
    let window = compiled
        .window()
        .expect("an argv target hands the window over");
    assert_eq!(window, &spec.window);
    // The flags are derived from the same struct, so the CSV in the argv and the field must
    // describe the same ports.
    let tcp_flag = winws
        .iter()
        .find(|flag| flag.starts_with("--wf-tcp="))
        .expect("the tcp window is emitted for winws");
    let expected = format!(
        "--wf-tcp={}",
        window
            .tcp
            .iter()
            .map(PortSpec::as_str)
            .collect::<Vec<_>>()
            .join(",")
    );
    assert_eq!(tcp_flag, &expected);
    // The TOML target has no handover: its window is a `[window]` table in the document, so there
    // is nothing for a caller to receive. `rst` is used because a bare `tamper` is one of the
    // techniques the TOML backend refuses outright.
    let mut document_spec = spec_of(vec![Technique::Rst { ack: false }]);
    document_spec.window = spec.window.clone();
    let toml = compile(&document_spec, CompileTarget::ZapretdToml).expect("compile");
    assert_eq!(toml.window(), None);
    assert!(
        matches!(toml, CompiledZapretConfig::Toml(_)),
        "the TOML target must produce a document"
    );
}

#[test]
fn every_file_the_argv_opens_is_in_the_handed_over_list() {
    // The second handover, and the one whose failure mode is quietest: the engine opens
    // `AssetRef::name` relative to its working directory, so an asset that reaches the argv but
    // not the list is a file nothing stages — the engine starts, then fails to open a hostlist it
    // was handed, which only ever shows up on a live host.
    let mut filter = empty_filter();
    filter.hostlist.push(asset("list-general.txt"));
    filter.hostlist_exclude.push(asset("list-exclude.txt"));
    filter.ipset.push(asset("ipset.txt"));
    let mut spec = spec_with(vec![profile(
        "p1",
        filter,
        vec![Technique::Rst { ack: false }],
    )]);
    spec.payloads.push(asset("stun2.bin"));

    let compiled = compile(&spec, CompileTarget::NfqwsArgv).expect("compile");
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    let assets = compiled
        .assets()
        .expect("an argv target hands its assets over");
    let mut names: Vec<&str> = assets.iter().map(|asset| asset.name.as_str()).collect();
    names.sort_unstable();

    // Every name a `--hostlist=`/`--ipset=` flag opens is staged.
    let opened: Vec<&str> = argv
        .iter()
        .filter_map(|arg| arg.split_once('='))
        .filter(|(flag, _)| flag.starts_with("--hostlist") || flag.starts_with("--ipset"))
        .map(|(_, value)| value)
        .collect();
    for name in &opened {
        assert!(
            names.contains(name),
            "{name} is opened by the argv but never handed over: {names:?}"
        );
    }

    // The list may carry *more* than the argv opens, and this pins how much more: a strategy's
    // top-level `hostlists`/`payloads` are its own declaration of what it needs, so they are
    // staged whether or not this particular compile emitted an op that uses them. The cost is one
    // unused file in the run directory, and — for a hand-authored spec that declares an asset the
    // catalog does not have — an activation refused for a file no op would have opened. The
    // alternative is the compiler tracking which flag each asset was emitted for, which is state
    // it does not have and would have to grow in every branch of the emitter. Pinned here rather
    // than only described, so the trade-off cannot change silently.
    assert_eq!(
        names,
        vec![
            "ipset.txt",
            "list-exclude.txt",
            "list-general.txt",
            "stun2.bin"
        ]
    );
    assert!(
        !argv.iter().any(|arg| arg.contains("stun2.bin")),
        "a declared payload no op refers to is not emitted: {argv:?}"
    );

    // The TOML target hands the same list over, because the caller has to stage the files for it
    // too — the daemon's own data directory is root-owned (ADR-0029 §1), so a bare name in the
    // document could not be satisfied. What differs is what the caller then *does* with the list:
    // the argv engine is launched in the staged directory, the daemon is handed absolute paths.
    let toml = compile(&spec, CompileTarget::ZapretdToml).expect("compile");
    let toml_assets = toml
        .assets()
        .expect("the TOML target hands its assets over");
    let mut toml_names: Vec<&str> = toml_assets
        .iter()
        .map(|asset| asset.name.as_str())
        .collect();
    toml_names.sort_unstable();
    assert_eq!(toml_names, names);
}

#[test]
fn rebasing_points_every_reference_at_the_staged_directory() {
    let mut filter = empty_filter();
    filter.hostlist.push(asset("list-general.txt"));
    filter.hostlist_exclude.push(asset("list-exclude.txt"));
    filter.ipset.push(asset("ipset.txt"));
    filter.ipset_exclude.push(asset("ipset-exclude.txt"));
    let spec = spec_with(vec![
        profile("p1", filter, vec![Technique::Rst { ack: false }]),
        profile(
            "p2",
            empty_filter(),
            vec![fake_op(FakePayloads {
                // `tls` is a schema `String`: one value per op, so one asset is all it can carry.
                tls: vec![FakePayload::Asset {
                    asset: asset("tls.bin"),
                }],
                // `discord` is a schema `[]string`, so the three spellings a payload can have —
                // built-in, file, literal — coexist in a single document. Rebasing has to touch
                // exactly one of them.
                discord: vec![
                    FakePayload::BuiltIn,
                    FakePayload::Asset {
                        asset: asset("stun2.bin"),
                    },
                    FakePayload::Literal {
                        bytes: "0x00ff".to_owned(),
                    },
                ],
                ..FakePayloads::default()
            })],
        ),
    ]);
    let compiled = compile(&spec, CompileTarget::ZapretdToml).expect("compile");
    let CompiledZapretConfig::Toml(toml) = &compiled else {
        panic!("the TOML target produces a document");
    };

    // Before rebasing the document is portable: bare names, which is what the golden corpus has.
    assert!(toml.toml.contains("list-general.txt"));
    assert!(!rebased_in(&toml.toml, &staged_root(), "list-general.txt"));

    let root = staged_root();
    let rebased = rebase_assets(&toml.toml, &root).expect("rebase");
    for name in [
        "list-general.txt",
        "list-exclude.txt",
        "ipset.txt",
        "ipset-exclude.txt",
        "tls.bin",
        "stun2.bin",
    ] {
        assert!(
            rebased_in(&rebased, &root, name),
            "{name} was not rebased: {rebased}"
        );
        assert!(
            !rebased.contains(&format!("\"{name}\"")),
            "{name} is still a bare reference: {rebased}"
        );
    }
    // The two spellings that are not file names must survive untouched, or the engine would look
    // for a file called `!` and for a literal path called `0x00ff`. They sit in the *same* array
    // as a rebased name, which is what makes this a test of the value-by-value rule rather than
    // of the array field.
    assert!(rebased.contains("\"!\""), "{rebased}");
    assert!(rebased.contains("\"0x00ff\""), "{rebased}");
}

#[test]
fn rebasing_twice_changes_nothing() {
    // An absolute reference is used as given, so a document that was already rebased — a retry, a
    // restart of the same strategy — must not accumulate a second prefix.
    let mut filter = empty_filter();
    filter.hostlist.push(asset("list-general.txt"));
    let spec = spec_with(vec![profile(
        "p1",
        filter,
        vec![Technique::Rst { ack: false }],
    )]);
    let compiled = compile(&spec, CompileTarget::ZapretdToml).expect("compile");
    let CompiledZapretConfig::Toml(toml) = &compiled else {
        panic!("the TOML target produces a document");
    };
    let root = staged_root();
    let once = rebase_assets(&toml.toml, &root).expect("rebase");
    let twice = rebase_assets(&once, &root).expect("rebase again");
    assert_eq!(once, twice);
}

#[test]
fn rebasing_refuses_a_relative_asset_root() {
    let spec = spec_with(vec![profile(
        "p1",
        empty_filter(),
        vec![Technique::Rst { ack: false }],
    )]);
    let compiled = compile(&spec, CompileTarget::ZapretdToml).expect("compile");
    let CompiledZapretConfig::Toml(toml) = &compiled else {
        panic!("the TOML target produces a document");
    };
    let error = rebase_assets(&toml.toml, Path::new("run")).expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
}

#[test]
fn a_rebased_document_still_parses_as_toml_and_keeps_every_key() {
    // Rebasing is a round trip through the same structs the golden test pins, so the failure it
    // could introduce is a silently dropped key. Comparing the key sets is what rules that out.
    let mut filter = empty_filter();
    filter.hostlist.push(asset("list-general.txt"));
    filter.ipset.push(asset("ipset.txt"));
    let spec = spec_with(vec![profile(
        "p1",
        filter,
        vec![
            Technique::Multisplit {
                split_pos: vec!["1".to_owned()],
                seqovl: Some(652),
                seqovl_pattern: Some(asset("stun2.bin")),
                any_protocol: false,
            },
            fake_op(FakePayloads {
                tls: vec![FakePayload::Asset {
                    asset: asset("tls.bin"),
                }],
                ..FakePayloads::default()
            }),
        ],
    )]);
    let compiled = compile(&spec, CompileTarget::ZapretdToml).expect("compile");
    let CompiledZapretConfig::Toml(toml) = &compiled else {
        panic!("the TOML target produces a document");
    };
    let rebased = rebase_assets(&toml.toml, &staged_root()).expect("rebase");
    assert_eq!(
        keys(&toml.toml),
        keys(&rebased),
        "rebasing lost or added a key"
    );
}

/// Every key path in a TOML document, flattened, so two documents can be compared by shape
/// rather than by text.
fn keys(document: &str) -> BTreeSet<String> {
    fn walk(prefix: &str, value: &toml::Value, out: &mut BTreeSet<String>) {
        match value {
            toml::Value::Table(table) => {
                for (key, child) in table {
                    let path = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    out.insert(path.clone());
                    walk(&path, child, out);
                }
            }
            toml::Value::Array(items) => {
                for item in items {
                    walk(&format!("{prefix}[]"), item, out);
                }
            }
            _ => {}
        }
    }
    let parsed: toml::Value = toml::from_str(document).expect("valid TOML");
    let mut out = BTreeSet::new();
    walk("", &parsed, &mut out);
    out
}

#[test]
fn profile_boundaries_are_one_new_between_profiles_and_none_before_the_first() {
    // `neko-import` treats `--new` as a boundary that *pushes* the current profile, so a leading
    // `--new` would open an empty profile on both sides of the round trip.
    let spec = spec_with(vec![
        profile("p1", empty_filter(), vec![Technique::Tamper]),
        profile("p2", empty_filter(), vec![Technique::Udplen]),
        profile("p3", empty_filter(), vec![Technique::IpFrag1]),
    ]);
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert_eq!(
        argv.iter().filter(|arg| arg.as_str() == "--new").count(),
        2,
        "three profiles are two boundaries: {argv:?}"
    );
    assert_ne!(
        argv.first().map(String::as_str),
        Some("--new"),
        "the first profile is not preceded by a boundary: {argv:?}"
    );
}

#[test]
fn a_profiles_desync_modes_go_out_as_one_comma_list_in_op_order() {
    // Order is semantic: the first token may be a zero-stage mode and the last a second-stage
    // one, so the list must not be sorted or deduplicated.
    let spec = spec_of(vec![
        Technique::FakeKnown { repeats: None },
        Technique::Multisplit {
            split_pos: vec!["1".to_owned()],
            seqovl: None,
            seqovl_pattern: None,
            any_protocol: false,
        },
        Technique::Udplen,
    ]);
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert!(
        argv.contains(&"--dpi-desync=fakeknown,multisplit,udplen".to_owned()),
        "{argv:?}"
    );
}

#[test]
fn every_technique_that_has_an_engine_mode_emits_it() {
    // Regression. `collect_fake`, `collect_host_fake_split` and `collect_faked_split` built their
    // knobs but never pushed the mode name, so an ALT9 profile compiled to
    // `--dpi-desync-repeats=6 … --dpi-desync-hostfakesplit-mod=host=…` with **no**
    // `--dpi-desync=`. `nfqws` started, read its profiles, bound its queue and desynchronised
    // nothing at all — indistinguishable from "this strategy does not work on this network",
    // which is exactly how it was reported.
    //
    // The expectation is spelled out per variant instead of being derived from `desync_mode`,
    // because a test that asks the code under test what to expect cannot notice the code
    // changing its mind.
    let cases: Vec<(Technique, Option<&str>)> = vec![
        (
            Technique::Fake {
                repeats: None,
                fooling: Vec::new(),
                any_protocol: false,
                tls_mod: None,
                badseq_increment: None,
                fake: FakePayloads::default(),
            },
            Some("fake"),
        ),
        (Technique::FakeKnown { repeats: None }, Some("fakeknown")),
        (Technique::Rst { ack: false }, Some("rst")),
        (Technique::Rst { ack: true }, Some("rstack")),
        (
            Technique::SynData {
                any_protocol: false,
            },
            Some("syndata"),
        ),
        (
            Technique::FakedSplit {
                repeats: None,
                fooling: Vec::new(),
                any_protocol: false,
                badseq_increment: None,
                pattern: None,
                split_pos: Vec::new(),
            },
            Some("fakedsplit"),
        ),
        (
            Technique::FakedDisorder { repeats: None },
            Some("fakeddisorder"),
        ),
        (
            Technique::HostFakeSplit {
                repeats: None,
                fooling: Vec::new(),
                any_protocol: false,
                host_mod: None,
            },
            Some("hostfakesplit"),
        ),
        (
            Technique::Multisplit {
                split_pos: Vec::new(),
                seqovl: None,
                seqovl_pattern: None,
                any_protocol: false,
            },
            Some("multisplit"),
        ),
        (
            Technique::Multidisorder {
                split_pos: Vec::new(),
                seqovl: None,
                seqovl_pattern: None,
                any_protocol: false,
            },
            Some("multidisorder"),
        ),
        (Technique::Tamper, Some("tamper")),
        (Technique::Udplen, Some("udplen")),
        (Technique::IpFrag1, Some("ipfrag1")),
        (Technique::IpFrag2, Some("ipfrag2")),
        (Technique::HopByHop, Some("hopbyhop")),
        (Technique::DestOpt, Some("destopt")),
        // Not modes: `nfqws` reads these as their own flags, or as no flag at all.
        (
            Technique::WsSize {
                size: 128,
                shift: None,
            },
            None,
        ),
        (
            Technique::IpId {
                mode: IpIdMode::Seq,
            },
            None,
        ),
        // The escape hatch reaches a mode without an IR variant, and must still be emitted.
        (
            Technique::Unknown {
                key: "dpi-desync".to_owned(),
                value: "fake".to_owned(),
            },
            Some("fake"),
        ),
    ];

    let mut covered: BTreeSet<&str> = BTreeSet::new();
    for (technique, expected) in &cases {
        let argv = argv_of(&spec_of(vec![technique.clone()]), CompileTarget::NfqwsArgv);
        let emitted = argv
            .iter()
            .find_map(|arg| arg.as_str().strip_prefix("--dpi-desync="));
        assert_eq!(emitted, *expected, "{technique:?} compiled to {argv:?}");
        if let Some(mode) = expected {
            covered.insert(mode);
        }
    }

    // The vocabulary is closed in both directions: a mode the engine parses that no technique can
    // reach is a dead entry. `synack` is the one deliberate exception — the IR has no variant for
    // it, so it is reachable only through `Technique::Unknown { key: "dpi-desync" }`.
    let unreachable: Vec<&str> = DESYNC_MODES
        .iter()
        .copied()
        .filter(|mode| !covered.contains(mode))
        .collect();
    assert_eq!(
        unreachable,
        vec!["synack"],
        "a mode in DESYNC_MODES has no technique and no escape-hatch case covering it"
    );
}

#[test]
fn a_profile_with_no_mode_emits_no_desync_flag() {
    // A profile can legitimately carry only pseudo-ops. `--dpi-desync=` with an empty value is
    // not "no desync"; it is a parse error, so the flag must be omitted entirely.
    let spec = spec_of(vec![Technique::IpId {
        mode: IpIdMode::Seq,
    }]);
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert!(
        !flag_names(&argv).contains("--dpi-desync"),
        "an empty mode list must not be emitted: {argv:?}"
    );
    assert!(argv.contains(&"--ip-id=seq".to_owned()), "{argv:?}");
}

// -----------------------------------------------------------------------------------------
// argv: filters
// -----------------------------------------------------------------------------------------

#[test]
fn a_filter_without_ports_becomes_a_wildcard_and_any_protocol_emits_no_filter() {
    // `pf_parse("")` fails, so `--filter-tcp=` is a hard exit; `pf_parse("*")` sets the whole
    // range. And an empty filter list makes `port_filters_in_range` return true for everything,
    // which is exactly what `Proto::Any` means.
    let tcp = spec_of(vec![Technique::Tamper]);
    let argv = argv_of(&tcp, CompileTarget::NfqwsArgv);
    assert!(argv.contains(&"--filter-tcp=*".to_owned()), "{argv:?}");
    assert!(
        !flag_names(&argv).contains("--filter-udp"),
        "--filter-tcp denies the other transport by itself: {argv:?}"
    );

    let mut any_filter = empty_filter();
    any_filter.proto = Proto::Any;
    let argv = argv_of(
        &spec_with(vec![profile("p1", any_filter, vec![Technique::Tamper])]),
        CompileTarget::NfqwsArgv,
    );
    assert!(
        !flag_names(&argv).contains("--filter-tcp") && !flag_names(&argv).contains("--filter-udp"),
        "neither transport is restricted: {argv:?}"
    );
}

#[test]
fn a_port_list_spanning_both_transports_is_refused() {
    // `--filter-tcp` calls `port_filters_deny_if_empty` on the UDP filter and vice versa, so
    // there is no spelling for "these ports, both transports". Emitting one of them would
    // silently halve the match.
    let mut filter = empty_filter();
    filter.proto = Proto::Any;
    filter.ports = ports(&["443"]);
    let error = refusal_of(
        &spec_with(vec![profile("p1", filter, vec![Technique::Tamper])]),
        CompileTarget::NfqwsArgv,
    );
    assert!(report_text(&error).contains("443"), "{error}");
}

#[test]
fn the_filter_flags_reach_the_argv() {
    let mut filter = empty_filter();
    filter.proto = Proto::Udp;
    filter.ports = ports(&["443", "50000-50100"]);
    filter.l3 = Some("ipv6".to_owned());
    filter.l7 = vec!["discord".to_owned(), "stun".to_owned()];
    filter.hostlist = vec![asset("list-discord.txt")];
    filter.hostlist_domains = vec!["example.com".to_owned()];
    filter.hostlist_exclude = vec![asset("list-exclude.txt")];
    filter.hostlist_exclude_domains = vec!["example.org".to_owned()];
    filter.ipset = vec![asset("ipset-discord.txt")];
    filter.ipset_exclude = vec![asset("ipset-exclude.txt")];

    let argv = argv_of(
        &spec_with(vec![profile("p1", filter, vec![Technique::Tamper])]),
        CompileTarget::NfqwsArgv,
    );
    for expected in [
        "--filter-udp=443,50000-50100",
        "--filter-l3=ipv6",
        "--filter-l7=discord,stun",
        "--hostlist=list-discord.txt",
        "--hostlist-domains=example.com",
        "--hostlist-exclude=list-exclude.txt",
        "--hostlist-exclude-domains=example.org",
        "--ipset=ipset-discord.txt",
        "--ipset-exclude=ipset-exclude.txt",
    ] {
        assert!(
            argv.contains(&expected.to_owned()),
            "{expected} missing: {argv:?}"
        );
    }
}

#[test]
fn the_profile_cutoff_reaches_the_argv() {
    let mut p = profile("p1", empty_filter(), vec![Technique::Tamper]);
    p.cutoff = Some("n3".to_owned());
    let argv = argv_of(&spec_with(vec![p]), CompileTarget::NfqwsArgv);
    assert!(
        argv.contains(&"--dpi-desync-cutoff=n3".to_owned()),
        "{argv:?}"
    );
}

// -----------------------------------------------------------------------------------------
// argv: payloads and the escape hatch
// -----------------------------------------------------------------------------------------

#[test]
fn every_fake_payload_value_reaches_the_argv_where_the_schema_keeps_one() {
    // The clearest argv advantage over the TOML schema: the flags are repeatable, so nothing has
    // to be projected away and `dropped` stays empty.
    let payloads = FakePayloads {
        tls: vec![
            FakePayload::Asset {
                asset: asset("first.bin"),
            },
            FakePayload::Asset {
                asset: asset("last.bin"),
            },
        ],
        unknown: vec![FakePayload::Asset {
            asset: asset("mystery.bin"),
        }],
        ..FakePayloads::default()
    };
    let spec = spec_of(vec![fake_op(payloads)]);
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    for expected in [
        "--dpi-desync-fake-tls=first.bin",
        "--dpi-desync-fake-tls=last.bin",
        "--dpi-desync-fake-unknown=mystery.bin",
    ] {
        assert!(
            argv.contains(&expected.to_owned()),
            "{expected} missing: {argv:?}"
        );
    }

    let compiled = compile(&spec, CompileTarget::NfqwsArgv).expect("compile");
    assert!(
        compiled.is_lossless(),
        "argv has no narrower schema to project onto: {:?}",
        compiled.dropped()
    );
}

#[test]
fn synack_survives_as_a_mode_on_argv_where_zapretd_refuses_the_op() {
    // `neko-import` preserves `synack` through the `Unknown` escape hatch because IR v1 has no
    // variant for it. The TOML backend must refuse that op; argv can honour it, because `synack`
    // is an ordinary entry in `desync_mode_from_string`. This is the escape hatch doing its job.
    let spec = spec_of(vec![Technique::Unknown {
        key: "dpi-desync".to_owned(),
        value: "synack".to_owned(),
    }]);
    assert!(compile(&spec, CompileTarget::ZapretdToml).is_err());

    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert!(argv.contains(&"--dpi-desync=synack".to_owned()), "{argv:?}");
}

#[test]
fn a_desync_escape_hatch_that_is_not_a_mode_is_refused() {
    // Passing an unrecognised mode through would make the engine exit at startup with a message
    // about a flag the user never wrote.
    let error = refusal_of(
        &spec_of(vec![Technique::Unknown {
            key: "dpi-desync".to_owned(),
            value: "frobnicate".to_owned(),
        }]),
        CompileTarget::NfqwsArgv,
    );
    let text = report_text(&error);
    assert!(text.contains("frobnicate"), "{text}");
    assert!(
        text.contains("fakedsplit"),
        "the refusal lists the modes: {text}"
    );
}

#[test]
fn an_unknown_flag_is_passed_through() {
    // The IR says an unknown option must be passed through or reported, never dropped silently.
    let argv = argv_of(
        &spec_of(vec![Technique::Unknown {
            key: "--dpi-desync-frobnicate".to_owned(),
            value: "7".to_owned(),
        }]),
        CompileTarget::NfqwsArgv,
    );
    assert!(
        argv.contains(&"--dpi-desync-frobnicate=7".to_owned()),
        "{argv:?}"
    );
}

#[test]
fn an_unknown_flag_that_collides_with_an_emitted_one_is_refused() {
    // The engine keeps the last occurrence of a single-valued flag, so a pass-through that
    // collides with a compiled one would silently replace it.
    let error = refusal_of(
        &spec_of(vec![
            Technique::WsSize {
                size: 128,
                shift: None,
            },
            Technique::Unknown {
                key: "--wssize".to_owned(),
                value: "64".to_owned(),
            },
        ]),
        CompileTarget::NfqwsArgv,
    );
    assert!(report_text(&error).contains("--wssize"), "{error}");
}

#[test]
fn the_engine_is_never_told_to_use_a_different_fwmark() {
    // The capture rule excludes the bit `nfqws` sets on its own injected packets
    // (`zapret::capture::DESYNC_MARK`), so the rule and the engine have to agree on the value.
    // Nothing in the IR sets it, and the one route that could — the `Unknown` escape hatch — is
    // reported instead of passed through. If this test ever fails, read `capture.rs` first: the
    // exclusion clause and the engine's mark are one decision, not two.
    let spec = spec_of(vec![
        Technique::Multisplit {
            split_pos: vec!["1".to_owned()],
            seqovl: None,
            seqovl_pattern: None,
            any_protocol: false,
        },
        Technique::Unknown {
            key: "--dpi-desync-fwmark".to_owned(),
            value: "0x100".to_owned(),
        },
    ]);
    let CompiledZapretConfig::Argv(compiled) =
        compile(&spec, CompileTarget::NfqwsArgv).expect("compile")
    else {
        panic!("expected an argv");
    };
    assert!(
        !compiled
            .argv
            .iter()
            .any(|arg| arg.to_string_lossy().contains("fwmark")),
        "{:?}",
        compiled.argv
    );
    // And not silently: a strategy that asked for a different mark has to be visible, because
    // the alternative is a strategy that quietly runs with ours and a user who cannot tell.
    assert_eq!(compiled.dropped.len(), 1, "{:?}", compiled.dropped);
    assert!(
        compiled.dropped[0].reason.contains("dpi-desync-fwmark"),
        "{:?}",
        compiled.dropped
    );
    // The rest of the strategy still runs — the drop is a report, not a refusal.
    assert!(
        compiled
            .argv
            .iter()
            .any(|arg| arg.to_string_lossy() == "--dpi-desync=multisplit"),
        "{:?}",
        compiled.argv
    );
}

#[test]
fn no_compiled_argv_ever_carries_the_fwmark_flag() {
    // The IR has no first-class knob for it, so this holds for every strategy the corpus can
    // produce. Asserted over both argv targets because `winws` reads the same flag name, and a
    // second spelling would otherwise be a place the contract could be broken.
    let spec = spec_of(vec![Technique::IpId {
        mode: IpIdMode::Zero,
    }]);
    for target in [CompileTarget::NfqwsArgv, CompileTarget::WinwsArgv] {
        let argv = argv_of(&spec, target);
        assert!(
            !argv.iter().any(|arg| arg.contains("fwmark")),
            "{target:?}: {argv:?}"
        );
    }
}

// -----------------------------------------------------------------------------------------
// argv: conflicts and completeness
// -----------------------------------------------------------------------------------------

#[test]
fn two_ops_disagreeing_on_a_single_valued_flag_are_refused() {
    // `--dpi-desync-repeats` is one flag per profile, so two ops wanting different counts cannot
    // both be honoured. In the corpus they always agree (one flag, spread by `neko-import`), so
    // this only fires for a hand-authored spec — and then it must refuse rather than pick one.
    let error = refusal_of(
        &spec_of(vec![
            Technique::Fake {
                repeats: Some(1),
                fooling: Vec::new(),
                any_protocol: false,
                tls_mod: None,
                badseq_increment: None,
                fake: FakePayloads::default(),
            },
            Technique::FakeKnown { repeats: Some(2) },
        ]),
        CompileTarget::NfqwsArgv,
    );
    assert!(
        report_text(&error).contains("--dpi-desync-repeats"),
        "{error}"
    );
}

#[test]
fn two_ops_agreeing_on_a_single_valued_flag_are_accepted_and_emitted_once() {
    // The other side of that contract: agreement is the normal case and must not be reported.
    let spec = spec_of(vec![
        Technique::Fake {
            repeats: Some(3),
            fooling: Vec::new(),
            any_protocol: false,
            tls_mod: None,
            badseq_increment: None,
            fake: FakePayloads::default(),
        },
        Technique::FakeKnown { repeats: Some(3) },
    ]);
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert_eq!(
        argv.iter()
            .filter(|arg| arg.as_str() == "--dpi-desync-repeats=3")
            .count(),
        1,
        "one flag per profile: {argv:?}"
    );
}

#[test]
fn a_zero_repeat_count_is_refused_because_the_engine_rejects_it() {
    let error = refusal_of(
        &spec_of(vec![Technique::FakeKnown { repeats: Some(0) }]),
        CompileTarget::NfqwsArgv,
    );
    assert!(report_text(&error).contains("at least 1"), "{error}");
}

#[test]
fn block_and_tlsrec_have_no_argv_spelling() {
    // `block` is a firewall drop, not a desync mode, and `tlsrec` is a tpws feature that
    // `nfq/desync.h` does not know. Both are registered zapretd ops, so the two backends
    // genuinely differ here.
    for technique in [Technique::Block, Technique::TlsRec] {
        assert!(
            compile(
                &spec_of(vec![technique.clone()]),
                CompileTarget::ZapretdToml
            )
            .is_ok(),
            "{technique:?} is a registered zapretd op"
        );
        let error = refusal_of(&spec_of(vec![technique.clone()]), CompileTarget::NfqwsArgv);
        assert!(
            report_text(&error).contains("zapretd backend"),
            "{technique:?}: {error}"
        );
    }
}

#[test]
fn every_single_valued_flag_the_emitter_can_set_reaches_the_argv() {
    // `emit_flags` iterates two ordered lists — `ONCE_FLAG_ORDER` before the fakes and
    // `AFTER_FAKES_FLAG_ORDER` after them — so a knob that set a flag missing from both would be
    // dropped from the argv with no warning. This drives every knob the emitter knows about and
    // asserts each flag comes out of whichever list owns it, which is what makes the lists
    // trustworthy rather than decorative. It is driven by the IR's variants, not by the lists,
    // so adding a knob without extending one of them fails here.
    let ops = vec![
        Technique::Fake {
            repeats: Some(3),
            fooling: vec![Fooling::BadSeq],
            any_protocol: false,
            tls_mod: Some("rnd".to_owned()),
            badseq_increment: Some(1),
            fake: FakePayloads::default(),
        },
        Technique::FakedSplit {
            repeats: Some(3),
            fooling: vec![Fooling::BadSeq],
            any_protocol: false,
            badseq_increment: Some(1),
            pattern: Some(FakePayload::Literal {
                bytes: "0x00".to_owned(),
            }),
            split_pos: vec!["1".to_owned()],
        },
        Technique::HostFakeSplit {
            repeats: Some(3),
            fooling: vec![Fooling::BadSeq],
            any_protocol: false,
            host_mod: Some("host=1".to_owned()),
        },
        Technique::Multisplit {
            split_pos: vec!["1".to_owned()],
            seqovl: Some(4),
            seqovl_pattern: Some(asset("pattern.bin")),
            any_protocol: false,
        },
        Technique::WsSize {
            size: 128,
            shift: Some(6),
        },
        Technique::IpId {
            mode: IpIdMode::Seq,
        },
        // Carries a fooling mode on purpose: `--dup-fooling` is only emitted when there is one,
        // so an op without it would let the flag go unasserted and the list go unguarded.
        Technique::Dup {
            repeats: 2,
            cutoff: Some("n3".to_owned()),
            fooling: vec![Fooling::BadSeq],
        },
    ];
    let argv = argv_of(&spec_of(ops), CompileTarget::NfqwsArgv);
    let names = flag_names(&argv);
    for flag in ONCE_FLAG_ORDER.iter().chain(AFTER_FAKES_FLAG_ORDER) {
        assert!(
            names.contains(flag),
            "{flag} never reached the argv: {argv:?}"
        );
    }
    assert!(
        argv.contains(&"--wssize=128:6".to_owned()),
        "the scale travels with the size: {argv:?}"
    );
    // The values, not just the names: a `--dup` that emitted but lost its cutoff would pass the
    // loop above and still change what the engine does.
    assert!(
        argv.contains(&"--dup=2".to_owned()) && argv.contains(&"--dup-cutoff=n3".to_owned()),
        "the repeat count and the cutoff both travel: {argv:?}"
    );
}

#[test]
fn the_tls_mod_is_emitted_after_the_fakes_it_modifies() {
    // `--dpi-desync-fake-tls-mod` is **positional** in `nfqws`, not a profile setting.
    // `nfq/nfqws.c:3043` rewrites `tls_fake_last` — the blob the *preceding*
    // `--dpi-desync-fake-tls` loaded — and `:3028` gives every later blob that same mod. Emitted
    // among the profile-level flags (where a setting belongs) it therefore landed on *every*
    // blob, and a preset that keeps a four-byte literal beside a real ClientHello died in
    // `onetime_tls_mod` (`:1529`, `IsTLSClientHello` on `0x0F0F0E0F`) with `could not mod tls`
    // at `:3519`. Measured: 11 catalog rows, iteration 70.
    let spec = spec_of(vec![Technique::Fake {
        repeats: None,
        fooling: vec![Fooling::BadSum],
        any_protocol: false,
        tls_mod: Some("rnd,dupsid".to_owned()),
        badseq_increment: None,
        fake: FakePayloads {
            tls: vec![
                FakePayload::Asset {
                    asset: asset("tls_clienthello_www_google_com.bin"),
                },
                FakePayload::Literal {
                    bytes: "0x0F0F0E0F".to_owned(),
                },
            ],
            ..FakePayloads::default()
        },
    }]);
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    let mod_at = argv
        .iter()
        .position(|arg| arg == "--dpi-desync-fake-tls-mod=rnd,dupsid")
        .unwrap_or_else(|| panic!("the mod never reached the argv: {argv:?}"));
    let last_fake = argv
        .iter()
        .rposition(|arg| arg.starts_with("--dpi-desync-fake-tls="))
        .unwrap_or_else(|| panic!("the spec's tls fakes never reached the argv: {argv:?}"));
    assert!(
        mod_at > last_fake,
        "the mod binds to the blob before it, so it must follow every fake: {argv:?}"
    );
    assert_eq!(
        argv.iter()
            .filter(|arg| arg.starts_with("--dpi-desync-fake-tls-mod"))
            .count(),
        1,
        "the engine keeps one mod per profile: {argv:?}"
    );
}

#[test]
fn the_tls_mod_survives_a_profile_with_no_explicit_fake() {
    // `dp_fake_defaults` (`nfq/params.c:245`) builds the default ClientHello *after* argv
    // parsing and copies `tls_mod_last` into it, which is what makes the `FAKE TLS AUTO` family
    // work. Emitting the mod after the fakes must therefore not make it conditional on one being
    // present — there is nothing to follow, and the flag still has to go out.
    let spec = spec_of(vec![Technique::Fake {
        repeats: None,
        fooling: Vec::new(),
        any_protocol: false,
        tls_mod: Some("rnd".to_owned()),
        badseq_increment: None,
        fake: FakePayloads::default(),
    }]);
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert!(
        argv.iter()
            .any(|arg| arg == "--dpi-desync-fake-tls-mod=rnd"),
        "the default ClientHello inherits the mod: {argv:?}"
    );
    assert!(
        !argv
            .iter()
            .any(|arg| arg.starts_with("--dpi-desync-fake-tls=")),
        "the default blob is the engine's, not ours: {argv:?}"
    );
}

#[test]
fn the_any_protocol_flag_is_emitted_once_per_profile() {
    let spec = spec_of(vec![
        Technique::IpId {
            mode: IpIdMode::Zero,
        },
        Technique::Fake {
            repeats: None,
            fooling: Vec::new(),
            any_protocol: true,
            tls_mod: None,
            badseq_increment: None,
            fake: FakePayloads::default(),
        },
    ]);
    let argv = argv_of(&spec, CompileTarget::NfqwsArgv);
    assert_eq!(
        argv.iter()
            .filter(|arg| arg.as_str() == "--dpi-desync-any-protocol=1")
            .count(),
        1,
        "the engine reads it once per profile: {argv:?}"
    );
}

#[test]
fn compiling_an_argv_is_deterministic() {
    let spec = spec_of(vec![
        Technique::Multisplit {
            split_pos: vec!["1".to_owned()],
            seqovl: Some(4),
            seqovl_pattern: None,
            any_protocol: true,
        },
        Technique::Unknown {
            key: "--dpi-desync-frobnicate".to_owned(),
            value: "7".to_owned(),
        },
    ]);
    assert_eq!(
        argv_of(&spec, CompileTarget::NfqwsArgv),
        argv_of(&spec, CompileTarget::NfqwsArgv)
    );
}

#[test]
fn the_argv_carries_no_program_name_and_no_process_flags() {
    // The compiler renders the *strategy*; the supervisor prepends the binary and the
    // process-level flags (`--qnum`, `--daemon`, `--user`) it owns. Mixing them here would make
    // the compiler depend on where the engine was installed.
    let argv = argv_of(&spec_of(vec![Technique::Tamper]), CompileTarget::NfqwsArgv);
    assert!(
        argv.iter().all(|arg| arg.starts_with("--")),
        "every element is a strategy flag: {argv:?}"
    );
    for process_flag in ["--qnum", "--daemon", "--pidfile", "--user", "--uid"] {
        assert!(
            !flag_names(&argv).contains(process_flag),
            "{process_flag} belongs to the supervisor: {argv:?}"
        );
    }
}

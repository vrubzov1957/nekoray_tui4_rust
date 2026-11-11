//! Fixtures shared by the zapret import tests.
//!
//! Everything here reads only from `fixtures/zapret/`, which is committed, so the tests are
//! hermetic: no network, no upstream checkout required (handbook §19).

use crate::zapret::assets::InMemoryAssets;
use crate::zapret::batconv::{
    ConvertError, ConvertOptions, ConvertedStrategy, convert, convert_profile,
};
use neko_domain::{
    AssetRef, FakePayload, FakePayloads, FilterSet, Fooling, IpIdMode, PortSpec, Proto,
    StrategyProvenance, Technique, WindowSpec, ZapretProfile, ZapretStrategyId, ZapretStrategySpec,
};
use std::path::{Path, PathBuf};

/// Names `service.bat`'s `load_user_lists` creates empty on first run.
///
/// They are absent from the upstream release, which is what makes them useful: the golden tests use
/// them to prove that a missing asset is reported rather than dropped. The names live in
/// [`crate::zapret::USER_LIST_NAMES`] because the product needs them too — the control layer writes
/// the same three files before converting a release that lacks them.
pub(crate) use crate::zapret::USER_LIST_NAMES;

/// Root of the committed fixture tree.
pub(crate) fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/zapret")
}

/// Contents of `fixtures/zapret/bat/<name>`.
pub(crate) fn bat_source(name: &str) -> String {
    let path = fixture_root().join("bat").join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("could not read {}: {error}", path.display()))
}

/// Upstream display name of a fixture, read from its provenance header.
pub(crate) fn upstream_name(name: &str) -> String {
    bat_source(name)
        .lines()
        .find_map(|line| line.strip_prefix(":: File:"))
        .map_or_else(|| name.to_owned(), |value| value.trim().to_owned())
}

/// The committed payload blobs and list files.
pub(crate) fn fixture_assets() -> InMemoryAssets {
    InMemoryAssets::from_directory(&fixture_root().join("assets")).expect("fixture assets")
}

/// [`fixture_assets`] plus the three user lists `service.bat` would have created empty.
pub(crate) fn golden_assets() -> InMemoryAssets {
    let mut assets = fixture_assets();
    for name in USER_LIST_NAMES {
        assets
            .insert(name, Vec::new())
            .expect("user list name is a plain file name");
    }
    assets
}

/// Convert `fixtures/zapret/bat/<name>` with the golden asset set.
pub(crate) fn convert_fixture(name: &str) -> Result<ConvertedStrategy, ConvertError> {
    let source = bat_source(name);
    let upstream = upstream_name(name);
    let mut assets = golden_assets();
    convert(
        &source,
        &ConvertOptions::new(&upstream, crate::zapret::batconv::FLOWSEAL_TAG),
        &mut assets,
    )
}

/// Contents of `fixtures/zapret/profile/<relative>` — the one-flag-per-line `winws` profile format.
///
/// The argument is a path *relative to* `fixtures/zapret/profile/`, because the corpus is grouped by
/// supplier (`bolvan/`, `zapretgui/`). The grouping is the supplier statement, so the directory has
/// to travel with the file name.
pub(crate) fn profile_source(relative: &str) -> String {
    let path = fixture_root().join("profile").join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("could not read {}: {error}", path.display()))
}

/// Convert `fixtures/zapret/profile/<relative>` with the golden asset set.
///
/// The supplier is read from the directory rather than guessed from the file name: `ZapretGUI`
/// ships presets it wrote beside ones it republished from bol-van, and no naming convention survives
/// a third supplier. This mirrors the z2 pack, whose `FixturePresets::read_preset` also takes the
/// supplier from the subdirectory name, so a fixture cannot pass by being bracketed with a supplier
/// it does not have.
pub(crate) fn convert_profile_fixture(relative: &str) -> Result<ConvertedStrategy, ConvertError> {
    let source = profile_source(relative);
    let file = Path::new(relative)
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_else(|| panic!("{relative} has no file name"));
    let mut assets = golden_assets();
    convert_profile(
        &source,
        &ConvertOptions {
            source: profile_supplier(relative),
            ..ConvertOptions::new(file, crate::zapret::batconv::ZAPRETGUI_TAG)
        },
        &mut assets,
    )
}

/// The supplier a profile fixture is published under, named by the directory that holds it.
///
/// An unknown directory panics rather than falling back: a new supplier is a decision about who
/// wrote a preset, and it must not be able to arrive as a silent default.
pub(crate) fn profile_supplier(relative: &str) -> &'static str {
    let directory = Path::new(relative)
        .parent()
        .and_then(Path::file_name)
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_else(|| panic!("{relative} is not inside a supplier directory"));
    match directory {
        "bolvan" => crate::zapret::batconv::BOLVAN_SOURCE,
        "zapretgui" => crate::zapret::batconv::ZAPRETGUI_SOURCE,
        other => panic!("{other} is not a known supplier directory"),
    }
}

/// Every `<name>.txt` in the raw `winws1` corpus copied from the `ZapretGUI` installer, sorted.
///
/// This is the **unfiltered** installer tree (`21.1.1.7`), not the curated fixture set: it is what
/// the install pipeline actually walks, so a test over it is a test of what a user's machine gets.
pub(crate) fn all_corpus_profiles() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixture_root().join("corpus").join("winws1"))
        .expect("the vendored winws1 corpus")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
        })
        .collect();
    names.sort();
    names
}

/// Convert one corpus profile with the committed asset set.
///
/// The supplier is not part of what this checks — it is decided per file by the pipeline
/// (`--supplier-prefix original_bolvan=bolvan`) and asserted by the control-layer slice — so this
/// passes the corpus' dominant supplier and leaves the naming to that test.
pub(crate) fn convert_corpus_profile(name: &str) -> Result<ConvertedStrategy, ConvertError> {
    let path = fixture_root().join("corpus").join("winws1").join(name);
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("could not read {}: {error}", path.display()));
    let mut assets = fixture_assets();
    convert_profile(
        &source,
        &ConvertOptions {
            source: crate::zapret::batconv::ZAPRETGUI_SOURCE,
            ..ConvertOptions::new(name, crate::zapret::batconv::ZAPRETGUI_TAG)
        },
        &mut assets,
    )
}

/// Every `<supplier>/<name>.txt` fixture under `fixtures/zapret/profile/`, sorted.
///
/// Only files one level down are returned, so a `.txt` dropped loose in `profile/` is invisible
/// here — which is the point: it would have no supplier to be published under.
pub(crate) fn all_profile_fixtures() -> Vec<String> {
    let mut names = Vec::new();
    let root = fixture_root().join("profile");
    for entry in std::fs::read_dir(&root)
        .expect("profile fixture directory")
        .filter_map(Result::ok)
    {
        if !entry.path().is_dir() {
            continue;
        }
        let supplier = entry.file_name().to_string_lossy().into_owned();
        for file in std::fs::read_dir(entry.path())
            .expect("supplier directory")
            .filter_map(Result::ok)
        {
            let name = file.file_name().to_string_lossy().into_owned();
            if Path::new(&name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
            {
                names.push(format!("{supplier}/{name}"));
            }
        }
    }
    names.sort();
    names
}

/// Every `.bat` fixture file name, sorted.
///
/// The extension is matched case-insensitively so a fixture committed as `X.BAT` is still picked up.
pub(crate) fn all_bat_fixtures() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixture_root().join("bat"))
        .expect("bat fixture directory")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("bat"))
        })
        .collect();
    names.sort();
    names
}

/// A deterministic [`AssetRef`] for tests that do not need real bytes.
pub(crate) fn asset(name: &str, seed: u8) -> AssetRef {
    AssetRef {
        sha256: [seed; 32],
        name: name.to_owned(),
        size: 1024,
    }
}

/// A validated [`PortSpec`].
pub(crate) fn port(value: &str) -> PortSpec {
    PortSpec::new(value).expect("valid port spec")
}

/// A rich spec used by the codec round-trip tests.
pub(crate) fn spec_fixture() -> ZapretStrategySpec {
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
        engine: neko_domain::EngineFamily::Nfqws1,
        nfqws2: None,
        engine_compat: Vec::new(),
        ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
    }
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
                    unknown: vec![FakePayload::BuiltIn],
                    unknown_udp: vec![FakePayload::Literal {
                        bytes: "0x00000000".into(),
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
            Technique::WsSize {
                size: 1,
                shift: Some(6),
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

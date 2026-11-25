// Tests extracted from `crates/neko-runtime/src/zapret/assets.rs` (lines 356-801) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::{
    FilterSet, Proto, StrategyProvenance, WindowSpec, ZapretProfile, ZapretStrategyId,
};

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn asset(name: &str, bytes: &[u8]) -> AssetRef {
    AssetRef {
        sha256: digest(bytes),
        name: name.to_owned(),
        size: u64::try_from(bytes.len()).expect("fits"),
    }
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

fn profile(ops: Vec<Technique>) -> ZapretProfile {
    ZapretProfile {
        name: "p1".to_owned(),
        filter: empty_filter(),
        ops,
        cutoff: None,
    }
}

fn spec(profiles: Vec<ZapretProfile>) -> ZapretStrategySpec {
    ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: "probe".to_owned(),
        description: None,
        window: WindowSpec::default(),
        profiles,
        hostlists: Vec::new(),
        payloads: Vec::new(),
        provenance: StrategyProvenance::Manual,
        engine: neko_domain::EngineFamily::Nfqws1,
        nfqws2: None,
        engine_compat: Vec::new(),
        ir_schema_version: neko_domain::zapret::IR_SCHEMA_VERSION,
    }
}

fn fake_payloads(asset: AssetRef) -> FakePayloads {
    FakePayloads {
        tls: vec![FakePayload::Asset { asset }],
        ..FakePayloads::default()
    }
}

/// Materialise exactly what `spec` references, the way the compiler-then-engine pair does: the
/// scan runs first, and the engine is handed the owned list the compiler stored.
fn stage(spec: &ZapretStrategySpec, scratch: &Scratch) -> Result<MaterialisedAssets, PublicError> {
    let assets: Vec<AssetRef> = referenced_assets(spec).into_iter().cloned().collect();
    materialise(&assets, &scratch.store, &scratch.run)
}

/// A scratch pair of directories, removed by the caller.
struct Scratch {
    root: PathBuf,
    store: PathBuf,
    run: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "nekotui-zapret-assets-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let store = root.join("store");
        let run = root.join("run");
        fs::create_dir_all(&store).expect("store dir");
        Self { root, store, run }
    }

    /// Put `bytes` into the store under their digest, the way the importer would.
    fn put(&self, bytes: &[u8]) -> AssetRef {
        let reference = asset("unused", bytes);
        fs::write(self.store.join(reference.store_file_name()), bytes).expect("write store file");
        reference
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn every_position_an_asset_can_hide_in_is_found() {
    // Four filter fields, seven fake-payload lists, `seqovl_pattern` on two techniques, and
    // `FakedSplit`'s pattern. A scan that missed one of these would only fail on a live host —
    // which is exactly how the missing `FakedSplit` arm reached a release.
    let hostlist = asset("host.txt", b"host");
    let exclude = asset("exclude.txt", b"exclude");
    let ipset = asset("set.txt", b"set");
    let ipset_exclude = asset("set-exclude.txt", b"set-exclude");
    let fake = asset("fake.bin", b"fake");
    let seqovl = asset("seqovl.bin", b"seqovl");
    let faked_split = asset("fsplit.bin", b"fsplit");

    let mut with_filter = profile(vec![Technique::Rst { ack: false }]);
    with_filter.filter.hostlist.push(hostlist.clone());
    with_filter.filter.hostlist_exclude.push(exclude.clone());
    with_filter.filter.ipset.push(ipset.clone());
    with_filter.filter.ipset_exclude.push(ipset_exclude.clone());

    let with_fake = profile(vec![Technique::Fake {
        repeats: None,
        fooling: Vec::new(),
        any_protocol: false,
        tls_mod: None,
        badseq_increment: None,
        fake: fake_payloads(fake.clone()),
    }]);

    let multisplit = profile(vec![Technique::Multisplit {
        split_pos: Vec::new(),
        seqovl: Some(1),
        seqovl_pattern: Some(seqovl.clone()),
        any_protocol: false,
    }]);
    let multidisorder = profile(vec![Technique::Multidisorder {
        split_pos: Vec::new(),
        seqovl: Some(1),
        seqovl_pattern: Some(seqovl.clone()),
        any_protocol: false,
    }]);
    let faked_split_op = profile(vec![Technique::FakedSplit {
        repeats: None,
        fooling: Vec::new(),
        any_protocol: false,
        badseq_increment: None,
        pattern: Some(FakePayload::Asset {
            asset: faked_split.clone(),
        }),
        split_pos: Vec::new(),
    }]);

    let mut spec = spec(vec![
        with_filter,
        with_fake,
        multisplit,
        multidisorder,
        faked_split_op,
    ]);
    spec.hostlists.push(hostlist.clone());
    spec.payloads.push(fake.clone());

    let found: Vec<&str> = referenced_assets(&spec)
        .iter()
        .map(|asset| asset.name.as_str())
        .collect();
    // `seqovl.bin` is referenced twice (both techniques) and `host.txt`/`fake.bin` twice (top
    // level and profile level), and each appears once.
    assert_eq!(
        found,
        vec![
            "host.txt",
            "fake.bin",
            "exclude.txt",
            "set.txt",
            "set-exclude.txt",
            "seqovl.bin",
            "fsplit.bin"
        ]
    );
}

/// A zapret2 strategy keeps its blobs and its per-profile filters under `spec.nfqws2`. The walk
/// that only read the zapret (nfqws1) fields returned `spec.hostlists` and nothing else, so every
/// exported bundle named files it did not contain — and zapret2's loader answers a missing
/// hostlist with `exit_clean(1)`, which is a container whose engine is dead on arrival.
#[test]
fn a_zapret2_strategy_contributes_its_blobs_and_its_per_profile_filters() {
    use neko_domain::{Nfqws2Blob, Nfqws2Profile, Nfqws2Program};

    let blob = asset("tls_clienthello_1.bin", b"blob");
    let ipset_exclude = asset("ipset-dns.txt", b"dns");
    let hostlist = asset("list-general.txt", b"general");
    let top = asset("ipset-all.txt", b"all");

    let mut filter = profile(vec![]).filter;
    filter.ipset_exclude.push(ipset_exclude.clone());
    filter.hostlist.push(hostlist.clone());

    let mut spec = spec(Vec::new());
    spec.engine = neko_domain::EngineFamily::Nfqws2;
    spec.hostlists.push(top.clone());
    spec.nfqws2 = Some(Nfqws2Program {
        lua: Vec::new(),
        globals: Vec::new(),
        blobs: vec![
            Nfqws2Blob {
                name: "tls1".to_owned(),
                source: Nfqws2BlobSource::Asset {
                    asset: blob.clone(),
                },
            },
            // A literal blob and an engine-provided one name no file, so neither may appear.
            Nfqws2Blob {
                name: "hex_00".to_owned(),
                source: Nfqws2BlobSource::Hex {
                    hex: "0x00".to_owned(),
                },
            },
            Nfqws2Blob {
                name: "fake_default_http".to_owned(),
                source: Nfqws2BlobSource::Engine,
            },
        ],
        profiles: vec![Nfqws2Profile {
            name: "p1".to_owned(),
            filter,
            steps: Vec::new(),
        }],
    });

    let found: Vec<&str> = referenced_assets(&spec)
        .iter()
        .map(|asset| asset.name.as_str())
        .collect();
    assert_eq!(
        found,
        vec![
            "ipset-all.txt",
            "tls_clienthello_1.bin",
            "list-general.txt",
            "ipset-dns.txt"
        ],
        "the top-level hostlist, the file-backed blob, and both per-profile filter assets"
    );
}

#[test]
fn a_strategy_with_no_assets_yields_nothing_to_materialise() {
    let scratch = Scratch::new("empty");
    let spec = spec(vec![profile(vec![Technique::Rst { ack: false }])]);
    assert!(referenced_assets(&spec).is_empty());
    let result = stage(&spec, &scratch).expect("materialise");
    assert!(result.is_empty());
    assert_eq!(result.len(), 0);
    assert!(result.names().is_empty());
    // The run directory still has to exist: the engine is launched with it as its CWD.
    assert!(scratch.run.is_dir());
}

#[test]
fn assets_are_written_under_the_name_the_configuration_refers_to() {
    let scratch = Scratch::new("write");
    let bytes = b"1.2.3.4\n";
    let hostlist = scratch.put(bytes);
    let mut spec = spec(vec![profile(vec![Technique::Rst { ack: false }])]);
    let mut named = hostlist.clone();
    named.name = "list-general.txt".to_owned();
    spec.profiles[0].filter.hostlist.push(named.clone());

    let result = stage(&spec, &scratch).expect("materialise");
    assert_eq!(result.names(), vec!["list-general.txt"]);
    assert_eq!(result.files()[0].sha256, named.sha256);
    assert_eq!(
        result.files()[0].bytes,
        u64::try_from(bytes.len()).expect("fits")
    );
    // The destination is named after the asset, not after its digest — that is the whole point,
    // because the engine opens it by the name the strategy wrote.
    let written = fs::read(scratch.run.join("list-general.txt")).expect("read back");
    assert_eq!(written, bytes);
    assert_eq!(
        destination(&scratch.run, &named),
        scratch.run.join("list-general.txt")
    );
}

#[test]
fn a_missing_asset_is_the_asset_error_and_not_a_partial_activation() {
    let scratch = Scratch::new("missing");
    let absent = asset("absent.bin", b"never stored");
    let mut spec = spec(vec![profile(vec![Technique::Rst { ack: false }])]);
    spec.profiles[0].filter.hostlist.push(absent);

    let error = stage(&spec, &scratch).expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::ZapretAssetMissing);
    assert!(error.message.contains("absent.bin"), "{error:?}");
    // Nothing was written: the failure is total, not partial.
    assert!(result_is_empty(&scratch.run));
}

#[test]
fn bytes_that_do_not_hash_to_their_digest_never_reach_the_run_directory() {
    let scratch = Scratch::new("corrupt");
    let reference = scratch.put(b"the real bytes");
    // Overwrite the store file, keeping the name the digest addresses.
    fs::write(scratch.store.join(reference.store_file_name()), b"tampered").expect("tamper");

    let mut spec = spec(vec![profile(vec![Technique::Rst { ack: false }])]);
    spec.profiles[0].filter.hostlist.push(reference);
    let error = stage(&spec, &scratch).expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::ZapretAssetMissing);
    assert!(
        error
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("addressed as"))
    );
    assert!(result_is_empty(&scratch.run));
}

#[test]
fn a_traversing_name_is_refused_before_anything_is_written() {
    let scratch = Scratch::new("traversal");
    let stored = scratch.put(b"payload");
    let mut escaping = stored.clone();
    escaping.name = "../../escaped.txt".to_owned();
    let mut spec = spec(vec![profile(vec![Technique::Rst { ack: false }])]);
    spec.profiles[0].filter.hostlist.push(escaping);

    let error = stage(&spec, &scratch).expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    // The proof that nothing escaped: the file does not exist anywhere above the run directory.
    assert!(!scratch.root.join("escaped.txt").exists());
    assert!(!scratch.run.join("../../escaped.txt").exists());
}

#[test]
fn two_different_assets_cannot_share_one_name() {
    let scratch = Scratch::new("collision");
    let first = scratch.put(b"first");
    let second = scratch.put(b"second");
    let mut a = first.clone();
    a.name = "list.txt".to_owned();
    let mut b = second.clone();
    b.name = "list.txt".to_owned();

    let mut spec = spec(vec![profile(vec![Technique::Rst { ack: false }])]);
    spec.profiles[0].filter.hostlist.push(a);
    spec.profiles[0].filter.hostlist_exclude.push(b);

    let error = stage(&spec, &scratch).expect_err("must refuse");
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    assert!(error.message.contains("both named"), "{error:?}");
}

#[test]
fn the_same_asset_referenced_twice_is_written_once_and_a_second_pass_changes_nothing() {
    let scratch = Scratch::new("idempotent");
    let stored = scratch.put(b"shared bytes");
    let mut named = stored.clone();
    named.name = "shared.txt".to_owned();

    let mut spec = spec(vec![
        profile(vec![Technique::Rst { ack: false }]),
        profile(vec![Technique::Block]),
    ]);
    spec.profiles[0].filter.hostlist.push(named.clone());
    spec.profiles[1].filter.ipset.push(named.clone());

    let first = stage(&spec, &scratch).expect("first pass");
    assert_eq!(first.names(), vec!["shared.txt"]);
    let before = fs::read(scratch.run.join("shared.txt")).expect("read");

    let second = stage(&spec, &scratch).expect("second pass");
    assert_eq!(second, first, "a second pass reports the same files");
    assert_eq!(
        fs::read(scratch.run.join("shared.txt")).expect("read"),
        before
    );
}

#[test]
fn a_stale_file_from_an_earlier_strategy_is_overwritten_not_left_behind() {
    // The run directory is shared across activations, so the same name can mean different bytes
    // on the next strategy. Reusing the old file would run the wrong hostlist.
    let scratch = Scratch::new("stale");
    fs::create_dir_all(&scratch.run).expect("run dir");
    fs::write(scratch.run.join("list.txt"), b"stale contents").expect("plant stale file");

    let stored = scratch.put(b"fresh contents");
    let mut named = stored.clone();
    named.name = "list.txt".to_owned();
    let mut spec = spec(vec![profile(vec![Technique::Rst { ack: false }])]);
    spec.profiles[0].filter.hostlist.push(named);

    stage(&spec, &scratch).expect("materialise");
    assert_eq!(
        fs::read(scratch.run.join("list.txt")).expect("read"),
        b"fresh contents"
    );
}

#[test]
fn a_literal_or_builtin_fake_contributes_no_file() {
    let scratch = Scratch::new("literal");
    let spec = spec(vec![profile(vec![Technique::Fake {
        repeats: None,
        fooling: Vec::new(),
        any_protocol: false,
        tls_mod: None,
        badseq_increment: None,
        fake: FakePayloads {
            tls: vec![
                FakePayload::BuiltIn,
                FakePayload::Literal {
                    bytes: "0x00000000".to_owned(),
                },
            ],
            ..FakePayloads::default()
        },
    }])]);
    assert!(referenced_assets(&spec).is_empty());
    let result = stage(&spec, &scratch).expect("materialise");
    assert!(result.is_empty());
}

/// `true` when `dir` holds no entries at all.
fn result_is_empty(dir: &Path) -> bool {
    if !dir.exists() {
        return true;
    }
    fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

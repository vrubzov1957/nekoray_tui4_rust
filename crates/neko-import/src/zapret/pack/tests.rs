// Tests extracted from `crates/neko-import/src/zapret/pack.rs` (lines 1054-1616) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::zapret::assets::InMemoryAssets;
use base64::Engine as _;
use neko_domain::Nfqws2Step;
use std::collections::HashMap;

/// The pinned Lua index, as a test sees it: the names this pack is allowed to call.
struct TestIndex {
    functions: BTreeMap<String, LuaModuleKind>,
}

impl TestIndex {
    fn new(entries: &[(&str, LuaModuleKind)]) -> Self {
        Self {
            functions: entries
                .iter()
                .map(|(name, kind)| ((*name).to_owned(), *kind))
                .collect(),
        }
    }

    /// The index a real build has: the handful of runtime names the corpus uses.
    fn runtime() -> Self {
        Self::new(&[
            ("send", LuaModuleKind::Runtime),
            ("syndata", LuaModuleKind::Runtime),
            ("fake", LuaModuleKind::Runtime),
            ("multidisorder", LuaModuleKind::Runtime),
            ("hostfakesplit", LuaModuleKind::Runtime),
            ("circular_write", LuaModuleKind::Runtime),
            ("pcap_write", LuaModuleKind::Debug),
        ])
    }
}

impl LuaIndex for TestIndex {
    fn module_of(&self, function: &str) -> Option<LuaModuleKind> {
        self.functions.get(function).copied()
    }

    fn compat_ver(&self) -> u32 {
        6
    }

    fn lua_version(&self) -> String {
        "1.0.5.2".to_owned()
    }
}

/// A source tree in memory, keyed the way [`PresetStore`] asks for it.
#[derive(Default)]
struct TestPresets {
    files: HashMap<String, String>,
}

impl TestPresets {
    fn with(mut self, name: &str, text: &str) -> Self {
        self.files.insert(name.to_owned(), text.to_owned());
        self
    }
}

impl PresetStore for TestPresets {
    fn read_preset(&mut self, _source: &str, name: &str) -> Result<String, PublicError> {
        self.files.get(name).cloned().ok_or_else(|| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                format!("preset {name:?} is not in the pinned corpus"),
            )
        })
    }
}

/// A preset that passes every gate, with `body` appended to its one profile.
fn preset(body: &str) -> String {
    format!("--wf-tcp-out=443\n--name=p\n--filter-tcp=443\n--out-range=-d8\n{body}\n")
}

/// The default line, so a test that only changes one thing can say so.
const OK: &str = "--lua-desync=send:repeats=2";

fn entry(name: &str) -> CuratedEntry {
    entry_with_display(name, None)
}

fn entry_with_display(name: &str, display: Option<&str>) -> CuratedEntry {
    let source = z2preset::PresetSource {
        source: "flowseal".to_owned(),
        engine: "z2".to_owned(),
        upstream_name: name.to_owned(),
        upstream_ref: String::new(),
        license: String::new(),
        display_override: display.map(str::to_owned),
    };
    CuratedEntry {
        source: "flowseal".to_owned(),
        engine: "z2".to_owned(),
        name: name.to_owned(),
        slug: source.slug(),
        sort: 1010,
        label: "flowseal".to_owned(),
        lua: None,
        display: display.map(str::to_owned),
    }
}

fn curated(entries: Vec<CuratedEntry>) -> CuratedPack {
    CuratedPack {
        pack_id: "2026.10.6".to_owned(),
        bands: BTreeMap::from([("flowseal-z2".to_owned(), [1000, 1999])]),
        source: PackSource {
            repo: "https://example.invalid/corpus.git".to_owned(),
            commit: "7d5aec1".to_owned(),
            license: "MIT".to_owned(),
        },
        strategy: entries,
    }
}

/// Build one strategy from `text` against the runtime index.
fn build_one(text: &str, assets: &[(&str, &[u8])]) -> Result<PackBuild, PublicError> {
    build_one_named("general ALT", text, assets)
}

fn build_one_named(
    name: &str,
    text: &str,
    assets: &[(&str, &[u8])],
) -> Result<PackBuild, PublicError> {
    build_one_named_displayed(name, None, text, assets)
}

fn build_one_named_displayed(
    name: &str,
    display: Option<&str>,
    text: &str,
    assets: &[(&str, &[u8])],
) -> Result<PackBuild, PublicError> {
    let mut assets = {
        let mut table = InMemoryAssets::new();
        for (asset, bytes) in assets {
            table.insert(asset, bytes.to_vec()).expect("insert");
        }
        table
    };
    let mut presets = TestPresets::default().with(name, text);
    build(
        &curated(vec![entry_with_display(name, display)]),
        &mut presets,
        &mut assets,
        &TestIndex::runtime(),
    )
}

/// The `detail` of a refusal, which is where the gate and the reason live.
fn detail(error: &PublicError) -> String {
    format!(
        "{}: {}",
        error.message,
        error.detail.clone().unwrap_or_default()
    )
}

fn assert_refused(result: Result<PackBuild, PublicError>, gate: &str, fragment: &str) {
    let error = result.expect_err("the pack must refuse this entry");
    let text = detail(&error);
    assert!(
        text.contains(gate),
        "the refusal names the gate {gate}: {text}"
    );
    assert!(
        text.contains(fragment),
        "the refusal explains itself ({fragment:?}): {text}"
    );
}

/// G2 — a function the pinned Lua does not define.
///
/// This is the gate that refuses netzapret's `Universal V5–V11`: they call
/// `hostfakesplit_multi`, which lives in that project's own `custom_funcs.lua` and nowhere in the
/// Lua this build pins. The failure is a refusal rather than an exclusion because the fix is a pin
/// (or a strategy that does not call it), not a missing file.
#[test]
fn g2_refuses_a_function_the_pinned_lua_does_not_define() {
    assert_refused(
        build_one(&preset("--lua-desync=hostfakesplit_multi:hosts=a.com"), &[]),
        "G2",
        "hostfakesplit_multi",
    );
}

/// G2 — a function that exists but in a debug module.
#[test]
fn g2_refuses_a_debug_module_function() {
    assert_refused(
        build_one(&preset("--lua-desync=pcap_write"), &[]),
        "G2",
        "debug module",
    );
}

/// G2, second half — a blob only `lua/custom_funcs.lua` creates.
///
/// The gate reports it as a G2 failure rather than a missing asset, because the file that names it
/// is not in the image at all: the strategy would start an engine whose Lua has no such global.
#[test]
fn g2_refuses_a_blob_only_custom_funcs_defines() {
    assert_refused(
        build_one(&preset("--lua-desync=fake:blob=fake_zero64:repeats=2"), &[]),
        "G2",
        "fake_zero64",
    );
}

/// G3 — an inbound *window* of its own, which a single port set cannot carry.
#[test]
fn g3_refuses_an_inbound_window() {
    let text = format!("--wf-tcp-in=443\n{}", preset(OK));
    assert_refused(build_one(&text, &[]), "G3", "inbound");
}

/// G3 — `--in-range` other than `x` is **accepted**, and it turns the inbound half of the
/// capture on.
///
/// This is the gate that used to refuse the vendored `bobr` strategy. It refused for a reason
/// that has stopped being true: the IR now carries the direction (`WindowSpec::inbound`) and the
/// capture renders a second chain from it. The assertion is therefore about the *window*, not
/// about the build succeeding — a gate that let the strategy through but left `inbound` false
/// would install a watchdog that resets every healthy connection three seconds in.
#[test]
fn g3_accepts_a_directed_in_range_and_records_the_direction() {
    let text = preset(OK).replace("--out-range=-d8", "--in-range=-d8\n--out-range=-d8");
    let built = build_one(&text, &[]).expect("a directed --in-range is expressible now");
    let spec = &built.strategies[0].spec;
    assert!(spec.window.inbound, "{:?}", spec.window);
    // The step survives as well: the direction is the engine's filter, the window only decides
    // which packets reach it, and a build that set the flag while dropping the step would steer
    // inbound traffic into a profile that cannot use it.
    let program = spec.nfqws2.as_ref().expect("a program");
    assert!(
        program.profiles.iter().any(|profile| profile
            .steps
            .iter()
            .any(|step| matches!(step, Nfqws2Step::InRange { .. }))),
        "{program:?}"
    );
}

/// The default stays outbound-only, so no existing strategy silently gains a second chain.
#[test]
fn a_preset_without_a_directed_in_range_stays_outbound_only() {
    let built = build_one(&preset(OK), &[]).expect("builds");
    assert!(!built.strategies[0].spec.window.inbound);
}

/// G3 — the `circular` orchestrator, excluded in the MVP by §3.2.
#[test]
fn g3_refuses_a_circular_orchestrator() {
    let text = preset("--lua-desync=circular_write:repeats=2");
    assert_refused(build_one(&text, &[]), "G3", "circular");
}

/// G4 — the widest failure in every corpus: the «game filter» window.
///
/// `--wf-tcp-out=80,443-65535` is 65 094 ports, and the cap is [`MAX_WINDOW_PORTS`]. Fifteen of
/// netzapret's seventeen presets fail exactly here once G2 is set aside.
#[test]
fn g4_refuses_a_window_wider_than_the_cap() {
    let text = "--wf-tcp-out=80,443-65535\n--name=p\n--filter-tcp=443\n--out-range=-d8\n--lua-desync=send:repeats=2\n";
    assert_refused(build_one(text, &[]), "G4", "65094 ports");
}

/// G4 — a preset with no capture window at all, which would capture nothing.
#[test]
fn g4_refuses_a_preset_with_no_window() {
    let text = "--name=p\n--filter-tcp=443\n--out-range=-d8\n--lua-desync=send:repeats=2\n";
    assert_refused(build_one(text, &[]), "G4", "no --wf-tcp-out");
}

/// G5 — the slug is derived, not typed.
///
/// A curator who renames the strategy and forgets the slug, or the other way round, would change
/// a stored strategy's identity (§10.5 reconciles by slug) without changing anything a user sees.
#[test]
fn g5_refuses_a_slug_that_is_not_derived_from_the_name() {
    let mut entries = vec![entry("general ALT")];
    entries[0].slug = "something-else".to_owned();
    let mut presets = TestPresets::default().with("general ALT", &preset(OK));
    let mut assets = InMemoryAssets::new();
    let error = build(
        &curated(entries),
        &mut presets,
        &mut assets,
        &TestIndex::runtime(),
    )
    .expect_err("a slug that does not match its own name is refused");
    assert!(detail(&error).contains("flowseal-z2-general-alt"));
}

/// G5 — two allowlist entries cannot be one strategy.
#[test]
fn g5_refuses_a_duplicate_slug() {
    let entries = vec![entry("general ALT"), entry("general ALT")];
    let mut presets = TestPresets::default().with("general ALT", &preset(OK));
    let mut assets = InMemoryAssets::new();
    let error = build(
        &curated(entries),
        &mut presets,
        &mut assets,
        &TestIndex::runtime(),
    )
    .expect_err("the same slug twice is refused");
    assert!(detail(&error).contains("appears twice"));
}

/// A curated `display` is the name the row carries, and the slug is untouched by it.
///
/// The two halves are one decision: seventeen upstream names ship once per engine, so the name has
/// to be able to say *which* one — while the slug, which is what a reinstall reconciles on, must
/// not move when a curator makes a name prettier. A rename that moved the slug would write a
/// second row beside the one already installed, and the catalog would grow a twin per release.
#[test]
fn a_curated_display_name_is_what_the_row_is_called() {
    let pack = build_one_named_displayed(
        "general ALT11",
        Some("general ALT11 [flowseal\u{b7}z2]"),
        &preset(OK),
        &[],
    )
    .expect("the entry builds");

    let strategy = &pack.strategies[0];
    assert_eq!(strategy.name, "general ALT11 [flowseal\u{b7}z2]");
    assert_eq!(strategy.spec.name, strategy.name, "record and spec agree");
    assert_eq!(
        strategy.slug, "flowseal-z2-general-alt11",
        "the slug is derived from the upstream name and ignores the display override"
    );
}

/// Two rows a user cannot tell apart by name is the defect the `display` field exists to remove.
///
/// A pack that shipped a `display` colliding with another entry's derived name would put the
/// ambiguity straight back — and `zapret_insert` would not notice, because it reconciles on the
/// slug. So the check lives here, where the whole pack is in one hand.
#[test]
fn two_entries_with_one_display_name_are_refused() {
    let entries = vec![
        entry("general ALT"),
        entry_with_display("general ALT11", Some("general ALT [flowseal]")),
    ];
    let mut presets = TestPresets::default()
        .with("general ALT", &preset(OK))
        .with("general ALT11", &preset(OK));
    let mut assets = InMemoryAssets::new();
    let error = build(
        &curated(entries),
        &mut presets,
        &mut assets,
        &TestIndex::runtime(),
    )
    .expect_err("one display name twice is refused");
    assert!(detail(&error).contains("general ALT [flowseal]"));
    assert!(detail(&error).contains("appears twice"));
}

/// The `sort_order` fence posts are data, and an entry outside its own band is refused.
#[test]
fn an_entry_outside_its_band_is_refused() {
    let mut entries = vec![entry("general ALT")];
    entries[0].sort = 500;
    let mut presets = TestPresets::default().with("general ALT", &preset(OK));
    let mut assets = InMemoryAssets::new();
    let error = build(
        &curated(entries),
        &mut presets,
        &mut assets,
        &TestIndex::runtime(),
    )
    .expect_err("500 belongs to the z1 band");
    assert!(detail(&error).contains("outside the 1000-1999 band"));
}

/// G6 — the only gate that **excludes** instead of refusing.
///
/// A strategy whose list does not resolve is reported with the file name and left out of the pack;
/// the rest of the allowlist still ships. That difference is the whole reason `curated.toml` may
/// name more strategies than the pack carries.
#[test]
fn g6_excludes_a_strategy_with_a_missing_asset() {
    let text = preset("--hostlist=lists/netrogat.txt\n--lua-desync=send:repeats=2");
    let build = build_one(&text, &[]).expect("a missing asset excludes rather than fails");
    assert_eq!(build.strategies.len(), 0);
    assert_eq!(build.exclusions.len(), 1);
    assert_eq!(build.exclusions[0].gate, "G6");
    assert_eq!(build.exclusions[0].missing_assets, vec!["netrogat.txt"]);
    assert!(build.exclusion_table().contains("netrogat.txt"));
    assert!(build.absent.is_empty());
}

/// The same strategy ships once its list is in the resolver, and the list becomes an asset line.
#[test]
fn an_excluded_strategy_ships_when_its_asset_resolves() {
    let text = preset("--hostlist=lists/netrogat.txt\n--lua-desync=send:repeats=2");
    let build = build_one(&text, &[("netrogat.txt", b"example.com\n")]).expect("build");
    assert_eq!(build.strategies.len(), 1);
    assert!(build.exclusions.is_empty());
    assert_eq!(build.assets.len(), 1);
    assert_eq!(build.assets[0].name, "netrogat.txt");
    assert_eq!(build.assets[0].kind, "hostlist");
    // The bytes travel with the pack and are checked on the way back out.
    assert_eq!(
        Pack::asset_bytes(&build.assets[0]).expect("decode the asset"),
        b"example.com\n"
    );
}

/// G8 — the allowlist names something the corpus does not hold.
///
/// Silently shipping fewer strategies than the allowlist names is the failure the allowlist exists
/// to prevent, so this is a build failure and the message lists the missing entries.
#[test]
fn g8_fails_when_the_corpus_lacks_an_allowlisted_preset() {
    let mut presets = TestPresets::default();
    let mut assets = InMemoryAssets::new();
    let error = build(
        &curated(vec![entry("general ALT")]),
        &mut presets,
        &mut assets,
        &TestIndex::runtime(),
    )
    .expect_err("an absent preset is not an exclusion");
    let text = detail(&error);
    assert!(text.contains("G8"));
    assert!(text.contains("flowseal-z2-general-alt"));
}

/// An engine-provided blob is never a pack asset.
///
/// `fake_default_tls` is loaded by `nfqws2` itself, so carrying it would be carrying a file nobody
/// opens — and the compiler emits no `--blob=` line for it either.
#[test]
fn an_engine_blob_is_not_packed_as_an_asset() {
    let build = build_one(
        &preset("--lua-desync=fake:blob=fake_default_tls:repeats=2"),
        &[],
    )
    .expect("an engine blob needs no file");
    assert_eq!(build.strategies.len(), 1);
    assert!(
        build.assets.is_empty(),
        "nothing to carry: {:?}",
        build.assets
    );
}

/// A digest is carried once and answers for every name that holds it.
///
/// The corpus is full of byte-identical aliases — measured in the shipped fixtures: 52 blob files,
/// 41 distinct digests, so `fake_quic_2.bin`, `quic_1.bin` and `quic_initial_www_google_com.bin`
/// are one file under three names. Deduplicating by digest is what keeps the pack at 49 assets
/// rather than 60, and it is **safe** only because the catalog is content-addressed: the install
/// writes `assets/<digest>` and the exit materialises every referenced *name* from it. This test
/// pins that invariant at the pack level, where a change to the key would otherwise be invisible.
#[test]
fn one_digest_answers_for_every_name_that_carries_it() {
    let first = preset("--blob=one:@bin/shared.bin\n--lua-desync=fake:blob=one:repeats=2");
    let second = preset("--blob=two:@bin/alias.bin\n--lua-desync=fake:blob=two:repeats=2");
    let mut assets = InMemoryAssets::new();
    assets
        .insert("shared.bin", b"same".to_vec())
        .expect("insert");
    assets
        .insert("alias.bin", b"same".to_vec())
        .expect("insert");
    let mut presets = TestPresets::default().with("a", &first).with("b", &second);
    let build = build(
        &curated(vec![entry("a"), entry("b")]),
        &mut presets,
        &mut assets,
        &TestIndex::runtime(),
    )
    .expect("build");

    assert_eq!(build.assets.len(), 1, "identical bytes are carried once");
    let carried = &build.assets[0];
    // …and every reference in every strategy points at that one digest, which is what the
    // content-addressed catalog keys on.
    for strategy in &build.strategies {
        let program = strategy.spec.nfqws2.as_ref().expect("a program");
        for blob in &program.blobs {
            if let neko_domain::Nfqws2BlobSource::Asset { asset } = &blob.source {
                assert_eq!(hex::encode(asset.sha256), carried.sha256);
            }
        }
    }
}

/// H8/G-C — the same inputs produce the same bytes.
///
/// §22.7 makes this a requirement rather than a nicety, and the one field that could break it was
/// the strategy id: `ZapretStrategyId::new()` is a `UUIDv7` and differs on every run. It is derived
/// from the slug instead, which is why two builds in a row agree byte for byte.
#[test]
fn the_same_inputs_produce_the_same_bytes() {
    let text = preset("--hostlist=lists/netrogat.txt\n--lua-desync=send:repeats=2");
    let assets: &[(&str, &[u8])] = &[("netrogat.txt", b"example.com\n")];
    let first = build_one(&text, assets).expect("first build");
    let second = build_one(&text, assets).expect("second build");
    assert_eq!(first.bytes, second.bytes);
    assert_eq!(first.strategies[0].spec.id, second.strategies[0].spec.id);
}

/// A built pack decodes back to what it held, and a corrupted asset is refused rather than
/// materialised.
#[test]
fn a_pack_round_trips_and_verifies_its_own_assets() {
    let text = preset("--hostlist=lists/netrogat.txt\n--lua-desync=send:repeats=2");
    let build = build_one(&text, &[("netrogat.txt", b"example.com\n")]).expect("build");
    let decoded = Pack::decode(&build.bytes).expect("decode");

    assert_eq!(decoded.header.pack, PACK_NAME);
    assert_eq!(decoded.header.format, PACK_FORMAT);
    assert_eq!(decoded.header.id, "2026.10.6");
    assert_eq!(decoded.header.lua.compat, 6);
    assert_eq!(decoded.header.lua.version, "1.0.5.2");
    assert_eq!(decoded.header.source.commit, "7d5aec1");
    assert_eq!(decoded.strategies.len(), 1);
    assert_eq!(decoded.strategies[0].slug, "flowseal-z2-general-alt");
    assert_eq!(decoded.strategies[0].sort, 1010);
    assert_eq!(decoded.assets.len(), 1);

    // A byte flipped in the carried payload is caught by the digest the line claims.
    let mut tampered = decoded.assets[0].clone();
    tampered.b64 = base64::engine::general_purpose::STANDARD.encode(b"other.com\n");
    let error = Pack::asset_bytes(&tampered).expect_err("a digest mismatch is refused");
    assert!(detail(&error).contains("does not hash to"));
}

/// A pack from a newer format is refused with a message that says what to do. A format is a
/// contract: a pack is a build artifact, so the only reader of an unreadable one is whoever built
/// it.
#[test]
fn a_pack_of_another_format_is_refused() {
    let text = preset(OK);
    let build = build_one(&text, &[]).expect("build");
    let text = String::from_utf8({
        let mut decoder = DeflateDecoder::new(&build.bytes[..]);
        let mut out = String::new();
        decoder.read_to_string(&mut out).expect("inflate");
        out.into_bytes()
    })
    .expect("utf8");
    let bumped = text.replacen("\"format\":1", "\"format\":2", 1);
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bumped.as_bytes()).expect("deflate");
    let bytes = encoder.finish().expect("deflate");
    let error = Pack::decode(&bytes).expect_err("format 2 is not this build's");
    assert!(detail(&error).contains("needs a newer binary"));
}

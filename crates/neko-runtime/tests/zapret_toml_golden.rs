//! Golden parity for the `IR -> TOML` compiler (handbook §19, "parser/golden" layer).
//!
//! The exit criterion of the `zapretd` backend is not "it compiles" but "for a strategy that exists
//! in both corpora, the document we write and the document upstream publishes mean the same thing".
//! Three corpora are pinned and committed, and the third exists only because the first two turned
//! out not to be a matched pair:
//!
//! | Fixture | Source | Role |
//! |---|---|---|
//! | `fixtures/zapret/bat/*.bat` | Flowseal `zapret-discord-youtube` tag `1.10.3`, 22 files | the corpus `neko-import` is tested against |
//! | `fixtures/zapret/bat-parity/*.bat` | Flowseal commit `3b6023c`, 21 files | the corpus the published documents were generated from |
//! | `fixtures/zapret/toml/*.toml` | `naladwepo/zapret-for-mac` tag `v0.2.0`, 22 files | the expected output, produced upstream by `cmd/batconv` |
//!
//! ## Why there are two `.bat` corpora
//!
//! `zapret-for-mac` v0.2.0 does not record which Flowseal revision its `strategies/*.toml` came
//! from, and the pinned tag `1.10.3` is not it. Two measurements establish that, and neither is an
//! assumption:
//!
//! 1. Running upstream's own `cmd/batconv` over the pinned corpus **fails to parse**: it has no
//!    `case` for `--dpi-desync-fake-unknown`, which `a588c78` introduced into 15 of the 22 files.
//!    So `batconv` provably never produced the published documents from this corpus.
//! 2. Running the same unmodified `cmd/batconv` over the upstream tree at `3b6023c` — the parent of
//!    `a588c78` — reproduces **all 21** published documents exactly.
//!
//! So `bat-parity` is the matched pair, and the parity test below is the exhaustive one. The pinned
//! corpus is still compared, because it is the corpus the product actually ships; its three
//! differences are pinned by path and explained, so a future Flowseal refresh cannot quietly turn
//! "known input drift" into "unknown compiler bug".
//!
//! The comparison is structural — both documents are parsed into a `toml::Value` tree — because the
//! criterion is semantic, not textual: key order and formatting are free, a value difference is a
//! failure. `description` is the one key excluded, and it is excluded on purpose: the generated text
//! names a different producer, which the test below pins explicitly so the exclusion cannot hide a
//! real difference later.
//!
//! Nothing here touches the network or a `zapret-for-mac` checkout: every side comes from committed
//! fixtures.

use neko_import::zapret::assets::InMemoryAssets;
use neko_import::zapret::batconv::{ConvertOptions, ConvertedStrategy, FLOWSEAL_TAG, convert};
use neko_runtime::zapret::{CompileTarget, CompiledToml, CompiledZapretConfig, compile};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use toml::Value;

/// Compile for the `zapretd` backend, which is the only target these fixtures pin.
///
/// `compile` returns the whole three-way contract (a payload, the fields the target dropped, and the
/// fields it refused), and reaching into it with a `match` at every call site would bury the
/// comparison under boilerplate. The error is flattened to a `String` rather than kept as a
/// `CompileError` so each call site can prefix its own fixture label — which is what makes a
/// failure say *which* of the 43 fixtures broke.
fn to_toml(spec: &neko_domain::ZapretStrategySpec) -> Result<CompiledToml, String> {
    match compile(spec, CompileTarget::ZapretdToml) {
        Ok(CompiledZapretConfig::Toml(compiled)) => Ok(compiled),
        Ok(other) => Err(format!(
            "the zapretd target must produce a document, got {other:?}"
        )),
        Err(error) => Err(error.to_string()),
    }
}

/// List files `service.bat` creates empty on a first run, so a strategy that names them still
/// resolves. Mirrors `neko_import::zapret::test_support::USER_LIST_NAMES`.
const USER_LIST_NAMES: [&str; 3] = [
    "list-general-user.txt",
    "list-exclude-user.txt",
    "ipset-exclude-user.txt",
];

/// The Flowseal revision `zapret-for-mac` v0.2.0's documents were generated from.
const PARITY_REVISION: &str = "3b6023c";

/// The one Flowseal strategy that `batconv` published without a counterpart at either revision.
const TOML_ONLY: &str = "cloud-gaming";

/// The one Flowseal strategy that exists at tag `1.10.3` but not at `3b6023c`.
const BAT_ONLY: &str = "general-alt13";

/// A published document our output is allowed to differ from, and exactly where.
struct Deviation {
    stem: &'static str,
    /// What the two sides disagree about and which side is right.
    reason: &'static str,
    /// Every leaf path that may differ, in [`leaf_differences`]' spelling.
    paths: &'static [&'static str],
}

/// Differences that exist even on the matched pair: they are converter disagreements, not drift.
const PARITY_DEVIATIONS: &[Deviation] = &[Deviation {
    stem: "general-fake-tls-auto",
    reason: "winws' `!` fake means \"the engine's built-in ClientHello\". `batconv`'s `blobRef` maps \
             it to the empty string because its own `FakeSpec` cannot say that, so it drops the fake; \
             we write `\"!\"`, which `zapretd`'s `LoadFake` resolves to the built-in hello. Ours is \
             the faithful one, and it is deliberately not changed to match",
    paths: &[
        "document.profile[2].ops[0].fake",
        "document.profile[3].ops[0].fake",
        "document.profile[4].ops[0].fake.tls",
        "document.profile[6].ops[0].fake.tls",
        "document.profile[7].ops[0].fake.tls",
    ],
}];

/// Differences that are Flowseal's own edits after `3b6023c`, listed with the commits that made them.
const PINNED_DEVIATIONS: &[Deviation] = &[
    Deviation {
        stem: "general-exp",
        reason: "Flowseal edited this strategy after 3b6023c: 1b8bbbb, e5fde17 (which also renamed \
                 the `quic_initial_4pda.to.bin` blob) and 2dcb574",
        paths: &[
            "document.profile[1].cutoff",
            "document.profile[1].ops[0].any_protocol",
            "document.profile[8].ops[0].fake.unknown_udp[0]",
        ],
    },
    Deviation {
        stem: "general-simple-fake",
        reason: "Flowseal replaced this profile's `fake` with `hostfakesplit` after 3b6023c \
                 (a588c78, 1b8bbbb)",
        paths: &[
            "document.profile[3].ops[0].fake",
            "document.profile[3].ops[0].mod",
            "document.profile[3].ops[0].op",
            "document.profile[3].ops[0].repeats",
        ],
    },
];

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/zapret")
}

/// Slugs of the fixture files with `extension` in `fixtures/zapret/<corpus>`, sorted.
///
/// The extension is a parameter rather than a constant because the same helper lists both `.bat`
/// corpora and the published `.toml` one, and a helper that quietly matched only one suffix would
/// make the caller iterate an empty list instead of failing.
fn corpus_stems(corpus: &str, extension: &str) -> Vec<String> {
    let dir = fixture_root().join(corpus);
    let mut stems: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter_map(|name| {
            name.strip_suffix(extension)
                .map(std::borrow::ToOwned::to_owned)
        })
        .collect();
    stems.sort();
    stems
}

/// Upstream display name of a `.bat` fixture, read from the provenance header `neko-import` uses.
fn upstream_name(source: &str) -> String {
    source
        .lines()
        .find_map(|line| line.strip_prefix(":: File:"))
        .map(|value| value.trim().to_owned())
        .expect("every committed .bat fixture carries a `:: File:` provenance line")
}

fn convert_fixture(corpus: &str, stem: &str) -> ConvertedStrategy {
    let path = fixture_root().join(corpus).join(format!("{stem}.bat"));
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));

    let mut assets = InMemoryAssets::from_directory(&fixture_root().join("assets"))
        .expect("fixture assets load");
    for name in USER_LIST_NAMES {
        assets
            .insert(name, Vec::new())
            .expect("a user list name is a plain file name");
    }

    let upstream = upstream_name(&source);
    convert(
        &source,
        &ConvertOptions::new(&upstream, FLOWSEAL_TAG),
        &mut assets,
    )
    .unwrap_or_else(|error| panic!("convert {corpus}/{stem}.bat: {error}"))
}

/// The parsed document with the keys the two producers are allowed to disagree about removed:
///
/// * `description` — ours is generated from the provenance, upstream's is its own sentence;
/// * `name` — ours is the display name (`general ALT9 [flowseal]`, ADR-0086) while the reference
///   converter stamps the slug it derives from the file name. The identity a reader sees diverged
///   from the reference *on purpose*; everything else in the document must still match, and the
///   name is pinned on its own by `the_strategy_upstream_never_published_still_compiles`.
fn comparable(text: &str) -> Value {
    let mut value: Value = toml::from_str(text).expect("the document parses as TOML");
    let table = value.as_table_mut().expect("a strategy file is a table");
    table.remove("description");
    table.remove("name");
    value
}

/// Every path at which two documents differ, so a failure names the exact keys rather than dumping
/// two 20-profile trees.
fn leaf_differences(ours: &Value, upstream: &Value, path: &str) -> Vec<String> {
    match (ours, upstream) {
        (Value::Table(a), Value::Table(b)) => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort();
            keys.dedup();
            let mut out = Vec::new();
            for key in keys {
                let child = format!("{path}.{key}");
                match (a.get(key), b.get(key)) {
                    (Some(left), Some(right)) => out.extend(leaf_differences(left, right, &child)),
                    (Some(_), None) | (None, Some(_)) => out.push(child),
                    (None, None) => unreachable!("key came from one of the two maps"),
                }
            }
            out
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return vec![format!("{path} ({} vs {} elements)", a.len(), b.len())];
            }
            let mut out = Vec::new();
            for (index, (left, right)) in a.iter().zip(b).enumerate() {
                out.extend(leaf_differences(left, right, &format!("{path}[{index}]")));
            }
            out
        }
        _ if ours == upstream => Vec::new(),
        _ => vec![path.to_owned()],
    }
}

/// Compare one fixture against its published document, allowing only the listed deviations.
///
/// The tables are passed by reference-in-slice rather than by value because the pinned corpus is
/// governed by two of them at once: the converter disagreement holds at every revision, while the
/// drift entries only hold for the pinned one.
fn assert_parity(corpus: &str, stem: &str, deviations: &[&Deviation]) {
    let converted = convert_fixture(corpus, stem);
    let compiled =
        to_toml(&converted.spec).unwrap_or_else(|error| panic!("compile {corpus}/{stem}: {error}"));

    let published_path = fixture_root().join("toml").join(format!("{stem}.toml"));
    let published = std::fs::read_to_string(&published_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", published_path.display()));

    let ours = comparable(&compiled.toml);
    let upstream = comparable(&published);
    let found: BTreeSet<String> = leaf_differences(&ours, &upstream, "document")
        .into_iter()
        .collect();

    let expected: BTreeSet<String> = deviations
        .iter()
        .find(|deviation| deviation.stem == stem)
        .map(|deviation| {
            assert!(
                !deviation.reason.is_empty(),
                "{corpus}/{stem}: a deviation must say why it exists"
            );
            deviation
                .paths
                .iter()
                .map(|path| (*path).to_owned())
                .collect()
        })
        .unwrap_or_default();

    assert_eq!(
        found, expected,
        "{corpus}/{stem}: the difference from the published document changed\n--- ours ---\n{}",
        compiled.toml
    );
}

#[test]
fn the_parity_corpus_reproduces_the_published_documents() {
    // This is the exhaustive parity test: `bat-parity` is the corpus upstream generated its
    // documents from, so every strategy must match except the one converter disagreement above.
    let stems = corpus_stems("bat-parity", ".bat");
    assert_eq!(
        stems.len(),
        21,
        "Flowseal at {PARITY_REVISION} ships 21 general*.bat plus service.bat"
    );
    let deviations: Vec<&Deviation> = PARITY_DEVIATIONS.iter().collect();
    for stem in &stems {
        assert_parity("bat-parity", stem, &deviations);
    }
}

#[test]
fn the_pinned_corpus_matches_except_where_flowseal_moved_the_input() {
    // The corpus the product actually ships. Eighteen strategies are identical to the published
    // documents; three differ because Flowseal edited them after `3b6023c`, and the paths are pinned
    // so a refresh cannot turn that into an unexplained failure.
    let stems = corpus_stems("bat", ".bat");
    assert_eq!(stems.len(), 22, "Flowseal 1.10.3 ships 22 general*.bat");
    let deviations: Vec<&Deviation> = PARITY_DEVIATIONS.iter().chain(PINNED_DEVIATIONS).collect();
    for stem in &stems {
        if stem == BAT_ONLY {
            continue;
        }
        assert_parity("bat", stem, &deviations);
    }
}

#[test]
fn the_corpora_are_the_shape_they_claim() {
    let pinned = corpus_stems("bat", ".bat");
    let parity = corpus_stems("bat-parity", ".bat");
    let published = corpus_stems("toml", ".toml");
    assert_eq!(
        published.len(),
        22,
        "zapret-for-mac v0.2.0 ships 22 strategies"
    );

    // Every published document has a counterpart at the parity revision, so the parity test is
    // exhaustive and nothing is silently uncovered.
    let covered: BTreeSet<&str> = parity.iter().map(String::as_str).collect();
    let published_set: BTreeSet<&str> = published.iter().map(String::as_str).collect();
    assert_eq!(
        published_set
            .difference(&covered)
            .copied()
            .collect::<Vec<_>>(),
        vec![TOML_ONLY],
        "only {TOML_ONLY} is published without a counterpart at {PARITY_REVISION}"
    );

    // And the pinned corpus is the parity corpus plus one later strategy, which is why comparing it
    // against the published documents needs the deviation table.
    let pinned_set: BTreeSet<&str> = pinned.iter().map(String::as_str).collect();
    assert_eq!(
        pinned_set.difference(&covered).copied().collect::<Vec<_>>(),
        vec![BAT_ONLY],
        "only {BAT_ONLY} is pinned but absent at {PARITY_REVISION}"
    );

    // The two deviation tables are consulted in order, so a stem in both would silently take the
    // first one's paths and the second one's reason would never be checked.
    let parity_listed: BTreeSet<&str> = PARITY_DEVIATIONS.iter().map(|entry| entry.stem).collect();
    let pinned_listed: BTreeSet<&str> = PINNED_DEVIATIONS.iter().map(|entry| entry.stem).collect();
    assert!(
        parity_listed.is_disjoint(&pinned_listed),
        "a strategy is listed in both deviation tables: {:?}",
        parity_listed
            .intersection(&pinned_listed)
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_strategy_upstream_never_published_still_compiles() {
    // `general-alt13.bat` has no published counterpart at either revision, so there is nothing to
    // compare it with — but it still has to produce a document with the right identity and a
    // profile chain, because a strategy the product cannot compile is one it cannot offer.
    let converted = convert_fixture("bat", BAT_ONLY);
    let compiled = to_toml(&converted.spec).expect("compile the pinned-only strategy");

    // Read out of the raw document rather than `comparable`, which drops `name` for parity: this
    // is where the display name itself is pinned.
    let document: Value = toml::from_str(&compiled.toml).expect("the document parses as TOML");
    assert_eq!(
        document.get("name").and_then(Value::as_str),
        Some("general ALT13 [flowseal]"),
        "the compiled name is the display name ADR-0086 derives from the upstream file"
    );
    let value = comparable(&compiled.toml);
    assert_eq!(
        value.get("source").and_then(Value::as_str),
        Some("general (ALT13).bat"),
        "the compiled source is the upstream file name"
    );
    assert_eq!(
        value.get("profile").and_then(Value::as_array).map(Vec::len),
        Some(converted.spec.profiles.len()),
        "every profile survives the projection"
    );
}

#[test]
fn the_description_delta_against_upstream_is_deliberate_and_pinned() {
    // `comparable` removes `description` from both sides, so this test is what stops that exclusion
    // from hiding a real regression: it pins exactly how the two texts differ and why.
    let converted = convert_fixture("bat-parity", "general-alt3");
    let compiled = to_toml(&converted.spec).expect("compile");
    let ours: Value = toml::from_str(&compiled.toml).expect("parse");

    let ours = ours
        .get("description")
        .and_then(Value::as_str)
        .expect("we always write a description");
    assert_eq!(
        ours,
        "Converted from the Flowseal winws strategy \"general (ALT3).bat\" (tag 1.10.3)."
    );

    let published_path = fixture_root().join("toml").join("general-alt3.toml");
    let published = std::fs::read_to_string(&published_path).expect("read the published file");
    let upstream: Value = toml::from_str(&published).expect("parse the published file");
    let upstream = upstream
        .get("description")
        .and_then(Value::as_str)
        .expect("upstream always writes a description");
    assert_eq!(
        upstream,
        "Converted from flowseal's winws strategy \"general (ALT3).bat\"."
    );

    // Both name the same source file; only the producer and the pin differ.
    for text in [ours, upstream] {
        assert!(
            text.contains("\"general (ALT3).bat\""),
            "both descriptions name the upstream file: {text}"
        );
    }
    assert!(ours.contains("tag 1.10.3"), "ours records the pin: {ours}");
}

#[test]
fn the_published_corpus_covers_every_op_the_compiler_emits() {
    // A cheap guard on the corpus itself: if a future refresh drops the only strategy that uses an
    // op, the parity tests silently stop covering that op.
    let mut ops = BTreeSet::new();
    for stem in corpus_stems("toml", ".toml") {
        let path = fixture_root().join("toml").join(format!("{stem}.toml"));
        let text = std::fs::read_to_string(&path).expect("read a published file");
        let value: Value = toml::from_str(&text).expect("parse a published file");
        let Some(profiles) = value.get("profile").and_then(Value::as_array) else {
            continue;
        };
        for profile in profiles {
            let Some(entries) = profile.get("ops").and_then(Value::as_array) else {
                continue;
            };
            for op in entries {
                if let Some(name) = op.get("op").and_then(Value::as_str) {
                    ops.insert(name.to_owned());
                }
            }
        }
    }

    let expected: BTreeSet<String> = [
        "fake",
        "fakedsplit",
        "hostfakesplit",
        "ip_id",
        "multidisorder",
        "multisplit",
        "syndata",
    ]
    .into_iter()
    .map(std::borrow::ToOwned::to_owned)
    .collect();
    assert_eq!(ops, expected, "the published corpus op set changed");
}

#[test]
fn compiling_a_strategy_is_deterministic() {
    // The document is written to a file and handed to a daemon; two compilations of the same spec
    // must not produce two different documents, or every reload looks like a change.
    let spec = convert_fixture("bat", "general-alt11").spec;
    let first = to_toml(&spec).expect("compile");
    let second = to_toml(&spec).expect("compile");
    assert_eq!(first.toml, second.toml);
    assert_eq!(first.dropped, second.dropped);
}

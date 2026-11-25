// Tests extracted from `crates/neko-import/src/zapret/z2preset.rs` (lines 1005-1532) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::zapret::assets::InMemoryAssets;

/// A two-profile preset shaped like the corpus the pack is built from: a preamble of globals,
/// blobs and the capture window, then `--new`-separated profiles named by nobody (the vendored
/// corpus names none of them) or by the upstream.
const GOLDEN: &str = "\
# the mandatory header\n\
--lua-init=@lua/zapret-lib.lua\n\
--lua-init=@lua/zapret-antidpi.lua\n\
--ctrack-disable=0\n\
--ipcache-lifetime=8400\n\
--wf-tcp-out=80,443\n\
--wf-udp-out=443\n\
--wf-raw-part=@windivert.filter/windivert_part.stun.txt\n\
--blob=tls_google:@bin/tls_clienthello_www_google_com.bin\n\
--blob=quic_google:@bin/quic_initial_www_google_com.bin\n\
--blob=fake_default_udp:0x00000000000000000000000000000000\n\
--name=first\n\
--filter-tcp=443\n\
--hostlist=lists/list-test.txt\n\
--out-range=-d8\n\
--lua-desync=hostfakesplit:host=ozon.ru:tcp_ts=-1000:tcp_md5:repeats=4\n\
--new\n\
--name=second\n\
--filter-tcp=80,443\n\
--hostlist=lists/discord.txt\n\
--out-range=-d10\n\
--lua-desync=send:repeats=3\n\
--lua-desync=syndata:blob=tls_google\n";

fn source(name: &str) -> PresetSource {
    PresetSource {
        source: "flowseal".to_owned(),
        engine: "z2".to_owned(),
        upstream_name: name.to_owned(),
        upstream_ref: "https://example.invalid/corpus@7d5aec1".to_owned(),
        license: "MIT".to_owned(),
        display_override: None,
    }
}

/// The two files `GOLDEN` names, and nothing else.
fn assets() -> InMemoryAssets {
    let mut assets = InMemoryAssets::new();
    assets
        .insert("tls_clienthello_www_google_com.bin", b"tls".to_vec())
        .expect("insert");
    assets
        .insert("quic_initial_www_google_com.bin", b"quic".to_vec())
        .expect("insert");
    assets
        .insert("list-test.txt", b"example.com\n".to_vec())
        .expect("insert");
    assets
        .insert("discord.txt", b"discord.com\n".to_vec())
        .expect("insert");
    assets
}

fn parse_golden(name: &str) -> ParsedPreset {
    let source = source(name);
    let provenance = source.provenance("2026.10.6");
    let mut assets = assets();
    parse(GOLDEN, "golden.txt", &source, provenance, &mut assets).expect("the golden parses")
}

/// H1 — a two-profile preset becomes two profiles with their own filters and steps.
#[test]
fn the_golden_becomes_the_ir_its_source_describes() {
    let parsed = parse_golden("golden");
    let program = parsed.spec.nfqws2.as_ref().expect("a zapret2 program");

    assert_eq!(program.profiles.len(), 2);
    assert_eq!(program.profiles[0].name, "first");
    assert_eq!(program.profiles[1].name, "second");

    let first = &program.profiles[0];
    assert_eq!(first.filter.proto, Proto::Tcp);
    assert_eq!(first.filter.ports.len(), 1);
    assert_eq!(first.filter.ports[0].as_str(), "443");
    assert_eq!(first.filter.hostlist.len(), 1);
    assert_eq!(first.filter.hostlist[0].name, "list-test.txt");
    assert_eq!(
        first.steps,
        vec![
            Nfqws2Step::OutRange {
                range: "-d8".to_owned()
            },
            Nfqws2Step::Desync {
                call: Nfqws2Call {
                    func: "hostfakesplit".to_owned(),
                    args: vec![
                        neko_domain::Nfqws2Arg {
                            key: "host".to_owned(),
                            value: Some("ozon.ru".to_owned()),
                        },
                        // A bare key keeps `value: None`, which is how the compiler knows to
                        // re-emit `tcp_md5` without an `=`.
                        neko_domain::Nfqws2Arg {
                            key: "tcp_ts".to_owned(),
                            value: Some("-1000".to_owned()),
                        },
                        neko_domain::Nfqws2Arg {
                            key: "tcp_md5".to_owned(),
                            value: None,
                        },
                        neko_domain::Nfqws2Arg {
                            key: "repeats".to_owned(),
                            value: Some("4".to_owned()),
                        },
                    ],
                }
            },
        ]
    );

    // The second profile's `--lua-desync=syndata:blob=tls_google` is a *reference* to a blob the
    // preamble declared, not a declaration of its own, and it resolves to the same asset.
    let second = &program.profiles[1];
    assert_eq!(second.filter.hostlist[0].name, "discord.txt");
    assert_eq!(second.steps.len(), 3, "out-range, send, syndata");

    // The globals are the preamble's, in the order the source wrote them.
    assert_eq!(
        program.globals,
        vec![
            Nfqws2Global {
                key: Nfqws2GlobalKey::CtrackDisable,
                value: "0".to_owned()
            },
            Nfqws2Global {
                key: Nfqws2GlobalKey::IpcacheLifetime,
                value: "8400".to_owned()
            },
        ]
    );
}

/// H2 — a blob's source is decided by its text: `@bin/…` is an asset, `0x…` is inline hex.
#[test]
fn a_blob_is_an_asset_or_inline_hex() {
    let parsed = parse_golden("blobs");
    let program = parsed.spec.nfqws2.as_ref().expect("a zapret2 program");
    let by_name = |name: &str| {
        program
            .blobs
            .iter()
            .find(|blob| blob.name == name)
            .unwrap_or_else(|| panic!("blob {name} is declared"))
    };

    match &by_name("tls_google").source {
        Nfqws2BlobSource::Asset { asset } => {
            assert_eq!(asset.name, "tls_clienthello_www_google_com.bin");
            assert_eq!(asset.size, 3);
        }
        other => panic!("an `@bin/` blob must be an asset, not {other:?}"),
    }
    match &by_name("fake_default_udp").source {
        Nfqws2BlobSource::Hex { hex } => {
            assert_eq!(hex, "0x00000000000000000000000000000000");
        }
        other => panic!("a `0x` blob must be inline hex, not {other:?}"),
    }
}

/// H2, second half — the requirement list holds the **reachable** blobs only.
///
/// The golden declares `quic_google` and no profile ever names it: only
/// `--lua-desync=syndata:blob=tls_google` reads a blob at all. A corpus declares roughly
/// fifty-five `--blob=` lines and opens eight, so a scan that counted declarations would report a
/// file no strategy reads — and the pack would exclude strategies over assets they never use.
/// This is the measurement `ADR-0081` records (42 declared versus 15 reachable, in `ZapretGUI`'s
/// corpus).
#[test]
fn a_declared_blob_nothing_references_is_not_a_requirement() {
    let requirements = scan(GOLDEN, "golden.txt").expect("the golden scans");
    assert_eq!(
        requirements.blob_files,
        vec!["tls_clienthello_www_google_com.bin".to_owned()],
        "only the blob a desync argument references is needed"
    );
    assert!(
        !requirements
            .blob_files
            .contains(&"quic_initial_www_google_com.bin".to_owned()),
        "`quic_google` is declared and never read; its file is not a requirement"
    );

    // The same shape with an unreachable declaration whose file does not exist anywhere: the scan
    // does not ask for it, so a build cannot be blocked by it.
    let with_unreachable = GOLDEN.replace(
            "--blob=fake_default_udp:0x00000000000000000000000000000000",
            "--blob=fake_default_udp:0x00000000000000000000000000000000\n--blob=unused:@bin/never_read.bin",
        );
    let requirements = scan(&with_unreachable, "golden.txt").expect("the golden scans");
    assert!(
        !requirements
            .blob_files
            .contains(&"never_read.bin".to_owned()),
        "a declared blob no profile reads is not needed"
    );
}

/// H3 — the capture window is the IR's, and the two things the handbook drops are reported as
/// dropped rather than silently swallowed.
#[test]
fn the_window_becomes_the_ir_and_the_dropped_lines_are_named() {
    let parsed = parse_golden("window");
    assert_eq!(parsed.spec.window.tcp.len(), 2, "80 and 443");
    assert_eq!(parsed.spec.window.udp.len(), 1, "443");
    assert_eq!(
        parsed.dropped.len(),
        3,
        "two --lua-init and one --wf-raw-part"
    );
    assert!(
        parsed
            .dropped
            .iter()
            .any(|line| line.contains("wf-raw-part"))
    );
    assert!(parsed.dropped.iter().all(|line| line.contains("line ")));

    // G4 reads the *count of ports*, not the number of tokens: `80,443` is two ports and
    // `443-65535` is 65 093, and a gate that counted tokens would pass both.
    let requirements = scan(GOLDEN, "golden.txt").expect("the golden scans");
    assert_eq!(requirements.window_tcp_ports, 2);
    assert_eq!(requirements.window_udp_ports, 1);
    assert!(!requirements.window_empty);
}

/// H4 — the mandatory `--lua-init` block is not data: the compiler adds the modules the program
/// uses by index, so the preset's own header is dropped and only reported.
#[test]
fn the_lua_initialisation_block_is_dropped() {
    let requirements = scan(GOLDEN, "golden.txt").expect("the golden scans");
    assert_eq!(
        requirements
            .dropped
            .iter()
            .filter(|line| line.contains("lua-init"))
            .count(),
        2
    );
    // …and the functions the preset calls *are* recorded, which is what G2 checks.
    assert_eq!(
        requirements.lua_functions,
        vec![
            "hostfakesplit".to_owned(),
            "send".to_owned(),
            "syndata".to_owned()
        ]
    );
}

/// H5 — the engine's own blob names are not files.
///
/// `fake_default_tls` is loaded by `nfqws2` at start-up and no preset declares it. A scan that
/// treated it as an asset would report a missing file for every strategy in the corpus; a parse
/// that treated it as an undeclared reference would fail V5. Both halves are asserted here.
#[test]
fn an_engine_blob_needs_no_file_and_is_declared_by_the_parser() {
    let text = "\
--wf-tcp-out=443\n\
--name=engine\n\
--filter-tcp=443\n\
--out-range=-d8\n\
--lua-desync=fake:blob=fake_default_tls:repeats=6\n";
    let requirements = scan(text, "engine.txt").expect("scans");
    assert_eq!(
        requirements.engine_blobs,
        vec!["fake_default_tls".to_owned()]
    );
    assert!(requirements.blob_files.is_empty());
    assert!(requirements.lua_defined_blobs.is_empty());

    let source = source("engine");
    let provenance = source.provenance("2026.10.6");
    let mut assets = InMemoryAssets::new();
    let parsed = parse(text, "engine.txt", &source, provenance, &mut assets)
        .expect("an engine blob is not a missing asset");
    let program = parsed.spec.nfqws2.as_ref().expect("a zapret2 program");
    let blob = program
        .blobs
        .iter()
        .find(|blob| blob.name == "fake_default_tls")
        .expect("the parser synthesises the declaration V5 needs");
    assert_eq!(blob.source, Nfqws2BlobSource::Engine);
}

/// H5, second half — a `custom_funcs.lua` global is recorded as a *refusal*, not skipped.
///
/// The module that creates it is not in the image's pinned `lua/`, so a strategy that refers to
/// it would start an engine whose Lua has no such global. The scan records the reference for G2,
/// and the strict parse fails V5 — the two layers the doc comment describes.
#[test]
fn a_lua_defined_blob_is_recorded_and_refused() {
    let text = "\
--wf-tcp-out=443\n\
--name=lua\n\
--filter-tcp=443\n\
--out-range=-d8\n\
--lua-desync=fake:blob=fake_zero64:repeats=6\n";
    let requirements = scan(text, "lua.txt").expect("scans");
    assert_eq!(
        requirements.lua_defined_blobs,
        vec!["fake_zero64".to_owned()]
    );
    assert!(requirements.blob_files.is_empty());
    assert!(requirements.engine_blobs.is_empty());

    let source = source("lua");
    let provenance = source.provenance("2026.10.6");
    let mut assets = InMemoryAssets::new();
    let error = parse(text, "lua.txt", &source, provenance, &mut assets)
        .expect_err("the strict parse must not invent a declaration for it");
    assert!(
        error.to_string().contains("V5"),
        "the refusal names the rule it violates: {error}"
    );
}

/// H6 — a direction the IR cannot express is a requirement the gates can see.
#[test]
fn an_inbound_direction_is_recorded_for_g3() {
    let text = "\
--wf-tcp-out=443\n\
--wf-tcp-in=443\n\
--name=inbound\n\
--filter-tcp=443\n\
--in-range=-d8\n\
--out-range=-d8\n\
--lua-desync=send:repeats=2\n";
    let requirements = scan(text, "inbound.txt").expect("scans");
    assert_eq!(requirements.wf_in, vec!["--wf-tcp-in=443".to_owned()]);
    assert_eq!(requirements.directed_in_range, vec!["-d8".to_owned()]);

    // `--in-range=x` is the one value that means «any», so it is not a direction.
    let neutral = scan(
        &text.replace("--in-range=-d8", "--in-range=x"),
        "inbound.txt",
    )
    .expect("scans");
    assert!(neutral.directed_in_range.is_empty());
}

/// The profile rule: `--new` separates, `--name` does not begin.
///
/// The vendored corpus names none of its profiles, so a parser that required a name would reject
/// all of it — and the IR does need one, so an unnamed profile gets a positional name instead.
#[test]
fn an_unnamed_profile_gets_a_positional_name() {
    let text = "\
--wf-tcp-out=443\n\
--filter-tcp=443\n\
--out-range=-d8\n\
--lua-desync=send:repeats=2\n\
--new\n\
--filter-tcp=80\n\
--out-range=-d8\n\
--lua-desync=send:repeats=2\n";
    let source = source("unnamed");
    let provenance = source.provenance("2026.10.6");
    let mut assets = InMemoryAssets::new();
    let parsed = parse(text, "unnamed.txt", &source, provenance, &mut assets)
        .expect("a preset with no names parses");
    let program = parsed.spec.nfqws2.as_ref().expect("a zapret2 program");
    assert_eq!(
        program
            .profiles
            .iter()
            .map(|profile| profile.name.as_str())
            .collect::<Vec<_>>(),
        vec!["p1", "p2"]
    );
}

/// Two separators in a row — or a leading one — is a blank profile, and a blank profile means the
/// file is not the shape its author thought it was.
#[test]
fn a_stray_separator_is_refused_with_its_line() {
    let error = scan("--wf-tcp-out=443\n--new\n--filter-tcp=443\n", "stray.txt")
        .expect_err("a leading `--new` opens nothing");
    assert_eq!(error.line, 2);
    assert!(error.to_string().contains("two separators in a row"));

    let error = scan("# only comments\n# and nothing else\n", "empty.txt")
        .expect_err("a preset with no profile is not a strategy");
    assert!(error.to_string().contains("no profile"));
}

/// A flag from a newer upstream is a refusal rather than a strategy that quietly does less than
/// its source. `--skip` and `--debug` are real examples, measured in netzapret's corpus.
#[test]
fn an_unknown_flag_is_refused_with_its_line() {
    let error = scan("--wf-tcp-out=443\n--skip=80,443\n", "unknown.txt")
        .expect_err("an unknown flag is not ignorable");
    assert_eq!(error.line, 2);
    assert!(error.to_string().contains("--skip"));
}

/// A curator's display name replaces the derived one — and leaves the slug alone.
///
/// The two halves are one decision. `display_name` is what a user types to address a strategy, so
/// it has to be able to say "the `nfqws2` one" when the same upstream name ships twice. `slug` is
/// the pack's reconciliation key (`ADR-0081`), so if the override moved it, giving a strategy a
/// prettier name would orphan the row the previous install wrote and write a second one beside it.
#[test]
fn a_display_override_replaces_the_name_but_never_the_slug() {
    let mut overridden = source("general ALT11");
    assert_eq!(overridden.display_name(), "general ALT11 [flowseal]");
    let before = overridden.slug();

    overridden.display_override = Some("general ALT11 [flowseal\u{b7}z2]".to_owned());
    assert_eq!(
        overridden.display_name(),
        "general ALT11 [flowseal\u{b7}z2]"
    );
    assert_eq!(
        overridden.slug(),
        before,
        "the slug is the reconciliation key and must not follow a cosmetic rename"
    );
    assert_eq!(before, "flowseal-z2-general-alt11");
}

/// H11 — the slug is an identifier and the name is not.
///
/// Upstream names carry spaces, parentheses and Cyrillic; the slug is what goes into a pack file,
/// a database row and a user's clipboard, so it has to be one spelling everyone can type.
#[test]
fn a_slug_is_derived_from_the_name_and_is_always_ascii() {
    assert_eq!(slugify("general ALT"), "general-alt");
    assert_eq!(
        slugify("general ALT (game filter)"),
        "general-alt-game-filter"
    );
    assert_eq!(slugify("Universal V10"), "universal-v10");
    assert_eq!(slugify("a  b--c"), "a-b-c");
    assert_eq!(slugify("Ростелеком"), "", "non-ASCII collapses away");
    assert_eq!(slugify("  "), "");
    assert_eq!(slugify("already-slug-9"), "already-slug-9");

    let named = source("general ALT (game filter)");
    assert_eq!(named.slug(), "flowseal-z2-general-alt-game-filter");

    // The spec's own name is the *display* name, and it is deliberately not the slug: the engine
    // is already a column, so the name must not spell it again (`ADR-0085`).
    let parsed = parse_golden("general ALT");
    assert_eq!(parsed.spec.name, "general ALT [flowseal]");
    match &parsed.spec.provenance {
        StrategyProvenance::Pack { pack_id, slug, .. } => {
            assert_eq!(pack_id, "2026.10.6");
            assert_eq!(slug, "flowseal-z2-general-alt");
        }
        other => panic!("a vendored preset carries Pack provenance, not {other:?}"),
    }
}

/// A second `--hostlist` **adds** a way to match; it does not replace the first.
///
/// `nfqws2 --help` says «multiple hostlists allowed» and «multiple ipsets allowed», and a profile
/// matches when ANY of them matches. Assigning rather than extending kept only the last line, which
/// is how the vendored ALT11 silently lost 10 of the 11 hostlists of its p6 profile — every one of
/// them shipped in the pack, none of them reachable. The ASCII-only names below are the two the
/// helper already holds; the point is the count, not the file.
#[test]
fn repeated_hostlist_and_ipset_flags_accumulate_rather_than_replace() {
    let text = concat!(
        "--name=p\n",
        "--filter-tcp=443\n",
        "--hostlist=lists/list-test.txt\n",
        "--hostlist=lists/discord.txt\n",
        "--ipset=lists/discord.txt\n",
        "--ipset=lists/list-test.txt\n",
        "--lua-desync=send:repeats=2\n",
    );
    let source = source("repeated");
    let provenance = source.provenance("2026.10.6");
    let mut assets = assets();
    let parsed = parse(text, "repeated.txt", &source, provenance, &mut assets)
        .expect("two hostlists and two ipsets parse");
    let program = parsed.spec.nfqws2.as_ref().expect("a zapret2 program");

    assert_eq!(program.profiles.len(), 1);
    let filter = &program.profiles[0].filter;
    assert_eq!(
        filter.hostlist.len(),
        2,
        "both --hostlist lines must survive"
    );
    assert_eq!(filter.ipset.len(), 2, "both --ipset lines must survive");
    assert_eq!(filter.hostlist[0].name, "list-test.txt");
    assert_eq!(filter.hostlist[1].name, "discord.txt");
}

/// An asset the source references but the resolver does not hold is a located error, not a
/// strategy with a hole in it.
#[test]
fn a_missing_asset_is_reported_with_its_line_and_name() {
    let source = source("missing");
    let provenance = source.provenance("2026.10.6");
    // The blobs resolve; the hostlist deliberately does not, so the error is the one a corpus
    // with a missing list produces rather than the first blob the loop happens to reach.
    let mut assets = InMemoryAssets::new();
    assets
        .insert("tls_clienthello_www_google_com.bin", b"tls".to_vec())
        .expect("insert");
    assets
        .insert("quic_initial_www_google_com.bin", b"quic".to_vec())
        .expect("insert");
    assets
        .insert("discord.txt", b"discord.com\n".to_vec())
        .expect("insert");
    let error = parse(GOLDEN, "golden.txt", &source, provenance, &mut assets)
        .expect_err("list-test.txt is not in this resolver");
    assert_eq!(error.line, 14, "the line that referenced it");
    assert!(
        error.message.contains("list-test.txt"),
        "the message names the file: {}",
        error.message
    );
}

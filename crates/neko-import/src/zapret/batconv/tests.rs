// Tests extracted from `crates/neko-import/src/zapret/batconv.rs` (lines 2583-4020) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::zapret::test_support::{
    all_bat_fixtures, all_profile_fixtures, convert_fixture, convert_profile_fixture,
    fixture_assets, golden_assets, profile_supplier, upstream_name,
};

#[test]
fn display_name_prefers_the_provenance_header_over_the_renamed_fixture_file() {
    // The fixtures are committed as `general-alt11.bat` so test paths stay stable; the header
    // is what upstream published the file as, and it is what a reader of the list knows.
    let src = ":: Golden fixture\n:: File:      general (ALT11).bat\n@echo off\n";
    assert_eq!(
        display_name(src, "general-alt11.bat"),
        "general ALT11 [flowseal]"
    );
}

#[test]
fn display_name_falls_back_to_the_file_name_and_drops_upstreams_parentheses() {
    // A real Flowseal checkout has no header: the file name *is* the upstream name.
    let checkout = "@echo off\ncall service.bat status_zapret\n";
    assert_eq!(
        display_name(checkout, "general (FAKE TLS AUTO).bat"),
        "general FAKE TLS AUTO [flowseal]"
    );
    // A `:: File:` that is not a `.bat` name is a comment, not this header.
    assert_eq!(
        display_name(":: File:      C:\\logs\\run.log\n", "general (EXP).bat"),
        "general EXP [flowseal]"
    );
    // A nameless floor: never an empty string, the same floor `slug` has.
    assert_eq!(display_name("", ".bat"), "strategy [flowseal]");
}

#[test]
fn legacy_name_is_the_pre_adr_0086_slug_of_the_source_file() {
    // Both spellings of one strategy — the fixture's renormalised file name and upstream's
    // own — must produce the key rows written before ADR-0086 are stored under, or a
    // re-import leaves the old row behind and adds a second one.
    assert_eq!(legacy_name("general (ALT11).bat"), "general-alt11");
    assert_eq!(legacy_name("general-alt11.bat"), "general-alt11");
}

/// Convert a one-line `winws` command line built from `flags`.
fn inline(flags: &str) -> Result<ConvertedStrategy, ConvertError> {
    let source = format!("@echo off\nstart \"zapret\" /min \"winws.exe\" {flags}\n");
    let mut assets = golden_assets();
    convert(
        &source,
        &ConvertOptions::new("inline.bat", FLOWSEAL_TAG),
        &mut assets,
    )
}

/// Convert a profile-format source built from `flags`, one flag per line.
fn inline_profile(flags: &str) -> Result<ConvertedStrategy, ConvertError> {
    let source = format!("# Preset: inline\n# IconColor: #60cdff\n\n{flags}\n");
    let mut assets = golden_assets();
    convert_profile(
        &source,
        &ConvertOptions {
            source: ZAPRETGUI_SOURCE,
            ..ConvertOptions::new("inline.txt", ZAPRETGUI_TAG)
        },
        &mut assets,
    )
}

#[test]
fn every_profile_fixture_converts_under_its_own_supplier() {
    // The whole point of the second format is that the corpus behind it is usable, so this is
    // the test that catches a parser gap: typed knobs and known raw nfqws options must survive
    // conversion rather than being silently discarded.
    let fixtures = all_profile_fixtures();
    assert!(
        !fixtures.is_empty(),
        "the profile corpus is committed, so this cannot pass vacuously"
    );
    assert!(
        fixtures.iter().any(|name| name.starts_with("zapretgui/")),
        "no preset is published under zapretgui; corpus: {fixtures:?}"
    );
    for name in &fixtures {
        let converted = convert_profile_fixture(name)
            .unwrap_or_else(|error| panic!("{name} should convert: {error}"));
        assert_eq!(converted.spec.engine, neko_domain::EngineFamily::Nfqws1);
        assert!(
            converted
                .spec
                .name
                .ends_with(&format!("[{}]", profile_supplier(name))),
            "{name}: expected the {} supplier, got {:?}",
            profile_supplier(name),
            converted.spec.name
        );
        assert!(
            !converted.spec.profiles.is_empty(),
            "{name}: a converted strategy has profiles"
        );
    }
}

#[test]
fn the_salvaged_youtube_profile_carries_the_duplicate_layer() {
    // `--dup=2 --dup-cutoff=n3` beside a `syndata`/`multisplit`, which is the combination that
    // makes this preset worth keeping: the recorded RTMPS recipe plus a duplicate layer that
    // copies a *real* packet rather than fabricating one.
    let converted = convert_profile_fixture("zapretgui/YTDisBystro_31_1.txt").expect("converts");
    let dup = converted
        .spec
        .profiles
        .iter()
        .flat_map(|profile| profile.ops.iter())
        .find_map(|op| match op {
            Technique::Dup {
                repeats,
                cutoff,
                fooling,
            } => Some((*repeats, cutoff.clone(), fooling.clone())),
            _ => None,
        })
        .expect("the preset sets --dup, so a Dup op exists");
    assert_eq!(dup.0, 2);
    assert_eq!(dup.1.as_deref(), Some("n3"));
    assert!(dup.2.is_empty(), "this preset sets no --dup-fooling");
}

#[test]
fn a_profile_file_keeps_a_value_that_contains_spaces() {
    // One argument per line is what makes this format readable without quoting: a `--comment`
    // value is free text and would be shredded by the `.bat` lexer's whitespace split.
    let converted = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--comment=Russia blacklist TCP wide\n\
             --dpi-desync=multisplit\n--dpi-desync-split-pos=1\n",
    )
    .expect("converts");
    assert_eq!(converted.spec.profiles.len(), 1);
    // The comment leaves no trace, which is the contract: the engine discards it too.
    assert_eq!(converted.spec.profiles[0].ops.len(), 1);
}

#[test]
fn a_continuation_with_no_token_to_continue_is_reported_rather_than_guessed_at() {
    // The rule is "a line that is neither a comment, nor a flag, nor the continuation of one".
    // A file that *opens* with a bare value has nothing to continue, so it is still an error
    // rather than a value invented for a flag that is not there.
    let error = inline_profile("1.0.0.1,\n--wf-tcp=443\n").expect_err("not a flag");
    assert!(matches!(error, ConvertError::NotAFlag { .. }), "{error:?}");
}

#[test]
fn a_wrapped_value_is_rejoined_and_a_one_dash_flag_is_canonicalised() {
    // Both shapes are in the vendored ZapretGUI corpus, and both are things the engine runs:
    // `winws` reads a profile by joining its lines and word-expanding the result
    // (`config_from_file`), and it parses with `getopt_long_only`, where one dash names the same
    // long option. Reading them as errors made this converter stricter than the engine.
    let wrapped = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=fake\n\
             --ipset-exclude-ip=1.1.1.1,\n1.0.0.1,\n212.109.195.93\n",
    )
    .expect("the wrapped list is one value");
    assert!(
        wrapped.spec.profiles[0].ops.iter().any(|op| matches!(
            op,
            Technique::Unknown { key, value }
                if key == "ipset-exclude-ip"
                    && value == "1.1.1.1,1.0.0.1,212.109.195.93"
        )),
        "{:?}",
        wrapped.spec.profiles[0].ops
    );

    // `--wssize` with its value on the next line: the flag had none, so the line supplies it.
    let wssize =
        inline_profile("--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=fake\n--wssize\n1:6\n")
            .expect("the value is on the next line");
    assert!(
        wssize.spec.profiles[0].ops.iter().any(|op| matches!(
            op,
            Technique::WsSize {
                size: 1,
                shift: Some(6)
            }
        )),
        "{:?}",
        wssize.spec.profiles[0].ops
    );

    let one_dash = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=fake\n-dpi-desync-repeats=6\n",
    )
    .expect("getopt_long_only accepts one dash");
    assert!(
        one_dash.spec.profiles[0].ops.iter().any(|op| matches!(
            op,
            Technique::Fake {
                repeats: Some(6),
                ..
            }
        )),
        "{:?}",
        one_dash.spec.profiles[0].ops
    );
}

#[test]
fn a_hostlist_value_carrying_inline_domains_is_split_back_apart() {
    // `--hostlist=lists/discord-updates.txt,a.com,b.org` cannot work as one value: `nfqws` opens
    // a `--hostlist` value as a single file and a failed load is fatal, so the strategy would
    // not start at all. The path-shaped token stays the hostlist asset and the rest become the
    // `--hostlist-domains` list the engine already speaks — which is what the four
    // `YTDisBystro_34_*` presets that ship this shape mean.
    let converted = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--hostlist=lists/discord-updates.txt,a.com,b.org\n\
             --dpi-desync=fake\n",
    )
    .expect("converts");
    let filter = &converted.spec.profiles[0].filter;
    assert_eq!(filter.hostlist.len(), 1);
    assert_eq!(filter.hostlist[0].name, "discord-updates.txt");
    assert_eq!(
        filter.hostlist_domains,
        vec!["a.com".to_owned(), "b.org".to_owned()]
    );

    // An ordinary single-file value is untouched, and a value with no path-shaped token is left
    // exactly as written for the asset resolver to report by name.
    let single = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--hostlist=lists/discord-updates.txt\n\
             --dpi-desync=fake\n",
    )
    .expect("converts");
    assert_eq!(
        single.spec.profiles[0].filter.hostlist[0].name,
        "discord-updates.txt"
    );
    assert!(single.spec.profiles[0].filter.hostlist_domains.is_empty());
}

/// The property the install pipeline depends on: every salvaged profile converts.
///
/// `import-suppliers` installs what converts and reports the rest, so a file that stops
/// converting is a strategy that quietly disappears from a user's catalog. Iteration 72 reduced
/// this corpus to the four profiles that are genuinely not Flowseal duplicates; a fifth arrives
/// only with a measurement and a reason.
#[test]
fn the_salvaged_community_corpus_converts() {
    let names = all_profile_fixtures();
    assert_eq!(
        names.len(),
        4,
        "the salvaged profile corpus changed size; update this and the report"
    );
    let mut failures: Vec<String> = Vec::new();
    for name in &names {
        if let Err(error) = convert_profile_fixture(name) {
            failures.push(format!("{name}: {error}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} profiles did not convert:\n{}",
        failures.len(),
        names.len(),
        failures.join("\n")
    );
}

#[test]
fn a_profile_with_no_flags_is_not_a_strategy() {
    let error = inline_profile("# only a header\n").expect_err("no flags");
    assert!(
        matches!(error, ConvertError::NoCommandLine { .. }),
        "{error:?}"
    );
}

#[test]
fn split_tls_is_translated_into_the_split_position_it_equals() {
    // `nfqws` parses `--dpi-desync-split-tls` with `parse_tlspos` into the same `dp->splits[]`
    // array `--dpi-desync-split-pos` fills, so each accepted name is byte-identical to a marker
    // the IR already speaks. `sniext` is the only spelling the vendored corpus uses.
    for (source, expected) in [
        ("sniext", "sniext+1"),
        ("sni", "host+1"),
        ("snisld", "midsld"),
    ] {
        let converted = inline_profile(&format!(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n\
                 --dpi-desync-split-tls={source}\n"
        ))
        .unwrap_or_else(|error| panic!("{source}: {error}"));
        let positions = match &converted.spec.profiles[0].ops[0] {
            Technique::Multisplit { split_pos, .. } => split_pos.clone(),
            other => panic!("{source}: expected a multisplit, got {other:?}"),
        };
        assert_eq!(positions, vec![expected.to_owned()], "for {source}");
    }
}

#[test]
fn a_split_tls_value_the_engine_rejects_is_refused() {
    let error = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n\
             --dpi-desync-split-tls=host\n",
    )
    .expect_err("host is not a TLS position");
    assert!(matches!(error, ConvertError::BadValue { .. }), "{error:?}");
}

#[test]
fn the_duplicate_family_maps_onto_one_op() {
    let converted = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n\
             --dpi-desync-split-pos=1\n--dup=2\n--dup-cutoff=n3\n--dup-fooling=md5sig\n",
    )
    .expect("converts");
    let ops = &converted.spec.profiles[0].ops;
    assert_eq!(ops.len(), 2, "the mode, then the duplicate layer: {ops:?}");
    assert!(matches!(ops[0], Technique::Multisplit { .. }));
    match &ops[1] {
        Technique::Dup {
            repeats,
            cutoff,
            fooling,
        } => {
            assert_eq!(*repeats, 2);
            assert_eq!(cutoff.as_deref(), Some("n3"));
            assert_eq!(fooling, &vec![Fooling::Md5Sig]);
        }
        other => panic!("expected Dup last, got {other:?}"),
    }
}

#[test]
fn a_duplicate_knob_without_the_count_that_enables_it_is_passed_through_with_a_warning() {
    // `--dup-fooling` with no `--dup` fools nothing: the engine has no copies to apply it to.
    // It is the same "unconsumed knob" class as `--dpi-desync-fake-tls` beside a `multisplit`,
    // and it is passed through for the same reason — the engine accepts it, so refusing the
    // profile would refuse something the container can run.
    let converted = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n--dup-fooling=md5sig\n",
    )
    .expect("the engine accepts dup-fooling with no dup");
    assert!(
        converted.warnings.iter().any(|warning| {
            warning.code == ConvertWarningCode::UnconsumedKnob
                && warning.message.contains("--dup-fooling")
        }),
        "{:?}",
        converted.warnings
    );
    assert!(
        converted.spec.profiles[0].ops.iter().any(|op| matches!(
            op,
            Technique::Unknown { key, value } if key == "dup-fooling" && value == "md5sig"
        )),
        "{:?}",
        converted.spec.profiles[0].ops
    );
}

#[test]
fn the_duplicate_count_is_bounded_by_what_the_engine_accepts() {
    // `nfqws` rejects `--dup` above 1024 outright. Accepting it here would produce a spec that
    // cannot start, and 1024 is why the IR field is `u16` rather than the `u8` of
    // `--dpi-desync-repeats`.
    let ok = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n--dup=1024\n--dup-cutoff=n3\n",
    )
    .expect("1024 is the inclusive upper bound");
    assert!(matches!(
        ok.spec.profiles[0].ops[1],
        Technique::Dup { repeats: 1024, .. }
    ));

    let error = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n--dup=1025\n--dup-cutoff=n3\n",
    )
    .expect_err("1025 is above the bound");
    assert!(matches!(error, ConvertError::BadValue { .. }), "{error:?}");
}

#[test]
fn ttl_shaped_duplicate_knobs_are_preserved_for_the_nf_qws_backend() {
    // These are still not typed IR fields, but the raw argv backend must not lose them. The
    // registry/TOML backend remains conservative because it cannot model the options.
    for flag in [
        "--dup-autottl",
        "--dup-autottl6=1",
        "--dpi-desync-autottl6=1",
    ] {
        let converted = inline_profile(&format!(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n{flag}\n"
        ))
        .expect("raw nfqws option is preserved");
        assert!(
            converted.spec.profiles[0].ops.iter().any(|op| matches!(
                op,
                Technique::Unknown { key, .. } if flag.starts_with(&format!("--{key}"))
            )),
            "{flag}: {:?}",
            converted.spec.profiles[0].ops
        );
    }
}

#[test]
fn inline_asset_lists_are_preserved_as_raw_nf_qws_options() {
    // `--ipset-ip` builds an anonymous set from addresses on the command line. It cannot be a
    // typed `AssetRef`, but the engine can still run it as an exact raw option.
    for flag in [
        "--ipset-ip=1.1.1.1",
        "--ipset-exclude-ip=1.1.1.1",
        "--ipcache-hostname=1",
    ] {
        let converted = inline_profile(&format!(
            "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n{flag}\n"
        ))
        .expect("raw nfqws option is preserved");
        assert!(
            converted.spec.profiles[0].ops.iter().any(|op| matches!(
                op,
                Technique::Unknown { key, .. } if flag.starts_with(&format!("--{key}"))
            )),
            "{flag}: {:?}",
            converted.spec.profiles[0].ops
        );
    }
}

#[test]
fn a_placeholder_address_is_reported_rather_than_discovered_at_launch() {
    // `bystro292_*` ships `--ipset-ip=XXX.XXX.XXX.XXX/XX`, which nfqws exits 1 on. The option
    // stays a raw passthrough — there is nothing to repair it with — so the only honest thing
    // the converter can do is say so at import time.
    let converted = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=multisplit\n\
             --ipset-ip=XXX.XXX.XXX.XXX/XX,XXX.XXX.XXX.XXX/XX\n",
    )
    .expect("the placeholder is representable, just not runnable");
    let warning = converted
        .warnings
        .iter()
        .find(|warning| warning.code == ConvertWarningCode::PlaceholderValue)
        .expect("a placeholder value is reported");
    assert!(
        warning.message.contains("--ipset-ip") && warning.message.contains("XXX"),
        "{}",
        warning.message
    );
    assert!(
        converted.spec.profiles[0]
            .ops
            .iter()
            .any(|op| matches!(op, Technique::Unknown { key, .. } if key == "ipset-ip")),
        "the option is still emitted verbatim: {:?}",
        converted.spec.profiles[0].ops
    );
}

#[test]
fn an_ordinary_address_list_is_not_mistaken_for_a_placeholder() {
    // The rule keys on three consecutive `X`. Hex payloads, `sni=` values and asset names are
    // the neighbours it must not touch.
    let converted = inline_profile(
        "--wf-tcp=443\n--filter-tcp=443\n--dpi-desync=fake\n\
             --dpi-desync-fake-tls=0x0F0F0F0F\n--ipset-ip=1.1.1.1/32\n",
    )
    .expect("converts");
    assert!(
        converted
            .warnings
            .iter()
            .all(|warning| warning.code != ConvertWarningCode::PlaceholderValue),
        "{:?}",
        converted.warnings
    );
}

#[test]
fn a_profile_file_names_its_strategy_from_its_preset_header() {
    // The `.txt` corpus states its published name in a header rather than in the file name,
    // which is a renormalised version of it — the same relationship the `.bat` fixtures have.
    let converted = convert_profile_fixture("zapretgui/discord_voice_dtls.txt").expect("converts");
    assert_eq!(
        converted.spec.name, "discord_voice_dtls [zapretgui]",
        "the file name and the header agree, and the supplier says who published it"
    );
}

#[test]
fn the_two_lexers_agree_on_a_command_line_they_can_both_read() {
    // The formats differ only in lexing, so the same flags must project to the same IR. If a
    // future arm is added to only one path, this is what notices.
    let flags = "--wf-tcp=443 --filter-tcp=443 --dpi-desync=multisplit \
                     --dpi-desync-split-pos=1 --dup=2 --dup-cutoff=n3";
    let from_bat = inline(flags).expect("converts");
    let per_line = flags.replace(' ', "\n");
    let from_profile = inline_profile(&per_line).expect("converts");
    assert_eq!(from_bat.spec.profiles, from_profile.spec.profiles);
    assert_eq!(from_bat.spec.window, from_profile.spec.window);
}

fn ops_of(converted: &ConvertedStrategy, profile: usize) -> &[Technique] {
    &converted.spec.profiles[profile].ops
}

// -----------------------------------------------------------------------------------------
// Golden corpus
// -----------------------------------------------------------------------------------------

/// Every one of the 22 pinned strategies converts. This is the load-bearing test of the Z1
/// converter: it is what caught that IR v1 could not represent `0x…` and `!` fakes, and it is
/// the input the Z2 TOML golden test will reuse.
#[test]
fn every_pinned_strategy_converts_with_the_expected_profile_count() {
    let fixtures = all_bat_fixtures();
    assert_eq!(fixtures.len(), 22, "the pinned corpus has 22 strategies");
    for name in fixtures {
        let converted = convert_fixture(&name).unwrap_or_else(|error| panic!("{name}: {error}"));
        // `general (ALT5).bat` is the only strategy with 6 `--new` sections; the rest have 9.
        let expected = if name == "general-alt5.bat" { 6 } else { 9 };
        assert_eq!(
            converted.spec.profiles.len(),
            expected,
            "profile count for {name}"
        );
        assert_eq!(
            converted.spec.provenance,
            StrategyProvenance::BatConvert {
                source_file: upstream_name(&name),
                upstream_tag: FLOWSEAL_TAG.to_owned(),
            },
            "provenance for {name}"
        );
        assert_eq!(converted.spec.ir_schema_version, IR_SCHEMA_VERSION);
        assert!(
            !converted.spec.hostlists.is_empty(),
            "{name} references at least one list file"
        );
    }
}

/// The handbook's Z1 exit criterion, as a test: `.bat` → IR → `zapret://` → IR is the identity.
#[test]
fn a_converted_strategy_survives_the_zapret_link_round_trip() {
    let converted = convert_fixture("general-alt11.bat").expect("convert ALT11");
    let link = crate::zapret::codec::encode(&converted.spec).expect("encode");
    assert!(crate::zapret::codec::is_zapret_uri(&link));
    let decoded = crate::zapret::codec::decode(&link).expect("decode");
    assert_eq!(decoded, converted.spec);
}

#[test]
fn alt11_converts_the_whole_command_line_faithfully() {
    let converted = convert_fixture("general-alt11.bat").expect("convert ALT11");
    let spec = &converted.spec;

    // ADR-0086: `<upstream name> [flowseal]`, read from the `:: File:` provenance header.
    assert_eq!(spec.name, "general ALT11 [flowseal]");
    assert_eq!(
        spec.description.as_deref(),
        Some("Converted from the Flowseal winws strategy \"general (ALT11).bat\" (tag 1.10.3).")
    );

    // `--wf-tcp=80,443,2053,2083,2087,2096,8443,%GameFilterTCP%` with the game filter off.
    assert_eq!(
        spec.window
            .tcp
            .iter()
            .map(PortSpec::as_str)
            .collect::<Vec<_>>(),
        [
            "80",
            "443",
            "2053",
            "2083",
            "2087",
            "2096",
            "8443",
            GAME_FILTER_DISABLED_PORTS
        ]
    );
    assert_eq!(
        spec.window
            .udp
            .iter()
            .map(PortSpec::as_str)
            .collect::<Vec<_>>(),
        [
            "443",
            "19294-19344",
            "50000-50100",
            GAME_FILTER_DISABLED_PORTS
        ]
    );

    // Profile 1: UDP/443, general lists, a QUIC fake repeated 11 times.
    let first = &spec.profiles[0];
    assert_eq!(first.name, "p1-udp-443");
    assert_eq!(first.filter.proto, Proto::Udp);
    assert_eq!(first.filter.hostlist.len(), 2);
    assert_eq!(first.filter.hostlist_exclude.len(), 2);
    assert_eq!(first.filter.ipset_exclude.len(), 2);
    assert_eq!(
        ops_of(&converted, 0),
        [Technique::Fake {
            repeats: Some(11),
            fooling: Vec::new(),
            any_protocol: false,
            tls_mod: None,
            badseq_increment: None,
            fake: FakePayloads {
                quic: vec![FakePayload::Asset {
                    asset: payload_asset("quic_initial_www_google_com.bin", 1200)
                }],
                ..FakePayloads::default()
            },
        }]
    );

    // Profile 2: the Discord/STUN UDP window, selected by `--filter-l7`.
    let second = &spec.profiles[1];
    assert_eq!(second.filter.l7, ["discord", "stun"]);
    assert_eq!(
        second
            .filter
            .ports
            .iter()
            .map(PortSpec::as_str)
            .collect::<Vec<_>>(),
        ["19294-19344", "50000-50100"]
    );

    // Profile 3: `--hostlist-domains` plus a `fake,multisplit` pair sharing seqovl 681.
    let third = &spec.profiles[2];
    assert_eq!(third.filter.hostlist_domains, ["discord.media"]);
    assert!(third.filter.hostlist.is_empty());
    assert_eq!(third.ops.len(), 2);
    assert!(matches!(
        &third.ops[0],
        Technique::Fake { repeats: Some(8), fooling, .. } if fooling == &[Fooling::Timestamp]
    ));
    assert_eq!(
        third.ops[1],
        Technique::Multisplit {
            split_pos: vec!["1".into()],
            seqovl: Some(681),
            seqovl_pattern: Some(payload_asset("tls_clienthello_www_google_com.bin", 681)),
            any_protocol: false,
        }
    );

    // Profile 8 is the inert one: `--filter-tcp=%GameFilterTCP%` with the filter switched off.
    let eighth = &spec.profiles[7];
    assert_eq!(eighth.name, "p8-tcp-12");
    assert_eq!(eighth.cutoff.as_deref(), Some("n4"));
    assert!(eighth.ops.iter().all(Technique::any_protocol));

    // Profile 9: the UDP game-filter window with a `fake-unknown-udp` payload.
    assert_eq!(spec.profiles[8].name, "p9-udp-12");
    assert_eq!(spec.profiles[8].cutoff.as_deref(), Some("n4"));
}

/// `--ip-id` is a `PhaseModify` op: winws accepts it anywhere, but the argv backend has to emit
/// it after the desync modes that plan the packet.
#[test]
fn ip_id_is_emitted_after_the_desync_modes_that_precede_it_in_the_source() {
    let converted = convert_fixture("general-alt9.bat").expect("convert ALT9");
    let fourth = &converted.spec.profiles[3];
    assert_eq!(fourth.name, "p4-tcp-443");
    assert!(matches!(fourth.ops[0], Technique::HostFakeSplit { .. }));
    assert_eq!(
        fourth.ops[1],
        Technique::IpId {
            mode: IpIdMode::Zero
        }
    );
}

/// `general (ALT11).bat` passes `--dpi-desync-fake-tls` and `--dpi-desync-fake-unknown` twice in
/// one profile. winws sends every blob in order, so a scalar-shaped IR would silently weaken the
/// strategy; the `Vec` keeps both, in source order.
#[test]
fn repeated_fake_blobs_survive_in_source_order() {
    let converted = convert_fixture("general-alt11.bat").expect("convert ALT11");
    let Technique::Fake { fake, .. } = &converted.spec.profiles[7].ops[0] else {
        panic!("expected a fake op");
    };
    assert_eq!(
        fake.tls,
        vec![
            FakePayload::Asset {
                asset: payload_asset("stun2.bin", 120)
            },
            FakePayload::Asset {
                asset: payload_asset("tls_clienthello_max_ru.bin", 664)
            },
        ]
    );
    assert_eq!(
        fake.unknown,
        vec![
            FakePayload::Asset {
                asset: payload_asset("stun2.bin", 120)
            },
            FakePayload::Asset {
                asset: payload_asset("tls_clienthello_max_ru.bin", 664)
            },
        ]
    );
    assert_eq!(
        fake.http,
        vec![FakePayload::Asset {
            asset: payload_asset("tls_clienthello_max_ru.bin", 664)
        }]
    );
}

/// `general (FAKE TLS AUTO).bat` is the only strategy that spells a fake as winws' built-in
/// template (`=^!`), and one of two that spells one as literal bytes (`=0x00000000`).
#[test]
fn the_builtin_and_literal_fake_spellings_are_preserved() {
    let converted = convert_fixture("general-fake-tls-auto.bat").expect("convert");
    // Both spellings sit on the third profile (`--filter-tcp=2053,2083,2087,2096,8443`), which
    // is the first one to carry a `--dpi-desync-fake-tls` at all.
    let Technique::Fake { fake, .. } = &converted.spec.profiles[2].ops[0] else {
        panic!("expected a fake op");
    };
    assert_eq!(
        fake.tls,
        vec![
            FakePayload::Literal {
                bytes: "0x00000000".into()
            },
            FakePayload::BuiltIn,
        ],
        "the escaped `^!` must tokenise to a single `!`"
    );
    // The same strategy also mixes a literal and a file in one `--dpi-desync-fake-unknown` pair,
    // on the eighth profile (`--filter-tcp=%GameFilterTCP%`, `--dpi-desync-any-protocol=1`).
    let Technique::Fake { fake, .. } = &converted.spec.profiles[7].ops[0] else {
        panic!("expected a fake op");
    };
    assert_eq!(
        fake.unknown,
        vec![
            FakePayload::Literal {
                bytes: "0x00000000".into()
            },
            FakePayload::Asset {
                asset: payload_asset("tls_clienthello_max_ru.bin", 664)
            },
        ]
    );
    // The ninth profile keeps its own `--dpi-desync-fake-unknown-udp`, a different field.
    let Technique::Fake { fake, .. } = &converted.spec.profiles[8].ops[0] else {
        panic!("expected a fake op");
    };
    assert_eq!(fake.unknown.len(), 0);
    assert_eq!(fake.unknown_udp.len(), 1);
}

/// `general (ALT).bat` carries `--dpi-desync-fakedsplit-pattern=0x00`, which is a byte pattern
/// rather than a file, so it lands on `FakedSplit::pattern` as a literal and not in the asset
/// store.
#[test]
fn a_fakedsplit_pattern_stays_a_literal() {
    let converted = convert_fixture("general-alt.bat").expect("convert");
    let pattern = converted
        .spec
        .profiles
        .iter()
        .flat_map(|profile| &profile.ops)
        .find_map(|op| match op {
            Technique::FakedSplit { pattern, .. } => pattern.clone(),
            _ => None,
        })
        .expect("a fakedsplit pattern");
    assert_eq!(
        pattern,
        FakePayload::Literal {
            bytes: "0x00".into()
        }
    );
}

/// The same flag spelled as a **file** (`bystro292_1` writes `bin/tls_clienthello_5.bin`) has to
/// resolve through the asset store. It used to stay a raw string, so the `bin/` prefix survived
/// into the argv, nothing was staged under that name, and `nfqws` exited at startup with
/// `could not read bin/tls_clienthello_5.bin` — the `unusable` verdict on 3 catalog rows.
#[test]
fn a_fakedsplit_pattern_that_names_a_file_becomes_an_asset() {
    let source = "\
--wf-tcp=443
--dpi-desync=fakedsplit
--dpi-desync-fakedsplit-pattern=bin/tls_clienthello_11.bin
";
    let mut assets = golden_assets();
    let converted = convert_profile(
        source,
        &ConvertOptions::new("probe.txt", FLOWSEAL_TAG),
        &mut assets,
    )
    .expect("convert");
    let Technique::FakedSplit { pattern, .. } = &converted.spec.profiles[0].ops[0] else {
        panic!("expected a fakedsplit op");
    };
    let Some(FakePayload::Asset { asset }) = pattern else {
        panic!("expected an asset reference, got {pattern:?}");
    };
    assert_eq!(
        asset.name, "tls_clienthello_11.bin",
        "the corpus's `bin/` prefix is a path into the release, not part of the name"
    );
    assert!(
        converted
            .spec
            .payloads
            .iter()
            .any(|listed| listed.name == "tls_clienthello_11.bin"),
        "an asset missing from the manifest is an asset nothing stages"
    );
}

#[test]
fn the_top_level_asset_manifest_rolls_up_every_referenced_file() {
    let converted = convert_fixture("general-alt11.bat").expect("convert ALT11");
    let hostlists: Vec<&str> = converted
        .spec
        .hostlists
        .iter()
        .map(|asset| asset.name.as_str())
        .collect();
    assert_eq!(
        hostlists,
        [
            "list-general.txt",
            "list-general-user.txt",
            "list-exclude.txt",
            "list-exclude-user.txt",
            "ipset-exclude.txt",
            "ipset-exclude-user.txt",
            "list-google.txt",
            "ipset-all.txt",
        ]
    );
    let payloads: Vec<&str> = converted
        .spec
        .payloads
        .iter()
        .map(|asset| asset.name.as_str())
        .collect();
    assert_eq!(
        payloads,
        [
            "quic_initial_www_google_com.bin",
            "ACTIVE_DISCORD_UDP.bin",
            "tls_clienthello_www_google_com.bin",
            "tls_clienthello_max_ru.bin",
            "stun2.bin",
            "ACTIVE_GAME_UDP.bin",
        ]
    );
}

// -----------------------------------------------------------------------------------------
// Assets
// -----------------------------------------------------------------------------------------

/// The three `*-user.txt` lists are genuinely absent from the upstream release. The converter
/// must name every missing file at once rather than failing on the first.
#[test]
fn every_unresolved_asset_is_reported_together() {
    let source = crate::zapret::test_support::bat_source("general-alt9.bat");
    let mut assets = fixture_assets();
    let error = convert(
        &source,
        &ConvertOptions::new("general (ALT9).bat", FLOWSEAL_TAG),
        &mut assets,
    )
    .expect_err("the user lists are missing");
    let ConvertError::UnresolvedAssets { count, names, .. } = &error else {
        panic!("expected UnresolvedAssets, got {error:?}");
    };
    assert_eq!(*count, 3);
    for name in crate::zapret::test_support::USER_LIST_NAMES {
        assert!(names.contains(name), "{names} must mention {name}");
    }
    assert_eq!(error.to_public().code, ErrorCode::ZapretAssetMissing);
}

#[test]
fn asset_refs_carry_the_digest_of_the_committed_bytes() {
    let converted = convert_fixture("general-alt9.bat").expect("convert ALT9");
    let list = converted
        .spec
        .hostlists
        .iter()
        .find(|asset| asset.name == "list-general.txt")
        .expect("list-general.txt");
    let bytes = std::fs::read(
        crate::zapret::test_support::fixture_root()
            .join("assets")
            .join("list-general.txt"),
    )
    .expect("fixture bytes");
    assert_eq!(list.sha256, crate::zapret::assets::digest(&bytes));
    assert_eq!(list.size, u64::try_from(bytes.len()).expect("size"));
}

// -----------------------------------------------------------------------------------------
// Strictness
// -----------------------------------------------------------------------------------------

#[test]
fn an_unknown_flag_names_the_file_line_and_flag() {
    let error = inline("--wf-tcp=443 --dpi-desync=fake --dpi-desync-frobnicate=1")
        .expect_err("unknown flag");
    let ConvertError::UnknownFlag { file, line, flag } = &error else {
        panic!("expected UnknownFlag, got {error:?}");
    };
    assert_eq!(file, "inline.bat");
    assert_eq!(line, &2, "the flag is on the second physical line");
    assert_eq!(flag, "--dpi-desync-frobnicate");
    assert_eq!(error.to_public().code, ErrorCode::ParseFailed);
    assert!(error.to_string().contains("inline.bat:2"));
}

#[test]
fn unrepresentable_flags_are_preserved_except_converter_directives() {
    for (flags, flag) in [
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-ttl=3",
            "--dpi-desync-ttl",
        ),
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-autottl=1",
            "--dpi-desync-autottl",
        ),
        (
            "--wf-tcp=443 --dpi-desync=multisplit --dpi-desync-ipfrag-pos-tcp=32",
            "--dpi-desync-ipfrag-pos-tcp",
        ),
        (
            "--wf-tcp=443 --dpi-desync=fake --wssize-cutoff=n2",
            "--wssize-cutoff",
        ),
    ] {
        let converted = inline(flags).expect(flags);
        assert!(
            converted.spec.profiles[0].ops.iter().any(|op| matches!(
                op,
                Technique::Unknown { key, .. } if flag == format!("--{key}")
            )),
            "{flag}: {:?}",
            converted.spec.profiles[0].ops
        );
    }
    let error = inline("--wf-tcp=443 --dpi-desync=fake --skip")
        .expect_err("--skip is a converter directive, not an engine option");
    assert!(matches!(error, ConvertError::Unrepresentable { flag, .. } if flag == "--skip"));
}

/// The upstream rule, kept as a warning: a representable knob whose profile has no op that reads
/// it is passed through unchanged and reported, rather than dropped silently or refused.
///
/// Refusing was this converter being stricter than the engine it targets — `nfqws` parses the
/// whole profile before anything asks which op reads which knob — and it cost eight vendored
/// presets the container can run.
#[test]
fn a_knob_with_no_consuming_op_is_passed_through_with_a_warning() {
    let converted = inline(
        "--wf-tcp=443 --filter-tcp=443 --dpi-desync=multisplit --dpi-desync-fake-tls=stun2.bin",
    )
    .expect("the engine accepts a blob the mode does not read");
    assert!(
        converted.warnings.iter().any(|warning| {
            warning.code == ConvertWarningCode::UnconsumedKnob
                && warning.message.contains("--dpi-desync-fake-tls")
                && warning.message.contains("multisplit")
        }),
        "{:?}",
        converted.warnings
    );
    assert!(
        converted.spec.profiles[0].ops.iter().any(|op| matches!(
            op,
            Technique::Unknown { key, value }
                if key == "dpi-desync-fake-tls" && value == "stun2.bin"
        )),
        "{:?}",
        converted.spec.profiles[0].ops
    );

    // The same knob on a profile that *does* read it stays a typed op and warns about nothing.
    let typed =
        inline("--wf-tcp=443 --filter-tcp=443 --dpi-desync=fake --dpi-desync-fake-tls=stun2.bin")
            .expect("fake consumes the blob");
    assert!(
        typed
            .warnings
            .iter()
            .all(|warning| warning.code != ConvertWarningCode::UnconsumedKnob),
        "{:?}",
        typed.warnings
    );
}

#[test]
fn a_profile_mixing_filter_tcp_and_filter_udp_is_refused() {
    let error = inline("--wf-tcp=443 --filter-tcp=443 --filter-udp=443 --dpi-desync=fake")
        .expect_err("one proto per profile");
    assert!(matches!(error, ConvertError::ProfileShape { .. }));
    assert!(error.to_string().contains("--filter-tcp and --filter-udp"));
}

#[test]
fn a_profile_with_no_desync_at_all_is_refused() {
    let error = inline("--wf-tcp=443 --filter-tcp=443").expect_err("empty profile");
    assert_eq!(
        error,
        ConvertError::EmptyProfile {
            file: "inline.bat".into(),
            profile: 1,
        }
    );
}

#[test]
fn a_bat_without_a_winws_line_is_refused() {
    let mut assets = golden_assets();
    let error = convert(
        "@echo off\necho nothing here\n",
        &ConvertOptions::new("empty.bat", FLOWSEAL_TAG),
        &mut assets,
    )
    .expect_err("no winws");
    assert_eq!(
        error,
        ConvertError::NoCommandLine {
            file: "empty.bat".into()
        }
    );
}

#[test]
fn bad_values_are_reported_with_the_flag_that_carried_them() {
    for (flags, flag) in [
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-repeats=0",
            "--dpi-desync-repeats",
        ),
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-repeats=99999",
            "--dpi-desync-repeats",
        ),
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-any-protocol=2",
            "--dpi-desync-any-protocol",
        ),
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-fooling=nonsense",
            "--dpi-desync-fooling",
        ),
        ("--wf-tcp=443 --dpi-desync=notamode", "--dpi-desync"),
        ("--wf-tcp=443 --dpi-desync=fake --ip-id=random", "--ip-id"),
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-cutoff=zz",
            "--dpi-desync-cutoff",
        ),
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-badseq-increment=-5",
            "--dpi-desync-badseq-increment",
        ),
        ("--wf-tcp=99999 --dpi-desync=fake", "--wf-tcp"),
        (
            "--wf-tcp=443 --dpi-desync=fake --dpi-desync-fake-tls=../../etc/passwd",
            "--dpi-desync-fake-tls",
        ),
    ] {
        let error = inline(flags).expect_err(flags);
        let ConvertError::BadValue { flag: found, .. } = &error else {
            panic!("expected BadValue for {flags}, got {error:?}");
        };
        assert_eq!(found, flag, "for {flags}");
    }
}

#[test]
fn an_unterminated_quote_is_refused() {
    let mut assets = golden_assets();
    let error = convert(
        "@echo off\nstart /min \"winws.exe\" --wf-tcp=443 --hostlist=\"unclosed\n",
        &ConvertOptions::new("quote.bat", FLOWSEAL_TAG),
        &mut assets,
    )
    .expect_err("unterminated quote");
    assert!(matches!(error, ConvertError::UnterminatedQuote { .. }));
}

// -----------------------------------------------------------------------------------------
// Batch syntax
// -----------------------------------------------------------------------------------------

/// A statement joined by `^`, quoted values, and the `^!` escape, all in one command line.
#[test]
fn continuations_quotes_and_escapes_are_tokenised_like_cmd_exe() {
    let source = concat!(
        "@echo off\r\n",
        "set \"BIN=%~dp0bin\\\"\r\n",
        "start \"zapret: %~n0\" /min \"%BIN%winws.exe\" --wf-tcp=443,8443 ^\r\n",
        "--filter-tcp=443 --hostlist=\"%LISTS%list-google.txt\" ^\r\n",
        "--dpi-desync=fake --dpi-desync-fake-tls=^! --dpi-desync-repeats=3\r\n",
    );
    let mut assets = golden_assets();
    let converted = convert(
        source,
        &ConvertOptions::new("general (X).bat", FLOWSEAL_TAG),
        &mut assets,
    )
    .expect("convert");

    assert_eq!(
        converted
            .spec
            .window
            .tcp
            .iter()
            .map(PortSpec::as_str)
            .collect::<Vec<_>>(),
        ["443", "8443"]
    );
    assert_eq!(converted.spec.profiles.len(), 1);
    assert_eq!(
        converted.spec.profiles[0].filter.hostlist[0].name,
        "list-google.txt"
    );
    assert_eq!(
        converted.spec.profiles[0].ops,
        [Technique::Fake {
            repeats: Some(3),
            fooling: Vec::new(),
            any_protocol: false,
            tls_mod: None,
            badseq_increment: None,
            fake: FakePayloads {
                tls: vec![FakePayload::BuiltIn],
                ..FakePayloads::default()
            },
        }]
    );
    // `%~n0` appears only in the discarded `start` prefix, so it is not an unknown variable.
    assert_eq!(converted.spec.name, "general X [flowseal]");
}

/// An unknown `%…%` in the flag region must not end up inside a hostlist path: it is refused at
/// the flag that carried it, instead of being reduced to an asset name that can never resolve.
#[test]
fn an_unknown_variable_in_the_flag_region_cannot_reach_a_path() {
    let error =
        inline("--wf-tcp=443 --filter-tcp=443 --hostlist=%MYSTERY%list.txt --dpi-desync=fake")
            .expect_err("unknown variable");
    let ConvertError::BadValue { flag, detail, .. } = &error else {
        panic!("expected BadValue, got {error:?}");
    };
    assert_eq!(flag, "--hostlist");
    assert!(detail.contains("%MYSTERY%"), "{detail}");
    assert!(detail.contains("batch variable"), "{detail}");
}

/// A qualified path is reduced, but a path that walks *upward* is refused: reducing
/// `../../etc/passwd` to `passwd` would turn a traversal attempt into a plausible asset name
/// that later fails as merely "not available".
#[test]
fn a_path_that_escapes_the_asset_directory_is_refused() {
    for value in [
        "../../etc/passwd",
        "..\\..\\windows\\system32\\drivers\\etc\\hosts",
    ] {
        let error = inline(&format!(
            "--wf-tcp=443 --filter-tcp=443 --hostlist={value} --dpi-desync=fake"
        ))
        .expect_err("traversal");
        let ConvertError::BadValue { flag, detail, .. } = &error else {
            panic!("expected BadValue for {value}, got {error:?}");
        };
        assert_eq!(flag, "--hostlist");
        assert!(detail.contains("escapes the asset directory"), "{detail}");
    }
}

#[test]
fn a_path_qualified_asset_value_is_reduced_to_its_file_name() {
    let converted = inline(
            "--wf-tcp=443 --filter-tcp=443 --hostlist=C:\\zapret\\lists\\list-general.txt --dpi-desync=fake",
        )
        .expect("convert");
    assert_eq!(
        converted.spec.profiles[0].filter.hostlist[0].name,
        "list-general.txt"
    );
}

#[test]
fn legacy_desync_aliases_are_canonicalised() {
    let converted =
        inline("--wf-tcp=443 --filter-tcp=443 --dpi-desync=split2 --dpi-desync-split-pos=1")
            .expect("convert");
    assert_eq!(
        converted.spec.profiles[0].ops,
        [Technique::Multisplit {
            split_pos: vec!["1".into()],
            seqovl: None,
            seqovl_pattern: None,
            any_protocol: false,
        }],
        "`split2` is nfqws' legacy spelling of multisplit"
    );
}

/// `nfqws` assigns the three desync slots on every `--dpi-desync` (`nfq/nfqws.c:2602-2615`), so
/// a second flag replaces the first rather than extending it. Appending produced
/// `multidisorder,multisplit`, which the engine refuses with `invalid desync combo` — one
/// catalog row, and it was the only profile in the corpus that spells the flag twice.
#[test]
fn the_last_dpi_desync_in_a_profile_wins() {
    let converted =
        inline("--wf-tcp=443 --filter-tcp=443 --dpi-desync=multidisorder --dpi-desync=multisplit")
            .expect("convert");
    assert_eq!(
        converted.spec.profiles[0].ops,
        [Technique::Multisplit {
            split_pos: Vec::new(),
            seqovl: None,
            seqovl_pattern: None,
            any_protocol: false,
        }],
        "the engine keeps the last assignment, so the IR must too"
    );
}

/// `none` looks like "switch desync off", but `desync_mode_from_string` (`nfq/desync.c:187-225`)
/// has no arm for it and returns `DESYNC_INVALID`, which `nfqws` turns into
/// `invalid dpi-desync mode` + `exit_clean(1)`. A source that spells it cannot start, so skipping
/// it — which is what this converter used to do — shipped the *earlier* mode instead: a desync
/// the source had switched off.
#[test]
fn a_none_desync_mode_is_refused_because_the_engine_rejects_it() {
    let error = inline("--wf-tcp=443 --filter-tcp=443 --dpi-desync=fake --dpi-desync=none")
        .expect_err("`none` is not a mode");
    let ConvertError::BadValue { flag, detail, .. } = &error else {
        panic!("expected a bad value, got {error:?}");
    };
    assert_eq!(flag, "--dpi-desync");
    assert!(
        detail.contains("desync_mode_from_string"),
        "the diagnostic has to cite the reason: {detail}"
    );
}

/// `--ip-id` or `--wssize` alone is a valid profile, because both become their own op.
#[test]
fn a_profile_of_pseudo_ops_only_is_valid() {
    let converted =
        inline("--wf-tcp=443 --filter-tcp=443 --ip-id=seq --wssize=1:6").expect("convert");
    assert_eq!(
        converted.spec.profiles[0].ops,
        [
            Technique::WsSize {
                size: 1,
                shift: Some(6)
            },
            Technique::IpId {
                mode: IpIdMode::Seq
            },
        ]
    );
}

#[test]
fn a_filter_wildcard_means_every_port_of_that_transport() {
    let converted = inline("--wf-tcp=443 --filter-tcp=* --dpi-desync=fake").expect("convert");
    assert!(converted.spec.profiles[0].filter.ports.is_empty());
    assert_eq!(converted.spec.profiles[0].filter.proto, Proto::Tcp);

    let error = inline("--wf-tcp=* --dpi-desync=fake").expect_err("window wildcard");
    assert!(matches!(error, ConvertError::Unrepresentable { .. }));
}

// -----------------------------------------------------------------------------------------
// Game filter
// -----------------------------------------------------------------------------------------

#[test]
fn the_disabled_game_filter_is_reported_per_inert_profile() {
    let converted = convert_fixture("general-alt9.bat").expect("convert ALT9");
    let codes: Vec<&str> = converted
        .warnings
        .iter()
        .map(|warning| warning.code.as_str())
        .collect();
    assert_eq!(codes, ["game_filter_disabled", "game_filter_disabled"]);
    assert!(
        converted.warnings.iter().all(|warning| warning.line > 0),
        "every warning points at a line"
    );
    // Profiles 1..7 match real traffic and must not be flagged.
    assert_eq!(converted.spec.profiles[7].name, "p8-tcp-12");
    assert_eq!(converted.spec.profiles[8].name, "p9-udp-12");
}

#[test]
fn enabling_the_game_filter_replaces_the_placeholder_ports() {
    let source = crate::zapret::test_support::bat_source("general-alt9.bat");
    let mut assets = golden_assets();
    let mut options = ConvertOptions::new("general (ALT9).bat", FLOWSEAL_TAG);
    options.game_filter = GameFilter::enabled_both();
    let converted = convert(&source, &options, &mut assets).expect("convert");

    assert!(
        converted.warnings.is_empty(),
        "nothing is inert once the filter is on"
    );
    assert_eq!(converted.spec.profiles[7].name, "p8-tcp-1024-65535");
    assert_eq!(converted.spec.profiles[8].name, "p9-udp-1024-65535");
    assert_eq!(
        converted.spec.profiles[7]
            .filter
            .ports
            .iter()
            .map(PortSpec::as_str)
            .collect::<Vec<_>>(),
        [GAME_FILTER_DEFAULT_PORTS]
    );
    assert!(
        converted
            .spec
            .window
            .tcp
            .iter()
            .any(|port| port.as_str() == GAME_FILTER_DEFAULT_PORTS)
    );
}

#[test]
fn the_game_filter_helpers_match_service_bat() {
    assert_eq!(GameFilter::disabled().tcp(), GAME_FILTER_DISABLED_PORTS);
    assert!(GameFilter::disabled().tcp_is_disabled());
    assert!(GameFilter::disabled().udp_is_disabled());

    let tcp_only = GameFilter::enabled_tcp();
    assert_eq!(tcp_only.tcp(), GAME_FILTER_DEFAULT_PORTS);
    assert_eq!(tcp_only.udp(), GAME_FILTER_DISABLED_PORTS);
    assert!(!tcp_only.tcp_is_disabled() && tcp_only.udp_is_disabled());

    let udp_only = GameFilter::enabled_udp();
    assert!(udp_only.tcp_is_disabled() && !udp_only.udp_is_disabled());

    let custom = GameFilter::custom("1024-1934", "1936-65535");
    assert_eq!(custom.tcp(), "1024-1934");
    assert_eq!(custom.udp(), "1936-65535");
    assert_eq!(GameFilter::default(), GameFilter::disabled());
}

// -----------------------------------------------------------------------------------------
// Naming
// -----------------------------------------------------------------------------------------

#[test]
fn the_strategy_slug_is_stable_and_shell_friendly() {
    assert_eq!(slug("general (ALT11).bat"), "general-alt11");
    assert_eq!(slug("general.bat"), "general");
    assert_eq!(
        slug("general (FAKE TLS AUTO ALT2).bat"),
        "general-fake-tls-auto-alt2"
    );
    assert_eq!(slug("...bat"), "strategy");
    assert_eq!(slug("general (ALT11).BAT"), "general-alt11-bat");
}

#[test]
fn a_generated_name_is_bounded_and_never_split_mid_codepoint() {
    let mut name = "p1-tcp-".to_owned() + &"1_".repeat(200);
    truncate_chars(&mut name, MAX_PROFILE_NAME_BYTES);
    assert!(name.len() <= MAX_PROFILE_NAME_BYTES);

    let mut unicode = "я".repeat(100);
    truncate_chars(&mut unicode, 5);
    assert_eq!(unicode.chars().count(), 2);
}

#[test]
fn the_generated_name_can_be_overridden() {
    let mut assets = golden_assets();
    let mut options = ConvertOptions::new("general (ALT9).bat", FLOWSEAL_TAG);
    options.name = Some("my strategy".into());
    options.description = Some("hand-tuned".into());
    let id = ZapretStrategyId::new();
    options.id = Some(id);
    let converted = convert(
        &crate::zapret::test_support::bat_source("general-alt9.bat"),
        &options,
        &mut assets,
    )
    .expect("convert");
    assert_eq!(converted.spec.name, "my strategy");
    assert_eq!(converted.spec.description.as_deref(), Some("hand-tuned"));
    assert_eq!(converted.spec.id, id);
}

/// A `Payload` asset ref built from the committed fixture bytes, so the assertion is anchored to
/// real data rather than to a hand-written digest.
fn payload_asset(name: &str, size: u64) -> AssetRef {
    let bytes = std::fs::read(
        crate::zapret::test_support::fixture_root()
            .join("assets")
            .join(name),
    )
    .unwrap_or_else(|error| panic!("fixture {name}: {error}"));
    assert_eq!(u64::try_from(bytes.len()).expect("size"), size);
    AssetRef {
        sha256: crate::zapret::assets::digest(&bytes),
        name: name.to_owned(),
        size,
    }
}

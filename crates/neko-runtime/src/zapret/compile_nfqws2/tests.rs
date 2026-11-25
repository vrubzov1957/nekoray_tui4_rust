// Tests extracted from `crates/neko-runtime/src/zapret/compile_nfqws2.rs` (lines 413-835) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use crate::zapret::CompiledZapretConfig;
use crate::zapret::compiler::compile as compile_spec;
use crate::zapret::lua_index::LuaIndex;
use neko_domain::{
    AssetRef, EngineFamily, FilterSet, Nfqws2Arg, Nfqws2Global, Nfqws2LuaModule, Nfqws2Profile,
    Nfqws2Program, Nfqws2Step, PortSpec, Proto, ZapretStrategyId, ZapretStrategySpec,
};

fn port(value: &str) -> PortSpec {
    PortSpec::new(value).expect("a valid port")
}

fn filter(proto: Proto, ports: &[&str]) -> FilterSet {
    FilterSet {
        proto,
        ports: ports.iter().map(|value| port(value)).collect(),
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

fn call(func: &str, args: &[(&str, Option<&str>)]) -> Nfqws2Call {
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

fn z2_spec(name: &str, program: Nfqws2Program) -> ZapretStrategySpec {
    ZapretStrategySpec {
        id: ZapretStrategyId::new(),
        name: name.to_owned(),
        description: None,
        window: neko_domain::WindowSpec::default(),
        profiles: Vec::new(),
        hostlists: Vec::new(),
        payloads: Vec::new(),
        provenance: neko_domain::StrategyProvenance::Manual,
        engine_compat: Vec::new(),
        engine: EngineFamily::Nfqws2,
        nfqws2: Some(program),
        ir_schema_version: neko_domain::IR_SCHEMA_VERSION,
    }
}

fn render(spec: &ZapretStrategySpec, index: &LuaIndex) -> Vec<String> {
    let mut argv = super::compile(spec, index, &mut Report::default());
    argv.drain(..)
        .map(|token| token.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn the_token_order_is_the_contract() {
    let program = Nfqws2Program {
        lua: Vec::new(),
        globals: vec![Nfqws2Global {
            key: Nfqws2GlobalKey::CtrackDisable,
            value: "1".to_owned(),
        }],
        blobs: Vec::new(),
        profiles: vec![
            Nfqws2Profile {
                name: "tcp443".to_owned(),
                filter: filter(Proto::Tcp, &["443"]),
                steps: vec![
                    Nfqws2Step::Payload {
                        types: vec!["tls_client_hello".to_owned()],
                    },
                    Nfqws2Step::OutRange {
                        range: "d1-d3".to_owned(),
                    },
                    Nfqws2Step::Desync {
                        call: call(
                            "multisplit",
                            &[
                                ("pos", Some("1,midsld")),
                                ("seqovl", Some("1")),
                                ("tcp_md5", None),
                            ],
                        ),
                    },
                ],
            },
            Nfqws2Profile {
                name: "udp443".to_owned(),
                filter: filter(Proto::Udp, &["443"]),
                steps: vec![Nfqws2Step::Desync {
                    call: call("fakeddisorder", &[("optional", None)]),
                }],
            },
        ],
    };
    let spec = z2_spec("flowseal-z2-alt", program);
    let index = LuaIndex::embedded();
    assert_eq!(
        render(&spec, index),
        vec![
            "--lua-init=@/opt/zapret2/lua/zapret-lib.lua",
            "--lua-init=@/opt/zapret2/lua/zapret-antidpi.lua",
            "--ctrack-disable=1",
            "--name=tcp443",
            "--filter-tcp=443",
            "--payload=tls_client_hello",
            "--out-range=d1-d3",
            "--lua-desync=multisplit:pos=1,midsld:seqovl=1:tcp_md5",
            "--new",
            "--name=udp443",
            "--filter-udp=443",
            "--lua-desync=fakeddisorder:optional",
        ]
    );
}

#[test]
fn a_used_auto_function_pulls_in_its_module_after_antidpi() {
    let program = Nfqws2Program {
        lua: Vec::new(),
        globals: Vec::new(),
        blobs: Vec::new(),
        profiles: vec![Nfqws2Profile {
            name: "p".to_owned(),
            filter: filter(Proto::Tcp, &["443"]),
            steps: vec![Nfqws2Step::Desync {
                call: call("circular", &[]),
            }],
        }],
    };
    let rendered = render(&z2_spec("auto", program), LuaIndex::embedded());
    assert_eq!(
        rendered,
        vec![
            "--lua-init=@/opt/zapret2/lua/zapret-lib.lua",
            "--lua-init=@/opt/zapret2/lua/zapret-antidpi.lua",
            "--lua-init=@/opt/zapret2/lua/zapret-auto.lua",
            "--name=p",
            "--filter-tcp=443",
            "--lua-desync=circular",
        ]
    );
}

#[test]
fn a_strategy_owned_lua_module_is_loaded_by_its_own_path() {
    // A module the strategy ships is **data**, not a seventh pinned module: the pinned set is a
    // closed `Copy` enum of files under `/opt/zapret2/lua`, and this one belongs to one strategy
    // and lives in the engine's working directory, where its assets are materialised.
    //
    // The position is asserted, not just the presence. The pinned modules load first (they define
    // the API the strategy's file calls), the strategy's own files come next, and `auto`/`obfs`
    // follow — a module loaded after a caller that uses it is a Lua error at activation, not at
    // build time, which is the class of failure this whole iteration exists to stop shipping.
    let program = Nfqws2Program {
        lua: vec![Nfqws2LuaModule {
            name: "stallaware".to_owned(),
            asset: AssetRef {
                sha256: [0u8; 32],
                name: "stallaware.lua".to_owned(),
                size: 1,
            },
            functions: vec!["stall_arm".to_owned()],
        }],
        globals: Vec::new(),
        blobs: Vec::new(),
        profiles: vec![Nfqws2Profile {
            name: "p1".to_owned(),
            filter: filter(Proto::Tcp, &["443"]),
            steps: vec![Nfqws2Step::Desync {
                call: call("stall_arm", &[]),
            }],
        }],
    };
    assert_eq!(
        render(&z2_spec("bobr", program), LuaIndex::embedded()),
        vec![
            "--lua-init=@/opt/zapret2/lua/zapret-lib.lua",
            "--lua-init=@/opt/zapret2/lua/zapret-antidpi.lua",
            "--lua-init=@/zapret/stallaware.lua",
            "--name=p1",
            "--filter-tcp=443",
            "--lua-desync=stall_arm",
        ]
    );
}

#[test]
fn a_strategy_module_may_not_shadow_a_pinned_function() {
    // The pinned module is loaded first and defines the global, so a strategy that redefines
    // `fake` would silently run the engine's version and its own file would be dead weight — the
    // author's `--lua-desync=fake` would work, and not in the way the author wrote it. Refusing at
    // compile time is the only place the mistake is still visible.
    let program = Nfqws2Program {
        lua: vec![Nfqws2LuaModule {
            name: "shadow".to_owned(),
            asset: AssetRef {
                sha256: [0u8; 32],
                name: "shadow.lua".to_owned(),
                size: 1,
            },
            functions: vec!["fake".to_owned()],
        }],
        globals: Vec::new(),
        blobs: Vec::new(),
        profiles: vec![Nfqws2Profile {
            name: "p1".to_owned(),
            filter: filter(Proto::Tcp, &["443"]),
            steps: vec![Nfqws2Step::Desync {
                call: call("fake", &[]),
            }],
        }],
    };
    let error = crate::zapret::compile(
        &z2_spec("shadow", program),
        crate::zapret::CompileTarget::Nfqws2Argv,
    )
    .expect_err("a shadowing module is refused");
    assert!(
        error.to_string().contains("would win") || format!("{error:?}").contains("would win"),
        "{error:?}"
    );
}

#[test]
fn a_blob_is_references_by_the_name_the_engine_opens() {
    let program = Nfqws2Program {
        lua: Vec::new(),
        globals: Vec::new(),
        blobs: vec![neko_domain::Nfqws2Blob {
            name: "fake_tls".to_owned(),
            source: Nfqws2BlobSource::Asset {
                asset: neko_domain::AssetRef {
                    sha256: [0u8; 32],
                    name: "tls_clienthello_max_ru.bin".to_owned(),
                    size: 517,
                },
            },
        }],
        profiles: vec![Nfqws2Profile {
            name: "p".to_owned(),
            filter: filter(Proto::Tcp, &["443"]),
            steps: vec![Nfqws2Step::Desync {
                call: call("fake", &[("blob", Some("fake_tls"))]),
            }],
        }],
    };
    let rendered = render(&z2_spec("blob", program), LuaIndex::embedded());
    assert!(rendered.contains(&"--blob=fake_tls:@tls_clienthello_max_ru.bin".to_owned()));
}

#[test]
fn an_unknown_function_is_its_own_error_code() {
    let program = Nfqws2Program {
        lua: Vec::new(),
        globals: Vec::new(),
        blobs: Vec::new(),
        profiles: vec![Nfqws2Profile {
            name: "p".to_owned(),
            filter: filter(Proto::Tcp, &["443"]),
            steps: vec![Nfqws2Step::Desync {
                call: call("no_such_function", &[]),
            }],
        }],
    };
    let spec = z2_spec("unknown", program);
    let error = compile_spec(&spec, crate::zapret::CompileTarget::Nfqws2Argv)
        .expect_err("an unknown function is refused");
    assert_eq!(error.code, ErrorCode::ZapretLuaUnknownFunction);
    assert_eq!(error.incompatible.len(), 1);
}

#[test]
fn a_debug_module_function_is_refused() {
    let program = Nfqws2Program {
        lua: Vec::new(),
        globals: Vec::new(),
        blobs: Vec::new(),
        profiles: vec![Nfqws2Profile {
            name: "p".to_owned(),
            filter: filter(Proto::Tcp, &["443"]),
            steps: vec![Nfqws2Step::Desync {
                call: call("pcap_write", &[]),
            }],
        }],
    };
    let spec = z2_spec("debug", program);
    let error = compile_spec(&spec, crate::zapret::CompileTarget::Nfqws2Argv)
        .expect_err("a debug function is refused");
    assert_eq!(error.code, ErrorCode::ZapretIncompatibleField);
}

/// The label is the one token upstream fills with prose, and it is the one token the argv file
/// cannot carry as written. These are the names ZapretGUI's own `general ALT9 1.9.4` ships.
#[test]
fn a_profile_label_is_canonicalised_because_the_argv_file_cannot_carry_prose() {
    for (name, expected) in [
        ("Все сайты (айпи)", "vse-sayty-aypi"),
        ("Все сайты UDP (айпи)", "vse-sayty-udp-aypi"),
        ("Голосовые звонки/чаты", "golosovye-zvonki-chaty"),
        ("Исключения (RU сайты)", "isklyucheniya-ru-sayty"),
        ("Мои сайты", "moi-sayty"),
        ("youtube.com (интерфейс)", "youtube-com-interfeys"),
        (
            "googlevideo.com (CDN сервера)",
            "googlevideo-com-cdn-servera",
        ),
        ("discord.media (voice RTC)", "discord-media-voice-rtc"),
        ("rutor.info (.is)", "rutor-info-is"),
        ("Twitter/X", "twitter-x"),
        ("profile-a", "profile-a"),
        ("Roblox TCP", "roblox-tcp"),
    ] {
        assert_eq!(canonical_label(name), expected, "from {name:?}");
    }

    // Layer 2, the one that makes this total rather than tabular: scripts the table has never
    // heard of are spelled by code point instead of being passed through. The old table's
    // fall-through arm is what let an unknown name reach the transport and break the product.
    assert_eq!(canonical_label("اسم"), "u627u633u645");
    assert_eq!(canonical_label("中文"), "u4e2du6587");
    assert_eq!(canonical_label("αβ"), "u3b1u3b2");
    assert_eq!(
        canonical_label("من أمازون"),
        "u645u646-u623u645u627u632u648u646"
    );

    // Layer 3: a label of nothing but symbols and emoji carries nothing the transport can keep,
    // so it becomes the fallback rather than an empty argument or a stray separator.
    assert_eq!(canonical_label(""), "profile");
    assert_eq!(canonical_label("+++"), "profile");
    assert_eq!(canonical_label("😀🎉"), "profile");
    assert_eq!(canonical_label("один 😀 два"), "odin-dva");

    // The property the transport needs, stated over every shape of input at once: whatever the
    // upstream name is, the token it becomes is ASCII, non-empty and free of anything a shell
    // word-split could re-interpret — whitespace, quotes, globs, `$`.
    for name in [
        "Все сайты (айпи)",
        "Голосовые звонки/чаты",
        "اسم",
        "中文",
        "😀",
        "  ",
        "*",
        "$(rm -rf /)",
        "a\tb",
        "a\nb",
        "кириллица",
        "--name=x",
        "a';rm -rf /;echo '",
    ] {
        let label = canonical_label(name);
        assert!(
            label
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'),
            "{name:?} produced {label:?}, which the transport still cannot carry"
        );
        assert!(!label.is_empty(), "{name:?} produced an empty label");
        assert!(
            !label.starts_with('-') && !label.ends_with('-'),
            "{name:?} produced {label:?}, which reads as a flag or a trailing separator"
        );
    }
}

/// And the canonicalisation stays on the label: every other token is a network fact, and
/// rewriting one would change what the strategy does rather than what it is called.
#[test]
fn the_label_is_the_only_token_that_is_rewritten() {
    let program = Nfqws2Program {
        lua: Vec::new(),
        globals: Vec::new(),
        blobs: Vec::new(),
        profiles: vec![Nfqws2Profile {
            name: "Все сайты (айпи)".to_owned(),
            filter: filter(Proto::Tcp, &["443"]),
            steps: vec![Nfqws2Step::Desync {
                call: call(
                    "hostfakesplit",
                    &[("host", Some("Озон.рф")), ("repeats", Some("4"))],
                ),
            }],
        }],
    };
    let spec = z2_spec("label", program);
    let compiled = compile_spec(&spec, crate::zapret::CompileTarget::Nfqws2Argv)
        .expect("a one-profile program compiles");
    let CompiledZapretConfig::Argv(compiled) = compiled else {
        panic!("an argv target produces an argv");
    };
    let argv = compiled
        .argv
        .iter()
        .map(|token| token.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(
        argv.iter().any(|token| token == "--name=vse-sayty-aypi"),
        "the label is canonicalised: {argv:?}"
    );
    // The hostname the desync actually sends is untouched — transliterating it would point the
    // fake at a different host, which is a change in behaviour, not in spelling.
    assert!(
        argv.iter()
            .any(|token| token.contains("--lua-desync=hostfakesplit:host=Озон.рф")),
        "the host argument is verbatim: {argv:?}"
    );
}

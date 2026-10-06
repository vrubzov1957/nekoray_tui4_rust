//! The `nfqws2` backend: a zapret2 program in [`ZapretStrategySpec::nfqws2`] out as an argv
//! (handbook §9).
//!
//! Like the z1 argv backend this is a **pure function** of the strategy and a [`LuaIndex`]: no I/O,
//! no environment, no process. The token order it produces is a byte-for-byte contract fixed by
//! golden tests (handbook §9.2), because the container's `entrypoint.sh` word-splits the file and
//! the engine's own option parser is order-sensitive.
//!
//! # The token order
//!
//! ```text
//! --lua-init=@/opt/zapret2/lua/zapret-lib.lua      # always, first
//! --lua-init=@/opt/zapret2/lua/zapret-antidpi.lua  # always
//! [--lua-init=@/opt/zapret2/lua/zapret-auto.lua]   # only if a used function lives there
//! [--lua-init=@/opt/zapret2/lua/zapret-obfs.lua]   # same
//! <globals>                                        # in IR order
//! <blobs>                                          # in IR order
//! per profile: --name=…, filter flags, steps, --new (between profiles only)
//! ```
//!
//! `--qnum` is deliberately **not** here: [`crate::zapret::exit::argv_with_queue`] is the one place
//! that adds it, so the queue in the argv and the queue in the nftables rule cannot diverge
//! (handbook §9.2 note).
//!
//! # Module selection is data, not a guess
//!
//! `--lua-init` for `lib` and `antidpi` is unconditional; `auto` and `obfs` are added only when a
//! used function is defined there (handbook §9.2 rule 5). A function that is not in the pinned index
//! is [`ErrorCode::ZapretLuaUnknownFunction`], and one from the `tests`/`pcap` debug modules is a
//! plain refusal — both are things the engine would otherwise accept at start and then ignore.

use super::compiler::{IncompatibleField, ProfileAt, Report, filter_flags};
use super::lua_index::{LuaIndex, LuaModule};
use neko_domain::{
    ErrorCode, Nfqws2BlobSource, Nfqws2Call, Nfqws2GlobalKey, Nfqws2Step, ZapretStrategySpec,
};
use std::collections::BTreeSet;
use std::ffi::OsString;

/// Compile `spec`'s `nfqws2` program into its argv, recording refusals in `report`.
///
/// Returns the strategy's own flags; the caller adds `--qnum` and the process-level flags.
pub(super) fn compile(
    spec: &ZapretStrategySpec,
    index: &LuaIndex,
    report: &mut Report,
) -> Vec<OsString> {
    let mut argv = Vec::new();
    let Some(program) = &spec.nfqws2 else {
        report.fatal(IncompatibleField {
            profile: spec.name.clone(),
            op: String::new(),
            reason: "engine is nfqws2 but the strategy carries no nfqws2 program".to_owned(),
        });
        return argv;
    };

    // Structural invariants (V1–V6). A malformed program is a refusal, not a best-effort compile.
    if let Err(invalid) = spec.validate() {
        report.fatal(IncompatibleField {
            profile: spec.name.clone(),
            op: String::new(),
            reason: invalid.to_string(),
        });
        return argv;
    }

    // Which modules the program actually uses, and the names it gets wrong.
    let mut used: BTreeSet<LuaModule> = BTreeSet::new();
    let mut unknown: Vec<String> = Vec::new();
    for profile in &program.profiles {
        let at = ProfileAt::new(&spec.name, 0, &profile.name);
        for step in &profile.steps {
            let Nfqws2Step::Desync { call } = step else {
                continue;
            };
            match index.lookup(&call.func) {
                Some(module) if module.is_debug() => at.fatal(
                    report,
                    &call.func,
                    format!(
                        "`{}` lives in the debug module {} and a strategy may not depend on it",
                        call.func,
                        module.file()
                    ),
                ),
                Some(module) => {
                    used.insert(module);
                }
                None => unknown.push(call.func.clone()),
            }
        }
    }
    if !unknown.is_empty() {
        for func in &unknown {
            report.fatal(IncompatibleField {
                profile: spec.name.clone(),
                op: func.clone(),
                reason: format!(
                    "no Lua function named `{func}` exists in the pinned zapret2 Lua \
                     (lua_compat_ver {})",
                    index.compat_ver()
                ),
            });
        }
        // The one refusal with its own wire code: the user's fix is different (`nekotui doctor`,
        // rebuild the image) from the generic "this engine cannot express that".
        report.code = Some(ErrorCode::ZapretLuaUnknownFunction);
        return argv;
    }

    // `--lua-init`: always `lib` then `antidpi`, then `auto`/`obfs` only when used. The order is
    // part of the upstream contract (a module may depend on an earlier one), so it is fixed here
    // and never derived from the order the functions appear in the program.
    for module in [LuaModule::Lib, LuaModule::Antidpi] {
        push(
            &mut argv,
            format!("--lua-init=@{}", module.container_path()),
        );
    }
    for module in [LuaModule::Auto, LuaModule::Obfs] {
        if used.contains(&module) {
            push(
                &mut argv,
                format!("--lua-init=@{}", module.container_path()),
            );
        }
    }

    for global in &program.globals {
        push(
            &mut argv,
            format!("{}={}", global_flag(global.key), global.value),
        );
    }

    for blob in &program.blobs {
        let target = match &blob.source {
            Nfqws2BlobSource::Asset { asset } => format!("@{}", asset.name),
            Nfqws2BlobSource::Hex { hex } => hex.clone(),
            // Nothing to emit: `ApplyDefaultBlobs` already put this name in the engine's collection,
            // and a `--blob=` for it is the `duplicate blob name` error upstream's own presets avoid
            // by never declaring it. The declaration exists in the IR so that V5 can see the name a
            // `--lua-desync` argument refers to; it is not a command-line instruction.
            Nfqws2BlobSource::Engine => continue,
        };
        push(&mut argv, format!("--blob={}:{}", blob.name, target));
    }

    let last = program.profiles.len().saturating_sub(1);
    for (index, profile) in program.profiles.iter().enumerate() {
        push(&mut argv, format!("--name={}", profile.name));
        let at = ProfileAt::new(&spec.name, index, &profile.name);
        // The shared filter emitter; its returned names are unused here because an nfqws2 program
        // has no `Unknown` passthrough that could collide with them.
        let _ = filter_flags(&mut argv, &profile.filter, at, report);
        for step in &profile.steps {
            match step {
                Nfqws2Step::Payload { types } => {
                    push(&mut argv, format!("--payload={}", types.join(",")));
                }
                Nfqws2Step::OutRange { range } => {
                    push(&mut argv, format!("--out-range={range}"));
                }
                Nfqws2Step::InRange { range } => {
                    push(&mut argv, format!("--in-range={range}"));
                }
                Nfqws2Step::Desync { call } => {
                    push(&mut argv, format!("--lua-desync={}", render_call(call)));
                }
            }
        }
        if index < last {
            push(&mut argv, "--new".to_owned());
        }
    }

    argv
}

/// The flag name a global key spells.
const fn global_flag(key: Nfqws2GlobalKey) -> &'static str {
    match key {
        Nfqws2GlobalKey::CtrackDisable => "--ctrack-disable",
        Nfqws2GlobalKey::IpcacheLifetime => "--ipcache-lifetime",
        Nfqws2GlobalKey::IpcacheHostname => "--ipcache-hostname",
    }
}

/// `func[:k[=v]]…` — the value after `--lua-desync=`.
fn render_call(call: &Nfqws2Call) -> String {
    let mut rendered = call.func.clone();
    for arg in &call.args {
        rendered.push(':');
        rendered.push_str(&arg.key);
        if let Some(value) = &arg.value {
            rendered.push('=');
            rendered.push_str(value);
        }
    }
    rendered
}

fn push(argv: &mut Vec<OsString>, token: String) {
    argv.push(OsString::from(token));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zapret::compiler::compile as compile_spec;
    use crate::zapret::lua_index::LuaIndex;
    use neko_domain::{
        EngineFamily, FilterSet, Nfqws2Arg, Nfqws2Global, Nfqws2Profile, Nfqws2Program, PortSpec,
        Proto, ZapretStrategyId, ZapretStrategySpec,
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
    fn a_blob_is_references_by_the_name_the_engine_opens() {
        let program = Nfqws2Program {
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
}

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
//! [--lua-init=@/zapret/<module>.lua]               # a strategy-owned module, in IR order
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
use std::collections::{BTreeMap, BTreeSet};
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
    // The strategy's own modules, by the function each one defines. Built once so that the lookup
    // below is "pinned Lua, else this strategy's Lua, else a refusal" rather than a search per call.
    let mut custom: BTreeMap<&str, &str> = BTreeMap::new();
    for module in &program.lua {
        for function in &module.functions {
            // A name the pinned Lua already defines is refused rather than resolved: two definitions
            // of one global mean the engine's load order decides which one runs, and neither this
            // compiler nor the user can see which that is. The pinned module is loaded first, so the
            // strategy's copy would silently lose — a strategy that compiles and does something other
            // than what it says.
            if let Some(pinned) = index.lookup(function) {
                report.fatal(IncompatibleField {
                    profile: spec.name.clone(),
                    op: function.clone(),
                    reason: format!(
                        "the strategy's module {:?} defines `{function}`, which the pinned Lua \
                         already defines in {}; the pinned module loads first and would win",
                        module.name,
                        pinned.file()
                    ),
                });
                continue;
            }
            custom.insert(function.as_str(), module.name.as_str());
        }
    }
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
                // A function of the strategy's own module is a resolution, not an unknown name.
                None if custom.contains_key(call.func.as_str()) => {}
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
    // The strategy's own modules, in IR order and **all of them**, not only the used ones: they are
    // one or two files the strategy already carries, and a module the program lists but no step calls
    // is a strategy author's declaration rather than an error. Filtering by use would make the argv
    // depend on the call graph, which is a second way to decide what is loaded.
    for module in &program.lua {
        push(
            &mut argv,
            format!(
                "--lua-init=@{}/{}",
                super::exit::ENGINE_CWD,
                module.file_name()
            ),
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
        push(
            &mut argv,
            format!("--name={}", canonical_label(&profile.name)),
        );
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

/// The form a profile's **label** takes on the command line.
///
/// `--name` is the only token in an nfqws2 program that is prose rather than a network fact, and it
/// is prose taken verbatim from an upstream preset — ZapretGUI's own `general ALT9 1.9.4` names its
/// profiles `Все сайты (айпи)` and `Голосовые звонки/чаты`. Every other token is something the engine
/// acts on (`--hostlist=`, `--lua-desync=host=…`), so this canonicalisation is applied **here and
/// nowhere else**: rewriting a hostname or a blob name would change what the strategy does, while
/// rewriting a label cannot. The engine uses it for two things only — `dp->name` in its own log
/// lines, and the `profile_name` field of the table it hands to a Lua function — and no function in
/// the pinned index reads that field, so no desynchronisation decision can depend on the spelling.
///
/// Why it has to be rewritten at all: the label crosses a boundary the rest of the argv does not
/// survive either, but this is the one place upstream actually puts free text. [`crate::zapret::exit`]
/// writes the argv into a file the container's entrypoint reads, and a token containing whitespace
/// is not one token on the far side of that file. The alternative — refusing the strategy, which is
/// what happened — costs more than the label is worth: two of the shipped zapret2 presets became
/// unrunnable, and the refusal aborted the sweep that met them (ADR-0094).
///
/// The rules are the ones a canonical slug uses, because that is what a label crossing a
/// byte-oriented boundary has needed since URLs: transliterate to ASCII, fold to lower case, keep
/// `[a-z0-9]`, map every other run of characters to a single `-`, and trim. Deterministic and
/// total — any input yields a token the transport can carry, so no upstream name can take the
/// product down again.
///
/// It is **not** injective, and that is accepted: two labels that differ only in punctuation collapse
/// to the same slug. The cost is a log line that does not say which of the two a profile was, and the
/// price of making it injective — a numeric suffix that moves when a preset gains a profile — is a
/// label that means something different after every upstream release.
fn canonical_label(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut pending_separator = false;
    for ch in transliterate(name).chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_separator && !slug.is_empty() {
                slug.push('-');
            }
            pending_separator = false;
            slug.push(ch.to_ascii_lowercase());
        } else {
            pending_separator = true;
        }
    }
    if slug.is_empty() {
        // A label made entirely of characters the slug drops — `+++`, or a Cyrillic string the
        // transliteration table has no entry for. `profile` is what the engine's own log then says,
        // which is honest: the upstream name carried nothing the transport could keep.
        "profile".to_owned()
    } else {
        slug
    }
}

/// Cyrillic and accented Latin in, ASCII out; **every other character** accounted for by a rule
/// rather than by a table.
///
/// Three layers, and the order is the point:
///
/// 1. **A table**, for the two scripts a preset is actually written in — Cyrillic, and Latin with a
///    diacritic. It exists for readability alone: `Все сайты (айпи)` should read as `vse-sayty-aypi`
///    in an engine log, not as six escape sequences. A transliteration table cannot be derived from
///    Unicode data, so every transliterator has one.
/// 2. **An escape**, for any *other* character Unicode calls alphabetic or numeric — Arabic, Greek,
///    CJK, Hebrew, Devanagari, anything the table has never heard of. It becomes `u` plus its code
///    point in lowercase hex, which is ASCII, distinct, and needs no knowledge of the script. This is
///    the layer that makes the function **total**: the table can be as incomplete as it likes and no
///    input can reach the transport unmangled, which is the failure this whole function exists to
///    prevent. A table that silently passed unknown characters through was the bug.
/// 3. **A separator**, for everything else: punctuation, whitespace, symbols, emoji, control
///    characters. Those carry no information a label needs and cannot be spelled in ASCII anyway, so
///    they become the `-` the slug collapses.
///
/// No Unicode-normalisation dependency is taken, deliberately. `NFKD` would fold accented Latin
/// without a table, but it would not touch Cyrillic — the script that actually needs folding here —
/// so the table stays either way, and a crate pulled into `neko-runtime` to replace forty lines of
/// it would have to be worth more than a log line.
fn transliterate(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            // First, before the table and before the escape: an ASCII letter or digit is already
            // exactly what the transport can carry — `UDP` in a preset is three characters, not
            // three code points to spell.
            ch if ch.is_ascii_alphanumeric() => out.push(ch),
            'а' | 'А' => out.push_str("a"),
            'б' | 'Б' => out.push_str("b"),
            'в' | 'В' => out.push_str("v"),
            'г' | 'Г' | 'ґ' | 'Ґ' => out.push_str("g"),
            'д' | 'Д' => out.push_str("d"),
            'е' | 'Е' | 'ё' | 'Ё' | 'э' | 'Э' | 'є' | 'Є' => out.push_str("e"),
            'ж' | 'Ж' => out.push_str("zh"),
            'з' | 'З' => out.push_str("z"),
            'и' | 'И' | 'і' | 'І' => out.push_str("i"),
            'й' | 'Й' => out.push_str("y"),
            'ї' | 'Ї' => out.push_str("yi"),
            'к' | 'К' => out.push_str("k"),
            'л' | 'Л' => out.push_str("l"),
            'м' | 'М' => out.push_str("m"),
            'н' | 'Н' => out.push_str("n"),
            'о' | 'О' => out.push_str("o"),
            'п' | 'П' => out.push_str("p"),
            'р' | 'Р' => out.push_str("r"),
            'с' | 'С' => out.push_str("s"),
            'т' | 'Т' => out.push_str("t"),
            'у' | 'У' => out.push_str("u"),
            'ф' | 'Ф' => out.push_str("f"),
            'х' | 'Х' => out.push_str("h"),
            'ц' | 'Ц' => out.push_str("c"),
            'ч' | 'Ч' => out.push_str("ch"),
            'ш' | 'Ш' => out.push_str("sh"),
            'щ' | 'Щ' => out.push_str("sch"),
            'ы' | 'Ы' => out.push('y'),
            // The two signs have no sound of their own and no Latin spelling: dropping them is what
            // every transliteration table does, and `ъедут` should not become `-edut`.
            'ъ' | 'Ъ' | 'ь' | 'Ь' => {}
            'ю' | 'Ю' => out.push_str("yu"),
            'я' | 'Я' => out.push_str("ya"),
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' =>
            {
                out.push('a');
            }
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'È' | 'É' | 'Ê' | 'Ë' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'Ì' | 'Í' | 'Î' | 'Ï' => out.push('i'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => {
                out.push('o')
            }
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'Ù' | 'Ú' | 'Û' | 'Ü' => out.push('u'),
            'ñ' | 'Ñ' => out.push('n'),
            'ç' | 'Ç' => out.push('c'),
            'š' | 'Š' | 'ß' => out.push_str("s"),
            'ž' | 'Ž' => out.push('z'),
            'č' | 'Č' => out.push('c'),
            'ř' | 'Ř' => out.push('r'),
            'ł' | 'Ł' => out.push('l'),
            'ż' | 'Ż' => out.push('z'),
            'ć' | 'Ć' => out.push('c'),
            'ń' | 'Ń' => out.push('n'),
            'ś' | 'Ś' => out.push('s'),
            'ý' | 'Ý' => out.push('y'),
            'þ' | 'Þ' => out.push_str("th"),
            'ð' | 'Ð' => out.push('d'),
            'æ' | 'Æ' => out.push_str("ae"),
            'œ' | 'Œ' => out.push_str("oe"),
            // Layer 2 — the last arm the table falls through to, and the one that makes this total.
            // A character the table does not know is still a character the caller wrote, so it is
            // *spelled* rather than dropped: `u` plus its code point in lowercase hex. `is_alphanumeric`
            // is Unicode's own answer to "is this a letter or a number in some script", so this arm
            // covers Arabic, Greek, CJK, Hebrew and every script this file has never heard of —
            // without knowing their names, and without a new upstream alphabet being able to break
            // the product the way an unknown Cyrillic name did.
            other if other.is_alphanumeric() => out.push_str(&format!("u{:x}", u32::from(other))),
            // Layer 3: punctuation, whitespace, symbols, emoji, control characters. Not
            // alphanumeric, so not a letter or a digit of any script — they become the separator the
            // slug collapses. Nothing here can reach the transport.
            _ => out.push(' '),
        }
    }
    out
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
            ("git.zapret.moe", "git-zapret-moe"),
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
}

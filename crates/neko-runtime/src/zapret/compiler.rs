//! `zapretd` TOML backend: [`ZapretStrategySpec`] in, a loadable strategy file out.
//!
//! `zapretd` (`naladwepo/zapret-for-mac`) reads its strategies from TOML files, and the shape of
//! those files is a hard contract rather than a convention: its loader is
//! `github.com/BurntSushi/toml` and `internal/strategy/load.go` inspects `MetaData.Undecoded()`,
//! so **any key the Go structs do not declare makes the file fail to load**. This module therefore
//! writes exactly the declared schema and nothing else, and a unit test in this file guards that
//! property by asserting the emitted key set against a transcription of the consumer's schema.
//!
//! # The projection is lossy, and that is recorded rather than hidden
//!
//! The TOML schema is narrower than the IR in two places, both of them the consumer's own design
//! decisions rather than mistakes on our side:
//!
//! | IR | Schema | What happens |
//! |---|---|---|
//! | [`FakePayloads::tls`]/[`http`](FakePayloads::http)/[`quic`](FakePayloads::quic) hold every value the source passed | [`FakeSpec`] keeps one `String` per kind | the last value wins, matching the reference `batconv`; the count and the dropped values go into [`CompiledToml::losses`] |
//! | [`FakePayloads::unknown`] | no key at all | dropped, and recorded in [`CompiledToml::losses`] |
//!
//! Everything else round-trips. A strategy whose projection dropped nothing reports
//! `losses.is_empty()`, so a caller can tell "the engine can do exactly this" from "the engine can
//! do something close to this" without diffing TOML.
//!
//! # Refusing beats emitting something that means something else
//!
//! Three things in the IR have no representation at all, and the compiler returns
//! [`ErrorCode::ZapretIncompatibleField`] rather than writing a file that silently does less than
//! the user asked for (handbook §11.2):
//!
//! - [`Technique::Unknown`] — the forward-compatibility escape hatch. `zapretd` resolves `op` names
//!   through a registry (`internal/desync/registry.go`), so an unrecognised name is a load failure.
//! - [`Technique::Tamper`] — bare. `zapretd`'s `checkOpNeeds` rejects a `tamper` op with no knob in
//!   its `mod` map, and IR v1 has no home for those knobs.
//! - A [`Technique::WsSize`] whose size or scale is outside the range the loader parses, a
//!   `badseq_increment` that does not fit the schema's `int32`, and a `host_mod` key that
//!   `hostfakesplit` does not read.
//!
//! # What the IR cannot reach, and why that is not a gap here
//!
//! `neko-import` already refuses the `winws` flags whose knobs IR v1 does not model
//! (`--dpi-desync-fakedsplit-mod`, `--dpi-desync-udplen-increment`, `--dpi-desync-ipfrag-pos-*`,
//! `--wssize-cutoff`, …). Those knobs therefore cannot arrive here, which is why this module has no
//! refusal for them: adding one would be dead code pretending to be a safety net.
//!
//! # Asset names are file names on purpose
//!
//! [`AssetRef::name`] is written into the TOML verbatim, because that is the only spelling the
//! loader accepts: it resolves a fake value against its `FakesDir` and hard-errors when the file is
//! missing. Nothing here touches the filesystem — materialising the assets under their names is the
//! engine supervisor's job, not the compiler's. The path-traversal rule of handbook §23 still holds:
//! `neko-import` only ever puts a validated plain file name into [`AssetRef::name`], and
//! [`crate::zapret::compiler`] never joins it with a directory.

use neko_domain::{
    AssetRef, ErrorCode, FakePayload, FakePayloads, FilterSet, Fooling, IpIdMode, PortSpec, Proto,
    PublicError, StrategyProvenance, Technique, ZapretProfile, ZapretStrategySpec,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;

/// A compiled `zapretd` strategy file, plus the record of what the schema could not carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledToml {
    /// The TOML document, ready to be written next to the other strategy files.
    pub toml: String,
    /// One line per knob the schema could not express, naming the strategy, the profile and the op.
    /// Empty when the projection was lossless.
    pub losses: Vec<String>,
}

impl CompiledToml {
    /// `true` when the projection dropped nothing, so the engine will run exactly what the IR says.
    #[must_use]
    pub fn is_lossless(&self) -> bool {
        self.losses.is_empty()
    }
}

/// Compile `spec` into a `zapretd` strategy file.
///
/// # Errors
///
/// Returns [`ErrorCode::ZapretIncompatibleField`] when the spec carries a technique or a knob the
/// `zapretd` schema cannot express; the message names the strategy, the profile and the op, and the
/// detail says which knob is at fault and what the schema accepts instead. Returns
/// [`ErrorCode::Internal`] if the compiled document cannot be serialised, which would be a bug in
/// this module rather than anything about the input.
pub fn to_toml(spec: &ZapretStrategySpec) -> Result<CompiledToml, PublicError> {
    let mut losses = Vec::new();
    let mut profiles = Vec::with_capacity(spec.profiles.len());
    for (index, profile) in spec.profiles.iter().enumerate() {
        profiles.push(compile_profile(spec, index, profile, &mut losses)?);
    }

    let file = File {
        name: spec.name.clone(),
        description: spec.description.clone().unwrap_or_default(),
        source: source_of(spec),
        window: WindowSpec {
            tcp: port_tokens(&spec.window.tcp),
            udp: port_tokens(&spec.window.udp),
        },
        profile: profiles,
    };

    let toml = toml::to_string(&file).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            format!("could not render strategy {:?} as TOML", spec.name),
        )
        .detail(error.to_string())
    })?;

    Ok(CompiledToml { toml, losses })
}

// ---------------------------------------------------------------------------------------------
// Profiles
// ---------------------------------------------------------------------------------------------

fn compile_profile(
    spec: &ZapretStrategySpec,
    index: usize,
    profile: &ZapretProfile,
    losses: &mut Vec<String>,
) -> Result<ProfileSpec, PublicError> {
    // `winws` gates `--dpi-desync-any-protocol` on the whole profile while the schema carries it per
    // op. `neko-import` refuses a profile whose flag no op can carry, and copies the flag onto every
    // op that has the field — so "some op carries it" is exactly the profile's value, and spreading
    // it back over every op reproduces both `winws` and the reference converter. It matters: an
    // `ip_id` op sitting next to an any-protocol `fake` must be any-protocol too.
    let any_protocol = profile.ops.iter().any(Technique::any_protocol);

    let mut ops = Vec::with_capacity(profile.ops.len());
    for (op_index, technique) in profile.ops.iter().enumerate() {
        ops.push(compile_op(
            spec,
            index,
            op_index,
            technique,
            any_protocol,
            losses,
        )?);
    }

    Ok(ProfileSpec {
        name: profile.name.clone(),
        cutoff: profile.cutoff.clone(),
        start: None,
        on_unsupported: None,
        filter: compile_filter(&profile.filter),
        ops,
    })
}

fn compile_filter(filter: &FilterSet) -> FilterSpec {
    FilterSpec {
        proto: match filter.proto {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
            Proto::Any => "any",
        }
        .to_owned(),
        ports: port_tokens(&filter.ports),
        l3: filter.l3.clone(),
        l7: filter.l7.clone(),
        hostlist: asset_names(&filter.hostlist),
        hostlist_domains: filter.hostlist_domains.clone(),
        hostlist_exclude: asset_names(&filter.hostlist_exclude),
        hostlist_exclude_domains: filter.hostlist_exclude_domains.clone(),
        hostlist_auto: None,
        ipset: asset_names(&filter.ipset),
        ipset_exclude: asset_names(&filter.ipset_exclude),
    }
}

// ---------------------------------------------------------------------------------------------
// Ops
// ---------------------------------------------------------------------------------------------

/// Where an op sits, so a refusal can point at it instead of at the whole strategy.
#[derive(Debug, Clone, Copy)]
struct OpAt<'a> {
    strategy: &'a str,
    profile: usize,
    op: usize,
    name: &'a str,
}

impl OpAt<'_> {
    /// A refusal: the IR says something this engine's schema cannot say.
    fn refuse(self, detail: impl fmt::Display) -> PublicError {
        PublicError::new(
            ErrorCode::ZapretIncompatibleField,
            format!(
                "strategy {:?}, profile {}, op {} ({}): zapretd cannot express this strategy",
                self.strategy, self.profile, self.op, self.name
            ),
        )
        .detail(detail.to_string())
    }
}

impl fmt::Display for OpAt<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: profile {}, op {} ({})",
            self.strategy, self.profile, self.op, self.name
        )
    }
}

fn compile_op(
    spec: &ZapretStrategySpec,
    profile_index: usize,
    op_index: usize,
    technique: &Technique,
    any_protocol: bool,
    losses: &mut Vec<String>,
) -> Result<OpSpec, PublicError> {
    let at = OpAt {
        strategy: &spec.name,
        profile: profile_index,
        op: op_index,
        name: op_label(technique),
    };
    let name = op_name(technique).ok_or_else(|| {
        at.refuse(match technique {
            Technique::Unknown { key, value } => format!(
                "{key}={value} has no op in zapretd's registry, and its loader rejects an op name it \
                 does not know; this strategy needs an engine the IR cannot target yet"
            ),
            _ => "a bare tamper op would forward the request unchanged, and IR v1 has no home for \
                  the mod keys that would make it do something"
                .to_owned(),
        })
    })?;

    let mut op = OpSpec::new(name, any_protocol);
    apply_knobs(&mut op, technique, at, losses)?;
    Ok(op)
}

/// The `zapretd` op spelling for a technique, or `None` when the registry has no such op.
fn op_name(technique: &Technique) -> Option<&'static str> {
    Some(match technique {
        Technique::Fake { .. } => "fake",
        Technique::FakeKnown { .. } => "fakeknown",
        Technique::Rst { ack: false } => "rst",
        // `rst_ack` is not a spelling zapretd knows; its `--dpi-desync=rst_ack` equivalent is
        // registered as `rstack`.
        Technique::Rst { ack: true } => "rstack",
        Technique::SynData { .. } => "syndata",
        Technique::Block => "block",
        Technique::FakedSplit { .. } => "fakedsplit",
        Technique::FakedDisorder { .. } => "fakeddisorder",
        Technique::HostFakeSplit { .. } => "hostfakesplit",
        Technique::Multisplit { .. } => "multisplit",
        Technique::Multidisorder { .. } => "multidisorder",
        Technique::TlsRec => "tlsrec",
        Technique::Udplen => "udplen",
        Technique::IpFrag1 => "ipfrag1",
        Technique::IpFrag2 => "ipfrag2",
        Technique::HopByHop => "hopbyhop",
        Technique::DestOpt => "destopt",
        Technique::WsSize { .. } => "wssize",
        Technique::IpId { .. } => "ip_id",
        Technique::Tamper | Technique::Unknown { .. } => return None,
    })
}

/// How an op is named in a refusal or a loss line.
fn op_label(technique: &Technique) -> &'static str {
    match technique {
        Technique::Tamper => "tamper",
        Technique::Unknown { .. } => "unknown",
        other => op_name(other).unwrap_or("unknown"),
    }
}

fn apply_knobs(
    op: &mut OpSpec,
    technique: &Technique,
    at: OpAt<'_>,
    losses: &mut Vec<String>,
) -> Result<(), PublicError> {
    match technique {
        // The `fake` family: the blob table, plus the knobs that only mean something beside it.
        Technique::Fake {
            repeats,
            fooling,
            tls_mod,
            badseq_increment,
            fake,
            ..
        } => {
            op.repeats = *repeats;
            op.fooling = fooling_tokens(fooling);
            op.tls_mod.clone_from(tls_mod);
            op.badseq_increment = badseq_token(*badseq_increment, at)?;
            op.fake = fake_spec(fake, at, losses)?;
        }
        // Neither of these carries a knob: the op name is the whole meaning, so only the repeat count
        // survives.
        Technique::FakeKnown { repeats } | Technique::FakedDisorder { repeats } => {
            op.repeats = *repeats;
        }
        // The split family. `split_pos` becomes `pos`, which the loader treats as an opaque list of
        // nfqws position tokens, so the IR does not have to interpret `midsld` or `sniext+1`.
        Technique::FakedSplit {
            repeats,
            fooling,
            badseq_increment,
            pattern,
            split_pos,
            ..
        } => {
            op.repeats = *repeats;
            op.fooling = fooling_tokens(fooling);
            op.badseq_increment = badseq_token(*badseq_increment, at)?;
            op.pattern.clone_from(pattern);
            op.pos.clone_from(split_pos);
        }
        Technique::HostFakeSplit {
            repeats,
            fooling,
            host_mod,
            ..
        } => {
            op.repeats = *repeats;
            op.fooling = fooling_tokens(fooling);
            op.r#mod = host_mod_table(host_mod.as_deref(), at)?;
        }
        Technique::Multisplit {
            split_pos,
            seqovl,
            seqovl_pattern,
            ..
        }
        | Technique::Multidisorder {
            split_pos,
            seqovl,
            seqovl_pattern,
            ..
        } => {
            op.pos.clone_from(split_pos);
            op.seqovl = *seqovl;
            op.seqovl_pattern = seqovl_pattern.as_ref().map(|asset| asset.name.clone());
        }
        // The op name carries the whole meaning: there is no knob to attach.
        Technique::Rst { .. }
        | Technique::SynData { .. }
        | Technique::Block
        | Technique::TlsRec
        | Technique::Udplen
        | Technique::IpFrag1
        | Technique::IpFrag2
        | Technique::HopByHop
        | Technique::DestOpt => {}
        Technique::WsSize { size, shift } => op.wssize = Some(wssize_token(*size, *shift, at)?),
        Technique::IpId { mode } => op.mode = Some(ip_id_token(*mode).to_owned()),
        // Refused before this point, because the op name itself is unusable.
        Technique::Tamper | Technique::Unknown { .. } => {
            return Err(at.refuse("this op has no zapretd spelling"));
        }
    }
    Ok(())
}

/// `zero` or `seq`; the IR has no variant for the schema's other three modes.
fn ip_id_token(mode: IpIdMode) -> &'static str {
    match mode {
        IpIdMode::Zero => "zero",
        IpIdMode::Seq => "seq",
    }
}

/// `"<size>[:<scale>]"`, bounded the way the loader bounds it.
///
/// `parseWSSize` accepts a size up to 65535 and a scale up to 255, and `checkOpNeeds` rejects a zero
/// size because the op would then leave the window alone. All three are refusals here so the failure
/// names the strategy rather than a TOML file the user never wrote.
fn wssize_token(size: u32, shift: Option<u32>, at: OpAt<'_>) -> Result<String, PublicError> {
    if size == 0 || size > u32::from(u16::MAX) {
        return Err(at.refuse(format!(
            "wssize size {size} is outside 1..=65535, which is what zapretd parses"
        )));
    }
    match shift {
        None => Ok(size.to_string()),
        // The loader reads the scale as one byte, so the conversion *is* the range check.
        Some(scale) => match u8::try_from(scale) {
            Ok(scale) => Ok(format!("{size}:{scale}")),
            Err(_) => Err(at.refuse(format!(
                "wssize scale {scale} is outside 0..=255, which is what zapretd parses"
            ))),
        },
    }
}

/// The schema's `badseq_increment` is an `int32`; the IR's counter is unsigned.
fn badseq_token(value: Option<u32>, at: OpAt<'_>) -> Result<Option<i32>, PublicError> {
    match value {
        None => Ok(None),
        Some(value) => i32::try_from(value).map(Some).map_err(|_| {
            at.refuse(format!(
                "badseq_increment {value} does not fit the schema's int32, so the engine would read a \
                 different number"
            ))
        }),
    }
}

/// Split `--dpi-desync-hostfakesplit-mod`'s raw value into the schema's `mod` table.
///
/// The flag's value is `key=value,key=value`; the reference converter writes the same pairs as a
/// table. `hostfakesplit` is the only op the IR can attach mod keys to, and it reads exactly `host`,
/// `altorder` and `midhost` — a key it does not read is a load error, so it is refused here.
/// `altorder` is additionally checked against the range the loader enforces for this op (0 or 1);
/// the two remaining values are opaque strings.
fn host_mod_table(
    raw: Option<&str>,
    at: OpAt<'_>,
) -> Result<Option<BTreeMap<String, String>>, PublicError> {
    let Some(raw) = raw else {
        return Ok(None);
    };

    let mut table = BTreeMap::new();
    for entry in raw.split(',').filter(|entry| !entry.is_empty()) {
        let Some((key, value)) = entry.split_once('=') else {
            return Err(at.refuse(format!(
                "hostfakesplit mod entry {entry:?} is not <key>=<value>"
            )));
        };
        match key {
            "host" | "midhost" => {}
            "altorder" => check_alt_order(value, at)?,
            other => {
                return Err(at.refuse(format!(
                    "hostfakesplit does not read the mod key {other:?}; it reads host, altorder and \
                     midhost"
                )));
            }
        }
        table.insert(key.to_owned(), value.to_owned());
    }

    Ok(if table.is_empty() { None } else { Some(table) })
}

fn check_alt_order(value: &str, at: OpAt<'_>) -> Result<(), PublicError> {
    // `checkAltOrder`: hostfakesplit only has orderings 0 and 1.
    let order = value.parse::<i64>().map_err(|_| {
        at.refuse(format!(
            "hostfakesplit altorder {value:?} is not a number; use 0 or 1"
        ))
    })?;
    if (0..=1).contains(&order) {
        Ok(())
    } else {
        Err(at.refuse(format!("hostfakesplit altorder {order} is outside 0..=1")))
    }
}

// ---------------------------------------------------------------------------------------------
// Fake payloads
// ---------------------------------------------------------------------------------------------

/// Project [`FakePayloads`] onto the schema's narrower `FakeSpec`, recording what it dropped.
///
/// `tls`, `http` and `quic` are a single `String` in the schema while `winws` cycles every value the
/// source passed. The reference converter keeps the last one and writes a generated comment about
/// the rest; this does the same, into [`CompiledToml::losses`]. `unknown` has no key at all.
fn fake_spec(
    payloads: &FakePayloads,
    at: OpAt<'_>,
    losses: &mut Vec<String>,
) -> Result<FakeSpec, PublicError> {
    if !payloads.unknown.is_empty() {
        losses.push(format!(
            "{at}: --dpi-desync-fake-unknown was given {} value(s) ({}); the zapretd schema has no \
             key for unknown-protocol payloads, so they were dropped",
            payloads.unknown.len(),
            describe_payloads(&payloads.unknown)
        ));
    }

    Ok(FakeSpec {
        tls: single_payload("tls", &payloads.tls, at, losses)?,
        http: single_payload("http", &payloads.http, at, losses)?,
        quic: single_payload("quic", &payloads.quic, at, losses)?,
        discord: all_payloads(&payloads.discord, at)?,
        stun: all_payloads(&payloads.stun, at)?,
        unknown_udp: all_payloads(&payloads.unknown_udp, at)?,
        // `syndata` is a `FakeSpec` key the reference sets from `--dpi-desync-fake-syndata`, which
        // IR v1 has no home for and `neko-import` therefore refuses. Nothing to project.
        syndata: None,
    })
}

/// A schema `String` field: the last value wins, and the rest is recorded as a loss.
fn single_payload(
    kind: &str,
    values: &[FakePayload],
    at: OpAt<'_>,
    losses: &mut Vec<String>,
) -> Result<Option<String>, PublicError> {
    let Some((last, rest)) = values.split_last() else {
        return Ok(None);
    };
    if !rest.is_empty() {
        losses.push(format!(
            "{at}: --dpi-desync-fake-{kind} was given {} values ({}); the zapretd schema keeps one \
             per op, so {} was written and {} dropped",
            values.len(),
            describe_payloads(values),
            describe_payload(last),
            describe_payloads(rest)
        ));
    }
    Ok(Some(fake_value(last, at)?))
}

/// A schema `[]string` field: every value survives, in order.
fn all_payloads(values: &[FakePayload], at: OpAt<'_>) -> Result<Vec<String>, PublicError> {
    values
        .iter()
        .map(|payload| fake_value(payload, at))
        .collect()
}

fn describe_payloads(values: &[FakePayload]) -> String {
    values
        .iter()
        .map(describe_payload)
        .collect::<Vec<_>>()
        .join(", ")
}

/// One fake payload in the spelling the loader understands.
fn fake_value(payload: &FakePayload, at: OpAt<'_>) -> Result<String, PublicError> {
    Ok(match payload {
        // `!` is the loader's spelling for its own built-in ClientHello; `^!` is how a shell escapes
        // it, and `neko-import` already unescaped it.
        FakePayload::BuiltIn => "!".to_owned(),
        FakePayload::Literal { bytes } if bytes.starts_with("0x") => bytes.clone(),
        // Anything that is not `0x…` would be read as a file name to look up in the fakes
        // directory, which is not what a literal means.
        FakePayload::Literal { bytes } => {
            return Err(at.refuse(format!(
                "fake payload literal {bytes:?} is not spelled 0x…; zapretd would read it as a file \
                 name and look for a blob that does not exist"
            )));
        }
        FakePayload::Asset { asset } => asset.name.clone(),
    })
}

fn describe_payload(payload: &FakePayload) -> String {
    match payload {
        FakePayload::BuiltIn => "\"!\"".to_owned(),
        FakePayload::Literal { bytes } => bytes.clone(),
        FakePayload::Asset { asset } => asset.name.clone(),
    }
}

/// [`Fooling::as_str`] is the same vocabulary the IR serialises, so the tokens go out verbatim.
fn fooling_tokens(fooling: &[Fooling]) -> Vec<String> {
    fooling
        .iter()
        .map(|value| value.as_str().to_owned())
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Small conversions
// ---------------------------------------------------------------------------------------------

fn port_tokens(ports: &[PortSpec]) -> Vec<String> {
    ports.iter().map(|port| port.as_str().to_owned()).collect()
}

fn asset_names(assets: &[AssetRef]) -> Vec<String> {
    assets.iter().map(|asset| asset.name.clone()).collect()
}

fn source_of(spec: &ZapretStrategySpec) -> Option<String> {
    match &spec.provenance {
        StrategyProvenance::BatConvert { source_file, .. } => Some(source_file.clone()),
        StrategyProvenance::Manual | StrategyProvenance::Imported => None,
    }
}

/// `skip_serializing_if` for a `bool` that must stay out of the file when it is `false`.
///
/// The reference signature is serde's, not ours: `skip_serializing_if` always hands the predicate a
/// borrow of the field, so taking `bool` by value would not compile at the attribute.
#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_false(value: &bool) -> bool {
    !*value
}

// ---------------------------------------------------------------------------------------------
// Transcription of the consumer's schema
// ---------------------------------------------------------------------------------------------
//
// Every struct below mirrors one Go struct in `zapret-for-mac/internal/strategy/types.go`,
// field for field and key for key. Fields the IR has no source for are declared anyway and left at
// `None`: this struct is the contract, and a partial transcription would make the schema guard in
// the tests meaningless. Scalars and arrays are declared before nested tables because TOML requires
// a table's keys to be emitted before the table itself.

#[derive(Debug, Serialize)]
struct File {
    name: String,
    description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    window: WindowSpec,
    profile: Vec<ProfileSpec>,
}

#[derive(Debug, Serialize)]
struct WindowSpec {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tcp: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    udp: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ProfileSpec {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cutoff: Option<String>,
    /// `--dpi-desync-start`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<String>,
    /// `degrade`/`skip`/`error`; IR v1 has no source for it, and the loader defaults to `degrade`.
    #[serde(skip_serializing_if = "Option::is_none")]
    on_unsupported: Option<String>,
    filter: FilterSpec,
    ops: Vec<OpSpec>,
}

#[derive(Debug, Serialize)]
struct FilterSpec {
    proto: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ports: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    l3: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    l7: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hostlist: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hostlist_domains: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hostlist_exclude: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    hostlist_exclude_domains: Vec<String>,
    /// `--hostlist-auto`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    hostlist_auto: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ipset: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    ipset_exclude: Vec<String>,
}

#[derive(Debug, Serialize)]
struct OpSpec {
    op: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeats: Option<u8>,
    /// `--dpi-desync-ttl`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    fooling: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    badseq_increment: Option<i32>,
    /// `--dpi-desync-badack-increment`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    badack_increment: Option<i32>,
    /// `--dpi-desync-ts-increment`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    ts_increment: Option<i32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pos: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seqovl: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seqovl_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tls_mod: Option<String>,
    /// `--dpi-desync-udplen-increment`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    udplen_increment: Option<i32>,
    /// `--dpi-desync-udplen-pattern`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    udplen_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wssize: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    /// `--dpi-desync-ipfrag-pos-*`; IR v1 has no source for it, so the loader's per-protocol
    /// defaults (32 for TCP, 8 for UDP) apply.
    #[serde(skip_serializing_if = "Option::is_none")]
    frag_pos: Option<i32>,
    #[serde(skip_serializing_if = "is_false")]
    any_protocol: bool,
    #[serde(skip_serializing_if = "FakeSpec::is_empty")]
    fake: FakeSpec,
    #[serde(rename = "mod", skip_serializing_if = "Option::is_none")]
    r#mod: Option<BTreeMap<String, String>>,
}

impl OpSpec {
    fn new(op: &str, any_protocol: bool) -> Self {
        Self {
            op: op.to_owned(),
            repeats: None,
            ttl: None,
            fooling: Vec::new(),
            badseq_increment: None,
            badack_increment: None,
            ts_increment: None,
            pos: Vec::new(),
            seqovl: None,
            seqovl_pattern: None,
            pattern: None,
            tls_mod: None,
            udplen_increment: None,
            udplen_pattern: None,
            wssize: None,
            mode: None,
            frag_pos: None,
            any_protocol,
            fake: FakeSpec::default(),
            r#mod: None,
        }
    }
}

#[derive(Debug, Default, Serialize)]
struct FakeSpec {
    #[serde(skip_serializing_if = "Option::is_none")]
    tls: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    http: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quic: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    discord: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stun: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unknown_udp: Vec<String>,
    /// `--dpi-desync-fake-syndata`; IR v1 has no source for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    syndata: Option<String>,
}

impl FakeSpec {
    /// `true` when the table would be empty and must not be written.
    fn is_empty(&self) -> bool {
        self.tls.is_none()
            && self.http.is_none()
            && self.quic.is_none()
            && self.discord.is_empty()
            && self.stun.is_empty()
            && self.unknown_udp.is_empty()
            && self.syndata.is_none()
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use neko_domain::{WindowSpec as DomainWindow, ZapretStrategyId};
    use std::collections::BTreeSet;
    use toml::Value;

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

    /// A one-profile, one-filter spec carrying `ops`, with everything else at its default.
    fn spec_of(ops: Vec<Technique>) -> ZapretStrategySpec {
        ZapretStrategySpec {
            id: ZapretStrategyId::new(),
            name: "probe".to_owned(),
            description: None,
            window: DomainWindow::default(),
            profiles: vec![ZapretProfile {
                name: "p1".to_owned(),
                filter: empty_filter(),
                ops,
                cutoff: None,
            }],
            hostlists: Vec::new(),
            payloads: Vec::new(),
            provenance: StrategyProvenance::Manual,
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

    /// Compile a one-op spec and return the refusal, checking it is the documented kind.
    fn refusal(ops: Vec<Technique>) -> PublicError {
        let error = to_toml(&spec_of(ops)).expect_err("the compiler must refuse this spec");
        assert_eq!(
            error.code,
            ErrorCode::ZapretIncompatibleField,
            "a schema mismatch is an incompatible-field failure: {error:?}"
        );
        assert!(
            error.detail.is_some(),
            "a refusal must name the knob at fault, not just the strategy: {error:?}"
        );
        error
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
            let actual: BTreeSet<&str> =
                table_at(&value, path).keys().map(String::as_str).collect();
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
        let compiled = to_toml(&spec_of(vec![fake_op(payloads)])).expect("compile");
        assert!(
            compiled.is_lossless(),
            "nothing was projected away here: {:?}",
            compiled.losses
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
        assert!(
            error
                .detail
                .as_ref()
                .expect("checked by refusal")
                .contains("0x"),
            "{error:?}"
        );
    }

    // -----------------------------------------------------------------------------------------
    // Losses
    // -----------------------------------------------------------------------------------------

    #[test]
    fn a_multi_valued_fake_keeps_the_last_and_reports_the_rest() {
        // winws cycles every value a `--dpi-desync-fake-*` flag was given; the schema keeps one
        // `String` per kind. The last one wins, matching the reference converter, and the drop is
        // recorded rather than silent.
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
        let compiled = to_toml(&spec_of(vec![fake_op(payloads)])).expect("compile");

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
            compiled.losses.len(),
            2,
            "one line per dropped knob: {:?}",
            compiled.losses
        );
        for dropped in ["first.bin", "mystery.bin"] {
            assert!(
                compiled.losses.iter().any(|line| line.contains(dropped)),
                "{dropped} was dropped without being reported: {:?}",
                compiled.losses
            );
        }
        // Every line has to locate the drop, or a user cannot tell which profile to look at.
        for line in &compiled.losses {
            assert!(
                line.starts_with("probe: profile 0, op 0 (fake)"),
                "a loss line must name the strategy, the profile and the op: {line}"
            );
        }
    }

    #[test]
    fn a_lossless_projection_reports_no_losses() {
        // The other side of the same contract: `is_lossless` has to mean something, so a strategy
        // with nothing to project away must not accumulate a spurious line.
        let compiled = to_toml(&spec_of(vec![Technique::Block])).expect("compile");
        assert!(compiled.is_lossless());
        assert!(compiled.losses.is_empty(), "{:?}", compiled.losses);
    }

    // -----------------------------------------------------------------------------------------
    // Refusals
    // -----------------------------------------------------------------------------------------

    #[test]
    fn an_unknown_technique_is_refused_rather_than_written_under_a_name_zapretd_lacks() {
        // The forward-compatibility escape hatch. zapretd resolves `op` through a registry, so
        // passing the name through would produce a file that fails to load.
        let error = refusal(vec![Technique::Unknown {
            key: "--dpi-desync-frobnicate".to_owned(),
            value: "7".to_owned(),
        }]);
        let detail = error.detail.as_ref().expect("checked by refusal");
        assert!(detail.contains("--dpi-desync-frobnicate"), "{detail}");
        assert!(error.message.contains("(unknown)"), "{error:?}");
    }

    #[test]
    fn a_bare_tamper_is_refused() {
        // `checkOpNeeds` rejects a `tamper` op with no mod key, and IR v1 has nowhere to put one, so
        // emitting the op would either fail the load or silently forward the request unchanged.
        let error = refusal(vec![Technique::Tamper]);
        assert!(error.message.contains("(tamper)"), "{error:?}");
    }

    #[test]
    fn a_wssize_the_loader_would_reject_is_refused_here_instead() {
        // `parseWSSize` bounds the size at 65535 and the scale at 255, and `checkOpNeeds` rejects a
        // zero size. All three would otherwise surface as a load failure in a file the user never
        // wrote.
        for (size, shift) in [(0_u32, None), (65_536, None), (128, Some(256))] {
            let error = refusal(vec![Technique::WsSize { size, shift }]);
            assert!(
                error
                    .detail
                    .as_ref()
                    .expect("checked by refusal")
                    .contains("wssize"),
                "{error:?}"
            );
        }

        // The values the loader does accept go out in its own `size[:scale]` spelling.
        let compiled = to_toml(&spec_of(vec![Technique::WsSize {
            size: 128,
            shift: Some(6),
        }]))
        .expect("compile");
        let value: Value = toml::from_str(&compiled.toml).expect("parse");
        assert_eq!(
            table_at(&value, "profile.ops")
                .get("wssize")
                .and_then(Value::as_str),
            Some("128:6")
        );
    }

    #[test]
    fn a_badseq_increment_that_does_not_fit_the_schemas_int32_is_refused() {
        let error = refusal(vec![Technique::Fake {
            repeats: None,
            fooling: vec![Fooling::BadSeq],
            any_protocol: false,
            tls_mod: None,
            badseq_increment: Some(u32::MAX),
            fake: FakePayloads::default(),
        }]);
        assert!(
            error
                .detail
                .as_ref()
                .expect("checked by refusal")
                .contains("int32"),
            "{error:?}"
        );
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
        assert!(
            error
                .detail
                .as_ref()
                .expect("checked by refusal")
                .contains("hostcase"),
            "{error:?}"
        );

        // `altorder` is read by this op, but `checkAltOrder` only allows 0 and 1 for it.
        let error = refusal(host("altorder=2"));
        assert!(
            error
                .detail
                .as_ref()
                .expect("checked by refusal")
                .contains("0..=1"),
            "{error:?}"
        );

        // And the keys the op does read become the schema's `mod` table.
        let compiled = to_toml(&spec_of(host("host=1,altorder=1,midhost=0"))).expect("compile");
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

    // -----------------------------------------------------------------------------------------
    // Op spellings and profile-level flags
    // -----------------------------------------------------------------------------------------

    #[test]
    fn rst_with_ack_is_spelled_rstack() {
        // zapretd's registry has no `rst_ack`; the acknowledgement variant is registered as
        // `rstack`. A plausible-looking wrong spelling here would be a load failure.
        let compiled = to_toml(&spec_of(vec![Technique::Rst { ack: true }])).expect("compile");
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
        let compiled = to_toml(&spec_of(ops)).expect("compile");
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
}

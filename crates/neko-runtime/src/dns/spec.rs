//! The resolver container, as a description the carrier can run (ADR-0067, decision document §D4).
//!
//! # What this module decides, and what it refuses to
//!
//! It decides **how** the resolver is started: the image, the published ports, the mounts, the
//! labels, the restart policy, and the bytes of the seed config. It decides nothing about *when* —
//! no lifecycle, no health, no sweep — because that is [`crate::dns::engine`]'s half, and keeping the
//! two apart is what lets the config be a pure function with a golden test.
//!
//! # The four choices that are contracts rather than settings
//!
//! * **Never published on a wildcard.** Every port names a specific address: loopback for the
//!   resolver's HTTP interface, and for DNS whichever address this machine can reach the container
//!   runtime at ([`DnsRun::dns_host`] — loopback where the runtime binds the port itself, the
//!   runtime's own address where the runtime is a virtual machine; ADR-0071).
//!   [`ensure_not_an_open_resolver`] refuses a wildcard before the container exists, and
//!   [`the_resolver_publishes_no_port_on_a_wildcard_address`] fails if the constructor ever starts
//!   producing one. A resolver published on `0.0.0.0` is an open resolver for the whole network — the
//!   one mistake in this file that a later release cannot undo, because it is reachable while it
//!   exists.
//! * **`--restart unless-stopped`, unlike an exit.** A dead exit means one channel stopped steering;
//!   a dead resolver means every name on the machine stops resolving. Visibility, which is what
//!   `--restart no` buys an exit, comes to the resolver from the guard and the event stream instead.
//! * **No capability at all.** No `NET_ADMIN`, no `NET_RAW`. A resolver binds a socket and speaks
//!   DNS; it filters no packets. `carrier::ContainerRun` grants only what a spec names, so naming
//!   nothing is how that stays true.
//! * **No `--dns`.** The container is not given the host's resolver, because inheriting it is exactly
//!   the leak a resolver container exists to close, and its upstreams are IP literals so it needs no
//!   name resolution of its own.
//!
//! # The image's own command line is relied on, not re-spelled
//!
//! [`DnsRun::container_run`] leaves `ContainerRun::command` empty, so the container runs the image's
//! own `CMD`. That is a deliberate choice made *after* reading the pinned image's config, not a
//! default that was never examined: `adguard/adguardhome:v0.107.79` declares
//! `["--no-check-update", "-c", "/opt/adguardhome/conf/AdGuardHome.yaml", "-w", "/opt/adguardhome/work"]`,
//! which is precisely the invocation §D9 asks for (`--no-check-update`, the config we mount, a
//! working directory of its own). Re-spelling it here would add a second copy of a fact the digest
//! pin already fixes, and the copy is the one that would go stale.

use crate::zapret::carrier::{ContainerRun, Mount, PortProtocol, PortPublish, RestartPolicy};
use neko_domain::{DnsUpstream, PublicError};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// The container's name.
///
/// A fixed name rather than one derived from a port, because unlike an exit there is exactly one
/// resolver: it is not a channel among channels, and a second one would be a second system resolver.
pub const CONTAINER_NAME: &str = "nekotui-dns";

/// The image's repository, as `upstream/adguardhome.toml` records it.
pub const IMAGE_NAME: &str = "adguard/adguardhome";

/// The tag a human reads. A label, not the pin — see [`IMAGE_DIGEST`].
pub const IMAGE_TAG: &str = "v0.107.79";

/// The digest the runtime is **held to** (§D1).
///
/// The tag and the digest are not two spellings of one fact: a tag is mutable and a digest is not, and
/// this is the one place in the product where the thing being pinned is an image we do not build. The
/// seed config in this module is written against *this* image's configuration schema, so a re-tagged
/// `v0.107.79` reaching a user would be a config written for a different document.
///
/// `scripts/verify-static.py` checks that this string and the one in `upstream/adguardhome.toml` are
/// the same, because two copies of a digest in one repository is exactly the pair that drifts.
pub const IMAGE_DIGEST: &str =
    "sha256:aba9e3bf0613be3ba3755e1fc311b126e2c24bec25e18b6483894a88283074f0";

/// The reference every runtime call is made with: the repository and the digest, never the tag.
#[must_use]
pub fn image_reference() -> String {
    format!("{IMAGE_NAME}@{IMAGE_DIGEST}")
}

/// The reference a person reads, and the one `nekotui dns setup` prints.
///
/// Separate from [`image_reference`] on purpose: the command a user can retype is the tagged one, and
/// the command this product runs is the pinned one. Naming both is how a reader can tell which is
/// which rather than assuming they are the same string.
#[must_use]
pub fn image_label() -> String {
    format!("{IMAGE_NAME}:{IMAGE_TAG}")
}

/// The label that marks a container as ours, by the same rule as `nekotui.zapret.exit`.
///
/// A marker rather than a name test, so that a container a user happened to call `nekotui-dns` is
/// reported as "not ours" rather than adopted and then removed by our own teardown.
pub const LABEL_MARK: &str = "nekotui.dns";

/// The value of [`LABEL_MARK`].
pub const MARK_VALUE: &str = "1";

/// The label carrying the host port the resolver's UI is published on.
///
/// A label rather than a host-side field for the same reason the exit's port is one: the container
/// **is** the state, so `status` reads the mapping back from the runtime and the published port and
/// the reported one cannot drift.
pub const LABEL_UI_PORT: &str = "nekotui.dns.ui";

/// The port the resolver serves DNS on, inside the container and on the host.
pub const DNS_PORT: u16 = neko_domain::dns::DNS_PORT;

/// The port the resolver's HTTP interface listens on inside the container.
///
/// Fixed by the image and by the seed config's `http.address`; the *host* port is
/// [`DnsRun::ui_host_port`], which is what a caller may choose.
pub const UI_PORT: u16 = 3000;

/// Where the image keeps its config, and where [`DnsRun::conf_dir`] is mounted.
pub const CONF_MOUNT: &str = "/opt/adguardhome/conf";

/// Where the image keeps its working files, and where [`DnsRun::work_dir`] is mounted.
pub const WORK_MOUNT: &str = "/opt/adguardhome/work";

/// The config file's name inside [`CONF_MOUNT`].
pub const CONF_FILE: &str = "AdGuardHome.yaml";

/// The user name the resolver's HTTP interface is protected with.
///
/// One name, because there is one user: the account exists so that a local process cannot drive the
/// resolver's API, not so that people can share it. §D9 records why there is an account at all — the
/// API is loopback-only, and a loopback service without a password is reachable by every process on
/// the machine.
pub const UI_USER: &str = "nekotui";

/// One resolver container to start, with the paths it needs already resolved.
///
/// The paths are fields rather than looked up from [`neko_platform::AppPaths`] here, so that this
/// module stays a pure description: a test can build one over `/tmp` without a running installation,
/// and the golden config test needs no filesystem at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsRun {
    /// The directory mounted at [`CONF_MOUNT`]; [`Self::conf_file`] must already exist inside it.
    pub conf_dir: PathBuf,
    /// The directory mounted at [`WORK_MOUNT`].
    pub work_dir: PathBuf,
    /// The **host** port the resolver's HTTP interface is published on.
    ///
    /// Configurable because it is the one port that is not fixed by a protocol: 3000 is the image's
    /// default, and a machine that already uses it needs somewhere else to put it without changing
    /// anything about DNS.
    pub ui_host_port: u16,
    /// The address this machine reaches the resolver's DNS port at.
    ///
    /// [`neko_domain::DNS_LOOPBACK`] wherever the container runtime binds the published port on this
    /// machine — Linux and Windows — and the runtime's own address where the runtime is a virtual
    /// machine (macOS, ADR-0071). It is the same value the system resolver is pointed at, so it is
    /// carried here rather than recomputed: a mapping and an endpoint that drifted apart would leave
    /// the machine asking a port nothing is published on.
    pub dns_host: IpAddr,
}

impl DnsRun {
    /// A run over the paths [`neko_platform::AppPaths`] gives the DNS subsystem.
    ///
    /// Loopback until a caller says otherwise, which is the correct answer on the platforms whose
    /// runtime binds the published port itself and the honest default everywhere else:
    /// [`crate::dns::endpoint::publish_address`] is what replaces it where it is not.
    #[must_use]
    pub fn from_paths(paths: &neko_platform::AppPaths) -> Self {
        Self::publishing_on(neko_domain::DNS_LOOPBACK, paths)
    }

    /// The same run, published on `dns_host`.
    ///
    /// A builder rather than a parameter of [`Self::from_paths`], because the address is discovered
    /// asynchronously (it is a question for the runtime) while the paths are not — and a constructor
    /// that could only be called from an async context would make every test of the pure parts wait
    /// on a runtime that is not there.
    #[must_use]
    pub fn publishing_on(dns_host: IpAddr, paths: &neko_platform::AppPaths) -> Self {
        Self {
            conf_dir: paths.dns_conf_dir(),
            work_dir: paths.dns_work_dir(),
            ui_host_port: UI_PORT,
            dns_host,
        }
    }

    /// The seed config inside [`Self::conf_dir`].
    #[must_use]
    pub fn conf_file(&self) -> PathBuf {
        self.conf_dir.join(CONF_FILE)
    }

    /// The ports this container publishes.
    ///
    /// Three, and the two for DNS are not one: docker's `-p` defaults to TCP, so a UDP mapping that
    /// was not written separately would leave a resolver that answers a `dig +tcp` and never sees the
    /// query a stub resolver actually sends. Both halves are published on the **same** number, because
    /// the system resolver is told one endpoint ([`Self::endpoint`]) and a transport-specific port
    /// would make the address it was told wrong for half the queries.
    ///
    /// The DNS pair goes on [`Self::dns_host`]; the HTTP pair stays on loopback unconditionally,
    /// because nothing outside this machine ever needs the resolver's own interface and the narrower
    /// address is the better one wherever it works (ADR-0071).
    #[must_use]
    pub fn ports(&self) -> Vec<PortPublish> {
        let dns_host = self.dns_host.to_string();
        vec![
            PortPublish::on_host(&dns_host, DNS_PORT, DNS_PORT, PortProtocol::Udp),
            PortPublish::on_host(&dns_host, DNS_PORT, DNS_PORT, PortProtocol::Tcp),
            PortPublish::loopback(self.ui_host_port, UI_PORT, PortProtocol::Tcp),
        ]
    }

    /// The endpoint this machine reaches the resolver at, and the one the system resolver is told.
    #[must_use]
    pub fn endpoint(&self) -> SocketAddr {
        neko_domain::endpoint_at(self.dns_host)
    }

    /// The labels this container carries, which are also how it is found again.
    #[must_use]
    pub fn labels(&self) -> Vec<(String, String)> {
        vec![
            (LABEL_MARK.to_owned(), MARK_VALUE.to_owned()),
            (LABEL_UI_PORT.to_owned(), self.ui_host_port.to_string()),
        ]
    }

    /// The bind mounts, both writable.
    ///
    /// Writable on purpose: the resolver rewrites its own config file on startup and on every
    /// settings change, and it writes query-log and statistics state into its working directory.
    /// Mounting either read-only would turn a working resolver into one that fails on its first
    /// write, which is a failure that appears minutes after a successful start.
    #[must_use]
    pub fn mounts(&self) -> Vec<Mount> {
        vec![
            Mount {
                source: self.conf_dir.clone(),
                target: CONF_MOUNT.to_owned(),
                read_only: false,
            },
            Mount {
                source: self.work_dir.clone(),
                target: WORK_MOUNT.to_owned(),
                read_only: false,
            },
        ]
    }

    /// The description [`crate::zapret::carrier::Carrier::run_container`] runs.
    #[must_use]
    pub fn container_run(&self) -> ContainerRun<'static> {
        ContainerRun {
            name: CONTAINER_NAME.to_owned(),
            ports: self.ports(),
            labels: self.labels(),
            env: Vec::new(),
            mounts: self.mounts(),
            // Empty: a resolver filters no packets, so it is granted nothing. See the module docs.
            caps: Vec::new(),
            restart: Some(RestartPolicy::UnlessStopped),
            // `None`: the container must not inherit the host's resolver — see the module docs.
            resolver: None,
            // Empty: the image's own `CMD` is the invocation we want, and the digest pin fixes it.
            command: Vec::new(),
        }
    }
}

/// Which filter lists the resolver is given — the one place that decision is made.
///
/// # Why the security lists are on and the ad lists are not
///
/// The subsystem's promise is that lookups stop being **rewritten**, and filtering is the one thing
/// that can weaken it: a name that comes back refused looks, from the user's side, exactly like the
/// blocking the subsystem exists to avoid. So the scope is drawn at the only line that survives that
/// objection — **known-malicious names**. A malware or phishing entry is a domain whose purpose is to
/// do the user harm, and refusing it is not curation: the false positive that makes an ad list
/// unacceptable ("why does this site not open") is the *desired* outcome here.
///
/// Ad, tracker, parental-control and safe-search filtering stay off, and the catalog — not this
/// module — is where that is decided: [`filter_catalog`] names both the lists that are given and the
/// lists that are refused, each with its reason. See ADR-0074 and ADR-0075.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DnsFiltering {
    /// The catalog's enabled lists, and nothing else. The default.
    #[default]
    Security,
    /// No list enabled at all, and no name refused.
    Off,
}

/// The environment variable that chooses [`DnsFiltering`].
///
/// Read by [`filtering_from_env`] rather than inside [`seed_config`], which stays a pure function of
/// its arguments: the environment is IO, and a pure function that reads it is one no test can pin.
pub const FILTERING_ENV: &str = "NEKOTUI_DNS_FILTERING";

/// Where the filter catalog lives, as a human would name it.
///
/// The file is **embedded** at compile time rather than read, so this constant is documentation
/// rather than a path anything opens — see [`filter_catalog`] for why.
pub const FILTER_CATALOG_PATH: &str = "upstream/adguardhome-filters.toml";

/// Where the manifest that pins the resolver lives — the contract this module writes against.
///
/// Also embedded, and for a stronger reason than the catalog: the manifest is where the **schema
/// version** and the **registry pattern** are stated once, so a binary that read it from disk could be
/// told a different schema version by whatever file happened to be on the machine.
pub const MANIFEST_PATH: &str = "upstream/adguardhome.toml";

/// The manifest, embedded. Four levels up from `crates/neko-runtime/src/dns/` is the repository root,
/// the same way `neko-platform`'s DNS fixtures are reached from their crate.
const MANIFEST_TOML: &str = include_str!("../../../../upstream/adguardhome.toml");

/// The catalog, embedded.
const FILTER_CATALOG_TOML: &str = include_str!("../../../../upstream/adguardhome-filters.toml");

/// The part of [`MANIFEST_PATH`] this module reads.
///
/// Deliberately **not** strict at this level: the manifest also carries facts for other readers (the
/// digest for the release tooling, the licence, the repositories), and a field this module does not
/// read is not a mistake. The two tables below *are* strict, because a misspelled key inside one of
/// them is exactly the mistake that would otherwise go unnoticed.
#[derive(Debug, Deserialize)]
struct Manifest {
    /// The schema the generated config is written against.
    config_schema: ConfigSchema,
    /// Where the filter lists come from.
    filters_source: FiltersSource,
}

/// The config schema this module writes against — the checklist for a digest bump.
///
/// Nothing here is *read* by the generator: the keys stay literals in [`seed_config`], because a
/// generated document assembled from a lookup table is one nobody can read. What this table buys is
/// that the dependency set is written down in one place, next to the digest, and that
/// `the_generator_writes_every_key_the_manifest_names` fails if the two drift apart.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigSchema {
    /// The `schema_version` the generated config declares.
    pub version: u32,
    /// The top-level keys the generator writes.
    pub top_level: Vec<String>,
    /// The keys of one `filters` entry.
    pub filter_entry: Vec<String>,
    /// The keys the generator writes inside `filtering`.
    pub filtering_keys: Vec<String>,
}

/// Where the filter lists come from, stated once so the catalog needs no URLs.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FiltersSource {
    /// The registry's base URL.
    registry: String,
    /// The file-name pattern, with `{id}` standing for the list's number.
    file: String,
}

impl FiltersSource {
    /// The URL of list `id`.
    ///
    /// One substitution, because the whole point of the pattern is that a registry that moves is one
    /// line in the manifest rather than one line per list.
    fn url_for(&self, id: u32) -> String {
        let file = self.file.replace("{id}", &id.to_string());
        format!("{}/{}", self.registry.trim_end_matches('/'), file)
    }
}

/// The manifest, parsed once.
fn manifest() -> &'static Manifest {
    static MANIFEST: OnceLock<Manifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        toml::from_str::<Manifest>(MANIFEST_TOML)
            .expect("upstream/adguardhome.toml is embedded and must parse")
    })
}

/// The config schema this module writes against, as [`MANIFEST_PATH`] records it.
///
/// Exposed rather than kept internal because it *is* the contract: it is what a person bumping the
/// image's digest reads to find out which facts have to be re-checked, and what a caller can report
/// without parsing the manifest itself.
#[must_use]
pub fn config_schema() -> &'static ConfigSchema {
    &manifest().config_schema
}

/// The `schema_version` the generated config declares.
///
/// Read from the manifest rather than kept as a second constant here, because this is the one field
/// AdGuard Home **acts** on: a version behind `configmigrate.LastSchemaVersion` makes it rewrite our
/// config through its own migration, so a copy that could disagree with the manifest is a copy that
/// could silently start a migration.
#[must_use]
pub fn schema_version() -> u32 {
    config_schema().version
}

/// One entry of [`FILTER_CATALOG_PATH`] — a list the resolver may be given, or may not.
///
/// `deny_unknown_fields` on purpose: a misspelled key in a hand-edited catalog is otherwise a silently
/// ignored line, and the one field whose silence would matter is `enabled`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterList {
    /// The AdGuard list number — the registry's display number, the id AdGuard Home's own first-run
    /// defaults use, and the key it writes the cached list under.
    ///
    /// Must be unique and non-zero: the image writes the list to `<work>/data/filters/<id>.txt` and
    /// reassigns a duplicate or a missing id on load (`idGenerator.fix`), which orphans the cache file.
    pub id: u32,
    /// The list's name, as the registry (or the image) writes it.
    pub name: String,
    /// The registry's own `purpose:` keyword with the prefix stripped — `security` or `general`.
    pub purpose: String,
    /// Whether the resolver is given this list. **This is the switch.**
    pub enabled: bool,
    /// What the list does and why it is in the state it is in. Required on every entry.
    pub why: String,
    /// An explicit URL, for a list that does not fit the manifest's pattern. `None` is the norm.
    pub url: Option<String>,
}

impl FilterList {
    /// The URL the image downloads this list from — the catalog's own, or the manifest's pattern.
    #[must_use]
    pub fn url(&self) -> String {
        self.url
            .clone()
            .unwrap_or_else(|| manifest().filters_source.url_for(self.id))
    }
}

/// The catalog's root table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilterCatalog {
    /// The lists, in the order the file lists them.
    filters: Vec<FilterList>,
}

/// Every list the catalog names, in the order the file lists them — enabled and disabled alike.
///
/// # Why the whole catalog and not only the enabled ones
///
/// The generated config writes **every** entry, with its `enabled` flag, rather than writing the
/// enabled ones and staying silent about the rest. Two reasons, and the first is the user's:
///
/// * The generated file is the artifact a user reads to find out what the resolver blocks. A list that
///   is refused and named is a decision; a list that is merely absent is a question — and this product
///   already had one place where "we deliberately do not do this" was expressed as silence.
/// * AdGuard Home's documentation says of a removed entry that it "will reset it to the default
///   value". An entry that is present and disabled cannot be reinterpreted; an absent one can.
///
/// It costs nothing to say: measured against the pinned image's source, `listsToUpdate` and
/// `enableFiltersLocked` both `continue` on a disabled filter, so it is never downloaded, never
/// refreshed and never loaded into the rule engine.
///
/// # Why a panic here is the right failure
///
/// The file is embedded, so a malformed catalog is caught by the tests and by `verify-static.py` before
/// a binary exists. If it were somehow reached anyway, the alternative to stopping is a resolver that
/// starts with no lists at all — filtering silently off, which is the one failure direction this
/// subsystem must not have. Failing loudly is the only defensible choice, and
/// `the_filter_catalog_parses_and_holds_its_invariants` is what makes it unreachable.
#[must_use]
pub fn filter_catalog() -> &'static [FilterList] {
    static CATALOG: OnceLock<Vec<FilterList>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        toml::from_str::<FilterCatalog>(FILTER_CATALOG_TOML)
            .expect("upstream/adguardhome-filters.toml is embedded and must parse")
            .filters
    })
}

/// [`DnsFiltering`] as the environment asks for it, defaulting to [`DnsFiltering::Security`].
#[must_use]
pub fn filtering_from_env() -> DnsFiltering {
    parse_filtering(std::env::var(FILTERING_ENV).ok().as_deref())
}

/// The parse half of [`filtering_from_env`], split out so it can be tested without writing to the
/// process environment.
///
/// Only `off` — trimmed and case-insensitive — turns filtering off. Anything else, including an
/// unset variable and a value nobody recognises, keeps the default rather than being an error: this
/// is read on the enable path, and failing an enable over a misspelled variable would be a worse
/// outcome than the default the variable exists to override.
fn parse_filtering(value: Option<&str>) -> DnsFiltering {
    match value {
        Some(value) if value.trim().eq_ignore_ascii_case("off") => DnsFiltering::Off,
        _ => DnsFiltering::Security,
    }
}

/// The seed config the resolver is handed, with `password_hash` for its HTTP account.
///
/// A pure function of its arguments — `filtering` included, which is why the environment is read in
/// [`filtering_from_env`] and not here — and the reason is the golden test: the YAML is the
/// *interface* between this product and an image we do not build, so a change to it should be a
/// visible change to a committed expectation rather than a diff nobody reads.
///
/// The one thing it reads besides its arguments is [`filter_catalog`], which is a compiled-in
/// constant and not IO: same binary, same answer, and the golden test below pins the two together.
///
/// # The fields, and the four that carry a decision
///
/// Most of this is the schema §4 of the decision document sketches. Four blocks are decisions rather
/// than transcription:
///
/// * `filtering` — the catalog's enabled lists, and the whole argument is on [`DnsFiltering`]. The one
///   sentence worth repeating here is what is *not* in it: no ad list, no tracker list, no parental
///   control, no safe search — and the catalog names each refusal rather than leaving it out.
///   ADR-0074, ADR-0075.
/// * `querylog.file_enabled: false` — the log is in memory only. A resolver that persists every name
///   the machine looked up has built the exact record this subsystem exists to stop the *provider*
///   from having.
/// * `upstream_mode: parallel` — safe **only** because every upstream is encrypted and authenticated.
///   With plain UDP the first answer would be the forged one, which is the dnsmasq failure the wiki
///   describes; §D2 records why this line and that policy have to move together.
/// * `serve_plain_dns: true` — the machine talks plain DNS to the container and the container talks
///   encrypted DNS outwards. That asymmetry is the mechanism rather than an oversight.
///
/// `bootstrap_dns` is written even though IP-literal upstreams never use it: it is a formality that
/// costs one line, and leaving it out would make the config read as if names were in play.
///
/// # The comment beside the filtering block is load-bearing
///
/// The generated file says, next to the block it describes, that editing it is lost and which
/// variable is the real switch. That is not decoration: the file **is** rewritten on every
/// activation, so a comment inviting a hand edit would be the one instruction in this product that
/// cannot work.
#[must_use]
pub fn seed_config(
    password_hash: &str,
    upstreams: &[DnsUpstream],
    filtering: DnsFiltering,
) -> String {
    let mut yaml = String::with_capacity(1024);
    yaml.push_str(
        "# Generated by NekoTUI. Do not edit: the file is rewritten from the store on every\n\
         # activation, and a hand edit is lost the next time the subsystem is enabled.\n",
    );
    // The schema this document is written against, **read from the manifest** rather than kept as a
    // second constant here: it is the one field AdGuard Home acts on, and a version behind
    // `configmigrate.LastSchemaVersion` makes it rewrite this file through its own migration. Gate G1
    // is the spike that confirms the pinned image accepts it, and the digest pin is what keeps the
    // answer from changing under us.
    let _ = writeln!(yaml, "schema_version: {}", schema_version());
    yaml.push_str("http:\n");
    // `0.0.0.0` **inside** the container, which is not the same statement as the host's publication:
    // the container has one interface, and the host's `-p 127.0.0.1:…` is what decides who can reach
    // it. Binding loopback here as well would be unreachable through the published mapping.
    let _ = writeln!(yaml, "  address: 0.0.0.0:{UI_PORT}");
    yaml.push_str("users:\n");
    let _ = writeln!(yaml, "  - name: {UI_USER}");
    // Quoted: a bcrypt hash contains `$`, `/` and `.`, and quoting removes any dependence on how a
    // YAML reader treats a value that begins with `$`.
    let _ = writeln!(yaml, "    password: \"{password_hash}\"");
    yaml.push_str("dns:\n");
    yaml.push_str("  bind_hosts:\n");
    let _ = writeln!(yaml, "    - 0.0.0.0");
    let _ = writeln!(yaml, "  port: {DNS_PORT}");
    yaml.push_str("  serve_plain_dns: true\n");
    yaml.push_str("  upstream_mode: parallel\n");
    yaml.push_str("  upstream_dns:\n");
    for upstream in upstreams {
        let _ = writeln!(yaml, "    - {upstream}");
    }
    yaml.push_str("  bootstrap_dns:\n");
    for host in bootstrap_hosts(upstreams) {
        let _ = writeln!(yaml, "    - {host}");
    }
    yaml.push_str("  cache_enabled: true\n");
    yaml.push_str("  cache_optimistic: true\n");
    yaml.push_str(filtering_header(filtering));
    yaml.push_str("filters:\n");
    // Every catalog entry, enabled and disabled alike, with the flag it is in. `Off` does not empty
    // this block: it turns every flag off, which is the same statement made in a way AdGuard Home
    // cannot read as "no opinion" — see `filter_catalog`.
    for list in filter_catalog() {
        let enabled = filtering == DnsFiltering::Security && list.enabled;
        let _ = writeln!(yaml, "  - enabled: {enabled}");
        let _ = writeln!(yaml, "    url: {}", list.url());
        let _ = writeln!(yaml, "    name: {}", list.name);
        let _ = writeln!(yaml, "    id: {}", list.id);
    }
    let enabled = filtering == DnsFiltering::Security;
    yaml.push_str("filtering:\n");
    let _ = writeln!(yaml, "  protection_enabled: {enabled}");
    let _ = writeln!(yaml, "  filtering_enabled: {enabled}");
    if enabled {
        yaml.push_str("  filters_update_interval: 24\n");
    }
    yaml.push_str(FILTERING_FOOTER);
    yaml.push_str("querylog:\n");
    yaml.push_str("  enabled: true\n");
    yaml.push_str("  file_enabled: false\n");
    yaml.push_str("statistics:\n");
    yaml.push_str("  enabled: true\n");
    yaml.push_str("  interval: 24h\n");
    yaml
}

/// The `#`-comment the generated config carries above its filtering block.
///
/// Conditional on `filtering`, because the first thing a reader needs from this comment is the state
/// they are actually in: a header that said "filtering is on" over `filtering_enabled: false` would
/// be a lie in the one place a user is most likely to look for the truth.
fn filtering_header(filtering: DnsFiltering) -> &'static str {
    match filtering {
        DnsFiltering::Security => FILTERING_HEADER_ON,
        DnsFiltering::Off => FILTERING_HEADER_OFF,
    }
}

/// The header for [`DnsFiltering::Security`].
const FILTERING_HEADER_ON: &str = "\
# Filtering is ON, scoped to **known-malicious names only**: malware (URLHaus) and phishing
# (PhishTank and OpenPhish). The lists below are the whole of it — the disabled ones are lists this
# product has seen and refused, and the file that decides between the two is
# `upstream/adguardhome-filters.toml`. No ad, tracker, parental-control or safe-search list is
# enabled here or anywhere else: the button promises to unblock DNS, not to curate it.
";

/// The header for [`DnsFiltering::Off`].
const FILTERING_HEADER_OFF: &str = "\
# Filtering is OFF: every list below is disabled, and no name is refused. The lists are named rather
# than omitted so that this file says what was declined, not merely that nothing is on.
";

/// The tail every filtering block ends with — the part that says how to change it.
///
/// It has to say that the lines above are generated, because they are: this file is rewritten from
/// the store on every activation, so the obvious edit — flipping `filtering_enabled` here, or an
/// `enabled` flag — is silently undone the next time the resolver is enabled. Naming the two real
/// switches instead is the only instruction that survives.
const FILTERING_FOOTER: &str = "\
#
# Everything above is generated and is rewritten on every activation, so editing it does nothing.
# Which lists are enabled comes from `upstream/adguardhome-filters.toml` in the source tree; the
# switch for filtering as a whole is NEKOTUI_DNS_FILTERING in the environment of the process that
# enables the resolver: `off` disables filtering entirely, `security` (the default) enables it.
";

/// The distinct upstream hosts, in the order they were first seen.
///
/// Distinct rather than one per upstream, because `bootstrap_dns` names *servers* and two upstreams
/// of the same operator (`tls://1.1.1.1` and `https://1.1.1.1/dns-query`) are one server written
/// twice; a `BTreeSet` would also lose the order, which is the order the sweep chose them in.
fn bootstrap_hosts(upstreams: &[DnsUpstream]) -> Vec<&str> {
    let mut seen = BTreeSet::new();
    upstreams
        .iter()
        .map(DnsUpstream::host)
        .filter(|host| seen.insert(*host))
        .collect()
}

/// The label selector that finds our container, by the same rule as `carrier::LIST_FILTER`.
#[must_use]
pub fn list_filter() -> String {
    format!("label={LABEL_MARK}={MARK_VALUE}")
}

/// Whether `spec` publishes nothing on a wildcard address, and refuses when it does.
///
/// A function rather than only a test, because the *transaction* is what must not proceed: a spec
/// that would expose the resolver is a bug in this module, and the place to stop is before the
/// container exists rather than in a test that ran an hour earlier.
///
/// # The rule is "a specific address", not "loopback"
///
/// Where the resolver is reachable is the container runtime's answer and not this program's
/// (ADR-0071): on Linux and Windows the runtime binds the published port on this machine, so the
/// address is loopback; on macOS the runtime is a virtual machine, and the address this machine
/// reaches it at is that machine's own. Both are specific addresses and neither is reachable from the
/// local network. `0.0.0.0` is neither, and it is the one that turns this machine into an open
/// resolver — which is why the check is on the wildcard rather than on the loopback spelling.
///
/// # Errors
///
/// [`neko_domain::ErrorCode::InvalidArgument`] naming the offending mapping, when one is published on
/// a wildcard address.
pub fn ensure_not_an_open_resolver(spec: &ContainerRun<'_>) -> Result<(), PublicError> {
    if let Some(exposed) = spec.ports.iter().find(|port| port.is_wildcard()) {
        return Err(PublicError::new(
            neko_domain::ErrorCode::InvalidArgument,
            "the resolver would be published on every address this machine has",
        )
        .detail(format!(
            "the mapping {} publishes on {}, which makes this machine an open resolver for the whole \
             network. A DNS resolver must be reachable only from the machine it serves; the host \
             address in a port mapping is the only thing that decides this, and every port this \
             product creates names a specific address.",
            exposed.render(),
            exposed.host_ip
        )));
    }
    Ok(())
}

/// Whether the config file exists where [`DnsRun::conf_file`] says it should.
#[must_use]
pub fn config_present(run: &DnsRun) -> bool {
    run.conf_file().is_file()
}

/// The directory a caller should create before mounting `conf_dir`.
///
/// Separate from [`config_present`] because the two are checked at different times: the preflight
/// asks whether the seed is there, and the setup step is what creates the directory — with the
/// private mode [`neko_platform::paths`] applies to everything else this product owns.
#[must_use]
pub fn required_dirs(run: &DnsRun) -> [&Path; 2] {
    [run.conf_dir.as_path(), run.work_dir.as_path()]
}

#[cfg(test)]
mod tests;

mod zapret_pack;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Cursor, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, Parser)]
#[command(name = "xtask")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    SingBox {
        #[arg(long)]
        target: Option<String>,
    },
    Xray {
        #[arg(long)]
        target: Option<String>,
    },
    /// Fetch the WARP engine (`usque`) for a target (handbook §17.1, §17.2).
    ///
    /// Unlike the two zapret engines this one is **shipped inside the release archive**, because WARP is
    /// the emergency channel and the moment it is needed is the moment nothing can be downloaded
    /// (`ADR-0078`). It is still fetched from a pinned archive and verified twice — the archive digest
    /// and the extracted member's own — exactly as `xray` is, and its version is reported by the
    /// `version` **subcommand**: `usque --version` exits 1 with `unknown flag` (measured on the pinned
    /// v4.2.1 binary).
    Usque {
        #[arg(long)]
        target: Option<String>,
    },
    /// Fetch the raw-tier zapret engine for a target (handbook §18.1, §22.1).
    ///
    /// Nothing is compiled: every platform's engine is taken from a pinned upstream release. See
    /// `docs/adr/ADR-0028-zapret-engine-acquisition.md` for why, and `upstream/zapret*.toml` for the
    /// per-file digests.
    ///
    /// `--family 2` is zapret2's `nfqws2` **together with** the `lua/` directory it loads. They are
    /// one unit (ADR-0076 decision 3): the engine resolves every `--lua-desync` name against those
    /// modules at start and does not complain when a name is missing, so a binary from one release
    /// with Lua from another is a silently inert engine. Family 1's behaviour is untouched.
    ZapretEngine {
        #[arg(long)]
        target: Option<String>,
        /// Engine family: `1` = bol-van's `nfqws` (default), `2` = zapret2's `nfqws2`.
        #[arg(long, default_value_t = 1)]
        family: u8,
    },
    /// Regenerate `packaging/zapret-pack/lua-index.txt` from the fetched, pinned zapret2 Lua.
    ///
    /// Reads the same `lua/` directory `zapret-engine --family 2` verified, so the index cannot
    /// describe a Lua other than the one the image will carry. `--check` writes to stdout and exits
    /// non-zero when the committed file differs, which is what CI and the reviewer want.
    ZapretLuaIndex {
        /// Print the would-be index and fail when it differs from the committed file.
        #[arg(long)]
        check: bool,
        /// Print only the pinned `lua_compat` number and exit. Reads the manifest alone, so a
        /// checkout that has not fetched yet can still be asked what it is pinned to —
        /// `scripts/zapret-ctr.sh` needs the number for the image label before any fetch.
        #[arg(long)]
        compat_only: bool,
    },
    /// Build `packaging/zapret-pack/flowseal/pack-v1.jsonl.deflate`, the vendored strategy pack.
    ///
    /// The counterpart of `zapret-lua-index` for the other half of the z2 pipeline: that command
    /// pins the *functions* a preset may call, this one turns the presets themselves into the artifact
    /// the binary embeds. Handbook §10.3 is the gate table and §10.4 the format; §22.7 makes the result
    /// a reproducible artifact, which is why the default inputs are the committed fixture corpus and
    /// why `zapret-pack-check` exists.
    ///
    /// A strategy whose assets do not resolve is **excluded and reported**, not an error (G6). Every
    /// other gate failure is an error, including an allowlisted preset the corpus does not contain
    /// (G8): an allowlist may not silently lose a record.
    ZapretPack(ZapretPackArgs),
    /// Rebuild the pack and fail when it differs from the committed file.
    ///
    /// The check §22.7 asks CI to run: not «the pack was built once» but «this checkout rebuilds it
    /// byte-for-byte». Runs no gate of its own — it calls the same builder `zapret-pack` does, over
    /// the same inputs, so the two can never disagree about what the pack should be.
    ZapretPackCheck(ZapretPackArgs),
    GeneratePerf {
        #[arg(long, default_value_t = 100_000)]
        count: usize,
    },
    Package {
        #[arg(long)]
        target: Option<String>,
    },
    UpstreamCheck,
}

/// The flags `zapret-pack` and `zapret-pack-check` share.
///
/// One struct for both, because the two commands must read the same inputs or the check is not a
/// check: an option that exists only on `zapret-pack` is an option the check would silently ignore.
/// `out` is the one field that means different things to them — the file to write, and the file to
/// compare against — which is why it is not part of [`zapret_pack::PackOptions`].
#[derive(Debug, clap::Args)]
struct ZapretPackArgs {
    /// The curated allowlist.
    #[arg(long, value_name = "FILE")]
    curated: Option<PathBuf>,
    /// Directory holding `<source>/<name>.txt` for every curated entry.
    #[arg(long, value_name = "DIR")]
    presets_dir: Option<PathBuf>,
    /// Directory holding `bin/` and `lists/` (handbook §10.2).
    #[arg(long, value_name = "DIR")]
    assets_dir: Option<PathBuf>,
    /// zapret2's `files/fake/`, searched after `<assets-dir>/bin/` for a blob (handbook §10.2).
    ///
    /// Only meaningful when the allowlist names a preset whose blobs are stock zapret2 payloads; the
    /// committed corpus resolves from `fixtures/zapret2/assets/bin/` and needs no fallback.
    #[arg(long, value_name = "DIR")]
    zapret2_fakes: Option<PathBuf>,
    /// The `.deflate` file to write (for `zapret-pack`) or to compare against (for the check).
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
    /// The strategy-source pin, read for the repository, revision and licence.
    #[arg(long, value_name = "FILE")]
    source: Option<PathBuf>,
    /// The committed Lua index function names are checked against.
    #[arg(long, value_name = "FILE")]
    lua_index: Option<PathBuf>,
    /// The engine manifest whose version the pack header records.
    #[arg(long, value_name = "FILE")]
    zapret2_manifest: Option<PathBuf>,
    /// Where the golden IR files (`<slug>.json`) are written or checked.
    #[arg(long, value_name = "DIR")]
    ir_dir: Option<PathBuf>,
    /// Print the built pack as decoded JSON Lines after writing it.
    #[arg(long)]
    dump: bool,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    version: String,
    source_repository: String,
    github_repository: String,
    license: String,
    /// The Lua compatibility level a zapret2 manifest pins alongside its engine. Optional and
    /// unused by the four manifests that have no Lua; see [`LuaPin`].
    #[serde(default)]
    lua: Option<LuaPin>,
    target: std::collections::HashMap<String, Target>,
}

/// The Lua half of a zapret2 pin, read from the `[lua]` table of `upstream/zapret2.toml`.
///
/// Its own table rather than another `Manifest` field, for the same reason `ImageManifest` exists:
/// `compat` is a property of the **pin**, not of a target, and reading it from a table that the four
/// archive manifests simply do not have keeps the absence structural. A manifest that should have
/// declared a Lua level and did not fails to name it, rather than defaulting to a number that would
/// silently disagree with the binary's banner.
///
/// This is the value `nfqws2 --version` prints as `lua_compat_ver`, the value recorded in
/// `packaging/zapret-pack/lua-index.txt`, and the value `nekotui doctor` compares the running image
/// against. It lives here rather than in Rust because it changes when the pin does: a version
/// compiled into the product would turn every upstream bump into a code change (ADR-0076 decision 4).
#[derive(Debug, Deserialize)]
struct LuaPin {
    compat: u32,
}

/// An upstream artefact that is a **container image** rather than a per-platform archive.
///
/// A second struct rather than a `#[serde(default)]` on [`Manifest::target`], and the difference is
/// not cosmetic. `sing-box.toml` and its neighbours *must* declare a target table — a fetch is
/// per-architecture or it is nothing — while `adguardhome.toml` must not have one, because a
/// multi-arch index digest already names every architecture's manifest and a target table would be a
/// second copy of a fact the index owns. Making the field optional to accommodate one file would let
/// a typo in a `[target]` heading in the *other* four go unnoticed: the manifest would parse, and the
/// symptom would be "the target is missing" from the fetch rather than "the heading is misspelled"
/// from the parse, which are two failures that look nothing alike.
///
/// So the shape is named twice and each shape stays strict. `image` and `digest` are read for the
/// report and for no other reason — the runtime is what actually resolves the pin.
#[derive(Debug, Deserialize)]
struct ImageManifest {
    version: String,
    image: String,
    digest: String,
    github_repository: String,
}

#[derive(Debug, Deserialize)]
struct Target {
    url: String,
    sha256: Option<String>,
    archive: String,
    /// A single-file archive. Exactly one of `member`/`members` must be declared.
    #[serde(default)]
    member: Option<String>,
    /// The SHA-256 of the extracted file, as opposed to the archive that carried it. Verified after
    /// extraction, so the bytes that later get executed are pinned by content.
    #[serde(default)]
    member_sha256: Option<String>,
    /// A multi-file archive. zapret's Windows engine is an exe plus a driver and two DLLs, and the
    /// macOS one is a daemon plus its control client; neither is expressible as one `member`.
    #[serde(default)]
    members: Vec<Member>,
    /// The `lua/*.lua` modules that ship with this engine and must be pinned with it (ADR-0076).
    ///
    /// A second list rather than an extension of `members` because the two land in different places:
    /// a member becomes a file in `<root>/bin/`, a Lua module becomes a file in
    /// `<root>/zapret2/lua/`, under a name that is part of the contract — the compiler emits
    /// `--lua-init=@/opt/zapret2/lua/zapret-lib.lua`, so renaming one would break every argv it
    /// produces. `to` is therefore fixed to the archive's own file name and not spelled out per
    /// member; what is spelled out is the digest, because that is the part that must be explicit.
    #[serde(default)]
    lua_members: Vec<LuaMember>,
}

/// One pinned Lua module: where it lives in the archive, and what it must hash to.
///
/// `to` is derived from `from` rather than declared. A declared `to` would be a second place to
/// rename a module, and a rename that disagreed with the container path would produce a `--lua-init`
/// pointing at a file that is not there — an engine that starts and desynchronises nothing, which is
/// the failure ADR-0076 exists to make impossible.
#[derive(Debug, Deserialize)]
struct LuaMember {
    from: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct Member {
    /// Suffix-matched path inside the archive.
    from: String,
    /// File name written under `target/nekotui-tools/bin/`.
    to: String,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    digest: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::SingBox { target } => {
            let path = fetch_sing_box(target.as_deref()).await?;
            println!("{}", path.display());
        }
        Command::Xray { target } => {
            let path = fetch_xray(target.as_deref()).await?;
            println!("{}", path.display());
        }
        Command::Usque { target } => {
            let path = fetch_usque(target.as_deref()).await?;
            println!("{}", path.display());
        }
        Command::ZapretEngine { target, family } => match family {
            1 => {
                for path in fetch_zapret_engine(target.as_deref()).await? {
                    println!("{}", path.display());
                }
            }
            2 => {
                for path in fetch_zapret2_engine(target.as_deref()).await? {
                    println!("{}", path.display());
                }
            }
            other => anyhow::bail!("unknown zapret engine family {other}; expected 1 or 2"),
        },
        Command::ZapretLuaIndex { check, compat_only } => zapret_lua_index(check, compat_only)?,
        Command::ZapretPack(args) => {
            let options = zapret_pack::PackOptions {
                curated: args
                    .curated
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::CURATED_PATH)),
                presets_dir: args
                    .presets_dir
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::PRESETS_DIR)),
                assets_dir: args
                    .assets_dir
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::ASSETS_DIR)),
                zapret2_fakes: args.zapret2_fakes,
                source_manifest: args
                    .source
                    .unwrap_or_else(|| PathBuf::from("upstream/flowseal-z2.toml")),
                lua_index: args
                    .lua_index
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::LUA_INDEX_PATH)),
                zapret2_manifest: args
                    .zapret2_manifest
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::ZAPRET2_MANIFEST)),
                ir_dir: args
                    .ir_dir
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::IR_DIR)),
            };
            zapret_pack_command(&options, args.out, args.dump)?;
        }
        Command::ZapretPackCheck(args) => {
            let options = zapret_pack::PackOptions {
                curated: args
                    .curated
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::CURATED_PATH)),
                presets_dir: args
                    .presets_dir
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::PRESETS_DIR)),
                assets_dir: args
                    .assets_dir
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::ASSETS_DIR)),
                zapret2_fakes: args.zapret2_fakes,
                source_manifest: args
                    .source
                    .unwrap_or_else(|| PathBuf::from("upstream/flowseal-z2.toml")),
                lua_index: args
                    .lua_index
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::LUA_INDEX_PATH)),
                zapret2_manifest: args
                    .zapret2_manifest
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::ZAPRET2_MANIFEST)),
                ir_dir: args
                    .ir_dir
                    .unwrap_or_else(|| PathBuf::from(zapret_pack::IR_DIR)),
            };
            let committed = args
                .out
                .unwrap_or_else(|| std::path::PathBuf::from(zapret_pack::PACK_PATH));
            zapret_pack::check(&options, &committed)?;
        }
        Command::GeneratePerf { count } => generate_perf(count)?,
        Command::Package { target } => package(target.as_deref()).await?,
        Command::UpstreamCheck => upstream_check().await?,
    }
    Ok(())
}

/// Build the pack, write it, and print the report §10.3 asks for.
fn zapret_pack_command(
    options: &zapret_pack::PackOptions,
    out: Option<PathBuf>,
    dump: bool,
) -> Result<()> {
    let out = out.unwrap_or_else(|| PathBuf::from(zapret_pack::PACK_PATH));
    let (repository, revision) = zapret_pack::source_pin(&options.source_manifest)?;
    let built = zapret_pack::build(options)?;
    zapret_pack::write(&built, &out)?;
    zapret_pack::write_ir(&built, &options.ir_dir)?;

    println!("built {} from {repository}@{revision}", out.display());
    println!(
        "  pack {} (format {}), lua {} compat {}",
        built.header.id, built.header.format, built.header.lua.version, built.header.lua.compat
    );
    println!("  {}", built.summary());
    println!("  {} bytes deflated", built.bytes.len());
    println!(
        "  golden IR written to {} ({} files)",
        options.ir_dir.display(),
        built.strategies.len()
    );
    // The exclusion table is printed rather than summarised: a strategy that did not make it is the
    // one thing a reader needs to see, and «excluded» without the file names is not actionable.
    let table = built.exclusion_table();
    if table.is_empty() {
        println!("no strategies were excluded by G6");
    } else {
        print!("{table}");
    }
    if dump {
        zapret_pack::dump(&built.bytes)?;
    }
    Ok(())
}

fn read_manifest(path: &str) -> Result<Manifest> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {path}"))?;
    toml::from_str(&text).with_context(|| format!("parse {path}"))
}

/// The image-shaped counterpart of [`read_manifest`], strict in the same way.
fn read_image_manifest(path: &str) -> Result<ImageManifest> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {path}"))?;
    toml::from_str(&text).with_context(|| format!("parse {path}"))
}

/// The root of the fetched-upstream cache, `target/nekotui-tools` unless the environment moves it.
///
/// `NEKOTUI_TOOLS_DIR` exists because two environments now fetch **different targets of the same
/// artefact under the same file name**: the host tier fetches this host's `sing-box`/`nfqws` (for an
/// Apple Silicon macOS host, `aarch64-apple-darwin`), and the container tier fetches the Linux build
/// for the carrier's architecture (`aarch64-unknown-linux-gnu`). Both land in `<root>/bin/sing-box`,
/// so with one root the second fetch silently replaces the first — and the visible symptom would be
/// a host-tier fetch overwriting the Linux binaries the container image was built from, or the
/// container tier overwriting the host's own `sing-box`.
///
/// One variable rather than a flag per command, and the per-tool stamp moves with it: a stamp that
/// stayed behind would make the second root's cache look valid after the first root was refetched.
fn tools_root() -> PathBuf {
    std::env::var_os("NEKOTUI_TOOLS_DIR")
        .map_or_else(|| PathBuf::from("target/nekotui-tools"), PathBuf::from)
}

fn host_target() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc"),
        other => Err(anyhow::anyhow!("unsupported host target: {other:?}")),
    }
}

/// Every Rust target the release pipeline can stage, paired with the stable platform directory it
/// is published under (`dist/<platform>/`). This table is the single source of truth for the
/// staging layout; `scripts/archive-release.py` carries the same pairs and the static verifier
/// fails when the two tables disagree.
const PLATFORM_TARGETS: &[(&str, &str)] = &[
    ("x86_64-unknown-linux-gnu", "linux-amd64"),
    ("aarch64-unknown-linux-gnu", "linux-arm64"),
    ("x86_64-apple-darwin", "darwin-amd64"),
    ("aarch64-apple-darwin", "darwin-arm64"),
    ("x86_64-pc-windows-msvc", "windows-amd64"),
];

fn platform_for_target(target: &str) -> Result<&'static str> {
    PLATFORM_TARGETS
        .iter()
        .find_map(|(candidate, platform)| (*candidate == target).then_some(*platform))
        .ok_or_else(|| anyhow::anyhow!("no release platform mapping for target {target}"))
}

fn select_asset_target(tool: &str, target: &str, explicit_target: bool) -> String {
    let macos_major = host_macos_major();
    let selected = select_asset_target_for_macos_major(tool, target, explicit_target, macos_major);
    if selected != target {
        println!("macOS < 12 detected; using sing-box legacy macOS 10.13 compatibility asset");
    }
    selected
}

fn select_asset_target_for_macos_major(
    tool: &str,
    target: &str,
    explicit_target: bool,
    macos_major: Option<u32>,
) -> String {
    if tool == "sing-box"
        && !explicit_target
        && target == "x86_64-apple-darwin"
        && macos_major.is_some_and(|major| major < 12)
    {
        return "x86_64-apple-darwin-legacy-macos-10.13".to_string();
    }
    target.to_string()
}

fn host_macos_major() -> Option<u32> {
    if std::env::consts::OS != "macos" {
        return None;
    }
    let output = std::process::Command::new("sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .split('.')
        .next()?
        .parse()
        .ok()
}

async fn fetch_sing_box(target: Option<&str>) -> Result<PathBuf> {
    fetch_upstream("sing-box", "upstream/sing-box.toml", "sing-box", target).await
}

async fn fetch_xray(target: Option<&str>) -> Result<PathBuf> {
    fetch_upstream("xray", "upstream/xray.toml", "xray", target).await
}

/// Fetch the WARP engine for `target`.
///
/// The same single-member fetch `xray` uses, for a reason worth stating rather than inheriting
/// silently: `usque`'s release archives carry one executable (plus its README and licence), so `member`
/// suffices and the multi-member path is not needed. `member_sha256` is pinned per platform, which
/// means `fetch_upstream_members` treats the binary as identified by content and skips the banner probe —
/// a content digest is a stronger statement about the bytes than parsing a version line out of them
/// (see the comment there).
async fn fetch_usque(target: Option<&str>) -> Result<PathBuf> {
    fetch_upstream("usque", "upstream/usque.toml", "usque", target).await
}

/// Fetch the raw-tier zapret engine for `target`.
///
/// The platform decides which upstream is consulted, because the engine is not one project's
/// artefact. Linux and Windows take bol-van's `nfqws`/`winws`; macOS cannot, because bol-van's
/// Darwin build ships `tpws` and no packet engine, so it takes the PFLOG/BPF daemon from
/// zapret-for-mac instead (handbook §12.3).
async fn fetch_zapret_engine(target: Option<&str>) -> Result<Vec<PathBuf>> {
    let target = target
        .map(str::to_string)
        .unwrap_or(host_target()?.to_string());
    if target.contains("apple-darwin") {
        return fetch_upstream_members(
            "zapret-for-mac",
            "upstream/zapret-for-mac.toml",
            "zapretd",
            Some(&target),
        )
        .await;
    }
    fetch_upstream_members("zapret", "upstream/zapret.toml", "nfqws", Some(&target)).await
}

/// Where the fetched zapret2 Lua modules live, relative to [`tools_root`].
///
/// A directory rather than more entries in `bin/` because the *layout* is part of the contract:
/// `neko-runtime::zapret::lua_index::CONTAINER_LUA_DIR` names `/opt/zapret2/lua/<module>.lua`, and
/// the compiler emits exactly those absolute paths. Flattening them into `bin/` would still verify
/// the same bytes and then produce an argv naming files the image does not have.
fn zapret2_lua_dir() -> PathBuf {
    tools_root().join("zapret2").join("lua")
}

/// The aggregate digest of the fetched Lua directory, used as the image cache key.
///
/// Over the files' **contents in sorted file-name order**, not over the directory listing: a digest
/// of mtimes would invalidate the cache on every checkout, and a digest of an unsorted walk would
/// depend on the filesystem. Without this the cache key would be the `nfqws2` digest alone, and a
/// Lua change at a fixed engine version would reuse an image running the new Lua against the index
/// the product was compiled with (ADR-0076 decision 3).
fn lua_dir_digest(dir: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("read {}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "lua"))
        .collect();
    entries.sort();
    anyhow::ensure!(
        !entries.is_empty(),
        "no .lua modules under {}",
        dir.display()
    );
    for path in entries {
        let bytes = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        hasher.update(
            path.file_name()
                .context("a lua module has no file name")?
                .as_encoded_bytes(),
        );
        hasher.update(Sha256::digest(&bytes));
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Fetch zapret2's `nfqws2` **and** the `lua/` directory it loads, for one target.
///
/// A separate path from [`fetch_upstream_members`] rather than a parameter of it (ADR-0076
/// decision 6): that function writes every member flat into `<root>/bin/`, which is correct for
/// the four manifests that use it and wrong for a directory whose file names and layout the
/// compiler's argv depends on. The manifest **format** is shared — the same `Manifest`, `Target` and
/// digest rules — so this is a second placement, not a second format.
async fn fetch_zapret2_engine(target: Option<&str>) -> Result<Vec<PathBuf>> {
    let manifest_path = "upstream/zapret2.toml";
    let target = target
        .map(str::to_string)
        .unwrap_or(host_target()?.to_string());
    let manifest = read_manifest(manifest_path)?;
    let lua_pin = manifest
        .lua
        .as_ref()
        .context("upstream/zapret2.toml must declare a [lua] table with compat")?;
    // zapret2 publishes one asset per architecture under one name, so unlike sing-box there is no
    // legacy-variant selection to make here and no reason to consult `select_asset_target`.
    let asset_target = target.clone();
    let spec = manifest
        .target
        .get(&asset_target)
        .with_context(|| format!("no zapret2 asset for {asset_target}"))?;
    anyhow::ensure!(
        spec.members.is_empty() && spec.member.is_some(),
        "a zapret2 target declares `member` for nfqws2 and `lua_members` for the modules, not `members`"
    );
    let engine_member = spec
        .member
        .clone()
        .context("zapret2 target declares no `member`")?;
    let engine_sha = spec
        .member_sha256
        .as_deref()
        .filter(|value| value.len() == 64)
        .context("zapret2 target must pin nfqws2 by content")?;
    anyhow::ensure!(
        !spec.lua_members.is_empty(),
        "zapret2 target must pin its lua/ modules; an engine without the Lua it loads is inert"
    );

    let lua_dir = zapret2_lua_dir();
    let engine_out = tools_root().join("bin").join("nfqws2");
    let outputs: Vec<PathBuf> = std::iter::once(engine_out.clone())
        .chain(
            spec.lua_members
                .iter()
                .map(|member| lua_dir.join(lua_file_name(&member.from))),
        )
        .collect();

    // The stamp covers the Lua compatibility level as well as the versions, because it is what ties
    // this fetch to `packaging/zapret-pack/lua-index.txt`: an index built for compat 6 must not be
    // presented as the index of a compat 7 pin.
    let stamp = tools_root().join("zapret2.stamp");
    let expected_stamp = format!(
        "{}\n{target}\n{asset_target}\nlua_compat={}",
        manifest.version, lua_pin.compat
    );
    if outputs.iter().all(|out| out.exists())
        && std::fs::read_to_string(&stamp).is_ok_and(|cached| cached.starts_with(&expected_stamp))
    {
        println!(
            "using cached zapret2 {} ({asset_target}; {}, {}, lua_compat={})",
            manifest.version, manifest.license, manifest.source_repository, lua_pin.compat
        );
        return Ok(outputs);
    }

    println!(
        "fetching zapret2 {} ({asset_target}; {}, {}, lua_compat={})",
        manifest.version, manifest.license, manifest.source_repository, lua_pin.compat
    );
    let bytes = reqwest::Client::new()
        .get(&spec.url)
        .send()
        .await
        .with_context(|| format!("download zapret2 {}", manifest.version))?
        .error_for_status()
        .with_context(|| "zapret2 HTTP status".to_string())?
        .bytes()
        .await
        .with_context(|| "read zapret2 body".to_string())?;
    let actual = hex::encode(Sha256::digest(&bytes));
    let expected = match spec.sha256.as_deref().filter(|value| value.len() == 64) {
        Some(value) => value.to_string(),
        None => release_digest(&manifest.github_repository, &manifest.version, &spec.url).await?,
    };
    if !actual.eq_ignore_ascii_case(&expected) {
        anyhow::bail!("zapret2 checksum mismatch: expected {expected}, got {actual}");
    }

    std::fs::create_dir_all(tools_root().join("bin"))?;
    std::fs::create_dir_all(&lua_dir)?;

    extract_member(&bytes, &spec.archive, &engine_member, &engine_out)?;
    let engine_bytes = std::fs::read(&engine_out)?;
    let engine_actual = hex::encode(Sha256::digest(&engine_bytes));
    if !engine_actual.eq_ignore_ascii_case(engine_sha) {
        anyhow::bail!(
            "nfqws2 member checksum mismatch: expected {engine_sha}, got {engine_actual}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&engine_out, std::fs::Permissions::from_mode(0o755))?;
    }
    strip_quarantine(&engine_out)?;

    for member in &spec.lua_members {
        let out = lua_dir.join(lua_file_name(&member.from));
        extract_member(&bytes, &spec.archive, &member.from, &out)?;
        let actual = hex::encode(Sha256::digest(std::fs::read(&out)?));
        if !actual.eq_ignore_ascii_case(&member.sha256) {
            anyhow::bail!(
                "lua member {} checksum mismatch: expected {}, got {actual}",
                member.from,
                member.sha256
            );
        }
        // No quarantine stripping and no `chmod` here: these are data files read by Lua through
        // `--lua-init`, not executables, and marking them executable would be a lie about what they
        // are.
    }

    let compat = lua_pin.compat;
    verify_lua_index_compat(compat)?;

    if let Some(parent) = stamp.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // The stamp records the Lua **content** digest, not just the pinned version, so that a local
    // edit of a fetched module — or a pin that keeps a version but moves a digest, which the upstream
    // release process never does but a re-pin could — invalidates this cache instead of leaving a
    // `lua/` on disk that no longer matches the index the product was built with.
    std::fs::write(
        &stamp,
        format!(
            "{expected_stamp}\nlua_sha256={}\n",
            lua_dir_digest(&lua_dir)?
        ),
    )?;
    Ok(outputs)
}

/// The file name an archive member's Lua module keeps, `…/lua/zapret-lib.lua` → `zapret-lib.lua`.
fn lua_file_name(member: &str) -> String {
    member.rsplit('/').next().unwrap_or(member).to_string()
}

/// Refuse to serve a fetch whose Lua level disagrees with the committed index.
///
/// The index is what the compiler gates every `--lua-desync` name against, and it is embedded in the
/// product rather than read at run time. A mismatch here means the product was built against a
/// different Lua than the image will run, which is the silent-inert-engine failure ADR-0076 is
/// about — so it is caught at fetch time, where the message can still name both sides.
fn verify_lua_index_compat(compat: u32) -> Result<()> {
    let index_path = "packaging/zapret-pack/lua-index.txt";
    let Ok(index) = std::fs::read_to_string(index_path) else {
        // Not an error: the index is generated by `zapret-lua-index`, and a fresh checkout that has
        // not fetched yet should be able to fetch. `zapret-lua-index` closes the loop right after.
        return Ok(());
    };
    let recorded = index
        .lines()
        .find_map(|line| line.strip_prefix("lua_compat="))
        .and_then(|value| value.trim().parse::<u32>().ok())
        .with_context(|| format!("{index_path} has no lua_compat= line"))?;
    anyhow::ensure!(
        recorded == compat,
        "upstream/zapret2.toml pins lua_compat={compat} but {index_path} was built for \
         lua_compat={recorded}; re-run 'just zapret-lua-index' and commit the result"
    );
    Ok(())
}

/// Regenerate `packaging/zapret-pack/lua-index.txt` from the fetched, pinned zapret2 Lua.
///
/// The file is committed and embedded (`neko-runtime::zapret::lua_index`), because the set of
/// functions the compiler will accept is a property of the pin this binary was built against, not of
/// the container that happens to be running. It is therefore generated by a build tool and diffed in
/// review, and `--check` is the form CI uses.
///
/// The scan is `^function NAME(` on the raw text rather than a Lua parse: upstream ships no Lua
/// interpreter to build against, the declaration form is the one the modules use uniformly, and a
/// parser would be a second thing that has to agree with upstream's syntax choices. Names are
/// validated as `[A-Za-z0-9_]+` rather than accepted verbatim, so a file that is not the Lua we
/// expect shows up as a parse failure instead of as a function named `(`.
fn zapret_lua_index(check: bool, compat_only: bool) -> Result<()> {
    const INDEX_PATH: &str = "packaging/zapret-pack/lua-index.txt";
    const HEADER: &str = "\
# zapret2 Lua function index — generated by `xtask zapret-lua-index` from the pinned
# zapret2 release (upstream/zapret2.toml). One `<function>\\t<module>` per line, sorted by
# function. `module` is one of lib/antidpi/auto/obfs/tests/pcap; the last two are the
# debug modules the compiler refuses (handbook §9.2 rule 4).
";
    let manifest: Manifest = toml::from_str(&std::fs::read_to_string("upstream/zapret2.toml")?)?;
    let compat = manifest
        .lua
        .as_ref()
        .context("upstream/zapret2.toml must declare a [lua] table with compat")?
        .compat;
    if compat_only {
        println!("{compat}");
        return Ok(());
    }

    let lua_dir = zapret2_lua_dir();
    let mut modules: Vec<(String, String)> = Vec::new();
    for path in std::fs::read_dir(&lua_dir).with_context(|| {
        format!(
            "read {}; run 'cargo run -p xtask -- zapret-engine --family 2' first",
            lua_dir.display()
        )
    })? {
        let path = path?.path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .with_context(|| format!("non-UTF8 module name under {}", lua_dir.display()))?;
        // Matched case-insensitively because upstream's files are lower-case today and a `LUA`
        // suffix would otherwise be skipped silently, leaving the index one module short of the
        // engine's — which is a gate that stops admitting names rather than one that starts
        // rejecting them, and therefore fails in the dangerous direction.
        let is_lua = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"));
        if !is_lua {
            continue;
        }
        // `zapret-lib.lua` → `lib`, matching `LuaModule::as_str` in neko-runtime.
        let module = name
            .trim_end_matches(".lua")
            .trim_start_matches("zapret-")
            .to_ascii_lowercase();
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        for line in text.lines() {
            let Some(rest) = line.strip_prefix("function ") else {
                continue;
            };
            let function = rest.split_once('(').map_or(rest, |(name, _)| name).trim();
            anyhow::ensure!(
                !function.is_empty()
                    && function
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "{} declares a function name that is not [A-Za-z0-9_]+: {function:?}",
                path.display()
            );
            modules.push((function.to_string(), module.clone()));
        }
    }
    anyhow::ensure!(
        !modules.is_empty(),
        "no Lua functions found under {}",
        lua_dir.display()
    );
    modules.sort();
    modules.dedup_by(|left, right| left.0 == right.0);

    let mut rendered = String::from(HEADER);
    rendered.push_str("lua_compat=");
    rendered.push_str(&compat.to_string());
    rendered.push('\n');
    for (function, module) in &modules {
        rendered.push_str(function);
        rendered.push('\t');
        rendered.push_str(module);
        rendered.push('\n');
    }

    let existing = std::fs::read_to_string(INDEX_PATH).unwrap_or_default();
    if existing == rendered {
        println!(
            "{} is up to date ({} functions, lua_compat={compat})",
            INDEX_PATH,
            modules.len()
        );
        return Ok(());
    }
    if check {
        anyhow::bail!(
            "{} differs from the pinned Lua ({} functions, lua_compat={compat}); \
             run 'just zapret-lua-index' and commit the result",
            INDEX_PATH,
            modules.len()
        );
    }
    std::fs::write(INDEX_PATH, rendered).with_context(|| format!("write {INDEX_PATH}"))?;
    println!(
        "wrote {INDEX_PATH} ({} functions, lua_compat={compat})",
        modules.len()
    );
    Ok(())
}

/// One file to take out of an archive: where it lives, what to call it, and its content digest.
#[derive(Debug)]
struct Wanted {
    member: String,
    name: String,
    sha256: Option<String>,
}

/// Resolve a target's member list.
///
/// A single-member target names its output after the caller's `binary_stem` (sing-box, Xray, the
/// Linux `nfqws`). A multi-member target names each output explicitly, because there the engine is
/// not one file: zapret's Windows engine is the exe plus a driver and two DLLs, and the macOS one is
/// a daemon plus its control client.
fn wanted_members(spec: &Target, binary_stem: &str, target: &str) -> Result<Vec<Wanted>> {
    if !spec.members.is_empty() {
        if spec.member.is_some() {
            return Err(anyhow::anyhow!(
                "a target must declare either `member` or `members`, not both"
            ));
        }
        return Ok(spec
            .members
            .iter()
            .map(|member| Wanted {
                member: member.from.clone(),
                name: member.to.clone(),
                sha256: member.sha256.clone(),
            })
            .collect());
    }
    let member = spec
        .member
        .clone()
        .context("a target must declare `member` or `members`")?;
    let name = if target.contains("windows") {
        format!("{binary_stem}.exe")
    } else {
        binary_stem.to_string()
    };
    Ok(vec![Wanted {
        member,
        name,
        sha256: spec.member_sha256.clone(),
    }])
}

/// How a tool is asked to print its version. zapret's engines use zapret's own option parser, which
/// spells the flag `--version`; sing-box, Xray and the zapret-for-mac Go binaries take the bare word.
fn version_flag(tool: &str) -> &'static str {
    match tool {
        "zapret" => "--version",
        _ => "version",
    }
}

async fn fetch_upstream(
    tool: &str,
    manifest_path: &str,
    binary_stem: &str,
    target: Option<&str>,
) -> Result<PathBuf> {
    fetch_upstream_members(tool, manifest_path, binary_stem, target)
        .await?
        .into_iter()
        .next()
        .with_context(|| format!("{tool} manifest produced no file"))
}

/// Fetch every member a target declares, writing each under `target/nekotui-tools/bin/`.
async fn fetch_upstream_members(
    tool: &str,
    manifest_path: &str,
    binary_stem: &str,
    target: Option<&str>,
) -> Result<Vec<PathBuf>> {
    let explicit_target = target.is_some();
    let target = target
        .map(str::to_string)
        .unwrap_or(host_target()?.to_string());
    let manifest = read_manifest(manifest_path)?;
    let asset_target = select_asset_target(tool, &target, explicit_target);
    let spec = manifest
        .target
        .get(&asset_target)
        .with_context(|| format!("no {tool} asset for {asset_target}"))?;
    let wanted = wanted_members(spec, binary_stem, &target)?;
    let out_dir = tools_root().join("bin");
    let outputs: Vec<PathBuf> = wanted
        .iter()
        .map(|member| out_dir.join(&member.name))
        .collect();
    // The output paths are intentionally stable for local launchers, but their cache stamp includes
    // both the requested target and the concrete upstream asset. Without both, an old-macOS
    // compatibility fetch or alternating cross-target package build could silently reuse the
    // wrong executable.
    let stamp = tools_root().join(format!("{tool}.stamp"));
    let expected_stamp = format!("{}\n{target}\n{asset_target}", manifest.version);
    if outputs.iter().all(|out| out.exists())
        && std::fs::read_to_string(&stamp).is_ok_and(|cached| cached.trim_end() == expected_stamp)
    {
        println!(
            "using cached {tool} {} ({asset_target}; {}, {})",
            manifest.version, manifest.license, manifest.source_repository
        );
        return Ok(outputs);
    }

    println!(
        "fetching {tool} {} ({asset_target}; {}, {})",
        manifest.version, manifest.license, manifest.source_repository
    );
    let bytes = reqwest::Client::new()
        .get(&spec.url)
        .send()
        .await
        .with_context(|| format!("download {tool}"))?
        .error_for_status()
        .with_context(|| format!("{tool} HTTP status"))?
        .bytes()
        .await
        .with_context(|| format!("read {tool} body"))?;
    let actual = hex::encode(Sha256::digest(&bytes));
    let expected = match spec.sha256.as_deref().filter(|value| value.len() == 64) {
        Some(value) => value.to_string(),
        None => release_digest(&manifest.github_repository, &manifest.version, &spec.url).await?,
    };
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(anyhow::anyhow!(
            "{tool} checksum mismatch: expected {expected}, got {actual}"
        ));
    }

    std::fs::create_dir_all(&out_dir)?;
    extract_members(&bytes, spec, &wanted, &outputs)?;

    // Prove the binary runs and reports the pinned version — but only where no per-file digest was
    // pinned. A content digest already establishes identity far more strongly than parsing a banner
    // can, and zapret's engines print one of two banner shapes depending on how upstream built them
    // ("github version <n>" when built with the release stamps, otherwise "self-built version
    // <date> <time>"), so probing there would test the build stamp rather than the download.
    let pinned_by_content = wanted.iter().all(|member| {
        member
            .sha256
            .as_deref()
            .is_some_and(|value| value.len() == 64)
    });
    if target == host_target()? && !pinned_by_content {
        verify_reported_version(tool, &manifest.version, &outputs[0])?;
    }

    if let Some(parent) = stamp.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&stamp, format!("{expected_stamp}\n"))?;
    Ok(outputs)
}

/// Write every wanted member out of the verified archive, checking each file's own digest as it
/// lands. The per-file pin is the stronger control: it names the exact bytes that will later be
/// executed rather than only the container they arrived in.
fn extract_members(
    bytes: &[u8],
    spec: &Target,
    wanted: &[Wanted],
    outputs: &[PathBuf],
) -> Result<()> {
    for (member, out) in wanted.iter().zip(outputs) {
        extract_member(bytes, &spec.archive, &member.member, out)?;
        if let Some(expected) = member.sha256.as_deref().filter(|value| value.len() == 64) {
            let extracted = std::fs::read(out)?;
            let actual = hex::encode(Sha256::digest(&extracted));
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(anyhow::anyhow!(
                    "member {} checksum mismatch: expected {expected}, got {actual}",
                    member.name
                ));
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o755))?;
        }
        strip_quarantine(out)?;
    }
    Ok(())
}

/// Run the freshly extracted binary and require it to report the pinned version.
fn verify_reported_version(tool: &str, version: &str, out: &Path) -> Result<()> {
    let output = std::process::Command::new(out)
        .arg(version_flag(tool))
        .output()
        .with_context(|| format!("run downloaded {tool}"))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(anyhow::anyhow!(
            "downloaded {tool} version check failed: status={} stdout={stdout:?} stderr={stderr:?}",
            output.status
        ));
    }
    let reported = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !reported.contains(version) {
        return Err(anyhow::anyhow!(
            "downloaded {tool} did not report pinned version {version}"
        ));
    }
    Ok(())
}

async fn release_digest(repository: &str, version: &str, url: &str) -> Result<String> {
    let asset = url.rsplit('/').next().context("asset name")?;
    let api = format!("https://api.github.com/repos/{repository}/releases/tags/v{version}");
    let release = reqwest::Client::new()
        .get(api)
        .header(reqwest::header::USER_AGENT, "nekotui-rs-xtask")
        .send()
        .await
        .context("query GitHub release metadata")?
        .error_for_status()?
        .json::<GithubRelease>()
        .await?;
    if release.draft || release.prerelease || release.tag_name != format!("v{version}") {
        return Err(anyhow::anyhow!(
            "GitHub release metadata for {repository} v{version} is not the expected stable tag"
        ));
    }
    let digest = release
        .assets
        .into_iter()
        .find(|candidate| candidate.name == asset)
        .and_then(|candidate| candidate.digest)
        .context("release asset has no SHA-256 digest; pin sha256 in manifest")?;
    digest
        .strip_prefix("sha256:")
        .map(str::to_string)
        .context("unexpected GitHub digest format")
}

// Quarantine attributes are a macOS concept, so outside macOS this is a no-op — but the argument
// and the `Result` stay on every platform, or every call site would need a `#[cfg]`. Without the
// attribute the no-op is an unused argument and an always-`Ok` function, which `-D warnings`
// turns into an error on Windows.
#[cfg_attr(
    not(target_os = "macos"),
    allow(unused_variables, clippy::unnecessary_wraps)
)]
fn strip_quarantine(out: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("xattr")
            .args(["-cr", out.to_str().context("non-UTF8 output path")?])
            .status()
            .with_context(|| format!("clear quarantine attributes on {}", out.display()))?;
        if !status.success() {
            return Err(anyhow::anyhow!(
                "failed to clear quarantine attributes on {}: {status}",
                out.display()
            ));
        }
    }
    Ok(())
}

fn extract_member(bytes: &[u8], archive: &str, member: &str, out: &Path) -> Result<()> {
    match archive {
        "tar.gz" => {
            let gz = GzDecoder::new(Cursor::new(bytes));
            let mut tar = tar::Archive::new(gz);
            for entry in tar.entries()? {
                let mut entry = entry?;
                let path = entry.path()?.to_path_buf();
                if path.to_string_lossy().ends_with(member) {
                    let mut file = File::create(out)?;
                    std::io::copy(&mut entry, &mut file)?;
                    return Ok(());
                }
            }
            Err(anyhow::anyhow!("member {member} not found in archive"))
        }
        "zip" => {
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
            for index in 0..archive.len() {
                let mut file = archive.by_index(index)?;
                // `zip` 9 returns the member name as a `Result` (the entry's stored name may not be
                // valid UTF-8), so an unreadable name is an error here rather than a silent miss.
                if file.name()?.ends_with(member) {
                    let mut out_file = File::create(out)?;
                    std::io::copy(&mut file, &mut out_file)?;
                    return Ok(());
                }
            }
            Err(anyhow::anyhow!("member {member} not found in zip"))
        }
        other => Err(anyhow::anyhow!("unsupported archive type {other}")),
    }
}

fn generate_perf(count: usize) -> Result<()> {
    let path = PathBuf::from(format!("fixtures/perf/servers-{count}.jsonl"));
    let mut file = File::create(&path)?;
    for index in 0..count {
        let proto = match index % 7 {
            0 => "vless",
            1 => "vmess",
            2 => "shadowsocks",
            3 => "trojan",
            4 => "hysteria2",
            5 => "tuic",
            _ => "socks",
        };
        writeln!(
            file,
            "{}",
            serde_json::json!({"index":index,"protocol":proto,"address":format!("node-{}.example.test",index%1000),"port":10000+(index%50000),"name":format!("Synthetic Node {index:06}"),"latency_ms":if index%5==0{serde_json::Value::Null}else{serde_json::json!(20+index%500)},"traffic_up_total":index*1024,"traffic_down_total":index*4096})
        )?;
    }
    println!(
        "generated {} deterministic rows at {}",
        count,
        path.display()
    );
    Ok(())
}

async fn package(target: Option<&str>) -> Result<()> {
    let target = target.unwrap_or(host_target()?);
    let platform = platform_for_target(target)?;
    let sing_box = fetch_sing_box(Some(target)).await?;
    let xray = fetch_xray(Some(target)).await?;
    // The WARP engine ships in the archive (rule §22.20, decision W1): it is the emergency channel,
    // and an emergency channel that has to be downloaded when the network is already gone is not an
    // emergency channel. Its absence would otherwise only surface as `WarpEngineUnavailable` on the
    // user's machine, so it is fetched here like the other two and required by
    // `scripts/archive-release.py` afterwards.
    let usque = fetch_usque(Some(target)).await?;
    // The staging directory is named after the published platform, not the Rust triple or the
    // workspace version: `scripts/archive-release.py`, the installers and the run-package recipe
    // all address a bundle as `dist/<platform>/`, and the version travels separately in
    // `dist/version.txt`.
    let root = PathBuf::from("dist").join(platform);
    let native_host = target == host_target()?;
    if root.exists() {
        std::fs::remove_dir_all(&root)?;
    }
    std::fs::create_dir_all(root.join("bin"))?;
    let exe = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    // `nekotui-helper` is staged on every platform even though only macOS gives it work to do
    // (ADR-0056): the bundle keeps one shape, the product resolves it as a sibling without asking
    // which platform it is on, and a missing binary would be a failure mode that only appears on the
    // one platform where the helper matters.
    for name in ["nekotui", "nekotuid", "nekotui-helper"] {
        let target_build = PathBuf::from(format!("target/{target}/release/{name}{exe}"));
        let host_build = PathBuf::from(format!("target/release/{name}{exe}"));
        let actual = if target_build.exists() {
            target_build
        } else if native_host && host_build.exists() {
            host_build
        } else {
            return Err(anyhow::anyhow!(
                "missing release binary for target {target}: {}",
                target_build.display()
            ));
        };
        std::fs::copy(&actual, root.join(format!("{name}{exe}")))
            .with_context(|| format!("copy {}", actual.display()))?;
    }
    if target.contains("windows") {
        // `nekotui-win-helper.exe` is the elevated TUN supervisor and `nekotuid-background.exe` is
        // the windowless daemon the service registration starts (`ADR-0162`). Both are Windows-only
        // and both are mandatory: a bundle without the background daemon would install a service
        // whose action is a console window, which is exactly the failure this binary removes.
        for name in ["nekotui-win-helper", "nekotuid-background"] {
            let target_build = PathBuf::from(format!("target/{target}/release/{name}.exe"));
            let host_build = PathBuf::from(format!("target/release/{name}.exe"));
            let actual = if target_build.exists() {
                target_build
            } else if native_host && host_build.exists() {
                host_build
            } else {
                return Err(anyhow::anyhow!(
                    "missing Windows binary for target {target}: {}",
                    target_build.display()
                ));
            };
            std::fs::copy(&actual, root.join(format!("{name}.exe")))
                .with_context(|| format!("copy {}", actual.display()))?;
        }
    }
    std::fs::copy(
        sing_box,
        root.join("bin").join(if target.contains("windows") {
            "sing-box.exe"
        } else {
            "sing-box"
        }),
    )?;
    std::fs::copy(
        xray,
        root.join("bin").join(if target.contains("windows") {
            "xray.exe"
        } else {
            "xray"
        }),
    )?;
    std::fs::copy(
        usque,
        root.join("bin").join(if target.contains("windows") {
            "usque.exe"
        } else {
            "usque"
        }),
    )?;
    for name in ["THIRD_PARTY_NOTICES", "README.md"] {
        if Path::new(name).exists() {
            std::fs::copy(name, root.join(name))?;
        }
    }
    // The first-run defaults (`ADR-0203`). `AppConfig::load_or_create` seeds `warp_masque_sni` from
    // this file once, when it creates `config-v1.json`, and never reads it again. It is staged beside
    // the binaries because that is the anchor a daemon started by launchd or systemd has
    // (`current_exe`), and the copy is **required**: a package that silently lost it would fall back
    // to the compiled Cloudflare name and look like a network failure on the line this build targets.
    let defaults = Path::new("packaging/defaults/nekotui-defaults.toml");
    std::fs::copy(defaults, root.join("nekotui-defaults.toml"))
        .with_context(|| format!("copy {}", defaults.display()))?;
    // The launch pair (iteration 64). A staged bundle is a directory that gets handed to somebody,
    // and "which binary, which variables, which working directory" is three answers they should not
    // have to look up: `start_nekotui` runs the bundle beside itself and `start_nekotui_sticky` runs `start_nekotui` with
    // `NEKOTUI_RESTORE=full` (`ADR-0166`). The files are copied **verbatim** from `packaging/launch`
    // rather than generated per platform — the only platform difference is which pair a host can run,
    // and both pairs are committed so a bundle carries the ones its own platform uses.
    //
    // `std::fs::copy` carries the source's permission bits, and the mode is set again here anyway:
    // a checkout whose executable bit was lost (a zip of the repository, a Windows `core.fileMode`)
    // would otherwise ship a launcher nobody can run.
    let launch = if target.contains("windows") {
        ["start_nekotui.cmd", "start_nekotui_sticky.cmd"]
    } else {
        ["start_nekotui.sh", "start_nekotui_sticky.sh"]
    };
    for name in launch {
        let source = Path::new("packaging/launch").join(name);
        let destination = root.join(name);
        std::fs::copy(&source, &destination)
            .with_context(|| format!("copy {}", source.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Only for the pair the platform actually executes: a `.cmd` staged on a Unix host for a
            // Windows target is data, and giving it an execute bit would say otherwise.
            if !target.contains("windows") {
                std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(0o755))?;
            }
        }
    }
    println!(
        "package staged at {} for target {target} (platform {platform})",
        root.display()
    );
    Ok(())
}

/// The latest release tag of a repository, as GitHub reports it.
///
/// Split out of [`upstream_check`] because the resolver's manifest is a different shape (see
/// [`ImageManifest`]) and both halves have to ask the same question the same way.
async fn latest_release(repository: &str) -> Result<String> {
    let api = format!("https://api.github.com/repos/{repository}/releases/latest");
    let json: serde_json::Value = reqwest::Client::new()
        .get(api)
        .header(reqwest::header::USER_AGENT, "nekotui-rs-xtask")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(json["tag_name"].as_str().unwrap_or("unknown").to_owned())
}

async fn upstream_check() -> Result<()> {
    for (name, path) in [
        ("sing-box", "upstream/sing-box.toml"),
        ("xray", "upstream/xray.toml"),
        ("zapret", "upstream/zapret.toml"),
        ("zapret-for-mac", "upstream/zapret-for-mac.toml"),
        ("zapret2", "upstream/zapret2.toml"),
        ("usque", "upstream/usque.toml"),
    ] {
        let manifest = read_manifest(path)?;
        let latest = latest_release(&manifest.github_repository).await?;
        // zapret2 additionally pins the Lua level its engine must agree with, and that number is the
        // one thing in this command whose drift is silent: a newer zapret2 with the same
        // `lua_compat` is safe, a changed `lua_compat` means every strategy referencing a Lua
        // function may need re-conversion. Printed beside the tag so a pin that is current by version
        // and stale by Lua is visible in one line.
        match manifest.lua.as_ref() {
            Some(lua) => println!(
                "{name}: pinned={} lua_compat={} latest={latest}",
                manifest.version, lua.compat
            ),
            None => println!("{name}: pinned={} latest={latest}", manifest.version),
        }
    }
    // The DNS resolver, which is pinned as a **container image** rather than a per-platform archive,
    // so it is read through its own struct and cannot go in the loop above — see `ImageManifest`.
    //
    // Reported here for the same reason as the others: the question this command answers is "is the
    // pin behind upstream", and a pin nobody checks is a pin that quietly ages. The digest is printed
    // beside the tag because the tag is a label and the digest is the thing that is actually held to:
    // an upstream that re-tags the version we pin changes the label and not the bytes, and a reader
    // who saw only the tag would not be able to tell that from a real drift.
    let image: ImageManifest = read_image_manifest("upstream/adguardhome.toml")?;
    let latest = latest_release(&image.github_repository).await?;
    println!(
        "adguardhome: pinned={} ({}@{}) latest={latest}",
        image.version, image.image, image.digest
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        ImageManifest, Manifest, PLATFORM_TARGETS, Target, host_target, platform_for_target,
        select_asset_target_for_macos_major, wanted_members,
    };

    fn single(member: &str) -> Target {
        Target {
            url: "https://example.invalid/a.tar.gz".to_owned(),
            sha256: None,
            archive: "tar.gz".to_owned(),
            member: Some(member.to_owned()),
            member_sha256: None,
            members: Vec::new(),
            lua_members: Vec::new(),
        }
    }

    #[test]
    fn every_release_target_has_a_stable_platform_directory() {
        assert_eq!(PLATFORM_TARGETS.len(), 5);
        for (target, platform) in PLATFORM_TARGETS {
            assert_eq!(platform_for_target(target).unwrap(), *platform);
            assert!(
                platform.split_once('-').is_some_and(|(os, arch)| {
                    !os.is_empty() && matches!(arch, "amd64" | "arm64")
                }),
                "{platform} must be an <os>-<arch> directory name"
            );
        }
    }

    #[test]
    fn the_host_target_always_has_a_platform_directory() {
        assert!(platform_for_target(host_target().unwrap()).is_ok());
    }

    #[test]
    fn unsupported_targets_are_rejected_instead_of_staged_somewhere_unexpected() {
        assert!(platform_for_target("riscv64gc-unknown-linux-gnu").is_err());
    }

    #[test]
    fn upstream_manifests_deserialize_with_flat_target_keys() {
        let sing_box: Manifest = toml::from_str(include_str!("../../../upstream/sing-box.toml"))
            .expect("sing-box manifest must deserialize");
        let legacy = sing_box
            .target
            .get("x86_64-apple-darwin-legacy-macos-10.13")
            .expect("legacy macOS target must be a flat target key");
        assert!(
            legacy
                .url
                .ends_with("sing-box-1.14.4-darwin-amd64-legacy-macos-10.13.tar.gz")
        );

        let xray: Manifest = toml::from_str(include_str!("../../../upstream/xray.toml"))
            .expect("Xray manifest must deserialize");
        assert!(xray.target.contains_key("x86_64-apple-darwin"));
    }

    /// The resolver's manifest is an **image pin**, and it is a different shape from the four
    /// archives — which is the whole reason `upstream_check` reads it through its own struct.
    ///
    /// Asserted in both directions, and the second half is the one worth having: it parses as an
    /// `ImageManifest`, and it does **not** parse as a `Manifest`, because that struct requires a
    /// target table this file must not have. A test that only asserted the first half would pass just
    /// as well after someone made `Manifest::target` optional to "simplify" the two structs into one —
    /// and that change would make a misspelled `[target]` heading in `sing-box.toml` parse cleanly and
    /// surface later as a missing target, which is a different bug in a different place.
    #[test]
    fn the_resolver_manifest_is_an_image_pin_and_not_an_archive_pin() {
        let text = include_str!("../../../upstream/adguardhome.toml");
        let image: ImageManifest =
            toml::from_str(text).expect("the resolver manifest must deserialize");
        assert_eq!(image.image, "adguard/adguardhome");
        assert_eq!(
            image.digest.len(),
            "sha256:".len() + 64,
            "the pin is a full sha256 digest, not a short or truncated one"
        );
        assert!(image.digest.starts_with("sha256:"));
        assert!(
            image.version.starts_with('v'),
            "the version is the upstream tag as published: {}",
            image.version
        );
        assert!(
            toml::from_str::<Manifest>(text).is_err(),
            "an image pin must not parse as an archive manifest"
        );
    }

    #[test]
    fn old_intel_macos_uses_legacy_sing_box_asset_for_local_fetch() {
        assert_eq!(
            select_asset_target_for_macos_major("sing-box", "x86_64-apple-darwin", false, Some(10),),
            "x86_64-apple-darwin-legacy-macos-10.13"
        );
        assert_eq!(
            select_asset_target_for_macos_major("sing-box", "x86_64-apple-darwin", false, Some(11),),
            "x86_64-apple-darwin-legacy-macos-10.13"
        );
    }

    #[test]
    fn modern_or_explicit_macos_fetch_keeps_standard_asset() {
        assert_eq!(
            select_asset_target_for_macos_major("sing-box", "x86_64-apple-darwin", false, Some(12),),
            "x86_64-apple-darwin"
        );
        assert_eq!(
            select_asset_target_for_macos_major("sing-box", "x86_64-apple-darwin", true, Some(10),),
            "x86_64-apple-darwin"
        );
    }

    fn zapret_manifest() -> Manifest {
        toml::from_str(include_str!("../../../upstream/zapret.toml"))
            .expect("zapret manifest must deserialize")
    }

    #[test]
    fn the_linux_engine_is_one_statically_linked_file() {
        let manifest = zapret_manifest();
        for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
            let spec = manifest.target.get(target).expect("linux target");
            let wanted = wanted_members(spec, "nfqws", target).expect("members");
            assert_eq!(wanted.len(), 1, "{target} has exactly one engine file");
            assert_eq!(wanted[0].name, "nfqws");
            assert!(
                wanted[0].member.contains("binaries/linux-"),
                "{target} must take the engine from the release's binaries tree"
            );
            assert_eq!(
                wanted[0].sha256.as_deref().map(str::len),
                Some(64),
                "{target} must pin the engine by content"
            );
        }
    }

    #[test]
    fn the_windows_engine_is_the_exe_plus_its_driver_and_dlls() {
        let manifest = zapret_manifest();
        let spec = manifest
            .target
            .get("x86_64-pc-windows-msvc")
            .expect("windows target");
        let names: Vec<String> = wanted_members(spec, "winws", "x86_64-pc-windows-msvc")
            .expect("members")
            .into_iter()
            .map(|member| member.name)
            .collect();
        assert_eq!(
            names,
            [
                "winws.exe",
                "WinDivert.dll",
                "WinDivert64.sys",
                "cygwin1.dll"
            ],
            "the Windows engine is four files and all four are needed to load"
        );
    }

    #[test]
    fn the_warp_engine_is_pinned_twice_on_every_platform_we_stage() {
        // `usque` is the one engine that ships *inside* the release archive (`ADR-0078`), so every
        // platform the pipeline stages has to carry both pins: the archive, because that is what is
        // downloaded, and the extracted member, because that is what will run.
        let manifest: Manifest = toml::from_str(include_str!("../../../upstream/usque.toml"))
            .expect("usque manifest must deserialize");
        assert_eq!(manifest.license, "MIT");
        assert!(
            manifest.lua.is_none(),
            "the Lua level belongs to zapret2's manifest, not to every manifest"
        );
        for (target, _) in PLATFORM_TARGETS.iter().copied() {
            let spec = manifest
                .target
                .get(target)
                .unwrap_or_else(|| panic!("usque manifest has no {target}"));
            assert_eq!(
                spec.archive, "zip",
                "{target}: usque publishes per-platform zip archives"
            );
            let archive = spec
                .sha256
                .as_deref()
                .unwrap_or_else(|| panic!("{target}: the archive is not pinned"));
            assert_eq!(archive.len(), 64, "{target}: archive digest length");
            assert!(
                archive.chars().all(|ch| ch.is_ascii_hexdigit()),
                "{target}: archive digest is not hexadecimal"
            );
            let wanted = wanted_members(spec, "usque", target).expect("members");
            assert_eq!(wanted.len(), 1, "{target}: usque ships one executable");
            // The written name is what the resolver and the release bundle look for, so it is derived
            // from the target rather than declared: a Windows fetch that wrote `usque` would produce an
            // archive no launcher can invoke, and one that declared `to` could disagree with the stem.
            assert_eq!(
                wanted[0].name,
                if target.contains("windows") {
                    "usque.exe"
                } else {
                    "usque"
                }
            );
            let member = wanted[0]
                .sha256
                .as_deref()
                .unwrap_or_else(|| panic!("{target}: the executable is not pinned by content"));
            assert_eq!(member.len(), 64, "{target}: member digest length");
            assert!(
                member.chars().all(|ch| ch.is_ascii_hexdigit()),
                "{target}: member digest is not hexadecimal"
            );
            assert_ne!(member, archive, "{target}: two pins of different things");
        }
        assert_eq!(
            manifest.target.len(),
            PLATFORM_TARGETS.len(),
            "a target nothing stages would be a pin that is never verified"
        );
    }

    #[test]
    fn every_zapret_engine_file_is_pinned_by_content() {
        // A pin that only covers the archive says nothing about which file inside it was taken, and
        // these are the bytes that later run with CAP_NET_ADMIN or Administrator.
        for (path, text) in [
            (
                "upstream/zapret.toml",
                include_str!("../../../upstream/zapret.toml"),
            ),
            (
                "upstream/zapret-for-mac.toml",
                include_str!("../../../upstream/zapret-for-mac.toml"),
            ),
        ] {
            let manifest: Manifest = toml::from_str(text).expect("manifest parses");
            for (target, spec) in &manifest.target {
                let wanted = wanted_members(spec, "engine", target).expect("members");
                assert!(!wanted.is_empty(), "{path} {target} declares no file");
                for member in wanted {
                    let sha = member
                        .sha256
                        .as_deref()
                        .unwrap_or_else(|| panic!("{path} {target} {} is unpinned", member.name));
                    assert_eq!(
                        sha.len(),
                        64,
                        "{path} {target} {} sha256 length",
                        member.name
                    );
                    assert!(
                        sha.chars().all(|ch| ch.is_ascii_hexdigit()),
                        "{path} {target} {} sha256 is not hexadecimal",
                        member.name
                    );
                }
            }
        }
    }

    #[test]
    fn the_macos_engine_is_the_daemon_and_its_control_client() {
        let manifest: Manifest =
            toml::from_str(include_str!("../../../upstream/zapret-for-mac.toml"))
                .expect("zapret-for-mac manifest must deserialize");
        let spec = manifest
            .target
            .get("aarch64-apple-darwin")
            .expect("arm64 macOS target");
        let names: Vec<String> = wanted_members(spec, "zapretd", "aarch64-apple-darwin")
            .expect("members")
            .into_iter()
            .map(|member| member.name)
            .collect();
        assert_eq!(names, ["zapretd", "zaprctl"]);
        // No Intel entry: upstream publishes no Intel asset, and an absent engine has to stay
        // distinguishable from a broken one (handbook §9.3 step 4).
        assert!(!manifest.target.contains_key("x86_64-apple-darwin"));
    }

    /// Every 64-character hexadecimal run in `text`, which is the shape of a SHA-256 pin.
    ///
    /// Deliberately shape-based rather than syntax-based: the two installers are a POSIX shell
    /// script and a `PowerShell` script, and parsing either would couple this guard to their syntax.
    /// What it has to catch is a digest that was copied, edited or dropped.
    fn hex_digests(text: &str) -> std::collections::BTreeSet<String> {
        let mut found = std::collections::BTreeSet::new();
        let bytes = text.as_bytes();
        let mut start = 0;
        while start < bytes.len() {
            if !bytes[start].is_ascii_hexdigit() {
                start += 1;
                continue;
            }
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            if end - start == 64 {
                found.insert(text[start..end].to_ascii_lowercase());
            }
            start = end;
        }
        found
    }

    /// Every digest a manifest pins for `targets`: the archive's, and each member's.
    fn pinned_digests(manifest: &Manifest, targets: &[&str]) -> std::collections::BTreeSet<String> {
        let mut digests = std::collections::BTreeSet::new();
        for target in targets {
            let spec = manifest
                .target
                .get(*target)
                .unwrap_or_else(|| panic!("{target} must exist in the manifest"));
            if let Some(archive) = spec.sha256.as_deref() {
                digests.insert(archive.to_ascii_lowercase());
            }
            for member in wanted_members(spec, "engine", target).expect("members") {
                if let Some(sha) = member.sha256 {
                    digests.insert(sha.to_ascii_lowercase());
                }
            }
        }
        digests
    }

    /// The installers repeat the pins, so drift has to be impossible to land rather than merely
    /// discouraged.
    ///
    /// A `curl -fsSL … | sh` script cannot run `xtask`, so the engine digests are written into it by
    /// hand. That is only acceptable with a guard: this test asserts that the digests a script
    /// carries are *exactly* the digests the manifest pins for the targets that script serves —
    /// nothing missing (a fetch that would go unverified) and nothing extra (a pin left behind after
    /// a version bump, which is how a stale digest survives).
    ///
    /// The split is by platform, not by convenience: the shell script serves Linux and macOS, the
    /// `PowerShell` one serves Windows. A digest in the wrong script fails here.
    #[test]
    fn the_install_scripts_pin_exactly_what_the_manifests_pin() {
        let zapret = zapret_manifest();
        let mac: Manifest = toml::from_str(include_str!("../../../upstream/zapret-for-mac.toml"))
            .expect("zapret-for-mac manifest must deserialize");

        let sh = include_str!("../../../scripts/install-zapret.sh");
        let ps1 = include_str!("../../../scripts/install-zapret.ps1");

        let mut expected_sh = pinned_digests(
            &zapret,
            &["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"],
        );
        expected_sh.extend(pinned_digests(&mac, &["aarch64-apple-darwin"]));
        assert_eq!(
            hex_digests(sh),
            expected_sh,
            "scripts/install-zapret.sh must pin exactly the Linux and macOS engine digests"
        );
        assert_eq!(
            hex_digests(ps1),
            pinned_digests(&zapret, &["x86_64-pc-windows-msvc"]),
            "scripts/install-zapret.ps1 must pin exactly the Windows engine digests"
        );

        // The digests cover the bytes; the version covers the URL that carries them. Without this a
        // script could fetch the right content from a tag nobody is pinning any more.
        for (path, text) in [
            ("scripts/install-zapret.sh", sh),
            ("scripts/install-zapret.ps1", ps1),
        ] {
            assert!(
                text.contains(&zapret.version),
                "{path} must name the pinned zapret version {}",
                zapret.version
            );
        }
        assert!(
            sh.contains(&mac.version),
            "scripts/install-zapret.sh must name the pinned zapret-for-mac version {}",
            mac.version
        );
    }

    #[test]
    fn a_single_member_target_names_its_output_after_the_binary_stem() {
        let wanted = wanted_members(&single("/sing-box"), "sing-box", "aarch64-apple-darwin")
            .expect("members");
        assert_eq!(wanted[0].name, "sing-box");
        let wanted = wanted_members(
            &single("/sing-box.exe"),
            "sing-box",
            "x86_64-pc-windows-msvc",
        )
        .expect("members");
        assert_eq!(wanted[0].name, "sing-box.exe");
    }

    #[test]
    fn a_multi_member_target_keeps_every_file_name_it_declares() {
        let mut spec = single("/unused");
        spec.member = None;
        spec.members = vec![
            super::Member {
                from: "/a".to_owned(),
                to: "a".to_owned(),
                sha256: None,
            },
            super::Member {
                from: "/b".to_owned(),
                to: "b".to_owned(),
                sha256: None,
            },
        ];
        let wanted = wanted_members(&spec, "ignored", "x86_64-pc-windows-msvc").expect("members");
        assert_eq!(
            wanted
                .iter()
                .map(|member| member.name.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"],
            "the binary stem must not rename explicitly named members"
        );
    }

    #[test]
    fn a_target_may_not_declare_both_member_shapes() {
        let mut spec = single("/a");
        spec.members = vec![super::Member {
            from: "/b".to_owned(),
            to: "b".to_owned(),
            sha256: None,
        }];
        let error = wanted_members(&spec, "x", "x86_64-unknown-linux-gnu")
            .expect_err("an ambiguous manifest is refused");
        assert!(error.to_string().contains("not both"), "{error}");
    }

    #[test]
    fn zaprets_engines_use_zaprets_own_version_flag() {
        // zapret's option parser spells the flag `--version`; the other upstreams take the bare word.
        assert_eq!(super::version_flag("zapret"), "--version");
        assert_eq!(super::version_flag("sing-box"), "version");
        assert_eq!(super::version_flag("xray"), "version");
        assert_eq!(super::version_flag("zapret-for-mac"), "version");
    }

    /// The zapret2 pin must carry the engine **and** all six Lua modules by content (ADR-0076).
    ///
    /// Asserted against the committed manifest rather than a fixture, because the thing being
    /// protected is the file the build actually reads. Each module is checked twice: that it is
    /// listed, and that its digest is a full SHA-256 — a truncated or empty digest would parse and
    /// then fail at download time, on a user's machine, instead of here.
    #[test]
    fn the_zapret2_pin_carries_the_engine_and_every_lua_module_by_content() {
        let manifest: Manifest = toml::from_str(include_str!("../../../upstream/zapret2.toml"))
            .expect("zapret2 manifest must deserialize with the shared Manifest shape");
        assert_eq!(
            manifest.lua.as_ref().map(|lua| lua.compat),
            Some(6),
            "the pinned lua_compat must match what nfqws2 --version prints"
        );
        assert_eq!(
            manifest.target.len(),
            2,
            "zapret2 has no Windows or macOS engine: the container runs the Linux build everywhere"
        );
        for (target, spec) in &manifest.target {
            assert!(!target.contains("windows"), "{target}");
            assert!(!target.contains("darwin"), "{target}");
            assert!(
                spec.members.is_empty(),
                "{target}: a zapret2 target declares `member`, not `members`"
            );
            assert_eq!(
                spec.member_sha256.as_deref().map(str::len),
                Some(64),
                "{target}: nfqws2 must be pinned by content, not only by archive"
            );
            assert_eq!(
                spec.sha256.as_deref().map(str::len),
                Some(64),
                "{target}: the archive must be pinned"
            );
            assert_eq!(
                spec.lua_members.len(),
                6,
                "{target}: all six Lua modules must be pinned with the engine"
            );
            for module in &spec.lua_members {
                assert_eq!(
                    module.sha256.len(),
                    64,
                    "{target}: {} has no full SHA-256",
                    module.from
                );
                assert!(
                    module.from.starts_with("/lua/zapret-")
                        && module.from.to_ascii_lowercase().ends_with(".lua"),
                    "{target}: {} is not a pinned module path",
                    module.from
                );
            }
        }
    }

    /// Every Lua target pins the **same** module digests.
    ///
    /// They must: `lua/` does not vary per architecture, so a per-target difference can only mean
    /// one of the two was hand-edited. That split would produce an x86 image and an arm64 image whose
    /// Lua differ, from one release that ships one directory — and the index generated from whichever
    /// target was fetched would be right for one and wrong for the other.
    #[test]
    fn every_zapret2_target_pins_identical_lua() {
        let manifest: Manifest =
            toml::from_str(include_str!("../../../upstream/zapret2.toml")).unwrap();
        let mut per_target: Vec<Vec<(String, String)>> = manifest
            .target
            .values()
            .map(|spec| {
                spec.lua_members
                    .iter()
                    .map(|member| (member.from.clone(), member.sha256.clone()))
                    .collect()
            })
            .collect();
        per_target.sort();
        assert_eq!(per_target.len(), 2);
        assert_eq!(
            per_target[0], per_target[1],
            "the per-architecture Lua pins must be identical"
        );
    }

    #[test]
    fn a_lua_module_keeps_its_archive_file_name() {
        // The container path is the contract: the compiler emits `--lua-init=@/opt/zapret2/lua/<file>`
        // from `LuaModule::file()`, so a manifest that could rename a module would be able to produce
        // an argv naming a file the image does not carry.
        assert_eq!(
            super::lua_file_name("/lua/zapret-lib.lua"),
            "zapret-lib.lua"
        );
        assert_eq!(
            super::lua_file_name("/lua/zapret-antidpi.lua"),
            "zapret-antidpi.lua"
        );
        assert_eq!(super::lua_file_name("zapret-obfs.lua"), "zapret-obfs.lua");
    }

    /// The committed index must describe the Lua this binary's compiler will gate against.
    ///
    /// The `lua_compat` line is the cross-check that makes ADR-0076 decision 4 work: the manifest
    /// says which Lua the engine needs, the index says which Lua the product was built against, and
    /// a disagreement between them is the silent-inert-engine failure. Asserted here so it fails on a
    /// commit that bumps one side, not on a user's machine at fetch time.
    #[test]
    fn the_committed_lua_index_records_the_pinned_compatibility_level() {
        let manifest: Manifest =
            toml::from_str(include_str!("../../../upstream/zapret2.toml")).unwrap();
        let compat = manifest.lua.expect("[lua] table").compat;
        let index = include_str!("../../../packaging/zapret-pack/lua-index.txt");
        assert!(
            index.contains(&format!("lua_compat={compat}")),
            "lua-index.txt must record lua_compat={compat} to match upstream/zapret2.toml"
        );
    }

    /// The Lua directory digest is the image cache key, so it must depend on content and on **name**
    /// and be indifferent to everything else.
    ///
    /// The name part is not decoration: two modules with identical bytes under different names are
    /// different files to `--lua-init`, and a digest blind to the name would let a swap pass.
    #[test]
    fn the_lua_directory_digest_follows_contents_and_names_only() {
        let dir =
            std::env::temp_dir().join(format!("nekotui-xtask-lua-digest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("zapret-lib.lua"), b"function a() end\n").unwrap();
        std::fs::write(dir.join("zapret-obfs.lua"), b"function b() end\n").unwrap();
        let first = super::lua_dir_digest(&dir).unwrap();

        // Re-reading the same bytes in a different creation order must not change the digest.
        let touched = dir.join("zapret-lib.lua");
        std::fs::write(&touched, b"function a() end\n").unwrap();
        assert_eq!(first, super::lua_dir_digest(&dir).unwrap());

        // Content changes it.
        std::fs::write(dir.join("zapret-obfs.lua"), b"function b() return 1 end\n").unwrap();
        assert_ne!(first, super::lua_dir_digest(&dir).unwrap());

        // Names it: identical bytes, swapped names, is a different Lua for the compiler.
        std::fs::write(dir.join("zapret-lib.lua"), b"function b() return 1 end\n").unwrap();
        std::fs::write(dir.join("zapret-obfs.lua"), b"function a() return 1 end\n").unwrap();
        let swapped = super::lua_dir_digest(&dir).unwrap();
        std::fs::write(dir.join("zapret-lib.lua"), b"function a() return 1 end\n").unwrap();
        std::fs::write(dir.join("zapret-obfs.lua"), b"function b() return 1 end\n").unwrap();
        assert_ne!(swapped, super::lua_dir_digest(&dir).unwrap());

        // A non-Lua file in the directory is not part of the contract and must not move the key.
        std::fs::write(dir.join("README"), b"not lua\n").unwrap();
        std::fs::write(dir.join("zapret-lib.lua"), b"function a() return 1 end\n").unwrap();
        assert_ne!(swapped, super::lua_dir_digest(&dir).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

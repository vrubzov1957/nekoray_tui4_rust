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
    /// Fetch the raw-tier zapret engine for a target (handbook §18.1, §22.1).
    ///
    /// Nothing is compiled: every platform's engine is taken from a pinned upstream release. See
    /// `docs/adr/ADR-0028-zapret-engine-acquisition.md` for why, and `upstream/zapret*.toml` for the
    /// per-file digests.
    ZapretEngine {
        #[arg(long)]
        target: Option<String>,
    },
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

#[derive(Debug, Deserialize)]
struct Manifest {
    version: String,
    source_repository: String,
    github_repository: String,
    license: String,
    target: std::collections::HashMap<String, Target>,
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
        Command::ZapretEngine { target } => {
            for path in fetch_zapret_engine(target.as_deref()).await? {
                println!("{}", path.display());
            }
        }
        Command::GeneratePerf { count } => generate_perf(count)?,
        Command::Package { target } => package(target.as_deref()).await?,
        Command::UpstreamCheck => upstream_check().await?,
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
                if file.name().ends_with(member) {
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
        let target_helper =
            PathBuf::from(format!("target/{target}/release/nekotui-win-helper.exe"));
        let host_helper = PathBuf::from("target/release/nekotui-win-helper.exe");
        let helper = if target_helper.exists() {
            target_helper
        } else if native_host && host_helper.exists() {
            host_helper
        } else {
            return Err(anyhow::anyhow!(
                "missing Windows helper for target {target}: {}",
                target_helper.display()
            ));
        };
        std::fs::copy(helper, root.join("nekotui-win-helper.exe"))?;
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
    for name in ["THIRD_PARTY_NOTICES", "README.md"] {
        if Path::new(name).exists() {
            std::fs::copy(name, root.join(name))?;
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
    ] {
        let manifest = read_manifest(path)?;
        let latest = latest_release(&manifest.github_repository).await?;
        println!("{name}: pinned={} latest={latest}", manifest.version);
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
                .ends_with("sing-box-1.13.21-darwin-amd64-legacy-macos-10.13.tar.gz")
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
    /// script and a PowerShell script, and parsing either would couple this guard to their syntax.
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
    /// PowerShell one serves Windows. A digest in the wrong script fails here.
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
}

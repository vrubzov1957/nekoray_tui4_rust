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

#[derive(Debug, Deserialize)]
struct Target {
    url: String,
    sha256: Option<String>,
    archive: String,
    member: String,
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

async fn fetch_upstream(
    tool: &str,
    manifest_path: &str,
    binary_stem: &str,
    target: Option<&str>,
) -> Result<PathBuf> {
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
    let binary_name = if target.contains("windows") {
        format!("{binary_stem}.exe")
    } else {
        binary_stem.to_string()
    };
    let out = PathBuf::from("target/nekotui-tools/bin").join(&binary_name);
    // The binary path is intentionally stable for local launchers, but its cache stamp includes
    // both the requested target and the concrete upstream asset. Without both, an old-macOS
    // compatibility fetch or alternating cross-target package build could silently reuse the
    // wrong executable.
    let stamp = PathBuf::from("target/nekotui-tools").join(format!("{tool}.stamp"));
    let expected_stamp = format!("{}\n{target}\n{asset_target}", manifest.version);
    if out.exists()
        && std::fs::read_to_string(&stamp).is_ok_and(|cached| cached.trim_end() == expected_stamp)
    {
        println!(
            "using cached {tool} {} ({asset_target}; {}, {})",
            manifest.version, manifest.license, manifest.source_repository
        );
        return Ok(out);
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

    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    extract_member(&bytes, &spec.archive, &spec.member, &out)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))?;
    }
    strip_quarantine(&out)?;

    if target == host_target()? {
        let output = std::process::Command::new(&out)
            .arg("version")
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
        if !reported.contains(&manifest.version) {
            return Err(anyhow::anyhow!(
                "downloaded {tool} did not report pinned version {}",
                manifest.version
            ));
        }
    }

    if let Some(parent) = stamp.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&stamp, format!("{expected_stamp}\n"))?;
    Ok(out)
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
    for name in ["nekotui", "nekotuid"] {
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

async fn upstream_check() -> Result<()> {
    for (name, path) in [
        ("sing-box", "upstream/sing-box.toml"),
        ("xray", "upstream/xray.toml"),
    ] {
        let manifest = read_manifest(path)?;
        let api = format!(
            "https://api.github.com/repos/{}/releases/latest",
            manifest.github_repository
        );
        let json: serde_json::Value = reqwest::Client::new()
            .get(api)
            .header(reqwest::header::USER_AGENT, "nekotui-rs-xtask")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        println!(
            "{name}: pinned={} latest={}",
            manifest.version,
            json["tag_name"].as_str().unwrap_or("unknown")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        Manifest, PLATFORM_TARGETS, host_target, platform_for_target,
        select_asset_target_for_macos_major,
    };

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
}

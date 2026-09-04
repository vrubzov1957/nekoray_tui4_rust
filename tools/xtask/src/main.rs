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
            let p = fetch_sing_box(target.as_deref()).await?;
            println!("{}", p.display());
        }
        Command::GeneratePerf { count } => generate_perf(count)?,
        Command::Package { target } => package(target.as_deref()).await?,
        Command::UpstreamCheck => upstream_check().await?,
    }
    Ok(())
}
fn manifest() -> Result<Manifest> {
    let text =
        std::fs::read_to_string("upstream/sing-box.toml").context("read upstream/sing-box.toml")?;
    toml::from_str(&text).context("parse upstream/sing-box.toml")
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
async fn fetch_sing_box(target: Option<&str>) -> Result<PathBuf> {
    let target = target
        .map(str::to_string)
        .unwrap_or(host_target()?.to_string());
    let m = manifest()?;
    let spec = m
        .target
        .get(&target)
        .with_context(|| format!("no sing-box asset for {target}"))?;
    println!(
        "fetching sing-box {} ({}, {})",
        m.version, m.license, m.source_repository
    );
    let bytes = reqwest::Client::new()
        .get(&spec.url)
        .send()
        .await
        .context("download sing-box")?
        .error_for_status()
        .context("sing-box HTTP status")?
        .bytes()
        .await
        .context("read sing-box body")?;
    let actual = hex::encode(Sha256::digest(&bytes));
    let expected = match spec.sha256.as_deref().filter(|v| v.len() == 64) {
        Some(v) => v.to_string(),
        None => release_digest(&m.version, &spec.url).await?,
    };
    if actual != expected {
        return Err(anyhow::anyhow!(
            "sing-box checksum mismatch: expected {expected}, got {actual}"
        ));
    }
    let out = PathBuf::from("target/nekotui-tools/bin").join(if target.contains("windows") {
        "sing-box.exe"
    } else {
        "sing-box"
    });
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent)?;
    }
    extract_member(&bytes, &spec.archive, &spec.member, &out)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))?;
    }
    let version = std::process::Command::new(&out)
        .arg("version")
        .output()
        .context("run downloaded sing-box")?;
    if !version.status.success() {
        return Err(anyhow::anyhow!("downloaded sing-box version check failed"));
    }
    Ok(out)
}
async fn release_digest(version: &str, url: &str) -> Result<String> {
    let asset = url.rsplit('/').next().context("asset name")?;
    let api = format!("https://api.github.com/repos/SagerNet/sing-box/releases/tags/v{version}");
    let release = reqwest::Client::new()
        .get(api)
        .header(reqwest::header::USER_AGENT, "nekotui-rs-xtask")
        .send()
        .await
        .context("query GitHub release metadata")?
        .error_for_status()?
        .json::<GithubRelease>()
        .await?;
    let digest = release
        .assets
        .into_iter()
        .find(|a| a.name == asset)
        .and_then(|a| a.digest)
        .context("release asset has no SHA-256 digest; pin sha256 in manifest")?;
    digest
        .strip_prefix("sha256:")
        .map(str::to_string)
        .context("unexpected GitHub digest format")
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
                    let mut f = File::create(out)?;
                    std::io::copy(&mut entry, &mut f)?;
                    return Ok(());
                }
            }
            Err(anyhow::anyhow!("member {member} not found in archive"))
        }
        "zip" => {
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
            for i in 0..archive.len() {
                let mut f = archive.by_index(i)?;
                if f.name().ends_with(member) {
                    let mut out_file = File::create(out)?;
                    std::io::copy(&mut f, &mut out_file)?;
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
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = File::create(&path)?;
    for i in 0..count {
        let proto = match i % 7 {
            0 => "vless",
            1 => "vmess",
            2 => "shadowsocks",
            3 => "trojan",
            4 => "hysteria2",
            5 => "tuic",
            _ => "socks",
        };
        writeln!(
            f,
            "{}",
            serde_json::json!({"index":i,"protocol":proto,"address":format!("node-{}.example.test",i%1000),"port":10000+(i%50000),"name":format!("Synthetic Node {i:06}"),"latency_ms":if i%5==0{serde_json::Value::Null}else{serde_json::json!(20+i%500)},"traffic_up_total":i*1024,"traffic_down_total":i*4096})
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
    let sing = fetch_sing_box(Some(target)).await?;
    let root = PathBuf::from(format!(
        "dist/nekotui-{}-{target}",
        env!("CARGO_PKG_VERSION")
    ));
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
        let src = PathBuf::from(format!("target/{target}/release/{name}{exe}"));
        let fallback = PathBuf::from(format!("target/release/{name}{exe}"));
        let actual = if src.exists() { src } else { fallback };
        std::fs::copy(&actual, root.join(format!("{name}{exe}")))
            .with_context(|| format!("copy {}", actual.display()))?;
    }
    if target.contains("windows") {
        let target_helper =
            PathBuf::from(format!("target/{target}/release/nekotui-win-helper.exe"));
        let fallback_helper = PathBuf::from("target/release/nekotui-win-helper.exe");
        let helper = if target_helper.exists() {
            target_helper
        } else {
            fallback_helper
        };
        if helper.exists() {
            std::fs::copy(helper, root.join("nekotui-win-helper.exe"))?;
        }
    }
    std::fs::copy(
        sing,
        root.join("bin").join(if target.contains("windows") {
            "sing-box.exe"
        } else {
            "sing-box"
        }),
    )?;
    for name in ["THIRD_PARTY_NOTICES", "README.md", "LICENSE"] {
        if Path::new(name).exists() {
            std::fs::copy(name, root.join(name))?;
        }
    }
    if Path::new("LICENSES").is_dir() {
        copy_tree(Path::new("LICENSES"), &root.join("LICENSES"))?;
    }
    let package_manifest = serde_json::json!({
        "schema": 1,
        "app_version": env!("CARGO_PKG_VERSION"),
        "target": target,
        "sing_box_version": manifest()?.version,
        "distribution": "standalone",
    });
    std::fs::write(
        root.join("manifest.json"),
        serde_json::to_vec_pretty(&package_manifest)?,
    )?;
    println!("package staged at {}", root.display());
    Ok(())
}
fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        if source_path.is_dir() {
            copy_tree(&source_path, &destination_path)?;
        } else if source_path.is_file() {
            std::fs::copy(&source_path, &destination_path)?;
        }
    }
    Ok(())
}

async fn upstream_check() -> Result<()> {
    let m = manifest()?;
    let api = "https://api.github.com/repos/SagerNet/sing-box/releases/latest";
    let v: reqwest::Client = reqwest::Client::new();
    let json: serde_json::Value = v
        .get(api)
        .header(reqwest::header::USER_AGENT, "nekotui-rs-xtask")
        .send()
        .await?
        .json()
        .await?;
    println!(
        "pinned={} latest={}",
        m.version,
        json["tag_name"].as_str().unwrap_or("unknown")
    );
    Ok(())
}

use neko_domain::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxySnapshot {
    pub backend: String,
    pub raw: serde_json::Value,
}

pub trait SystemProxyBackend: Send + Sync {
    fn snapshot(&self) -> Result<ProxySnapshot, PublicError>;
    fn apply_socks(&self, host: IpAddr, port: u16) -> Result<ProxySnapshot, PublicError>;
    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), PublicError>;
}

#[derive(Debug, Default)]
pub struct NativeSystemProxy;
impl SystemProxyBackend for NativeSystemProxy {
    fn snapshot(&self) -> Result<ProxySnapshot, PublicError> {
        native_snapshot()
    }
    fn apply_socks(&self, host: IpAddr, port: u16) -> Result<ProxySnapshot, PublicError> {
        native_apply(host, port)
    }
    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), PublicError> {
        native_restore(snapshot)
    }
}

#[cfg(target_os = "linux")]
fn native_snapshot() -> Result<ProxySnapshot, PublicError> {
    let mode = gsettings_get("org.gnome.system.proxy", "mode")?;
    let host = gsettings_get("org.gnome.system.proxy.socks", "host")?;
    let port = gsettings_get("org.gnome.system.proxy.socks", "port")?;
    Ok(ProxySnapshot {
        backend: "gnome-gsettings".into(),
        raw: serde_json::json!({"mode":mode,"host":host,"port":port}),
    })
}
#[cfg(target_os = "linux")]
fn native_apply(host: IpAddr, port: u16) -> Result<ProxySnapshot, PublicError> {
    let before = native_snapshot()?;
    gsettings_set(
        "org.gnome.system.proxy.socks",
        "host",
        &format!("'{}'", host),
    )?;
    gsettings_set("org.gnome.system.proxy.socks", "port", &port.to_string())?;
    gsettings_set("org.gnome.system.proxy", "mode", "'manual'")?;
    Ok(before)
}
#[cfg(target_os = "linux")]
fn native_restore(snapshot: &ProxySnapshot) -> Result<(), PublicError> {
    if snapshot.backend != "gnome-gsettings" {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "proxy snapshot backend mismatch",
        ));
    }
    let mode = snapshot.raw["mode"].as_str().unwrap_or("'none'");
    let host = snapshot.raw["host"].as_str().unwrap_or("''");
    let port = snapshot.raw["port"].as_str().unwrap_or("0");
    gsettings_set("org.gnome.system.proxy.socks", "host", host)?;
    gsettings_set("org.gnome.system.proxy.socks", "port", port)?;
    gsettings_set("org.gnome.system.proxy", "mode", mode)
}
#[cfg(target_os = "linux")]
fn gsettings_get(schema: &str, key: &str) -> Result<String, PublicError> {
    let out = std::process::Command::new("gsettings")
        .args(["get", schema, key])
        .output()
        .map_err(|_| {
            PublicError::new(
                ErrorCode::UnsupportedEnvironment,
                "GNOME gsettings is unavailable",
            )
        })?;
    if !out.status.success() {
        return Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "GNOME proxy schema is unavailable",
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
#[cfg(target_os = "linux")]
fn gsettings_set(schema: &str, key: &str, value: &str) -> Result<(), PublicError> {
    let status = std::process::Command::new("gsettings")
        .args(["set", schema, key, value])
        .status()
        .map_err(|_| {
            PublicError::new(
                ErrorCode::UnsupportedEnvironment,
                "GNOME gsettings is unavailable",
            )
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "failed to update GNOME system proxy",
        ))
    }
}

#[cfg(target_os = "macos")]
fn native_snapshot() -> Result<ProxySnapshot, PublicError> {
    let services = network_services()?;
    let mut map = serde_json::Map::new();
    for s in services {
        let out = run_networksetup(&["-getsocksfirewallproxy", &s])?;
        map.insert(s, serde_json::Value::String(out));
    }
    Ok(ProxySnapshot {
        backend: "networksetup".into(),
        raw: serde_json::Value::Object(map),
    })
}
#[cfg(target_os = "macos")]
fn native_apply(host: IpAddr, port: u16) -> Result<ProxySnapshot, PublicError> {
    let before = native_snapshot()?;
    for s in network_services()? {
        run_networksetup(&[
            "-setsocksfirewallproxy",
            &s,
            &host.to_string(),
            &port.to_string(),
        ])?;
        run_networksetup(&["-setsocksfirewallproxystate", &s, "on"])?;
    }
    Ok(before)
}
#[cfg(target_os = "macos")]
fn native_restore(snapshot: &ProxySnapshot) -> Result<(), PublicError> {
    if snapshot.backend != "networksetup" {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "proxy snapshot backend mismatch",
        ));
    }
    for s in network_services()? {
        run_networksetup(&["-setsocksfirewallproxystate", &s, "off"])?;
    }
    Ok(())
}
#[cfg(target_os = "macos")]
fn network_services() -> Result<Vec<String>, PublicError> {
    let out = run_networksetup(&["-listallnetworkservices"])?;
    Ok(out
        .lines()
        .skip(1)
        .filter(|v| !v.starts_with('*') && !v.trim().is_empty())
        .map(str::to_string)
        .collect())
}
#[cfg(target_os = "macos")]
fn run_networksetup(args: &[&str]) -> Result<String, PublicError> {
    let out = std::process::Command::new("/usr/sbin/networksetup")
        .args(args)
        .output()
        .map_err(|e| {
            PublicError::new(ErrorCode::IoError, "networksetup failed").detail(e.to_string())
        })?;
    if !out.status.success() {
        return Err(PublicError::new(
            ErrorCode::PermissionDenied,
            "networksetup command failed",
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(windows)]
fn native_snapshot() -> Result<ProxySnapshot, PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "Windows system-proxy adapter requires native validation before enablement",
    ))
}
#[cfg(windows)]
fn native_apply(_host: IpAddr, _port: u16) -> Result<ProxySnapshot, PublicError> {
    native_snapshot()
}
#[cfg(windows)]
fn native_restore(_snapshot: &ProxySnapshot) -> Result<(), PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "Windows system-proxy adapter requires native validation before enablement",
    ))
}

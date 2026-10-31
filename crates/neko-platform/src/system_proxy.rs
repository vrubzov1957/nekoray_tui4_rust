use neko_domain::{ErrorCode, PublicError};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProxySnapshot {
    pub backend: String,
    pub raw: serde_json::Value,
}

pub trait SystemProxyBackend: Send + Sync {
    fn snapshot(&self) -> Result<ProxySnapshot, PublicError>;
    /// Applies the SOCKS endpoint and returns the exact state observed after application.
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
    gsettings_set(
        "org.gnome.system.proxy.socks",
        "host",
        &format!("'{}'", host),
    )?;
    gsettings_set("org.gnome.system.proxy.socks", "port", &port.to_string())?;
    gsettings_set("org.gnome.system.proxy", "mode", "'manual'")?;
    native_snapshot()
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
fn gsettings_path() -> Result<&'static str, PublicError> {
    for path in ["/usr/bin/gsettings", "/bin/gsettings"] {
        if std::path::Path::new(path).is_file() {
            return Ok(path);
        }
    }
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "GNOME gsettings is unavailable; install glib2/gsettings or use SOCKS/TUN mode",
    ))
}

#[cfg(target_os = "linux")]
fn gsettings_get(schema: &str, key: &str) -> Result<String, PublicError> {
    let out = std::process::Command::new(gsettings_path()?)
        .args(["get", schema, key])
        .output()
        .map_err(|error| io_error(&error))?;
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
    // Captured rather than inherited: `gsettings` writes GTK warnings to stderr, and the system-proxy
    // toggle is a keystroke in the TUI.
    let output = crate::process::run_quiet_at(gsettings_path()?, &["set", schema, key, value])
        .map_err(|error| {
            PublicError::new(ErrorCode::IoError, "failed to run gsettings").detail(error.message)
        })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(PublicError::new(
            ErrorCode::UnsupportedEnvironment,
            "failed to update GNOME system proxy",
        )
        .detail(crate::process::stderr_text(&output)))
    }
}

#[cfg(target_os = "macos")]
fn native_snapshot() -> Result<ProxySnapshot, PublicError> {
    let mut map = serde_json::Map::new();
    for service in network_services()? {
        let raw = run_networksetup(&["-getsocksfirewallproxy", &service])?;
        let parsed = parse_networksetup_proxy(&raw);
        map.insert(
            service,
            serde_json::to_value(parsed).unwrap_or(serde_json::Value::Null),
        );
    }
    Ok(ProxySnapshot {
        backend: "networksetup".into(),
        raw: serde_json::Value::Object(map),
    })
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MacProxyState {
    enabled: bool,
    server: String,
    port: u16,
    authenticated: bool,
    username: Option<String>,
}

#[cfg(target_os = "macos")]
fn parse_networksetup_proxy(raw: &str) -> MacProxyState {
    let mut state = MacProxyState {
        enabled: false,
        server: String::new(),
        port: 0,
        authenticated: false,
        username: None,
    };
    for line in raw.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "enabled" => {
                state.enabled =
                    value.eq_ignore_ascii_case("yes") || value.eq_ignore_ascii_case("true");
            }
            "server" => value.clone_into(&mut state.server),
            "port" => state.port = value.parse().unwrap_or(0),
            "authenticated proxy enabled" => {
                state.authenticated =
                    value.eq_ignore_ascii_case("1") || value.eq_ignore_ascii_case("yes");
            }
            "username" if !value.is_empty() => {
                state.username = Some(value.to_owned());
            }
            _ => {}
        }
    }
    state
}

#[cfg(target_os = "macos")]
fn native_apply(host: IpAddr, port: u16) -> Result<ProxySnapshot, PublicError> {
    let before = native_snapshot()?;
    ensure_macos_snapshot_restorable(&before)?;
    let mut commands = Vec::<Vec<String>>::new();
    for service in network_services()? {
        commands.push(vec![
            "-setsocksfirewallproxy".into(),
            service.clone(),
            host.to_string(),
            port.to_string(),
        ]);
        commands.push(vec![
            "-setsocksfirewallproxystate".into(),
            service,
            "on".into(),
        ]);
    }
    run_networksetup_privileged(&commands)?;
    native_snapshot()
}

#[cfg(target_os = "macos")]
fn native_restore(snapshot: &ProxySnapshot) -> Result<(), PublicError> {
    if snapshot.backend != "networksetup" {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "proxy snapshot backend mismatch",
        ));
    }
    ensure_macos_snapshot_restorable(snapshot)?;
    let Some(map) = snapshot.raw.as_object() else {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "invalid networksetup snapshot",
        ));
    };
    let mut commands = Vec::<Vec<String>>::new();
    for (service, value) in map {
        let state: MacProxyState = serde_json::from_value(value.clone()).map_err(|e| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "invalid networksetup service snapshot",
            )
            .detail(e.to_string())
        })?;
        if !state.server.is_empty() && state.port != 0 {
            commands.push(vec![
                "-setsocksfirewallproxy".into(),
                service.clone(),
                state.server,
                state.port.to_string(),
            ]);
        }
        commands.push(vec![
            "-setsocksfirewallproxystate".into(),
            service.clone(),
            if state.enabled { "on" } else { "off" }.to_owned(),
        ]);
    }
    run_networksetup_privileged(&commands)
}

#[cfg(target_os = "macos")]
fn ensure_macos_snapshot_restorable(snapshot: &ProxySnapshot) -> Result<(), PublicError> {
    if snapshot.backend != "networksetup" {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "proxy snapshot backend mismatch",
        ));
    }
    let Some(map) = snapshot.raw.as_object() else {
        return Err(PublicError::new(
            ErrorCode::InvalidArgument,
            "invalid networksetup snapshot",
        ));
    };
    for value in map.values() {
        let state: MacProxyState = serde_json::from_value(value.clone()).map_err(|e| {
            PublicError::new(
                ErrorCode::InvalidArgument,
                "invalid networksetup service snapshot",
            )
            .detail(e.to_string())
        })?;
        if state.authenticated {
            return Err(PublicError::new(
                ErrorCode::UnsupportedEnvironment,
                "macOS has an authenticated SOCKS proxy configured; its password cannot be read, so exact rollback cannot be guaranteed",
            ));
        }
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
        .map_err(|error| io_error(&error))?;
    if !out.status.success() {
        return Err(
            PublicError::new(ErrorCode::PermissionDenied, "networksetup command failed")
                .detail(String::from_utf8_lossy(&out.stderr).trim().to_owned()),
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(target_os = "macos")]
fn run_networksetup_privileged(commands: &[Vec<String>]) -> Result<(), PublicError> {
    if commands.is_empty() {
        return Ok(());
    }
    let mut script = String::from("set -e\n");
    for args in commands {
        script.push_str("/usr/sbin/networksetup");
        for arg in args {
            script.push(' ');
            script.push_str(&shell_quote(arg));
        }
        script.push('\n');
    }
    let out = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "do shell script (item 1 of argv) with administrator privileges",
            "-e",
            "end run",
            "--",
        ])
        .arg(script)
        .output()
        .map_err(|error| io_error(&error))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(PublicError::new(
            ErrorCode::PermissionDenied,
            "administrator authorization for macOS system proxy was denied or failed",
        )
        .detail(String::from_utf8_lossy(&out.stderr).trim().to_owned()))
    }
}

#[cfg(target_os = "macos")]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(windows)]
fn native_snapshot() -> Result<ProxySnapshot, PublicError> {
    Err(PublicError::new(
        ErrorCode::UnsupportedEnvironment,
        "Windows native system-proxy adapter is compiled only after Win32 native validation",
    ))
}
#[cfg(windows)]
fn native_apply(_host: IpAddr, _port: u16) -> Result<ProxySnapshot, PublicError> {
    native_snapshot()
}
#[cfg(windows)]
fn native_restore(_snapshot: &ProxySnapshot) -> Result<(), PublicError> {
    native_snapshot().map(|_| ())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn io_error(err: &std::io::Error) -> PublicError {
    PublicError::new(ErrorCode::IoError, "system proxy OS command failed").detail(err.to_string())
}

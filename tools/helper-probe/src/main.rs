//! A throwaway harness that drives the Windows TUN helper's handshake **without UAC**.
//!
//! It reproduces exactly what `neko_runtime::tun_helper::HelperSession::start` does — create the
//! named pipe, write the token file — except it launches the helper with an ordinary
//! `std::process::Command` instead of through `ShellExecuteW(runas)`. That removes the one variable
//! the running product cannot easily observe, and answers the question the diagnostics were added to
//! ask: does the protocol work at all, or is the elevation layer the thing that fails?
//!
//! Run it and watch both the stdout here and `<config>.helper.log` beside the config.
//!
//! `PROBE_MODE=window` runs a different check: it makes this harness **console-less** (the same state
//! the release helper is in) and spawns a console child with and without `CREATE_NO_WINDOW`, so the
//! console-window behaviour can be observed directly. See [`check_console_window`].

// Console-less on purpose in release: the window check is only meaningful when this process has no
// console to hand down, which is the state the real helper is in. Debug keeps the console so the
// handshake mode stays readable.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `PROBE_MODE=window` runs the focused console-window check instead of the handshake; it needs no
    // pipe and no token, only a console binary to spawn (the bundled sing-box by default).
    if std::env::var("PROBE_MODE").as_deref() == Ok("window") {
        return check_console_window();
    }

    let runtime = PathBuf::from(
        std::env::var("LOCALAPPDATA").expect("LOCALAPPDATA"),
    )
    .join("NekoTUI")
    .join("runtime");
    let config = runtime.join("tun").join("tun-99.json");
    let token_path = neko_platform::token_path_for(&config);
    let token = std::fs::read_to_string(&token_path)?.trim().to_owned();
    // The helper to exercise: the shipped bundle by default (so `bin/sing-box.exe` is its sibling),
    // overridable with `PROBE_HELPER` for a `target/release` binary when that is what is being tested.
    let helper = std::env::var_os("PROBE_HELPER").map_or_else(
        || {
            PathBuf::from(r"D:\Xeon\dev\nekoray_tui4_rust\target\release\nekotui-win-helper.exe")
        },
        PathBuf::from,
    );

    eprintln!("config      = {}", config.display());
    eprintln!("token       = {token}");
    eprintln!("helper      = {}", helper.display());

    let name = neko_platform::tun_helper_ipc::pipe_name(&neko_platform::tun_helper_ipc::random_pipe_suffix());
    eprintln!("pipe        = {name}");

    let mut pipe = tokio::net::windows::named_pipe::ServerOptions::new()
        .first_pipe_instance(true)
        .create(&name)?;
    eprintln!("pipe created; launching the helper UNELEVATED");

    let mut child = std::process::Command::new(&helper)
        .arg("--config")
        .arg(&config)
        .arg("--pipe")
        .arg(&name)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    eprintln!("helper pid  = {}", child.id());

    // Watch the child's own output on threads so a failure inside it is visible here.
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = out.read_to_string(&mut buf);
            if !buf.is_empty() {
                eprintln!("[helper stdout] {buf}");
            }
        });
    }
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = err.read_to_string(&mut buf);
            if !buf.is_empty() {
                eprintln!("[helper stderr] {buf}");
            }
        });
    }

    // 1. Connect.
    match tokio::time::timeout(Duration::from_secs(10), pipe.connect()).await {
        Err(_) => {
            eprintln!("FAIL: the helper never connected to the pipe (10s)");
            let _ = child.kill();
            return Ok(());
        }
        Ok(Err(error)) => {
            eprintln!("FAIL: connect error: {error}");
            return Ok(());
        }
        Ok(Ok(())) => eprintln!("OK: helper connected"),
    }

    // 2. Send Hello, read Accepted.
    let hello = neko_platform::TunHelperMessage::Hello { token: token.clone() };
    write_frame(&mut pipe, &hello).await?;
    eprintln!("-> hello sent");
    match read_frame(&mut pipe).await {
        Some(neko_platform::TunHelperMessage::Accepted { token: got }) => {
            eprintln!("<- accepted (token matches: {})", got == token);
        }
        other => {
            eprintln!("FAIL: expected Accepted, got {other:?}");
            let _ = child.kill();
            return Ok(());
        }
    }

    // 3. Wait for Ready.
    match tokio::time::timeout(Duration::from_secs(30), read_frame(&mut pipe)).await {
        Ok(Some(neko_platform::TunHelperMessage::Ready { pid, start_id })) => {
            eprintln!("<- READY: sing-box pid={pid} start_id={start_id}");
        }
        Ok(Some(neko_platform::TunHelperMessage::Error { phase, message })) => {
            eprintln!("FAIL: helper error in phase {phase}: {message}");
        }
        Ok(other) => eprintln!("FAIL: expected Ready, got {other:?}"),
        Err(_) => eprintln!("FAIL: no Ready within 30s"),
    }

    // 4. Ask it to stop, and wait for Stopped.
    write_frame(&mut pipe, &neko_platform::TunHelperMessage::Stop).await?;
    eprintln!("-> stop sent");
    match tokio::time::timeout(Duration::from_secs(5), read_frame(&mut pipe)).await {
        Ok(Some(neko_platform::TunHelperMessage::Stopped { code })) => {
            eprintln!("<- stopped ({code:?})");
        }
        Ok(other) => eprintln!("note: expected Stopped, got {other:?}"),
        Err(_) => eprintln!("note: no Stopped within 5s"),
    }

    let log = config.with_extension("helper.log");
    eprintln!("--- sing-box log at {} ---", log.display());
    match std::fs::read_to_string(&log) {
        Ok(text) => eprintln!("{text}"),
        Err(error) => eprintln!("(could not read it: {error})"),
    }
    let status = child.wait();
    eprintln!("helper exited: {status:?}");
    Ok(())
}

async fn write_frame(
    pipe: &mut tokio::net::windows::named_pipe::NamedPipeServer,
    message: &neko_platform::TunHelperMessage,
) -> Result<(), Box<dyn std::error::Error>> {
    use tokio::io::AsyncWriteExt;
    let frame = message.encode()?;
    let mut bytes = u32::try_from(frame.len())?.to_le_bytes().to_vec();
    bytes.extend_from_slice(&frame);
    pipe.write_all(&bytes).await?;
    pipe.flush().await?;
    Ok(())
}

async fn read_frame(
    pipe: &mut tokio::net::windows::named_pipe::NamedPipeServer,
) -> Option<neko_platform::TunHelperMessage> {
    use tokio::io::AsyncReadExt;
    let mut length = [0u8; 4];
    pipe.read_exact(&mut length).await.ok()?;
    let len = u32::from_le_bytes(length) as usize;
    let mut frame = vec![0u8; len];
    pipe.read_exact(&mut frame).await.ok()?;
    neko_platform::tun_helper_ipc::decode(&frame).ok()
}

/// Prove the `CREATE_NO_WINDOW` flag suppresses the child's console window.
///
/// Spawns the same console binary twice — once bare, once with the flag — from a context that has no
/// console of its own to hand down (this harness is `windows_subsystem = "console"`, but the check is
/// about the **flag**, so the interesting observation is that the childs' window state differs). The
/// child is `sing-box.exe run -c <config>`, which without the flag would allocate its own console and
/// with it would not; `cmd /c timeout` is the fallback when no config is available.
///
/// The window is observed through Win32 from a safe wrapper: this workspace forbids `unsafe`, so the
/// count is read by shelling out to PowerShell rather than calling `EnumWindows` here. That is fine for
/// a diagnostic harness and keeps it truthful about what it can and cannot do.
fn check_console_window() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // A console-less process cannot write to a terminal, so the observations go to a file beside the
    // harness. The caller prints that file after the run.
    let report_path = std::env::temp_dir().join("helper-probe-window.txt");
    let mut report = String::new();

    // A console child that lives long enough to be observed. The default is the bundled sing-box — the
    // real console binary, launched the way the helper launches it (stdout and stderr to a file, stdin
    // null) — so the check measures the product's actual case rather than a `cmd` substitute.
    let child = std::env::var_os("PROBE_CHILD").map_or_else(
        || PathBuf::from(r"D:\Xeon\dev\nekoray_tui4_rust\dist\windows-amd64\bin\sing-box.exe"),
        PathBuf::from,
    );
    // A config the real sing-box will accept; falls back to `cmd /c ping` when it is absent so the check
    // still runs on a machine without the bundle.
    let config = PathBuf::from(r"C:\Users\User\AppData\Local\NekoTUI\runtime\tun\tun-probe.json");
    let using_sing_box = child.to_string_lossy().contains("sing-box") && config.is_file();

    for with_flag in [false, true] {
        let mut command = std::process::Command::new(&child);
        if using_sing_box {
            command.arg("run").arg("-c").arg(&config);
        } else {
            // `ping` keeps a console child alive without depending on `timeout.exe` (a `cmd` builtin).
            command.args(["/c", "ping", "-n", "4", "127.0.0.1"]);
        }
        let log = std::fs::File::create(std::env::temp_dir().join("helper-probe-child.log"))?;
        let log_err = log.try_clone()?;
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::from(log))
            .stderr(std::process::Stdio::from(log_err));
        if with_flag {
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut spawned = command.spawn()?;
        let pid = spawned.id();
        std::thread::sleep(Duration::from_millis(1500));

        // Ask the OS whether this pid owns any console window. `MainWindowHandle` is unreliable for a
        // console child (the console window is not always treated as the "main" window), so the check
        // enumerates the process's windows through the console class name that every console window
        // has. All Win32 access is inside PowerShell — this workspace forbids `unsafe`, so the harness
        // does not P/Invoke directly.
        let script = format!(
            r#"
$sig = @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public class W {{
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr p);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  delegate bool EnumProc(IntPtr h, IntPtr p);
  public static int Count(uint target) {{
    int n = 0;
    EnumWindows((h, p) => {{
      uint pid; GetWindowThreadProcessId(h, out pid);
      if (pid == target) {{
        var sb = new StringBuilder(256); GetClassName(h, sb, 256);
        string cls = sb.ToString();
        if (cls.IndexOf("ConsoleWindowClass", StringComparison.OrdinalIgnoreCase) >= 0) {{ n++; }}
      }}
      return true;
    }}, IntPtr.Zero);
    return n;
  }}
}}
'@
Add-Type -TypeDefinition $sig -ErrorAction SilentlyContinue
Write-Output ("console_windows=" + [W]::Count({pid}))
"#
        );
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let label = if with_flag { "CREATE_NO_WINDOW" } else { "bare spawn" };
        report.push_str(&format!("{label:>18}: {text}\n"));

        let _ = spawned.kill();
        let _ = spawned.wait();
    }

    std::fs::write(&report_path, &report)?;
    // A console-less process's stderr is not attached to anything useful, so the file is the channel;
    // the `ExitProcess`-level message is best-effort.
    eprintln!("{report}");
    Ok(())
}

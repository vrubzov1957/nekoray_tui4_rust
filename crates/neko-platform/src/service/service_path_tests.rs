// Tests extracted from `crates/neko-platform/src/service.rs` (lines 945-1215) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "nekotui-service-path-{}-{stamp}",
        std::process::id()
    ))
}

#[test]
fn explicit_daemon_launcher_wins_over_binary_sibling() {
    let root = temp_dir();
    std::fs::create_dir_all(&root).unwrap();
    let current = root.join(if cfg!(windows) {
        "nekotui.exe"
    } else {
        "nekotui"
    });
    let sibling = root.join(if cfg!(windows) {
        "nekotuid.exe"
    } else {
        "nekotuid"
    });
    let launcher = root.join(if cfg!(windows) {
        "stable-daemon.cmd"
    } else {
        "stable-daemon"
    });
    std::fs::write(&current, b"ui").unwrap();
    std::fs::write(&sibling, b"daemon").unwrap();
    std::fs::write(&launcher, b"launcher").unwrap();

    let resolved = resolve_daemon_exe(&current, Some(launcher.as_os_str())).unwrap();
    assert_eq!(resolved, launcher);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn sibling_daemon_is_fallback_when_no_launcher_is_configured() {
    let root = temp_dir();
    std::fs::create_dir_all(&root).unwrap();
    let current = root.join(if cfg!(windows) {
        "nekotui.exe"
    } else {
        "nekotui"
    });
    let sibling = root.join(if cfg!(windows) {
        "nekotuid.exe"
    } else {
        "nekotuid"
    });
    std::fs::write(&current, b"ui").unwrap();
    std::fs::write(&sibling, b"daemon").unwrap();

    let resolved = resolve_daemon_exe(&current, None).unwrap();
    assert_eq!(resolved, sibling);
    let _ = std::fs::remove_dir_all(root);
}

/// The plist is the registration, so the two things a reader depends on are that its label is the
/// one every `launchctl` subcommand addresses and that it says "start at login".
///
/// That second half is why the engine switch can disarm autostart by **removing the file**: there
/// is no `RunAtLoad` value that means "registered but never started", because a `LaunchAgent` is
/// loaded at every login either way and a loaded job is what the status probe reports as running.
#[cfg(target_os = "macos")]
#[test]
fn the_plist_names_the_job_every_other_function_addresses() {
    let body = mac_plist_body(Path::new("/Applications/NekoTUI/nekotuid"));
    assert!(
        body.contains(&format!("<key>Label</key><string>{MAC_LABEL}</string>")),
        "{body}"
    );
    assert!(
        body.contains("<string>/Applications/NekoTUI/nekotuid</string>"),
        "the daemon the user gets at login is the one that was installed: {body}"
    );
    assert!(body.contains("<string>run</string>"), "{body}");
    assert!(body.contains("<key>RunAtLoad</key><true/>"), "{body}");
    // The target `status`, `start` and `stop` aim at carries the same label, so a job written by
    // one and addressed by another cannot drift apart.
    assert!(
        mac_job_target(501).ends_with(MAC_LABEL),
        "{}",
        mac_job_target(501)
    );
    assert_eq!(mac_job_target(501), "gui/501/app.nekotui.nekotuid");
}

/// The label is escaped like any other XML text: a path with `&` in it must not produce a plist
/// that `launchd` refuses to parse, which would read as "the service would not install".
#[cfg(target_os = "macos")]
#[test]
fn a_daemon_path_is_escaped_into_the_plist() {
    let body = mac_plist_body(Path::new("/a & b/nekotuid"));
    assert!(
        body.contains("<string>/a &amp; b/nekotuid</string>"),
        "{body}"
    );
    assert!(!body.contains("/a & b/nekotuid"), "{body}");
}

/// A standard user may create a task whose logon trigger names that user; the keyword form
/// (`/SC ONLOGON`) is the one Task Scheduler gates behind an administrator. The XML is the
/// registration, so its scope, its token and its action are what the install must get right.
///
/// The action is the **windowless** daemon. A console-subsystem action is given a console
/// window by the interactive session, and closing that window killed the backend — the reported
/// defect this iteration exists for (`ADR-0162`).
#[test]
fn the_windows_task_is_scoped_to_one_user_and_one_limited_token() {
    let xml = windows_task_xml(
        "WORKGROUP\\alice",
        Path::new(r"C:\Program Files\NekoTUI\nekotuid-background.exe"),
    );
    assert!(xml.contains("<LogonTrigger>"), "{xml}");
    assert!(
        xml.contains("<UserId>WORKGROUP\\alice</UserId>"),
        "the trigger and the principal must name the same user: {xml}"
    );
    assert!(
        xml.contains("<LogonType>InteractiveToken</LogonType>"),
        "{xml}"
    );
    assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"), "{xml}");
    assert!(
        xml.contains("<Command>C:\\Program Files\\NekoTUI\\nekotuid-background.exe</Command>"),
        "the installed daemon, not a shell around it: {xml}"
    );
    assert!(xml.contains("<Arguments>run</Arguments>"), "{xml}");
    assert!(
        xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"),
        "{xml}"
    );
    assert!(
        xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"),
        "{xml}"
    );
    assert!(
        !xml.contains("ONLOGON"),
        "the keyword form is exactly what needs elevation: {xml}"
    );
    assert_eq!(BACKGROUND_DAEMON_EXE, "nekotuid-background.exe");
}

/// A path or account name containing `&` must still produce a parseable task document; otherwise
/// the install failure would move from "access denied" to "the task XML is invalid".
#[test]
fn the_windows_task_escapes_the_user_and_the_daemon_path() {
    let xml = windows_task_xml(
        r"DOMAIN\a&b",
        Path::new(r"C:\Tools & More\nekotuid-background.exe"),
    );
    assert!(xml.contains(r"<UserId>DOMAIN\a&amp;b</UserId>"), "{xml}");
    assert!(
        xml.contains(r"<Command>C:\Tools &amp; More\nekotuid-background.exe</Command>"),
        "{xml}"
    );
    assert!(!xml.contains("a&b"), "{xml}");
    assert!(!xml.contains("Tools & More"), "{xml}");
}

/// The restart policy is bounded, and it sits where the schema puts it.
///
/// `RestartOnFailure` precedes `MultipleInstancesPolicy` in the Task Scheduler sequence; a
/// document with its settings out of order is rejected by `schtasks /Create` rather than
/// ignored, so the order is asserted instead of assumed. Three attempts around a daemon that no
/// longer owns a window cannot reproduce the original symptom, and a `/End` from `service stop`
/// is not a failure, so it does not restart.
#[test]
fn the_windows_task_restarts_a_crashed_daemon_a_bounded_number_of_times() {
    let xml = windows_task_xml(
        "HOST\\alice",
        Path::new(r"C:\NekoTUI\nekotuid-background.exe"),
    );
    assert!(xml.contains("<RestartOnFailure>"), "{xml}");
    assert!(xml.contains("<Interval>PT1M</Interval>"), "{xml}");
    assert!(xml.contains("<Count>3</Count>"), "{xml}");
    let restart = xml.find("<RestartOnFailure>").expect("asserted above");
    let instances = xml
        .find("<MultipleInstancesPolicy>")
        .expect("the policy is part of the document");
    assert!(
        restart < instances,
        "the schema order is RestartOnFailure then MultipleInstancesPolicy: {xml}"
    );
}

/// The registered command is read back out of the document, which is what makes a task written
/// by an older build — pointing at the console daemon — visible instead of silently starting a
/// closable window at the next logon.
#[test]
fn the_registered_command_is_read_back_out_of_the_task_document() {
    let xml = windows_task_xml(
        "HOST\\alice",
        Path::new(r"C:\Tools & More\nekotuid-background.exe"),
    );
    assert_eq!(
        windows_task_command(&xml).as_deref(),
        Some(r"C:\Tools & More\nekotuid-background.exe"),
        "the escape table has to round-trip, or the comparison reports a false mismatch"
    );
    assert_eq!(windows_task_command("<Task/>"), None);
}

/// A registration written by an older build names the console binary; the comparison that
/// notices must not be fooled by the case of a Windows path.
#[test]
fn a_registration_is_compared_case_insensitively() {
    let expected = Path::new(r"C:\NekoTUI\nekotuid-background.exe");
    assert!(same_program(
        r"C:\NekoTUI\nekotuid-background.exe",
        expected
    ));
    assert!(same_program(
        r"c:\nekotui\NEKOTUID-BACKGROUND.EXE",
        expected
    ));
    assert!(!same_program(r"C:\NekoTUI\nekotuid.exe", expected));
}

/// Enabling and disabling are `/Change` operations. The first version of this code used
/// `/Enable` / `/Disable` as top-level verbs; Task Scheduler rejects those, and `perform(Install)`
/// then uninstalled the task it had just created, which looked like a second install failure.
#[test]
fn the_windows_autostart_uses_the_change_verb() {
    assert_eq!(
        windows_autostart_args(true),
        ["/Change", "/TN", WINDOWS_TASK, "/ENABLE"]
    );
    assert_eq!(
        windows_autostart_args(false),
        ["/Change", "/TN", WINDOWS_TASK, "/DISABLE"]
    );
}

/// `<Enabled>` is optional and defaults to true. A live `schtasks /Query /XML` for an enabled
/// task omits it, so "contains `<Enabled>true</Enabled>`" is not the question to ask.
#[test]
fn a_windows_task_without_an_enabled_element_reads_as_enabled() {
    assert!(windows_task_xml_enabled("<Task><Settings/></Task>"));
    assert!(windows_task_xml_enabled(
        "<Settings><Enabled>true</Enabled></Settings>"
    ));
    assert!(!windows_task_xml_enabled(
        "<Settings><Enabled>false</Enabled></Settings>"
    ));
}

/// `schtasks` requires a UTF-16 task document. The BOM is part of that contract, not an
/// implementation detail: a UTF-8 file with a UTF-16 declaration is rejected before the trigger
/// is ever examined.
#[test]
fn the_windows_task_file_is_utf16_with_a_bom() {
    let bytes = utf16_with_bom("<Task/>");
    assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
    assert_eq!(
        bytes.len(),
        2 + "<Task/>".encode_utf16().count() * 2,
        "one UTF-16 code unit per character, plus the BOM"
    );
    assert_eq!(&bytes[2..6], &[b'<', 0, b'T', 0]);
}

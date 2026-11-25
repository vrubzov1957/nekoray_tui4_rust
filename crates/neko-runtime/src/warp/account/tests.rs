// Tests extracted from `crates/neko-runtime/src/warp/account.rs` (lines 219-419) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;
use neko_domain::SecretString;
use std::path::PathBuf;

fn sample() -> MasqueAccount {
    MasqueAccount {
        private_key: SecretString::new("c2VjMS1kZXItaWFsLWJ5dGVz"),
        device_id: "8f3d0b12-0000-4000-8000-000000000001".to_owned(),
        access_token: SecretString::new("dG9rZW4tdmFsdWUtdGhhdC1pcy1zZWNyZXQ"),
        endpoint_pub_key: "-----BEGIN PUBLIC KEY-----\nMIIBIjANBg...\n-----END PUBLIC KEY-----\n"
            .to_owned(),
        endpoint_v4: "162.159.192.1".to_owned(),
        endpoint_v6: String::new(),
        endpoint_h2_v4: DEFAULT_ENDPOINT_H2_V4.to_owned(),
        endpoint_h2_v6: DEFAULT_ENDPOINT_H2_V6.to_owned(),
        ipv4: "172.16.0.2".to_owned(),
        ipv6: "2606:4700:110:8a1b:c0f8:1c2d:3e4f:5a6b".to_owned(),
        created_at_ms: 1_700_000_000_000,
    }
}

/// A temporary directory that removes itself, so the mode assertions below test the file and not
/// somebody's umask.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nekotui-warp-account-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch directory");
    dir
}

#[test]
fn the_file_is_written_with_the_measured_field_names_and_nothing_else() {
    // A field this product invents is a field the engine's decoder has to survive, and one it
    // recognises as a secret is a secret in a file we did not mean to write. So the JSON keys are
    // asserted exactly rather than spot-checked.
    let json = serde_json::to_value(sample()).expect("serialize");
    let mut keys: Vec<&str> = json
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "access_token",
            "created_at_ms",
            "endpoint_h2_v4",
            "endpoint_h2_v6",
            "endpoint_pub_key",
            "endpoint_v4",
            "endpoint_v6",
            "id",
            "ipv4",
            "ipv6",
            "private_key",
        ]
    );
    // The names the measured wire format spells, and the two it must NOT find.
    assert!(json.get("id").is_some());
    assert!(
        json.get("token").is_none(),
        "the device token field is `access_token`"
    );
    assert!(
        json.get("license").is_none(),
        "upstream persists no licence (`ADR-0078`)"
    );
}

#[test]
fn a_written_account_reads_back_identically() {
    let dir = scratch("round-trip");
    let store = AccountStore::new(dir.join("warp").join("account.json"));
    let account = sample();
    store.store(&account).expect("store");
    assert_eq!(store.load().expect("load"), account);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_account_file_is_owner_only_on_unix() {
    let dir = scratch("mode");
    let path = dir.join("warp").join("account.json");
    let store = AccountStore::new(&path);
    store.store(&sample()).expect("store");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "the file holds a device token");
        let dir_mode = std::fs::metadata(path.parent().expect("parent"))
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "the directory is owner-only too");
    }
    #[cfg(not(unix))]
    {
        // Windows expresses none of this; handbook §13.4 requires `doctor` to say so out loud
        // rather than claim `0600`. The assertion here is that the file was still written.
        assert!(path.is_file());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_re_store_leaves_no_temporary_file_behind() {
    let dir = scratch("atomic");
    let path = dir.join("warp").join("account.json");
    let store = AccountStore::new(&path);
    store.store(&sample()).expect("store");
    store.store(&sample()).expect("store again");
    let leftovers: Vec<String> = std::fs::read_dir(path.parent().expect("parent"))
        .expect("read dir")
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "account.json")
        .collect();
    assert!(
        leftovers.is_empty(),
        "the temporary file outlived the rename: {leftovers:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_corrupt_file_is_reported_and_left_alone() {
    let dir = scratch("corrupt");
    let path = dir.join("warp").join("account.json");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(&path, b"{ this is not json").expect("write");
    let store = AccountStore::new(&path);

    let error = store.load().expect_err("a corrupt file must not load");
    assert_eq!(error.code, ErrorCode::ParseFailed);
    assert!(
        std::fs::read_to_string(&path)
            .expect("read back")
            .contains("not json"),
        "the only copy of a real registration must survive a failed read"
    );

    // A file that parses but describes nothing is equally unusable, and is named field by field.
    std::fs::write(&path, br#"{"id":"","access_token":"","private_key":""}"#).expect("write");
    let error = store.load().expect_err("an empty account must not load");
    assert_eq!(error.code, ErrorCode::ParseFailed);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_missing_file_is_not_registered_rather_than_broken() {
    let dir = scratch("missing");
    let store = AccountStore::new(dir.join("warp").join("account.json"));
    assert!(!store.exists());
    let error = store.load().expect_err("nothing to load");
    assert_eq!(error.code, ErrorCode::NotFound);
    assert!(
        !store.remove().expect("remove"),
        "there was nothing to remove"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_http2_endpoint_default_is_the_clients_own_value() {
    // Asserted as a literal so a change here is a deliberate one: this string is written into a
    // file the fold reads back, and a wrong address is a tunnel that connects to nothing without
    // saying so.
    assert_eq!(DEFAULT_ENDPOINT_H2_V4, "162.159.198.2");
    assert_eq!(DEFAULT_ENDPOINT_H2_V6, "");
    assert!(
        DEFAULT_ENDPOINT_H2_V4.parse::<std::net::IpAddr>().is_ok(),
        "the fallback endpoint must be an address"
    );
}

#[test]
fn base64_round_trips_and_names_its_own_failure() {
    let encoded = base64_encode(b"\x00\x01\x02hello");
    assert_eq!(encoded, "AAECaGVsbG8=");
    assert_eq!(
        base64_decode(&encoded).expect("decode"),
        b"\x00\x01\x02hello"
    );
    let error = base64_decode("not base64 at all!!").expect_err("garbage");
    assert_eq!(error.code, ErrorCode::ParseFailed);
}

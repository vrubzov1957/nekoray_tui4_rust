// Tests extracted from `crates/neko-platform/src/config.rs` (lines 565-1105) without changes.
// `use super::...` in this file still names the same parent module as before.

use super::*;

fn scratch_paths(label: &str) -> (AppPaths, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("nekotui-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = AppPaths {
        config_dir: root.join("config"),
        data_dir: root.join("data"),
        state_dir: root.join("state"),
        runtime_dir: root.join("runtime"),
        log_dir: root.join("logs"),
    };
    (paths, root)
}

/// A long-running process re-reads the settings during an explicit JSON export, which is the
/// only reason `store` can be reached after the configuration directory disappeared. It must
/// re-create the directory instead of failing with `ENOENT`.
#[test]
fn store_recreates_a_missing_configuration_directory() {
    let (paths, root) = scratch_paths("config-store-missing-dir");
    assert!(!paths.config_dir.exists());

    AppConfig::default()
        .store(&paths)
        .expect("store must create its own configuration directory");

    assert!(paths.config_file().exists());
    let restored =
        AppConfig::load_or_create(&paths).expect("the freshly stored config must load again");
    assert_eq!(restored, AppConfig::default());
    let _ = std::fs::remove_dir_all(&root);
}

/// The MASQUE SNI has one persistent home (the configuration file) and one per-run override
/// (the environment), and the two are separable so the resolver can name which level won.
///
/// This is the platform half of `ADR-0203`: a daemon reads `config-v1.json` at its own start, so
/// the file is the only setting that survives a TUI restart; the environment is recorded apart
/// and never written back.
#[test]
fn the_masque_sni_loads_from_the_file_and_the_environment_is_a_separate_level() {
    let (paths, root) = scratch_paths("config-masque-sni");
    let stored = AppConfig {
        warp_masque_sni: Some("yandex.ru".to_owned()),
        warp_masque_sni_candidates: vec!["ozon.ru".to_owned()],
        ..AppConfig::default()
    };
    stored.store(&paths).expect("store the configured name");

    let loaded = AppConfig::load_or_create(&paths).expect("the file loads");
    assert_eq!(loaded.warp_masque_sni.as_deref(), Some("yandex.ru"));
    assert_eq!(loaded.warp_masque_sni_candidates, ["ozon.ru"]);
    assert_eq!(
        loaded.warp_masque_sni_env, None,
        "the file does not invent an environment level"
    );

    let overridden = loaded
        .with_masque_sni_override(Some("  ozon.ru  ".to_owned()))
        .expect("the override never refuses");
    assert_eq!(overridden.warp_masque_sni_env.as_deref(), Some("ozon.ru"));
    assert_eq!(
        overridden.warp_masque_sni.as_deref(),
        Some("yandex.ru"),
        "the override is recorded aside; the file is not rewritten"
    );
    assert_eq!(
        overridden
            .with_masque_sni_override(Some("   ".to_owned()))
            .expect("blank is not a name")
            .warp_masque_sni_env,
        None,
        "a blank variable means 'not set', not an empty name"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The upgrade path from a build that still carried the second WARP engine (`ADR-0207`).
///
/// `0.1.74` and `0.1.75` could write `usque_path` and `warp_masque_engine`. Both keys are gone
/// from the struct, and the loader deliberately does not deny unknown fields: refusing to start
/// over a setting that described a removed rollback would trade a wrong preference for a product
/// that does not open. The rest of the file must still load, and the two keys must be the **only**
/// thing that changed — a forgotten field would silently reset a port or a mode.
///
/// The second half is the type-level removal: `AppConfig` no longer serializes either key, so a
/// build that writes the file cannot reintroduce a setting nothing reads.
#[test]
fn a_configuration_from_the_release_with_the_second_engine_loads() {
    let (paths, root) = scratch_paths("config-second-engine");
    AppConfig {
        socks_port: 3055,
        effects: EffectsMode::Off,
        warp_masque_sni: Some("yandex.ru".to_owned()),
        ..AppConfig::default()
    }
    .store(&paths)
    .expect("store a configuration written by the previous release");
    let mut raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(paths.config_file()).expect("read back"))
            .expect("valid JSON");
    raw["usque_path"] = serde_json::json!("/opt/nekotui/bin/usque");
    raw["warp_masque_engine"] = serde_json::json!("usque");
    std::fs::write(
        paths.config_file(),
        serde_json::to_vec_pretty(&raw).expect("encode"),
    )
    .expect("write the two removed keys");

    let loaded = AppConfig::load_or_create(&paths).expect("a file from 0.1.75 must load");
    assert_eq!(
        loaded.socks_port, 3055,
        "the removed keys cost nothing else"
    );
    assert_eq!(loaded.effects, EffectsMode::Off);
    assert_eq!(loaded.warp_masque_sni.as_deref(), Some("yandex.ru"));

    let written = serde_json::to_value(AppConfig::default()).expect("serialize");
    assert!(
        written.get("usque_path").is_none() && written.get("warp_masque_engine").is_none(),
        "the removed settings must not be written back: {written}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

fn packaged(label: &str) -> (FirstRunDefaults, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("nekotui-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join(crate::DEFAULTS_FILE_NAME);
    std::fs::write(
        &path,
        "format = 2\n[warp]\nunwanted_colos = [\"DME\"]\n[warp.masque]\nsni = \"yandex.ru\"\ncandidates = [\"yandex.ru\"]\n",
    )
    .expect("write packaged defaults");
    let defaults = FirstRunDefaults::from_path(&path).expect("packaged defaults parse");
    (defaults, dir)
}

/// A fresh installation copies the bundle's name into its own configuration **once**, and from
/// then on the seed is indistinguishable from a name the user typed (`ADR-0203`): it is stored in
/// `config-v1.json`, it is what `warp status` calls `config`, and removing the packaged file
/// afterwards changes nothing.
#[test]
fn a_new_configuration_is_seeded_from_the_packaged_defaults() {
    let (paths, root) = scratch_paths("config-first-run-seed");
    let (defaults, packaged_root) = packaged("config-first-run-seed-file");

    let created =
        AppConfig::load_or_create_with(&paths, Some(defaults.clone())).expect("first run");
    assert_eq!(created.warp_masque_sni.as_deref(), Some("yandex.ru"));
    assert_eq!(created.warp_masque_sni_candidates, ["yandex.ru"]);
    assert_eq!(created.warp_unwanted_colos, ["DME"]);
    assert_eq!(
        created.applied_defaults_format,
        Some(crate::first_run::SUPPORTED_FORMAT),
        "the file records that the seed ran"
    );
    assert_eq!(
        created.warp_masque_sni_env, None,
        "a seed is not an environment override"
    );

    let stored: AppConfig = serde_json::from_slice(
        &std::fs::read(paths.config_file()).expect("the seed was written to disk"),
    )
    .expect("the file is valid JSON");
    assert_eq!(stored.warp_masque_sni.as_deref(), Some("yandex.ru"));

    // The file is gone, the installation keeps the name: the seed is not a live level.
    std::fs::remove_dir_all(&packaged_root).expect("remove packaged defaults");
    let reloaded = AppConfig::load_or_create_with(&paths, None).expect("reload");
    assert_eq!(reloaded.warp_masque_sni.as_deref(), Some("yandex.ru"));

    let _ = std::fs::remove_dir_all(&root);
}

/// The upgrade path: an installation that already has a configuration is seeded **once**, and
/// every value it already holds is preserved.
///
/// The fixture is the shape the maintainer's machine is in: a `config-v1.json` written by an
/// earlier release, a catalog that exists, and no SNI field. The merge must fill the name without
/// moving the ports, the modes or a key this build does not know, and must leave a backup behind.
#[test]
fn an_existing_configuration_is_seeded_once_and_keeps_every_other_value() {
    let (paths, root) = scratch_paths("config-seed-existing");
    AppConfig {
        socks_port: 3055,
        effects: EffectsMode::Off,
        ..AppConfig::default()
    }
    .store(&paths)
    .expect("store an existing config");
    // A key this build does not know: the merge must not drop it.
    let mut raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(paths.config_file()).expect("read back"))
            .expect("valid JSON");
    raw["future_setting"] = serde_json::json!({"enabled": true});
    std::fs::write(
        paths.config_file(),
        serde_json::to_vec_pretty(&raw).expect("encode"),
    )
    .expect("write the unknown key");
    let (defaults, packaged_root) = packaged("config-seed-existing-file");

    let first = AppConfig::load_or_create_with(&paths, Some(defaults.clone())).expect("load");
    assert_eq!(first.warp_masque_sni.as_deref(), Some("yandex.ru"));
    assert_eq!(
        first.applied_defaults_format,
        Some(crate::first_run::SUPPORTED_FORMAT)
    );
    assert_eq!(
        first.socks_port, 3055,
        "the seed owns two keys, not the file"
    );
    assert_eq!(first.effects, EffectsMode::Off);

    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(paths.config_file()).expect("read")).expect("JSON");
    assert_eq!(on_disk["warp_masque_sni"], "yandex.ru");
    assert_eq!(
        on_disk["applied_defaults_format"],
        crate::first_run::SUPPORTED_FORMAT
    );
    assert_eq!(
        on_disk["future_setting"]["enabled"], true,
        "an unknown key survives the merge"
    );

    let backups = std::fs::read_dir(&paths.config_dir)
        .expect("config dir")
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .contains(".pre-defaults-")
        })
        .count();
    assert_eq!(backups, 1, "the pre-seed file is kept");

    // A second start neither seeds again nor rewrites the file.
    let before = std::fs::read(paths.config_file()).expect("bytes");
    let second = AppConfig::load_or_create_with(&paths, Some(defaults)).expect("second load");
    assert_eq!(second.warp_masque_sni.as_deref(), Some("yandex.ru"));
    assert_eq!(std::fs::read(paths.config_file()).expect("bytes"), before);

    let _ = std::fs::remove_dir_all(&packaged_root);
    let _ = std::fs::remove_dir_all(&root);
}

/// The undesirable-colo list is part of the configuration, beside the MASQUE name, and survives
/// a round trip (`ADR-0217`). Empty is the default and means "no colo is undesirable".
#[test]
fn the_undesirable_colo_list_round_trips_beside_the_masque_name() {
    let (paths, root) = scratch_paths("config-unwanted-colos");
    assert!(AppConfig::default().warp_unwanted_colos.is_empty());
    AppConfig {
        warp_masque_sni: Some("yandex.ru".to_owned()),
        warp_unwanted_colos: vec!["DME".to_owned(), "WAW".to_owned()],
        ..AppConfig::default()
    }
    .store(&paths)
    .expect("store the policy");
    let loaded = AppConfig::load_or_create(&paths).expect("the file loads");
    assert_eq!(loaded.warp_unwanted_colos, ["DME", "WAW"]);
    assert_eq!(loaded.warp_masque_sni.as_deref(), Some("yandex.ru"));
    let _ = std::fs::remove_dir_all(&root);
}

/// A `format` 1 installation is upgraded **once**: the list arrives, the marker moves to 2, and a
/// list the user then empties stays empty. The same one-shot property the SNI has, applied to the
/// setting `ADR-0217` added later.
#[test]
fn an_older_defaults_format_is_upgraded_once_with_the_colo_list() {
    let (paths, root) = scratch_paths("config-seed-format-upgrade");
    AppConfig {
        applied_defaults_format: Some(1),
        ..AppConfig::default()
    }
    .store(&paths)
    .expect("store a format 1 configuration");
    let (defaults, packaged_root) = packaged("config-seed-format-upgrade-file");

    let upgraded = AppConfig::load_or_create_with(&paths, Some(defaults.clone())).expect("upgrade");
    assert_eq!(upgraded.warp_unwanted_colos, ["DME"]);
    assert_eq!(
        upgraded.applied_defaults_format,
        Some(crate::first_run::SUPPORTED_FORMAT)
    );
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(paths.config_file()).expect("read the merged file"))
            .expect("JSON");
    assert_eq!(
        on_disk["warp_unwanted_colos"],
        serde_json::json!(["DME"]),
        "the merge writes the list into the file, not only into memory"
    );

    let mut cleared = AppConfig::load_or_create_with(&paths, None).expect("load without seed");
    cleared.warp_unwanted_colos.clear();
    cleared.store(&paths).expect("the user empties the list");

    let after = AppConfig::load_or_create_with(&paths, Some(defaults)).expect("load again");
    assert!(
        after.warp_unwanted_colos.is_empty(),
        "the marker, not the empty list, decides that the seed already ran"
    );

    let _ = std::fs::remove_dir_all(&packaged_root);
    let _ = std::fs::remove_dir_all(&root);
}

/// A user's own name always wins, and the seed still records that it ran — so deleting that name
/// later does **not** bring the packaged one back.
#[test]
fn a_users_name_wins_and_is_not_resurrected_after_deletion() {
    let (paths, root) = scratch_paths("config-seed-user-name");
    AppConfig {
        warp_masque_sni: Some("ozon.ru".to_owned()),
        ..AppConfig::default()
    }
    .store(&paths)
    .expect("store the user's choice");
    let (defaults, packaged_root) = packaged("config-seed-user-name-file");

    let loaded = AppConfig::load_or_create_with(&paths, Some(defaults.clone())).expect("load");
    assert_eq!(loaded.warp_masque_sni.as_deref(), Some("ozon.ru"));
    assert_eq!(
        loaded.applied_defaults_format,
        Some(crate::first_run::SUPPORTED_FORMAT)
    );

    let mut cleared = AppConfig::load_or_create_with(&paths, None).expect("load without seed");
    cleared.warp_masque_sni = None;
    cleared.store(&paths).expect("the user deletes the name");

    let after = AppConfig::load_or_create_with(&paths, Some(defaults)).expect("load again");
    assert_eq!(
        after.warp_masque_sni, None,
        "the marker, not the empty field, decides that the seed already ran"
    );

    let _ = std::fs::remove_dir_all(&packaged_root);
    let _ = std::fs::remove_dir_all(&root);
}

/// A build without packaged defaults does not touch an existing file — no marker, no rewrite.
#[test]
fn no_packaged_defaults_leaves_an_existing_configuration_byte_identical() {
    let (paths, root) = scratch_paths("config-seed-none");
    AppConfig::default().store(&paths).expect("store");
    let before = std::fs::read(paths.config_file()).expect("bytes");

    let loaded = AppConfig::load_or_create_with(&paths, None).expect("load");

    assert_eq!(loaded.applied_defaults_format, None);
    assert_eq!(std::fs::read(paths.config_file()).expect("bytes"), before);
    let _ = std::fs::remove_dir_all(&root);
}

/// Seeding fills only what is unset — a defensive property, because the caller may hand this a
/// configuration that came from somewhere else in a future refactor.
#[test]
fn seeding_does_not_overwrite_a_name_the_configuration_already_has() {
    let (defaults, packaged_root) = packaged("config-seed-no-overwrite");
    let cfg = AppConfig {
        warp_masque_sni: Some("ozon.ru".to_owned()),
        warp_masque_sni_candidates: vec!["ozon.ru".to_owned()],
        ..AppConfig::default()
    }
    .with_packaged_defaults(Some(&defaults));
    assert_eq!(cfg.warp_masque_sni.as_deref(), Some("ozon.ru"));
    assert_eq!(cfg.warp_masque_sni_candidates, ["ozon.ru"]);
    assert_eq!(
        cfg.applied_defaults_format,
        Some(crate::first_run::SUPPORTED_FORMAT),
        "the marker is recorded even when the user's name wins"
    );
    let _ = std::fs::remove_dir_all(&packaged_root);
}

/// The same path is hit when a running process loses its whole state directory: `load_or_create`
/// quarantines nothing here, it simply writes a fresh default configuration.
#[test]
fn load_or_create_rebuilds_a_default_configuration_after_the_directory_is_removed() {
    let (paths, root) = scratch_paths("config-load-recreate");
    AppConfig::default().store(&paths).expect("seed config");
    std::fs::remove_dir_all(&paths.config_dir).expect("remove config dir");

    let config = AppConfig::load_or_create(&paths).expect("default config must be recreated");

    assert_eq!(config, AppConfig::default());
    assert!(paths.config_file().exists());
    let _ = std::fs::remove_dir_all(&root);
}

/// The variable is a **one-run override of a stored policy**, and a value that is not a policy is
/// neither a crash nor a silent fallback: the stored policy stays and a note is left for the
/// binary to log once it owns a subscriber.
#[test]
fn the_restore_variable_overrides_the_stored_policy_and_never_refuses() {
    use neko_domain::RestoreOnStart;
    assert_eq!(
        resolve_restore(RestoreOnStart::Off, None),
        (RestoreOnStart::Off, None)
    );
    assert_eq!(
        resolve_restore(RestoreOnStart::Off, Some("full")),
        (RestoreOnStart::Full, None)
    );
    assert_eq!(
        resolve_restore(RestoreOnStart::Full, Some("containers")),
        (RestoreOnStart::Containers, None)
    );
    // A later launch without the variable keeps what was recorded at the install.
    assert_eq!(
        resolve_restore(RestoreOnStart::Full, None),
        (RestoreOnStart::Full, None)
    );
    let (policy, note) = resolve_restore(RestoreOnStart::Containers, Some("fulll"));
    assert_eq!(
        policy,
        RestoreOnStart::Containers,
        "a typo must not change the policy"
    );
    let note = note.expect("a rejected value leaves a note");
    assert!(
        note.contains("NEKOTUI_RESTORE"),
        "the note must name the variable: {note}"
    );
    assert!(
        note.contains("containers"),
        "the note must say what is used instead: {note}"
    );
}

/// The default is **off**: a configuration nobody configured, and a run with no variable, restore
/// nothing.
///
/// Asserted here rather than in `neko-domain` because the question is about *this* structure: the
/// enum's own `#[default]` could stay `Off` while `AppConfig::default` grew a different value, and
/// "off unless something else was said" is the promise a user reads in the docs. The second half
/// goes through the pure resolver for the reason the test above gives — the environment is not
/// writable from a test in this workspace, so "no variable" is passed rather than produced.
///
/// The file's own spelling is pinned too: a fresh installation's configuration records `off`, so
/// the quiet policy survives being read by a build that has no idea this field exists.
///
/// The upgrade direction is the last case, and it is the one a user actually has: a file written
/// before this field existed must load as `off` rather than as "unset means connect". That is the
/// `#[serde(default)]` on the field, and it is asserted through `serde` rather than through
/// `load_or_create` so no environment can be involved.
#[test]
fn the_default_configuration_restores_nothing() {
    use neko_domain::RestoreOnStart;
    let config = AppConfig::default();
    assert_eq!(config.restore_on_start, RestoreOnStart::Off);
    assert_eq!(
        config.restore_note, None,
        "a default run has nothing to report"
    );
    assert_eq!(
        resolve_restore(config.restore_on_start, None),
        (RestoreOnStart::Off, None),
        "a run that says nothing keeps the quiet policy"
    );

    // An older file: the same configuration with the key removed, which is what every
    // installation that predates iteration 63 holds.
    let mut older = serde_json::to_value(&config).expect("serialise");
    let removed = older
        .as_object_mut()
        .expect("a configuration is an object")
        .remove("restore_on_start");
    assert!(removed.is_some(), "the field must be serialised at all");
    let older: AppConfig = serde_json::from_value(older).expect("an older file must still load");
    assert_eq!(
        older.restore_on_start,
        RestoreOnStart::Off,
        "a file without the field is not a request to connect"
    );

    let (paths, root) = scratch_paths("config-default-restore");
    config.store(&paths).expect("seed config");
    let written = std::fs::read_to_string(paths.config_file()).expect("read the file back");
    assert!(
        written.contains("\"restore_on_start\": \"off\""),
        "the stored configuration must spell the quiet policy: {written}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The install path writes **one** field and nothing else, and the note is never written at all.
#[test]
fn persisting_the_restore_policy_touches_nothing_else() {
    let (paths, root) = scratch_paths("config-persist-restore");
    let seeded = AppConfig {
        socks_port: 3055,
        file_log_mode: FileLogMode::Lite,
        ..AppConfig::default()
    };
    seeded.store(&paths).expect("seed config");

    AppConfig::persist_restore_on_start(&paths, neko_domain::RestoreOnStart::Full)
        .expect("record the policy");

    let stored = AppConfig::load_or_create(&paths).expect("load");
    assert_eq!(stored.restore_on_start, neko_domain::RestoreOnStart::Full);
    assert_eq!(stored.socks_port, 3055, "the base port must not have moved");
    assert_eq!(stored.file_log_mode, FileLogMode::Lite);
    assert_eq!(stored.restore_note, None, "a note is not a setting");
    let _ = std::fs::remove_dir_all(&root);
}

/// A file that does not parse is **refused**, never replaced: it holds settings this call never
/// looked at, and overwriting it would be the data loss the whole method exists to avoid.
#[test]
fn persisting_the_restore_policy_refuses_a_file_it_cannot_read() {
    let (paths, root) = scratch_paths("config-persist-corrupt");
    std::fs::create_dir_all(&paths.config_dir).expect("config dir");
    std::fs::write(paths.config_file(), b"{ not json").expect("write a corrupt file");

    let error = AppConfig::persist_restore_on_start(&paths, neko_domain::RestoreOnStart::Full)
        .expect_err("a corrupt file is a refusal");
    assert_eq!(error.code, ErrorCode::Internal);
    assert_eq!(
        std::fs::read(paths.config_file()).expect("read back"),
        b"{ not json",
        "the file must be left exactly as it was"
    );
    let _ = std::fs::remove_dir_all(&root);
}

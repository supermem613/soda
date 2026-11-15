use super::{fixture_root, run_with_paths, ConfigPaths};
use crate::test_support::Required;
use serde_json::{json, Value};
use std::fs;
use std::time::Instant;

pub(crate) fn repo_defaults_set_contract() {
    let root = fixture_root();
    fs::create_dir_all(&root).required("create repo defaults CRUD fixture");
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");

    let create_result = run_with_paths(
        ConfigPaths {
            home_dir: home_dir.clone(),
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "set".to_owned(),
            "-p".to_owned(),
            "example/*".to_owned(),
            "sidequest.root".to_owned(),
            "profile-root".to_owned(),
        ],
    );
    let update_result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "set".to_owned(),
            "-p".to_owned(),
            "example/*".to_owned(),
            "sidequest.setup".to_owned(),
            "profile-setup".to_owned(),
        ],
    );
    let profile_contents = fs::read_to_string(&profile_path);
    let cleanup = fs::remove_dir_all(&root);

    let created_records = create_result.required("create repo defaults");
    let updated_records = update_result.required("update repo defaults");
    let profile: Value =
        serde_json::from_str(&profile_contents.required("read repo defaults profile config"))
            .required("parse repo defaults profile config");
    cleanup.required("remove repo defaults CRUD fixture");

    assert_eq!(
        created_records,
        json!([{
            "match": "example/*",
            "key": "sidequest.root",
            "value": "profile-root",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        }])
    );
    assert_eq!(
        updated_records,
        json!([{
            "match": "example/*",
            "key": "sidequest.setup",
            "value": "profile-setup",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        }])
    );
    assert_eq!(
        profile,
        json!({
            "version": 1,
            "repoDefaults": [{
                "match": "example/*",
                "values": {
                    "sidequest.root": "profile-root",
                    "sidequest.setup": "profile-setup",
                },
            }],
        })
    );
}

pub(crate) fn repo_defaults_invalid_key_contract() {
    let actual = run_repo_defaults_error(&[
        "repo-defaults",
        "set",
        "-p",
        "example/*",
        "user.name",
        "profile-value",
    ]);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "soda: repo defaults cannot set \"user.name\".",
            "hint": "Allowed repo default keys: sidequest.root, sidequest.setup, sidequest.sparse.",
        })
    );
}

pub(crate) fn repo_defaults_set_usage_envelope_contract() {
    let actual =
        run_repo_defaults_error(&["repo-defaults", "set", "-p", "example/*", "sidequest.root"]);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "Usage: config repo-defaults set -p <match> <key> <value>",
        })
    );
}

pub(crate) fn repo_defaults_unset_usage_envelope_contract() {
    let actual = run_repo_defaults_error(&["repo-defaults", "unset", "-p", "example/*"]);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "Usage: config repo-defaults unset -p <match> <key>",
        })
    );
}

pub(crate) fn repo_defaults_remove_usage_envelope_contract() {
    let actual = run_repo_defaults_error(&["repo-defaults", "remove", "-p"]);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "Usage: config repo-defaults remove -p <match>",
        })
    );
}

pub(crate) fn repo_defaults_empty_match_error_envelope_contract() {
    let actual = run_repo_defaults_error(&[
        "repo-defaults",
        "set",
        "-p",
        "",
        "sidequest.root",
        "profile-root",
    ]);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "soda: repo default match cannot be empty.",
        })
    );
}

pub(crate) fn repo_defaults_empty_value_error_envelope_contract() {
    let actual = run_repo_defaults_error(&[
        "repo-defaults",
        "set",
        "-p",
        "example/*",
        "sidequest.root",
        "",
    ]);

    assert_eq!(
        actual,
        json!({
            "ok": false,
            "command": "config",
            "schemaVersion": 2,
            "error": "soda: repo default sidequest.root cannot be empty.",
        })
    );
}

fn run_repo_defaults_error(args: &[&str]) -> Value {
    let repository_root = fixture_root();
    fs::create_dir_all(&repository_root).required("create repo defaults error fixture");
    let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let output = crate::run_config_command(&args, &repository_root, Instant::now());
    let cleanup = fs::remove_dir_all(&repository_root);

    cleanup.required("remove repo defaults error fixture");
    assert_eq!(
        output.exit_code,
        crate::INVALID_INPUT_EXIT_CODE,
        "config command output: {}",
        output.stdout
    );
    let mut value: Value =
        serde_json::from_str(&output.stdout).required("parse config error envelope");
    value
        .as_object_mut()
        .required("get config error envelope object")
        .remove("timingMs");
    value
}

pub(crate) fn repo_defaults_unset_contract() {
    let root = fixture_root();
    fs::create_dir_all(&root).required("create repo defaults unset fixture");
    let home_dir = root.join("home");
    let profile_dir = home_dir.join(".sd");
    let profile_path = profile_dir.join("config.json");
    fs::create_dir_all(&profile_dir).required("create repo defaults profile directory");
    let initial_profile = serde_json::to_vec_pretty(&json!({
        "version": 1,
        "repoDefaults": [{
            "match": "example/*",
            "values": {
                "sidequest.root": "profile-root",
                "sidequest.setup": "profile-setup",
            },
        }],
    }))
    .required("serialize repo defaults profile config");
    fs::write(&profile_path, initial_profile).required("write repo defaults profile config");

    let unset_result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "unset".to_owned(),
            "-p".to_owned(),
            "example/*".to_owned(),
            "sidequest.root".to_owned(),
        ],
    );
    let profile_contents = fs::read_to_string(&profile_path);
    let cleanup = fs::remove_dir_all(&root);

    let records = unset_result.required("unset repo defaults");
    let profile: Value = serde_json::from_str(
        &profile_contents.required("read repo defaults profile config after unset"),
    )
    .required("parse repo defaults profile config after unset");
    cleanup.required("remove repo defaults unset fixture");

    assert_eq!(
        records,
        json!([{
            "match": "example/*",
            "key": "sidequest.root",
            "value": "",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        }])
    );
    assert_eq!(
        profile,
        json!({
            "version": 1,
            "repoDefaults": [{
                "match": "example/*",
                "values": {"sidequest.setup": "profile-setup"},
            }],
        })
    );
}

pub(crate) fn repo_defaults_unset_removes_empty_entry_contract() {
    let root = fixture_root();
    fs::create_dir_all(&root).required("create empty repo defaults unset fixture");
    let home_dir = root.join("home");
    let profile_dir = home_dir.join(".sd");
    let profile_path = profile_dir.join("config.json");
    fs::create_dir_all(&profile_dir).required("create repo defaults profile directory");
    let initial_profile = serde_json::to_vec_pretty(&json!({
        "version": 1,
        "repoDefaults": [{
            "match": "example/*",
            "values": {"sidequest.root": "profile-root"},
        }],
    }))
    .required("serialize repo defaults profile config");
    fs::write(&profile_path, initial_profile).required("write repo defaults profile config");

    let unset_result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "unset".to_owned(),
            "-p".to_owned(),
            "example/*".to_owned(),
            "sidequest.root".to_owned(),
        ],
    );
    let profile_contents = fs::read_to_string(&profile_path);
    let cleanup = fs::remove_dir_all(&root);

    let records = unset_result.required("unset final repo default");
    let profile: Value = serde_json::from_str(
        &profile_contents.required("read repo defaults profile config after final unset"),
    )
    .required("parse repo defaults profile config after final unset");
    cleanup.required("remove empty repo defaults unset fixture");

    assert_eq!(
        records,
        json!([{
            "match": "example/*",
            "key": "sidequest.root",
            "value": "",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        }])
    );
    assert_eq!(profile, json!({"version": 1}));
}

pub(crate) fn repo_defaults_remove_contract() {
    let root = fixture_root();
    fs::create_dir_all(&root).required("create repo defaults remove fixture");
    let home_dir = root.join("home");
    let profile_dir = home_dir.join(".sd");
    let profile_path = profile_dir.join("config.json");
    fs::create_dir_all(&profile_dir).required("create repo defaults profile directory");
    let initial_profile = serde_json::to_vec_pretty(&json!({
        "version": 1,
        "repoDefaults": [
            {
                "match": "example/*",
                "values": {"sidequest.root": "profile-root"},
            },
            {
                "match": "other/*",
                "values": {"sidequest.setup": "other-setup"},
            },
        ],
    }))
    .required("serialize repo defaults profile config");
    fs::write(&profile_path, initial_profile).required("write repo defaults profile config");

    let remove_result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "remove".to_owned(),
            "-p".to_owned(),
            "example/*".to_owned(),
        ],
    );
    let profile_contents = fs::read_to_string(&profile_path);
    let cleanup = fs::remove_dir_all(&root);

    let records = remove_result.required("remove repo defaults");
    let profile: Value = serde_json::from_str(
        &profile_contents.required("read repo defaults profile config after remove"),
    )
    .required("parse repo defaults profile config after remove");
    cleanup.required("remove repo defaults remove fixture");

    assert_eq!(
        records,
        json!([{
            "match": "example/*",
            "action": "removed",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        }])
    );
    assert_eq!(
        profile,
        json!({
            "version": 1,
            "repoDefaults": [{
                "match": "other/*",
                "values": {"sidequest.setup": "other-setup"},
            }],
        })
    );
}

pub(crate) fn repo_defaults_remove_drops_empty_array_contract() {
    let root = fixture_root();
    fs::create_dir_all(&root).required("create final repo defaults remove fixture");
    let home_dir = root.join("home");
    let profile_dir = home_dir.join(".sd");
    let profile_path = profile_dir.join("config.json");
    fs::create_dir_all(&profile_dir).required("create repo defaults profile directory");
    let initial_profile = serde_json::to_vec_pretty(&json!({
        "version": 1,
        "repoDefaults": [{
            "match": "example/*",
            "values": {"sidequest.root": "profile-root"},
        }],
    }))
    .required("serialize repo defaults profile config");
    fs::write(&profile_path, initial_profile).required("write repo defaults profile config");

    let remove_result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "remove".to_owned(),
            "-p".to_owned(),
            "example/*".to_owned(),
        ],
    );
    let profile_contents = fs::read_to_string(&profile_path);
    let cleanup = fs::remove_dir_all(&root);

    let records = remove_result.required("remove final repo default");
    let profile: Value = serde_json::from_str(
        &profile_contents.required("read repo defaults profile config after final remove"),
    )
    .required("parse repo defaults profile config after final remove");
    cleanup.required("remove final repo defaults fixture");

    assert_eq!(
        records,
        json!([{
            "match": "example/*",
            "action": "removed",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        }])
    );
    assert_eq!(profile, json!({"version": 1}));
}

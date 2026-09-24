use super::{fixture_root, run_with_paths, write_config, ConfigKey, ConfigPaths};
use crate::test_support::Required;
use serde_json::json;
use std::fs;

#[test]
fn overwritten_invalid_root_repo_defaults_member_matches_json_parse() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    let contents = r#"{
        "version": 1,
        "repoDefaults": {"invalid": true},
        "repoDefaults": [{
            "match": "root/*",
            "values": {"sidequest.root": "root-value"}
        }]
    }"#;
    write_config(&profile_path, contents);

    let result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "list".to_owned(),
            "-p".to_owned(),
        ],
    );
    let expected = json!([{
        "match": "root/*",
        "key": "sidequest.root",
        "value": "root-value",
        "scope": "profile",
        "sourcePath": profile_path.to_string_lossy().to_string(),
    }]);

    fs::remove_dir_all(root).required("remove overwritten root repo defaults directory");

    assert_eq!(
        result.as_ref().ok(),
        Some(&expected),
        "overwritten invalid root repoDefaults member must match JSON.parse"
    );
}

#[test]
fn overwritten_invalid_entry_match_member_matches_json_parse() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    let contents = r#"{
        "version": 1,
        "repoDefaults": [{
            "match": 42,
            "match": "entry/*",
            "values": {"sidequest.root": "entry-value"}
        }]
    }"#;
    write_config(&profile_path, contents);

    let result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "list".to_owned(),
            "-p".to_owned(),
        ],
    );
    let expected = json!([{
        "match": "entry/*",
        "key": "sidequest.root",
        "value": "entry-value",
        "scope": "profile",
        "sourcePath": profile_path.to_string_lossy().to_string(),
    }]);

    fs::remove_dir_all(root).required("remove overwritten entry match directory");

    assert_eq!(
        result.as_ref().ok(),
        Some(&expected),
        "overwritten invalid entry match member must match JSON.parse"
    );
}

#[test]
fn overwritten_invalid_entry_values_member_matches_json_parse() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    let contents = r#"{
        "version": 1,
        "repoDefaults": [{
            "match": "values/*",
            "values": "invalid",
            "values": {"sidequest.setup": "values-value"}
        }]
    }"#;
    write_config(&profile_path, contents);

    let result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "list".to_owned(),
            "-p".to_owned(),
        ],
    );
    let expected = json!([{
        "match": "values/*",
        "key": "sidequest.setup",
        "value": "values-value",
        "scope": "profile",
        "sourcePath": profile_path.to_string_lossy().to_string(),
    }]);

    fs::remove_dir_all(root).required("remove overwritten entry values directory");

    assert_eq!(
        result.as_ref().ok(),
        Some(&expected),
        "overwritten invalid entry values member must match JSON.parse"
    );
}

#[test]
fn overwritten_invalid_repo_default_value_member_matches_json_parse() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    let root_key = ConfigKey::SidequestRoot.as_str();
    let setup_key = ConfigKey::SidequestSetup.as_str();
    let contents = format!(
        r#"{{
            "version": 1,
            "repoDefaults": [{{
                "match": "value/*",
                "values": {{
                    "{root_key}": 42,
                    "{root_key}": "last-root",
                    "{setup_key}": "setup"
                }}
            }}]
        }}"#
    );
    write_config(&profile_path, &contents);

    let result = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &[
            "repo-defaults".to_owned(),
            "list".to_owned(),
            "-p".to_owned(),
        ],
    );
    let expected = json!([
        {
            "match": "value/*",
            "key": root_key,
            "value": "last-root",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        },
        {
            "match": "value/*",
            "key": setup_key,
            "value": "setup",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        },
    ]);

    fs::remove_dir_all(root).required("remove overwritten repo default value directory");

    assert_eq!(
        result.as_ref().ok(),
        Some(&expected),
        "overwritten invalid repo-default value member must match JSON.parse"
    );
}

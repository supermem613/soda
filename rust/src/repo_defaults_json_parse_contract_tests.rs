use super::{fixture_root, run_with_paths, write_config, ConfigKey, ConfigPaths};
use crate::test_support::Required;
use serde_json::json;
use std::fs;

#[test]
fn duplicate_values_key_matches_json_parse() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    let root_key = ConfigKey::SidequestRoot.as_str();
    let setup_key = ConfigKey::SidequestSetup.as_str();
    let contents = format!(
        r#"{{
            "version": 1,
            "repoDefaults": [{{
                "match": "example/*",
                "values": {{
                    "{root_key}": "first-root",
                    "{setup_key}": "setup",
                    "{root_key}": "last-root"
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
            "match": "example/*",
            "key": root_key,
            "value": "last-root",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        },
        {
            "match": "example/*",
            "key": setup_key,
            "value": "setup",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        },
    ]);

    fs::remove_dir_all(root).required("remove duplicate values contract directory");

    assert_eq!(
        result.as_ref().ok(),
        Some(&expected),
        "duplicate values member semantics must match JSON.parse"
    );
}

#[test]
fn duplicate_repo_defaults_member_matches_json_parse() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    let root_key = ConfigKey::SidequestRoot.as_str();
    let contents = format!(
        r#"{{
            "version": 1,
            "repoDefaults": [{{
                "match": "first/*",
                "values": {{
                    "{root_key}": "first-root"
                }}
            }}],
            "repoDefaults": [{{
                "match": "last/*",
                "values": {{
                    "{root_key}": "last-root"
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
    let expected = json!([{
        "match": "last/*",
        "key": root_key,
        "value": "last-root",
        "scope": "profile",
        "sourcePath": profile_path.to_string_lossy().to_string(),
    }]);

    fs::remove_dir_all(root).required("remove duplicate repoDefaults contract directory");

    assert_eq!(
        result.as_ref().ok(),
        Some(&expected),
        "duplicate repoDefaults member semantics must match JSON.parse"
    );
}

#[test]
fn duplicate_repo_default_entry_members_match_json_parse() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    let root_key = ConfigKey::SidequestRoot.as_str();
    let contents = format!(
        r#"{{
            "version": 1,
            "repoDefaults": [{{
                "match": "first/*",
                "match": "last/*",
                "values": {{
                    "{root_key}": "first-root"
                }},
                "values": {{
                    "{root_key}": "last-root"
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
    let expected = json!([{
        "match": "last/*",
        "key": root_key,
        "value": "last-root",
        "scope": "profile",
        "sourcePath": profile_path.to_string_lossy().to_string(),
    }]);

    fs::remove_dir_all(root).required("remove duplicate entry members contract directory");

    assert_eq!(
        result.as_ref().ok(),
        Some(&expected),
        "duplicate repo-default entry member semantics must match JSON.parse"
    );
}

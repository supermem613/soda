use super::{fixture_root, run_with_paths, write_config, ConfigPaths};
use crate::test_support::Required;
use serde_json::json;
use std::fs;

pub(crate) fn repo_defaults_contract() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    write_config(
        &profile_path,
        r#"{
            "version": 1,
            "repoDefaults": [{
                "match": "example/*",
                "values": {"sidequest.root": "profile-root"}
            }]
        }"#,
    );

    let records = run_with_paths(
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
    )
    .required("repo defaults list");

    assert_eq!(
        records,
        json!([{
            "match": "example/*",
            "key": "sidequest.root",
            "value": "profile-root",
            "scope": "profile",
            "sourcePath": profile_path.to_string_lossy().to_string(),
        }])
    );

    fs::remove_dir_all(root).required("remove repo defaults contract directory");
}

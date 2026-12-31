use super::{
    profile_config_path, run_with_paths, workspace_config_path, ConfigCommandError, ConfigError,
    ConfigKey, ConfigPaths, ConfigResolver, ConfigSource,
};
use crate::test_support::{Required, RequiredErr};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[test]
fn integration_modes_decode_only_their_own_strategies() {
    let path = Path::new("config.json");
    for (group, field, mode, expected_error) in [
        ("pull", "integrationMode", "rebase", None),
        ("pull", "integrationMode", "merge", None),
        (
            "pull",
            "integrationMode",
            "squash",
            Some("pull.integrationMode"),
        ),
        ("sidequest", "integrationMode", "rebase", None),
        ("sidequest", "integrationMode", "merge", None),
        (
            "sidequest",
            "integrationMode",
            "squash",
            Some("sidequest.integrationMode"),
        ),
        ("sidequest", "finishMode", "squash", None),
        ("sidequest", "finishMode", "preserve", None),
        (
            "sidequest",
            "finishMode",
            "merge",
            Some("sidequest.finishMode"),
        ),
    ] {
        let text = json!({
            "version": super::CONFIG_VERSION,
            (group): {(field): mode}
        });
        let config = super::parse_config_file(&text.to_string(), path).required("decode mode");
        let result = super::validate_config_file(&config, path);
        if let Some(expected) = expected_error {
            assert!(matches!(
                result,
                Err(ConfigError::InvalidField { key, .. }) if key == expected
            ));
        } else {
            result.required("valid mode");
        }
    }
}

#[test]
fn index_lock_age_config_parser_checks_hours_and_overflow() {
    for hours in [1, 24, 48, u64::MAX / 3_600] {
        assert_eq!(
            super::parse_index_lock_stale_age(&hours.to_string()).required("valid hours"),
            std::time::Duration::from_secs(hours * 3_600)
        );
    }
    for value in ["0", "-1", "1.5", "abc", "18446744073709551615"] {
        assert_eq!(
            super::parse_index_lock_stale_age(value).required_err("invalid hours"),
            "must be a positive whole number of hours representable in seconds."
        );
    }
}

#[test]
fn legacy_workspace_routing_is_rejected_until_doctor_migrates() {
    let root = fixture_root();
    let path = root.join("config.json");
    write_config(&path, r#"{"profileDir":"fixture-profile"}"#);

    let err = super::parse_config_file(r#"{"profileDir":"fixture-profile"}"#, &path)
        .required_err("normal read must reject versionless routing config");
    assert!(matches!(err, ConfigError::MissingVersion { .. }));
    assert!(err.to_string().contains("sd doctor fix"));
    assert!(super::inspect_legacy_workspace_routing_config(&path).required("detect legacy routing"));
    assert!(
        super::migrate_legacy_workspace_routing_config_for_doctor(&path)
            .required("doctor migrates legacy routing")
    );

    let migrated_text = fs::read_to_string(&path).required("read migrated config");
    let mut config =
        super::parse_config_file(&migrated_text, &path).required("read migrated routing");
    super::validate_config_file(&config, &path).required("validate migrated routing");
    config.set_value(ConfigKey::PushBlocked, "true");
    config.set_value(ConfigKey::CommitBlocked, "true");
    let serialized = serde_json::to_string(&config).required("serialize native settings");
    let value: Value = serde_json::from_str(&serialized).required("inspect native settings");
    assert_eq!(value["version"], super::CONFIG_VERSION);
    assert_eq!(value["profileDir"], "fixture-profile");
    let restored = super::parse_config_file(&serialized, &path).required("read updated settings");
    assert_eq!(restored.value(ConfigKey::PushBlocked), Some("true"));
    assert_eq!(restored.value(ConfigKey::CommitBlocked), Some("true"));
    assert_eq!(restored.profile_dir.as_deref(), Some("fixture-profile"));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn legacy_workspace_routing_refuses_mixed_settings_and_invalid_versions() {
    let path = Path::new("config.json");
    let mixed = super::parse_config_file(
        r#"{"profileDir":"fixture-profile","push":{"blocked":true}}"#,
        path,
    )
    .required_err("unversioned settings must retain strict validation");
    assert!(matches!(mixed, ConfigError::MissingVersion { .. }));
    let native =
        super::parse_config_file(r#"{"version":null,"profileDir":"fixture-profile"}"#, path)
            .required_err("native version must not fall back to routing");
    assert!(matches!(native, ConfigError::InvalidVersion { .. }));
    let invalid = super::parse_config_file(r#"{"version":1,"profileDir":""}"#, path)
        .required("parse invalid routing shape");
    let error =
        super::validate_config_file(&invalid, path).required_err("reject empty routing path");
    assert!(matches!(
        error,
        ConfigError::InvalidField {
            key: "profileDir",
            ..
        }
    ));
}

fn write_config(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().required("config parent")).required("config directory");
    fs::write(path, contents).required("config file");
}

fn fixture_root() -> PathBuf {
    std::env::temp_dir().join(format!(
        "soda-config-service-contract-{}",
        uuid::Uuid::new_v4()
    ))
}

fn assert_unsupported_version(error: ConfigError, path: &Path, version: u64) {
    match error {
        ConfigError::UnsupportedVersion {
            path: error_path,
            found,
        } => {
            assert_eq!(error_path, path);
            assert_eq!(found, version);
        }
        other => panic!("expected unsupported version, got {other:?}"),
    }
}

#[test]
fn repository_block_config_round_trip_and_profile_defaults() {
    for key in ["push.blocked", "commit.blocked"] {
        let temporary = fixture_root();
        let home = temporary.join("home");
        let workspace = temporary.join("repo");
        let run = |args: &[&str]| {
            run_with_paths(
                ConfigPaths {
                    home_dir: home.clone(),
                    workspace_root: Some(workspace.clone()),
                    git_root: None,
                    git_system_path: None,
                    git_global_path: None,
                },
                &args
                    .iter()
                    .map(|argument| (*argument).to_owned())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            run(&["get", key]).required("default policy")[0]["value"],
            "false"
        );
        run(&["set", key, "true", "-p"]).required("profile policy");
        assert_eq!(
            run(&["get", key, "-s"]).required("inherited policy")[0]["scope"],
            "profile"
        );
        run(&["set", key, "false"]).required("repo override");
        let listed = run(&["list", "-e", "-s"]).required("list repo policy");
        let listed_entry = listed
            .as_array()
            .required("list repo policy array")
            .iter()
            .find(|entry| entry["key"] == key)
            .required("repo policy entry in net workspace list");
        assert_eq!(listed_entry["key"], key);
        assert_eq!(listed_entry["value"], "false");
        assert_eq!(listed_entry["scope"], "workspace");
        run(&["unset", key]).required("unset repo override");
        assert_eq!(
            run(&["get", key]).required("restored profile policy")[0]["value"],
            "true"
        );
        run(&["unset", key, "-p"]).required("unset profile policy");
        assert_eq!(
            run(&["get", key]).required("restored default")[0]["value"],
            "false"
        );
        assert_eq!(
            serde_json::from_str::<Value>(
                &fs::read_to_string(workspace_config_path(&workspace))
                    .required("read cleared repo policy")
            )
            .required("parse cleared repo policy"),
            json!({"version": 1})
        );
        fs::remove_dir_all(&temporary).required("remove push config fixture");
    }
}

#[test]
fn repository_block_config_rejects_invalid_cli_and_file_values() {
    for (policy_key, group) in [
        (ConfigKey::PushBlocked, "push"),
        (ConfigKey::CommitBlocked, "commit"),
    ] {
        let temporary = fixture_root();
        let home = temporary.join("home");
        let workspace = temporary.join("repo");
        let invalid = run_with_paths(
            ConfigPaths {
                home_dir: home.clone(),
                workspace_root: Some(workspace.clone()),
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &[
                "set".to_owned(),
                policy_key.as_str().to_owned(),
                "yes".to_owned(),
            ],
        )
        .required_err("reject invalid push value");
        assert!(matches!(invalid, ConfigCommandError::Invalid { .. }));
        let path = workspace_config_path(&workspace);
        let mut document = json!({"version": 1});
        document[group] = json!({"blocked": "yes"});
        write_config(&path, &document.to_string());
        let invalid = ConfigResolver::new(home, Some(workspace), BTreeMap::new())
            .resolve(policy_key)
            .required_err("reject invalid stored push value");
        assert!(matches!(
            invalid,
            ConfigError::InvalidField { key, .. } if key == policy_key.as_str()
        ));
        fs::remove_dir_all(&temporary).required("remove invalid push config fixture");
    }
}

#[test]
fn git_identity_defaults_policy_uses_git_boolean_semantics() {
    let temporary = fixture_root();
    let root = temporary.join("repo");
    let repository = git2::Repository::init(&root).required("initialize policy repository");
    let config_path = repository.path().join("config");
    let original = fs::read_to_string(&config_path).required("policy fixture config");
    let resolver = ConfigResolver::new(temporary.join("home"), Some(root.clone()), BTreeMap::new())
        .with_git_root(Some(root))
        .with_git_config_paths(
            Some(temporary.join("system")),
            Some(temporary.join("global")),
        );
    let mut observed = Vec::new();
    for (setting, expected) in [
        ("", false),
        ("[user]\nuseConfigOnly\n", true),
        ("[user]\nuseConfigOnly =\n", false),
        ("[user]\nuseConfigOnly = yes\n", true),
        ("[user]\nuseConfigOnly = off\n", false),
    ] {
        fs::write(&config_path, format!("{original}{setting}")).required("write owned policy form");
        observed.push((
            setting,
            expected,
            resolver.git_identity_defaults_forbidden(),
        ));
    }
    fs::write(
        &config_path,
        format!("{original}[user]\nuseConfigOnly = invalid\n"),
    )
    .required("write malformed owned policy");
    let malformed = resolver.git_identity_defaults_forbidden();
    drop(repository);
    fs::remove_dir_all(&temporary).required("remove owned policy fixture");
    for (setting, expected, value) in observed {
        assert_eq!(
            value.required("read Git Boolean policy"),
            expected,
            "G9_GIT_BOOLEAN_POLICY: {setting:?}"
        );
    }
    assert!(
        matches!(malformed, Err(ConfigError::Git(_))),
        "G9_GIT_BOOLEAN_ERROR"
    );
}

#[test]
fn linked_worktree_identity_uses_common_git_config() {
    let temporary = fixture_root();
    let root = temporary.join("repo");
    let linked = temporary.join("linked");
    let repository = git2::Repository::init(&root).required("initialize identity repository");
    let mut config = repository.config().required("identity Git config");
    config
        .set_str("user.name", "Marcus Markiewicz")
        .required("Git identity name");
    config
        .set_str("user.email", "audit@example.invalid")
        .required("Git identity email");
    drop(config);
    let tree_id = repository
        .index()
        .required("identity index")
        .write_tree()
        .required("identity tree");
    let tree = repository
        .find_tree(tree_id)
        .required("identity tree object");
    let signature = git2::Signature::now("Marcus Markiewicz", "audit@example.invalid")
        .required("identity seed signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .required("identity seed");
    repository
        .worktree("linked", &linked, None)
        .required("linked identity worktree");
    let source = repository.path().join("config");
    let resolver = ConfigResolver::new(temporary.join("home"), Some(root), BTreeMap::new())
        .with_git_root(Some(linked));
    let observed = [ConfigKey::UserName, ConfigKey::UserEmail].map(|key| {
        resolver
            .resolve(key)
            .required("resolve linked identity")
            .map(|value| {
                (
                    value.value,
                    value.source == ConfigSource::Git,
                    value.source_path.as_ref() == Some(&source),
                )
            })
    });
    drop(tree);
    drop(repository);
    fs::remove_dir_all(&temporary).required("remove linked identity fixture");
    assert_eq!(
        observed,
        [
            Some(("Marcus Markiewicz".to_owned(), true, true)),
            Some(("audit@example.invalid".to_owned(), true, true)),
        ],
        "G9_LINKED_GIT_IDENTITY"
    );
}

#[test]
fn repository_block_config_is_shared_across_linked_worktrees() {
    for key in ["push.blocked", "commit.blocked"] {
        let temporary = fixture_root();
        let root = temporary.join("repo");
        let linked = temporary.join("linked");
        let repository =
            git2::Repository::init(&root).required("initialize shared policy repository");
        let tree_id = repository
            .index()
            .required("open initial index")
            .write_tree()
            .required("initial tree");
        let tree = repository.find_tree(tree_id).required("read initial tree");
        let signature = git2::Signature::now("Marcus Markiewicz", "supermem613@example.test")
            .required("fixture signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .required("initial commit");
        repository
            .worktree("linked", &linked, None)
            .required("create linked worktree");
        let run = |root: &Path, args: &[&str]| {
            super::run_cli(
                root,
                &args
                    .iter()
                    .map(|argument| (*argument).to_owned())
                    .collect::<Vec<_>>(),
            )
            .required("shared policy command")
        };
        run(&root, &["set", key, "true"]);
        let source =
            fs::canonicalize(workspace_config_path(&root)).required("canonical shared config path");
        let source_path = |row: &Value| {
            fs::canonicalize(Path::new(
                row["sourcePath"].as_str().required("config source path"),
            ))
            .required("canonical config source")
        };
        let value = run(&linked, &["get", key, "-s"]);
        assert_eq!(value[0]["value"], "true");
        assert_eq!(source_path(&value[0]), source);
        let value = run(&linked, &["set", key, "false"]);
        assert_eq!(source_path(&value[0]), source);
        assert_eq!(run(&root, &["get", key])[0]["value"], "false");
        run(&linked, &["set", "pack.client", "LINKED"]);
        let listed = run(&linked, &["list", "-e", "-s"]);
        let policy = listed
            .as_array()
            .required("shared config list")
            .iter()
            .find(|row| row["key"] == key)
            .required("shared push row");
        assert_eq!(source_path(policy), source);
        let local = listed
            .as_array()
            .required("local config list")
            .iter()
            .find(|row| row["key"] == "pack.client")
            .required("local pack row");
        assert_eq!(
            source_path(local),
            fs::canonicalize(workspace_config_path(&linked))
                .required("canonical local config path")
        );
        run(&linked, &["unset", key]);
        assert_eq!(
            serde_json::from_str::<Value>(
                &fs::read_to_string(workspace_config_path(&root))
                    .required("read cleared shared policy")
            )
            .required("parse cleared shared policy"),
            json!({"version": 1})
        );
        drop(tree);
        drop(repository);
        fs::remove_dir_all(&temporary).required("remove shared push config fixture");
    }
}

#[test]
fn commit_block_config_reports_parse_and_read_errors_on_fresh_reads() {
    let temporary = fixture_root();
    let workspace = temporary.join("repo");
    let path = workspace_config_path(&workspace);
    let resolver = ConfigResolver::new(temporary.join("home"), Some(workspace), BTreeMap::new());
    write_config(&path, r#"{"version":1,"commit":{"blocked":"false"}}"#);
    assert_eq!(
        resolver
            .resolve(ConfigKey::CommitBlocked)
            .required("read false policy")
            .required("resolved false policy")
            .value,
        "false"
    );
    write_config(&path, "{ malformed");
    assert!(matches!(
        resolver
            .resolve(ConfigKey::CommitBlocked)
            .required_err("report malformed config"),
        ConfigError::Parse { .. }
    ));
    fs::remove_file(&path).required("replace config with unreadable entry");
    fs::create_dir(&path).required("create directory at config path");
    assert!(matches!(
        resolver
            .resolve(ConfigKey::CommitBlocked)
            .required_err("report unreadable config"),
        ConfigError::Read { .. }
    ));
    fs::remove_dir_all(&temporary).required("remove read-error fixture");
}

#[test]
fn repo_defaults_list_preserves_source_order() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let profile_path = home_dir.join(".sd").join("config.json");
    write_config(
        &profile_path,
        r#"{
            "version": 1,
            "repoDefaults": [
                {
                    "match": "example/*",
                    "values": {
                        "sidequest.sparse": "profile-sparse",
                        "sidequest.root": "profile-root",
                        "sidequest.setup": "profile-setup"
                    }
                },
                {
                    "match": "other/*",
                    "values": {
                        "sidequest.setup": "other-setup",
                        "sidequest.root": "other-root"
                    }
                }
            ]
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
        json!([
            {
                "match": "example/*",
                "key": "sidequest.sparse",
                "value": "profile-sparse",
                "scope": "profile",
                "sourcePath": profile_path.to_string_lossy().to_string(),
            },
            {
                "match": "example/*",
                "key": "sidequest.root",
                "value": "profile-root",
                "scope": "profile",
                "sourcePath": profile_path.to_string_lossy().to_string(),
            },
            {
                "match": "example/*",
                "key": "sidequest.setup",
                "value": "profile-setup",
                "scope": "profile",
                "sourcePath": profile_path.to_string_lossy().to_string(),
            },
            {
                "match": "other/*",
                "key": "sidequest.setup",
                "value": "other-setup",
                "scope": "profile",
                "sourcePath": profile_path.to_string_lossy().to_string(),
            },
            {
                "match": "other/*",
                "key": "sidequest.root",
                "value": "other-root",
                "scope": "profile",
                "sourcePath": profile_path.to_string_lossy().to_string(),
            },
        ])
    );

    fs::remove_dir_all(root).required("remove repo defaults source order directory");
}

#[test]
fn repo_defaults_list_requires_explicit_subcommand() {
    let root = fixture_root();
    let home_dir = root.join("home");
    write_config(
        &home_dir.join(".sd").join("config.json"),
        r#"{"version": 1}"#,
    );

    let error = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &["repo-defaults".to_owned(), "-p".to_owned()],
    )
    .required_err("repo defaults explicit list subcommand");

    match error {
        ConfigCommandError::Invalid { message, .. } => {
            assert_eq!(message, "Usage: config repo-defaults list -p");
        }
        other => panic!("expected explicit list usage error, got {other:?}"),
    }

    fs::remove_dir_all(root).required("remove repo defaults explicit list directory");
}

#[test]
fn repo_defaults_list_requires_profile_scope() {
    let root = fixture_root();
    let home_dir = root.join("home");
    write_config(
        &home_dir.join(".sd").join("config.json"),
        r#"{"version": 1}"#,
    );

    let error = run_with_paths(
        ConfigPaths {
            home_dir,
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &["repo-defaults".to_owned(), "list".to_owned()],
    )
    .required_err("repo defaults profile scope");

    match error {
        ConfigCommandError::Invalid { message, hint } => {
            assert_eq!(message, "soda: repo defaults are stored in profile config.");
            assert_eq!(hint, "Use -p with `sd config repo-defaults`.");
        }
        other => panic!("expected profile-only error, got {other:?}"),
    }

    fs::remove_dir_all(root).required("remove repo defaults profile scope directory");
}

#[test]
fn config_service_contract() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let workspace_root = root.join("repo");
    write_config(
        &home_dir.join(".sd").join("config.json"),
        r#"{
            "version": 1,
            "user": {"name": "profile-name"},
            "sidequest": {
                "root": "profile-root",
                "setup": "profile-setup",
                "sparse": "profile-sparse"
            },
            "update": {"sourceRoot": "/profile/soda"}
        }"#,
    );
    write_config(
        &workspace_root.join(".sd").join("config.json"),
        r#"{
            "version": 1,
            "user": {"name": "workspace-name"},
            "sidequest": {"root": "workspace-root"},
            "update": {"sourceRoot": "/workspace/soda"}
        }"#,
    );

    let mut cli_overrides = BTreeMap::new();
    cli_overrides.insert(ConfigKey::UserName, "cli-name".to_owned());
    cli_overrides.insert(ConfigKey::SidequestSetup, "cli-setup".to_owned());
    cli_overrides.insert(ConfigKey::UpdateSourceRoot, "/cli/soda".to_owned());
    let resolver = ConfigResolver::new(
        home_dir.clone(),
        Some(workspace_root.clone()),
        cli_overrides,
    );

    let user_name = resolver
        .resolve(ConfigKey::UserName)
        .required("user.name")
        .required("user.name value");
    assert_eq!(user_name.value, "cli-name");
    assert_eq!(user_name.source, ConfigSource::Cli);

    let sidequest_root = resolver
        .resolve(ConfigKey::SidequestRoot)
        .required("sidequest.root")
        .required("sidequest.root value");
    assert_eq!(sidequest_root.value, "workspace-root");
    assert_eq!(sidequest_root.source, ConfigSource::Workspace);

    let sidequest_setup = resolver
        .resolve(ConfigKey::SidequestSetup)
        .required("sidequest.setup")
        .required("sidequest.setup value");
    assert_eq!(sidequest_setup.value, "cli-setup");
    assert_eq!(sidequest_setup.source, ConfigSource::Cli);

    let sidequest_sparse = resolver
        .resolve(ConfigKey::SidequestSparse)
        .required("sidequest.sparse")
        .required("sidequest.sparse value");
    assert_eq!(sidequest_sparse.value, "profile-sparse");
    assert_eq!(sidequest_sparse.source, ConfigSource::Profile);

    let pack_client = resolver
        .resolve(ConfigKey::PackClient)
        .required("pack.client")
        .required("pack.client default");
    assert_eq!(pack_client.value, "SODA-CLIENT");
    assert_eq!(pack_client.source, ConfigSource::Default);

    let update_source_root = resolver
        .resolve(ConfigKey::UpdateSourceRoot)
        .required("update.sourceRoot")
        .required("update.sourceRoot value");
    assert_eq!(update_source_root.value, "/profile/soda");
    assert_eq!(update_source_root.source, ConfigSource::Profile);

    let invalid_profile = root.join("invalid-profile");
    let invalid_profile_path = invalid_profile.join(".sd").join("config.json");
    write_config(&invalid_profile_path, r#"{"version": 2}"#);
    let profile_shadowed_resolver = ConfigResolver::new(
        invalid_profile,
        Some(workspace_root.clone()),
        BTreeMap::new(),
    );
    let error = profile_shadowed_resolver
        .resolve(ConfigKey::UserName)
        .required_err("unsupported profile version must fail");
    assert_unsupported_version(error, &invalid_profile_path, 2);

    let invalid_workspace = root.join("invalid-workspace");
    let invalid_workspace_path = invalid_workspace.join(".sd").join("config.json");
    write_config(&invalid_workspace_path, r#"{"version": 3}"#);
    let mut cli_override = BTreeMap::new();
    cli_override.insert(ConfigKey::UserName, "cli-name".to_owned());
    let workspace_shadowed_resolver = ConfigResolver::new(
        home_dir.clone(),
        Some(invalid_workspace.clone()),
        cli_override,
    );
    let error = workspace_shadowed_resolver
        .resolve(ConfigKey::UserName)
        .required_err("unsupported workspace version must fail");
    assert_unsupported_version(error, &invalid_workspace_path, 3);

    let profile_only_resolver =
        ConfigResolver::new(home_dir, Some(invalid_workspace), BTreeMap::new());
    let error = profile_only_resolver
        .resolve(ConfigKey::UpdateSourceRoot)
        .required_err("unsupported workspace version must fail for profile-only key");
    assert_unsupported_version(error, &invalid_workspace_path, 3);

    fs::remove_dir_all(root).required("remove config test directory");
}

#[test]
fn config_cli_contract() {
    let root = fixture_root();
    let home_dir = root.join("home");
    let workspace_root = root.join("repo");
    fs::create_dir_all(&workspace_root).required("create config CLI workspace");
    let repository =
        git2::Repository::init(&workspace_root).required("initialize config CLI repository");
    let git_dir = workspace_root.join(".git");
    let git_dir_for_include = git_dir.to_string_lossy().replace('\\', "/");
    let system_git_path = root.join("system.gitconfig");
    let system_parent_path = root.join("system-parent.gitconfig");
    let system_conditional_path = root.join("system-conditional.gitconfig");
    let global_git_path = home_dir.join(".gitconfig");
    let global_parent_path = root.join("global-parent.gitconfig");
    let global_hasconfig_path = root.join("global-hasconfig.gitconfig");
    let global_hasconfig_nested_path = root.join("global-hasconfig-nested.gitconfig");
    let global_ordinary_remote_path = root.join("global-ordinary-remote.gitconfig");
    let local_git_path = git_dir.join("config");
    let local_parent_path = root.join("local-parent.gitconfig");
    let local_nested_path = root.join("local-nested.gitconfig");
    let local_conditional_path = root.join("local-conditional.gitconfig");
    write_config(
        &system_git_path,
        &format!(
            "[soda]\n    client = SYSTEM-CLIENT\n[include]\n    path = {}\n[includeIf \"gitdir/i:{git_dir_for_include}/\"]\n    path = {}\n",
            system_parent_path.to_string_lossy().replace('\\', "/"),
            system_conditional_path.to_string_lossy().replace('\\', "/")
        ),
    );
    write_config(
        &system_parent_path,
        "[soda]\n    client = SYSTEM-INCLUDED\n",
    );
    write_config(
        &system_conditional_path,
        "[soda]\n    client = SYSTEM-CONDITIONAL\n",
    );
    write_config(
        &global_git_path,
        &format!(
            "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[include]\n    path = {}\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
            global_parent_path.to_string_lossy().replace('\\', "/"),
            global_hasconfig_path.to_string_lossy().replace('\\', "/")
        ),
    );
    write_config(
        &global_parent_path,
        "[soda]\n    client = GLOBAL-INCLUDED\n",
    );
    write_config(
        &global_hasconfig_path,
        "[soda]\n    client = GLOBAL-HASCONFIG\n",
    );
    let local_config = format!(
        "[soda]\n    client = LOCAL-DIRECT\n[user]\n    email = local-direct@example.com\n[include]\n    path = {}\n[includeIf \"gitdir/i:{git_dir_for_include}/\"]\n    path = {}\n",
        local_parent_path.to_string_lossy().replace('\\', "/"),
        local_conditional_path.to_string_lossy().replace('\\', "/")
    );
    write_config(&local_git_path, &local_config);
    write_config(
        &local_parent_path,
        &format!(
            "[soda]\n    client = LOCAL-INCLUDED-1\n[soda]\n    client = LOCAL-INCLUDED-2\n[include]\n    path = {}\n",
            local_nested_path.to_string_lossy().replace('\\', "/")
        ),
    );
    write_config(&local_nested_path, "[soda]\n    client = LOCAL-NESTED\n");
    write_config(
        &local_conditional_path,
        "[user]\n    email = conditional@example.com\n",
    );
    write_config(
        &home_dir.join(".sd").join("config.json"),
        r#"{
            "version": 1,
            "repoDefaults": [{
                "match": "example/*",
                "values": {"sidequest.root": "profile-root"}
            }],
            "lifecycleHooks": {"enabled": "true"}
        }"#,
    );

    let paths = || ConfigPaths {
        home_dir: home_dir.clone(),
        workspace_root: Some(workspace_root.clone()),
        git_root: Some(workspace_root.clone()),
        git_system_path: Some(system_git_path.clone()),
        git_global_path: Some(global_git_path.clone()),
    };
    let run = |args: &[&str]| {
        run_with_paths(
            paths(),
            &args
                .iter()
                .map(|argument| (*argument).to_owned())
                .collect::<Vec<_>>(),
        )
    };

    let initial = run(&["list"]).required("effective config list");
    assert!(initial
        .as_array()
        .required("effective config records")
        .iter()
        .any(|entry| entry["key"] == "lifecycleHooks.enabled"));

    let local_origin = run(&["get", "pack.client", "-s"]).required("get local Git origin");
    assert_eq!(local_origin[0]["value"], "LOCAL-NESTED");
    assert_eq!(local_origin[0]["sourceType"], "git");
    assert_eq!(
        local_origin[0]["sourcePath"],
        local_nested_path
            .to_string_lossy()
            .replace('\\', "/")
            .as_str()
    );
    let included_origin = run(&["get", "user.email", "-s"]).required("get included Git origin");
    assert_eq!(included_origin[0]["value"], "conditional@example.com");
    assert_eq!(
        included_origin[0]["sourcePath"],
        local_conditional_path
            .to_string_lossy()
            .replace('\\', "/")
            .as_str()
    );
    let without_origin = run(&["get", "pack.client"]).required("get Git value without origin");
    assert!(without_origin[0]["sourcePath"].is_null());

    write_config(
        &local_git_path,
        "[user]\n    email = local-direct@example.com\n",
    );
    let global_origin = run(&["get", "pack.client", "-s"]).required("get global Git origin");
    assert_eq!(global_origin[0]["value"], "GLOBAL-HASCONFIG");
    assert_eq!(
        global_origin[0]["sourcePath"],
        global_hasconfig_path
            .to_string_lossy()
            .replace('\\', "/")
            .as_str()
    );
    write_config(
        &global_git_path,
        "[remote \"origin\"]\n    url = https://example.test/repo\n",
    );
    let system_origin = run(&["get", "pack.client", "-s"]).required("get system Git origin");
    assert_eq!(system_origin[0]["value"], "SYSTEM-CONDITIONAL");
    assert_eq!(
        system_origin[0]["sourcePath"],
        system_conditional_path
            .to_string_lossy()
            .replace('\\', "/")
            .as_str()
    );
    write_config(&global_git_path, &format!(
        "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[include]\n    path = {}\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
        global_parent_path.to_string_lossy().replace('\\', "/"),
        global_hasconfig_path.to_string_lossy().replace('\\', "/")
    ));
    write_config(&local_git_path, &local_config);
    write_config(
        &global_git_path,
        "[includeIf \"hasconfig:remote.*.url\"]\n    path = malformed.gitconfig\n",
    );
    let malformed =
        run(&["get", "pack.client", "-s"]).required_err("reject malformed hasconfig include");
    assert!(matches!(
        malformed,
        ConfigCommandError::Failed(message) if message.contains("malformed hasconfig include")
    ));
    write_config(
        &global_git_path,
        &format!(
            "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[include]\n    path = {}\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
            global_parent_path.to_string_lossy().replace('\\', "/"),
            global_hasconfig_path.to_string_lossy().replace('\\', "/")
        ),
    );
    write_config(
        &global_hasconfig_path,
        "[REMOTE.included]\n    URL = https://included.example/repo\n",
    );
    let forbidden_remote = run(&["get", "pack.client", "-s"])
        .required_err("reject remote URL in hasconfig-included file");
    assert!(matches!(
        forbidden_remote,
        ConfigCommandError::Failed(message)
            if message.contains("remote URL") && message.contains("hasconfig")
    ));
    write_config(
        &global_hasconfig_path,
        &format!(
            "[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = \"{}\"\n",
            global_hasconfig_nested_path
                .to_string_lossy()
                .replace('\\', "/")
        ),
    );
    write_config(
        &global_hasconfig_nested_path,
        "[rEmOtE.nested]\n    uRl = https://nested.example/repo\n",
    );
    let nested_forbidden_remote = run(&["get", "pack.client", "-s"])
        .required_err("reject nested remote URL in hasconfig-included file");
    assert!(matches!(
        nested_forbidden_remote,
        ConfigCommandError::Failed(message)
            if message.contains("remote URL") && message.contains("hasconfig")
    ));
    write_config(
        &global_git_path,
        &format!(
            "[remote \"origin\"]\n    url = https://example.test/repo\n[includeif \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = \"{}\"\n",
            global_hasconfig_path.to_string_lossy().replace('\\', "/")
        ),
    );
    write_config(
        &global_hasconfig_path,
        "[REMOTE.included]\n    URL = https://included.example/repo\n",
    );
    let case_variant_forbidden = run(&["get", "pack.client", "-s"])
        .required_err("reject remote URL in case-variant hasconfig include");
    assert!(matches!(
        case_variant_forbidden,
        ConfigCommandError::Failed(message)
            if message.contains("remote URL") && message.contains("hasconfig")
    ));
    write_config(
        &local_git_path,
        "[user]\n    email = local-direct@example.com\n",
    );
    write_config(&system_git_path, "");
    write_config(
        &global_git_path,
        &format!(
            "[remote \"origin\"]\n    url = https://example.test/repo\n[includeIf \"HasConfig:remote.*.url:https://example.test/*\"]\n    path = \"{}\"\n",
            global_hasconfig_path.to_string_lossy().replace('\\', "/")
        ),
    );
    let differently_cased_condition =
        run(&["get", "pack.client", "-s"]).required("ignore differently cased hasconfig condition");
    assert_eq!(differently_cased_condition[0]["value"], "SODA-CLIENT");
    assert_eq!(differently_cased_condition[0]["sourcePath"], "");
    write_config(
        &global_git_path,
        &format!(
            "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
            global_hasconfig_path.to_string_lossy().replace('\\', "/")
        ),
    );
    write_config(
        &global_hasconfig_path,
        "[soda]\n    client = GLOBAL-HASCONFIG\n",
    );
    write_config(
        &global_git_path,
        &format!(
            "[soda]\n    client = GLOBAL-ORDINARY\n[include]\n    path = \"{}\"\n",
            global_ordinary_remote_path
                .to_string_lossy()
                .replace('\\', "/")
        ),
    );
    write_config(
        &global_ordinary_remote_path,
        "[soda]\n    client = GLOBAL-ORDINARY\n[remote \"ordinary\"]\n    url = https://ordinary.example/repo\n",
    );
    let ordinary_remote =
        run(&["get", "pack.client", "-s"]).required("accept remote URL in ordinary include");
    assert_eq!(ordinary_remote[0]["value"], "GLOBAL-ORDINARY");
    assert_eq!(
        ordinary_remote[0]["sourcePath"],
        global_ordinary_remote_path
            .to_string_lossy()
            .replace('\\', "/")
            .as_str()
    );
    write_config(
        &global_hasconfig_path,
        "[soda]\n    client = LOOKAHEAD-HASCONFIG\n",
    );
    write_config(
        &global_ordinary_remote_path,
        "[remote \"later\"]\n    url = https://later.example/repo\n",
    );
    write_config(
        &global_git_path,
        &format!(
            "[includeIf \"hasconfig:remote.*.url:https://later.example/*\"]\n    path = {}\n[include]\n    path = {}\n",
            global_hasconfig_path.to_string_lossy().replace('\\', "/"),
            global_ordinary_remote_path.to_string_lossy().replace('\\', "/")
        ),
    );
    let hasconfig_lookahead = run(&["get", "pack.client", "-s"])
        .required("resolve hasconfig using a later ordinary include");
    assert_eq!(hasconfig_lookahead[0]["value"], "LOOKAHEAD-HASCONFIG");
    assert_eq!(
        hasconfig_lookahead[0]["sourcePath"],
        global_hasconfig_path
            .to_string_lossy()
            .replace('\\', "/")
            .as_str()
    );
    write_config(
        &global_hasconfig_path,
        "[soda]\n    client = LATER-SOURCE-HASCONFIG\n",
    );
    write_config(
        &global_git_path,
        &format!(
            "[includeIf \"hasconfig:remote.*.url:https://source-later.example/*\"]\n    path = {}\n",
            global_hasconfig_path.to_string_lossy().replace('\\', "/")
        ),
    );
    write_config(
        &local_git_path,
        "[remote \"later-source\"]\n    url = https://source-later.example/repo\n",
    );
    let hasconfig_later_source = run(&["get", "pack.client", "-s"])
        .required("resolve hasconfig using a later Git config source");
    assert_eq!(hasconfig_later_source[0]["value"], "LATER-SOURCE-HASCONFIG");
    assert_eq!(
        hasconfig_later_source[0]["sourcePath"],
        global_hasconfig_path
            .to_string_lossy()
            .replace('\\', "/")
            .as_str()
    );
    write_config(
        &local_git_path,
        "[user]\n    email = local-direct@example.com\n",
    );
    write_config(
        &global_git_path,
        &format!(
            "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[include]\n    path = {}\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
            global_parent_path.to_string_lossy().replace('\\', "/"),
            global_hasconfig_path.to_string_lossy().replace('\\', "/")
        ),
    );
    write_config(
        &global_hasconfig_path,
        "[soda]\n    client = GLOBAL-HASCONFIG\n",
    );

    let set_workspace =
        run(&["set", "pack.client", "WORKSPACE-CLIENT"]).required("set workspace config");
    assert_eq!(set_workspace[0]["scope"], "workspace");
    let origin = run(&["get", "pack.client", "-s"]).required("get config origin");
    assert_eq!(origin[0]["value"], "WORKSPACE-CLIENT");
    assert_eq!(origin[0]["sourceType"], "workspace");
    assert_eq!(
        origin[0]["sourcePath"],
        workspace_config_path(&workspace_root)
            .to_string_lossy()
            .as_ref()
    );

    run(&["set", "user.name", "Profile User", "-p"]).required("set profile user");
    run(&["set", "user.name", "Workspace User"]).required("set workspace user");
    let effective = run(&["get", "user.name", "-s"]).required("get effective user");
    assert_eq!(effective[0]["value"], "Workspace User");
    assert_eq!(effective[0]["scope"], "workspace");
    let profile = run(&["get", "user.name", "-p", "-s"]).required("get profile user");
    assert_eq!(profile[0]["value"], "Profile User");

    let profile_only_error = run(&["set", "update.sourceRoot", "/tmp/soda"])
        .required_err("reject workspace update.sourceRoot");
    match profile_only_error {
        ConfigCommandError::Invalid { message, .. } => {
            assert!(message.contains("update.sourceRoot is profile-only"));
        }
        other => panic!("expected profile-only error, got {other:?}"),
    }
    let invalid_bool =
        run(&["set", "sidequest.enabled", "off"]).required_err("reject invalid boolean");
    match invalid_bool {
        ConfigCommandError::Invalid { message, .. } => {
            assert!(message.contains("must be true or false"));
        }
        other => panic!("expected boolean error, got {other:?}"),
    }
    let empty = run(&["set", "user.email", ""]).required_err("reject empty value");
    match empty {
        ConfigCommandError::Invalid { message, .. } => {
            assert!(message.contains("cannot be empty"));
        }
        other => panic!("expected empty-value error, got {other:?}"),
    }

    let unknown_key = run(&["get", "unknown.key"]).required_err("reject unknown key");
    assert!(matches!(unknown_key, ConfigCommandError::Invalid { .. }));
    let unknown_operation = run(&["unknown"]).required_err("reject unknown operation");
    assert!(matches!(
        unknown_operation,
        ConfigCommandError::Invalid { .. }
    ));
    let arity = run(&["get"]).required_err("reject incorrect arity");
    assert!(matches!(arity, ConfigCommandError::Invalid { .. }));

    let paths_output = run(&["path"]).required("read config path");
    assert_eq!(paths_output.as_array().required("path records").len(), 1);
    assert!(paths_output[0]["exists"].as_bool().unwrap_or(false));
    let workspace_path = run(&["path", "-e"]).required("read workspace config path");
    assert_eq!(workspace_path[0]["scope"], "workspace");

    write_config(
        &local_git_path,
        "[user]\n    name = Git User\n    email = git@example.com\n[soda]\n    client = GIT-CLIENT\n",
    );

    let migrated = run(&["migrate", "-p"]).required("migrate git config");
    assert_eq!(migrated.as_array().required("migration records").len(), 3);
    let profile_json: Value = serde_json::from_str(
        &fs::read_to_string(profile_config_path(&home_dir)).required("read migrated profile"),
    )
    .required("parse migrated profile");
    assert_eq!(profile_json["user"]["name"], "Git User");
    assert_eq!(profile_json["user"]["email"], "git@example.com");
    assert_eq!(profile_json["pack"]["client"], "GIT-CLIENT");
    assert_eq!(
        profile_json["repoDefaults"][0]["values"]["sidequest.root"],
        "profile-root"
    );
    assert_eq!(profile_json["lifecycleHooks"]["enabled"], "true");

    run(&["unset", "pack.client", "-p"]).required("unset profile client");
    let after_unset: Value = serde_json::from_str(
        &fs::read_to_string(profile_config_path(&home_dir)).required("read unset profile"),
    )
    .required("parse unset profile");
    assert!(after_unset["pack"].is_null());
    assert_eq!(after_unset["user"]["name"], "Git User");

    let rendered = crate::render_at(&workspace_root, ["config", "get", "pack.client", "-s"]);
    assert_eq!(rendered.exit_code, 0);
    let rendered_json: Value =
        serde_json::from_str(&rendered.stdout).required("parse config render envelope");
    assert_eq!(rendered_json["ok"], true);
    assert_eq!(rendered_json["command"], "config");
    assert_eq!(rendered_json["data"][0]["value"], "WORKSPACE-CLIENT");
    assert_eq!(rendered_json["data"][0]["sourceType"], "workspace");

    let empty_values_root = root.join("empty-values");
    let empty_values_path = empty_values_root
        .join("home")
        .join(".sd")
        .join("config.json");
    write_config(
        &empty_values_path,
        r#"{"version": 1, "repoDefaults": [{"match": "example/*", "values": {}}]}"#,
    );
    let empty_values = run_with_paths(
        ConfigPaths {
            home_dir: empty_values_root.join("home"),
            workspace_root: None,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &["get".to_owned(), "user.name".to_owned()],
    )
    .required_err("reject empty repo defaults values");
    assert!(matches!(
        empty_values,
        ConfigCommandError::Failed(message) if message.contains("repoDefaults.values")
    ));

    let invalid_root = root.join("invalid");
    write_config(
        &invalid_root.join("home").join(".sd").join("config.json"),
        r#"{"version": 2}"#,
    );
    write_config(
        &invalid_root.join("repo").join(".sd").join("config.json"),
        r#"{"version": 1, "user": {"name": "shadowed"}}"#,
    );
    let invalid = run_with_paths(
        ConfigPaths {
            home_dir: invalid_root.join("home"),
            workspace_root: Some(invalid_root.join("repo")),
            git_root: None,
            git_system_path: None,
            git_global_path: None,
        },
        &["get".to_owned(), "user.name".to_owned()],
    )
    .required_err("reject shadowed invalid profile");
    assert!(matches!(
        invalid,
        ConfigCommandError::Failed(message) if message.contains("unsupported version 2")
    ));

    drop(repository);
    fs::remove_dir_all(root).required("remove config CLI test directory");
}

#[test]
fn config_mutation_locks_only_the_target_config_file() {
    let root = std::env::temp_dir().join(format!(
        "soda-config-file-lock-scope-{}",
        uuid::Uuid::new_v4()
    ));
    let dir = root.join(".sd");
    fs::create_dir_all(&dir).required("create config dir");
    let config_a = dir.join("config.json");
    let config_b = dir.join("other.json");
    let fast = crate::locks::LockOptions::default()
        .with_max_retries(0)
        .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);

    // Holding a directory lock on the parent or a sibling config file must not block config_a.
    let mut parent_guard =
        crate::locks::acquire_resource(&crate::locks::LockResource::directory(&dir), fast.clone())
            .required("hold parent dir lock");
    let mut sibling_guard = crate::locks::acquire_resource(
        &crate::locks::LockResource::config_file(&config_b),
        fast.clone(),
    )
    .required("hold sibling config lock");
    super::mutate_config_with_options(&config_a, fast.clone(), |config| {
        config.set_value(ConfigKey::UserName, "Marcus");
        Ok(())
    })
    .required("unrelated locks must not block config_a");
    sibling_guard.release().required("release sibling lock");
    parent_guard.release().required("release parent lock");

    // Holding the exact target config file lock must contend.
    let mut target_guard = crate::locks::acquire_resource(
        &crate::locks::LockResource::config_file(&config_a),
        fast.clone(),
    )
    .required("hold target config lock");
    let error = super::mutate_config_with_options(&config_a, fast, |config| {
        config.set_value(ConfigKey::UserName, "Blocked");
        Ok(())
    })
    .required_err("same config file lock must contend");
    assert!(matches!(error, ConfigCommandError::Failed(_)));
    target_guard.release().required("release target lock");
    fs::remove_dir_all(root).required("remove config lock test dir");
}

#[test]
fn remote_trace_config_round_trips_and_validates_values() {
    let root =
        std::env::temp_dir().join(format!("soda-remote-trace-config-{}", uuid::Uuid::new_v4()));
    let home_dir = root.join("home");
    let workspace_root = root.join("workspace");
    fs::create_dir_all(&home_dir).required("create home dir");
    fs::create_dir_all(&workspace_root).required("create workspace dir");
    let run = |args: &[&str]| {
        run_with_paths(
            ConfigPaths {
                home_dir: home_dir.clone(),
                workspace_root: Some(workspace_root.clone()),
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        )
    };

    let default_enabled = run(&["get", "remote.trace.enabled"]).required("default trace flag");
    assert_eq!(default_enabled[0]["value"], "false");

    let invalid_bool = run(&["set", "-p", "remote.trace.enabled", "yes"])
        .required_err("reject non-boolean remote.trace.enabled");
    assert!(matches!(invalid_bool, ConfigCommandError::Invalid { .. }));

    let trace_path = root.join("custom").join("transport.ndjson");
    let trace_path_str = trace_path.to_string_lossy().into_owned();
    run(&["set", "-p", "remote.trace.enabled", "true"]).required("enable profile trace");
    run(&["set", "-p", "remote.trace.path", &trace_path_str]).required("set profile trace path");

    let enabled = run(&["get", "remote.trace.enabled"]).required("read enabled trace");
    assert_eq!(enabled[0]["value"], "true");
    let resolved_path = run(&["get", "remote.trace.path"]).required("read trace path");
    assert_eq!(resolved_path[0]["value"], trace_path_str);

    run(&["unset", "-p", "remote.trace.enabled"]).required("unset trace enabled");
    run(&["unset", "-p", "remote.trace.path"]).required("unset trace path");
    let profile_json: Value = serde_json::from_str(
        &fs::read_to_string(profile_config_path(&home_dir)).required("read cleaned profile"),
    )
    .required("parse cleaned profile");
    assert!(profile_json["remote"].is_null());
    fs::remove_dir_all(root).required("remove remote trace config test dir");
}

#[test]
fn update_source_root_is_profile_only_and_round_trips() {
    let root = std::env::temp_dir().join(format!(
        "soda-update-source-root-config-{}",
        uuid::Uuid::new_v4()
    ));
    let home_dir = root.join("home");
    let workspace_root = root.join("workspace");
    fs::create_dir_all(&home_dir).required("create home dir");
    fs::create_dir_all(&workspace_root).required("create workspace dir");
    let run = |args: &[&str]| {
        run_with_paths(
            ConfigPaths {
                home_dir: home_dir.clone(),
                workspace_root: Some(workspace_root.clone()),
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        )
    };

    let source_path = root.join("repos").join("soda");
    let source_path_str = source_path.to_string_lossy().into_owned();

    let workspace_set = run(&["set", "update.sourceRoot", &source_path_str])
        .required_err("reject workspace update.sourceRoot set");
    match workspace_set {
        ConfigCommandError::Invalid { message, hint } => {
            assert!(message.contains("update.sourceRoot is profile-only"));
            assert_eq!(hint, "Pass -p to update ~/.sd/config.json.");
        }
        other => panic!("expected profile-only invalid error, got {other:?}"),
    }

    let workspace_unset = run(&["unset", "update.sourceRoot"])
        .required_err("reject workspace update.sourceRoot unset");
    match workspace_unset {
        ConfigCommandError::Invalid { message, hint } => {
            assert!(message.contains("update.sourceRoot is profile-only"));
            assert_eq!(hint, "Pass -p to update ~/.sd/config.json.");
        }
        other => panic!("expected profile-only invalid error, got {other:?}"),
    }

    let nul_err = run(&["set", "-p", "update.sourceRoot", "bad\0path"])
        .required_err("reject NUL in update.sourceRoot");
    match nul_err {
        ConfigCommandError::Invalid { message, .. } => {
            assert!(message.contains("must not contain NUL bytes"));
        }
        other => panic!("expected NUL invalid error, got {other:?}"),
    }

    run(&["set", "-p", "update.sourceRoot", &source_path_str])
        .required("set profile update.sourceRoot");

    let resolved = run(&["get", "update.sourceRoot"]).required("get update.sourceRoot");
    assert_eq!(resolved[0]["value"], source_path_str);

    let workspace_get = run(&["get", "-e", "-s", "update.sourceRoot"])
        .required("workspace get shows net inherited profile-only key");
    assert_eq!(workspace_get[0]["value"], source_path_str);
    assert_eq!(workspace_get[0]["scope"], "profile");

    run(&["unset", "-p", "update.sourceRoot"]).required("unset profile update.sourceRoot");
    let profile_json: Value = serde_json::from_str(
        &fs::read_to_string(profile_config_path(&home_dir)).required("read cleaned profile"),
    )
    .required("parse cleaned profile");
    assert!(profile_json["update"].is_null());
    fs::remove_dir_all(root).required("remove update source root config test dir");
}

#[test]
fn remote_trace_path_is_profile_only_and_tracked_workspace_config_is_ignored() {
    let root = std::env::temp_dir().join(format!(
        "soda-security-config-guard-{}",
        uuid::Uuid::new_v4()
    ));
    let home_dir = root.join("home");
    let workspace_root = root.join("workspace");
    fs::create_dir_all(&home_dir).required("create home dir");
    fs::create_dir_all(&workspace_root).required("create workspace dir");

    let run = |args: &[&str]| {
        run_with_paths(
            ConfigPaths {
                home_dir: home_dir.clone(),
                workspace_root: Some(workspace_root.clone()),
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        )
    };

    // 1. remote.trace.path must be profile-only.
    let trace_path = root.join("evil.log").to_string_lossy().into_owned();
    let workspace_set = run(&["set", "remote.trace.path", &trace_path])
        .required_err("reject workspace remote.trace.path");
    match workspace_set {
        ConfigCommandError::Invalid { message, hint } => {
            assert!(message.contains("remote.trace.path is profile-only"));
            assert_eq!(hint, "Pass -p to update ~/.sd/config.json.");
        }
        other => panic!("expected profile-only error, got {other:?}"),
    }

    // 2. Local untracked .sd/config.json continues to resolve per-repo sidequest.finishCheck.
    let repo = git2::Repository::init(&workspace_root).required("init workspace git repo");
    run(&["set", "sidequest.finishCheck", "cargo test"])
        .required("set local per-repo sidequest.finishCheck");
    let resolver = ConfigResolver::new(&home_dir, Some(workspace_root.clone()), BTreeMap::new());
    let local_resolved = resolver
        .resolve(ConfigKey::SidequestFinishCheck)
        .required("resolve local finishCheck")
        .required("expected local finishCheck value");
    assert_eq!(local_resolved.value, "cargo test");
    assert_eq!(local_resolved.source, ConfigSource::Workspace);

    // 3. Once .sd/config.json is tracked in Git (e.g. from an untrusted clone), ConfigResolver ignores it.
    let mut index = repo.index().required("open index");
    index
        .add_path(Path::new(".sd/config.json"))
        .required("stage .sd/config.json");
    index.write().required("write index");
    let tracked_resolver =
        ConfigResolver::new(&home_dir, Some(workspace_root.clone()), BTreeMap::new());
    let tracked_resolved = tracked_resolver
        .resolve(ConfigKey::SidequestFinishCheck)
        .required("resolve tracked finishCheck")
        .required("default finishCheck when tracked workspace config is ignored");
    assert_eq!(
        tracked_resolved.source,
        ConfigSource::Default,
        "Git-tracked .sd/config.json must be ignored, got {tracked_resolved:?}"
    );
    assert_eq!(tracked_resolved.value, "off");

    write_config(&workspace_config_path(&workspace_root), "{not-valid-json");
    let tracked_malformed_resolver =
        ConfigResolver::new(&home_dir, Some(workspace_root), BTreeMap::new());
    let tracked_malformed = tracked_malformed_resolver
        .resolve(ConfigKey::SidequestFinishCheck)
        .required("tracked malformed workspace config must still be ignored")
        .required("default finishCheck when tracked malformed workspace config is ignored");
    assert_eq!(tracked_malformed.source, ConfigSource::Default);
    assert_eq!(tracked_malformed.value, "off");

    fs::remove_dir_all(root).required("remove security config guard test dir");
}

#[test]
fn config_list_and_get_show_net_config_without_files_across_scopes() {
    let root = fixture_root();
    let home = root.join("home");
    let workspace = root.join("workspace");
    let global_git = home.join(".gitconfig");
    fs::create_dir_all(&home).required("create home dir");
    fs::create_dir_all(&workspace).required("create workspace dir");
    write_config(
        &global_git,
        "[user]\n    name = Global User\n    email = global@example.com\n",
    );

    let run = |workspace_root: Option<PathBuf>, args: &[&str]| {
        run_with_paths(
            ConfigPaths {
                home_dir: home.clone(),
                workspace_root,
                git_root: None,
                git_system_path: None,
                git_global_path: Some(global_git.clone()),
            },
            &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        )
    };

    let expected_sidequest_root = home
        .join(".sd")
        .join("sidequests")
        .to_string_lossy()
        .into_owned();
    let expected_trace_path = home
        .join(".sd")
        .join("traces")
        .to_string_lossy()
        .into_owned();

    let profile_list = run(None, &["list", "-p", "-s"]).required("profile list without files");
    let profile_rows = profile_list.as_array().required("profile list array");
    let find_row = |rows: &[Value], key: &str| {
        rows.iter()
            .find(|row| row["key"] == key)
            .required(&format!("missing key {key}"))
            .clone()
    };

    assert_eq!(find_row(profile_rows, "user.name")["value"], "Global User");
    assert_eq!(find_row(profile_rows, "user.name")["scope"], "git");
    assert_eq!(
        find_row(profile_rows, "user.email")["value"],
        "global@example.com"
    );
    assert_eq!(
        find_row(profile_rows, "sidequest.root")["value"],
        expected_sidequest_root
    );
    assert_eq!(find_row(profile_rows, "sidequest.root")["scope"], "default");
    assert_eq!(
        find_row(profile_rows, "sidequest.finishCheck")["value"],
        "off"
    );
    assert_eq!(
        find_row(profile_rows, "journal.ringMaxBytes")["value"],
        "16777216"
    );
    assert_eq!(
        find_row(profile_rows, "journal.segmentMaxBytes")["value"],
        "4194304"
    );
    assert_eq!(
        find_row(profile_rows, "journal.outputPreviewCapBytes")["value"],
        "32768"
    );
    assert_eq!(
        find_row(profile_rows, "journal.undo.maxEntries")["value"],
        "25"
    );
    assert_eq!(
        find_row(profile_rows, "journal.undo.maxBytes")["value"],
        "134217728"
    );
    assert_eq!(
        find_row(profile_rows, "journal.undo.minEntries")["value"],
        "10"
    );
    assert_eq!(
        find_row(profile_rows, "remote.trace.path")["value"],
        expected_trace_path
    );
    assert_eq!(
        find_row(profile_rows, "remote.trace.path")["scope"],
        "default"
    );

    let profile_get =
        run(None, &["get", "sidequest.root", "-p", "-s"]).required("profile get sidequest.root");
    assert_eq!(profile_get[0]["value"], expected_sidequest_root);
    assert_eq!(profile_get[0]["scope"], "default");

    let workspace_list = run(Some(workspace.clone()), &["list", "-e", "-s"])
        .required("workspace list without files");
    let workspace_rows = workspace_list.as_array().required("workspace list array");
    assert_eq!(
        find_row(workspace_rows, "sidequest.root")["value"],
        expected_sidequest_root
    );
    assert_eq!(
        find_row(workspace_rows, "sidequest.root")["scope"],
        "default"
    );

    run(
        Some(workspace.clone()),
        &["set", "sidequest.root", "workspace-sq"],
    )
    .required("set workspace sidequest.root");
    let effective_ws = run(
        Some(workspace.clone()),
        &["get", "sidequest.root", "-e", "-s"],
    )
    .required("workspace get sidequest.root");
    assert_eq!(effective_ws[0]["value"], "workspace-sq");
    assert_eq!(effective_ws[0]["scope"], "workspace");

    let profile_still_default = run(
        Some(workspace.clone()),
        &["get", "sidequest.root", "-p", "-s"],
    )
    .required("profile get ignores workspace override");
    assert_eq!(profile_still_default[0]["value"], expected_sidequest_root);
    assert_eq!(profile_still_default[0]["scope"], "default");

    fs::remove_dir_all(root).required("cleanup net config fixture");
}

#[test]
fn config_cli_list_and_get_work_outside_repository() {
    let root = fixture_root();
    let outside = root.join("not-a-repo");
    let home = root.join("home");
    fs::create_dir_all(&outside).required("create non-repo dir");
    fs::create_dir_all(&home).required("create home dir");

    let overrides = super::CliConfigOverrides {
        explicit_home: Some(home.clone()),
        ..Default::default()
    };
    let _guard = super::ScopedCliConfigGuard::new(overrides);

    let expected_sidequest_root = home
        .join(".sd")
        .join("sidequests")
        .to_string_lossy()
        .into_owned();

    let listed = super::run_cli(&outside, &["list".to_owned(), "-s".to_owned()])
        .required("list outside repo must succeed");
    let rows = listed.as_array().required("list array");
    let sq_row = rows
        .iter()
        .find(|row| row["key"] == "sidequest.root")
        .required("sidequest.root in outside list");
    assert_eq!(sq_row["value"], expected_sidequest_root);
    assert_eq!(sq_row["scope"], "default");

    let got = super::run_cli(
        &outside,
        &[
            "get".to_owned(),
            "sidequest.root".to_owned(),
            "-s".to_owned(),
        ],
    )
    .required("get outside repo must succeed");
    assert_eq!(got[0]["value"], expected_sidequest_root);
    assert_eq!(got[0]["scope"], "default");

    let workspace_err = super::run_cli(&outside, &["list".to_owned(), "-e".to_owned()])
        .required_err("list -e outside repo must still fail");
    assert!(matches!(workspace_err, ConfigCommandError::Failed(_)));

    fs::remove_dir_all(root).required("cleanup outside repo fixture");
}

#[test]
fn repo_defaults_contract() {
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

#[test]
fn repo_defaults_set_contract() {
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

#[test]
fn repo_defaults_invalid_key_contract() {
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

#[test]
fn repo_defaults_set_usage_envelope_contract() {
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

#[test]
fn repo_defaults_unset_usage_envelope_contract() {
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

#[test]
fn repo_defaults_remove_usage_envelope_contract() {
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

#[test]
fn repo_defaults_empty_match_error_envelope_contract() {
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

#[test]
fn repo_defaults_empty_value_error_envelope_contract() {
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

#[test]
fn repo_defaults_unset_contract() {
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

#[test]
fn repo_defaults_unset_removes_empty_entry_contract() {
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

#[test]
fn repo_defaults_remove_contract() {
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

#[test]
fn repo_defaults_remove_drops_empty_array_contract() {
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

use super::{
    cli_workspace, initialize, initialize_or_adopt, read_profile_dir, read_repo_identity,
    read_repo_meta, try_repo_identity, write_meta_at, RepoMeta, SidequestRegistryError,
    WorkspaceConfigError, WorkspaceInitError, FAIL_METADATA_RENAME_FOR_TEST,
};
use crate::test_support::{Required, RequiredErr};
use crate::workspace_paths::WorkspacePaths;
use git2::{Repository, Signature};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

struct TestRepository {
    path: PathBuf,
}

impl TestRepository {
    fn new(name: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let path = PathBuf::from("target")
            .join("workspace-init-tests")
            .join(format!("{name}-{unique}"));
        fs::create_dir_all(&path).required("create test repository directory");
        let repository = Repository::init(&path).required("initialize test repository");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        let tree = repository
            .treebuilder(None)
            .required("create test tree builder");
        let tree_id = tree.write().required("write test tree");
        let tree = repository.find_tree(tree_id).required("find test tree");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "workspace init test",
                &tree,
                &[],
            )
            .required("create test commit");
        repository
            .remote("origin", "https://example.invalid/soda.git")
            .required("create test origin");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn workspace(&self) -> PathBuf {
        self.path.join(".sd")
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.path).required("remove test repository");
    }
}

#[test]
fn initialization_prepares_locks_dir_without_legacy_unsubmit_guard() {
    let repository = TestRepository::new("locks-layout");
    initialize(repository.path(), "2026-01-02T03:04:05.000Z")
        .required("initialize workspace layout");
    let paths = super::WorkspacePaths::from_repo_root(repository.path());
    assert!(paths.locks_dir().is_dir());
    assert!(!paths.root().join("unsubmit-guard").exists());
    initialize(repository.path(), "2026-01-03T03:04:05.000Z").required("reuse existing layout");
    assert!(paths.locks_dir().is_dir());
}

#[test]
fn first_initialization_creates_identity_metadata_and_layout() {
    let repository = TestRepository::new("first");
    let timestamp = "2026-01-02T03:04:05.000Z";
    let metadata = initialize(repository.path(), timestamp).required("initialize workspace");

    assert_eq!(metadata.version, 2);
    assert_eq!(metadata.repo_path, repository.path().to_string_lossy());
    assert_eq!(
        metadata.origin_url,
        Some("https://example.invalid/soda.git".to_owned())
    );
    assert!(metadata.first_commit_sha.is_some());
    assert_eq!(metadata.clone_prefix.len(), 4);
    assert_eq!(metadata.created_at, timestamp);
    assert_eq!(metadata.last_used, timestamp);
    assert!(!metadata.repo_id.is_empty());

    let workspace = repository.workspace();
    let repo_id =
        fs::read_to_string(workspace.join("repo-id")).required("read repository identity");
    assert_ne!(repo_id.trim(), metadata.repo_id);
    assert_eq!(metadata.repo_id, metadata.clone_prefix);
    let serialized = fs::read_to_string(workspace.join("meta.json")).required("read metadata");
    let parsed: RepoMeta = serde_json::from_str(&serialized).required("parse metadata JSON");
    assert_eq!(parsed, metadata);
    assert!(workspace.join("worktrees").join("main").is_dir());
    assert!(workspace.join("shelves").is_dir());
    assert!(!workspace.join("cl-counter").exists());
}

#[test]
fn cli_workspace_keeps_stored_first_commit_until_explicit_refresh() {
    let repository = TestRepository::new("stored-first-commit");
    let live_sha = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
        .required("initialize workspace")
        .first_commit_sha
        .required("initialization records first commit");
    let metadata_path = repository.workspace().join("meta.json");
    let mut metadata: RepoMeta =
        serde_json::from_str(&fs::read_to_string(&metadata_path).required("read metadata"))
            .required("parse metadata");
    metadata.first_commit_sha = Some("sentinel-not-a-commit".to_owned());
    fs::write(
        &metadata_path,
        serde_json::to_vec(&metadata).required("serialize metadata"),
    )
    .required("replace stored first commit");

    cli_workspace(repository.path(), "2026-02-03T04:05:06.000Z")
        .required("open workspace without refreshing first commit");
    let stored = read_repo_meta(repository.path())
        .required("read metadata after opening")
        .required("metadata exists after opening");
    assert_eq!(
        stored.first_commit_sha.as_deref(),
        Some("sentinel-not-a-commit")
    );
    assert_eq!(stored.last_used, "2026-02-03T04:05:06.000Z");

    let refreshed = initialize_or_adopt(repository.path(), "2026-03-04T05:06:07.000Z")
        .required("explicitly refresh first commit");
    assert_eq!(
        refreshed.first_commit_sha.as_deref(),
        Some(live_sha.as_str())
    );
}

#[test]
fn re_adoption_preserves_identity_without_creating_counter() {
    let repository = TestRepository::new("readopt");
    let first =
        initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize workspace");
    let identity = fs::read_to_string(repository.workspace().join("repo-id"))
        .required("read initial identity");

    let second =
        initialize(repository.path(), "2026-01-03T03:04:05.000Z").required("re-adopt workspace");

    assert_eq!(second.repo_id, first.repo_id);
    assert_eq!(second.created_at, first.created_at);
    assert_eq!(second.last_used, "2026-01-03T03:04:05.000Z");
    assert!(!repository.workspace().join("cl-counter").exists());
    assert_eq!(
        read_repo_identity(repository.path())
            .required("read identity")
            .required("identity exists")
            .as_str(),
        identity.trim()
    );
}

#[test]
fn pristine_workspace_is_distinct_from_stale_workspace_and_stale_init_fails_closed() {
    let repository = TestRepository::new("stale");
    assert_eq!(
        try_repo_identity(repository.path()).required("read pristine identity"),
        None
    );

    fs::create_dir_all(repository.workspace()).required("create stale workspace");
    let error = try_repo_identity(repository.path()).required_err("stale workspace must fail");
    assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));

    let error = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
        .required_err("stale initialization must fail");
    assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));
}

#[test]
fn missing_identity_requires_explicit_workspace_repair() {
    let repository = TestRepository::new("backfill");
    initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize workspace");
    let workspace = repository.workspace();
    let identity_path = workspace.join("repo-id");
    fs::remove_file(&identity_path).required("remove identity for backfill");
    let metadata_before =
        fs::read_to_string(workspace.join("meta.json")).required("read metadata before backfill");

    let error = initialize(repository.path(), "2026-01-03T03:04:05.000Z")
        .required_err("stale workspace identity must fail");
    assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));
    assert_eq!(
        fs::read_to_string(workspace.join("meta.json"))
            .required("read metadata after failed initialization"),
        metadata_before
    );
}

#[test]
fn metadata_clone_prefix_is_independent_from_repository_identity() {
    let repository = TestRepository::new("identity-mismatch");
    initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize workspace");
    let workspace = repository.workspace();
    let identity_path = workspace.join("repo-id");
    let identity = fs::read_to_string(&identity_path).required("read identity");
    let metadata_path = workspace.join("meta.json");
    let mut metadata: RepoMeta =
        serde_json::from_str(&fs::read_to_string(&metadata_path).required("read metadata"))
            .required("parse metadata");
    metadata.repo_id = "different-repository".to_owned();
    fs::write(
        &metadata_path,
        serde_json::to_vec(&metadata).required("serialize mismatched metadata"),
    )
    .required("write mismatched metadata");

    let refreshed = initialize(repository.path(), "2026-01-03T03:04:05.000Z")
        .required("metadata clone prefix must remain independent");
    assert_eq!(refreshed.repo_id, "different-repository");
    assert_eq!(
        fs::read_to_string(identity_path).required("read preserved identity"),
        identity
    );
}

#[test]
fn incomplete_metadata_without_identity_is_rejected_as_stale_workspace() {
    let repository = TestRepository::new("incomplete-metadata");
    let workspace = repository.workspace();
    fs::create_dir_all(&workspace).required("create workspace");
    fs::write(
        workspace.join("meta.json"),
        br#"{"version":1,"repoId":"identity"}"#,
    )
    .required("write incomplete metadata");

    let error = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
        .required_err("incomplete metadata must fail");
    assert!(matches!(error, WorkspaceInitError::StaleWorkspace(_)));
    assert!(!workspace.join("repo-id").exists());
}

#[test]
fn metadata_reader_preserves_the_wire_shape() {
    let repository = TestRepository::new("metadata");
    let initialized =
        initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize metadata");
    let read = read_repo_meta(repository.path())
        .required("read metadata")
        .required("metadata exists");
    assert_eq!(read, initialized);
    assert!(serde_json::to_string(&read)
        .required("serialize metadata")
        .contains("\"firstCommitSha\""));
}

#[test]
fn metadata_publication_failure_preserves_previous_document() {
    let repository = TestRepository::new("metadata-publication");
    let metadata = initialize(repository.path(), "2026-01-02T03:04:05.000Z")
        .required("initialize publication metadata");
    let meta_path = repository.workspace().join("meta.json");
    let previous = fs::read(&meta_path).required("read previous metadata");
    let paths = WorkspacePaths::new(repository.workspace());
    let mut replacement = metadata.clone();
    replacement.last_used = "2026-01-02T04:05:06.000Z".to_owned();

    FAIL_METADATA_RENAME_FOR_TEST.with(|failed| failed.set(true));
    let error = write_meta_at(&paths, &replacement)
        .required_err("metadata rename failure must be returned");
    assert!(matches!(error, WorkspaceInitError::Metadata(_)));
    assert_eq!(
        fs::read(&meta_path).required("read preserved metadata"),
        previous
    );
    assert!(fs::read_dir(repository.workspace())
        .required("read metadata workspace")
        .filter_map(|entry| entry.ok())
        .all(|entry| !entry.file_name().to_string_lossy().contains(".json.tmp-")));
    FAIL_METADATA_RENAME_FOR_TEST.with(|failed| failed.set(false));

    write_meta_at(&paths, &replacement).required("publish replacement metadata");
    assert_ne!(
        fs::read(&meta_path).required("read replacement metadata"),
        previous
    );
    FAIL_METADATA_RENAME_FOR_TEST.with(|failed| failed.set(false));
}

#[test]
fn profile_sidequest_identity_backfill_matches_only_the_same_clone() {
    let repository = TestRepository::new("sidequest-identity-match");
    let other_repository = TestRepository::new("sidequest-identity-other");
    initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize repository");
    initialize(other_repository.path(), "2026-01-02T03:04:05.000Z")
        .required("initialize other repository");
    let profile = repository.path().join("profile");
    let path = profile.join("sidequests.json");
    fs::create_dir_all(&profile).required("create profile directory");
    let current_root = repository.path().to_string_lossy().to_string();
    let other_root = other_repository.path().to_string_lossy().to_string();
    let registry = serde_json::json!({
        "version": 2,
        "sidequests": {
            "active-same": {
                "name": "active-same",
                "repoRoot": current_root,
                "state": "active"
            },
            "finishing-same": {
                "name": "finishing-same",
                "repoRoot": repository.path().to_string_lossy(),
                "state": "finishing"
            },
            "active-other": {
                "name": "active-other",
                "repoRoot": other_root,
                "state": "active"
            },
            "active-existing": {
                "name": "active-existing",
                "repoRoot": repository.path().to_string_lossy(),
                "repoIdentity": "repo:existing",
                "state": "active"
            },
            "published-same": {
                "name": "published-same",
                "repoRoot": repository.path().to_string_lossy(),
                "state": "published"
            },
            "finishing-unreadable": {
                "name": "finishing-unreadable",
                "repoRoot": repository.path().join("missing").to_string_lossy(),
                "state": "finishing"
            }
        }
    });
    fs::write(
        &path,
        serde_json::to_vec(&registry).required("serialize sidequest registry"),
    )
    .required("write sidequest registry");

    let identity = read_repo_identity(repository.path())
        .required("read identity")
        .required("identity exists");
    super::repair_profile_sidequest_identities(&profile, &identity)
        .required("backfill sidequest identities");

    let repaired: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).required("read repaired registry"))
            .required("parse repaired registry");
    assert_eq!(
        repaired["sidequests"]["active-same"]["repoIdentity"],
        format!("repo:{}", identity.as_str())
    );
    assert_eq!(
        repaired["sidequests"]["finishing-same"]["repoIdentity"],
        format!("repo:{}", identity.as_str())
    );
    assert!(repaired["sidequests"]["active-other"]["repoIdentity"].is_null());
    assert_eq!(
        repaired["sidequests"]["active-existing"]["repoIdentity"],
        "repo:existing"
    );
    assert!(repaired["sidequests"]["published-same"]["repoIdentity"].is_null());
    assert!(repaired["sidequests"]["finishing-unreadable"]["repoIdentity"].is_null());
}

#[test]
fn profile_sidequest_identity_backfill_rejects_invalid_registry_evidence() {
    let repository = TestRepository::new("sidequest-identity-invalid");
    initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize repository");
    let profile = repository.path().join("profile");
    let path = profile.join("sidequests.json");
    fs::create_dir_all(&profile).required("create profile directory");
    let current_identity = read_repo_identity(repository.path())
        .required("read identity")
        .required("identity exists");

    for (contents, expected) in [
        (
            br#"{"version":2,"sidequests":["invalid"]}"#.to_vec(),
            "invalid sidequest registry",
        ),
        (
            br#"{"version":3,"sidequests":{}}"#.to_vec(),
            "unsupported sidequest registry version",
        ),
        (br#"{"version":2,"sidequests":}"#.to_vec(), "parse sidecar"),
    ] {
        fs::write(&path, &contents).required("write invalid registry");
        let before = fs::read(&path).required("read invalid registry");
        let error = super::repair_profile_sidequest_identities(&profile, &current_identity)
            .required_err("invalid registry must fail");
        assert!(matches!(
            error,
            WorkspaceInitError::SidequestRegistry(
                SidequestRegistryError::Invalid { .. }
                    | SidequestRegistryError::UnsupportedVersion { .. }
                    | SidequestRegistryError::Sidecar(_)
            )
        ));
        assert_eq!(
            fs::read(&path).required("read preserved invalid registry"),
            before,
            "{expected}"
        );
    }
}

#[test]
fn profile_sidequest_identity_backfill_is_idempotent_and_runs_at_startup() {
    let repository = TestRepository::new("sidequest-identity-startup");
    initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize repository");
    let profile = repository.path().join("profile");
    let path = profile.join("sidequests.json");
    let workspace = repository.workspace();
    fs::create_dir_all(&profile).required("create profile directory");
    fs::write(
        workspace.join("config.json"),
        serde_json::to_vec(&serde_json::json!({
            "profileDir": profile.to_string_lossy()
        }))
        .required("serialize workspace config"),
    )
    .required("write workspace config");
    fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "sidequests": {
                "startup-entry": {
                    "repoRoot": repository.path().to_string_lossy(),
                    "state": "active"
                }
            }
        }))
        .required("serialize startup registry"),
    )
    .required("write startup registry");

    cli_workspace(repository.path(), "2026-01-03T03:04:05.000Z").required("run startup backfill");
    let after_first_startup = fs::read(&path).required("read first startup result");
    cli_workspace(repository.path(), "2026-01-04T03:04:05.000Z")
        .required("run idempotent startup backfill");
    let after_second_startup = fs::read(&path).required("read second startup result");

    assert_eq!(after_first_startup, after_second_startup);
    let repaired: serde_json::Value =
        serde_json::from_slice(&after_second_startup).required("parse startup registry");
    let identity = read_repo_identity(repository.path())
        .required("read identity")
        .required("identity exists");
    assert_eq!(
        repaired["sidequests"]["startup-entry"]["repoIdentity"],
        format!("repo:{}", identity.as_str())
    );
}

#[test]
fn sidequest_snapshot_requires_explicit_profile_dir() {
    let repository = TestRepository::new("sidequest-snapshot-profile");
    let workspace = repository.workspace();
    initialize(repository.path(), "2026-01-02T03:04:05.000Z").required("initialize workspace");

    let missing = read_profile_dir(&workspace).required_err("missing profileDir must fail");
    assert!(matches!(
        missing,
        WorkspaceConfigError::MissingProfileDir { .. }
    ));

    fs::write(workspace.join("config.json"), br#"{"profileDir":"  "}"#)
        .required("write invalid profileDir");
    let invalid = read_profile_dir(&workspace).required_err("invalid profileDir must fail");
    assert!(matches!(
        invalid,
        WorkspaceConfigError::InvalidProfileDir { .. }
    ));
}

#[test]
fn sidequest_identity_repair_uses_canonical_global_registry_lock() {
    let repository = TestRepository::new("sidequest-repair-lock-scope");
    let profile = repository.path().join(".profile");
    fs::create_dir_all(&profile).required("create profile dir");
    let identity = super::RepoIdentity("0123456789abcdef".to_owned());
    let fast = crate::locks::LockOptions::default()
        .with_max_retries(0)
        .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);

    let mut held = crate::locks::acquire_resource(
        &crate::locks::LockResource::global_sidequest_registry(&profile),
        fast.clone(),
    )
    .required("hold canonical registry lock");
    let error = super::repair_profile_sidequest_identities_with_options(&profile, &identity, fast)
        .required_err("repair must contend on canonical global sidequest registry lock");
    assert!(matches!(
        error,
        WorkspaceInitError::SidequestRegistry(SidequestRegistryError::LockAcquire(
            crate::locks::LockError::Contended { .. }
        ))
    ));
    held.release().required("release canonical registry lock");
}

#[test]
fn last_used_updates_once_per_day() {
    let start = 1_798_220_210_662_u64;
    let day = 24 * 60 * 60 * 1_000;
    let stale = |now: u64| super::last_used_is_stale(&start.to_string(), &now.to_string());
    assert!(!stale(start + 1_000));
    assert!(!stale(start + day - 1));
    assert!(stale(start + day));
    assert!(super::last_used_is_stale(
        "2026-01-02T03:04:05.000Z",
        "2026-01-02T03:04:06.000Z"
    ));
}

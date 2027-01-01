use super::*;
use crate::test_support::{Required, RequiredErr};
use git2::{Repository, Signature};
use std::ffi::OsStr;

struct TestRepository {
    root: PathBuf,
}

impl TestRepository {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("soda-interlock-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create test repository directory");
        Repository::init(&root).required("initialize test repository");
        Self { root }
    }
}

impl Drop for TestRepository {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).required("remove test repository directory");
    }
}

fn no_prior_managed_hooks(repository: &TestRepository) -> WorkspacePaths {
    let workspace = WorkspacePaths::from_repo_root(&repository.root);
    let hooks = workspace.git_interlock_hooks_dir();
    fs::create_dir_all(&hooks).required("create TypeScript no-prior hooks");
    for (name, verb, guidance) in REQUIRED_HOOKS {
        write_managed_hook(&hooks, name, &hook_body(verb, guidance))
            .required("write exact managed hook");
    }
    set_effective_hooks_path(&repository.root, &slash_path(&hooks))
        .required("configure no-prior managed hooks");
    workspace
}

#[test]
fn healthy_no_prior_managed_hooks_require_doctor_migration_without_provenance() {
    let repository = TestRepository::new();
    let workspace = no_prior_managed_hooks(&repository);
    let config =
        fs::read(repository.root.join(".git").join("config")).required("capture configured hooks");

    let err = inspect_git_interlock(&repository.root)
        .required_err("provenance-less legacy hooks must fail in normal inspect");
    assert!(
        err.to_string().contains("sd doctor fix"),
        "error should name `sd doctor fix`, got: {err}"
    );
    let ensure_err = ensure_git_interlock(&repository.root)
        .required_err("provenance-less legacy hooks must fail in normal ensure");
    assert!(
        ensure_err.to_string().contains("sd doctor fix"),
        "error should name `sd doctor fix`, got: {ensure_err}"
    );
    assert_eq!(
        fs::read(repository.root.join(".git").join("config")).required("read preserved config"),
        config
    );
    assert!(
        !workspace.git_interlock_meta_path().exists(),
        "normal inspection must not silently write provenance"
    );

    let legacy = inspect_legacy_interlock_for_doctor(
        &GitRepository::discover(&repository.root).required("discover fixture"),
    )
    .required("doctor inspects legacy provenance-less hooks");
    assert!(legacy.legacy_hooks_dir.is_some());
    let actions = migrate_legacy_interlock_for_doctor(&repository.root)
        .required("doctor migrates provenance-less legacy hooks");
    assert!(!actions.is_empty());
    assert!(workspace.git_interlock_meta_path().is_file());

    let inspection =
        inspect_git_interlock(&repository.root).required("inspect migrated native installation");
    assert_eq!(inspection.status, GitInterlockStatus::Healthy);
    assert!(inspection.is_managed);
}

#[test]
fn legacy_disabled_marker_is_rejected_outside_doctor_and_migrated_by_doctor() {
    let repository = TestRepository::new();
    install_git_interlock(&repository.root).required("install managed hooks");
    let workspace = WorkspacePaths::from_repo_root(&repository.root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    let legacy_marker = hooks_dir.join(".disabled");
    fs::write(&legacy_marker, "legacy reason\n").required("write legacy .disabled marker");

    let inspect_err = inspect_git_interlock(&repository.root)
        .required_err("normal inspect must reject .disabled");
    assert!(inspect_err.to_string().contains("sd doctor fix"));
    let dev_err = inspect_developer_git_interlock(&repository.root)
        .required_err("developer inspect must reject .disabled");
    assert!(dev_err.to_string().contains("sd doctor fix"));
    let enable_err = enable_developer_git_interlock(&repository.root)
        .required_err("developer enable must not silently delete .disabled");
    assert!(enable_err.to_string().contains("sd doctor fix"));
    let disable_err = disable_developer_git_interlock(&repository.root, "new reason")
        .required_err("developer disable must not silently delete .disabled");
    assert!(disable_err.to_string().contains("sd doctor fix"));
    assert!(
        legacy_marker.is_file(),
        "normal commands must leave .disabled untouched"
    );

    let legacy = inspect_legacy_interlock_for_doctor(
        &GitRepository::discover(&repository.root).required("discover fixture"),
    )
    .required("doctor detects legacy .disabled marker");
    assert!(legacy.legacy_disabled_marker);
    let actions = migrate_legacy_interlock_for_doctor(&repository.root)
        .required("doctor migrates .disabled marker");
    assert!(!actions.is_empty());
    assert!(!legacy_marker.exists());
    assert!(hooks_dir.join(".developer-disabled").is_file());

    let dev = inspect_developer_git_interlock(&repository.root)
        .required("developer inspect succeeds after migration");
    assert!(dev.disabled);
    assert_eq!(dev.reason.as_deref(), Some("legacy reason"));
}

#[test]
fn no_prior_healthy_use_does_not_authorize_provenance_loss_repair() {
    for damage in ["missing-hook", "stale-hook", "prior-pointer"] {
        let repository = TestRepository::new();
        let workspace = no_prior_managed_hooks(&repository);
        let hooks = workspace.git_interlock_hooks_dir();
        match damage {
            "missing-hook" => fs::remove_file(hooks.join("pre-push")),
            "stale-hook" => fs::write(hooks.join("pre-push"), b"stale\n"),
            _ => fs::write(hooks.join("prior.path"), b"prior-hooks\n"),
        }
        .required("prepare installation requiring ownership history");
        let config = fs::read(repository.root.join(".git").join("config"))
            .required("capture damaged installation config");
        let error = ensure_git_interlock(&repository.root)
            .expect_err("damaged no-provenance installation must refuse");
        assert!(error
            .to_string()
            .contains("missing Git interlock provenance"));
        assert_eq!(
            fs::read(repository.root.join(".git").join("config"))
                .required("read preserved damaged config"),
            config,
            "{damage}"
        );
    }
    let repository = TestRepository::new();
    no_prior_managed_hooks(&repository);
    assert!(install_git_interlock(&repository.root)
        .expect_err("explicit repair still needs provenance")
        .to_string()
        .contains("missing Git interlock provenance"));

    let repository = TestRepository::new();
    let workspace = no_prior_managed_hooks(&repository);
    fs::write(
        workspace
            .git_interlock_hooks_dir()
            .join(".developer-disabled"),
        b"explicit bypass",
    )
    .required("record developer bypass without provenance");
    let disabled = ensure_git_interlock(&repository.root)
        .required("preserve explicit developer bypass without provenance");
    assert_eq!(disabled.status, GitInterlockStatus::DeveloperDisabled);
    assert!(disabled.developer_disabled);
    assert_eq!(
        fs::read(
            workspace
                .git_interlock_hooks_dir()
                .join(".developer-disabled"),
        )
        .required("read preserved developer bypass"),
        b"explicit bypass"
    );
}

#[test]
fn healthy_use_validates_existing_provenance_and_dispatch_ownership() {
    for damage in ["malformed", "token", "pointer", "directory"] {
        let repository = TestRepository::new();
        let installed =
            install_git_interlock(&repository.root).required("install authenticated hooks");
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let path = workspace.git_interlock_meta_path();
        let original = fs::read(&path).required("capture authentic record");
        match damage {
            "malformed" => fs::write(&path, b"{malformed").required("damage record"),
            "token" => {
                let mut value: serde_json::Value =
                    serde_json::from_slice(&original).required("parse authentic record");
                value["restorationToken"] = serde_json::json!("tampered");
                fs::write(
                    &path,
                    serde_json::to_vec(&value).required("serialize tampered record"),
                )
                .required("write tampered record");
            }
            "pointer" => fs::write(
                installed.hooks_dir.join("prior.path"),
                b"redirected-hooks\n",
            )
            .required("redirect dispatch pointer"),
            _ => {
                fs::remove_file(&path).required("remove record");
                fs::create_dir(&path).required("replace record with directory");
            }
        }
        assert!(ensure_git_interlock(&repository.root).is_err(), "{damage}");
        if damage == "directory" {
            fs::remove_dir(&path).required("remove invalid directory");
        }
        if damage == "pointer" {
            fs::remove_file(installed.hooks_dir.join("prior.path"))
                .required("restore original no-prior dispatch");
        }
        fs::write(&path, &original).required("restore authentic record");
        assert_eq!(
            ensure_git_interlock(&repository.root)
                .required("reuse restored authenticated installation")
                .status,
            GitInterlockStatus::Healthy
        );
        assert_eq!(
            fs::read(&path).required("read retained authentic record"),
            original
        );
    }
}

fn legacy_hook_metadata(root: &Path, prior: &str) -> serde_json::Value {
    let managed = WorkspacePaths::from_repo_root(root).git_interlock_hooks_dir();
    serde_json::json!({
        "version": 1,
        "priorHooksPath": prior,
        "resolvedHooksPath": slash_path(&root.join(prior)),
        "scope": "install-adopt-prior-hooks",
        "generation": 1,
        "capturedAt": "2026-10-07T00:00:00Z",
        "currentConfig": slash_path(&managed),
        "restorationToken": "",
    })
}

fn sign_legacy_hook_metadata(metadata: &mut serde_json::Value) {
    let generation = metadata["generation"].to_string();
    let values = [
        metadata["priorHooksPath"]
            .as_str()
            .required("legacy prior path"),
        metadata["resolvedHooksPath"]
            .as_str()
            .required("legacy resolved path"),
        metadata["scope"].as_str().required("legacy scope"),
        &generation,
        metadata["capturedAt"]
            .as_str()
            .required("legacy capture time"),
        metadata["currentConfig"]
            .as_str()
            .required("legacy current config"),
    ];
    let bytes = Sha256::digest(values.join("\0").as_bytes());
    metadata["restorationToken"] = serde_json::json!(bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>());
}

#[test]
fn legacy_hooks_require_doctor_migration_and_preserve_meaningful_path_spaces() {
    let repository = TestRepository::new();
    let workspace = WorkspacePaths::from_repo_root(&repository.root);
    let prior = " prior-hooks";
    let prior_dir = repository.root.join(prior);
    fs::create_dir_all(&prior_dir).required("create prior hook directory");
    let hook = prior_dir.join("post-commit");
    fs::write(&hook, "fixture hook\n").required("write prior hook");
    fs::create_dir_all(workspace.git_interlock_hooks_dir()).required("create managed directory");
    let mut metadata = legacy_hook_metadata(&repository.root, prior);
    sign_legacy_hook_metadata(&mut metadata);
    let bytes = serde_json::to_vec_pretty(&metadata).required("serialize legacy metadata");
    fs::write(workspace.git_interlock_meta_path(), &bytes).required("write legacy metadata");
    let native = GitRepository::discover(&repository.root).required("discover fixture");
    native
        .set_local_config_value("core.hooksPath", prior)
        .required("configure prior hooks");

    let install_err = install_git_interlock(&repository.root)
        .required_err("normal install must reject legacy provenance");
    assert!(install_err.to_string().contains("sd doctor fix"));
    let lifecycle_err = crate::hook_protocol::lifecycle_hook_path(&repository.root, "post-commit")
        .required_err("lifecycle hook path must reject legacy provenance");
    assert!(lifecycle_err.contains("sd doctor fix"));
    assert_eq!(
        fs::read(workspace.git_interlock_meta_path()).required("read preserved legacy bytes"),
        bytes
    );

    let legacy = inspect_legacy_interlock_for_doctor(
        &GitRepository::discover(&repository.root).required("discover fixture"),
    )
    .required("doctor detects legacy provenance");
    assert!(legacy.legacy_provenance);
    let actions = migrate_legacy_interlock_for_doctor(&repository.root)
        .required("doctor migrates legacy provenance");
    assert!(!actions.is_empty());

    install_git_interlock(&repository.root).required("adopt migrated spaced path");
    assert_eq!(
        crate::hook_protocol::lifecycle_hook_path(&repository.root, "post-commit")
            .required("resolve migrated hook"),
        Some(hook),
    );
    uninstall_git_interlock(&repository.root).required("restore spaced prior path");
    assert_eq!(
        native
            .local_config_value("core.hooksPath")
            .required("read restored hooks"),
        Some(prior.to_owned()),
    );
}

#[test]
fn native_provenance_prior_paths_preserve_meaningful_spaces() {
    let repository = TestRepository::new();
    install_git_interlock(&repository.root).required("capture native provenance");
    let workspace = WorkspacePaths::from_repo_root(&repository.root);
    let mut metadata =
        crate::interlock_meta::read_interlock_meta(&workspace.git_interlock_meta_path())
            .required("read native provenance");
    metadata.prior_hooks_path = " prior-hooks ".to_owned();
    metadata.restoration_token = restoration_token(
        &metadata.prior_hooks_path,
        &metadata.resolved_managed_path,
        &metadata.scope,
        metadata.generation,
        &metadata.captured_at,
        &metadata.current_config,
    );
    assert!(valid_metadata(
        &metadata,
        &repository.root,
        &workspace.git_interlock_hooks_dir(),
    ));
    assert_eq!(
        provenance_prior_path(&metadata, &repository.root),
        repository.root.join(" prior-hooks "),
    );
}

#[test]
fn native_hook_resolution_reports_self_referential_prior_hooks() {
    let repository = TestRepository::new();
    install_git_interlock(&repository.root).required("install cycle fixture interlock");
    let workspace = WorkspacePaths::from_repo_root(&repository.root);
    let mut metadata = read_interlock_provenance(&workspace.git_interlock_meta_path())
        .required("read cycle fixture provenance");
    metadata.prior_hooks_path = slash_path(&workspace.git_interlock_hooks_dir());
    metadata.restoration_token = restoration_token(
        &metadata.prior_hooks_path,
        &metadata.resolved_managed_path,
        &metadata.scope,
        metadata.generation,
        &metadata.captured_at,
        &metadata.current_config,
    );
    write_interlock_meta(&workspace.git_interlock_meta_path(), &metadata)
        .required("write authenticated cycle fixture");
    fs::write(
        metadata.resolved_managed_path.join("prior.path"),
        format!("{}\n", metadata.prior_hooks_path),
    )
    .required("write authenticated cycle pointer");
    let result = crate::hook_protocol::run_guard_hook_result(
        &repository.root,
        "pre-commit",
        Vec::<String>::new(),
        Vec::new(),
    )
    .required("cycle error result");
    assert_eq!(
        result.outcome,
        crate::hook_protocol::HookOutcome::SpawnError
    );
    assert!(
        result
            .error
            .as_deref()
            .is_some_and(|error| error.contains("cyclic Git interlock")),
        "expected authenticated cycle detection, got {:?}",
        result.error
    );
}

#[test]
fn native_hook_provenance_accepts_repository_root_separator_variants() {
    let repository = TestRepository::new();
    let hooks = repository.root.join(".git").join("hooks");
    fs::create_dir_all(&hooks).required("create native hooks directory");
    let hook = hooks.join("post-commit");
    fs::write(&hook, "fixture hook\n").required("write native lifecycle hook");
    install_git_interlock(&repository.root).required("capture native provenance");
    let alternate_root = PathBuf::from(format!(
        "{}{sep}",
        repository.root.display(),
        sep = std::path::MAIN_SEPARATOR
    ));
    let resolved = crate::hook_protocol::lifecycle_hook_path(&alternate_root, "post-commit")
        .required("resolve native provenance with trailing root separator")
        .required("expected resolved post-commit hook path");
    assert!(
        paths_equal(&resolved, &hook),
        "resolved hook path mismatch: observed={}, expected={}",
        resolved.display(),
        hook.display()
    );
}

fn moved_managed_repository() -> (TestRepository, PathBuf) {
    let mut repository = TestRepository::new();
    let prior = repository.root.join("prior hooks");
    fs::create_dir(&prior).required("create prior hooks");
    set_effective_hooks_path(&repository.root, "prior hooks").required("configure prior hooks");
    let installed =
        install_git_interlock(&repository.root).required("install provenance before moving");
    let gen_name = installed
        .hooks_dir
        .file_name()
        .required("active generation directory name")
        .to_os_string();
    let moved = repository.root.with_extension("moved");
    fs::rename(&repository.root, &moved).required("move adopted repository");
    let moved_gen = WorkspacePaths::from_repo_root(&moved)
        .git_interlock_hooks_dir()
        .join(gen_name);
    repository.root = moved;
    (repository, moved_gen)
}

#[test]
fn moved_hook_relocation_preserves_state_on_authentication_or_guard_failure() {
    for case in ["token", "pointer", "guard", "disabled"] {
        let (repository, active_hooks) = moved_managed_repository();
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        match case {
            "token" => {
                let mut metadata = crate::interlock_meta::read_interlock_meta(
                    &workspace.git_interlock_meta_path(),
                )
                .required("read captured metadata");
                metadata.restoration_token = "invalid token".to_owned();
                write_interlock_meta(&workspace.git_interlock_meta_path(), &metadata)
                    .required("corrupt captured token");
            }
            "pointer" => fs::write(active_hooks.join("prior.path"), "different prior hooks\n")
                .required("change captured prior pointer"),
            "guard" => fs::write(active_hooks.join("pre-commit"), "changed guard\n")
                .required("change managed guard"),
            "disabled" => fs::write(
                workspace
                    .git_interlock_hooks_dir()
                    .join(".developer-disabled"),
                "developer choice\n",
            )
            .required("disable managed hooks"),
            _ => unreachable!("known fixture case"),
        }
        let paths = [
            workspace.git_interlock_meta_path(),
            active_hooks.join("prior.path"),
            repository.root.join(".git").join("config"),
            active_hooks.join("pre-commit"),
        ];
        let before = paths
            .each_ref()
            .map(|path| fs::read(path).required("capture hook state"));
        let result = relocate_git_interlock(&repository.root);
        if case == "token" {
            assert!(!result.required("leave unauthenticated provenance for diagnosis"));
        } else {
            let expected = match case {
                "pointer" => "managed prior-hook pointer does not match",
                "guard" => "managed guard is not intact for relocation",
                "disabled" => "developer-disabled hooks cannot be relocated",
                _ => unreachable!("known refusal case"),
            };
            let error = result.unwrap_err().to_string();
            assert!(error.contains(expected), "{case}: {error}");
        }
        assert_eq!(
            paths
                .each_ref()
                .map(|path| fs::read(path).required("read retained hook state")),
            before,
            "{case}",
        );
    }
}

#[test]
fn moved_hook_relocation_restores_provenance_when_git_configuration_is_locked() {
    let (repository, active_hooks) = moved_managed_repository();
    let workspace = WorkspacePaths::from_repo_root(&repository.root);
    let paths = [
        workspace.git_interlock_meta_path(),
        active_hooks.join("prior.path"),
        repository.root.join(".git").join("config"),
    ];
    let before = paths
        .each_ref()
        .map(|path| fs::read(path).required("capture hook state"));
    fs::write(repository.root.join(".git").join("config.lock"), b"")
        .required("hold Git config writer lock");
    let error = relocate_git_interlock(&repository.root).unwrap_err();
    assert!(error.to_string().contains("lock"), "{error}");
    assert_eq!(
        paths
            .each_ref()
            .map(|path| fs::read(path).required("read restored hook state")),
        before,
    );
}

#[test]
fn invalid_hook_provenance_retains_managed_config_and_reports_hook_failure() {
    for case in [
        "token",
        "prior-binding",
        "managed-binding",
        "native-root",
        "malformed",
    ] {
        let repository = TestRepository::new();
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let managed = workspace.git_interlock_hooks_dir();
        fs::create_dir_all(&managed).required("create managed directory");
        let mut metadata = legacy_hook_metadata(&repository.root, "prior-hooks");
        match case {
            "prior-binding" => {
                metadata["resolvedHooksPath"] =
                    serde_json::json!(slash_path(&repository.root.join("other-hooks")))
            }
            "managed-binding" => {
                metadata["currentConfig"] =
                    serde_json::json!(slash_path(&repository.root.join("other-managed-hooks")))
            }
            "native-root" => metadata["repositoryRoot"] = serde_json::json!(repository.root),
            _ => {}
        }
        sign_legacy_hook_metadata(&mut metadata);
        if case == "token" {
            metadata["restorationToken"] = serde_json::json!("tampered");
        }
        let bytes = if case == "malformed" {
            b"{malformed".to_vec()
        } else {
            serde_json::to_vec(&metadata).required("serialize invalid metadata")
        };
        fs::write(workspace.git_interlock_meta_path(), &bytes).required("write invalid metadata");
        let native = GitRepository::discover(&repository.root).required("discover fixture");
        let configured = slash_path(&managed);
        native
            .set_local_config_value("core.hooksPath", &configured)
            .required("configure managed hooks");
        let result = uninstall_git_interlock(&repository.root).required("retain managed hook path");
        assert_eq!(
            result.retained_configured_hooks_path,
            Some(PathBuf::from(&configured)),
            "{case}"
        );
        assert_eq!(
            native
                .local_config_value("core.hooksPath")
                .required("read retained config"),
            Some(configured),
            "{case}",
        );
        for result in [
            crate::hook_protocol::run_guard_hook_result(
                &repository.root,
                "pre-commit",
                Vec::<String>::new(),
                Vec::new(),
            ),
            crate::hook_protocol::run_lifecycle_hook(
                &repository.root,
                "post-commit",
                Vec::<String>::new(),
                false,
                false,
            ),
        ] {
            let result = result.required("report invalid hook provenance");
            assert_eq!(
                result.outcome,
                crate::hook_protocol::HookOutcome::SpawnError,
                "{case}"
            );
            assert!(
                result.error.as_ref().is_some_and(|error| !error.is_empty()),
                "{case}"
            );
        }
        assert_eq!(
            fs::read(workspace.git_interlock_meta_path()).required("read preserved metadata"),
            bytes,
            "{case}"
        );
    }
}

#[test]
fn inspect_git_interlock_reports_healthy_managed_hooks() {
    let repository = TestRepository::new();

    let installed = install_git_interlock(&repository.root).required("install git interlock");
    assert_eq!(installed.status, GitInterlockStatus::Healthy);
    assert!(installed.healthy);
    assert!(installed.is_managed);
    assert_eq!(installed.missing_hooks, Vec::<String>::new());
    assert_eq!(installed.stale_hooks, Vec::<String>::new());
    assert!(installed
        .hooks
        .iter()
        .all(|hook| hook.exists && hook.matches));

    let inspected = inspect_git_interlock(&repository.root).required("inspect git interlock");
    assert_eq!(inspected, installed);
}

#[test]
fn inspect_git_interlock_reports_and_repairs_drift() {
    let repository = TestRepository::new();
    let installed =
        install_git_interlock(&repository.root).required("install initial git interlock");
    let mut config = Repository::open(&repository.root)
        .required("open drift test repository")
        .config()
        .required("open drift test config");
    config
        .set_str("core.hooksPath", "custom-hooks")
        .required("steal git hooks path");

    let stolen = inspect_git_interlock(&repository.root).required("inspect stolen hooks path");
    assert_eq!(stolen.status, GitInterlockStatus::UserOwnedHooksPath);
    assert!(!stolen.healthy);
    assert_eq!(
        stolen.configured_hooks_path,
        Some(PathBuf::from("custom-hooks"))
    );

    let repaired = install_git_interlock(&repository.root).required("repair stolen hooks path");
    assert_eq!(repaired.status, GitInterlockStatus::Healthy);
    assert!(repaired.healthy);
    assert_eq!(repaired.hooks_dir, installed.hooks_dir);

    fs::remove_file(repaired.hooks_dir.join("pre-push"))
        .required("remove managed hook for drift test");
    let missing = inspect_git_interlock(&repository.root).required("inspect missing hook");
    assert_eq!(missing.status, GitInterlockStatus::MissingStaleManagedHooks);
    assert_eq!(missing.missing_hooks, vec!["pre-push".to_owned()]);

    let restored = install_git_interlock(&repository.root).required("restore missing managed hook");
    assert_eq!(restored.status, GitInterlockStatus::Healthy);
    assert!(restored
        .hooks
        .iter()
        .all(|hook| hook.exists && hook.matches));
}

#[test]
fn developer_git_interlock_bypass_is_explicit_and_reversible() {
    let repository = TestRepository::new();
    install_git_interlock(&repository.root).required("install bypass test interlock");

    let disabled = disable_developer_git_interlock(&repository.root, "local hook debugging")
        .required("disable developer git interlock");
    assert!(disabled.disabled);
    assert_eq!(disabled.reason.as_deref(), Some("local hook debugging"));
    let inspection = inspect_git_interlock(&repository.root).required("inspect disabled interlock");
    assert_eq!(inspection.status, GitInterlockStatus::DeveloperDisabled);
    assert!(inspection.developer_disabled);
    assert_eq!(
        inspection.developer_disabled_reason.as_deref(),
        Some("local hook debugging")
    );

    let enabled =
        enable_developer_git_interlock(&repository.root).required("enable developer interlock");
    assert!(!enabled.disabled);
    let restored = inspect_git_interlock(&repository.root).required("inspect restored interlock");
    assert_eq!(restored.status, GitInterlockStatus::Healthy);
    assert!(!restored.developer_disabled);
}

fn run_git(root: &Path, args: &[&str]) -> crate::owned_process::ProcessOutput {
    let mut owned_args = vec![
        "-c".to_owned(),
        "user.name=Soda Test".to_owned(),
        "-c".to_owned(),
        "user.email=soda-test@example.invalid".to_owned(),
    ];
    owned_args.extend(args.iter().map(|arg| (*arg).to_owned()));
    crate::owned_process::run_process(
        OsStr::new("git"),
        &owned_args,
        root,
        crate::owned_process::DEFAULT_TIMEOUT,
        false,
    )
}

#[test]
fn managed_hooks_block_raw_git_commit_and_push_with_command_guidance() {
    let repository = TestRepository::new();
    let git_repository = Repository::open(&repository.root).required("open raw git repository");
    let signature = Signature::now("Soda Test", "soda-test@example.invalid")
        .required("create raw git test signature");
    let tree = git_repository
        .treebuilder(None)
        .required("create raw git test tree builder")
        .write()
        .required("write raw git test tree");
    git_repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "raw git guard base",
            &git_repository
                .find_tree(tree)
                .required("find raw git test tree"),
            &[],
        )
        .required("create raw git guard base commit");

    let remote_name = format!(
        "{}-remote",
        repository
            .root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("soda-interlock-raw-git")
    );
    let remote_root = repository
        .root
        .parent()
        .required("find raw git test parent")
        .join(remote_name);
    if remote_root.exists() {
        fs::remove_dir_all(&remote_root).required("remove stale raw git remote");
    }
    let remote = Repository::init_bare(&remote_root).required("initialize raw git remote");
    git_repository
        .remote(
            "origin",
            remote_root.to_str().required("render raw git remote path"),
        )
        .required("configure raw git remote");
    install_git_interlock(&repository.root).required("install raw git guard interlock");

    let commit = run_git(
        &repository.root,
        &["commit", "--allow-empty", "-m", "blocked"],
    );
    let commit_output = format!(
        "{}{}",
        String::from_utf8_lossy(&commit.stdout),
        String::from_utf8_lossy(&commit.stderr)
    );
    assert_ne!(commit.status, 0);
    assert!(
        commit_output.contains("raw git commit blocked"),
        "{commit_output}"
    );
    assert_eq!(
        git_repository
            .head()
            .required("read raw git head")
            .peel_to_commit()
            .required("read raw git commit")
            .message(),
        Ok("raw git guard base")
    );

    let disabled = disable_developer_git_interlock(&repository.root, "raw git debugging")
        .required("disable raw git interlock for bypass");
    assert!(disabled.disabled);
    assert_eq!(disabled.reason.as_deref(), Some("raw git debugging"));
    let bypassed_commit = run_git(
        &repository.root,
        &["commit", "--allow-empty", "-m", "bypassed"],
    );
    assert!(
        bypassed_commit.status == 0,
        "{}{}",
        String::from_utf8_lossy(&bypassed_commit.stdout),
        String::from_utf8_lossy(&bypassed_commit.stderr)
    );
    enable_developer_git_interlock(&repository.root).required("re-enable raw git interlock");

    let push = run_git(
        &repository.root,
        &["push", "origin", "HEAD:refs/heads/main"],
    );
    let push_output = format!(
        "{}{}",
        String::from_utf8_lossy(&push.stdout),
        String::from_utf8_lossy(&push.stderr)
    );
    assert_ne!(push.status, 0);
    assert!(
        push_output.contains("raw git push blocked"),
        "{push_output}"
    );
    assert!(remote.find_reference("refs/heads/main").is_err());

    disable_developer_git_interlock(&repository.root, "raw git push debugging")
        .required("disable raw git interlock for push bypass");
    let bypassed_push = run_git(
        &repository.root,
        &["push", "origin", "HEAD:refs/heads/main"],
    );
    assert!(
        bypassed_push.status == 0,
        "{}{}",
        String::from_utf8_lossy(&bypassed_push.stdout),
        String::from_utf8_lossy(&bypassed_push.stderr)
    );
    enable_developer_git_interlock(&repository.root)
        .required("restore raw git interlock after push bypass");

    fs::remove_dir_all(remote_root).required("remove raw git remote");
}

fn find_posix_shell() -> PathBuf {
    #[cfg(windows)]
    {
        let probe = crate::owned_process::run_process(
            OsStr::new("git"),
            &["--exec-path".to_owned()],
            &std::env::temp_dir(),
            crate::owned_process::DEFAULT_TIMEOUT,
            false,
        );
        if probe.status == 0 {
            let exec_path = PathBuf::from(String::from_utf8_lossy(&probe.stdout).trim());
            for candidate in [
                exec_path.join("../../bin/sh.exe"),
                exec_path.join("../../../bin/sh.exe"),
                exec_path.join("../../../usr/bin/sh.exe"),
            ] {
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        PathBuf::from("sh.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("sh")
    }
}

#[test]
fn concurrent_managed_hook_invocations_do_not_collide_while_true_recursion_blocks() {
    let repository = TestRepository::new();
    let prior_dir = repository.root.join("prior-hooks");
    fs::create_dir_all(&prior_dir).required("create prior hooks dir");

    let sync_dir = repository.root.join("hook-sync");
    fs::create_dir_all(&sync_dir).required("create sync dir");

    let prior_hook = prior_dir.join("pre-commit");
    let prior_script = format!(
        "#!/bin/sh\n\
         if [ \"${{TEST_RECURSE-}}\" = \"1\" ]; then\n\
           exec sh \"$MANAGED_HOOK_PATH\"\n\
         fi\n\
         sync_dir=\"{}\"\n\
         : > \"$sync_dir/ready-$HOOK_RUN_ID\"\n\
         attempts=0\n\
         while [ ! -f \"$sync_dir/ready-$HOOK_PEER_ID\" ] && [ \"$attempts\" -lt 100 ]; do\n\
           attempts=$((attempts + 1))\n\
           sleep 0.05\n\
         done\n\
         if [ ! -f \"$sync_dir/ready-$HOOK_PEER_ID\" ]; then\n\
           echo \"peer $HOOK_PEER_ID did not enter concurrently\" >&2\n\
           exit 2\n\
         fi\n\
         exit 0\n",
        slash_path(&sync_dir)
    );
    fs::write(&prior_hook, prior_script).required("write prior pre-commit hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&prior_hook)
            .required("stat prior hook")
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&prior_hook, perms).required("chmod prior hook");
    }

    set_effective_hooks_path(&repository.root, &slash_path(&prior_dir))
        .required("configure prior hooks path");
    let installed =
        install_git_interlock(&repository.root).required("install interlock over prior hooks");
    let managed_hook = installed.hooks_dir.join("pre-commit");
    let shell = find_posix_shell();

    let run_hook = |shell_path: &Path,
                    hook_path: &Path,
                    cwd: &Path,
                    envs: &[(&str, &str)]|
     -> crate::owned_process::ProcessOutput {
        let mut prepared = gix_command::prepare(shell_path).arg(hook_path);
        for (key, value) in envs {
            prepared = prepared.env(*key, *value);
        }
        let command = crate::owned_process::prepare_command(prepared, cwd)
            .required("prepare managed hook shell command");
        crate::owned_process::run_prepared(command, None, crate::owned_process::DEFAULT_TIMEOUT)
    };

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let barrier_a = std::sync::Arc::clone(&barrier);
    let managed_hook_clone = managed_hook.clone();
    let shell_clone = shell.clone();
    let root_clone = repository.root.clone();
    let handle_a = std::thread::spawn(move || {
        barrier_a.wait();
        run_hook(
            &shell_clone,
            &managed_hook_clone,
            &root_clone,
            &[
                ("SODA_GIT_INTERLOCK_ALLOW", "1"),
                ("HOOK_RUN_ID", "a"),
                ("HOOK_PEER_ID", "b"),
            ],
        )
    });
    barrier.wait();
    let output_b = run_hook(
        &shell,
        &managed_hook,
        &repository.root,
        &[
            ("SODA_GIT_INTERLOCK_ALLOW", "1"),
            ("HOOK_RUN_ID", "b"),
            ("HOOK_PEER_ID", "a"),
        ],
    );
    let output_a = handle_a.join().ok().required("join concurrent hook A");

    assert!(
        output_a.status == 0,
        "concurrent hook A failed (status={}): stdout={} stderr={}",
        output_a.status,
        String::from_utf8_lossy(&output_a.stdout),
        String::from_utf8_lossy(&output_a.stderr)
    );
    assert!(
        output_b.status == 0,
        "concurrent hook B failed (status={}): stdout={} stderr={}",
        output_b.status,
        String::from_utf8_lossy(&output_b.stdout),
        String::from_utf8_lossy(&output_b.stderr)
    );
    assert!(
        !installed.hooks_dir.join(".dispatching-pre-commit").exists(),
        "managed hook must not use shared .dispatching-* guard files"
    );

    let managed_hook_text = slash_path(&managed_hook);
    let recursive = run_hook(
        &shell,
        &managed_hook,
        &repository.root,
        &[
            ("SODA_GIT_INTERLOCK_ALLOW", "1"),
            ("TEST_RECURSE", "1"),
            ("MANAGED_HOOK_PATH", managed_hook_text.as_str()),
        ],
    );
    assert!(
        recursive.status != 0,
        "true recursive managed hook must fail"
    );
    let stderr = String::from_utf8_lossy(&recursive.stderr);
    assert!(
        stderr.contains("soda: managed hook recursion detected"),
        "expected recursion diagnostic, got: {stderr}"
    );
}

#[test]
fn republishing_interlock_uses_distinct_generation_directories_without_mutating_active_generation()
{
    let repository = TestRepository::new();
    let baseline_one = repository.root.join("baseline-one");
    let baseline_two = repository.root.join("baseline-two");
    fs::create_dir_all(&baseline_one).required("create baseline one");
    fs::create_dir_all(&baseline_two).required("create baseline two");

    let first = install_fresh_baseline(&repository.root, &baseline_one)
        .required("install first baseline generation");
    let workspace = WorkspacePaths::from_repo_root(&repository.root);
    let managed_root =
        absolute_path(&workspace.git_interlock_hooks_dir()).required("resolve managed hooks root");
    let first_dir = first
        .configured_hooks_path
        .as_deref()
        .map(|value| normalize_configured_path(&repository.root, &value.to_string_lossy()))
        .required("first generation configured hooksPath");
    assert!(
        !paths_equal(&first_dir, &managed_root)
            && first_dir
                .parent()
                .is_some_and(|parent| paths_equal(parent, &managed_root)),
        "managed hooks must publish into a staged generation subdirectory under {}, got {}",
        managed_root.display(),
        first_dir.display()
    );

    let second = install_fresh_baseline(&repository.root, &baseline_two)
        .required("install second baseline generation");
    let second_dir = second
        .configured_hooks_path
        .as_deref()
        .map(|value| normalize_configured_path(&repository.root, &value.to_string_lossy()))
        .required("second generation configured hooksPath");
    assert!(
        !paths_equal(&first_dir, &second_dir),
        "republishing must switch to a new generation directory instead of overwriting {} in place",
        first_dir.display()
    );
    assert_eq!(
        fs::read_to_string(second_dir.join("prior.path"))
            .required("read second generation prior.path")
            .trim(),
        slash_path(&absolute_path(&baseline_two).required("resolve baseline two"))
    );
}

#[test]
fn install_git_interlock_preserves_leading_spaces_and_expands_tilde_prior_paths() {
    let home_dir = crate::config::platform_home_dir().required("resolve platform home dir");
    for (configured, expected_prior) in [
        (" custom-hooks", None),
        (" .sd/git-hooks", None),
        ("~/.custom-hooks", Some(home_dir.join(".custom-hooks"))),
    ] {
        let repository = TestRepository::new();
        let native = GitRepository::discover(&repository.root).required("discover repository");
        native
            .set_local_config_value("core.hooksPath", configured)
            .required("set custom core.hooksPath");

        let installed =
            install_git_interlock(&repository.root).required("adopt custom core.hooksPath");
        assert!(installed.healthy);
        let expected_path = expected_prior.unwrap_or_else(|| repository.root.join(configured));
        let recorded = fs::read_to_string(installed.hooks_dir.join("prior.path"))
            .required("read recorded prior.path");
        let recorded = recorded.strip_suffix('\n').unwrap_or(&recorded);
        assert_eq!(
            recorded,
            slash_path(&normalize_path(&expected_path)),
            "prior.path must preserve meaningful spaces and expand ~/ for {configured:?}"
        );

        uninstall_git_interlock(&repository.root).required("restore adopted core.hooksPath");
        assert_eq!(
            native
                .local_config_value("core.hooksPath")
                .required("read restored core.hooksPath"),
            Some(configured.to_owned())
        );
    }
}

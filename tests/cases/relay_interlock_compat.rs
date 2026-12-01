use std::error::Error;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use git2::{Config, ErrorCode, Repository, Signature};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const PRIOR_HOOKS_PATH: &str = ".husky/_";
const CAPTURED_AT: &str = "2026-10-06T02:11:53.872Z";
const README_BYTES: &[u8] = b"# Legacy hook fixture\n";
const PRIOR_HOOKS: [(&str, &[u8]); 3] = [
    ("pre-commit", b"#!/bin/sh\nexit 0\n"),
    ("reference-transaction", b"#!/bin/sh\nexit 0\n"),
    ("pre-push", b"#!/bin/sh\nexit 0\n"),
];

type TestResult = Result<(), Box<dyn Error>>;
type ByteSnapshot = Vec<(PathBuf, Vec<u8>)>;

struct OwnedTempDir {
    path: PathBuf,
    cleanup_pending: bool,
}

impl OwnedTempDir {
    fn new() -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!("soda-relay5-{}", Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self {
            path,
            cleanup_pending: true,
        })
    }

    fn cleanup(mut self) -> io::Result<()> {
        match fs::remove_dir_all(&self.path) {
            Ok(()) => {
                self.cleanup_pending = false;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.cleanup_pending = false;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

impl Drop for OwnedTempDir {
    fn drop(&mut self) {
        if self.cleanup_pending {
            if let Err(error) = fs::remove_dir_all(&self.path) {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!(
                        "failed to clean owned fixture directory {}: {error}",
                        self.path.display()
                    );
                }
            }
        }
    }
}

struct Fixture {
    temp_dir: OwnedTempDir,
    repo_root: PathBuf,
    profile_dir: PathBuf,
    prior_hooks_dir: PathBuf,
    metadata_path: PathBuf,
    legacy_metadata: Vec<u8>,
    git_bytes: ByteSnapshot,
    prior_hook_bytes: ByteSnapshot,
}

impl Fixture {
    fn new() -> Result<Self, Box<dyn Error>> {
        let temp_dir = OwnedTempDir::new()?;
        let repo_path = temp_dir.path.join("repository");
        fs::create_dir(&repo_path)?;
        let repo_root = repo_path;
        let profile_dir = temp_dir.path.join("profile");
        fs::create_dir(&profile_dir)?;
        let prior_hooks_dir = repo_root.join(PRIOR_HOOKS_PATH);
        fs::create_dir_all(&prior_hooks_dir)?;
        for (name, bytes) in PRIOR_HOOKS {
            fs::write(prior_hooks_dir.join(name), bytes)?;
        }
        fs::write(repo_root.join("README.md"), README_BYTES)?;

        {
            let repository = Repository::init(&repo_root)?;
            repository.set_head("refs/heads/main")?;
            let mut config = Config::open(&repository.path().join("config"))?;
            config.set_str("core.hooksPath", PRIOR_HOOKS_PATH)?;

            let mut index = repository.index()?;
            index.add_path(Path::new("README.md"))?;
            index.write()?;
            let tree_id = index.write_tree()?;
            let tree = repository.find_tree(tree_id)?;
            let signature = Signature::now("Fixture Author", "fixture@example.invalid")?;
            repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "fixture commit",
                &tree,
                &[],
            )?;
            index.write()?;
        }

        let _initial_context = soda_rs::workspace_init::cli_workspace(&repo_root, CAPTURED_AT)?;
        let inspection = soda_rs::interlock::inspect_git_interlock(&repo_root)?;
        if !inspection.healthy
            || inspection
                .hooks
                .iter()
                .any(|hook| !hook.exists || !hook.matches)
        {
            return Err(io::Error::other(format!(
                "fixture failed to initialize healthy managed hooks: {inspection:?}"
            ))
            .into());
        }

        let repo_root = inspection.repo_root.clone();
        let managed_hooks_dir = inspection.hooks_dir.clone();
        let managed_config = slash_path(&managed_hooks_dir);
        let prior_hooks_dir = repo_root.join(PRIOR_HOOKS_PATH);
        let prior_pointer_path = managed_hooks_dir.join("prior.path");
        let expected_prior_pointer = format!("{}\n", slash_path(&prior_hooks_dir));
        if fs::read(&prior_pointer_path)? != expected_prior_pointer.as_bytes() {
            return Err(io::Error::other(format!(
                "fixture prior.path did not preserve its resolved prior hook directory: {}",
                prior_pointer_path.display()
            ))
            .into());
        }

        fs::write(
            repo_root.join(".sd").join("config.json"),
            serde_json::to_vec(&json!({"profileDir": slash_path(&profile_dir)}))?,
        )?;
        let metadata_path = repo_root.join(".sd").join("git-hooks-meta.json");

        let git_bytes = snapshot_git_bytes(&repo_root)?;
        let prior_hook_bytes = PRIOR_HOOKS
            .iter()
            .map(|(name, _)| {
                let path = prior_hooks_dir.join(name);
                Ok((path.clone(), fs::read(path)?))
            })
            .collect::<Result<Vec<_>, io::Error>>()?;
        let legacy_metadata = legacy_metadata_bytes(&prior_hooks_dir, &managed_config)?;
        fs::write(&metadata_path, &legacy_metadata)?;

        Ok(Self {
            temp_dir,
            repo_root,
            profile_dir,
            prior_hooks_dir,
            metadata_path,
            legacy_metadata,
            git_bytes,
            prior_hook_bytes,
        })
    }
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn legacy_metadata_bytes(
    prior_hooks_dir: &Path,
    managed_config: &str,
) -> Result<Vec<u8>, serde_json::Error> {
    let prior_hooks_path = PRIOR_HOOKS_PATH.to_owned();
    let resolved_hooks_path = slash_path(prior_hooks_dir);
    let scope = "install-adopt-prior-hooks".to_owned();
    let generation = 1_u64;
    let captured_at = CAPTURED_AT.to_owned();
    let current_config = managed_config.to_owned();
    let token_fields = [
        prior_hooks_path.clone(),
        resolved_hooks_path.clone(),
        scope.clone(),
        generation.to_string(),
        captured_at.clone(),
        current_config.clone(),
    ];
    let token_input = token_fields.join("\0");
    let restoration_token = Sha256::digest(token_input.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    serde_json::to_vec_pretty(&json!({
        "version": 1,
        "priorHooksPath": prior_hooks_path,
        "resolvedHooksPath": resolved_hooks_path,
        "scope": scope,
        "generation": generation,
        "capturedAt": captured_at,
        "restorationToken": restoration_token,
        "currentConfig": current_config,
    }))
}

fn snapshot_git_bytes(repo_root: &Path) -> Result<ByteSnapshot, Box<dyn Error>> {
    let repository = Repository::open(repo_root)?;
    let mut index = repository.index()?;
    index.write()?;
    drop(index);

    let reference_name = repository.head()?.name()?.to_owned();
    let git_dir = repository.path();
    let paths = [
        repo_root.join("README.md"),
        git_dir.join("HEAD"),
        git_dir.join(reference_name),
        git_dir.join("index"),
    ];
    let mut snapshots = Vec::with_capacity(paths.len());
    for path in paths {
        snapshots.push((path.clone(), fs::read(&path)?));
    }
    Ok(snapshots)
}

fn set_local_hooks_path(repo_root: &Path, hooks_path: &str) -> Result<(), Box<dyn Error>> {
    let repository = Repository::open(repo_root)?;
    let mut config = Config::open(&repository.path().join("config"))?;
    config.set_str("core.hooksPath", hooks_path)?;
    Ok(())
}

fn local_hooks_path(repo_root: &Path) -> Result<Option<String>, Box<dyn Error>> {
    let repository = Repository::open(repo_root)?;
    let config = Config::open(&repository.path().join("config"))?;
    match config.get_string("core.hooksPath") {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn assert_unchanged(snapshot: &ByteSnapshot, label: &str) -> TestResult {
    for (path, expected) in snapshot {
        if fs::read(path)?.as_slice() != expected.as_slice() {
            return Err(
                io::Error::other(format!("{label} bytes changed: {}", path.display())).into(),
            );
        }
    }
    Ok(())
}

fn assert_legacy_bytes_preserved(fixture: &Fixture) -> TestResult {
    if fs::read(&fixture.metadata_path)?.as_slice() != fixture.legacy_metadata.as_slice() {
        return Err(io::Error::other(format!(
            "legacy metadata bytes changed: {}",
            fixture.metadata_path.display()
        ))
        .into());
    }
    assert_unchanged(&fixture.git_bytes, "README/HEAD/ref/index")?;
    assert_unchanged(&fixture.prior_hook_bytes, "prior hook")
}

#[test]
fn repairs_legacy_interlock_context_without_rewriting_provenance() -> TestResult {
    let fixture = Fixture::new()?;
    let result = repairs_legacy_context(&fixture);
    fixture.temp_dir.cleanup()?;
    result
}

fn repairs_legacy_context(fixture: &Fixture) -> TestResult {
    set_local_hooks_path(&fixture.repo_root, PRIOR_HOOKS_PATH)?;
    let Err(context_err) = soda_rs::workspace_init::cli_workspace(&fixture.repo_root, CAPTURED_AT)
    else {
        panic!("Principle #8: normal cli_workspace must reject legacy provenance");
    };
    assert!(
        context_err.to_string().contains("sd doctor fix"),
        "expected `sd doctor fix` hint, got: {context_err}"
    );
    assert_legacy_bytes_preserved(fixture)?;

    let doctor = soda_rs::render_at(&fixture.repo_root, ["doctor", "fix"]);
    assert_eq!(
        doctor.exit_code, 0,
        "doctor fix should migrate legacy interlock provenance: {}",
        doctor.stdout
    );

    let context = soda_rs::workspace_init::cli_workspace(&fixture.repo_root, CAPTURED_AT)?;
    assert_eq!(context.repo_root, fixture.repo_root);
    match context.profile_dir.as_ref() {
        Ok(Some(profile_dir)) => assert_eq!(profile_dir, &fixture.profile_dir),
        Ok(None) => panic!("fixture profileDir was not loaded"),
        Err(error) => panic!("fixture profileDir was invalid: {error}"),
    }
    assert!(fixture.profile_dir.is_dir());

    let inspection = soda_rs::interlock::inspect_git_interlock(&fixture.repo_root)?;
    assert!(inspection.healthy);
    let active_hooks_dir = inspection.hooks_dir.clone();
    assert!(
        active_hooks_dir.starts_with(fixture.repo_root.join(".sd").join("git-hooks")),
        "migrated hooks dir must live under .sd/git-hooks: {}",
        active_hooks_dir.display()
    );
    let configured_path = inspection.configured_hooks_path.as_deref().map(slash_path);
    assert_eq!(
        configured_path.as_deref(),
        Some(slash_path(&active_hooks_dir).as_str())
    );
    let prior_pointer = fs::read(active_hooks_dir.join("prior.path"))?;
    let expected_prior_pointer = format!("{}\n", slash_path(&fixture.prior_hooks_dir));
    assert_eq!(prior_pointer.as_slice(), expected_prior_pointer.as_bytes());

    let output = soda_rs::render_at(&fixture.repo_root, ["journal", "-m", "1"]);
    assert_eq!(
        output.exit_code, 0,
        "journal command failed: {}",
        output.stdout
    );
    let envelope: Value = serde_json::from_str(&output.stdout)?;
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "journal");
    assert_unchanged(&fixture.git_bytes, "README/HEAD/ref/index")?;
    assert_unchanged(&fixture.prior_hook_bytes, "prior hook")
}

#[test]
fn restores_prior_hooks_from_valid_legacy_provenance() -> TestResult {
    let fixture = Fixture::new()?;
    let result = restores_legacy_prior_hooks(&fixture);
    fixture.temp_dir.cleanup()?;
    result
}

fn restores_legacy_prior_hooks(fixture: &Fixture) -> TestResult {
    let pre_doctor = soda_rs::interlock::uninstall_git_interlock(&fixture.repo_root)?;
    assert!(
        pre_doctor.retained_configured_hooks_path.is_some(),
        "normal uninstall must not trust unmigrated legacy provenance"
    );
    assert_legacy_bytes_preserved(fixture)?;

    let doctor = soda_rs::render_at(&fixture.repo_root, ["doctor", "fix"]);
    assert_eq!(
        doctor.exit_code, 0,
        "doctor fix should migrate legacy interlock provenance: {}",
        doctor.stdout
    );

    let uninstall_result = soda_rs::interlock::uninstall_git_interlock(&fixture.repo_root);
    let current_hooks_path = local_hooks_path(&fixture.repo_root)?;
    let uninstall_error = uninstall_result
        .as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_else(|| "none".to_owned());
    assert_eq!(
        current_hooks_path.as_deref(),
        Some(PRIOR_HOOKS_PATH),
        "MIGRATED_RESTORATION_CONTRACT: expected core.hooksPath={PRIOR_HOOKS_PATH:?}, found {current_hooks_path:?}; uninstall error: {uninstall_error}"
    );
    uninstall_result
        .map_err(|error| io::Error::other(format!("uninstall_git_interlock failed: {error}")))?;
    assert_unchanged(&fixture.git_bytes, "README/HEAD/ref/index")?;
    assert_unchanged(&fixture.prior_hook_bytes, "prior hook")
}

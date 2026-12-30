use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature, WorktreeAddOptions};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use soda_rs::hook_protocol::{lifecycle_hook_path, run_lifecycle_hook, HookOutcome};
use soda_rs::interlock::install_git_interlock;
use soda_rs::workspace_paths::WorkspacePaths;
use std::error::Error;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const GUARD_HOOK: &[u8] = b"#!/bin/sh\nprintf 'guard\\n' >> \"$(dirname \"$0\")/guard.log\"\n";
const LIFECYCLE_HOOK: &[u8] =
    b"#!/bin/sh\nprintf 'lifecycle\\n' >> \"$(dirname \"$0\")/lifecycle.log\"\n";
const MISSING_PROVENANCE: &str = "missing Git interlock provenance";
const RESTORE_GUIDANCE: &str = "restore the original provenance";

fn write_executable_hook(path: &Path, bytes: &[u8]) -> TestResult {
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions)?;
    }
    Ok(())
}

struct Fixture {
    base: PathBuf,
    root: PathBuf,
    linked: PathBuf,
    prior: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("Soda-Hook-Recovery-{}", Uuid::new_v4()));
        let fixture = Self {
            root: base.join("origin"),
            linked: base.join("linked"),
            prior: base.join("original hooks"),
            home: base.join("home"),
            base,
        };
        fs::create_dir_all(&fixture.home)?;
        fs::write(fixture.global_config(), b"")?;
        fs::create_dir_all(&fixture.prior)?;
        write_executable_hook(&fixture.prior.join("pre-commit"), GUARD_HOOK)?;
        write_executable_hook(&fixture.prior.join("post-commit"), LIFECYCLE_HOOK)?;

        let repository = Repository::init_opts(
            &fixture.root,
            RepositoryInitOptions::new().initial_head("main"),
        )?;
        let mut config = repository.config()?;
        config.set_str("user.name", "Soda hook recovery fixture")?;
        config.set_str("user.email", "hook-recovery@example.invalid")?;
        config.set_bool("core.autocrlf", false)?;
        config.set_str("core.hooksPath", &slash_path(&fixture.prior))?;
        fs::write(fixture.root.join("tracked.txt"), "original\n")?;
        let mut index = repository.index()?;
        index.add_all(["tracked.txt"], IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::now(
            "Soda hook recovery fixture",
            "hook-recovery@example.invalid",
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Seed recovery fixture",
            &tree,
            &[],
        )?;
        fixture.cli(&fixture.root, &["init"])?;

        let commit = repository.head()?.peel_to_commit()?;
        let branch = repository.branch("linked", &commit, false)?;
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        repository.worktree("linked", &fixture.linked, Some(&options))?;
        fixture.cli(&fixture.linked, &["init"])?;
        Ok(fixture)
    }

    fn global_config(&self) -> PathBuf {
        self.home.join("gitconfig")
    }

    fn hooks_dir(root: &Path) -> PathBuf {
        root.join(".sd").join("git-hooks")
    }

    fn metadata_path(root: &Path) -> PathBuf {
        root.join(".sd").join("git-hooks-meta.json")
    }

    fn shared_git_config(&self) -> PathBuf {
        self.root.join(".git").join("config")
    }

    fn set_hooks_path(&self, root: &Path, hooks_path: &Path) -> TestResult {
        Repository::open(root)?
            .config()?
            .set_str("core.hooksPath", &slash_path(hooks_path))?;
        Ok(())
    }

    fn output(&self, root: &Path, args: &[&str]) -> TestResult<Output> {
        if args.first() == Some(&"doctor") {
            let meta_path = self.root.join(".sd").join("meta.json");
            let mut meta: Value = serde_json::from_slice(&fs::read(&meta_path)?)?;
            meta["repoPath"] = json!(root);
            fs::write(meta_path, serde_json::to_vec(&meta)?)?;
        }
        Ok(crate::support::native_cli::run_in_process_output(
            root, &self.home, args,
        ))
    }

    fn cli(&self, root: &Path, args: &[&str]) -> TestResult<Value> {
        let output = self.output(root, args)?;
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(response["ok"], true, "{response}");
        Ok(response["data"].clone())
    }

    fn git_output(&self, root: &Path, args: &[&str]) -> TestResult<Output> {
        Ok(Command::new("git")
            .current_dir(root)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.home)
            .env("GIT_CONFIG_GLOBAL", self.global_config())
            .env("GIT_CONFIG_SYSTEM", self.global_config())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(args)
            .output()?)
    }

    fn snapshot(&self, root: &Path) -> TestResult<Vec<(String, Vec<u8>)>> {
        let hooks_dir = Self::hooks_dir(root);
        let mut manifest = Vec::new();
        collect_file_manifest(&hooks_dir, &hooks_dir, &mut manifest)?;
        manifest.push((
            "shared-git-config".to_owned(),
            fs::read(self.shared_git_config())?,
        ));
        manifest.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(manifest)
    }

    fn prepare_linked_change(&self, change: &str) -> TestResult {
        self.cli(&self.linked, &["change", change])?;
        fs::write(self.linked.join("tracked.txt"), "changed\n")?;
        self.cli(&self.linked, &["assign", "-c", change, "tracked.txt"])?;
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.base) {
            eprintln!(
                "failed to remove hook recovery fixture {}: {error}",
                self.base.display()
            );
        }
    }
}

fn collect_file_manifest(
    root: &Path,
    directory: &Path,
    manifest: &mut Vec<(String, Vec<u8>)>,
) -> TestResult {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            collect_file_manifest(root, &path, manifest)?;
        } else {
            let relative = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            manifest.push((relative, fs::read(path)?));
        }
    }
    Ok(())
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn output_text(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn make_legacy_provenance(root: &Path) -> TestResult<Vec<u8>> {
    let path = Fixture::metadata_path(root);
    let mut metadata: Value = serde_json::from_slice(&fs::read(&path)?)?;
    let prior = metadata["priorHooksPath"]
        .as_str()
        .ok_or("provenance prior path")?
        .to_owned();
    let prior_path = PathBuf::from(&prior);
    let resolved_prior = if prior_path.is_absolute() {
        prior_path
    } else {
        root.join(prior_path)
    };
    metadata
        .as_object_mut()
        .ok_or("provenance object")?
        .remove("repositoryRoot");
    metadata["resolvedHooksPath"] = json!(slash_path(&resolved_prior));

    let generation = metadata["generation"].to_string();
    let fields = [
        metadata["priorHooksPath"]
            .as_str()
            .ok_or("legacy prior path")?,
        metadata["resolvedHooksPath"]
            .as_str()
            .ok_or("legacy resolved path")?,
        metadata["scope"].as_str().ok_or("legacy scope")?,
        &generation,
        metadata["capturedAt"]
            .as_str()
            .ok_or("legacy capture time")?,
        metadata["currentConfig"]
            .as_str()
            .ok_or("legacy current configuration")?,
    ];
    let token = Sha256::digest(fields.join("\0").as_bytes());
    metadata["restorationToken"] = json!(token
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>());
    let bytes = serde_json::to_vec_pretty(&metadata)?;
    fs::write(path, &bytes)?;
    Ok(bytes)
}

#[derive(Clone, Copy)]
enum MovedHookPolicy {
    Internal,
    External,
    Default,
}

fn moved_repository_recovers_hook_provenance(legacy: bool, policy: MovedHookPolicy) -> TestResult {
    let fixture = crate::disposable_fixture::DisposableFixture::new(true);
    let root = &fixture.cwd;
    let moved = root.with_file_name("relocated repo");
    let prior = match policy {
        MovedHookPolicy::Internal => root.join(".husky").join("_"),
        MovedHookPolicy::External => root.with_file_name("external hooks"),
        MovedHookPolicy::Default => root.join(".git").join("hooks"),
    };
    fs::create_dir_all(&prior)?;
    write_executable_hook(&prior.join("post-commit"), LIFECYCLE_HOOK)?;
    let setting = match policy {
        MovedHookPolicy::Internal => ".husky/_".to_owned(),
        MovedHookPolicy::External => slash_path(&prior),
        MovedHookPolicy::Default => String::new(),
    };
    if !setting.is_empty() {
        Repository::open(root)?
            .config()?
            .set_str("core.hooksPath", &setting)?;
    }
    let run = |cwd: &Path, args: &[&str]| {
        let args = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        fixture.run_native_at("repo-move", &args, cwd)
    };
    for args in [["init"].as_slice(), ["change", "moving-repo"].as_slice()] {
        let record = run(root, args);
        if !record.success {
            return Err(format!("relocation fixture setup: {record:?}").into());
        }
    }
    fs::write(root.join("tracked.txt"), "pending edit\n")?;
    let assigned = run(root, &["assign", "-c", "moving-repo", "tracked.txt"]);
    if !assigned.success {
        return Err(format!("relocation fixture ownership: {assigned:?}").into());
    }
    let before = run(root, &["opened"]);
    if !before.success {
        return Err(format!("pre-move opened snapshot must succeed: {before:?}").into());
    }
    let before: Value = serde_json::from_str(&before.stdout)?;
    if legacy {
        // Legacy provenance keeps the relative Husky setting separate from its resolved path.
        let path = Fixture::metadata_path(root);
        let mut metadata: Value = serde_json::from_slice(&fs::read(&path)?)?;
        metadata["priorHooksPath"] = json!(setting);
        fs::write(path, serde_json::to_vec(&metadata)?)?;
        make_legacy_provenance(root)?;
        let legacy_opened = run(root, &["opened"]);
        assert!(
            !legacy_opened.success && legacy_opened.stdout.contains("sd doctor fix"),
            "Principle #8: normal command must reject legacy provenance before doctor fix: {legacy_opened:?}"
        );
    }
    let pending_path = Path::new(".sd")
        .join("worktrees")
        .join("main")
        .join("pending.json");
    let pending = fs::read(root.join(&pending_path))?;
    let head = fs::read(root.join(".git").join("HEAD"))?;
    let index = fs::read(root.join(".git").join("index"))?;
    fs::rename(root, &moved)?;

    let old_metadata = fs::read(Fixture::metadata_path(&moved))?;
    let old_config = fs::read(moved.join(".git").join("config"))?;
    let diagnosis = run(&moved, &["doctor"]);
    assert_eq!(diagnosis.exit_code, Some(1), "{}", diagnosis.stdout);
    assert_eq!(fs::read(Fixture::metadata_path(&moved))?, old_metadata);
    assert_eq!(fs::read(moved.join(".git").join("config"))?, old_config);
    let repaired = run(&moved, &["doctor", "fix"]);
    let opened = run(&moved, &["opened"]);
    let after: Value = serde_json::from_str(&opened.stdout)?;
    assert_eq!(
        (repaired.exit_code, opened.exit_code, &after["data"]),
        (Some(0), Some(0), &before["data"]),
        "doctor fix must recover an intact moved repository with legacy={legacy} and preserve its opened work\nrepair: {}\nopened: {}",
        repaired.stdout,
        opened.stdout,
    );
    let status = run(&moved, &["hooks", "status"]);
    let status: Value = serde_json::from_str(&status.stdout)?;
    assert_eq!(status["data"]["protected"], true, "{status}");
    let expected_prior = match policy {
        MovedHookPolicy::Internal => moved.join(".husky").join("_"),
        MovedHookPolicy::External => prior,
        MovedHookPolicy::Default => moved.join(".git").join("hooks"),
    };
    assert_eq!(
        lifecycle_hook_path(&moved, "post-commit")?,
        Some(expected_prior.join("post-commit")),
    );
    assert_eq!(fs::read(moved.join(pending_path))?, pending);
    assert_eq!(fs::read(moved.join(".git").join("HEAD"))?, head);
    assert_eq!(fs::read(moved.join(".git").join("index"))?, index);
    assert_eq!(fs::read(moved.join("tracked.txt"))?, b"pending edit\n");
    let metadata = fs::read(Fixture::metadata_path(&moved))?;
    let repeated = run(&moved, &["doctor", "fix"]);
    assert_eq!(repeated.exit_code, Some(0), "{}", repeated.stdout);
    assert_eq!(fs::read(Fixture::metadata_path(&moved))?, metadata);
    let repaired: Value = serde_json::from_str(&repaired.stdout)?;
    assert!(has_successful_named_check(&repaired, "git-interlock"));
    Ok(())
}

#[test]
fn doctor_fix_recovers_moved_repository_with_legacy_hook_provenance() -> TestResult {
    moved_repository_recovers_hook_provenance(true, MovedHookPolicy::Internal)
}

#[test]
fn doctor_fix_recovers_moved_repository_with_native_hook_provenance() -> TestResult {
    moved_repository_recovers_hook_provenance(false, MovedHookPolicy::Internal)
}

#[test]
fn doctor_fix_recovers_moved_repository_with_legacy_external_prior_hooks() -> TestResult {
    moved_repository_recovers_hook_provenance(true, MovedHookPolicy::External)
}

#[test]
fn doctor_fix_recovers_moved_repository_with_native_external_prior_hooks() -> TestResult {
    moved_repository_recovers_hook_provenance(false, MovedHookPolicy::External)
}

#[test]
fn doctor_fix_recovers_moved_repository_with_legacy_default_prior_hooks() -> TestResult {
    moved_repository_recovers_hook_provenance(true, MovedHookPolicy::Default)
}

#[test]
fn doctor_fix_recovers_moved_repository_with_native_default_prior_hooks() -> TestResult {
    moved_repository_recovers_hook_provenance(false, MovedHookPolicy::Default)
}

fn has_failed_named_check(value: &Value, name: &str) -> bool {
    match value {
        Value::Object(object) => {
            (object.get("name").and_then(Value::as_str) == Some(name)
                && object.get("ok") == Some(&Value::Bool(false)))
                || object
                    .values()
                    .any(|child| has_failed_named_check(child, name))
        }
        Value::Array(values) => values
            .iter()
            .any(|child| has_failed_named_check(child, name)),
        _ => false,
    }
}

fn has_successful_named_check(value: &Value, name: &str) -> bool {
    match value {
        Value::Object(object) => {
            (object.get("name").and_then(Value::as_str) == Some(name)
                && object.get("ok") == Some(&Value::Bool(true)))
                || object
                    .values()
                    .any(|child| has_successful_named_check(child, name))
        }
        Value::Array(values) => values
            .iter()
            .any(|child| has_successful_named_check(child, name)),
        _ => false,
    }
}

fn positive_provenance_cases() -> TestResult {
    let fixture = Fixture::new()?;

    let origin_metadata = fs::read(Fixture::metadata_path(&fixture.root))?;
    let origin_value: Value = serde_json::from_slice(&origin_metadata)?;
    assert_eq!(origin_value["priorHooksPath"], slash_path(&fixture.prior));
    let origin_active_hooks = PathBuf::from(
        origin_value["resolvedHooksPath"]
            .as_str()
            .ok_or("origin resolvedHooksPath")?,
    );
    assert_eq!(
        fs::read(origin_active_hooks.join("prior.path"))?,
        format!("{}\n", slash_path(&fixture.prior)).as_bytes()
    );
    assert_eq!(
        lifecycle_hook_path(&fixture.root, "post-commit")?,
        Some(fixture.prior.join("post-commit"))
    );

    let linked_metadata_bytes = fs::read(Fixture::metadata_path(&fixture.linked))?;
    let linked_value: Value = serde_json::from_slice(&linked_metadata_bytes)?;
    let linked_active_hooks = PathBuf::from(
        linked_value["resolvedHooksPath"]
            .as_str()
            .ok_or("linked resolvedHooksPath")?,
    );
    fixture.set_hooks_path(&fixture.linked, &linked_active_hooks)?;
    let native_bytes = linked_metadata_bytes;
    let native_install = install_git_interlock(&fixture.linked)?;
    assert!(native_install.healthy);
    assert_eq!(
        fs::read(Fixture::metadata_path(&fixture.linked))?,
        native_bytes
    );
    assert_eq!(
        lifecycle_hook_path(&fixture.linked, "post-commit")?,
        Some(fixture.prior.join("post-commit"))
    );

    let legacy_bytes = make_legacy_provenance(&fixture.linked)?;
    let legacy_err = install_git_interlock(&fixture.linked)
        .expect_err("Principle #8: normal install must reject legacy provenance");
    assert!(
        legacy_err.to_string().contains("sd doctor fix"),
        "expected sd doctor fix hint: {legacy_err}"
    );
    assert_eq!(
        fs::read(Fixture::metadata_path(&fixture.linked))?,
        legacy_bytes
    );
    let doctor_fix = fixture.output(&fixture.linked, &["doctor", "fix"])?;
    assert_eq!(
        doctor_fix.status.code(),
        Some(0),
        "doctor fix must migrate legacy provenance: {}",
        String::from_utf8_lossy(&doctor_fix.stdout)
    );
    let migrated_install = install_git_interlock(&fixture.linked)?;
    assert!(migrated_install.healthy);
    assert_eq!(
        lifecycle_hook_path(&fixture.linked, "post-commit")?,
        Some(fixture.prior.join("post-commit"))
    );

    let restored_fixture = Fixture::new()?;
    let metadata_path = Fixture::metadata_path(&restored_fixture.linked);
    let authentic = fs::read(&metadata_path)?;
    fs::remove_file(&metadata_path)?;
    fs::write(&metadata_path, &authentic)?;
    assert_eq!(fs::read(&metadata_path)?, authentic);

    let doctor = restored_fixture.output(&restored_fixture.linked, &["doctor"])?;
    assert_eq!(doctor.status.code(), Some(0), "{}", output_text(&doctor));
    let doctor_response: Value = serde_json::from_slice(&doctor.stdout)?;
    assert_eq!(doctor_response["ok"], true, "{doctor_response}");
    assert!(
        has_successful_named_check(&doctor_response, "git-interlock")
            || doctor_response["data"]
                .as_array()
                .is_some_and(Vec::is_empty),
        "restored provenance doctor response: {doctor_response}"
    );

    restored_fixture.prepare_linked_change("recovered")?;
    fs::write(restored_fixture.prior.join("guard.log"), b"")?;
    fs::write(restored_fixture.prior.join("lifecycle.log"), b"")?;
    let submitted = restored_fixture.cli(
        &restored_fixture.linked,
        &[
            "submit",
            "-c",
            "recovered",
            "-d",
            "Restored provenance commit",
        ],
    )?;
    let restored_repository = Repository::open(&restored_fixture.linked)?;
    let commit = restored_repository.head()?.peel_to_commit()?;
    let commit_id = commit.id().to_string();
    assert_eq!(submitted[0]["commit"].as_str(), Some(commit_id.as_str()));
    assert_eq!(commit.message()?, "Restored provenance commit");
    assert_eq!(
        fs::read(restored_fixture.prior.join("guard.log"))?,
        b"guard\n"
    );
    let lifecycle_result = run_lifecycle_hook(
        &restored_fixture.linked,
        "post-commit",
        ["committed"],
        false,
        false,
    );
    assert_eq!(
        lifecycle_result.as_ref().map(|result| result.outcome),
        Some(HookOutcome::Success)
    );
    assert_eq!(
        fs::read(restored_fixture.prior.join("lifecycle.log"))?,
        b"lifecycle\n"
    );
    assert_eq!(
        fs::read(restored_fixture.prior.join("pre-commit"))?,
        GUARD_HOOK
    );
    assert_eq!(
        fs::read(restored_fixture.prior.join("post-commit"))?,
        LIFECYCLE_HOOK
    );

    let raw_fixture = Fixture::new()?;
    let head_before = Repository::open(&raw_fixture.linked)?
        .head()?
        .target()
        .ok_or("raw commit initial HEAD")?;
    let raw = raw_fixture.git_output(
        &raw_fixture.linked,
        &["commit", "--allow-empty", "-m", "Raw Git commit"],
    )?;
    assert_eq!(raw.status.code(), Some(1), "{}", output_text(&raw));
    assert!(
        output_text(&raw).contains("raw git commit blocked"),
        "{}",
        output_text(&raw)
    );
    assert_eq!(
        Repository::open(&raw_fixture.linked)?
            .head()?
            .target()
            .ok_or("raw commit final HEAD")?,
        head_before
    );
    Ok(())
}

#[derive(Clone, Copy)]
enum MissingState {
    OriginPointsAtLinked,
    LinkedPointsAtItself,
}

impl MissingState {
    fn target(self, fixture: &Fixture) -> &Path {
        match self {
            Self::OriginPointsAtLinked => &fixture.root,
            Self::LinkedPointsAtItself => &fixture.linked,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::OriginPointsAtLinked => "origin-dispatcher-linked-path",
            Self::LinkedPointsAtItself => "linked-dispatcher-self-path",
        }
    }
}

#[derive(Clone, Copy)]
enum MissingOperation {
    Install,
    HooksStatus,
    DoctorFix,
}

impl MissingOperation {
    fn label(self) -> &'static str {
        match self {
            Self::Install => "install_git_interlock",
            Self::HooksStatus => "hooks status",
            Self::DoctorFix => "doctor fix",
        }
    }

    fn is_doctor(self) -> bool {
        matches!(self, Self::DoctorFix)
    }
}

struct MissingEvidence {
    state: MissingState,
    operation: MissingOperation,
    before: Vec<(String, Vec<u8>)>,
    after: Vec<(String, Vec<u8>)>,
    output: String,
    failed_git_interlock: bool,
}

fn run_missing_provenance_case(
    state: MissingState,
    operation: MissingOperation,
) -> TestResult<MissingEvidence> {
    let fixture = Fixture::new()?;
    let target = state.target(&fixture);
    fixture.set_hooks_path(target, &Fixture::hooks_dir(&fixture.linked))?;

    let metadata_path = Fixture::metadata_path(target);
    let _authentic_origin_provenance = fs::read(&metadata_path)?;
    fs::remove_file(&metadata_path)?;
    let before = fixture.snapshot(target)?;

    let (output, failed_git_interlock) = match operation {
        MissingOperation::Install => {
            let output = match install_git_interlock(target) {
                Ok(inspection) => serde_json::to_string(&inspection)?,
                Err(error) => error.to_string(),
            };
            (output, false)
        }
        MissingOperation::HooksStatus => {
            let result = fixture.output(target, &["hooks", "status"])?;
            let response: Value = serde_json::from_slice(&result.stdout)?;
            (format!("{}\n{response}", output_text(&result)), false)
        }
        MissingOperation::DoctorFix => {
            let result = fixture.output(target, &["doctor", "fix"])?;
            let response: Value = serde_json::from_slice(&result.stdout)?;
            let failed = has_failed_named_check(&response, "git-interlock");
            (format!("{}\n{response}", output_text(&result)), failed)
        }
    };
    let after = fixture.snapshot(target)?;
    Ok(MissingEvidence {
        state,
        operation,
        before,
        after,
        output,
        failed_git_interlock,
    })
}

#[test]
fn missing_provenance_is_rejected_without_rewriting_hooks() -> TestResult {
    positive_provenance_cases()?;

    let mut evidence = Vec::new();
    for state in [
        MissingState::OriginPointsAtLinked,
        MissingState::LinkedPointsAtItself,
    ] {
        for operation in [
            MissingOperation::Install,
            MissingOperation::HooksStatus,
            MissingOperation::DoctorFix,
        ] {
            evidence.push(run_missing_provenance_case(state, operation)?);
        }
    }

    for item in evidence {
        assert!(
            item.output.contains(MISSING_PROVENANCE)
                && item.output.contains(RESTORE_GUIDANCE),
            "missing-provenance recovery contract: {} for {} must refuse with the missing-provenance diagnostic and restoration guidance; output: {}",
            item.operation.label(),
            item.state.label(),
            item.output
        );
        assert_eq!(
            item.after,
            item.before,
            "missing-provenance recovery contract: {} for {} rewrote the exact hook/configuration snapshot",
            item.operation.label(),
            item.state.label()
        );
        if item.operation.is_doctor() {
            assert!(
                item.failed_git_interlock,
                "missing-provenance recovery contract: doctor fix must report an unsuccessful git-interlock check for {}",
                item.state.label()
            );
        }
    }
    Ok(())
}

#[test]
fn doctor_fix_preserves_explicitly_disabled_hooks_without_provenance() -> TestResult {
    let fixture = Fixture::new()?;
    let target = &fixture.linked;
    soda_rs::interlock::disable_developer_git_interlock(
        target,
        "history rewrite outside managed hook policy",
    )?;
    let disabled = soda_rs::interlock::inspect_git_interlock(target)?;
    assert!(disabled.is_managed);
    assert!(disabled.developer_disabled);
    fs::remove_file(Fixture::metadata_path(target))?;

    let marker = Fixture::hooks_dir(target).join(".developer-disabled");
    let fix = fixture.output(target, &["doctor", "fix"])?;
    assert_eq!(
        fix.status.code(),
        Some(0),
        "doctor fix must accept an explicit developer bypass without provenance: {}",
        output_text(&fix)
    );
    assert!(
        marker.is_file(),
        "doctor fix must preserve the developer bypass marker"
    );
    assert!(
        !Fixture::metadata_path(target).exists(),
        "doctor fix must not invent missing hook provenance"
    );

    let journal = fixture.output(target, &["journal", "-m", "1"])?;
    assert_eq!(
        journal.status.code(),
        Some(0),
        "normal commands must run while interlock is explicitly disabled: {}",
        output_text(&journal)
    );

    fs::write(
        target.join("tracked.txt"),
        b"submit while hooks are disabled\n",
    )?;
    let submitted = fixture.cli(
        target,
        &[
            "submit",
            "-d",
            "Submit while the managed interlock is disabled",
        ],
    )?;
    let commit = submitted[0]["commit"]
        .as_str()
        .ok_or("missing submit commit")?;
    assert_eq!(
        Repository::open(target)?
            .head()?
            .peel_to_commit()?
            .id()
            .to_string(),
        commit
    );
    assert!(
        !fixture.prior.join("guard.log").exists(),
        "developer-disabled submit must not dispatch the prior guard hook"
    );
    Ok(())
}

fn has_true_field(value: &Value, field: &str) -> bool {
    match value {
        Value::Object(object) => {
            object.get(field) == Some(&Value::Bool(true))
                || object.values().any(|child| has_true_field(child, field))
        }
        Value::Array(values) => values.iter().any(|child| has_true_field(child, field)),
        _ => false,
    }
}

fn paths_equivalent(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn worktrees_contain_root(worktrees: &Value, root: &Path) -> bool {
    worktrees.as_array().is_some_and(|worktrees| {
        worktrees.iter().any(|worktree| {
            worktree["repoRoot"]
                .as_str()
                .is_some_and(|repo_root| paths_equivalent(Path::new(repo_root), root))
        })
    })
}

#[test]
fn adopting_hooks_keeps_a_branch_dispatcher_above_a_detached_worktree() -> TestResult {
    let fixture = Fixture::new()?;
    let repository = Repository::open(&fixture.root)?;
    let commit = repository.head()?.peel_to_commit()?;
    let adopt = |name: &str| -> TestResult<PathBuf> {
        let root = fixture.base.join(name);
        let branch = repository.branch(name, &commit, false)?;
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        repository.worktree(name, &root, Some(&options))?;
        fixture.cli(&root, &["init"])?;
        Ok(root)
    };
    let stable = adopt("stable")?;
    // The stable worktree adopted the linked dispatcher while it was still attached.
    Repository::open(&fixture.linked)?.set_head_detached(commit.id())?;
    let adopter = adopt("adopter")?;
    let status = fixture.cli(&fixture.root, &["hooks", "status"])?;
    assert_eq!(status["protected"], true, "{status}");
    let metadata: Value = serde_json::from_slice(&fs::read(Fixture::metadata_path(&stable))?)?;
    let hooks = Path::new(
        metadata["resolvedHooksPath"]
            .as_str()
            .ok_or("stable hooks")?,
    );
    fs::write(hooks.join("prior.path"), slash_path(&fixture.prior))?;
    let rejected = fixture.output(&fixture.root, &["hooks", "status"])?;
    assert_eq!(
        rejected.status.code(),
        Some(1),
        "{}",
        output_text(&rejected)
    );
    assert!(output_text(&rejected).contains("invalid Git interlock prior-hook pointer"));
    assert!(lifecycle_hook_path(&adopter, "post-commit").is_err());
    Ok(())
}

#[test]
fn fresh_baseline_stays_protected_after_adopting_another_worktree() -> TestResult {
    let fixture = Fixture::new()?;
    soda_rs::hook_recovery::recover(
        &fixture.root,
        &fixture.prior,
        &fixture.base.join("baseline-before-adoption.zip"),
    )?;

    let adopted = fixture.base.join("adopted");
    let adopted_again = fixture.base.join("adopted-again");
    let repository = Repository::open(&fixture.root)?;
    let commit = repository.head()?.peel_to_commit()?;
    for (name, root) in [("adopted", &adopted), ("adopted-again", &adopted_again)] {
        let branch = repository.branch(name, &commit, false)?;
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        repository.worktree(name, root, Some(&options))?;
        fixture.cli(root, &["init"])?;
    }

    for root in [&fixture.root, &fixture.linked, &adopted, &adopted_again] {
        let status = fixture.cli(root, &["hooks", "status"])?;
        assert_eq!(status["protected"], true);
        assert_eq!(status["healthy"], true);
        let hook_path = lifecycle_hook_path(root, "post-commit")?.ok_or("post-commit hook path")?;
        assert!(
            paths_equivalent(&hook_path, &fixture.prior.join("post-commit")),
            "post-commit hook path mismatch: observed={}, expected={}",
            hook_path.display(),
            fixture.prior.join("post-commit").display()
        );
    }

    fs::write(fixture.prior.join("guard.log"), b"")?;
    for root in [&fixture.root, &adopted, &adopted_again] {
        fs::write(root.join("tracked.txt"), "changed after adoption\n")?;
        let submitted = fixture.cli(root, &["submit", "-d", "Keep recovered hooks working"])?;
        let repository = Repository::open(root)?;
        let commit = repository.head()?.peel_to_commit()?;
        assert_eq!(submitted[0]["commit"], commit.id().to_string());
        assert_eq!(commit.message()?, "Keep recovered hooks working");
        let status = fixture.cli(root, &["hooks", "status"])?;
        assert_eq!(status["protected"], true);
        assert_eq!(status["healthy"], true);
    }
    assert_eq!(
        fs::read(fixture.prior.join("guard.log"))?,
        b"guard\nguard\nguard\n"
    );
    let adopted_meta: Value = serde_json::from_slice(&fs::read(Fixture::metadata_path(&adopted))?)?;
    let adopted_active_hooks = PathBuf::from(
        adopted_meta["resolvedHooksPath"]
            .as_str()
            .ok_or("adopted resolvedHooksPath")?,
    );
    let pointer = adopted_active_hooks.join("prior.path");
    let authentic_pointer = fs::read(&pointer)?;
    fs::write(&pointer, slash_path(&fixture.base.join("different hooks")))?;
    let rejected = fixture.output(&fixture.root, &["hooks", "status"])?;
    assert_eq!(rejected.status.code(), Some(1));
    let response: Value = serde_json::from_slice(&rejected.stdout)?;
    assert!(
        response["error"]
            .as_str()
            .is_some_and(|error| error.contains("invalid Git interlock prior-hook pointer")),
        "{response}"
    );
    fs::write(&pointer, authentic_pointer)?;
    let restored = fixture.cli(&fixture.root, &["hooks", "status"])?;
    assert_eq!(restored["protected"], true);
    assert_eq!(restored["healthy"], true);

    let assert_rejected = |expected: &str| -> TestResult {
        let rejected = fixture.output(&fixture.root, &["hooks", "status"])?;
        assert_eq!(
            rejected.status.code(),
            Some(1),
            "{}",
            output_text(&rejected)
        );
        let response: Value = serde_json::from_slice(&rejected.stdout)?;
        assert!(
            response["error"]
                .as_str()
                .is_some_and(|error| error.contains(expected)),
            "{response}"
        );
        Ok(())
    };
    let hooks = Fixture::hooks_dir(&adopted);
    let disabled = hooks.join(".developer-disabled");
    fs::write(&disabled, b"disabled intermediate dispatcher\n")?;
    assert_rejected("developer-disabled")?;
    fs::remove_file(&disabled)?;

    let guard = adopted_active_hooks.join("pre-commit");
    let authentic_guard = fs::read(&guard)?;
    fs::write(&guard, b"modified intermediate guard\n")?;
    assert_rejected("invalid managed prior hook")?;
    fs::remove_file(&guard)?;
    let expected_guard = fs::canonicalize(&adopted_active_hooks)
        .map(|canonical| {
            let text = canonical.to_string_lossy();
            let stripped = text
                .strip_prefix(r"\\?\UNC\")
                .map(|unc| format!(r"\\{unc}"))
                .or_else(|| text.strip_prefix(r"\\?\").map(str::to_owned))
                .unwrap_or_else(|| text.into_owned());
            PathBuf::from(stripped).join("pre-commit")
        })
        .unwrap_or_else(|_| guard.clone());
    assert_rejected(&expected_guard.display().to_string())?;
    fs::write(&guard, authentic_guard)?;
    let restored = fixture.cli(&fixture.root, &["hooks", "status"])?;
    assert_eq!(restored["protected"], true);
    assert_eq!(restored["healthy"], true);
    Ok(())
}

#[test]
fn explicit_fresh_baseline_repairs_shared_scope_without_other_doctor_repairs() -> TestResult {
    let fixture = Fixture::new()?;
    let linked_provenance = fs::read(Fixture::metadata_path(&fixture.linked))?;
    soda_rs::hook_recovery::recover(
        &fixture.root,
        &fixture.prior,
        &fixture.base.join("initial-baseline-backup.zip"),
    )?;
    fs::write(Fixture::metadata_path(&fixture.linked), linked_provenance)?;
    fixture.set_hooks_path(&fixture.root, &Fixture::hooks_dir(&fixture.linked))?;

    let marker = fixture
        .root
        .join(".sd/review/sessions/unrelated/manifest.json");
    fs::create_dir_all(marker.parent().ok_or("review session parent")?)?;
    fs::write(&marker, b"preserve unrelated review state\n")?;
    let baseline = slash_path(&fixture.prior);
    let backup_path = fixture.base.join("shared-baseline-backup.zip");
    let backup = slash_path(&backup_path);
    let repaired = fixture.cli(
        &fixture.root,
        &["doctor", "fix", "-p", &baseline, "-o", &backup],
    )?;
    let record = repaired
        .as_array()
        .ok_or("doctor records")?
        .iter()
        .find(|record| record["name"] == "git-interlock")
        .ok_or("hook recovery receipt")?;
    assert_eq!(record["protected"], true);
    assert_eq!(record["verified"], true);
    assert_eq!(
        fs::read(&marker).map_err(|error| format!("preserve unrelated review state: {error}"))?,
        b"preserve unrelated review state\n"
    );
    for root in [&fixture.root, &fixture.linked] {
        let status = fixture.cli(root, &["hooks", "status"])?;
        assert_eq!(status["protected"], true);
        assert_eq!(status["healthy"], true);
    }
    Ok(())
}

fn assert_fresh_baseline_recovers_missing_provenance(state: MissingState) -> TestResult {
    let fixture = Fixture::new()?;
    fixture.prepare_linked_change("baseline-recovery")?;

    let root_head = Repository::open(&fixture.root)?
        .head()?
        .target()
        .ok_or("origin initial HEAD")?;
    let linked_head = Repository::open(&fixture.linked)?
        .head()?
        .target()
        .ok_or("linked initial HEAD")?;
    let workspace = WorkspacePaths::from_common_git_dir(Repository::open(&fixture.root)?.path())
        .ok_or("shared Git directory has no repository root")?;
    let pending_path = workspace.pending_path("linked");
    let pending_before = fs::read(pending_path)?;
    let root_tracked_before = fs::read(fixture.root.join("tracked.txt"))?;
    let linked_tracked_before = fs::read(fixture.linked.join("tracked.txt"))?;
    let pre_commit_before = fs::read(fixture.prior.join("pre-commit"))?;
    let post_commit_before = fs::read(fixture.prior.join("post-commit"))?;

    fs::remove_file(Fixture::metadata_path(state.target(&fixture)))?;
    let snapshots_before_diagnostic = [
        fixture.snapshot(&fixture.root)?,
        fixture.snapshot(&fixture.linked)?,
    ];
    let doctor = fixture.output(&fixture.linked, &["doctor"])?;
    let doctor_response: Value = serde_json::from_slice(&doctor.stdout)?;
    let doctor_records = doctor_response["data"]
        .as_array()
        .ok_or("doctor data must be a record array")?
        .clone();
    let snapshots_after_diagnostic = [
        fixture.snapshot(&fixture.root)?,
        fixture.snapshot(&fixture.linked)?,
    ];

    let baseline = slash_path(&fixture.prior);
    let backup_path = fixture.base.join("fresh-baseline-backup.zip");
    let backup = slash_path(&backup_path);
    let fix = fixture.output(
        &fixture.linked,
        &["doctor", "fix", "-p", &baseline, "-o", &backup],
    )?;
    assert_eq!(
            fix.status.code(),
            Some(0),
            "fresh-baseline doctor fix must accept an explicit baseline without original provenance: {}",
            output_text(&fix)
        );
    let fix_response: Value = serde_json::from_slice(&fix.stdout)?;
    assert_eq!(fix_response["ok"], true, "{fix_response}");

    let roots = [&fixture.root, &fixture.linked];
    let missing_interlock = doctor_records
        .iter()
        .find(|record| record["name"] == "git-interlock" && record["ok"] == false)
        .ok_or("doctor must report a failed git-interlock record")?;
    assert!(
        missing_interlock.to_string().contains(MISSING_PROVENANCE),
        "missing provenance diagnostic: {missing_interlock}"
    );
    let guidance = missing_interlock.to_string().to_ascii_lowercase();
    assert!(
            guidance.contains("baseline") && guidance.contains("doctor fix") && guidance.contains("-p"),
            "missing provenance diagnostic must give explicit new-baseline repair guidance: {missing_interlock}"
        );
    for root in roots {
        assert!(
            worktrees_contain_root(&missing_interlock["worktrees"], root),
            "missing provenance diagnostic must identify worktree {}: {missing_interlock}",
            root.display()
        );
    }

    let fix_records = fix_response["data"]
        .as_array()
        .ok_or("doctor fix data must be a record array")?;
    let repaired = fix_records
        .iter()
        .find(|record| {
            record["name"] == "git-interlock"
                && record["recordType"] == "fix"
                && record["action"] == "repaired"
        })
        .ok_or("doctor fix must report a repaired git-interlock record")?;
    assert_eq!(repaired["name"], "git-interlock");
    assert!(
        repaired["baseline"]
            .as_str()
            .is_some_and(|path| paths_equivalent(Path::new(path), fixture.prior.as_path())),
        "repaired record baseline must match {}: {repaired}",
        fixture.prior.display()
    );
    assert!(
        repaired["backup"]
            .as_str()
            .is_some_and(|path| paths_equivalent(Path::new(path), backup_path.as_path())),
        "repaired record backup must match external archive {}: {repaired}",
        backup_path.display()
    );
    assert_eq!(repaired["protected"], true, "{repaired}");
    assert_eq!(repaired["verified"], true, "{repaired}");
    for root in roots {
        assert!(
            worktrees_contain_root(&repaired["worktrees"], root),
            "repaired record must identify worktree {}: {repaired}",
            root.display()
        );
    }

    let mut archive = zip::ZipArchive::new(fs::File::open(&backup_path)?)?;
    let manifest: Value = {
        let mut entry = archive.by_name("manifest.json")?;
        let mut contents = String::new();
        entry.read_to_string(&mut contents)?;
        serde_json::from_str(&contents)?
    };
    assert!(
        manifest["baseline"]
            .as_str()
            .is_some_and(|path| paths_equivalent(Path::new(path), fixture.prior.as_path())),
        "backup manifest baseline must match {}: {manifest}",
        fixture.prior.display()
    );
    for root in roots {
        assert!(
            worktrees_contain_root(&manifest["worktrees"], root),
            "backup manifest must identify worktree {}: {manifest}",
            root.display()
        );
    }

    assert_eq!(snapshots_after_diagnostic, snapshots_before_diagnostic);
    assert_eq!(
        Repository::open(&fixture.root)?.head()?.target(),
        Some(root_head)
    );
    assert_eq!(
        Repository::open(&fixture.linked)?.head()?.target(),
        Some(linked_head)
    );
    assert_eq!(fs::read(workspace.pending_path("linked"))?, pending_before);
    assert_eq!(
        fs::read(fixture.root.join("tracked.txt"))?,
        root_tracked_before
    );
    assert_eq!(
        fs::read(fixture.linked.join("tracked.txt"))?,
        linked_tracked_before
    );
    assert_eq!(
        fs::read(fixture.prior.join("pre-commit"))?,
        pre_commit_before
    );
    assert_eq!(
        fs::read(fixture.prior.join("post-commit"))?,
        post_commit_before
    );

    for root in roots {
        let status = fixture.cli(root, &["hooks", "status"])?;
        assert!(
            has_true_field(&status, "protected"),
            "hooks status must report protected=true for {}: {status}",
            root.display()
        );
    }

    let message = "Fresh baseline recovery commit";
    let submitted = fixture.cli(
        &fixture.linked,
        &["submit", "-c", "baseline-recovery", "-d", message],
    )?;
    let linked_repository = Repository::open(&fixture.linked)?;
    let commit = linked_repository.head()?.peel_to_commit()?;
    let commit_id = commit.id().to_string();
    assert_eq!(submitted[0]["commit"].as_str(), Some(commit_id.as_str()));
    assert_eq!(commit.message()?, message);
    assert_eq!(fs::read(fixture.prior.join("guard.log"))?, b"guard\n");
    assert_eq!(
        fs::read(fixture.prior.join("pre-commit"))?,
        pre_commit_before
    );
    assert_eq!(
        fs::read(fixture.prior.join("post-commit"))?,
        post_commit_before
    );
    Ok(())
}

#[test]
fn fresh_baseline_recovers_missing_provenance_origin_points_at_linked() -> TestResult {
    assert_fresh_baseline_recovers_missing_provenance(MissingState::OriginPointsAtLinked)
}

#[test]
fn fresh_baseline_recovers_missing_provenance_linked_points_at_itself() -> TestResult {
    assert_fresh_baseline_recovers_missing_provenance(MissingState::LinkedPointsAtItself)
}

#[derive(Debug, PartialEq)]
struct SafetyEvidence {
    hooks: [Vec<(String, Vec<u8>)>; 2],
    metadata: [Option<Vec<u8>>; 2],
    pending: Vec<u8>,
    sources: [Vec<u8>; 2],
    heads: [String; 2],
    user_hooks: [Vec<u8>; 2],
}

fn optional_file(path: &Path) -> TestResult<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn safety_evidence(fixture: &Fixture) -> TestResult<SafetyEvidence> {
    let workspace = WorkspacePaths::from_common_git_dir(Repository::open(&fixture.root)?.path())
        .ok_or("shared Git directory has no repository root")?;
    let head = |root: &Path| -> TestResult<String> {
        Ok(Repository::open(root)?
            .head()?
            .target()
            .ok_or("safety fixture HEAD")?
            .to_string())
    };
    Ok(SafetyEvidence {
        hooks: [
            fixture.snapshot(&fixture.root)?,
            fixture.snapshot(&fixture.linked)?,
        ],
        metadata: [
            optional_file(&Fixture::metadata_path(&fixture.root))?,
            optional_file(&Fixture::metadata_path(&fixture.linked))?,
        ],
        pending: fs::read(workspace.pending_path("linked"))?,
        sources: [
            fs::read(fixture.root.join("tracked.txt"))?,
            fs::read(fixture.linked.join("tracked.txt"))?,
        ],
        heads: [head(&fixture.root)?, head(&fixture.linked)?],
        user_hooks: [
            fs::read(fixture.prior.join("pre-commit"))?,
            fs::read(fixture.prior.join("post-commit"))?,
        ],
    })
}

fn install_synthetic_managed_cycle(fixture: &Fixture) -> TestResult {
    for (root, other) in [
        (&fixture.root, &fixture.linked),
        (&fixture.linked, &fixture.root),
    ] {
        let prior = slash_path(&Fixture::hooks_dir(other));
        let path = Fixture::metadata_path(root);
        let mut metadata: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let active_hooks = PathBuf::from(
            metadata["resolvedHooksPath"]
                .as_str()
                .ok_or("cycle active managed path")?,
        );
        let managed = slash_path(&active_hooks);
        metadata["priorHooksPath"] = json!(prior);
        metadata["resolvedHooksPath"] = json!(managed);
        metadata["currentConfig"] = json!(managed);
        let generation = metadata["generation"]
            .as_u64()
            .ok_or("native cycle generation")?
            .to_string();
        let fields = [
            metadata["priorHooksPath"]
                .as_str()
                .ok_or("cycle prior path")?,
            metadata["resolvedHooksPath"]
                .as_str()
                .ok_or("cycle managed path")?,
            metadata["scope"].as_str().ok_or("cycle scope")?,
            &generation,
            metadata["capturedAt"]
                .as_str()
                .ok_or("cycle capture time")?,
            metadata["currentConfig"]
                .as_str()
                .ok_or("cycle current configuration")?,
        ];
        let mut hasher = Sha256::new();
        for field in fields {
            hasher.update(field.as_bytes());
            hasher.update([0]);
        }
        let token = hasher.finalize();
        metadata["restorationToken"] = json!(token
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>());
        fs::write(&path, serde_json::to_vec_pretty(&metadata)?)?;
        fs::write(active_hooks.join("prior.path"), format!("{prior}\n"))?;
    }
    Ok(())
}

fn refusal_issue(output: &Output) -> TestResult<String> {
    let response: Value = serde_json::from_slice(&output.stdout)?;
    let records = response["data"]
        .as_array()
        .ok_or("doctor refusal data must be a record array")?;
    let issue = records
        .iter()
        .find(|record| record["name"] == "git-interlock" && record["recordType"] == "issue")
        .ok_or("doctor refusal must report a git-interlock issue")?;
    Ok(issue.to_string().to_ascii_lowercase())
}

#[test]
fn fresh_baseline_safety() -> TestResult {
    let fixture = Fixture::new()?;
    fixture.prepare_linked_change("cycle-safety")?;
    install_synthetic_managed_cycle(&fixture)?;
    let cycle_error = lifecycle_hook_path(&fixture.linked, "pre-commit").unwrap_err();
    assert!(
        cycle_error.contains("cyclic Git interlock prior hooks path"),
        "authenticated cycle diagnostic: {cycle_error}"
    );
    let before = safety_evidence(&fixture)?;
    let doctor = fixture.output(&fixture.linked, &["doctor"])?;
    let doctor_response: Value = serde_json::from_slice(&doctor.stdout)?;
    let doctor_records = doctor_response["data"]
        .as_array()
        .ok_or("doctor data must be a record array")?
        .clone();
    assert_eq!(
        safety_evidence(&fixture)?,
        before,
        "doctor must be read-only"
    );

    let baseline = slash_path(&fixture.prior);
    let backup_path = fixture.base.join("managed-cycle-backup.zip");
    let backup = slash_path(&backup_path);
    let fix = fixture.output(
        &fixture.linked,
        &["doctor", "fix", "-p", &baseline, "-o", &backup],
    )?;
    assert_eq!(
        fix.status.code(),
        Some(0),
        "doctor fix must recover an authenticated managed-hook cycle: {}",
        output_text(&fix)
    );
    let fix_response: Value = serde_json::from_slice(&fix.stdout)?;
    let prior_issue = doctor_records
        .iter()
        .find(|record| record["name"] == "git-interlock" && record["ok"] == false)
        .ok_or("prior doctor must report a git-interlock issue")?;
    let diagnostic = prior_issue.to_string().to_ascii_lowercase();
    assert!(
        diagnostic.contains("cycle"),
        "cycle diagnostic: {prior_issue}"
    );
    for root in [&fixture.root, &fixture.linked] {
        assert!(
            worktrees_contain_root(&prior_issue["worktrees"], root),
            "cycle diagnostic must identify {}: {prior_issue}",
            root.display()
        );
    }
    let fixed = fix_response["data"]
        .as_array()
        .and_then(|records| {
            records.iter().find(|record| {
                record["name"] == "git-interlock"
                    && record["recordType"] == "fix"
                    && record["action"] == "repaired"
            })
        })
        .ok_or("cycle repair must report a repaired git-interlock record")?;
    assert_eq!(fixed["protected"], true, "{fixed}");
    assert_eq!(fixed["verified"], true, "{fixed}");

    let after_fix = safety_evidence(&fixture)?;
    assert_eq!(after_fix.pending, before.pending);
    assert_eq!(after_fix.sources, before.sources);
    assert_eq!(after_fix.heads, before.heads);
    assert_eq!(after_fix.user_hooks, before.user_hooks);
    for root in [
        &fixture.root,
        &fixture.linked,
        &fixture.root,
        &fixture.linked,
    ] {
        let hooks = fixture.cli(root, &["hooks", "status"])?;
        assert!(
            has_true_field(&hooks, "protected"),
            "hooks status must preserve protection for {}: {hooks}",
            root.display()
        );
        fixture.cli(root, &["status"])?;
    }
    fixture.cli(
        &fixture.linked,
        &[
            "submit",
            "-c",
            "cycle-safety",
            "-d",
            "Authenticated cycle recovery",
        ],
    )?;
    assert_eq!(fs::read(fixture.prior.join("guard.log"))?, b"guard\n");
    assert_eq!(
        fs::read(fixture.prior.join("pre-commit"))?,
        before.user_hooks[0]
    );

    for case in 0..3 {
        let fixture = Fixture::new()?;
        fixture.prepare_linked_change("unsafe-backup")?;
        fs::remove_file(Fixture::metadata_path(&fixture.root))?;
        let before = safety_evidence(&fixture)?;
        let baseline = match case {
            2 => slash_path(&Fixture::hooks_dir(&fixture.root)),
            _ => slash_path(&fixture.prior),
        };
        let (backup_path, sentinel, required) = match case {
            0 => {
                let path = fixture.base.join("existing-backup.zip");
                let bytes = b"sentinel backup".to_vec();
                fs::write(&path, &bytes)?;
                (path, Some(bytes), vec!["backup", "exist"])
            }
            1 => (
                fixture.root.join(".sd").join("internal-backup.zip"),
                None,
                vec!["external", "backup"],
            ),
            _ => (
                fixture.base.join("managed-baseline-backup.zip"),
                None,
                vec!["managed", "baseline"],
            ),
        };
        let backup = slash_path(&backup_path);
        let output = fixture.output(
            &fixture.linked,
            &["doctor", "fix", "-p", &baseline, "-o", &backup],
        )?;
        assert_eq!(output.status.code(), Some(1), "{}", output_text(&output));
        let issue = refusal_issue(&output)?;
        assert!(
            required.iter().all(|word| issue.contains(word)),
            "unsafe backup refusal must name {required:?}: {issue}"
        );
        assert_eq!(safety_evidence(&fixture)?, before);
        if let Some(bytes) = sentinel {
            assert_eq!(fs::read(backup_path)?, bytes);
        }
    }

    let fixture = Fixture::new()?;
    fixture.prepare_linked_change("unsafe-lease")?;
    fs::remove_file(Fixture::metadata_path(&fixture.root))?;
    let before = safety_evidence(&fixture)?;
    let workspace = WorkspacePaths::from_common_git_dir(Repository::open(&fixture.root)?.path())
        .ok_or("shared Git directory has no repository root")?;
    let mut lease = soda_rs::locks::LockGuard::acquire(workspace.worktree_dir("linked"))?;
    let baseline = slash_path(&fixture.prior);
    let backup = slash_path(&fixture.base.join("leased-backup.zip"));
    let output = fixture.output(
        &fixture.linked,
        &["doctor", "fix", "-p", &baseline, "-o", &backup],
    );
    lease.release()?;
    let output = output?;
    assert_eq!(output.status.code(), Some(1), "{}", output_text(&output));
    let issue = refusal_issue(&output)?;
    assert!(
        ["busy", "lock", "lease"]
            .iter()
            .any(|word| issue.contains(word)),
        "lease refusal must identify the busy lock: {issue}"
    );
    assert_eq!(safety_evidence(&fixture)?, before);
    Ok(())
}

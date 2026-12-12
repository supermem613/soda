use git2::{IndexAddOption, Repository, RepositoryInitOptions, Signature, WorktreeAddOptions};
use serde_json::{json, Value};
use soda_rs::hook_protocol::{
    lifecycle_hook_path, run_guard_hook_result, run_lifecycle_hook, HookOutcome,
};
use soda_rs::interlock::hook_body;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::SystemTime;
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

const MANAGED_HOOK_NAMES: [&str; 3] = ["pre-commit", "pre-push", "reference-transaction"];

struct Fixture {
    base: PathBuf,
    origin: PathBuf,
    linked: PathBuf,
    home: PathBuf,
    common_hooks: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        Self::new_impl(false)
    }

    fn new_with_origin_provenance() -> TestResult<Self> {
        Self::new_impl(true)
    }

    fn new_impl(keep_origin_provenance: bool) -> TestResult<Self> {
        let base = std::env::temp_dir().join(format!("Soda-Shared-Legacy-{}", Uuid::new_v4()));
        let mut fixture = Self {
            origin: base.join("origin"),
            linked: base.join("linked"),
            home: base.join("home"),
            common_hooks: base.join("origin").join(".git").join("hooks"),
            base,
        };
        fs::create_dir_all(&fixture.home)?;
        fs::write(fixture.global_config(), b"")?;

        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&fixture.origin, &options)?;
        {
            let mut config = repository.config()?;
            config.set_str("user.name", "Soda shared legacy fixture")?;
            config.set_str("user.email", "shared-legacy@example.invalid")?;
            config.set_bool("core.autocrlf", false)?;
        }
        fs::write(fixture.origin.join("tracked.txt"), "original\n")?;
        let mut index = repository.index()?;
        index.add_all(["tracked.txt"], IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree = repository.find_tree(index.write_tree()?)?;
        let signature = Signature::now(
            "Soda shared legacy fixture",
            "shared-legacy@example.invalid",
        )?;
        repository.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Seed shared legacy fixture",
            &tree,
            &[],
        )?;
        drop(tree);
        drop(repository);

        fixture.cli(&fixture.origin, &["init"])?;
        let managed_dir = Self::managed_hooks_dir(&fixture.origin);
        let metadata_path = Self::interlock_metadata_path(&fixture.origin);
        let metadata: Value = serde_json::from_slice(&fs::read(&metadata_path)?)?;
        let captured_prior = metadata["priorHooksPath"]
            .as_str()
            .ok_or("origin init priorHooksPath")?;
        assert_eq!(
            captured_prior, "",
            "fixture must begin with no configured prior hooks path"
        );
        let prior_path = managed_dir.join("prior.path");
        if prior_path.is_file() {
            let pointer = fs::read_to_string(&prior_path)?;
            assert!(
                pointer.is_empty() || pointer == "\n" || pointer == "\r\n",
                "do not remove a nonempty prior.path pointer: {pointer:?}"
            );
            fs::remove_file(&prior_path)?;
        }
        if !keep_origin_provenance {
            fs::remove_file(&metadata_path)?;
        }

        let repository = Repository::open(&fixture.origin)?;
        let configured = repository.config()?.get_string("core.hooksPath")?;
        assert_eq!(
            canonical_slash_path(Path::new(&configured)),
            canonical_slash_path(&managed_dir)
        );
        for (name, blocked_verb, guidance) in [
            ("pre-commit", "commit", "sd submit"),
            ("reference-transaction", "commit", "sd submit"),
            ("pre-push", "push", "sd push"),
        ] {
            assert_eq!(
                fs::read(managed_dir.join(name))?,
                hook_body(blocked_verb, guidance).as_bytes(),
                "origin managed guard {name}"
            );
        }

        let origin_repository = Repository::open(&fixture.origin)?;
        let common_hooks = origin_repository.path().join("hooks");
        let commit = origin_repository.head()?.peel_to_commit()?;
        let branch = origin_repository.branch("linked", &commit, false)?;
        let mut worktree_options = WorktreeAddOptions::new();
        worktree_options.reference(Some(branch.get()));
        origin_repository.worktree("linked", &fixture.linked, Some(&worktree_options))?;
        fixture.prepare_linked_hook_lease()?;

        fixture.common_hooks = common_hooks;
        Ok(fixture)
    }

    fn global_config(&self) -> PathBuf {
        self.home.join("gitconfig")
    }

    fn shared_git_config(&self) -> PathBuf {
        self.origin.join(".git").join("config")
    }

    fn managed_hooks_dir(root: &Path) -> PathBuf {
        if let Ok(repository) = Repository::open(root) {
            if let Ok(config) = repository.config() {
                if let Ok(configured) = config.get_string("core.hooksPath") {
                    let path = PathBuf::from(&configured);
                    let resolved = if path.is_absolute() {
                        path
                    } else {
                        root.join(path)
                    };
                    if resolved.is_dir() {
                        return resolved;
                    }
                }
            }
        }
        root.join(".sd").join("git-hooks")
    }

    fn interlock_metadata_path(root: &Path) -> PathBuf {
        root.join(".sd").join("git-hooks-meta.json")
    }

    fn prepare_linked_hook_lease(&self) -> TestResult {
        let hooks_dir = self.linked.join(".sd").join("git-hooks");
        fs::create_dir_all(&hooks_dir)?;
        fs::write(hooks_dir.join(".lock"), b"")?;
        let mut entries = fs::read_dir(hooks_dir)?
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>, _>>()?;
        entries.sort();
        assert_eq!(entries, [".lock"]);
        Ok(())
    }

    fn output(&self, root: &Path, args: &[&str]) -> TestResult<Output> {
        Ok(crate::support::native_cli::run_in_process_output(
            root, &self.home, args,
        ))
    }

    fn cli(&self, root: &Path, args: &[&str]) -> TestResult<Value> {
        let output = self.output(root, args)?;
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        let response: Value = serde_json::from_slice(&output.stdout)?;
        assert_eq!(response["ok"], true, "{response}");
        Ok(response["data"].clone())
    }

    fn policy_snapshot(&self) -> TestResult<PolicySnapshot> {
        let managed_dir = Self::managed_hooks_dir(&self.origin);
        let mut manifest = Vec::new();
        let mut managed_files = Vec::new();
        for entry in fs::read_dir(&managed_dir)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if !file_type.is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("unexpected managed hook entry: {}", entry.path().display()),
                )
                .into());
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let metadata = entry.metadata()?;
            managed_files.push(ManagedFileSnapshot {
                name: name.clone(),
                bytes: fs::read(entry.path())?,
                modified: metadata.modified()?,
            });
            manifest.push(name);
        }
        let managed_root = self.origin.join(".sd").join("git-hooks");
        if managed_dir != managed_root {
            let lock_path = managed_root.join(".lock");
            if lock_path.is_file() {
                let metadata = fs::metadata(&lock_path)?;
                managed_files.push(ManagedFileSnapshot {
                    name: ".lock".to_owned(),
                    bytes: fs::read(&lock_path)?,
                    modified: metadata.modified()?,
                });
                manifest.push(".lock".to_owned());
            }
        }
        manifest.sort();
        managed_files.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(PolicySnapshot {
            shared_git_config: fs::read(self.shared_git_config())?,
            interlock_metadata: optional_file(&Self::interlock_metadata_path(&self.origin))?,
            managed_files,
            manifest,
        })
    }

    fn set_linked_repo_path_for_doctor(&self) -> TestResult {
        let path = self.origin.join(".sd").join("meta.json");
        let mut metadata: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let root = slash_path(&self.linked);
        metadata["repoPath"] = json!(format!("{root}/"));
        fs::write(path, serde_json::to_vec(&metadata)?)?;
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.base) {
            eprintln!(
                "failed to remove shared legacy fixture {}: {error}",
                self.base.display()
            );
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct ManagedFileSnapshot {
    name: String,
    bytes: Vec<u8>,
    modified: SystemTime,
}

#[derive(Debug, Eq, PartialEq)]
struct PolicySnapshot {
    shared_git_config: Vec<u8>,
    interlock_metadata: Option<Vec<u8>>,
    managed_files: Vec<ManagedFileSnapshot>,
    manifest: Vec<String>,
}

#[derive(Clone, Copy, Debug)]
enum RefusalState {
    StaleGuard,
    MissingGuard,
    PriorPathPointer,
    DeveloperDisabled,
}

impl RefusalState {
    fn label(self) -> &'static str {
        match self {
            Self::StaleGuard => "stale guard content",
            Self::MissingGuard => "missing guard",
            Self::PriorPathPointer => "prior.path pointer",
            Self::DeveloperDisabled => ".developer-disabled",
        }
    }
}

fn optional_file(path: &Path) -> TestResult<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn canonical_slash_path(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy();
    let stripped = text
        .strip_prefix(r"\\?\UNC\")
        .map(|unc| format!(r"\\{unc}"))
        .or_else(|| text.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| text.into_owned());
    stripped.replace('\\', "/")
}

fn output_text(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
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

fn write_hook(path: &Path, body: &[u8]) -> TestResult {
    fs::write(path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn legacy_linked_commands_refuse_and_journal_preserves_policy(
    fixture: &Fixture,
    label: &str,
) -> TestResult {
    let opened = fixture.output(&fixture.linked, &["opened"])?;
    assert_eq!(
        opened.status.code(),
        Some(1),
        "{label}: normal opened command must refuse broken/unmigrated legacy interlock\n{}",
        output_text(&opened)
    );
    let opened_response: Value = serde_json::from_slice(&opened.stdout)?;
    assert_eq!(
        opened_response["ok"], false,
        "{label}: opened refusal must report ok false: {opened_response}"
    );

    let journal = fixture.output(&fixture.linked, &["journal", "-m", "5"])?;
    assert_eq!(
        journal.status.code(),
        Some(0),
        "{label}: read-only journal must succeed\n{}",
        output_text(&journal)
    );
    let journal_response: Value = serde_json::from_slice(&journal.stdout)?;
    assert_eq!(
        journal_response["ok"], true,
        "{label}: journal must report ok true: {journal_response}"
    );
    Ok(())
}

#[test]
fn native_empty_prior_baseline_survives_linked_worktree_adoption() -> TestResult {
    let fixture = Fixture::new_with_origin_provenance()?;
    fixture.cli(&fixture.linked, &["init"])?;

    let origin_opened = fixture.output(&fixture.origin, &["opened"])?;
    assert_eq!(
        origin_opened.status.code(),
        Some(0),
        "origin opened after linked adoption:\n{}",
        output_text(&origin_opened)
    );
    let response: Value = serde_json::from_slice(&origin_opened.stdout)?;
    assert_eq!(response["ok"], true, "{response}");

    let linked_status = fixture.cli(&fixture.linked, &["hooks", "status"])?;
    assert_eq!(linked_status["healthy"], true);
    assert_eq!(linked_status["protected"], true);
    Ok(())
}

#[test]
fn doctor_fix_accepts_shared_legacy_hooks_without_local_workspace() -> TestResult {
    let fixture = Fixture::new()?;
    let linked_workspace = fixture.linked.join(".sd");
    let linked_hooks = linked_workspace.join("git-hooks");
    fs::remove_file(linked_hooks.join(".lock"))?;
    fs::remove_dir(&linked_hooks)?;
    fs::remove_dir(&linked_workspace)?;

    let pre_doctor = fixture.output(&fixture.linked, &["hooks", "status"])?;
    assert_eq!(
        pre_doctor.status.code(),
        Some(1),
        "normal hooks status must refuse provenance-less legacy hooks before doctor migration:\n{}",
        output_text(&pre_doctor)
    );
    assert!(
        output_text(&pre_doctor).contains("sd doctor fix"),
        "expected `sd doctor fix` hint:\n{}",
        output_text(&pre_doctor)
    );

    let repaired = fixture.output(&fixture.origin, &["doctor", "fix"])?;
    assert_eq!(
        repaired.status.code(),
        Some(0),
        "doctor fix must migrate verified shared legacy guards when the linked checkout has no local workspace:\n{}",
        output_text(&repaired)
    );
    let policy_after_migration = fixture.policy_snapshot()?;
    let linked_status = fixture.cli(&fixture.linked, &["hooks", "status"])?;
    assert_eq!(linked_status["healthy"], true);
    assert_eq!(linked_status["protected"], true);
    let second_repair = fixture.output(&fixture.origin, &["doctor", "fix"])?;
    assert_eq!(
        second_repair.status.code(),
        Some(0),
        "repeat doctor fix must preserve migrated shared hooks:\n{}",
        output_text(&second_repair)
    );
    assert_eq!(
        fixture.policy_snapshot()?,
        policy_after_migration,
        "repeat doctor fix must preserve the migrated shared configuration, guard bytes, and provenance"
    );
    Ok(())
}

#[test]
fn sidequest_finish_preserves_healthy_legacy_origin_hooks() -> TestResult {
    assert_finish_preserves_legacy_origin("legacy-finish-merge", true)
}

#[test]
fn empty_sidequest_finish_preserves_healthy_legacy_origin_hooks() -> TestResult {
    assert_finish_preserves_legacy_origin("legacy-finish-empty", false)
}

fn assert_finish_preserves_legacy_origin(name: &str, with_commit: bool) -> TestResult {
    let fixture = Fixture::new()?;
    let refused_start =
        fixture.output(&fixture.origin, &["sidequest", "start", name, "-s", "off"])?;
    assert_eq!(
        refused_start.status.code(),
        Some(1),
        "sidequest start must refuse unmigrated provenance-less legacy hooks:\n{}",
        output_text(&refused_start)
    );
    assert!(
        output_text(&refused_start).contains("sd doctor fix"),
        "expected `sd doctor fix` hint:\n{}",
        output_text(&refused_start)
    );

    fixture.cli(&fixture.origin, &["doctor", "fix"])?;
    let policy_before = fixture.policy_snapshot()?;
    let started = fixture.cli(&fixture.origin, &["sidequest", "start", name, "-s", "off"])?;
    let sidequest = PathBuf::from(started[0]["path"].as_str().ok_or("sidequest path")?);
    let expected_bytes = if with_commit {
        fs::write(sidequest.join("tracked.txt"), "finished legacy edit\n")?;
        fixture.cli(
            &sidequest,
            &["submit", "-d", "Preserve the legacy origin policy"],
        )?;
        b"finished legacy edit\n".as_slice()
    } else {
        b"original\n".as_slice()
    };

    let finished = fixture.output(&fixture.origin, &["sidequest", "finish", name])?;
    assert_eq!(
        finished.status.code(),
        Some(0),
        "finish must preserve migrated origin-owned hooks:\n{}",
        output_text(&finished)
    );
    let response: Value = serde_json::from_slice(&finished.stdout)?;
    let receipt = &response["data"][0];
    assert_eq!(receipt["status"], "finished");
    assert_eq!(receipt["cleanup"], "pruned");
    let repository = Repository::open(&fixture.origin)?;
    assert_eq!(
        repository.head()?.peel_to_commit()?.id().to_string(),
        receipt["commit"].as_str().ok_or("finished commit")?,
        "the finish receipt must identify the origin commit"
    );
    assert_eq!(
        fs::read(fixture.origin.join("tracked.txt"))?,
        expected_bytes
    );
    let status = fixture.cli(&fixture.origin, &["hooks", "status"])?;
    assert_eq!(status["healthy"], true);
    assert_eq!(status["protected"], true);
    assert_eq!(status["isManaged"], true);
    assert_eq!(
        fixture.policy_snapshot()?,
        policy_before,
        "finish must preserve the migrated origin hook configuration, guard bytes, and provenance"
    );
    Ok(())
}

#[test]
fn healthy_legacy_origin_supports_sidequest_commands_without_policy_change() -> TestResult {
    let fixture = Fixture::new()?;

    // Principle #8: normal commands refuse provenance-less legacy hooks until `sd doctor fix`.
    let pre_doctor = fixture.output(&fixture.origin, &["hooks", "status"])?;
    assert_eq!(
        pre_doctor.status.code(),
        Some(1),
        "normal hooks status must refuse provenance-less legacy hooks:\n{}",
        output_text(&pre_doctor)
    );
    assert!(
        output_text(&pre_doctor).contains("sd doctor fix"),
        "expected `sd doctor fix` hint:\n{}",
        output_text(&pre_doctor)
    );
    let unmigrated_policy = fixture.policy_snapshot()?;
    legacy_linked_commands_refuse_and_journal_preserves_policy(
        &fixture,
        "unmigrated linked workspace",
    )?;
    assert_eq!(
        fixture.policy_snapshot()?,
        unmigrated_policy,
        "unmigrated linked opened and journal commands must preserve the exact shared hook policy"
    );

    // Migrate cleanly through `sd doctor fix`, then verify origin and linked worktree operations.
    fixture.cli(&fixture.linked, &["doctor", "fix"])?;

    let origin_status = fixture.cli(&fixture.origin, &["hooks", "status"])?;
    assert!(
        has_true_field(&origin_status, "healthy"),
        "origin hooks status must report healthy after doctor migration: {origin_status}"
    );
    assert!(
        has_true_field(&origin_status, "protected"),
        "origin hooks status must report protected after doctor migration: {origin_status}"
    );

    let policy_before = fixture.policy_snapshot()?;
    let mut guard_names = policy_before
        .managed_files
        .iter()
        .filter(|file| MANAGED_HOOK_NAMES.contains(&file.name.as_str()))
        .map(|file| file.name.clone())
        .collect::<Vec<_>>();
    guard_names.sort();
    let mut expected_guards = MANAGED_HOOK_NAMES.map(str::to_owned).to_vec();
    expected_guards.sort();
    assert_eq!(
        guard_names, expected_guards,
        "origin generated guard inventory"
    );
    assert_eq!(
        guard_names.len(),
        MANAGED_HOOK_NAMES.len(),
        "three generated guards must remain installed"
    );
    let lock_sentinel = policy_before
        .manifest
        .iter()
        .find(|name| name.as_str() == ".lock")
        .cloned()
        .ok_or("origin managed hook directory lock sentinel")?;
    let mut expected_manifest = MANAGED_HOOK_NAMES.map(str::to_owned).to_vec();
    expected_manifest.push(lock_sentinel);
    expected_manifest.sort();
    assert_eq!(
        policy_before.manifest, expected_manifest,
        "origin managed hook directory manifest"
    );

    let journal = fixture.output(&fixture.linked, &["journal", "-m", "5"])?;
    assert_eq!(
        journal.status.code(),
        Some(0),
        "shared legacy sidequest journal must succeed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&journal.stdout),
        String::from_utf8_lossy(&journal.stderr)
    );
    let journal_response: Value = serde_json::from_slice(&journal.stdout)?;
    assert_eq!(journal_response["ok"], true, "{journal_response}");

    fixture.cli(&fixture.linked, &["change", "legacy-reuse"])?;
    fs::write(fixture.linked.join("tracked.txt"), "changed\n")?;
    fixture.cli(
        &fixture.linked,
        &["assign", "-c", "legacy-reuse", "tracked.txt"],
    )?;

    let pre_commit = fixture.common_hooks.join("pre-commit");
    let post_commit = fixture.common_hooks.join("post-commit");
    write_hook(&pre_commit, b"#!/bin/sh\nprintf 'original:%s\\n' \"$1\"\n")?;
    write_hook(&post_commit, b"#!/bin/sh\nprintf 'original:%s\\n' \"$1\"\n")?;
    assert_eq!(
        lifecycle_hook_path(&fixture.linked, "pre-commit")?,
        Some(pre_commit.clone()),
        "linked guard must resolve the common Git hook path"
    );
    let guard = run_guard_hook_result(
        &fixture.linked,
        "pre-commit",
        ["prepared"],
        Vec::<u8>::new(),
    )
    .expect("original linked guard result");
    assert_eq!(guard.outcome, HookOutcome::Success, "{guard:?}");
    assert_eq!(guard.exit_code, 0, "{guard:?}");
    assert_eq!(guard.output_preview.trim(), "original:prepared");
    assert_eq!(
        lifecycle_hook_path(&fixture.linked, "post-commit")?,
        Some(post_commit),
        "linked lifecycle hook must resolve the common Git hook path"
    );
    let lifecycle = run_lifecycle_hook(&fixture.linked, "post-commit", ["committed"], false, false)
        .expect("original linked lifecycle result");
    assert_eq!(lifecycle.outcome, HookOutcome::Success, "{lifecycle:?}");
    assert_eq!(lifecycle.exit_code, 0, "{lifecycle:?}");
    assert_eq!(lifecycle.output_preview.trim(), "original:committed");

    let description = "Reuse the healthy legacy origin dispatcher";
    let submitted = fixture.cli(
        &fixture.linked,
        &["submit", "-c", "legacy-reuse", "-d", description],
    )?;
    let repository = Repository::open(&fixture.linked)?;
    let commit = repository.head()?.peel_to_commit()?;
    let commit_id = commit.id().to_string();
    assert_eq!(
        submitted[0]["commit"].as_str(),
        Some(commit_id.as_str()),
        "submitted commit must match linked HEAD"
    );
    assert_eq!(commit.message()?, description);
    let tree = commit.tree()?;
    let tracked = repository.find_blob(tree.get_path(Path::new("tracked.txt"))?.id())?;
    assert_eq!(tracked.content(), b"changed\n");

    fixture.cli(&fixture.linked, &["change", "legacy-rejection"])?;
    fs::write(fixture.linked.join("tracked.txt"), "rejected edit\n")?;
    fixture.cli(
        &fixture.linked,
        &["assign", "-c", "legacy-rejection", "tracked.txt"],
    )?;
    write_hook(
        &pre_commit,
        b"#!/bin/sh\nprintf 'original rejection\\n' >&2\nexit 9\n",
    )?;
    let rejecting_guard = run_guard_hook_result(
        &fixture.linked,
        "pre-commit",
        ["prepared"],
        Vec::<u8>::new(),
    )
    .expect("original rejecting guard result");
    assert_eq!(
        rejecting_guard.outcome,
        HookOutcome::Failed,
        "{rejecting_guard:?}"
    );
    assert_eq!(rejecting_guard.exit_code, 9, "{rejecting_guard:?}");
    assert_eq!(rejecting_guard.output_preview.trim(), "original rejection");

    let head_before_rejection = repository.head()?.target().ok_or("linked HEAD")?;
    let rejection = fixture.output(
        &fixture.linked,
        &[
            "submit",
            "-c",
            "legacy-rejection",
            "-d",
            "Retain rejected legacy-origin edit",
        ],
    )?;
    assert_eq!(
        rejection.status.code(),
        Some(1),
        "rejecting original guard must block the second submission\n{}",
        output_text(&rejection)
    );
    assert!(
        output_text(&rejection).contains("original rejection"),
        "second submission must report original guard rejection:\n{}",
        output_text(&rejection)
    );
    let rejection_response: Value = serde_json::from_slice(&rejection.stdout)?;
    assert_eq!(rejection_response["ok"], false, "{rejection_response}");
    assert_eq!(
        Repository::open(&fixture.linked)?.head()?.target(),
        Some(head_before_rejection)
    );
    assert_eq!(
        fs::read(fixture.linked.join("tracked.txt"))?,
        b"rejected edit\n"
    );

    fixture.set_linked_repo_path_for_doctor()?;
    let doctor = fixture.output(&fixture.linked, &["doctor"])?;
    assert_eq!(
        doctor.status.code(),
        Some(0),
        "linked doctor must accept the invalidated stat cache for verified dirty worktree paths:\n{}",
        output_text(&doctor)
    );
    let doctor_response: Value = serde_json::from_slice(&doctor.stdout)?;
    assert_eq!(doctor_response["ok"], true, "{doctor_response}");
    let issues = doctor_response["data"].as_array().ok_or("doctor records")?;
    assert_eq!(
        issues,
        &Vec::<Value>::new(),
        "linked doctor must preserve the healthy shared hook policy and verified dirty worktree fallback"
    );

    assert_eq!(
        fixture.policy_snapshot()?,
        policy_before,
        "linked commands must preserve exact shared Git configuration, origin provenance, managed guard bytes, modification times and manifest"
    );
    Ok(())
}

#[test]
fn legacy_origin_refusals_preserve_exact_policy() -> TestResult {
    for state in [
        RefusalState::StaleGuard,
        RefusalState::MissingGuard,
        RefusalState::PriorPathPointer,
        RefusalState::DeveloperDisabled,
    ] {
        let fixture = Fixture::new()?;
        let hooks_dir = Fixture::managed_hooks_dir(&fixture.origin);
        match state {
            RefusalState::StaleGuard => {
                fs::write(hooks_dir.join("pre-commit"), b"#!/bin/sh\nexit 0\n")?;
            }
            RefusalState::MissingGuard => {
                fs::remove_file(hooks_dir.join("pre-commit"))?;
            }
            RefusalState::PriorPathPointer => {
                fs::write(
                    hooks_dir.join("prior.path"),
                    format!("{}\n", slash_path(&fixture.common_hooks)),
                )?;
            }
            RefusalState::DeveloperDisabled => {
                fs::write(hooks_dir.join(".developer-disabled"), b"fixture refusal")?;
            }
        }

        let before = fixture.policy_snapshot()?;
        legacy_linked_commands_refuse_and_journal_preserves_policy(&fixture, state.label())?;
        assert_eq!(
            fixture.policy_snapshot()?,
            before,
            "{}: linked journal must preserve the exact shared Git configuration and hook policy",
            state.label()
        );
    }
    Ok(())
}

fn legacy_flat_hook_body_with_disabled(blocked_verb: &str, guidance: &str) -> String {
    [
        "#!/bin/sh",
        "",
        "hook_dir=$(CDPATH= cd -- \"$(dirname \"$0\")\" && pwd)",
        "hook_path=$0",
        "prior_dir_file=\"$hook_dir/prior.path\"",
        "prior_hook_path=",
        "if [ -f \"$prior_dir_file\" ]; then",
        "  IFS= read -r prior_dir < \"$prior_dir_file\" || true",
        "  prior_hook_path=\"$prior_dir/$(basename \"$hook_path\")\"",
        "fi",
        "guard_path=\"$hook_dir/.dispatching-$(basename \"$hook_path\")\"",
        "",
        "if [ -f \"$guard_path\" ]; then",
        "  echo 'soda: managed hook recursion detected' >&2",
        "  exit 1",
        "fi",
        "",
        "if [ \"${SODA_GIT_INTERLOCK_ALLOW-}\" = \"1\" ] || [ \"$(git config --bool --get soda.gitInterlock.allow 2>/dev/null)\" = \"true\" ]; then",
        "  if [ -n \"$prior_hook_path\" ] && [ -f \"$prior_hook_path\" ]; then",
        "    : > \"$guard_path\"",
        "    \"$prior_hook_path\" \"$@\"",
        "    status=$?",
        "    rm -f \"$guard_path\"",
        "    exit \"$status\"",
        "  fi",
        "  exit 0",
        "fi",
        "",
        "if [ -f \"$hook_dir/.developer-disabled\" ] || [ -f \"$hook_dir/.disabled\" ]; then",
        "  exit 0",
        "fi",
        "",
        &format!("echo 'soda: raw git {blocked_verb} blocked in this sd-powered repo' >&2"),
        &format!("echo 'Use \"{guidance}\" instead.' >&2"),
        "exit 1",
        "",
    ]
    .join("\n")
}

fn replace_with_legacy_flat_managed_hooks(root: &Path) -> TestResult {
    let hooks_root = root.join(".sd").join("git-hooks");
    if hooks_root.exists() {
        fs::remove_dir_all(&hooks_root)?;
    }
    fs::create_dir_all(&hooks_root)?;
    for (name, blocked_verb, guidance) in [
        ("pre-commit", "commit", "sd submit"),
        ("reference-transaction", "commit", "sd submit"),
        ("pre-push", "push", "sd push"),
    ] {
        fs::write(
            hooks_root.join(name),
            legacy_flat_hook_body_with_disabled(blocked_verb, guidance),
        )?;
    }
    let metadata_path = Fixture::interlock_metadata_path(root);
    if metadata_path.exists() {
        fs::remove_file(&metadata_path)?;
    }
    Ok(())
}

#[test]
fn doctor_fix_migrates_legacy_flat_hooks_without_provenance_when_hooks_path_is_dev_null_or_unset(
) -> TestResult {
    for configured_hooks_path in [Some("/dev/null"), None] {
        let label = configured_hooks_path.unwrap_or("<unset>");
        let fixture = Fixture::new()?;
        replace_with_legacy_flat_managed_hooks(&fixture.origin)?;
        {
            let repository = Repository::open(&fixture.origin)?;
            let mut config = repository.config()?;
            match configured_hooks_path {
                Some(value) => config.set_str("core.hooksPath", value)?,
                None => config.remove("core.hooksPath")?,
            }
        }

        let pre_status = fixture.output(&fixture.origin, &["hooks", "status"])?;
        assert_eq!(
            pre_status.status.code(),
            Some(1),
            "{label}: normal hooks status must refuse unmigrated legacy hooks:\n{}",
            output_text(&pre_status)
        );
        assert!(
            output_text(&pre_status).contains("sd doctor fix"),
            "{label}: hooks status must point at `sd doctor fix` instead of manual provenance recovery:\n{}",
            output_text(&pre_status)
        );

        let config_before_doctor = fs::read(fixture.shared_git_config())?;
        let pre_doctor_output = fixture.output(&fixture.origin, &["doctor"])?;
        assert_eq!(
            pre_doctor_output.status.code(),
            Some(1),
            "{label}: read-only doctor must exit non-zero while legacy issue is unfixed:\n{}",
            output_text(&pre_doctor_output)
        );
        let pre_doctor: Value = serde_json::from_slice(&pre_doctor_output.stdout)?;
        assert_eq!(pre_doctor["ok"], true, "{label}: {pre_doctor}");
        let pre_issues = pre_doctor["data"].as_array().ok_or("doctor records")?;
        assert!(
            pre_issues
                .iter()
                .any(|item| item["issueKind"] == "legacy-git-interlock"),
            "{label}: read-only doctor must report legacy-git-interlock: {pre_doctor}"
        );
        assert_eq!(
            fs::read(fixture.shared_git_config())?,
            config_before_doctor,
            "{label}: read-only doctor must not mutate .git/config"
        );

        let repaired = fixture.cli(&fixture.origin, &["doctor", "fix"])?;
        let repair_records = repaired.as_array().ok_or("doctor fix records")?;
        assert!(
            repair_records.iter().all(|item| item["ok"] != false),
            "{label}: doctor fix must repair provenance-less legacy hooks automatically without -p/-o: {repaired}"
        );

        let post_doctor = fixture.cli(&fixture.origin, &["doctor"])?;
        assert_eq!(
            post_doctor.as_array().map(Vec::len),
            Some(0),
            "{label}: doctor must be clean after automatic migration: {post_doctor}"
        );

        let hooks_status = fixture.cli(&fixture.origin, &["hooks", "status"])?;
        assert_eq!(
            hooks_status["healthy"], true,
            "{label}: hooks status must report healthy after migration: {hooks_status}"
        );
        assert_eq!(
            hooks_status["protected"], true,
            "{label}: hooks status must report protected after migration: {hooks_status}"
        );
        assert_eq!(
            hooks_status["isManaged"], true,
            "{label}: hooks status must report managed after migration: {hooks_status}"
        );

        let metadata: Value = serde_json::from_slice(&fs::read(
            Fixture::interlock_metadata_path(&fixture.origin),
        )?)?;
        assert_eq!(
            metadata["priorHooksPath"], "",
            "{label}: migrated metadata must record empty priorHooksPath (never /dev/null): {metadata}"
        );
        let active_dir = Fixture::managed_hooks_dir(&fixture.origin);
        assert!(
            !active_dir.join("prior.path").exists(),
            "{label}: empty prior policy must not write prior.path at {}",
            active_dir.display()
        );

        let repeat = fixture.cli(&fixture.origin, &["doctor", "fix"])?;
        assert_eq!(
            repeat.as_array().map(Vec::len),
            Some(0),
            "{label}: repeat doctor fix must be an idempotent no-op: {repeat}"
        );
    }
    Ok(())
}

#[test]
fn doctor_fix_migrates_no_prior_generation_hooks_when_hooks_path_is_dev_null_or_user_dir(
) -> TestResult {
    // WHY: Case A covers modern gen-* directories missing git-hooks-meta.json with /dev/null hooksPath.
    {
        let fixture = Fixture::new()?;
        {
            let repository = Repository::open(&fixture.origin)?;
            repository
                .config()?
                .set_str("core.hooksPath", "/dev/null")?;
        }
        let repaired = fixture.cli(&fixture.origin, &["doctor", "fix"])?;
        let repair_records = repaired.as_array().ok_or("doctor fix records")?;
        assert!(
            repair_records.iter().all(|item| item["ok"] != false),
            "dev/null generation case: doctor fix must repair automatically without -p/-o: {repaired}"
        );
        let hooks_status = fixture.cli(&fixture.origin, &["hooks", "status"])?;
        assert_eq!(hooks_status["healthy"], true, "{hooks_status}");
        assert_eq!(hooks_status["protected"], true, "{hooks_status}");
        let metadata: Value = serde_json::from_slice(&fs::read(
            Fixture::interlock_metadata_path(&fixture.origin),
        )?)?;
        assert_eq!(metadata["priorHooksPath"], "", "{metadata}");
        let post_doctor = fixture.cli(&fixture.origin, &["doctor"])?;
        assert_eq!(
            post_doctor.as_array().map(Vec::len),
            Some(0),
            "{post_doctor}"
        );
    }

    // WHY: Case B covers non-managed user hooks directory so doctor fix adopts instead of discarding it.
    {
        let fixture = Fixture::new()?;
        replace_with_legacy_flat_managed_hooks(&fixture.origin)?;
        let user_hooks_dir = fixture.origin.join(".githooks");
        fs::create_dir_all(&user_hooks_dir)?;
        fs::write(user_hooks_dir.join("pre-commit"), "#!/bin/sh\nexit 0\n")?;
        {
            let repository = Repository::open(&fixture.origin)?;
            repository
                .config()?
                .set_str("core.hooksPath", ".githooks")?;
        }

        let repaired = fixture.cli(&fixture.origin, &["doctor", "fix"])?;
        let repair_records = repaired.as_array().ok_or("doctor fix records")?;
        assert!(
            repair_records.iter().all(|item| item["ok"] != false),
            "user hooks dir case: doctor fix must migrate automatically and adopt .githooks: {repaired}"
        );
        let metadata: Value = serde_json::from_slice(&fs::read(
            Fixture::interlock_metadata_path(&fixture.origin),
        )?)?;
        assert_eq!(
            metadata["priorHooksPath"],
            slash_path(&user_hooks_dir),
            "{metadata}"
        );
        let active_dir = Fixture::managed_hooks_dir(&fixture.origin);
        assert!(
            active_dir.join("prior.path").is_file(),
            "adopted user hooks dir must record prior.path"
        );
        let hooks_status = fixture.cli(&fixture.origin, &["hooks", "status"])?;
        assert_eq!(hooks_status["healthy"], true, "{hooks_status}");
        assert_eq!(hooks_status["protected"], true, "{hooks_status}");
        let linked_status = fixture.cli(&fixture.linked, &["hooks", "status"])?;
        assert_eq!(
            linked_status["healthy"], true,
            "linked worktree must stay healthy after relative user hooks adoption: {linked_status}"
        );
        assert_eq!(
            linked_status["protected"], true,
            "linked worktree must stay protected after relative user hooks adoption: {linked_status}"
        );
        let post_doctor = fixture.cli(&fixture.origin, &["doctor"])?;
        assert_eq!(
            post_doctor.as_array().map(Vec::len),
            Some(0),
            "{post_doctor}"
        );
    }

    // WHY: Case C verifies refusal when core.hooksPath points at .sd/git-hooks with missing flat guards.
    {
        let fixture = Fixture::new()?;
        let hooks_root = fixture.origin.join(".sd").join("git-hooks");
        {
            let repository = Repository::open(&fixture.origin)?;
            repository
                .config()?
                .set_str("core.hooksPath", &slash_path(&hooks_root))?;
        }
        let refused = fixture.output(&fixture.origin, &["doctor", "fix"])?;
        assert_eq!(
            refused.status.code(),
            Some(1),
            "missing flat guards at configured .sd/git-hooks must be refused:\n{}",
            output_text(&refused)
        );
        assert!(
            output_text(&refused).contains("missing Git interlock provenance"),
            "expected missing provenance refusal:\n{}",
            output_text(&refused)
        );
    }
    Ok(())
}

fn legacy_v1_old_flat_hook_body(blocked_verb: &str, guidance: &str) -> String {
    [
        "#!/bin/sh",
        "",
        "hook_dir=$(CDPATH= cd -- \"$(dirname \"$0\")\" && pwd)",
        "hook_path=$0",
        "prior_hook_path=\"$hook_path.old\"",
        "guard_path=\"$hook_dir/.dispatching-$(basename \"$hook_path\")\"",
        "",
        "if [ -f \"$guard_path\" ]; then",
        "  echo 'soda: managed hook recursion detected' >&2",
        "  exit 1",
        "fi",
        "",
        "if [ \"$(git config --bool --get soda.gitInterlock.allow 2>/dev/null)\" = \"true\" ]; then",
        "  if [ -f \"$prior_hook_path\" ]; then",
        "    : > \"$guard_path\"",
        "    \"$prior_hook_path\" \"$@\"",
        "    status=$?",
        "    rm -f \"$guard_path\"",
        "    exit \"$status\"",
        "  fi",
        "  exit 0",
        "fi",
        "",
        "if [ -f \"$hook_dir/.developer-disabled\" ] || [ -f \"$hook_dir/.disabled\" ]; then",
        "  exit 0",
        "fi",
        "",
        &format!("echo 'soda: raw git {blocked_verb} blocked in this sd-powered repo' >&2"),
        &format!("echo 'Use \"{guidance}\" instead.' >&2"),
        "exit 1",
        "",
    ]
    .join("\n")
}

fn replace_with_legacy_v1_old_flat_managed_hooks(root: &Path) -> TestResult {
    let hooks_root = root.join(".sd").join("git-hooks");
    if hooks_root.exists() {
        fs::remove_dir_all(&hooks_root)?;
    }
    fs::create_dir_all(&hooks_root)?;
    for (name, blocked_verb, guidance) in [
        ("pre-commit", "commit", "sd submit"),
        ("reference-transaction", "commit", "sd submit"),
        ("pre-push", "push", "sd push"),
    ] {
        fs::write(
            hooks_root.join(name),
            legacy_v1_old_flat_hook_body(blocked_verb, guidance),
        )?;
    }
    let metadata_path = Fixture::interlock_metadata_path(root);
    if metadata_path.exists() {
        fs::remove_file(&metadata_path)?;
    }
    Ok(())
}

#[test]
fn doctor_fix_migrates_legacy_old_hook_flat_guards_without_provenance() -> TestResult {
    // WHY: Older Soda v1 flat hooks used `$hook_path.old` and no SODA_GIT_INTERLOCK_ALLOW check; doctor fix must auto-migrate when no `.old` user hook exists.
    {
        let fixture = Fixture::new()?;
        replace_with_legacy_v1_old_flat_managed_hooks(&fixture.origin)?;
        let hooks_root = fixture.origin.join(".sd").join("git-hooks");
        {
            let repository = Repository::open(&fixture.origin)?;
            repository
                .config()?
                .set_str("core.hooksPath", &slash_path(&hooks_root))?;
        }

        let doctor = fixture.output(&fixture.origin, &["doctor"])?;
        let doctor_json: Value = serde_json::from_slice(&doctor.stdout)?;
        let issues = doctor_json["data"].as_array().ok_or("doctor issues")?;
        assert!(
            issues
                .iter()
                .any(|item| item["issueKind"] == "legacy-git-interlock"),
            "older Soda v1 flat hooks must be detected as legacy-git-interlock:\n{}",
            output_text(&doctor)
        );

        let repaired = fixture.output(&fixture.origin, &["doctor", "fix"])?;
        assert_eq!(
            repaired.status.code(),
            Some(0),
            "doctor fix must migrate older Soda v1 flat hooks automatically:\n{}",
            output_text(&repaired)
        );
        let hooks_status = fixture.cli(&fixture.origin, &["hooks", "status"])?;
        assert_eq!(hooks_status["healthy"], true, "{hooks_status}");
        assert_eq!(hooks_status["protected"], true, "{hooks_status}");
        let metadata: Value = serde_json::from_slice(&fs::read(
            Fixture::interlock_metadata_path(&fixture.origin),
        )?)?;
        assert_eq!(metadata["priorHooksPath"], "", "{metadata}");
        let post_doctor = fixture.cli(&fixture.origin, &["doctor"])?;
        assert_eq!(
            post_doctor.as_array().map(Vec::len),
            Some(0),
            "{post_doctor}"
        );
    }

    // WHY: A `.old` prior hook file signals user hook content that auto-migration must not discard.
    {
        let fixture = Fixture::new()?;
        replace_with_legacy_v1_old_flat_managed_hooks(&fixture.origin)?;
        let hooks_root = fixture.origin.join(".sd").join("git-hooks");
        let old_hook = hooks_root.join("pre-commit.old");
        fs::write(&old_hook, "#!/bin/sh\nexit 0\n")?;
        {
            let repository = Repository::open(&fixture.origin)?;
            repository
                .config()?
                .set_str("core.hooksPath", &slash_path(&hooks_root))?;
        }

        let refused = fixture.output(&fixture.origin, &["doctor", "fix"])?;
        assert_eq!(
            refused.status.code(),
            Some(1),
            "presence of pre-commit.old must block auto-migration:\n{}",
            output_text(&refused)
        );
        assert!(
            old_hook.is_file(),
            "refused auto-migration must preserve pre-commit.old"
        );
    }
    Ok(())
}

#[test]
fn uninit_refuses_to_delete_sd_when_managed_hooks_path_lacks_provenance() -> TestResult {
    let fixture = Fixture::new()?;
    replace_with_legacy_v1_old_flat_managed_hooks(&fixture.origin)?;
    let hooks_root = fixture.origin.join(".sd").join("git-hooks");
    let configured_hooks_path = slash_path(&hooks_root);
    {
        let repository = Repository::open(&fixture.origin)?;
        repository
            .config()?
            .set_str("core.hooksPath", &configured_hooks_path)?;
    }

    let output = fixture.output(&fixture.origin, &["uninit"])?;
    assert_eq!(
        output.status.code(),
        Some(1),
        "sd uninit must fail instead of deleting .sd while retaining a managed core.hooksPath:\n{}",
        output_text(&output)
    );
    assert!(
        fixture.origin.join(".sd").is_dir(),
        "failed sd uninit must keep .sd intact when core.hooksPath still targets .sd/git-hooks"
    );
    assert!(
        hooks_root.join("pre-commit").is_file(),
        "failed sd uninit must preserve existing managed hook scripts in .sd/git-hooks"
    );
    let repository = Repository::open(&fixture.origin)?;
    assert_eq!(
        repository.config()?.get_string("core.hooksPath")?,
        configured_hooks_path
    );

    // WHY: Case-folded generation spellings on Windows (e.g. GEN-*) resolve to the same active managed generation and must also block uninit.
    {
        let gen_fixture = Fixture::new_with_origin_provenance()?;
        let active_gen = Fixture::managed_hooks_dir(&gen_fixture.origin);
        let gen_name = active_gen
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("active generation name")?;
        let configured_gen = if cfg!(windows) {
            active_gen
                .parent()
                .ok_or("active generation parent")?
                .join(format!("GEN-{}", gen_name.trim_start_matches("gen-")))
        } else {
            active_gen.clone()
        };
        let configured_gen_str = slash_path(&configured_gen);
        fs::remove_file(Fixture::interlock_metadata_path(&gen_fixture.origin))?;
        {
            let repo = Repository::open(&gen_fixture.origin)?;
            repo.config()?
                .set_str("core.hooksPath", &configured_gen_str)?;
        }

        let gen_output = gen_fixture.output(&gen_fixture.origin, &["uninit"])?;
        assert_eq!(
            gen_output.status.code(),
            Some(1),
            "sd uninit must fail when core.hooksPath targets an active generation without provenance:\n{}",
            output_text(&gen_output)
        );
        assert!(
            gen_fixture.origin.join(".sd").is_dir(),
            "refused sd uninit must keep .sd intact for generation hooksPath"
        );
        assert!(
            active_gen.join("pre-commit").is_file(),
            "refused sd uninit must preserve active generation hook scripts"
        );
    }

    // WHY: An external junction or symlink targeting a subdirectory inside .sd (directly, with leading whitespace, or via `link/..`) must still block uninit from deleting .sd.
    {
        let link_fixture = Fixture::new()?;
        let custom_inside_sd = link_fixture.origin.join(".sd").join("custom-hooks");
        let nested_inside_sd = custom_inside_sd.join("nested");
        fs::create_dir_all(&nested_inside_sd)?;
        fs::write(custom_inside_sd.join("pre-commit"), "#!/bin/sh\nexit 0\n")?;
        let link_path = link_fixture.origin.join("hooks-alias");
        let spaced_link_path = link_fixture.origin.join(" hooks-alias");
        let nested_link_path = link_fixture.origin.join("hooks-nested-alias");
        #[cfg(windows)]
        {
            for (alias, target) in [
                (&link_path, &custom_inside_sd),
                (&spaced_link_path, &custom_inside_sd),
                (&nested_link_path, &nested_inside_sd),
            ] {
                let status = std::process::Command::new("cmd")
                    .args([
                        "/C",
                        "mklink",
                        "/J",
                        &alias.to_string_lossy(),
                        &target.to_string_lossy(),
                    ])
                    .status()?;
                assert!(status.success(), "mklink /J must succeed");
            }
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&custom_inside_sd, &link_path)?;
            std::os::unix::fs::symlink(&custom_inside_sd, &spaced_link_path)?;
            std::os::unix::fs::symlink(&nested_inside_sd, &nested_link_path)?;
        }

        let managed_hooks_dir = Fixture::managed_hooks_dir(&link_fixture.origin);
        assert!(
            managed_hooks_dir.join("pre-commit").is_file(),
            "fixture must start with managed pre-commit hook"
        );
        for configured_hooks_path in [
            slash_path(&link_path),
            " hooks-alias".to_owned(),
            "hooks-nested-alias/..".to_owned(),
        ] {
            {
                let repo = Repository::open(&link_fixture.origin)?;
                repo.config()?
                    .set_str("core.hooksPath", &configured_hooks_path)?;
            }

            let link_output = link_fixture.output(&link_fixture.origin, &["uninit"])?;
            assert_eq!(
                link_output.status.code(),
                Some(1),
                "sd uninit must refuse when `{configured_hooks_path}` resolves inside .sd:\n{}",
                output_text(&link_output)
            );
            assert!(
                custom_inside_sd.join("pre-commit").is_file(),
                "refused sd uninit must preserve target hooks inside .sd for `{configured_hooks_path}`"
            );
            assert!(
                managed_hooks_dir.join("pre-commit").is_file(),
                "refused sd uninit must not delete managed hooks before rejecting `{configured_hooks_path}`"
            );
        }

        #[cfg(windows)]
        {
            let _ = fs::remove_dir(&link_path);
            let _ = fs::remove_dir(&spaced_link_path);
            let _ = fs::remove_dir(&nested_link_path);
        }
        #[cfg(unix)]
        {
            let _ = fs::remove_file(&link_path);
            let _ = fs::remove_file(&spaced_link_path);
            let _ = fs::remove_file(&nested_link_path);
        }
    }

    // WHY: Valid provenance restoring a prior core.hooksPath inside .sd must still prevent uninit from deleting .sd.
    {
        let restored_fixture = Fixture::new()?;
        fs::remove_dir_all(restored_fixture.origin.join(".sd").join("git-hooks"))?;
        let custom_inside_sd = restored_fixture.origin.join(".sd").join("custom-hooks");
        fs::create_dir_all(&custom_inside_sd)?;
        fs::write(custom_inside_sd.join("pre-commit"), "#!/bin/sh\nexit 0\n")?;
        {
            let repo = Repository::open(&restored_fixture.origin)?;
            repo.config()?
                .set_str("core.hooksPath", ".sd/custom-hooks")?;
        }
        restored_fixture.cli(&restored_fixture.origin, &["init"])?;
        assert!(
            custom_inside_sd.join("pre-commit").is_file(),
            "sd init must leave adopted custom-hooks intact"
        );
        let restored_output = restored_fixture.output(&restored_fixture.origin, &["uninit"])?;
        assert_eq!(
            restored_output.status.code(),
            Some(1),
            "sd uninit must refuse when restored core.hooksPath points inside .sd:\n{}",
            output_text(&restored_output)
        );
        assert!(
            custom_inside_sd.join("pre-commit").is_file(),
            "refused sd uninit must preserve restored hooks inside .sd"
        );
        assert!(
            Fixture::managed_hooks_dir(&restored_fixture.origin)
                .join("pre-commit")
                .is_file(),
            "refused sd uninit must preserve managed hooks when restored prior path targets .sd"
        );
    }

    // WHY: Worktree-scoped config.worktree overriding core.hooksPath inside .sd must also block uninit from deleting .sd.
    {
        let wt_cfg_fixture = Fixture::new_with_origin_provenance()?;
        let custom_inside_sd = wt_cfg_fixture.origin.join(".sd").join("custom-hooks");
        fs::create_dir_all(&custom_inside_sd)?;
        fs::write(custom_inside_sd.join("pre-commit"), "#!/bin/sh\nexit 0\n")?;
        {
            let repo = Repository::open(&wt_cfg_fixture.origin)?;
            let mut config = repo.config()?;
            config.set_bool("extensions.worktreeConfig", true)?;
            fs::write(
                repo.path().join("config.worktree"),
                "[core]\n\thooksPath = .sd/custom-hooks\n",
            )?;
        }

        let wt_output = wt_cfg_fixture.output(&wt_cfg_fixture.origin, &["uninit"])?;
        assert_eq!(
            wt_output.status.code(),
            Some(1),
            "sd uninit must refuse when config.worktree targets hooks inside .sd:\n{}",
            output_text(&wt_output)
        );
        assert!(
            custom_inside_sd.join("pre-commit").is_file(),
            "refused sd uninit must preserve hooks targeted by config.worktree"
        );
        assert!(
            Fixture::managed_hooks_dir(&wt_cfg_fixture.origin)
                .join("pre-commit")
                .is_file(),
            "refused sd uninit must preserve managed hooks when config.worktree targets .sd"
        );
    }

    // WHY: Relative shared core.hooksPath (for example `../.sd/git-hooks`) can resolve inside origin/.sd from a nested linked worktree even when it resolves outside from origin.
    {
        let rel_wt_fixture = Fixture::new()?;
        replace_with_legacy_v1_old_flat_managed_hooks(&rel_wt_fixture.origin)?;
        let nested_worktree = rel_wt_fixture.origin.join("nested-wt");
        {
            let origin_repo = Repository::open(&rel_wt_fixture.origin)?;
            let commit = origin_repo.head()?.peel_to_commit()?;
            let branch = origin_repo.branch("nested-wt-branch", &commit, false)?;
            let mut options = WorktreeAddOptions::new();
            options.reference(Some(branch.get()));
            origin_repo.worktree("nested-wt", &nested_worktree, Some(&options))?;
            origin_repo
                .config()?
                .set_str("core.hooksPath", "../.sd/git-hooks")?;
        }

        let rel_output = rel_wt_fixture.output(&rel_wt_fixture.origin, &["uninit"])?;
        assert_eq!(
            rel_output.status.code(),
            Some(1),
            "sd uninit must refuse when a relative shared core.hooksPath resolves inside .sd from a linked worktree:\n{}",
            output_text(&rel_output)
        );
        assert!(
            rel_wt_fixture
                .origin
                .join(".sd")
                .join("git-hooks")
                .join("pre-commit")
                .is_file(),
            "refused sd uninit must preserve hooks targeted via a linked worktree relative path"
        );
    }

    // WHY: Conditional includeIf predicates skipped by libgit2 (such as hasconfig:remote.*.url:*) must still block uninit when they supply a core.hooksPath inside .sd.
    {
        let include_fixture = Fixture::new_with_origin_provenance()?;
        let custom_inside_sd = include_fixture.origin.join(".sd").join("custom-hooks");
        fs::create_dir_all(&custom_inside_sd)?;
        fs::write(custom_inside_sd.join("pre-commit"), "#!/bin/sh\nexit 0\n")?;
        let extra_config = include_fixture.origin.join(".git").join(" extra-hooks.cfg");
        fs::write(&extra_config, "[core]\n\thooksPath = .sd/custom-hooks\n")?;
        {
            let origin_repo = Repository::open(&include_fixture.origin)?;
            let mut config = origin_repo.config()?;
            config.set_str(
                "includeIf.hasconfig:remote.*.url:https://example.invalid/**.path",
                " extra-hooks.cfg",
            )?;
        }

        let include_output = include_fixture.output(&include_fixture.origin, &["uninit"])?;
        assert_eq!(
            include_output.status.code(),
            Some(1),
            "sd uninit must refuse when includeIf hasconfig supplies core.hooksPath inside .sd:\n{}",
            output_text(&include_output)
        );
        assert!(
            custom_inside_sd.join("pre-commit").is_file(),
            "refused sd uninit must preserve hooks targeted by includeIf hasconfig"
        );
        assert!(
            Fixture::managed_hooks_dir(&include_fixture.origin)
                .join("pre-commit")
                .is_file(),
            "refused sd uninit must preserve managed hooks when includeIf targets .sd"
        );
    }

    // WHY: Home-relative ~/ include targets must expand via platform_home_dir even when ~/.gitconfig does not exist.
    {
        let tilde_fixture = Fixture::new_with_origin_provenance()?;
        let _ = fs::remove_file(tilde_fixture.home.join(".gitconfig"));
        let custom_inside_sd = tilde_fixture.origin.join(".sd").join("custom-hooks");
        fs::create_dir_all(&custom_inside_sd)?;
        fs::write(custom_inside_sd.join("pre-commit"), "#!/bin/sh\nexit 0\n")?;
        let home_include = tilde_fixture.home.join("extra-tilde-hooks.cfg");
        fs::write(&home_include, "[core]\n\thooksPath = .sd/custom-hooks\n")?;
        {
            let origin_repo = Repository::open(&tilde_fixture.origin)?;
            let mut config = origin_repo.config()?;
            config.set_str(
                "includeIf.hasconfig:remote.*.url:https://example.invalid/**.path",
                "~/extra-tilde-hooks.cfg",
            )?;
        }

        let tilde_output = tilde_fixture.output(&tilde_fixture.origin, &["uninit"])?;
        assert_eq!(
            tilde_output.status.code(),
            Some(1),
            "sd uninit must refuse when ~/ includeIf supplies core.hooksPath inside .sd without ~/.gitconfig:\n{}",
            output_text(&tilde_output)
        );
        assert!(
            custom_inside_sd.join("pre-commit").is_file(),
            "refused sd uninit must preserve hooks targeted by ~/ includeIf"
        );
        assert!(
            Fixture::managed_hooks_dir(&tilde_fixture.origin)
                .join("pre-commit")
                .is_file(),
            "refused sd uninit must preserve managed hooks when ~/ includeIf targets .sd"
        );
    }

    // WHY: When uninstall would unset core.hooksPath, Git falls back to .git/hooks; if .git/hooks is a
    // symlink/junction pointing inside .sd, uninit must refuse before modifying config or deleting .sd.
    {
        let default_hooks_fixture = Fixture::new_with_origin_provenance()?;
        let managed_hooks_dir = Fixture::managed_hooks_dir(&default_hooks_fixture.origin);
        let custom_inside_sd = default_hooks_fixture
            .origin
            .join(".sd")
            .join("custom-hooks");
        fs::create_dir_all(&custom_inside_sd)?;
        fs::write(custom_inside_sd.join("pre-commit"), "#!/bin/sh\nexit 0\n")?;
        let git_hooks_dir = default_hooks_fixture.origin.join(".git").join("hooks");
        if git_hooks_dir.exists() {
            fs::remove_dir_all(&git_hooks_dir)?;
        }
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &git_hooks_dir.to_string_lossy(),
                    &custom_inside_sd.to_string_lossy(),
                ])
                .status()?;
            assert!(status.success(), "mklink /J for .git/hooks must succeed");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&custom_inside_sd, &git_hooks_dir)?;
        }

        let default_output =
            default_hooks_fixture.output(&default_hooks_fixture.origin, &["uninit"])?;
        assert_eq!(
            default_output.status.code(),
            Some(1),
            "sd uninit must refuse when .git/hooks targets inside .sd:\n{}",
            output_text(&default_output)
        );
        assert!(
            custom_inside_sd.join("pre-commit").is_file(),
            "refused sd uninit must preserve hooks targeted by .git/hooks"
        );
        assert!(
            managed_hooks_dir.join("pre-commit").is_file(),
            "refused sd uninit must preserve managed hooks when .git/hooks targets .sd"
        );

        #[cfg(windows)]
        let _ = fs::remove_dir(&git_hooks_dir);
        #[cfg(unix)]
        let _ = fs::remove_file(&git_hooks_dir);
    }
    Ok(())
}

#[test]
fn init_rolls_back_fresh_sd_workspace_when_interlock_install_fails() -> TestResult {
    let fixture = Fixture::new()?;
    let sd_dir = fixture.origin.join(".sd");
    let hooks_root = sd_dir.join("git-hooks");
    let dangling_hooks_path = slash_path(&hooks_root);
    fs::remove_dir_all(&sd_dir)?;
    {
        let repository = Repository::open(&fixture.origin)?;
        repository
            .config()?
            .set_str("core.hooksPath", &dangling_hooks_path)?;
    }

    let output = fixture.output(&fixture.origin, &["init"])?;
    assert_eq!(
        output.status.code(),
        Some(1),
        "sd init must fail when core.hooksPath targets missing managed provenance:\n{}",
        output_text(&output)
    );
    assert!(
        output_text(&output).contains("missing Git interlock provenance"),
        "expected provenance error from sd init:\n{}",
        output_text(&output)
    );
    assert!(
        !sd_dir.exists(),
        "failed sd init on an existing git repo must roll back the newly created .sd directory"
    );

    // WHY: Re-running sd init when .sd already existed must preserve the pre-existing workspace even if interlock install fails.
    fs::create_dir_all(&sd_dir)?;
    let sentinel = sd_dir.join("sentinel.txt");
    fs::write(&sentinel, "keep-me\n")?;
    let reinit_output = fixture.output(&fixture.origin, &["init"])?;
    assert_eq!(
        reinit_output.status.code(),
        Some(1),
        "re-init with missing managed provenance must still fail:\n{}",
        output_text(&reinit_output)
    );
    assert!(
        sentinel.is_file(),
        "failed re-init must not delete a pre-existing .sd workspace"
    );

    // WHY: When sd init creates .git in a non-git directory that already had .sd and then fails,
    // rollback must remove only the newly created .git and keep the pre-existing .sd intact.
    let non_git_dir = fixture.base.join("non-git-with-sd");
    let pre_existing_sd = non_git_dir.join(".sd");
    fs::create_dir_all(&pre_existing_sd)?;
    let pre_existing_sentinel = pre_existing_sd.join("sentinel.txt");
    fs::write(&pre_existing_sentinel, "keep-non-git-sd\n")?;
    let global_gitconfig = fixture.home.join(".gitconfig");
    let original_gitconfig = fs::read_to_string(&global_gitconfig).unwrap_or_default();
    fs::write(
        &global_gitconfig,
        format!(
            "{original_gitconfig}\n[core]\n\thooksPath = {}\n",
            slash_path(&pre_existing_sd.join("git-hooks"))
        ),
    )?;
    let non_git_output = fixture.output(&non_git_dir, &["init"])?;
    assert_eq!(
        non_git_output.status.code(),
        Some(1),
        "sd init in non-git dir with dangling global hooksPath must fail:\n{}",
        output_text(&non_git_output)
    );
    assert!(
        !non_git_dir.join(".git").exists(),
        "failed sd init must roll back the newly created .git directory"
    );
    assert!(
        pre_existing_sentinel.is_file(),
        "failed sd init must preserve a pre-existing .sd directory when rolling back .git"
    );
    Ok(())
}

fn init_standalone_repo(fixture: &Fixture, name: &str) -> TestResult<PathBuf> {
    let repo = fixture.base.join(name);
    let mut options = RepositoryInitOptions::new();
    options.initial_head("main");
    let repository = Repository::init_opts(&repo, &options)?;
    {
        let mut config = repository.config()?;
        config.set_str("user.name", "Soda empty hooks fixture")?;
        config.set_str("user.email", "empty-hooks@example.invalid")?;
        config.set_bool("core.autocrlf", false)?;
    }
    fs::write(repo.join("tracked.txt"), "seed\n")?;
    let mut index = repository.index()?;
    index.add_all(["tracked.txt"], IndexAddOption::DEFAULT, None)?;
    index.write()?;
    let tree = repository.find_tree(index.write_tree()?)?;
    let signature = Signature::now("Soda empty hooks fixture", "empty-hooks@example.invalid")?;
    repository.commit(
        Some("HEAD"),
        &signature,
        &signature,
        "Seed standalone repo",
        &tree,
        &[],
    )?;
    Ok(repo)
}

#[test]
fn doctor_fix_empty_managed_hooks_with_sd_recovers_to_default_hooks() -> TestResult {
    let fixture = Fixture::new()?;
    let repo = init_standalone_repo(&fixture, "empty-hooks-with-sd")?;
    fixture.cli(&repo, &["init"])?;

    let sd_dir = repo.join(".sd");
    let hooks_root = sd_dir.join("git-hooks");
    let metadata_path = sd_dir.join("git-hooks-meta.json");
    fs::remove_file(&metadata_path)?;
    fs::remove_dir_all(&hooks_root)?;
    fs::create_dir_all(&hooks_root)?;
    fs::write(hooks_root.join(".lock"), b"")?;
    {
        let repository = Repository::open(&repo)?;
        repository
            .config()?
            .set_str("core.hooksPath", &slash_path(&hooks_root))?;
    }

    let check = fixture.output(&repo, &["doctor"])?;
    assert_eq!(
        check.status.code(),
        Some(1),
        "sd doctor must flag empty managed hooks without provenance:\n{}",
        output_text(&check)
    );
    assert!(
        output_text(&check).contains("sd doctor fix"),
        "sd doctor must guide user to run sd doctor fix:\n{}",
        output_text(&check)
    );

    let repaired = fixture.output(&repo, &["doctor", "fix"])?;
    assert_eq!(
        repaired.status.code(),
        Some(0),
        "sd doctor fix must recover empty managed hooks directory:\n{}",
        output_text(&repaired)
    );
    assert!(
        metadata_path.is_file(),
        "sd doctor fix must write valid git-hooks-meta.json provenance"
    );
    let metadata: Value = serde_json::from_slice(&fs::read(&metadata_path)?)?;
    assert_eq!(
        metadata["priorHooksPath"].as_str(),
        Some(""),
        "empty managed hooks recovery must record default .git/hooks prior path: {metadata}"
    );

    let after_doctor = fixture.output(&repo, &["doctor"])?;
    assert_eq!(
        after_doctor.status.code(),
        Some(0),
        "sd doctor must be clean after empty managed hooks recovery:\n{}",
        output_text(&after_doctor)
    );
    let status = fixture.cli(&repo, &["hooks", "status"])?;
    assert_eq!(status["protected"], true, "{status}");
    assert_eq!(status["healthy"], true, "{status}");

    let uninit = fixture.output(&repo, &["uninit"])?;
    assert_eq!(
        uninit.status.code(),
        Some(0),
        "sd uninit must succeed cleanly after recovery:\n{}",
        output_text(&uninit)
    );
    assert!(!sd_dir.exists(), "sd uninit must remove .sd after recovery");
    Ok(())
}

#[test]
fn doctor_fix_empty_dangling_hooks_without_sd_clears_config_for_init() -> TestResult {
    let fixture = Fixture::new()?;
    let repo = init_standalone_repo(&fixture, "dangling-hooks-no-sd")?;
    let sd_dir = repo.join(".sd");
    let dangling_hooks = slash_path(&sd_dir.join("git-hooks"));
    {
        let repository = Repository::open(&repo)?;
        repository
            .config()?
            .set_str("core.hooksPath", &dangling_hooks)?;
    }

    let failed_init = fixture.output(&repo, &["init"])?;
    assert_eq!(
        failed_init.status.code(),
        Some(1),
        "sd init must fail closed on dangling managed hooks without provenance:\n{}",
        output_text(&failed_init)
    );
    assert!(
        output_text(&failed_init).contains("missing Git interlock provenance")
            && output_text(&failed_init).contains("sd doctor fix"),
        "sd init must report missing provenance and mention sd doctor fix:\n{}",
        output_text(&failed_init)
    );
    assert!(
        !sd_dir.exists(),
        "failed sd init must not leave a freshly created .sd directory behind"
    );

    let check = fixture.output(&repo, &["doctor"])?;
    assert_eq!(
        check.status.code(),
        Some(1),
        "sd doctor without .sd must report dangling managed core.hooksPath:\n{}",
        output_text(&check)
    );
    assert!(
        output_text(&check).contains("sd doctor fix"),
        "sd doctor without .sd must guide user to run sd doctor fix:\n{}",
        output_text(&check)
    );

    let repaired = fixture.output(&repo, &["doctor", "fix"])?;
    assert_eq!(
        repaired.status.code(),
        Some(0),
        "sd doctor fix without .sd must clear dangling managed core.hooksPath:\n{}",
        output_text(&repaired)
    );
    assert!(
        !sd_dir.exists(),
        "sd doctor fix without .sd must not create a new .sd workspace"
    );
    {
        let repository = Repository::open(&repo)?;
        assert!(
            repository.config()?.get_string("core.hooksPath").is_err(),
            "sd doctor fix must unset dangling core.hooksPath"
        );
    }

    let init_after = fixture.output(&repo, &["init"])?;
    assert_eq!(
        init_after.status.code(),
        Some(0),
        "sd init must succeed after sd doctor fix clears dangling hooksPath:\n{}",
        output_text(&init_after)
    );
    let status = fixture.cli(&repo, &["hooks", "status"])?;
    assert_eq!(status["protected"], true, "{status}");
    assert_eq!(status["healthy"], true, "{status}");
    Ok(())
}

#[test]
fn doctor_fix_empty_recovery_refuses_non_empty_disabled_or_multi_worktree() -> TestResult {
    let fixture = Fixture::new()?;

    // WHY: Any non-lock file inside .sd/git-hooks keeps auto-recovery fail-closed.
    {
        let repo = init_standalone_repo(&fixture, "non-empty-hooks-refuse")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        fs::write(hooks_root.join(".lock"), b"")?;
        fs::write(hooks_root.join("custom-hook"), "#!/bin/sh\nexit 0\n")?;
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &slash_path(&hooks_root))?;
        }

        let refused = fixture.output(&repo, &["doctor", "fix"])?;
        assert_eq!(
            refused.status.code(),
            Some(1),
            "sd doctor fix must refuse auto-recovery when .sd/git-hooks is non-empty:\n{}",
            output_text(&refused)
        );
        assert!(
            output_text(&refused).contains("missing Git interlock provenance"),
            "expected missing provenance refusal for non-empty hooks dir:\n{}",
            output_text(&refused)
        );
    }

    // WHY: Preserve .developer-disabled bypass markers instead of treating the directory as empty.
    {
        let repo = init_standalone_repo(&fixture, "disabled-hooks-refuse")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        let marker = hooks_root.join(".developer-disabled");
        fs::write(&marker, b"explicit bypass")?;
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &slash_path(&hooks_root))?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        assert!(
            marker.is_file(),
            "sd doctor fix must preserve .developer-disabled marker without rewriting hooks"
        );
        assert!(
            !sd_dir.join("git-hooks-meta.json").exists(),
            "sd doctor fix must not install fresh provenance over developer-disabled hooks"
        );
    }

    // WHY: Multi-worktree repos share core.hooksPath and must refuse plain empty-hooks recovery.
    {
        let multi = Fixture::new()?;
        let sd_dir = multi.origin.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        fs::write(hooks_root.join(".lock"), b"")?;
        {
            let repository = Repository::open(&multi.origin)?;
            repository
                .config()?
                .set_str("core.hooksPath", &slash_path(&hooks_root))?;
        }

        let refused = multi.output(&multi.origin, &["doctor", "fix"])?;
        assert_eq!(
            refused.status.code(),
            Some(1),
            "sd doctor fix must refuse auto-recovery when another linked worktree has .sd:\n{}",
            output_text(&refused)
        );
        assert!(
            output_text(&refused).contains("missing Git interlock provenance"),
            "expected missing provenance refusal for multi-worktree repo:\n{}",
            output_text(&refused)
        );
    }

    // WHY: Even an uninitialized linked worktree must block single-repo empty-hooks recovery.
    {
        let repo = init_standalone_repo(&fixture, "plain-linked-worktree-refuse")?;
        fixture.cli(&repo, &["init"])?;
        let linked = fixture.base.join("plain-linked-checkout");
        {
            let repository = Repository::open(&repo)?;
            let commit = repository.head()?.peel_to_commit()?;
            let branch = repository.branch("plain-linked-branch", &commit, true)?;
            let reference = branch.into_reference();
            let mut options = WorktreeAddOptions::new();
            options.reference(Some(&reference));
            repository.worktree("plain-linked", &linked, Some(&options))?;
        }
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        fs::write(hooks_root.join(".lock"), b"")?;
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &slash_path(&hooks_root))?;
        }

        let refused = fixture.output(&repo, &["doctor", "fix"])?;
        assert_eq!(
            refused.status.code(),
            Some(1),
            "sd doctor fix must refuse auto-recovery when a linked worktree exists:\n{}",
            output_text(&refused)
        );
        assert!(
            output_text(&refused).contains("missing Git interlock provenance"),
            "expected missing provenance refusal for repo with linked worktree:\n{}",
            output_text(&refused)
        );
        assert!(
            !linked.join(".sd").exists(),
            "refused sd doctor fix must not create .sd in an uninitialized linked worktree"
        );
    }

    // WHY: Empty worktree-scoped core.hooksPath entries must block auto-recovery both with and without .sd.
    for remove_sd in [false, true] {
        let name = if remove_sd {
            "empty-worktree-config-no-sd"
        } else {
            "empty-worktree-config-with-sd"
        };
        let repo = init_standalone_repo(&fixture, name)?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        let configured_path = slash_path(&hooks_root);
        if remove_sd {
            fs::remove_dir_all(&sd_dir)?;
        } else {
            fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
            fs::remove_dir_all(&hooks_root)?;
            fs::create_dir_all(&hooks_root)?;
            fs::write(hooks_root.join(".lock"), b"")?;
        }
        {
            let repository = Repository::open(&repo)?;
            let mut config = repository.config()?;
            config.set_bool("extensions.worktreeConfig", true)?;
            config.set_str("core.hooksPath", &configured_path)?;
        }
        fs::write(
            repo.join(".git").join("config.worktree"),
            "[core]\n\thooksPath =\n",
        )?;

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, configured_path,
            "sd doctor fix must not alter shared core.hooksPath when config.worktree declares an empty core.hooksPath"
        );
        if remove_sd {
            assert!(
                !sd_dir.exists(),
                "must not create .sd when worktree config blocks recovery"
            );
        } else {
            assert!(
                !sd_dir.join("git-hooks-meta.json").exists(),
                "must not synthesize provenance when worktree config blocks recovery"
            );
        }
    }

    // WHY: Offline locked linked worktrees still share .git/config and must block auto-recovery.
    {
        let repo = init_standalone_repo(&fixture, "locked-offline-linked-worktree")?;
        fixture.cli(&repo, &["init"])?;
        let linked = fixture.base.join("locked-offline-checkout");
        {
            let repository = Repository::open(&repo)?;
            let commit = repository.head()?.peel_to_commit()?;
            let branch = repository.branch("locked-offline-branch", &commit, true)?;
            let reference = branch.into_reference();
            let mut options = WorktreeAddOptions::new();
            options.reference(Some(&reference));
            let wt = repository.worktree("locked-offline", &linked, Some(&options))?;
            wt.lock(Some("offline drive"))?;
        }
        fs::remove_dir_all(&linked)?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        let configured_path = slash_path(&hooks_root);
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        fs::write(hooks_root.join(".lock"), b"")?;
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &configured_path)?;
        }

        let refused = fixture.output(&repo, &["doctor", "fix"])?;
        assert_eq!(
            refused.status.code(),
            Some(1),
            "sd doctor fix must refuse auto-recovery when a locked offline linked worktree exists:\n{}",
            output_text(&refused)
        );
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(local_after, configured_path);
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
    }

    // WHY: Unsafe .git/hooks baselines must block dangling-config recovery even when .sd is absent.
    {
        let repo = init_standalone_repo(&fixture, "unsafe-default-hooks-no-sd")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        let configured_path = slash_path(&hooks_root);
        let git_hooks = repo.join(".git").join("hooks");
        if git_hooks.exists() {
            fs::remove_dir_all(&git_hooks)?;
        }
        let target_dir = fixture.base.join("redirected-default-hooks");
        fs::create_dir_all(&target_dir)?;
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &git_hooks.to_string_lossy(),
                    &target_dir.to_string_lossy(),
                ])
                .status()?;
            assert!(status.success(), "mklink /J must succeed");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target_dir, &git_hooks)?;
        }
        fs::remove_dir_all(&sd_dir)?;
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &configured_path)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, configured_path,
            "sd doctor fix must refuse clearing dangling core.hooksPath when .git/hooks is redirected"
        );
        assert!(!sd_dir.exists());
    }

    // WHY: Git preserves leading whitespace in core.hooksPath, so " .sd/git-hooks" is custom.
    {
        let repo = init_standalone_repo(&fixture, "leading-space-hooks-path-no-sd")?;
        let custom_hooks_path = " .sd/git-hooks";
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", custom_hooks_path)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, custom_hooks_path,
            "sd doctor fix must not unset custom core.hooksPath with leading whitespace"
        );
        assert!(!repo.join(".sd").exists());
    }

    // WHY: Any Soda managed hook body inside .git/hooks (even under another filename) must block recovery.
    for remove_sd in [false, true] {
        let name = if remove_sd {
            "cross-named-managed-default-hook-no-sd"
        } else {
            "cross-named-managed-default-hook-with-sd"
        };
        let repo = init_standalone_repo(&fixture, name)?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        let configured_path = slash_path(&hooks_root);
        let git_hooks = repo.join(".git").join("hooks");
        fs::create_dir_all(&git_hooks)?;
        fs::write(
            git_hooks.join("pre-commit"),
            soda_rs::interlock::hook_body("push", "sd push"),
        )?;
        if remove_sd {
            fs::remove_dir_all(&sd_dir)?;
        } else {
            fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
            fs::remove_dir_all(&hooks_root)?;
            fs::create_dir_all(&hooks_root)?;
            fs::write(hooks_root.join(".lock"), b"")?;
        }
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &configured_path)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, configured_path,
            "sd doctor fix must refuse auto-recovery when .git/hooks holds a Soda managed hook under any filename"
        );
        if remove_sd {
            assert!(!sd_dir.exists());
        } else {
            assert!(!sd_dir.join("git-hooks-meta.json").exists());
        }
    }

    // WHY: Parent traversal like alias/../.sd/git-hooks can escape via symlinks and must not match.
    for remove_sd in [false, true] {
        let name = if remove_sd {
            "parent-traversal-hooks-path-no-sd"
        } else {
            "parent-traversal-hooks-path-with-sd"
        };
        let repo = init_standalone_repo(&fixture, name)?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        let traversal_path = "alias/../.sd/git-hooks";
        if remove_sd {
            fs::remove_dir_all(&sd_dir)?;
        } else {
            fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
            fs::remove_dir_all(&hooks_root)?;
            fs::create_dir_all(&hooks_root)?;
            fs::write(hooks_root.join(".lock"), b"")?;
        }
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", traversal_path)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, traversal_path,
            "sd doctor fix must not alter core.hooksPath containing parent traversal"
        );
        if remove_sd {
            assert!(!sd_dir.exists());
        } else {
            assert!(!sd_dir.join("git-hooks-meta.json").exists());
        }
    }

    // WHY: A junction/symlink alias to .sd must never match literal .sd/git-hooks components.
    {
        let repo = init_standalone_repo(&fixture, "sd-alias-hooks-path")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        fs::write(hooks_root.join(".lock"), b"")?;
        let alias = repo.join("alias");
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &alias.to_string_lossy(),
                    &sd_dir.to_string_lossy(),
                ])
                .status()?;
            assert!(status.success(), "mklink /J must succeed");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&sd_dir, &alias)?;
        }
        let alias_hooks = "alias/git-hooks";
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", alias_hooks)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, alias_hooks,
            "sd doctor fix must not match alias/git-hooks through a junction/symlink to .sd"
        );
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
    }

    // WHY: Custom core.hooksPath values without provenance must never be overwritten by plain sd doctor fix.
    for (name, custom_value) in [
        ("custom-relative", "custom-hooks"),
        ("custom-leading-space", " custom-hooks"),
        ("custom-tilde", "~/.custom-hooks"),
        ("custom-spaces-only", "   "),
    ] {
        let repo = init_standalone_repo(&fixture, name)?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(sd_dir.join("git-hooks"))?;
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", custom_value)?;
        }

        let fix_out = fixture.output(&repo, &["doctor", "fix"])?;
        let fix_json: Value = serde_json::from_slice(&fix_out.stdout)?;
        assert!(
            fix_json["data"].as_array().is_some_and(|rows| rows
                .iter()
                .any(|row| row["name"] == "git-interlock" && row["ok"] == false)),
            "sd doctor fix must report an issue for custom core.hooksPath {custom_value:?}: {fix_json}"
        );
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, custom_value,
            "sd doctor fix must preserve custom core.hooksPath {custom_value:?}"
        );
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
        assert!(!sd_dir.join("git-hooks").exists());
    }

    // WHY: Include-only or include-shadowed core.hooksPath cannot be cleared safely from .git/config alone.
    for (name, remove_sd, direct_managed) in [
        ("include-only-with-sd", false, false),
        ("include-only-without-sd", true, false),
        ("include-shadowed-without-sd", true, true),
    ] {
        let repo = init_standalone_repo(&fixture, name)?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        if remove_sd {
            fs::remove_dir_all(&sd_dir)?;
        } else {
            fs::create_dir_all(&hooks_root)?;
            fs::write(hooks_root.join(".lock"), b"")?;
        }
        let include_file = repo.join(".git").join("hooks.inc");
        let include_hooks_value = if direct_managed {
            "custom-hooks"
        } else {
            ".sd/git-hooks"
        };
        fs::write(
            &include_file,
            format!("[core]\n\thooksPath = {include_hooks_value}\n"),
        )?;
        {
            let config_path = repo.join(".git").join("config");
            {
                let mut config = git2::Config::open(&config_path)?;
                let _ = config.remove("core.hooksPath");
            }
            let existing = fs::read_to_string(&config_path)?;
            let mut updated = format!("[include]\n\tpath = hooks.inc\n{existing}");
            if direct_managed {
                updated.push_str("\n[core]\n\thooksPath = .sd/git-hooks\n");
            }
            fs::write(&config_path, updated)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after = Repository::open(&repo)?
            .config()?
            .get_string("core.hooksPath")?;
        let expected_after = if direct_managed {
            ".sd/git-hooks"
        } else {
            include_hooks_value
        };
        assert_eq!(
            local_after, expected_after,
            "sd doctor fix must not alter include-backed core.hooksPath ({name})"
        );
        if remove_sd {
            assert!(!sd_dir.exists());
        } else {
            assert!(!sd_dir.join("git-hooks-meta.json").exists());
        }
    }

    // WHY: Windows filesystems resolve PRE-COMMIT identically to pre-commit inside .git/hooks.
    if cfg!(windows) {
        let repo = init_standalone_repo(&fixture, "upper-required-hook-dir")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        fs::write(hooks_root.join(".lock"), b"")?;
        fs::create_dir_all(repo.join(".git").join("hooks").join("PRE-COMMIT"))?;
        let configured = slash_path(&hooks_root);
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &configured)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, configured,
            "sd doctor fix must refuse when .git/hooks/PRE-COMMIT directory shadows pre-commit on Windows"
        );
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
    }

    // WHY: Conditional includeIf supplying core.hooksPath without provenance must not fall through to install.
    {
        let repo = init_standalone_repo(&fixture, "includeif-only-with-sd")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(sd_dir.join("git-hooks"))?;
        let include_file = repo.join(".git").join("cond-hooks.inc");
        fs::write(&include_file, "[core]\n\thooksPath = .sd/git-hooks\n")?;
        let config_path = repo.join(".git").join("config");
        {
            let mut config = git2::Config::open(&config_path)?;
            let _ = config.remove("core.hooksPath");
        }
        let existing = fs::read_to_string(&config_path)?;
        let gitdir_slash = slash_path(&repo.join(".git"));
        let updated = format!(
            "{existing}\n[includeIf \"gitdir/i:{gitdir_slash}/\"]\n\tpath = cond-hooks.inc\n"
        );
        fs::write(&config_path, updated)?;

        let fix_out = fixture.output(&repo, &["doctor", "fix"])?;
        let fix_json: Value = serde_json::from_slice(&fix_out.stdout)?;
        assert!(
            fix_json["data"].as_array().is_some_and(|rows| rows
                .iter()
                .any(|row| row["name"] == "git-interlock" && row["ok"] == false)),
            "sd doctor fix must refuse conditional includeIf core.hooksPath without provenance: {fix_json}"
        );
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
        assert!(!sd_dir.join("git-hooks").exists());
        assert!(
            git2::Config::open(&config_path)?
                .get_string("core.hooksPath")
                .is_err(),
            "sd doctor fix must not write a direct core.hooksPath when includeIf owns it"
        );
    }

    // WHY: Pre-existing .lock.owner must block recovery and stay untouched before lease acquisition.
    {
        let repo = init_standalone_repo(&fixture, "preexisting-lock-owner")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        fs::write(hooks_root.join(".lock"), b"")?;
        let owner_path = hooks_root.join(".lock.owner");
        fs::write(&owner_path, b"foreign-owner-record\n")?;
        let configured = slash_path(&hooks_root);
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &configured)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        assert_eq!(
            fs::read(&owner_path)?,
            b"foreign-owner-record\n",
            "sd doctor fix must not overwrite or delete pre-existing .lock.owner"
        );
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
    }

    // WHY: config.worktree declaring core.hooksPath must block recovery even without extensions.worktreeConfig.
    {
        let repo = init_standalone_repo(&fixture, "worktree-config-without-extension")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        fs::create_dir_all(&hooks_root)?;
        fs::write(hooks_root.join(".lock"), b"")?;
        fs::write(
            repo.join(".git").join("config.worktree"),
            "[core]\n\thooksPath =\n",
        )?;
        let configured = slash_path(&hooks_root);
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &configured)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(local_after, configured);
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
    }

    // WHY: An in-repo junction/symlink loop (<repo>/loop/.sd/git-hooks) must not match managed hooks without .sd/.
    {
        let repo = init_standalone_repo(&fixture, "in-repo-loop-alias-no-sd")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        fs::remove_dir_all(&sd_dir)?;
        let loop_alias = repo.join("loop");
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &loop_alias.to_string_lossy(),
                    &repo.to_string_lossy(),
                ])
                .status()?;
            assert!(status.success(), "mklink /J must succeed");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&repo, &loop_alias)?;
        }
        let loop_hooks = slash_path(&loop_alias.join(".sd").join("git-hooks"));
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &loop_hooks)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, loop_hooks,
            "sd doctor fix must not clear dangling core.hooksPath routed through an in-repo alias loop"
        );
        assert!(!sd_dir.exists());
    }

    // WHY: Enabled config.worktree supplying custom core.hooksPath without provenance must fail closed.
    {
        let repo = init_standalone_repo(&fixture, "worktree-config-custom-with-sd")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(sd_dir.join("git-hooks"))?;
        let config_path = repo.join(".git").join("config");
        {
            let mut config = git2::Config::open(&config_path)?;
            let _ = config.remove("core.hooksPath");
            config.set_bool("extensions.worktreeConfig", true)?;
        }
        fs::write(
            repo.join(".git").join("config.worktree"),
            "[core]\n\thooksPath = custom-hooks\n",
        )?;

        let fix_out = fixture.output(&repo, &["doctor", "fix"])?;
        let fix_json: Value = serde_json::from_slice(&fix_out.stdout)?;
        assert!(
            fix_json["data"].as_array().is_some_and(|rows| rows
                .iter()
                .any(|row| row["name"] == "git-interlock" && row["ok"] == false)),
            "sd doctor fix must refuse worktree-config custom core.hooksPath without provenance: {fix_json}"
        );
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
        assert!(!sd_dir.join("git-hooks").exists());
        assert!(
            git2::Config::open(&config_path)?
                .get_string("core.hooksPath")
                .is_err(),
            "sd doctor fix must not write a local core.hooksPath when config.worktree owns it"
        );
    }

    // WHY: Arbitrary gen-* suffixes like .sd/git-hooks/gen-custom must not be treated as Soda generations.
    {
        let repo = init_standalone_repo(&fixture, "non-soda-gen-custom-no-sd")?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        fs::remove_dir_all(&sd_dir)?;
        let custom_gen = slash_path(&sd_dir.join("git-hooks").join("gen-custom"));
        {
            let repository = Repository::open(&repo)?;
            repository
                .config()?
                .set_str("core.hooksPath", &custom_gen)?;
        }

        let _ = fixture.output(&repo, &["doctor", "fix"])?;
        let local_after =
            git2::Config::open(&repo.join(".git").join("config"))?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, custom_gen,
            "sd doctor fix must not clear non-Soda gen-custom core.hooksPath without .sd/"
        );
        assert!(!sd_dir.exists());
    }

    // WHY: GIT_CONFIG_GLOBAL and GIT_CONFIG_COUNT supplying custom core.hooksPath without provenance must fail closed.
    for (name, use_count_env) in [
        ("git-config-global-custom-with-sd", false),
        ("git-config-count-custom-with-sd", true),
    ] {
        let repo = init_standalone_repo(&fixture, name)?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(sd_dir.join("git-hooks"))?;
        let config_path = repo.join(".git").join("config");
        {
            let mut config = git2::Config::open(&config_path)?;
            let _ = config.remove("core.hooksPath");
        }
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_sd"));
        command
            .current_dir(&repo)
            .args(["doctor", "fix"])
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_CONFIG_SYSTEM")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS");
        if use_count_env {
            command
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "core.hooksPath")
                .env("GIT_CONFIG_VALUE_0", "custom-hooks");
        } else {
            let external_global = fixture.base.join(format!("{name}.gitconfig"));
            fs::write(&external_global, "[core]\n\thooksPath = custom-hooks\n")?;
            command.env("GIT_CONFIG_GLOBAL", &external_global);
        }
        let fix_out = command.output()?;
        let fix_json: Value = serde_json::from_slice(&fix_out.stdout)?;
        assert!(
            fix_json["data"].as_array().is_some_and(|rows| rows
                .iter()
                .any(|row| row["name"] == "git-interlock" && row["ok"] == false)),
            "sd doctor fix must refuse external env core.hooksPath without provenance ({name}): {fix_json}"
        );
        assert!(!sd_dir.join("git-hooks-meta.json").exists());
        assert!(!sd_dir.join("git-hooks").exists());
        assert!(
            git2::Config::open(&config_path)?
                .get_string("core.hooksPath")
                .is_err(),
            "sd doctor fix must not write a local core.hooksPath when {name} owns it"
        );
    }

    // WHY: Global or system core.hooksPath must also block empty-hooks recovery when local .git/config points at .sd/git-hooks.
    for (name, env_key, remove_sd) in [
        (
            "git-config-global-local-managed-with-sd",
            "GIT_CONFIG_GLOBAL",
            false,
        ),
        (
            "git-config-global-local-managed-no-sd",
            "GIT_CONFIG_GLOBAL",
            true,
        ),
        (
            "git-config-system-local-managed-with-sd",
            "GIT_CONFIG_SYSTEM",
            false,
        ),
        (
            "git-config-system-local-managed-no-sd",
            "GIT_CONFIG_SYSTEM",
            true,
        ),
    ] {
        let repo = init_standalone_repo(&fixture, name)?;
        fixture.cli(&repo, &["init"])?;
        let sd_dir = repo.join(".sd");
        let hooks_root = sd_dir.join("git-hooks");
        fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
        fs::remove_dir_all(&hooks_root)?;
        if remove_sd {
            fs::remove_dir_all(&sd_dir)?;
        } else {
            fs::create_dir_all(&hooks_root)?;
            fs::write(hooks_root.join(".lock"), b"")?;
        }
        let configured = slash_path(&hooks_root);
        let config_path = repo.join(".git").join("config");
        {
            let mut config = git2::Config::open(&config_path)?;
            config.set_str("core.hooksPath", &configured)?;
        }
        let external_config = fixture.base.join(format!("{name}.gitconfig"));
        fs::write(&external_config, "[core]\n\thooksPath = custom-hooks\n")?;
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_sd"));
        command
            .current_dir(&repo)
            .args(["doctor", "fix"])
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_CONFIG_SYSTEM")
            .env_remove("GIT_CONFIG_NOSYSTEM")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env(env_key, &external_config);
        let fix_out = command.output()?;
        let fix_json: Value = serde_json::from_slice(&fix_out.stdout)?;
        let local_after = git2::Config::open(&config_path)?.get_string("core.hooksPath")?;
        assert_eq!(
            local_after, configured,
            "sd doctor fix must preserve local core.hooksPath when {env_key} supplies custom-hooks ({name}): {fix_json}"
        );
        if remove_sd {
            assert!(!sd_dir.exists());
        } else {
            assert!(!sd_dir.join("git-hooks-meta.json").exists());
        }
    }

    // WHY: Git for Windows also reads %PROGRAMDATA%\Git\config at system scope.
    if cfg!(windows) {
        for (name, remove_sd) in [
            ("programdata-local-managed-with-sd", false),
            ("programdata-local-managed-no-sd", true),
        ] {
            let repo = init_standalone_repo(&fixture, name)?;
            fixture.cli(&repo, &["init"])?;
            let sd_dir = repo.join(".sd");
            let hooks_root = sd_dir.join("git-hooks");
            fs::remove_file(sd_dir.join("git-hooks-meta.json"))?;
            fs::remove_dir_all(&hooks_root)?;
            if remove_sd {
                fs::remove_dir_all(&sd_dir)?;
            } else {
                fs::create_dir_all(&hooks_root)?;
                fs::write(hooks_root.join(".lock"), b"")?;
            }
            let configured = slash_path(&hooks_root);
            let config_path = repo.join(".git").join("config");
            {
                let mut config = git2::Config::open(&config_path)?;
                config.set_str("core.hooksPath", &configured)?;
            }
            let program_data = fixture.base.join(format!("{name}-programdata"));
            let program_data_git = program_data.join("Git");
            fs::create_dir_all(&program_data_git)?;
            fs::write(
                program_data_git.join("config"),
                "[core]\n\thooksPath = custom-hooks\n",
            )?;
            let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_sd"));
            command
                .current_dir(&repo)
                .args(["doctor", "fix"])
                .env("HOME", &fixture.home)
                .env("USERPROFILE", &fixture.home)
                .env("PROGRAMDATA", &program_data)
                .env_remove("GIT_CONFIG_GLOBAL")
                .env_remove("GIT_CONFIG_SYSTEM")
                .env_remove("GIT_CONFIG_NOSYSTEM")
                .env_remove("GIT_CONFIG_COUNT")
                .env_remove("GIT_CONFIG_PARAMETERS");
            let fix_out = command.output()?;
            let fix_json: Value = serde_json::from_slice(&fix_out.stdout)?;
            let local_after = git2::Config::open(&config_path)?.get_string("core.hooksPath")?;
            assert_eq!(
                local_after, configured,
                "sd doctor fix must preserve local core.hooksPath when PROGRAMDATA\\Git\\config supplies custom-hooks ({name}): {fix_json}"
            );
            if remove_sd {
                assert!(!sd_dir.exists());
            } else {
                assert!(!sd_dir.join("git-hooks-meta.json").exists());
            }
        }
    }

    Ok(())
}

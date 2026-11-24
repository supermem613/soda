use std::fs::{self, FileTimes, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use git2::{Repository, Signature};
use serde_json::Value;
use soda_rs::git_engine::{GitRepository, GitRepositoryError};
use soda_rs::locks::{
    acquire_resource, owner_metadata_path_for, LockError, LockOptions, LockOwnerRecord,
    LockResource, LockScopeKind, LOCK_OWNER_SCHEMA_VERSION,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TARGET_FILE: &str = "soda-lock-holder-target.txt";

fn unique_test_dir(label: &str) -> Result<PathBuf, std::io::Error> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "soda-lock-resilience-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&path)?;
    Ok(path)
}

#[test]
fn lock_holder_child_helper() -> TestResult {
    let cwd = std::env::current_dir()?;
    let marker = cwd.join(TARGET_FILE);
    if !marker.is_file() {
        return Ok(());
    }
    let workspace_raw = fs::read_to_string(&marker)?;
    let workspace = PathBuf::from(workspace_raw.trim());
    let resource = LockResource::worktree(&workspace, "main");
    let _guard = acquire_resource(&resource, LockOptions::default().with_max_retries(0))?;
    println!("READY");
    std::io::stdout().flush()?;
    let mut buffer = [0u8; 1];
    let _ = std::io::stdin().read(&mut buffer);
    Ok(())
}

#[test]
fn killed_lock_holder_heals_immediately_without_stale_wait() -> TestResult {
    let root = unique_test_dir("crash-heal")?;
    let workspace = root.join("repo").join(".sd");
    let holder_dir = root.join("holder");
    fs::create_dir_all(&workspace)?;
    fs::create_dir_all(&holder_dir)?;
    fs::write(
        holder_dir.join(TARGET_FILE),
        workspace.to_string_lossy().as_bytes(),
    )?;

    let mut child = Command::new(std::env::current_exe()?)
        .current_dir(&holder_dir)
        .args([
            "--exact",
            "lock_scope_resilience::lock_holder_child_helper",
            "--nocapture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let child_pid = child.id();
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("child stdout was not piped"))?;
    let mut reader = BufReader::new(stdout);
    let mut ready = false;
    let mut line = String::new();
    while reader.read_line(&mut line)? > 0 {
        if line.trim() == "READY" {
            ready = true;
            break;
        }
        line.clear();
    }
    if !ready {
        let _ = child.kill();
        let output = child.wait_with_output()?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = fs::remove_dir_all(&root);
        return Err(std::io::Error::other(format!(
            "child lock holder did not become ready; stderr: {stderr}"
        ))
        .into());
    }

    let resource = LockResource::worktree(&workspace, "main");
    let contended = match acquire_resource(&resource, LockOptions::default().with_max_retries(0)) {
        Ok(mut guard) => {
            let _ = guard.release();
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&root);
            return Err(std::io::Error::other(
                "expected worktree lock contention while child holds OS lock",
            )
            .into());
        }
        Err(error) => error,
    };

    assert!(matches!(contended, LockError::Contended { .. }));
    let message = contended.to_string();
    assert!(
        message.contains(&format!("pid={child_pid}")),
        "expected contention error to report live owner pid={child_pid}, got: {message}"
    );
    assert!(
        message.contains("cmd=\""),
        "expected contention error to report live owner cmd=, got: {message}"
    );
    assert!(
        message.contains("resource=worktree:main"),
        "expected contention error to report resource key, got: {message}"
    );
    assert!(
        message.contains("age="),
        "expected contention error to report lock age, got: {message}"
    );

    child.kill()?;
    let _ = child.wait()?;

    let mut healed = acquire_resource(&resource, LockOptions::default().with_max_retries(0))?;
    let owner_path = owner_metadata_path_for(resource.lock_file());
    let owner_raw = fs::read_to_string(&owner_path)?;
    let owner: LockOwnerRecord = serde_json::from_str(&owner_raw)?;
    assert_eq!(owner.pid, std::process::id());
    assert_eq!(owner.resource, "worktree:main");
    healed.release()?;

    let _ = fs::remove_dir_all(&root);
    Ok(())
}

fn init_soda_git_fixture(
    label: &str,
) -> Result<(PathBuf, PathBuf, PathBuf), Box<dyn std::error::Error>> {
    let root = unique_test_dir(label)?;
    let repo_dir = root.join("repo");
    let home_dir = root.join("home");
    let global_config = home_dir.join("gitconfig");
    fs::create_dir_all(&repo_dir)?;
    fs::create_dir_all(&home_dir)?;
    fs::write(&global_config, b"")?;

    let repository = Repository::init(&repo_dir)?;
    {
        let mut config = repository.config()?;
        config.set_str("user.name", "Soda Lock Test")?;
        config.set_str("user.email", "soda-lock-test@example.invalid")?;
        config.set_bool("core.autocrlf", false)?;
    }
    fs::write(repo_dir.join("tracked.txt"), b"initial\n")?;
    let mut index = repository.index()?;
    index.add_path(Path::new("tracked.txt"))?;
    index.write()?;
    let tree_id = index.write_tree()?;
    let tree = repository.find_tree(tree_id)?;
    let signature = Signature::now("Soda Lock Test", "soda-lock-test@example.invalid")?;
    repository.commit(
        Some("refs/heads/main"),
        &signature,
        &signature,
        "Initial commit",
        &tree,
        &[],
    )?;
    repository.set_head("refs/heads/main")?;
    drop(tree);
    drop(index);
    drop(repository);

    let init = run_sd_cli(&repo_dir, &home_dir, &global_config, &["init"])?;
    assert_eq!(
        init.get("ok"),
        Some(&Value::Bool(true)),
        "sd init failed: {init}"
    );
    Ok((root, repo_dir, home_dir))
}

fn run_sd_cli(
    repo_dir: &Path,
    home_dir: &Path,
    global_config: &Path,
    args: &[&str],
) -> Result<Value, Box<dyn std::error::Error>> {
    let output = Command::new(env!("CARGO_BIN_EXE_sd"))
        .current_dir(repo_dir)
        .env("HOME", home_dir)
        .env("USERPROFILE", home_dir)
        .env("LOCALAPPDATA", home_dir)
        .env("GIT_CONFIG_GLOBAL", global_config)
        .env("GIT_CONFIG_SYSTEM", global_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()?;
    let parsed: Value = serde_json::from_slice(&output.stdout).map_err(|error| {
        std::io::Error::other(format!(
            "failed to parse sd {args:?} JSON ({error}); stdout: {}; stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    })?;
    Ok(parsed)
}

#[test]
fn dead_soda_git_index_lock_is_reclaimed_by_normal_command_and_doctor() -> TestResult {
    let (root, repo_dir, home_dir) = init_soda_git_fixture("dead-git-index-lock")?;
    let global_config = home_dir.join("gitconfig");
    let git_dir = repo_dir.join(".git");
    let index_lock = git_dir.join("index.lock");
    let soda_owner_path = git_dir.join("index.lock.soda-owner");

    // Capture current host from a live owner record, then synthesize a proved-dead owner.
    let template = LockOwnerRecord::current(&LockResource::directory(&git_dir), "template");
    let dead_owner = LockOwnerRecord {
        schema_version: LOCK_OWNER_SCHEMA_VERSION,
        resource: "git-index".to_owned(),
        scope: LockScopeKind::GitIndex,
        pid: u32::MAX,
        process_start_secs: Some(1),
        boot_time_secs: 1,
        host: template.host.clone(),
        command: "sd submit".to_owned(),
        acquired_at_ms: template.acquired_at_ms,
        token: "dead-owner-token-1".to_owned(),
    };
    fs::write(&index_lock, b"stale dead soda lock")?;
    fs::write(&soda_owner_path, serde_json::to_vec_pretty(&dead_owner)?)?;

    // Normal Soda Git index transaction must auto-reclaim dead Soda lock once and clean up sidecar.
    let discovered = GitRepository::discover(&repo_dir)?;
    discovered.checkout_branch("main")?;
    assert!(
        !index_lock.exists(),
        "normal command must reclaim dead Soda index.lock"
    );
    assert!(
        !soda_owner_path.exists(),
        "normal command must remove index.lock.soda-owner after publish"
    );

    // Brand-new dead Soda index.lock must be diagnosed and reclaimed by `sd doctor fix`
    // immediately without waiting for doctor.indexLockStaleHours.
    fs::write(&index_lock, b"fresh dead soda lock")?;
    fs::write(&soda_owner_path, serde_json::to_vec_pretty(&dead_owner)?)?;
    let diagnosis = run_sd_cli(&repo_dir, &home_dir, &global_config, &["doctor"])?;
    let diag_records = diagnosis["data"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("doctor diagnosis missing data array"))?;
    assert!(
        diag_records.iter().any(|record| {
            record["name"] == "git-index-lock"
                && record["ok"] == false
                && record["issueKind"] == "dead-soda-index-lock"
        }),
        "expected doctor to classify fresh dead Soda lock as dead-soda-index-lock: {diagnosis}"
    );

    let fixed = run_sd_cli(&repo_dir, &home_dir, &global_config, &["doctor", "fix"])?;
    let fix_records = fixed["data"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("doctor fix missing data array"))?;
    assert!(
        fix_records.iter().any(|record| {
            record["name"] == "git-index-lock"
                && record["recordType"] == "fix"
                && record["issueKind"] == "dead-soda-index-lock"
                && record["fixStatus"] == "removed"
        }),
        "expected doctor fix to remove dead Soda lock: {fixed}"
    );
    assert!(
        !index_lock.exists(),
        "doctor fix must remove dead index.lock"
    );
    assert!(
        !soda_owner_path.exists(),
        "doctor fix must remove dead index.lock.soda-owner"
    );

    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn live_soda_git_index_lock_fails_closed_even_when_older_than_stale_hours() -> TestResult {
    let (root, repo_dir, home_dir) = init_soda_git_fixture("live-git-index-lock")?;
    let global_config = home_dir.join("gitconfig");
    let git_dir = repo_dir.join(".git");
    let index_lock = git_dir.join("index.lock");
    let soda_owner_path = git_dir.join("index.lock.soda-owner");

    let mut live_owner = LockOwnerRecord::current(&LockResource::directory(&git_dir), "live-token");
    live_owner.resource = "git-index".to_owned();
    live_owner.scope = LockScopeKind::GitIndex;
    fs::write(&index_lock, b"live soda lock sentinel")?;
    OpenOptions::new()
        .write(true)
        .open(&index_lock)?
        .set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60)),
        )?;
    fs::write(&soda_owner_path, serde_json::to_vec_pretty(&live_owner)?)?;

    // Normal Soda write transaction must fail closed with owner diagnostics.
    let discovered = GitRepository::discover(&repo_dir)?;
    let error = match discovered.checkout_branch("main") {
        Ok(()) => {
            let _ = fs::remove_dir_all(&root);
            return Err(std::io::Error::other(
                "expected checkout_branch to fail closed on live Soda index.lock",
            )
            .into());
        }
        Err(error) => error,
    };
    assert!(
        matches!(&error, GitRepositoryError::Index(details) if details.code == "Locked"),
        "expected Locked index error, got: {error:?}"
    );
    let message = error.to_string();
    assert!(
        message.contains(&format!("pid={}", std::process::id())),
        "expected Locked error to include live owner pid, got: {message}"
    );
    assert!(
        message.contains("cmd=\""),
        "expected Locked error to include live owner cmd=, got: {message}"
    );
    assert!(
        message.contains("resource=git-index"),
        "expected Locked error to include resource=git-index, got: {message}"
    );
    assert!(index_lock.is_file(), "live index.lock must remain intact");

    // `sd doctor fix` must refuse to remove a live Soda index.lock even when 25h old.
    let fixed = run_sd_cli(&repo_dir, &home_dir, &global_config, &["doctor", "fix"])?;
    let records = fixed["data"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("doctor fix missing data array"))?;
    assert!(
        records.iter().any(|record| {
            record["name"] == "git-index-lock"
                && record["ok"] == false
                && record["issueKind"] == "live-soda-index-lock"
                && record["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains(&format!("pid={}", std::process::id())))
        }),
        "expected doctor fix to refuse live Soda index.lock even when aged >24h: {fixed}"
    );
    assert!(
        index_lock.is_file(),
        "doctor fix must keep live Soda index.lock intact"
    );
    assert!(
        soda_owner_path.is_file(),
        "doctor fix must keep live Soda index.lock.soda-owner intact"
    );

    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn foreign_git_index_lock_fails_closed_on_normal_command_and_keeps_age_based_doctor_fix(
) -> TestResult {
    let (root, repo_dir, home_dir) = init_soda_git_fixture("foreign-git-index-lock")?;
    let global_config = home_dir.join("gitconfig");
    let git_dir = repo_dir.join(".git");
    let index_lock = git_dir.join("index.lock");

    fs::write(&index_lock, b"foreign git lock")?;
    let discovered = GitRepository::discover(&repo_dir)?;
    let error = match discovered.checkout_branch("main") {
        Ok(()) => {
            let _ = fs::remove_dir_all(&root);
            return Err(std::io::Error::other(
                "expected checkout_branch to fail closed on foreign index.lock",
            )
            .into());
        }
        Err(error) => error,
    };
    assert!(
        matches!(&error, GitRepositoryError::Index(details) if details.code == "Locked"),
        "expected Locked index error for foreign lock, got: {error:?}"
    );
    assert_eq!(fs::read(&index_lock)?, b"foreign git lock");

    // Aging the foreign lock past doctor.indexLockStaleHours allows existing age-based doctor fix.
    OpenOptions::new()
        .write(true)
        .open(&index_lock)?
        .set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60)),
        )?;
    let fixed = run_sd_cli(&repo_dir, &home_dir, &global_config, &["doctor", "fix"])?;
    let records = fixed["data"]
        .as_array()
        .ok_or_else(|| std::io::Error::other("doctor fix missing data array"))?;
    assert!(
        records.iter().any(|record| {
            record["name"] == "git-index-lock"
                && record["recordType"] == "fix"
                && record["issueKind"] == "stale-index-lock"
                && record["fixStatus"] == "removed"
        }),
        "expected doctor fix to preserve age-based removal for foreign index.lock: {fixed}"
    );
    assert!(
        !index_lock.exists(),
        "aged foreign index.lock must be removed"
    );

    let _ = fs::remove_dir_all(&root);
    Ok(())
}

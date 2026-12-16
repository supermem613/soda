use super::*;
use crate::test_support::{Required, RequiredErr};
use std::fs;
use std::path::PathBuf;
use std::thread;

fn test_root(name: &str) -> PathBuf {
    let root = PathBuf::from("target").join(format!("soda-lock-{name}-{}", unix_millis()));
    fs::create_dir_all(&root).required("test root");
    root
}

fn fast_options() -> LockOptions {
    LockOptions::default()
        .with_stale_after(Duration::from_secs(30))
        .with_max_retries(0)
        .with_retry_backoff(1.0, Duration::ZERO, Duration::ZERO)
}

#[test]
fn acquire_release_and_held_probe() {
    let root = test_root("held");
    let mut guard = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
    assert!(root.join(".lock").is_file());
    assert!(root.join(".lock.owner").is_file());
    assert!(!root.join(".lock.lock").exists());
    assert!(is_lock_held(&root, Duration::from_secs(30)));
    guard.release().required("release");
    assert!(!root.join(".lock.owner").exists());
    assert!(!is_lock_held(&root, Duration::from_secs(30)));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn contention_is_reported_with_owner_diagnostics() {
    let root = test_root("contention");
    let mut first = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
    let error = LockGuard::acquire_with_options(&root, fast_options()).required_err("contention");
    assert!(matches!(error, LockError::Contended { .. }));
    let message = error.to_string();
    assert!(message.contains(&format!("pid={}", std::process::id())));
    assert!(message.contains("age="));
    first.release().required("release");
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn host_mismatch_is_reported_in_contention_diagnostic() {
    let root = test_root("host-mismatch");
    let resource = LockResource::worktree(root.join(".sd"), "main");
    let mut owner = LockOwnerRecord::current(&resource, "tok-remote");
    owner.host = "remote-different-host.invalid".to_owned();
    let error = LockError::Contended {
        lock_dir: resource.lock_file().to_path_buf(),
        resource: resource.label().to_owned(),
        owner: Some(Box::new(owner)),
    };
    let message = error.to_string();
    assert!(message.contains("host mismatch"));
    assert!(message.contains("remote-different-host.invalid"));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn leftover_owner_sidecar_without_os_lock_is_overwritten_immediately() {
    let root = test_root("leftover-owner");
    let resource = LockResource::worktree(root.join(".sd"), "main");
    fs::create_dir_all(resource.lock_file().parent().required("parent")).required("create dir");
    fs::write(resource.lock_file(), b"").required("write empty lock");
    let mut dead_owner = LockOwnerRecord::current(&resource, "dead-token");
    dead_owner.pid = u32::MAX;
    fs::write(
        resource.owner_metadata_path(),
        serde_json::to_vec_pretty(&dead_owner).required("serialize"),
    )
    .required("write leftover owner");

    let mut acquired =
        LockGuard::acquire_resource(&resource, fast_options()).required("immediate self-heal");
    assert_eq!(acquired.owner_record().pid, std::process::id());
    assert_ne!(acquired.owner_token(), "dead-token");
    acquired.release().required("release");
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn operation_error_wins_after_release() {
    let root = test_root("operation-error");
    let result = run_guarded(&root, fast_options(), || -> Result<(), &str> {
        Err("operation")
    });
    assert!(matches!(result, Err(GuardedError::Operation("operation"))));
    assert!(!is_lock_held(&root, Duration::from_secs(30)));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn compromise_is_reported_for_successful_operation() {
    let root = test_root("compromise");
    let result = run_guarded_with_guard(&root, fast_options(), |guard| {
        let mut tampered = guard.owner_record().clone();
        tampered.token = "other-token".to_owned();
        fs::write(
            guard.owner_metadata_path(),
            serde_json::to_vec(&tampered).required("serialize tampered"),
        )
        .required("owner mutation");
        Ok::<_, &str>(())
    });
    assert!(matches!(result, Err(GuardedError::Compromised(_))));
    assert!(!is_lock_held(&root, Duration::from_secs(30)));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn safe_release_swallow_expected_outcomes() {
    let root = test_root("safe-release");
    let mut released = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
    released.release().required("release");
    safe_release(&mut released).required("already released");

    let mut compromised =
        LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
    fs::remove_file(compromised.owner_metadata_path()).required("remove owner");
    safe_release(&mut compromised).required("compromised release");
    assert!(!is_lock_held(&root, Duration::from_secs(30)));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn unexpected_release_failure_is_not_swallowed() {
    let root = test_root("release-error");
    let mut guard = LockGuard::acquire_with_options(&root, fast_options()).required("acquire");
    let owner_path = guard.owner_metadata_path().to_path_buf();
    fs::remove_file(&owner_path).required("remove owner file");
    fs::create_dir(&owner_path).required("replace owner with directory");
    let error = safe_release(&mut guard).required_err("release failure");
    assert!(matches!(error, LockReleaseError::Io { .. }));
    assert!(!is_lock_held(&root, Duration::from_secs(30)));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn lock_matrix_covers_all_canonical_scopes_without_duplicates() {
    let mut scopes = BTreeSet::new();
    let mut names = BTreeSet::new();
    for entry in LOCK_MATRIX {
        assert!(scopes.insert(entry.scope), "duplicate scope in LOCK_MATRIX");
        assert!(
            names.insert(entry.resource_name),
            "duplicate resource_name in LOCK_MATRIX"
        );
        assert!(!entry.writers.is_empty(), "matrix entry must list writers");
        assert!(!entry.lock_artifact.is_empty());
    }
    assert!(scopes.contains(&LockScopeKind::GlobalSidequestRegistry));
    assert!(scopes.contains(&LockScopeKind::ConfigFile));
    assert!(scopes.contains(&LockScopeKind::Worktree));
    assert!(scopes.contains(&LockScopeKind::RepoShelves));
    assert!(scopes.contains(&LockScopeKind::RepoResolutionCache));
    assert!(scopes.contains(&LockScopeKind::RepoRef));
    assert!(scopes.contains(&LockScopeKind::RepoUndoHistory));
    assert!(scopes.contains(&LockScopeKind::HooksDir));
    assert!(scopes.contains(&LockScopeKind::GitIndex));
}

#[test]
fn lock_resources_scope_narrowly_and_sort_deterministically() {
    let root = test_root("resource-matrix");
    let profile = root.join("profile");
    let workspace = root.join("repo").join(".sd");
    let config_a = workspace.join("config.json");
    let config_b = workspace.join("other.json");

    let registry = LockResource::global_sidequest_registry(&profile);
    let canonical_root = fs::canonicalize(&root).required("canonical root");
    assert_eq!(
        registry.lock_file(),
        canonical_root.join("profile").join("sidequests.json.lock")
    );

    let cfg_a = LockResource::config_file(&config_a);
    let cfg_b = LockResource::config_file(&config_b);
    assert_eq!(
        cfg_a.lock_file(),
        canonical_root
            .join("repo")
            .join(".sd")
            .join("config.json.lock")
    );
    assert_ne!(cfg_a.lock_file(), cfg_b.lock_file());

    let cwd = std::env::current_dir().required("current dir");
    let relative_missing = PathBuf::from("nonexistent-soda-lock-rel").join("config.json");
    let absolute_missing = cwd.join(&relative_missing);
    assert_eq!(
        LockResource::config_file(&relative_missing),
        LockResource::config_file(&absolute_missing)
    );

    let worktree = LockResource::worktree(&workspace, "main");
    let shelves = LockResource::repo_shelves(&workspace);
    let resolution_cache = LockResource::repo_resolution_cache(&workspace);
    let ref_main = LockResource::repo_ref(&workspace, "refs/heads/main");
    let ref_feat = LockResource::repo_ref(&workspace, "refs/heads/feature");
    assert_ne!(ref_main.lock_file(), ref_feat.lock_file());
    assert_ne!(worktree.lock_file(), shelves.lock_file());
    assert_ne!(worktree.lock_file(), resolution_cache.lock_file());

    let ordered = order_unique_resources(&[
        ref_main.clone(),
        resolution_cache.clone(),
        shelves.clone(),
        worktree.clone(),
        worktree.clone(),
        cfg_a.clone(),
        registry.clone(),
    ]);
    assert_eq!(
        ordered.iter().map(LockResource::scope).collect::<Vec<_>>(),
        vec![
            LockScopeKind::GlobalSidequestRegistry,
            LockScopeKind::ConfigFile,
            LockScopeKind::Worktree,
            LockScopeKind::RepoShelves,
            LockScopeKind::RepoResolutionCache,
            LockScopeKind::RepoRef,
        ]
    );
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn lock_set_acquires_in_canonical_order_and_unwinds_on_contention() {
    let root = test_root("lock-set");
    let workspace = root.join(".sd");
    let worktree = LockResource::worktree(&workspace, "main");
    let shelves = LockResource::repo_shelves(&workspace);

    let mut held_shelves =
        LockGuard::acquire_resource(&shelves, fast_options()).required("hold shelves");
    let error = LockSet::acquire(&[shelves.clone(), worktree.clone()], fast_options())
        .required_err("expected shelves contention");
    assert!(matches!(error, LockError::Contended { .. }));

    // Worktree lock must have been unwound when shelves acquisition failed.
    let mut worktree_after =
        LockGuard::acquire_resource(&worktree, fast_options()).required("worktree should be free");
    worktree_after.release().required("release worktree");
    held_shelves.release().required("release shelves");

    let mut set = LockSet::acquire(&[shelves, worktree], fast_options()).required("lock set");
    assert_eq!(set.len(), 2);
    set.release().required("release lock set");
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn lock_owner_record_captures_live_process_identity_and_formats_summary() {
    let root = test_root("owner-record");
    let resource = LockResource::worktree(root.join(".sd"), "main");
    let owner = LockOwnerRecord::current(&resource, "tok-1");
    assert_eq!(owner.schema_version, LOCK_OWNER_SCHEMA_VERSION);
    assert_eq!(owner.pid, std::process::id());
    assert!(owner.process_start_secs.is_some());
    assert_eq!(owner.scope, LockScopeKind::Worktree);
    assert_eq!(owner.resource, "worktree:main");
    assert!(!owner.host.is_empty());
    assert!(!owner.command.is_empty());

    let summary = owner.format_summary(owner.acquired_at_ms.saturating_add(4_500));
    assert!(summary.contains(&format!("pid={}", owner.pid)));
    assert!(summary.contains(&format!("cmd=\"{}\"", owner.command)));
    assert!(summary.contains("resource=worktree:main"));
    assert!(summary.contains("age=4s"));
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn git_lock_ownership_classifies_live_dead_reused_host_mismatch_and_foreign() {
    let root = test_root("git-lock-owner");
    let lock_path = root.join("index.lock");
    fs::write(&lock_path, b"lock").required("seed index.lock");

    // No sidecar => Foreign.
    assert_eq!(
        classify_git_lock_owner(&lock_path),
        GitLockOwnership::Foreign
    );

    // Live Soda owner => SodaLive, never reclaimed.
    let live = write_git_lock_owner(&lock_path).required("write live git lock owner");
    assert!(matches!(
        classify_git_lock_owner(&lock_path),
        GitLockOwnership::SodaLive(record) if record.pid == live.pid
    ));
    assert!(reclaim_dead_soda_git_lock(&lock_path)
        .required("live lock not reclaimed")
        .is_none());
    assert!(lock_path.is_file());

    // Host mismatch => HostMismatch, never reclaimed.
    let mut remote = live.clone();
    remote.host = "other-host-xyz.invalid".to_owned();
    fs::write(
        git_lock_owner_path(&lock_path),
        serde_json::to_vec_pretty(&remote).required("serialize remote owner"),
    )
    .required("write remote owner");
    assert!(matches!(
        classify_git_lock_owner(&lock_path),
        GitLockOwnership::HostMismatch(_)
    ));
    assert!(format_git_lock_diagnostic(&lock_path).contains("another host"));
    assert!(reclaim_dead_soda_git_lock(&lock_path)
        .required("remote lock not reclaimed")
        .is_none());
    assert!(lock_path.is_file());

    // PID reuse (same live PID, wrong process_start_secs) => SodaDead and reclaimable.
    let mut reused = live.clone();
    reused.process_start_secs = Some(live.process_start_secs.unwrap_or(0).saturating_add(999));
    fs::write(
        git_lock_owner_path(&lock_path),
        serde_json::to_vec_pretty(&reused).required("serialize reused owner"),
    )
    .required("write reused owner");
    assert!(matches!(
        classify_git_lock_owner(&lock_path),
        GitLockOwnership::SodaDead(_)
    ));
    let reclaimed = reclaim_dead_soda_git_lock(&lock_path)
        .required("reclaim reused-pid lock")
        .required("expected reclaimed owner");
    assert_eq!(reclaimed.token, reused.token);
    assert!(!lock_path.exists());
    assert!(!git_lock_owner_path(&lock_path).exists());

    // Rebooted host (different boot_time_secs) => SodaDead and reclaimable.
    fs::write(&lock_path, b"lock-after-reboot").required("reseed index.lock");
    let mut rebooted = live;
    rebooted.boot_time_secs = rebooted.boot_time_secs.saturating_sub(3600);
    rebooted.lock_file_id = Some(lock_file_identity(&lock_path).required("reboot file id"));
    fs::write(
        git_lock_owner_path(&lock_path),
        serde_json::to_vec_pretty(&rebooted).required("serialize rebooted owner"),
    )
    .required("write rebooted owner");
    assert!(matches!(
        classify_git_lock_owner(&lock_path),
        GitLockOwnership::SodaDead(_)
    ));
    assert!(reclaim_dead_soda_git_lock(&lock_path)
        .required("reclaim rebooted lock")
        .is_some());
    assert!(!lock_path.exists());
    assert!(!git_lock_owner_path(&lock_path).exists());

    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn reference_lock_recovery_preserves_live_owners_and_changed_files() {
    for case in ["live", "other-host", "dead", "replaced", "modified"] {
        let root = test_root(&format!("reference-recovery-{case}"));
        let lock_path = root.join("main.lock");
        let modified = SystemTime::now() - Duration::from_secs(48 * 60 * 60);
        let age_file = |path: &Path, modified| {
            OpenOptions::new()
                .write(true)
                .open(path)
                .required("open lock for captured last-write time")
                .set_times(std::fs::FileTimes::new().set_modified(modified))
                .required("set captured last-write time");
        };
        fs::write(&lock_path, []).required("seed empty reference lock");
        age_file(&lock_path, modified);
        let snapshot = reference_lock_snapshot(&root, Path::new("main.lock"))
            .required("capture lock metadata and identity together");
        let expected = snapshot.file_id;
        assert!(matches!(snapshot.ownership, GitLockOwnership::Foreign));
        let modified = snapshot
            .metadata
            .modified()
            .required("read stored last-write time");
        match case {
            "live" | "other-host" | "dead" => {
                let mut owner = write_git_lock_owner(&lock_path).required("record lock owner");
                if case == "other-host" {
                    owner.host = "other-host.invalid".to_owned();
                } else if case == "dead" {
                    owner.pid = 0;
                }
                fs::write(
                    git_lock_owner_path(&lock_path),
                    serde_json::to_vec(&owner).required("serialize owner"),
                )
                .required("persist owner");
                let classified = reference_lock_snapshot(&root, Path::new("main.lock"))
                    .required("classify pinned lock owner");
                match case {
                    "live" => assert!(matches!(
                        classified.ownership,
                        GitLockOwnership::SodaLive(_)
                    )),
                    "other-host" => {
                        assert!(matches!(
                            classified.ownership,
                            GitLockOwnership::HostMismatch(_)
                        ))
                    }
                    "dead" => assert!(matches!(
                        classified.ownership,
                        GitLockOwnership::SodaDead(_)
                    )),
                    _ => {}
                }
            }
            "replaced" => {
                fs::rename(&lock_path, root.join("original.lock")).required("retain original file");
                fs::write(&lock_path, []).required("create a different lock instance");
                age_file(&lock_path, modified);
            }
            "modified" => age_file(&lock_path, modified - Duration::from_secs(60)),
            _ => {}
        }
        let retained = lock_file_identity(&lock_path).required("capture current file identity");
        let result = reclaim_stale_reference_lock(
            &root,
            Path::new("main.lock"),
            &expected,
            modified,
            Duration::from_secs(24 * 60 * 60),
        );
        if cfg!(windows) && case == "dead" {
            assert!(result.required("recover verified dead owner"));
            assert!(!lock_path.exists());
            assert!(!git_lock_owner_path(&lock_path).exists());
        } else {
            if cfg!(windows) {
                assert!(
                    !result.required("preserve live owner or changed file"),
                    "{case}"
                );
            } else {
                assert_eq!(
                    result.required_err("unsupported owner proof").kind(),
                    io::ErrorKind::Unsupported
                );
            }
            assert_eq!(
                lock_file_identity(&lock_path).required("lock retained"),
                retained,
                "{case}"
            );
        }
        fs::remove_dir_all(root).required("cleanup reference lock test");
    }
}

#[test]
fn concurrent_git_index_reclaim_has_single_winner_and_preserves_live_lock() {
    use std::sync::{Arc, Barrier};

    let root = test_root("git-lock-concurrent-reclaim");
    let lock_path = root.join("index.lock");
    fs::write(&lock_path, b"dead soda lock").required("seed dead index.lock");
    let mut dead = LockOwnerRecord::current(&LockResource::git_index(&root), "dead-token");
    dead.pid = u32::MAX;
    dead.boot_time_secs = 1;
    dead.lock_file_id = Some(lock_file_identity(&lock_path).required("dead lock file id"));
    fs::write(
        git_lock_owner_path(&lock_path),
        serde_json::to_vec_pretty(&dead).required("serialize dead owner"),
    )
    .required("write dead owner");

    let threads = 8;
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::with_capacity(threads);
    for _ in 0..threads {
        let barrier = Arc::clone(&barrier);
        let path = lock_path.clone();
        handles.push(thread::spawn(move || {
            barrier.wait();
            acquire_git_index_lock(&path)
        }));
    }

    let mut winners = Vec::new();
    let mut locked_losers = 0usize;
    for handle in handles {
        match handle.join().required("join reclaimer thread") {
            Ok((file, owner)) => winners.push((file, owner)),
            Err(GitIndexAcquireError::Locked(_)) => locked_losers += 1,
            Err(GitIndexAcquireError::Io { path, source }) => {
                panic!("unexpected IO error at {}: {source}", path.display());
            }
        }
    }

    assert_eq!(
        winners.len(),
        1,
        "exactly one concurrent reclaimer must win"
    );
    assert_eq!(
        locked_losers,
        threads - 1,
        "all losing reclaimers must fail closed"
    );

    let (winner_file, winner_owner) = winners.remove(0);
    assert!(
        lock_path.is_file(),
        "losers must never delete the winner's live replacement index.lock"
    );
    let on_disk = read_owner_record(&git_lock_owner_path(&lock_path))
        .required("winner owner sidecar must remain intact");
    assert_eq!(on_disk.token, winner_owner.token);

    drop(winner_file);
    let _ = fs::remove_file(&lock_path);
    release_git_lock_owner(&lock_path, &winner_owner.token);
    assert!(!git_lock_owner_path(&lock_path).exists());
    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn direct_process_start_time_matches_sysinfo_for_current_process() {
    let pid = std::process::id();
    let fast = process_start_time_secs(pid).required("current process start time");
    let mut system = System::new();
    let process_id = Pid::from_u32(pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[process_id]),
        true,
        ProcessRefreshKind::nothing(),
    );
    let sysinfo_start = system
        .process(process_id)
        .required("sysinfo current process")
        .start_time();
    assert_eq!(fast, sysinfo_start);
    assert!(is_process_alive(pid));
    assert!(!is_process_alive(0));
}

#[test]
fn stale_soda_sidecar_does_not_unlink_fresh_foreign_git_index_lock() {
    let root = test_root("git-lock-foreign-replacement");
    let lock_path = root.join("index.lock");

    // Soda creates index.lock, writes owner sidecar, then disappears leaving
    // a dead sidecar behind.
    fs::write(&lock_path, b"old-soda-lock").required("seed old soda index.lock");
    let mut dead = write_git_lock_owner(&lock_path).required("write old soda owner");
    dead.pid = u32::MAX;
    dead.boot_time_secs = 1;
    fs::write(
        git_lock_owner_path(&lock_path),
        serde_json::to_vec_pretty(&dead).required("serialize dead owner"),
    )
    .required("write dead owner");

    // Old lock is gone; raw Git creates a fresh index.lock at the same path.
    fs::remove_file(&lock_path).required("remove old soda lock");
    fs::write(&lock_path, b"raw-git-live-lock").required("seed foreign index.lock");

    assert_eq!(
        classify_git_lock_owner(&lock_path),
        GitLockOwnership::Foreign,
        "stale sidecar for a different file instance must classify as Foreign"
    );
    assert!(
        reclaim_dead_soda_git_lock(&lock_path)
            .required("reclaim check")
            .is_none(),
        "stale sidecar must never reclaim a foreign replacement index.lock"
    );
    assert_eq!(
        fs::read(&lock_path).required("read foreign index.lock"),
        b"raw-git-live-lock"
    );
    assert!(
        matches!(
            acquire_git_index_lock(&lock_path),
            Err(GitIndexAcquireError::Locked(_))
        ),
        "acquire must fail closed against foreign replacement index.lock"
    );
    assert_eq!(
        fs::read(&lock_path).required("read foreign index.lock after acquire"),
        b"raw-git-live-lock"
    );

    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn dead_soda_sidecar_without_file_identity_fails_closed() {
    let root = test_root("git-lock-missing-file-id");
    let lock_path = root.join("index.lock");
    fs::write(&lock_path, b"foreign-git-lock").required("seed index.lock");

    // Sidecar has dead PID but no lock file identity proof.
    let mut dead = LockOwnerRecord::current(&LockResource::git_index(&root), "no-id-token");
    dead.pid = u32::MAX;
    dead.boot_time_secs = 1;
    fs::write(
        git_lock_owner_path(&lock_path),
        serde_json::to_vec_pretty(&dead).required("serialize dead owner"),
    )
    .required("write dead owner");

    assert_eq!(
        classify_git_lock_owner(&lock_path),
        GitLockOwnership::Foreign,
        "owner sidecar without file identity must fail closed as Foreign"
    );
    assert!(
        reclaim_dead_soda_git_lock(&lock_path)
            .required("reclaim check")
            .is_none(),
        "owner sidecar without file identity must not unlink index.lock"
    );
    assert_eq!(
        fs::read(&lock_path).required("read surviving index.lock"),
        b"foreign-git-lock"
    );

    fs::remove_dir_all(root).required("cleanup");
}

#[test]
fn dead_soda_reference_lock_reclaim_enforces_owner_and_identity_guards() {
    for case in [
        "dead",
        "live",
        "other-host",
        "foreign",
        "replaced",
        "nonempty",
    ] {
        let root = test_root(&format!("dead-soda-ref-reclaim-{case}"));
        let lock_path = root.join("main.lock");
        let bytes: &[u8] = if case == "nonempty" {
            b"partial\n"
        } else {
            b""
        };
        fs::write(&lock_path, bytes).required("seed recent reference lock");
        if case != "foreign" {
            let mut owner = write_git_reference_lock_owner(&root, &lock_path, "refs/heads/main")
                .required("write reference lock owner");
            match case {
                "dead" | "replaced" | "nonempty" => owner.pid = 0,
                "other-host" => owner.host = "other-host.invalid".to_owned(),
                _ => {}
            }
            fs::write(
                git_lock_owner_path(&lock_path),
                serde_json::to_vec(&owner).required("serialize reference lock owner"),
            )
            .required("persist reference lock owner");
        }
        let snapshot = reference_lock_snapshot(&root, Path::new("main.lock"))
            .required("snapshot reference lock");
        if case == "replaced" {
            fs::rename(&lock_path, root.join("original.lock"))
                .required("retain original reference lock");
            fs::write(&lock_path, []).required("seed replacement reference lock");
        }
        let reclaimed =
            reclaim_dead_soda_reference_lock(&root, Path::new("main.lock"), &snapshot.file_id)
                .required("reclaim dead soda reference lock");
        if case == "dead" {
            assert!(
                reclaimed.is_some(),
                "recent empty dead Soda reference lock must be reclaimed"
            );
            assert!(!lock_path.exists());
            assert!(!git_lock_owner_path(&lock_path).exists());
        } else {
            assert!(
                reclaimed.is_none(),
                "non-dead, foreign, replaced, or nonempty reference lock must be preserved: {case}"
            );
            assert!(lock_path.exists(), "lock must remain intact for {case}");
        }
        fs::remove_dir_all(root).required("cleanup");
    }
}

#[test]
fn reference_lock_owner_write_and_release_serialize_and_keep_refs_clean() {
    let root = test_root("ref-owner-guard-serialization");
    let heads_dir = root.join("refs").join("heads");
    fs::create_dir_all(&heads_dir).required("create refs/heads");
    let lock_path = heads_dir.join("main.lock");
    fs::write(&lock_path, []).required("seed reference lock");

    let owner_a = write_git_reference_lock_owner(&root, &lock_path, "refs/heads/main")
        .required("write initial reference lock owner");
    assert!(
        root.join("soda-ref-reclaim").exists(),
        "reference reclaim guard must live outside refs/"
    );
    let entries: Vec<String> = fs::read_dir(&heads_dir)
        .required("list refs/heads")
        .map(|entry| {
            entry
                .required("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        entries.iter().all(|name| !name.contains("soda-reclaim")),
        "refs/heads must never contain .soda-reclaim files: {entries:?}"
    );

    // Hold the reclaim guard while a second writer tries to publish its sidecar;
    // the writer must serialize behind the guard instead of racing an active cleanup.
    let guard = GitReclaimGuard::acquire_at(
        crate::core::reference_locks::reference_lock_reclaim_path(&root),
    )
    .required("acquire reference reclaim guard");
    let root_for_writer = root.clone();
    let lock_for_writer = lock_path.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let writer = thread::spawn(move || {
        started_tx.send(()).required("signal writer start");
        let owner_b =
            write_git_reference_lock_owner(&root_for_writer, &lock_for_writer, "refs/heads/main")
                .required("write serialized reference lock owner");
        done_tx.send(owner_b).required("send writer result");
    });
    started_rx.recv().required("wait for writer thread");
    // Remove owner A while holding the guard; owner B must still be published afterward.
    remove_matching_owner_sidecar(&git_lock_owner_path(&lock_path), &owner_a.token)
        .required("remove owner A sidecar under guard");
    drop(guard);

    let owner_b = done_rx
        .recv_timeout(Duration::from_secs(5))
        .required("writer must finish after guard release");
    writer.join().required("join writer thread");
    assert_eq!(
        read_owner_record(&git_lock_owner_path(&lock_path)).map(|record| record.token),
        Some(owner_b.token.clone()),
        "owner B sidecar must survive owner A cleanup"
    );

    release_git_reference_lock_owner(&root, &lock_path, &owner_a.token);
    assert_eq!(
        read_owner_record(&git_lock_owner_path(&lock_path)).map(|record| record.token),
        Some(owner_b.token.clone()),
        "stale token release must not remove owner B sidecar"
    );

    release_git_reference_lock_owner(&root, &lock_path, &owner_b.token);
    assert!(!git_lock_owner_path(&lock_path).exists());

    // Even with a nested `refs` branch, sibling `objects`/`HEAD` ref paths, and a repo
    // inside a parent folder named `refs`, passing `anchor_dir` explicitly always places
    // `soda-ref-reclaim` directly in the Git directory and never inside `.git/refs/`.
    let nested_repo_git = root.join("refs").join("repo").join(".git");
    let team_dir = nested_repo_git.join("refs").join("heads").join("team");
    let nested_refs = team_dir.join("refs");
    fs::create_dir_all(&nested_refs).required("create nested refs dir");
    fs::create_dir_all(team_dir.join("objects")).required("create sibling objects branch dir");
    fs::write(team_dir.join("objects").join("other"), b"0000\n")
        .required("seed sibling objects branch");
    fs::write(team_dir.join("HEAD"), b"0000\n").required("seed sibling HEAD branch");
    fs::write(nested_repo_git.join("HEAD"), b"ref: refs/heads/main\n").required("seed HEAD");
    let nested_lock = nested_refs.join("topic.lock");
    fs::write(&nested_lock, []).required("seed nested ref lock");
    let nested_owner = write_git_reference_lock_owner(
        &nested_repo_git,
        &nested_lock,
        "refs/heads/team/refs/topic",
    )
    .required("write nested ref lock owner");
    assert!(nested_repo_git.join("soda-ref-reclaim").exists());
    assert!(
        !team_dir.join("soda-ref-reclaim").exists(),
        "reclaim guard must never be created inside .git/refs/"
    );
    release_git_reference_lock_owner(&nested_repo_git, &nested_lock, &nested_owner.token);

    // Linked-worktree HEAD locks must share the exact same anchor and reclaim guard
    // between writer/releaser and doctor reclaimer (`common_git_dir/soda-ref-reclaim`).
    let linked_worktree_git = nested_repo_git.join("worktrees").join("sidequest-a");
    fs::create_dir_all(&linked_worktree_git).required("create linked worktree git dir");
    let (linked_anchor, linked_rel) =
        reference_lock_anchor(&linked_worktree_git, &nested_repo_git, "HEAD");
    assert_eq!(linked_anchor, nested_repo_git.as_path());
    assert_eq!(linked_rel, Path::new("worktrees/sidequest-a/HEAD.lock"));
    let linked_head_lock = linked_anchor.join(&linked_rel);
    fs::write(&linked_head_lock, []).required("seed linked worktree HEAD.lock");
    let mut linked_owner = write_git_reference_lock_owner(linked_anchor, &linked_head_lock, "HEAD")
        .required("write linked worktree HEAD owner");
    linked_owner.pid = 0;
    fs::write(
        git_lock_owner_path(&linked_head_lock),
        serde_json::to_vec(&linked_owner).required("serialize dead linked HEAD owner"),
    )
    .required("persist dead linked HEAD owner");
    let linked_snapshot =
        reference_lock_snapshot(linked_anchor, &linked_rel).required("snapshot linked HEAD");
    let reclaimed_linked =
        reclaim_dead_soda_reference_lock(linked_anchor, &linked_rel, &linked_snapshot.file_id)
            .required("reclaim linked worktree HEAD.lock");
    assert!(reclaimed_linked.is_some());
    assert!(!linked_head_lock.exists());
    assert!(!git_lock_owner_path(&linked_head_lock).exists());
    assert!(
        !linked_worktree_git.join("soda-ref-reclaim").exists(),
        "linked worktree HEAD must serialize on common_git_dir/soda-ref-reclaim, not worktree git_dir"
    );

    fs::remove_dir_all(root).required("cleanup");
}

#[cfg(unix)]
#[test]
fn dead_soda_reference_lock_reclaim_rejects_symlinked_parent_directory() {
    use std::os::unix::fs::symlink;

    let root = test_root("dead-soda-ref-symlink-parent");
    let real_heads = root.join("real-heads");
    let refs_dir = root.join("refs");
    fs::create_dir_all(&real_heads).required("create real-heads");
    fs::create_dir_all(&refs_dir).required("create refs");
    let real_lock = real_heads.join("main.lock");
    fs::write(&real_lock, []).required("seed redirected reference lock");
    let mut owner = write_git_reference_lock_owner(&root, &real_lock, "refs/heads/main")
        .required("write dead owner sidecar");
    owner.pid = 0;
    fs::write(
        git_lock_owner_path(&real_lock),
        serde_json::to_vec(&owner).required("serialize dead owner"),
    )
    .required("persist dead owner");
    let real_file_id = lock_file_identity(&real_lock).required("real lock identity");
    symlink(&real_heads, refs_dir.join("heads")).required("symlink refs/heads");

    let relative = Path::new("refs/heads/main.lock");
    let snapshot_err = reference_lock_snapshot(&root, relative)
        .required_err("snapshot must refuse symlinked parent directory");
    assert_eq!(snapshot_err.kind(), io::ErrorKind::PermissionDenied);
    let reclaimed = reclaim_dead_soda_reference_lock(&root, relative, &real_file_id)
        .required("reclaim must safely refuse symlinked parent directory");
    assert!(reclaimed.is_none());
    assert!(real_lock.exists());
    assert!(git_lock_owner_path(&real_lock).exists());

    fs::remove_dir_all(root).required("cleanup");
}

#[cfg(unix)]
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[cfg(unix)]
use rustix::fs::{AtFlags, Mode, OFlags};

#[cfg(windows)]
use crate::core::locks::read_owner_record;
use crate::core::locks::{
    classify_git_lock_owner_record, git_lock_owner_path, lock_file_identity,
    lock_file_identity_from_file, remove_matching_owner_sidecar, write_git_lock_owner_for_resource,
    GitLockOwnership, GitReclaimGuard, LockFileIdentity, LockOwnerRecord, LockResource,
};

const REFERENCE_RECLAIM_GUARD_NAME: &str = "soda-ref-reclaim";

// INVARIANT: Always place the reference-lock reclaim guard directly under the Git anchor
// directory (`reference_lock_anchor`) so it can never land inside `.git/refs/` and so
// writer, releaser, and doctor reclaimer always serialize on the exact same guard file,
// including for linked-worktree `HEAD.lock`.
pub(crate) fn reference_lock_reclaim_path(anchor_dir: &Path) -> PathBuf {
    anchor_dir.join(REFERENCE_RECLAIM_GUARD_NAME)
}

/// The writers of `index.lock` serialize on their own guard file.
fn reclaim_guard_name(relative_lock: &Path) -> &'static str {
    if relative_lock == Path::new("index.lock") {
        "index.lock.soda-reclaim"
    } else {
        REFERENCE_RECLAIM_GUARD_NAME
    }
}

/// Resolves the canonical `(anchor_dir, relative_lock_path)` for a Git reference lock.
pub(crate) fn reference_lock_anchor<'a>(
    git_dir: &'a Path,
    common_git_dir: &'a Path,
    reference: &str,
) -> (&'a Path, PathBuf) {
    let leaf = PathBuf::from(format!("{reference}.lock"));
    if reference != "HEAD" {
        return (common_git_dir, leaf);
    }
    let git_components: PathBuf = git_dir.components().collect();
    let common_components: PathBuf = common_git_dir.components().collect();
    if let Some(relative_git_dir) = git_components
        .strip_prefix(&common_components)
        .ok()
        .filter(|relative| !relative.as_os_str().is_empty())
    {
        return (common_git_dir, relative_git_dir.join(leaf));
    }
    (git_dir, leaf)
}

/// Snapshot of a reference lock captured under one pinned handle.
#[derive(Debug)]
pub struct ReferenceLockSnapshot {
    pub metadata: fs::Metadata,
    pub file_id: LockFileIdentity,
    pub ownership: GitLockOwnership,
}

#[cfg(windows)]
fn classify_pinned_git_lock_owner(
    pinned_lock_path: &Path,
    metadata: &fs::Metadata,
    file_id: &LockFileIdentity,
) -> GitLockOwnership {
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return GitLockOwnership::Foreign;
    }
    let owner_path = git_lock_owner_path(pinned_lock_path);
    let Some(owner) = read_owner_record(&owner_path) else {
        return GitLockOwnership::Foreign;
    };
    classify_git_lock_owner_record(owner, file_id)
}

fn is_regular_file(metadata: &fs::Metadata) -> bool {
    metadata.is_file() && !metadata.file_type().is_symlink()
}

#[cfg(windows)]
fn reference_lock_leaf_name(relative_lock: &Path) -> io::Result<&std::ffi::OsStr> {
    relative_lock
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "reference lock has no name"))
}

#[cfg(unix)]
struct PinnedUnixReferenceLock {
    parent_fd: OwnedFd,
    leaf_name: OsString,
    file: fs::File,
}

#[cfg(unix)]
fn map_unix_nofollow_error(errno: rustix::io::Errno) -> io::Error {
    match errno {
        rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR => io::Error::new(
            io::ErrorKind::PermissionDenied,
            "reference lock traverses a symbolic link or non-directory below its anchor",
        ),
        other => io::Error::from(other),
    }
}

#[cfg(unix)]
fn open_unix_anchor_dir(anchor_dir: &Path) -> io::Result<OwnedFd> {
    rustix::fs::open(
        anchor_dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)
}

#[cfg(unix)]
fn open_pinned_unix_reference_lock_from_anchor(
    anchor_fd: &OwnedFd,
    relative_lock: &Path,
) -> io::Result<PinnedUnixReferenceLock> {
    let mut parts = Vec::new();
    for component in relative_lock.components() {
        let std::path::Component::Normal(part) = component else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "reference lock path must stay relative to its anchor",
            ));
        };
        parts.push(part);
    }
    let Some(leaf_name) = parts.pop() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "reference lock relative path is empty",
        ));
    };
    // INVARIANT: Pin every directory component below `anchor_fd` with `O_DIRECTORY | O_NOFOLLOW`
    // so subsequent lock inspection, sidecar reads, and `unlinkat` cannot be redirected by a
    // concurrent parent directory swap.
    let mut parts_iter = parts.into_iter();
    let parent_fd = if let Some(first_part) = parts_iter.next() {
        let mut dir_fd = rustix::fs::openat(
            anchor_fd,
            first_part,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(map_unix_nofollow_error)?;
        for part in parts_iter {
            dir_fd = rustix::fs::openat(
                &dir_fd,
                part,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(map_unix_nofollow_error)?;
        }
        dir_fd
    } else {
        anchor_fd.try_clone()?
    };
    let lock_fd = rustix::fs::openat(
        &parent_fd,
        leaf_name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(map_unix_nofollow_error)?;
    Ok(PinnedUnixReferenceLock {
        parent_fd,
        leaf_name: leaf_name.to_os_string(),
        file: fs::File::from(lock_fd),
    })
}

#[cfg(unix)]
fn open_pinned_unix_reference_lock(
    anchor_dir: &Path,
    relative_lock: &Path,
) -> io::Result<PinnedUnixReferenceLock> {
    let anchor_fd = open_unix_anchor_dir(anchor_dir)?;
    open_pinned_unix_reference_lock_from_anchor(&anchor_fd, relative_lock)
}

#[cfg(unix)]
fn owner_leaf_name(leaf_name: &OsStr) -> OsString {
    let mut owner_name = leaf_name.to_os_string();
    owner_name.push(".soda-owner");
    owner_name
}

#[cfg(unix)]
fn read_pinned_unix_owner_record(
    parent_fd: &OwnedFd,
    leaf_name: &OsStr,
) -> Option<LockOwnerRecord> {
    let owner_name = owner_leaf_name(leaf_name);
    let fd = rustix::fs::openat(
        parent_fd,
        &owner_name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .ok()?;
    let file = fs::File::from(fd);
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    serde_json::from_reader(file).ok()
}

#[cfg(unix)]
fn classify_pinned_unix_lock_owner(
    pinned: &PinnedUnixReferenceLock,
    metadata: &fs::Metadata,
    file_id: &LockFileIdentity,
) -> GitLockOwnership {
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return GitLockOwnership::Foreign;
    }
    let Some(owner) = read_pinned_unix_owner_record(&pinned.parent_fd, &pinned.leaf_name) else {
        return GitLockOwnership::Foreign;
    };
    classify_git_lock_owner_record(owner, file_id)
}

/// Captures reference-lock metadata, identity, and owner classification from the same pinned handle.
pub fn reference_lock_snapshot(
    anchor_dir: &Path,
    relative_lock: &Path,
) -> io::Result<ReferenceLockSnapshot> {
    #[cfg(windows)]
    let (metadata, file_id, ownership) = {
        let handle =
            soda_windows::file_id::open_reference_lock_no_follow(anchor_dir, relative_lock)?;
        let file = handle.file();
        let metadata = file.metadata()?;
        let file_id = lock_file_identity_from_file(file)?;
        // INVARIANT: Classify the sidecar through the resolved physical parent while ancestors stay pinned.
        let pinned = handle
            .parent_final_path()
            .join(reference_lock_leaf_name(relative_lock)?);
        let ownership = classify_pinned_git_lock_owner(&pinned, &metadata, &file_id);
        (metadata, file_id, ownership)
    };
    #[cfg(unix)]
    let (metadata, file_id, ownership) = {
        let pinned = open_pinned_unix_reference_lock(anchor_dir, relative_lock)?;
        let metadata = pinned.file.metadata()?;
        let file_id = lock_file_identity_from_file(&pinned.file)?;
        let ownership = classify_pinned_unix_lock_owner(&pinned, &metadata, &file_id);
        (metadata, file_id, ownership)
    };
    Ok(ReferenceLockSnapshot {
        metadata,
        file_id,
        ownership,
    })
}

#[cfg(windows)]
fn reclaim_reference_lock_windows(
    anchor_dir: &Path,
    relative_lock: &Path,
    expected: &LockFileIdentity,
    stale_check: Option<(SystemTime, Duration)>,
) -> io::Result<Option<Option<LockOwnerRecord>>> {
    let win_expected = soda_windows::file_id::WindowsFileIdentity {
        volume_serial: expected.device_id,
        file_id: expected.file_id.clone(),
    };
    let Some(handle) = soda_windows::file_id::open_exclusive_if_identity_matches(
        anchor_dir,
        relative_lock,
        &win_expected,
    )?
    else {
        return Ok(None);
    };
    let pinned = handle
        .parent_final_path()
        .join(reference_lock_leaf_name(relative_lock)?);
    let file = handle.file();
    let metadata = file.metadata()?;
    if !is_regular_file(&metadata) {
        return Ok(None);
    }
    if let Some((expected_modified, stale_after)) = stale_check {
        let modified = metadata.modified()?;
        if modified != expected_modified
            || !SystemTime::now()
                .duration_since(modified)
                .is_ok_and(|age| age >= stale_after)
        {
            return Ok(None);
        }
    }
    // INVARIANT: Acquire the reclaim guard before classifying the sidecar or requesting
    // deletion so a guard acquisition failure can never leave deletion requested and
    // sidecar cleanup always serializes with concurrent owner writes.
    let _guard = GitReclaimGuard::acquire_at(anchor_dir.join(reclaim_guard_name(relative_lock)))?;
    let file_id = lock_file_identity_from_file(file)?;
    let owner_path = git_lock_owner_path(&pinned);
    let dead_owner = match (
        stale_check.is_some(),
        read_owner_record(&owner_path).map(|owner| classify_git_lock_owner_record(owner, &file_id)),
    ) {
        (_, Some(GitLockOwnership::SodaDead(owner))) => Some(owner),
        (true, Some(GitLockOwnership::Foreign | GitLockOwnership::HostMismatch(_)) | None) => None,
        _ => return Ok(None),
    };
    if !soda_windows::file_id::delete_open_file(file)? {
        return Ok(None);
    }
    if let Some(owner) = &dead_owner {
        remove_matching_owner_sidecar(&owner_path, &owner.token)?;
    }
    Ok(Some(dead_owner))
}

/// Reclaims a lock proved by `.soda-owner` to belong to a dead local Soda process.
pub(crate) fn reclaim_dead_soda_reference_lock(
    anchor_dir: &Path,
    relative_lock: &Path,
    expected: &LockFileIdentity,
) -> io::Result<Option<LockOwnerRecord>> {
    #[cfg(windows)]
    {
        Ok(reclaim_reference_lock_windows(anchor_dir, relative_lock, expected, None)?.flatten())
    }
    #[cfg(unix)]
    {
        Ok(reclaim_lock_unix(anchor_dir, relative_lock, expected, None)?.flatten())
    }
}

#[cfg(unix)]
fn reclaim_lock_unix(
    anchor_dir: &Path,
    relative_lock: &Path,
    expected: &LockFileIdentity,
    stale_check: Option<(SystemTime, Duration)>,
) -> io::Result<Option<Option<LockOwnerRecord>>> {
    // INVARIANT: Open `anchor_dir` once and bind both `soda-ref-reclaim` and the
    // relative lock traversal to that same pinned directory descriptor.
    let anchor_fd = match open_unix_anchor_dir(anchor_dir) {
        Ok(fd) => fd,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let precheck = match open_pinned_unix_reference_lock_from_anchor(&anchor_fd, relative_lock) {
        Ok(pinned) => pinned,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let pre_meta = precheck.file.metadata()?;
    if !is_regular_file(&pre_meta) || lock_file_identity_from_file(&precheck.file)? != *expected {
        return Ok(None);
    }
    drop(precheck);

    let guard_name = reclaim_guard_name(relative_lock);
    let reclaim_path = anchor_dir.join(guard_name);
    let Some(_guard) = GitReclaimGuard::try_acquire_with_file(&reclaim_path, || {
        let guard_fd = rustix::fs::openat(
            &anchor_fd,
            guard_name,
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(map_unix_nofollow_error)?;
        Ok(fs::File::from(guard_fd))
    })?
    else {
        return Ok(None);
    };
    let pinned = match open_pinned_unix_reference_lock_from_anchor(&anchor_fd, relative_lock) {
        Ok(pinned) => pinned,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let metadata = pinned.file.metadata()?;
    let file_id = lock_file_identity_from_file(&pinned.file)?;
    if !is_regular_file(&metadata) || &file_id != expected {
        return Ok(None);
    }
    if let Some((expected_modified, stale_after)) = stale_check {
        let modified = metadata.modified()?;
        if modified != expected_modified
            || !SystemTime::now()
                .duration_since(modified)
                .is_ok_and(|age| age >= stale_after)
        {
            return Ok(None);
        }
    }
    let dead_owner = match (
        stale_check.is_some(),
        classify_pinned_unix_lock_owner(&pinned, &metadata, &file_id),
    ) {
        (_, GitLockOwnership::SodaDead(owner)) => Some(owner),
        (true, GitLockOwnership::Foreign | GitLockOwnership::HostMismatch(_)) => None,
        _ => return Ok(None),
    };
    match rustix::fs::unlinkat(&pinned.parent_fd, &pinned.leaf_name, AtFlags::empty()) {
        Ok(()) => {}
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(errno) => return Err(io::Error::from(errno)),
    }
    if read_pinned_unix_owner_record(&pinned.parent_fd, &pinned.leaf_name)
        .zip(dead_owner.as_ref())
        .is_some_and(|(current, dead)| current.token == dead.token)
    {
        let owner_name = owner_leaf_name(&pinned.leaf_name);
        match rustix::fs::unlinkat(&pinned.parent_fd, &owner_name, AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(errno) => return Err(io::Error::from(errno)),
        }
    }
    Ok(Some(dead_owner))
}

/// Reclaims an expired lock that has no live owner. Windows also proves that no process has the file
/// open. Other platforms cannot prove that, so their callers must use a longer age.
pub fn reclaim_stale_reference_lock(
    anchor_dir: &Path,
    relative_lock: &Path,
    expected: &LockFileIdentity,
    expected_modified: SystemTime,
    stale_after: Duration,
) -> io::Result<bool> {
    let stale = Some((expected_modified, stale_after));
    #[cfg(windows)]
    let reclaimed = reclaim_reference_lock_windows(anchor_dir, relative_lock, expected, stale)?;
    #[cfg(unix)]
    let reclaimed = reclaim_lock_unix(anchor_dir, relative_lock, expected, stale)?;
    Ok(reclaimed.is_some())
}

pub(crate) fn write_git_reference_lock_owner(
    anchor_dir: &Path,
    lock_path: &Path,
    reference_name: &str,
) -> Result<LockOwnerRecord, io::Error> {
    let _guard = GitReclaimGuard::acquire_at(reference_lock_reclaim_path(anchor_dir))?;
    let resource = LockResource::git_reference(lock_path, reference_name);
    write_git_lock_owner_for_resource(lock_path, &resource, lock_file_identity(lock_path)?)
}

pub(crate) fn release_git_reference_lock_owner(
    anchor_dir: &Path,
    lock_path: &Path,
    expected_token: &str,
) {
    let Ok(_guard) = GitReclaimGuard::acquire_at(reference_lock_reclaim_path(anchor_dir)) else {
        return;
    };
    let _ = remove_matching_owner_sidecar(&git_lock_owner_path(lock_path), expected_token);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::locks::{current_unix_millis, read_owner_record, write_git_lock_owner};
    use crate::test_support::{Required, RequiredErr};
    use std::fs::OpenOptions;
    use std::thread;

    fn test_root(name: &str) -> PathBuf {
        let root =
            PathBuf::from("target").join(format!("soda-ref-lock-{name}-{}", current_unix_millis()));
        fs::create_dir_all(&root).required("test root");
        root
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
                    fs::rename(&lock_path, root.join("original.lock"))
                        .required("retain original file");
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
            if matches!(case, "dead" | "other-host") {
                assert!(
                    result.required("recover a lock without a live owner"),
                    "{case}"
                );
                assert!(!lock_path.exists());
                assert_eq!(
                    git_lock_owner_path(&lock_path).exists(),
                    case == "other-host"
                );
            } else {
                assert!(
                    !result.required("preserve live owner or changed file"),
                    "{case}"
                );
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
                let mut owner =
                    write_git_reference_lock_owner(&root, &lock_path, "refs/heads/main")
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
            if matches!(case, "dead" | "nonempty") {
                assert!(
                    reclaimed.is_some(),
                    "recent dead Soda reference lock must be reclaimed"
                );
                assert!(!lock_path.exists());
                assert!(!git_lock_owner_path(&lock_path).exists());
            } else {
                assert!(
                    reclaimed.is_none(),
                    "non-dead, foreign, or replaced reference lock must be preserved: {case}"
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
        let guard = GitReclaimGuard::acquire_at(reference_lock_reclaim_path(&root))
            .required("acquire reference reclaim guard");
        let root_for_writer = root.clone();
        let lock_for_writer = lock_path.clone();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let writer = thread::spawn(move || {
            started_tx.send(()).required("signal writer start");
            let owner_b = write_git_reference_lock_owner(
                &root_for_writer,
                &lock_for_writer,
                "refs/heads/main",
            )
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
        let mut linked_owner =
            write_git_reference_lock_owner(linked_anchor, &linked_head_lock, "HEAD")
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

    // Guards against the Linux-only CI compilation failure where a #[cfg(unix)] test
    // called `.required_err(...)` on `Result<ReferenceLockSnapshot, io::Error>` while
    // `ReferenceLockSnapshot` lacked `#[derive(Debug)]`.
    #[test]
    fn reference_lock_snapshot_implements_debug_and_errors_for_missing_lock() {
        let root = test_root("ref-snapshot-debug");
        let missing_err = reference_lock_snapshot(&root, Path::new("missing.lock"))
            .required_err("missing reference lock must return an error");
        assert_eq!(missing_err.kind(), io::ErrorKind::NotFound);

        let lock_path = root.join("main.lock");
        fs::write(&lock_path, []).required("seed empty reference lock");
        let snapshot = reference_lock_snapshot(&root, Path::new("main.lock"))
            .required("snapshot existing reference lock");
        assert!(format!("{snapshot:?}").contains("ReferenceLockSnapshot"));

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
}

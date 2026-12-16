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
pub(in crate::core) fn reference_lock_reclaim_path(anchor_dir: &Path) -> PathBuf {
    anchor_dir.join(REFERENCE_RECLAIM_GUARD_NAME)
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

fn is_empty_regular_file(metadata: &fs::Metadata) -> bool {
    metadata.is_file() && !metadata.file_type().is_symlink() && metadata.len() == 0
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
    if !is_empty_regular_file(&metadata) {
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
    let _guard = GitReclaimGuard::acquire_at(reference_lock_reclaim_path(anchor_dir))?;
    let file_id = lock_file_identity_from_file(file)?;
    let owner_path = git_lock_owner_path(&pinned);
    let dead_owner = match (
        stale_check.is_some(),
        read_owner_record(&owner_path).map(|owner| classify_git_lock_owner_record(owner, &file_id)),
    ) {
        (_, Some(GitLockOwnership::SodaDead(owner))) => Some(owner),
        (true, Some(GitLockOwnership::Foreign) | None) => None,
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

/// Reclaims an empty reference lock proved by `.soda-owner` to belong to a dead local Soda process.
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
        // INVARIANT: Open `anchor_dir` once and bind both `soda-ref-reclaim` and the
        // relative lock traversal to that same pinned directory descriptor.
        let anchor_fd = match open_unix_anchor_dir(anchor_dir) {
            Ok(fd) => fd,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let precheck = match open_pinned_unix_reference_lock_from_anchor(&anchor_fd, relative_lock)
        {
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
        if !is_empty_regular_file(&pre_meta)
            || lock_file_identity_from_file(&precheck.file)? != *expected
        {
            return Ok(None);
        }
        drop(precheck);

        let reclaim_path = reference_lock_reclaim_path(anchor_dir);
        let Some(_guard) = GitReclaimGuard::try_acquire_with_file(&reclaim_path, || {
            let guard_fd = rustix::fs::openat(
                &anchor_fd,
                REFERENCE_RECLAIM_GUARD_NAME,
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
        if !is_empty_regular_file(&metadata) || &file_id != expected {
            return Ok(None);
        }
        let GitLockOwnership::SodaDead(dead_owner) =
            classify_pinned_unix_lock_owner(&pinned, &metadata, &file_id)
        else {
            return Ok(None);
        };
        match rustix::fs::unlinkat(&pinned.parent_fd, &pinned.leaf_name, AtFlags::empty()) {
            Ok(()) => {}
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(errno) => return Err(io::Error::from(errno)),
        }
        if read_pinned_unix_owner_record(&pinned.parent_fd, &pinned.leaf_name)
            .is_some_and(|current| current.token == dead_owner.token)
        {
            let owner_name = owner_leaf_name(&pinned.leaf_name);
            match rustix::fs::unlinkat(&pinned.parent_fd, &owner_name, AtFlags::empty()) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                Err(errno) => return Err(io::Error::from(errno)),
            }
        }
        Ok(Some(dead_owner))
    }
}

/// Reclaims only an expired empty reference lock pinned without an open owner.
#[cfg(windows)]
pub fn reclaim_stale_reference_lock(
    anchor_dir: &Path,
    relative_lock: &Path,
    expected: &LockFileIdentity,
    expected_modified: SystemTime,
    stale_after: Duration,
) -> io::Result<bool> {
    let stale = Some((expected_modified, stale_after));
    Ok(reclaim_reference_lock_windows(anchor_dir, relative_lock, expected, stale)?.is_some())
}

#[cfg(not(windows))]
pub fn reclaim_stale_reference_lock(
    _: &Path,
    _: &Path,
    _: &LockFileIdentity,
    _: SystemTime,
    _: Duration,
) -> io::Result<bool> {
    let msg = "cannot verify that an anonymous reference lock has no open owner on this platform";
    Err(io::Error::new(io::ErrorKind::Unsupported, msg))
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

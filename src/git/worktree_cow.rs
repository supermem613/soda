//! Copy-on-write worktree materialization for sidequests on Windows ReFS volumes.
//!
//! When a new sidequest worktree and an existing donor worktree live on the same
//! ReFS volume (for example a Windows Dev Drive), regular files whose contents
//! match a clean donor file are block-cloned via `soda_windows::cow` instead of
//! being inflated from Git objects. Any ineligible, dirty, racy-mismatch, or
//! failed file falls back cleanly to standard libgit2 index checkout.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use git2::build::CheckoutBuilder;
use git2::{
    AttrCheckFlags, AttrValue, IndexEntry, IndexEntryExtendedFlag, IndexEntryFlag, IndexTime, Oid,
    Repository, Status, Tree, TreeWalkMode, TreeWalkResult,
};
use serde::{Deserialize, Serialize};

pub const COW_REASON_REFS_BLOCK_CLONE: &str = "refs-block-clone";
pub const COW_REASON_UNSUPPORTED_PLATFORM: &str = "unsupported-platform";
pub const COW_REASON_UNSUPPORTED_FILESYSTEM: &str = "unsupported-filesystem";
pub const COW_REASON_CROSS_VOLUME: &str = "cross-volume";
pub const COW_REASON_NO_MATCHING_DONOR: &str = "no-matching-donor";
pub const COW_REASON_NO_ELIGIBLE_FILES: &str = "no-eligible-files";
pub const COW_REASON_PROBE_FAILED: &str = "probe-failed";

const REGULAR_FILE_MODE: u32 = 0o100_644;
const EXECUTABLE_FILE_MODE: u32 = 0o100_755;

/// Structured report describing whether copy-on-write was active while
/// materializing a sidequest worktree and how files were materialized.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeCowReport {
    pub active: bool,
    pub reason: String,
    pub cloned_files: usize,
    pub resident_files: usize,
    pub empty_files: usize,
    pub fallback_files: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub donor_path: Option<String>,
}

impl WorktreeCowReport {
    pub fn inactive(reason: &str, fallback_files: usize) -> Self {
        Self {
            active: false,
            reason: reason.to_owned(),
            cloned_files: 0,
            resident_files: 0,
            empty_files: 0,
            fallback_files,
            donor_path: None,
        }
    }
}

/// Platform volume metadata needed to decide whether two paths share a CoW volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CowVolumeInfo {
    pub volume_serial: u32,
    pub supports_block_cloning: bool,
}

/// Git-compatible timestamps and byte size read from an open file handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CowFileStat {
    pub file_size: u64,
    pub ctime_seconds: i32,
    pub ctime_nanoseconds: u32,
    pub mtime_seconds: i32,
    pub mtime_nanoseconds: u32,
}

/// Per-file outcome returned by the platform CoW backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CowCloneOutcome {
    BlockCloned,
    ResidentCopied,
    EmptyCreated,
}

/// Abstraction over platform-specific CoW file operations so materialization logic
/// can be verified on non-ReFS hosts with an in-memory/filesystem fake backend.
pub trait CowBackend {
    type DirHandle;
    type FileHandle;

    fn is_supported_platform(&self) -> bool;
    fn probe_volume(&self, path: &Path) -> io::Result<CowVolumeInfo>;
    fn open_directory_locked(&self, path: &Path) -> io::Result<Self::DirHandle>;
    fn open_relative_regular_file_locked(
        &self,
        root: &Self::DirHandle,
        relative_path: &Path,
    ) -> io::Result<Self::FileHandle>;
    fn stat_open_file(&self, file: &Self::FileHandle) -> io::Result<CowFileStat>;
    fn open_file_matches_bytes(&self, file: &Self::FileHandle, expected: &[u8])
        -> io::Result<bool>;
    fn clone_open_file(
        &self,
        source: &Self::FileHandle,
        destination: &Path,
    ) -> io::Result<(CowCloneOutcome, CowFileStat)>;
}

/// Native backend backed by `soda_windows::cow` on Windows and an explicit
/// unsupported stub on non-Windows platforms.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeCowBackend;

#[cfg(windows)]
impl CowBackend for NativeCowBackend {
    type DirHandle = fs::File;
    type FileHandle = fs::File;

    fn is_supported_platform(&self) -> bool {
        true
    }

    fn probe_volume(&self, path: &Path) -> io::Result<CowVolumeInfo> {
        let info = soda_windows::cow::probe_volume(path)?;
        Ok(CowVolumeInfo {
            volume_serial: info.volume_serial,
            supports_block_cloning: info.supports_block_cloning,
        })
    }

    fn open_directory_locked(&self, path: &Path) -> io::Result<Self::DirHandle> {
        soda_windows::cow::open_directory_locked(path)
    }

    fn open_relative_regular_file_locked(
        &self,
        root: &Self::DirHandle,
        relative_path: &Path,
    ) -> io::Result<Self::FileHandle> {
        soda_windows::cow::open_relative_regular_file_locked(root, relative_path)
    }

    fn stat_open_file(&self, file: &Self::FileHandle) -> io::Result<CowFileStat> {
        let stat = soda_windows::cow::open_file_stat(file)?;
        Ok(CowFileStat {
            file_size: stat.file_size,
            ctime_seconds: stat.ctime_seconds,
            ctime_nanoseconds: stat.ctime_nanoseconds,
            mtime_seconds: stat.mtime_seconds,
            mtime_nanoseconds: stat.mtime_nanoseconds,
        })
    }

    fn open_file_matches_bytes(
        &self,
        file: &Self::FileHandle,
        expected: &[u8],
    ) -> io::Result<bool> {
        soda_windows::cow::open_file_matches_bytes(file, expected)
    }

    fn clone_open_file(
        &self,
        source: &Self::FileHandle,
        destination: &Path,
    ) -> io::Result<(CowCloneOutcome, CowFileStat)> {
        let (outcome, stat) = soda_windows::cow::clone_open_file(source, destination)?;
        let mapped_outcome = match outcome {
            soda_windows::cow::CloneOutcome::BlockCloned { .. } => CowCloneOutcome::BlockCloned,
            soda_windows::cow::CloneOutcome::CopiedResident { .. } => {
                CowCloneOutcome::ResidentCopied
            }
            soda_windows::cow::CloneOutcome::Empty => CowCloneOutcome::EmptyCreated,
        };
        Ok((
            mapped_outcome,
            CowFileStat {
                file_size: stat.file_size,
                ctime_seconds: stat.ctime_seconds,
                ctime_nanoseconds: stat.ctime_nanoseconds,
                mtime_seconds: stat.mtime_seconds,
                mtime_nanoseconds: stat.mtime_nanoseconds,
            },
        ))
    }
}

#[cfg(not(windows))]
impl CowBackend for NativeCowBackend {
    type DirHandle = ();
    type FileHandle = ();

    fn is_supported_platform(&self) -> bool {
        false
    }

    fn probe_volume(&self, _path: &Path) -> io::Result<CowVolumeInfo> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows ReFS block cloning is unavailable on this platform",
        ))
    }

    fn open_directory_locked(&self, _path: &Path) -> io::Result<Self::DirHandle> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows ReFS block cloning is unavailable on this platform",
        ))
    }

    fn open_relative_regular_file_locked(
        &self,
        _root: &Self::DirHandle,
        _relative_path: &Path,
    ) -> io::Result<Self::FileHandle> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows ReFS block cloning is unavailable on this platform",
        ))
    }

    fn stat_open_file(&self, _file: &Self::FileHandle) -> io::Result<CowFileStat> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows ReFS block cloning is unavailable on this platform",
        ))
    }

    fn open_file_matches_bytes(
        &self,
        _file: &Self::FileHandle,
        _expected: &[u8],
    ) -> io::Result<bool> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows ReFS block cloning is unavailable on this platform",
        ))
    }

    fn clone_open_file(
        &self,
        _source: &Self::FileHandle,
        _destination: &Path,
    ) -> io::Result<(CowCloneOutcome, CowFileStat)> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows ReFS block cloning is unavailable on this platform",
        ))
    }
}

/// Errors returned while materializing a detached worktree with CoW.
#[derive(Debug)]
pub enum WorktreeCowError {
    Git(git2::Error),
    Io(String),
}

impl std::fmt::Display for WorktreeCowError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Git(error) => write!(formatter, "{error}"),
            Self::Io(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for WorktreeCowError {}

impl From<git2::Error> for WorktreeCowError {
    fn from(error: git2::Error) -> Self {
        Self::Git(error)
    }
}

/// Materializes `target` into a newly registered detached worktree at `worktree_path`.
///
/// The caller must create the linked worktree with `WorktreeAddOptions::checkout_none(true)`
/// so libgit2 does not redundantly inflate tracked files before CoW runs.
/// When `sparse_paths` is `Some(paths)`, only files inside the cone are materialized and
/// unselected index entries receive `SKIP_WORKTREE`.
pub fn materialize_worktree_with_backend<B, F>(
    source_repo: &Repository,
    linked_repo: &Repository,
    worktree_path: &Path,
    target: Oid,
    sparse_paths: Option<&[&str]>,
    expected_worktree_bytes: F,
    backend: &B,
) -> Result<WorktreeCowReport, WorktreeCowError>
where
    B: CowBackend,
    F: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
{
    let commit = linked_repo.find_commit(target)?;
    let target_tree = commit.tree()?;

    let mut index = linked_repo.index()?;
    index.read_tree(&target_tree)?;
    let mut all_entries: Vec<IndexEntry> = index.iter().collect();

    let selected_indices: Vec<usize> = all_entries
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            let selected = match sparse_paths {
                Some(paths) => sparse_entry_selected(&entry.path, paths),
                None => true,
            };
            selected.then_some(idx)
        })
        .collect();

    stage_index_entries(&mut index, &mut all_entries, sparse_paths)?;
    let has_target_gitattributes = all_entries
        .iter()
        .any(|entry| is_gitattributes_path(&entry.path));
    if selected_indices.is_empty() || (backend.is_supported_platform() && has_target_gitattributes)
    {
        index.write()?;
    }

    let report = if !backend.is_supported_platform() {
        checkout_selected_entries(linked_repo, &mut index, &all_entries, &selected_indices)?;
        WorktreeCowReport::inactive(COW_REASON_UNSUPPORTED_PLATFORM, selected_indices.len())
    } else if selected_indices.is_empty() {
        WorktreeCowReport::inactive(COW_REASON_NO_ELIGIBLE_FILES, 0)
    } else {
        match select_donor(
            source_repo,
            worktree_path,
            &target_tree,
            &all_entries,
            &selected_indices,
            backend,
        ) {
            DonorSelection::Ready(donor) => materialize_from_donor(
                linked_repo,
                worktree_path,
                &mut index,
                &mut all_entries,
                &selected_indices,
                sparse_paths,
                donor,
                expected_worktree_bytes,
                backend,
            )?,
            DonorSelection::Unavailable(reason) => {
                checkout_selected_entries(
                    linked_repo,
                    &mut index,
                    &all_entries,
                    &selected_indices,
                )?;
                WorktreeCowReport::inactive(reason, selected_indices.len())
            }
        }
    };

    if let Some(paths) = sparse_paths {
        write_sparse_checkout_metadata(linked_repo, paths)?;
    }

    linked_repo.set_head_detached(target)?;
    Ok(report)
}

enum DonorSelection<D> {
    Ready(SelectedDonor<D>),
    Unavailable(&'static str),
}

struct SelectedDonor<D> {
    path: PathBuf,
    repo: Repository,
    head_tree_id: Oid,
    root_handle: D,
    index_entries: HashMap<Vec<u8>, IndexEntry>,
    index_mtime: Option<(i32, u32)>,
}

fn select_donor<B: CowBackend>(
    source_repo: &Repository,
    worktree_path: &Path,
    target_tree: &Tree<'_>,
    all_entries: &[IndexEntry],
    selected_indices: &[usize],
    backend: &B,
) -> DonorSelection<B::DirHandle> {
    let dest_volume = match backend.probe_volume(worktree_path) {
        Ok(volume) => volume,
        Err(_) => return DonorSelection::Unavailable(COW_REASON_PROBE_FAILED),
    };

    let candidates = collect_candidate_donors(source_repo, worktree_path);
    if !dest_volume.supports_block_cloning {
        // Distinguish a Dev Drive donor paired with an NTFS destination from an
        // NTFS-only setup so users immediately see why CoW did not activate.
        let any_refs_donor = candidates.iter().any(|candidate| {
            backend.probe_volume(candidate).is_ok_and(|volume| {
                volume.supports_block_cloning && volume.volume_serial != dest_volume.volume_serial
            })
        });
        return DonorSelection::Unavailable(if any_refs_donor {
            COW_REASON_CROSS_VOLUME
        } else {
            COW_REASON_UNSUPPORTED_FILESYSTEM
        });
    }

    let same_volume: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|candidate| {
            backend.probe_volume(candidate).is_ok_and(|volume| {
                volume.supports_block_cloning && volume.volume_serial == dest_volume.volume_serial
            })
        })
        .collect();
    if same_volume.is_empty() {
        return DonorSelection::Unavailable(COW_REASON_CROSS_VOLUME);
    }

    let target_attrs = collect_tree_gitattributes(target_tree);
    let selected_dirs = collect_selected_directories(all_entries, selected_indices);

    for donor_path in same_volume {
        if let Some(donor) =
            try_open_compatible_donor(&donor_path, &target_attrs, &selected_dirs, backend)
        {
            return DonorSelection::Ready(donor);
        }
    }

    DonorSelection::Unavailable(COW_REASON_NO_MATCHING_DONOR)
}

fn try_open_compatible_donor<B: CowBackend>(
    donor_path: &Path,
    target_attrs: &BTreeMap<Vec<u8>, Oid>,
    selected_dirs: &BTreeSet<PathBuf>,
    backend: &B,
) -> Option<SelectedDonor<B::DirHandle>> {
    let donor_repo = git2::Repository::open(donor_path).ok()?;
    // Per-worktree config can override core.autocrlf or core.eol independently
    // of the shared repository config, which would make donor bytes unsafe to clone.
    if donor_repo.path().join("config.worktree").exists() {
        return None;
    }

    let donor_head_tree = donor_repo.head().ok()?.peel_to_tree().ok()?;
    let donor_attrs = collect_tree_gitattributes(&donor_head_tree);
    if donor_attrs != *target_attrs {
        return None;
    }

    let donor_index = donor_repo.index().ok()?;
    let mut index_entries = HashMap::with_capacity(donor_index.len());
    for entry in donor_index.iter() {
        if stage_from_flags(entry.flags) != 0 {
            continue;
        }
        if is_gitattributes_path(&entry.path) && donor_attrs.get(&entry.path) != Some(&entry.id) {
            return None;
        }
        index_entries.insert(entry.path.clone(), entry);
    }

    if !donor_gitattributes_clean(&donor_repo, donor_path, &donor_attrs, selected_dirs) {
        return None;
    }

    let root_handle = backend.open_directory_locked(donor_path).ok()?;
    let index_mtime = file_mtime_unix(&donor_repo.path().join("index"));
    let head_tree_id = donor_head_tree.id();
    drop(donor_head_tree);
    drop(donor_index);

    Some(SelectedDonor {
        path: donor_path.to_path_buf(),
        repo: donor_repo,
        head_tree_id,
        root_handle,
        index_entries,
        index_mtime,
    })
}

#[allow(clippy::too_many_arguments)]
fn materialize_from_donor<B, F>(
    linked_repo: &Repository,
    worktree_path: &Path,
    index: &mut git2::Index,
    all_entries: &mut [IndexEntry],
    selected_indices: &[usize],
    sparse_paths: Option<&[&str]>,
    donor: SelectedDonor<B::DirHandle>,
    expected_worktree_bytes: F,
    backend: &B,
) -> Result<WorktreeCowReport, WorktreeCowError>
where
    B: CowBackend,
    F: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
{
    let donor_head_tree = donor.repo.find_tree(donor.head_tree_id)?;
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    let mut fallback_indices: Vec<usize> = Vec::new();
    let mut cloned_files = 0usize;
    let mut resident_files = 0usize;
    let mut empty_files = 0usize;

    for &entry_idx in selected_indices {
        let entry = &mut all_entries[entry_idx];
        match try_clone_single_entry(
            &donor,
            &donor_head_tree,
            worktree_path,
            entry,
            &mut created_dirs,
            &expected_worktree_bytes,
            backend,
        ) {
            Some((outcome, dest_stat)) => {
                entry.ctime = IndexTime::new(dest_stat.ctime_seconds, dest_stat.ctime_nanoseconds);
                entry.mtime = IndexTime::new(dest_stat.mtime_seconds, dest_stat.mtime_nanoseconds);
                entry.file_size = dest_stat.file_size as u32;
                match outcome {
                    CowCloneOutcome::BlockCloned => cloned_files += 1,
                    CowCloneOutcome::ResidentCopied => resident_files += 1,
                    CowCloneOutcome::EmptyCreated => empty_files += 1,
                }
            }
            None => fallback_indices.push(entry_idx),
        }
    }

    stage_index_entries(index, all_entries, sparse_paths)?;
    if fallback_indices.is_empty() {
        index.write()?;
    } else {
        checkout_selected_entries(linked_repo, index, all_entries, &fallback_indices)?;
    }

    let active = cloned_files + resident_files + empty_files > 0;
    Ok(WorktreeCowReport {
        active,
        reason: if active {
            COW_REASON_REFS_BLOCK_CLONE.to_owned()
        } else {
            COW_REASON_NO_ELIGIBLE_FILES.to_owned()
        },
        cloned_files,
        resident_files,
        empty_files,
        fallback_files: fallback_indices.len(),
        donor_path: active.then(|| donor.path.to_string_lossy().into_owned()),
    })
}

fn try_clone_single_entry<B, F>(
    donor: &SelectedDonor<B::DirHandle>,
    donor_head_tree: &Tree<'_>,
    worktree_path: &Path,
    entry: &IndexEntry,
    created_dirs: &mut HashSet<PathBuf>,
    expected_worktree_bytes: &F,
    backend: &B,
) -> Option<(CowCloneOutcome, CowFileStat)>
where
    B: CowBackend,
    F: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
{
    if entry.mode != REGULAR_FILE_MODE && entry.mode != EXECUTABLE_FILE_MODE {
        return None;
    }
    let rel_str = std::str::from_utf8(&entry.path).ok()?;
    let rel_path = safe_relative_path(rel_str)?;

    let donor_tree_entry = donor_head_tree.get_path(&rel_path).ok()?;
    if donor_tree_entry.id() != entry.id || donor_tree_entry.filemode() as u32 != entry.mode {
        return None;
    }

    let donor_index_entry = donor.index_entries.get(&entry.path)?;
    if donor_index_entry.id != entry.id
        || (donor_index_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits()) != 0
    {
        return None;
    }

    if has_disqualifying_attribute(&donor.repo, &rel_path) {
        return None;
    }

    let donor_file = backend
        .open_relative_regular_file_locked(&donor.root_handle, &rel_path)
        .ok()?;
    let donor_stat = backend.stat_open_file(&donor_file).ok()?;

    if !donor_file_is_clean(
        &donor_file,
        donor_stat,
        donor_index_entry,
        donor.index_mtime,
        entry.id,
        &rel_path,
        expected_worktree_bytes,
        backend,
    ) {
        return None;
    }

    let destination = worktree_path.join(&rel_path);
    if let Some(parent) = destination.parent() {
        if created_dirs.insert(parent.to_path_buf()) {
            fs::create_dir_all(parent).ok()?;
        }
    }

    backend.clone_open_file(&donor_file, &destination).ok()
}

#[allow(clippy::too_many_arguments)]
fn donor_file_is_clean<B, F>(
    donor_file: &B::FileHandle,
    donor_stat: CowFileStat,
    donor_index_entry: &IndexEntry,
    donor_index_mtime: Option<(i32, u32)>,
    blob_oid: Oid,
    rel_path: &Path,
    expected_worktree_bytes: &F,
    backend: &B,
) -> bool
where
    B: CowBackend,
    F: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
{
    let size_matches = (donor_stat.file_size as u32) == donor_index_entry.file_size;
    let mtime_sec_matches = donor_stat.mtime_seconds == donor_index_entry.mtime.seconds();
    if !size_matches || !mtime_sec_matches {
        return false;
    }

    let mtime_nsec_matches = donor_stat.mtime_nanoseconds == donor_index_entry.mtime.nanoseconds();
    let strictly_older_than_index = donor_index_mtime.is_some_and(|(idx_sec, idx_nsec)| {
        (donor_stat.mtime_seconds, donor_stat.mtime_nanoseconds) < (idx_sec, idx_nsec)
    });
    if mtime_nsec_matches && strictly_older_than_index && donor_stat.file_size < u64::from(u32::MAX)
    {
        return true;
    }

    // Racy-clean or sub-second truncated index entry: verify exact working-tree
    // bytes while holding the donor's non-write-shared handle.
    let Ok(expected) = expected_worktree_bytes(blob_oid, rel_path) else {
        return false;
    };
    if expected.len() as u64 != donor_stat.file_size {
        return false;
    }
    backend
        .open_file_matches_bytes(donor_file, &expected)
        .unwrap_or(false)
}

fn collect_candidate_donors(source_repo: &Repository, worktree_path: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    let dest_key = canonical_or_normalized(worktree_path);

    let mut push_candidate = |candidate: PathBuf| {
        if !candidate.is_dir() {
            return;
        }
        let key = canonical_or_normalized(&candidate);
        if key == dest_key || !seen.insert(key) {
            return;
        }
        candidates.push(candidate);
    };

    if let Some(workdir) = source_repo.workdir() {
        push_candidate(workdir.to_path_buf());
    }

    if source_repo.is_worktree() {
        if let Some(main_root) = source_repo.commondir().parent() {
            if !main_root.as_os_str().is_empty() {
                push_candidate(main_root.to_path_buf());
            }
        }
    }

    if let Ok(worktrees) = source_repo.worktrees() {
        let mut names: Vec<String> = worktrees
            .iter()
            .flatten()
            .flatten()
            .map(str::to_owned)
            .collect();
        names.sort();
        for name in names {
            if let Ok(worktree) = source_repo.find_worktree(&name) {
                push_candidate(worktree.path().to_path_buf());
            }
        }
    }

    candidates
}

fn collect_tree_gitattributes(tree: &Tree<'_>) -> BTreeMap<Vec<u8>, Oid> {
    let mut attributes = BTreeMap::new();
    let _ = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        if entry.name_bytes() == b".gitattributes" {
            let mut full_path = root.as_bytes().to_vec();
            full_path.extend_from_slice(entry.name_bytes());
            attributes.insert(full_path, entry.id());
        }
        TreeWalkResult::Ok
    });
    attributes
}

fn collect_selected_directories(
    all_entries: &[IndexEntry],
    selected_indices: &[usize],
) -> BTreeSet<PathBuf> {
    let mut dirs = BTreeSet::new();
    dirs.insert(PathBuf::new());
    for &idx in selected_indices {
        if let Ok(path_str) = std::str::from_utf8(&all_entries[idx].path) {
            let mut cursor = Path::new(path_str).parent();
            while let Some(dir) = cursor {
                if !dirs.insert(dir.to_path_buf()) {
                    break;
                }
                cursor = dir.parent();
            }
        }
    }
    dirs
}

fn donor_gitattributes_clean(
    donor_repo: &Repository,
    donor_path: &Path,
    donor_attrs: &BTreeMap<Vec<u8>, Oid>,
    selected_dirs: &BTreeSet<PathBuf>,
) -> bool {
    for attr_bytes in donor_attrs.keys() {
        let Ok(attr_str) = std::str::from_utf8(attr_bytes) else {
            return false;
        };
        match donor_repo.status_file(Path::new(attr_str)) {
            Ok(status) if status == Status::CURRENT => {}
            _ => return false,
        }
    }

    for dir in selected_dirs {
        let disk_path = if dir.as_os_str().is_empty() {
            donor_path.join(".gitattributes")
        } else {
            donor_path.join(dir).join(".gitattributes")
        };
        if fs::symlink_metadata(&disk_path).is_ok() {
            let rel_attr = if dir.as_os_str().is_empty() {
                ".gitattributes".to_owned()
            } else {
                format!(
                    "{}/.gitattributes",
                    dir.to_string_lossy().replace('\\', "/")
                )
            };
            if !donor_attrs.contains_key(rel_attr.as_bytes()) {
                return false;
            }
        }
    }

    true
}

fn has_disqualifying_attribute(repo: &Repository, rel_path: &Path) -> bool {
    let flags = AttrCheckFlags::INDEX_ONLY;
    for attr in ["filter", "ident", "working-tree-encoding", "text", "eol"] {
        match repo.get_attr_bytes(rel_path, attr, flags) {
            Ok(raw) => match AttrValue::from_bytes(raw) {
                AttrValue::Unspecified | AttrValue::False => {}
                AttrValue::True | AttrValue::String(_) | AttrValue::Bytes(_) => return true,
            },
            Err(_) => return true,
        }
    }
    false
}

fn stage_index_entries(
    index: &mut git2::Index,
    all_entries: &mut [IndexEntry],
    sparse_paths: Option<&[&str]>,
) -> Result<(), git2::Error> {
    for entry in all_entries {
        if let Some(paths) = sparse_paths {
            if sparse_entry_selected(&entry.path, paths) {
                entry.flags_extended &= !IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
                entry.flags &= !IndexEntryFlag::EXTENDED.bits();
            } else {
                entry.flags |= IndexEntryFlag::EXTENDED.bits();
                entry.flags_extended |= IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
            }
        }
        index.add(entry)?;
    }
    Ok(())
}

fn checkout_selected_entries(
    linked_repo: &Repository,
    index: &mut git2::Index,
    all_entries: &[IndexEntry],
    indices: &[usize],
) -> Result<(), git2::Error> {
    if indices.is_empty() {
        return Ok(());
    }
    let mut checkout = CheckoutBuilder::new();
    checkout
        .force()
        .disable_pathspec_match(true)
        .update_index(true);
    for &idx in indices {
        checkout.path(&all_entries[idx].path);
    }
    linked_repo.checkout_index(Some(index), Some(&mut checkout))?;
    index.write()
}

fn write_sparse_checkout_metadata(
    linked_repo: &Repository,
    paths: &[&str],
) -> Result<(), WorktreeCowError> {
    let config_path = linked_repo.commondir().join("config");
    let mut config = git2::Config::open(&config_path)?;
    config.set_str("core.sparseCheckout", "true")?;
    config.set_str("core.sparseCheckoutCone", "true")?;

    let info_path = linked_repo.path().join("info");
    fs::create_dir_all(&info_path).map_err(|error| {
        WorktreeCowError::Io(format!(
            "could not create sparse-checkout directory {}: {error}",
            info_path.display()
        ))
    })?;
    let sparse_file = info_path.join("sparse-checkout");
    fs::write(&sparse_file, sparse_checkout_patterns(paths)).map_err(|error| {
        WorktreeCowError::Io(format!(
            "could not write sparse-checkout file {}: {error}",
            sparse_file.display()
        ))
    })?;
    Ok(())
}

fn sparse_checkout_patterns(paths: &[&str]) -> String {
    let mut patterns = String::from("/*\n!/*/\n");
    let mut directories = BTreeSet::new();
    for path in paths {
        directories.insert(*path);
        let mut ancestor = *path;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            directories.insert(parent);
            ancestor = parent;
        }
    }
    for directory in directories {
        if paths.iter().any(|path| {
            directory
                .strip_prefix(path)
                .is_some_and(|suffix| suffix.starts_with('/'))
        }) {
            continue;
        }
        patterns.push('/');
        patterns.push_str(directory);
        patterns.push_str("/\n");
        if !paths.contains(&directory) {
            patterns.push_str("!/");
            patterns.push_str(directory);
            patterns.push_str("/*/\n");
        }
    }
    patterns
}

fn sparse_entry_selected(path: &[u8], selected: &[&str]) -> bool {
    let Some(separator) = path.iter().rposition(|byte| *byte == b'/') else {
        return true;
    };
    let parent = &path[..separator];
    selected.iter().any(|directory| {
        let directory = directory.as_bytes();
        parent == directory
            || parent
                .strip_prefix(directory)
                .is_some_and(|suffix| suffix.starts_with(b"/"))
            || directory
                .strip_prefix(parent)
                .is_some_and(|suffix| suffix.starts_with(b"/"))
    })
}

fn safe_relative_path(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let mut clean = PathBuf::new();
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains('\\') {
            return None;
        }
        clean.push(segment);
    }
    if clean
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return None;
    }
    Some(clean)
}

fn is_gitattributes_path(path: &[u8]) -> bool {
    path == b".gitattributes" || path.ends_with(b"/.gitattributes")
}

fn stage_from_flags(flags: u16) -> u16 {
    (flags >> 12) & 0x3
}

fn file_mtime_unix(path: &Path) -> Option<(i32, u32)> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let duration = modified.duration_since(UNIX_EPOCH).ok()?;
    Some((duration.as_secs() as u32 as i32, duration.subsec_nanos()))
}

fn canonical_or_normalized(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU64, Ordering};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> TestResult<Self> {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("soda-cow-{label}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir)?;
            Ok(Self(dir))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct FakeRefsBackend {
        supported_platform: bool,
        volumes: HashMap<PathBuf, CowVolumeInfo>,
        cluster_size: u64,
        fail_clone_paths: HashSet<PathBuf>,
        cloned_destinations: RefCell<Vec<PathBuf>>,
    }

    impl FakeRefsBackend {
        fn new_refs(roots: &[(&Path, u32, bool)]) -> Self {
            let mut volumes = HashMap::new();
            for (root, serial, supports) in roots {
                volumes.insert(
                    canonical_or_normalized(root),
                    CowVolumeInfo {
                        volume_serial: *serial,
                        supports_block_cloning: *supports,
                    },
                );
            }
            Self {
                supported_platform: true,
                volumes,
                cluster_size: 4096,
                fail_clone_paths: HashSet::new(),
                cloned_destinations: RefCell::new(Vec::new()),
            }
        }

        fn volume_for(&self, path: &Path) -> io::Result<CowVolumeInfo> {
            let candidate = canonical_or_normalized(path);
            let mut best: Option<(usize, CowVolumeInfo)> = None;
            for (root, info) in &self.volumes {
                if candidate.starts_with(root) {
                    let depth = root.components().count();
                    if best.is_none_or(|(best_depth, _)| depth > best_depth) {
                        best = Some((depth, *info));
                    }
                }
            }
            best.map(|(_, info)| info)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unmapped fake volume"))
        }
    }

    impl CowBackend for FakeRefsBackend {
        type DirHandle = PathBuf;
        type FileHandle = PathBuf;

        fn is_supported_platform(&self) -> bool {
            self.supported_platform
        }

        fn probe_volume(&self, path: &Path) -> io::Result<CowVolumeInfo> {
            self.volume_for(path)
        }

        fn open_directory_locked(&self, path: &Path) -> io::Result<Self::DirHandle> {
            if !path.is_dir() {
                return Err(io::Error::new(io::ErrorKind::NotFound, "not a directory"));
            }
            Ok(path.to_path_buf())
        }

        fn open_relative_regular_file_locked(
            &self,
            root: &Self::DirHandle,
            relative_path: &Path,
        ) -> io::Result<Self::FileHandle> {
            let full = root.join(relative_path);
            let meta = fs::symlink_metadata(&full)?;
            if !meta.file_type().is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not regular file",
                ));
            }
            Ok(full)
        }

        fn stat_open_file(&self, file: &Self::FileHandle) -> io::Result<CowFileStat> {
            let meta = fs::metadata(file)?;
            let (mtime_seconds, mtime_nanoseconds) = file_mtime_unix(file).unwrap_or((0, 0));
            Ok(CowFileStat {
                file_size: meta.len(),
                ctime_seconds: mtime_seconds,
                ctime_nanoseconds: mtime_nanoseconds,
                mtime_seconds,
                mtime_nanoseconds,
            })
        }

        fn open_file_matches_bytes(
            &self,
            file: &Self::FileHandle,
            expected: &[u8],
        ) -> io::Result<bool> {
            use std::io::Read;
            let mut reader = fs::File::open(file)?;
            let mut buf = [0u8; 64 * 1024];
            let mut offset = 0usize;
            while offset < expected.len() {
                let want = (expected.len() - offset).min(buf.len());
                let read = reader.read(&mut buf[..want])?;
                if read == 0 {
                    return Ok(false);
                }
                if buf[..read] != expected[offset..offset + read] {
                    return Ok(false);
                }
                offset += read;
            }
            let mut extra = [0u8; 1];
            Ok(reader.read(&mut extra)? == 0)
        }

        fn clone_open_file(
            &self,
            source: &Self::FileHandle,
            destination: &Path,
        ) -> io::Result<(CowCloneOutcome, CowFileStat)> {
            if self
                .fail_clone_paths
                .iter()
                .any(|suffix| destination.ends_with(suffix))
            {
                return Err(io::Error::other("simulated clone failure"));
            }
            let bytes = fs::read(source)?;
            fs::write(destination, &bytes)?;
            self.cloned_destinations
                .borrow_mut()
                .push(destination.to_path_buf());
            let outcome = if bytes.is_empty() {
                CowCloneOutcome::EmptyCreated
            } else if (bytes.len() as u64) < self.cluster_size {
                CowCloneOutcome::ResidentCopied
            } else {
                CowCloneOutcome::BlockCloned
            };
            let stat = self.stat_open_file(&destination.to_path_buf())?;
            Ok((outcome, stat))
        }
    }

    fn init_repo_with_files(files: &[(&str, &[u8])]) -> TestResult<(TestDir, Repository, Oid)> {
        let dir = TestDir::new("repo")?;
        let repo = Repository::init(dir.path())?;
        repo.config()?.set_bool("core.autocrlf", false)?;
        for (rel, content) in files {
            let full = dir.path().join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&full, content)?;
        }
        let mut index = repo.index()?;
        index.add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree_id = index.write_tree()?;
        let tree = repo.find_tree(tree_id)?;
        let sig = git2::Signature::now("Marcus Markiewicz", "supermem613@example.com")?;
        let commit_id = repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])?;
        drop(tree);
        drop(index);
        Ok((dir, repo, commit_id))
    }

    fn register_empty_worktree(
        repo: &Repository,
        name: &str,
        dest: &Path,
    ) -> TestResult<Repository> {
        let mut opts = git2::WorktreeAddOptions::new();
        opts.checkout_none(true);
        let _wt = repo.worktree(name, dest, Some(&opts))?;
        Ok(Repository::open(dest)?)
    }

    fn blob_bytes(repo: &Repository, oid: Oid) -> Result<Vec<u8>, String> {
        repo.find_blob(oid)
            .map(|blob| blob.content().to_vec())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn clones_large_resident_and_empty_files_and_falls_back_on_dirty_donor_file() -> TestResult {
        let large = vec![b'A'; 8192];
        let small = b"hello refs\n".to_vec();
        let dirty = b"committed version\n".to_vec();
        let (root_dir, repo, commit_id) = init_repo_with_files(&[
            ("large.bin", &large),
            ("sub/small.txt", &small),
            ("empty.txt", b""),
            ("dirty.txt", &dirty),
        ])?;
        // Mutate dirty.txt in the donor worktree with the SAME length to exercise
        // racy-clean byte verification as well as dirty fallback.
        fs::write(root_dir.path().join("dirty.txt"), b"MUTATED!! version\n")?;

        let wt_parent = TestDir::new("wt-one")?;
        let wt_path = wt_parent.path().join("sq-one");
        let linked = register_empty_worktree(&repo, "sq-one", &wt_path)?;

        let backend = FakeRefsBackend::new_refs(&[
            (root_dir.path(), 0x1111, true),
            (wt_parent.path(), 0x1111, true),
        ]);

        let report = materialize_worktree_with_backend(
            &repo,
            &linked,
            &wt_path,
            commit_id,
            None,
            |oid, _| blob_bytes(&linked, oid),
            &backend,
        )?;

        assert!(report.active);
        assert_eq!(report.reason, COW_REASON_REFS_BLOCK_CLONE);
        assert_eq!(report.cloned_files, 1);
        assert_eq!(report.resident_files, 1);
        assert_eq!(report.empty_files, 1);
        assert_eq!(report.fallback_files, 1);
        assert!(report.donor_path.is_some());

        assert_eq!(fs::read(wt_path.join("large.bin"))?, large);
        assert_eq!(fs::read(wt_path.join("sub/small.txt"))?, small);
        assert_eq!(fs::read(wt_path.join("empty.txt"))?, b"");
        assert_eq!(
            fs::read(wt_path.join("dirty.txt"))?,
            dirty,
            "dirty donor file must fall back to committed Git blob"
        );
        assert!(linked.statuses(None)?.is_empty());
        Ok(())
    }

    #[test]
    fn reports_cross_volume_when_donor_is_refs_and_destination_is_ntfs() -> TestResult {
        let (root_dir, repo, commit_id) = init_repo_with_files(&[("a.txt", b"alpha\n")])?;
        let wt_parent = TestDir::new("wt-xvol")?;
        let wt_path = wt_parent.path().join("sq-xvol");
        let linked = register_empty_worktree(&repo, "sq-xvol", &wt_path)?;

        let backend = FakeRefsBackend::new_refs(&[
            (root_dir.path(), 0xAAAA, true),
            (wt_parent.path(), 0xBBBB, false),
        ]);

        let report = materialize_worktree_with_backend(
            &repo,
            &linked,
            &wt_path,
            commit_id,
            None,
            |oid, _| blob_bytes(&linked, oid),
            &backend,
        )?;

        assert!(!report.active);
        assert_eq!(report.reason, COW_REASON_CROSS_VOLUME);
        assert_eq!(report.fallback_files, 1);
        assert_eq!(fs::read(wt_path.join("a.txt"))?, b"alpha\n");
        Ok(())
    }

    #[test]
    fn reports_unsupported_filesystem_when_neither_volume_supports_refs() -> TestResult {
        let (root_dir, repo, commit_id) = init_repo_with_files(&[("a.txt", b"alpha\n")])?;
        let wt_parent = TestDir::new("wt-ntfs")?;
        let wt_path = wt_parent.path().join("sq-ntfs");
        let linked = register_empty_worktree(&repo, "sq-ntfs", &wt_path)?;

        let backend = FakeRefsBackend::new_refs(&[
            (root_dir.path(), 0x1111, false),
            (wt_parent.path(), 0x1111, false),
        ]);

        let report = materialize_worktree_with_backend(
            &repo,
            &linked,
            &wt_path,
            commit_id,
            None,
            |oid, _| blob_bytes(&linked, oid),
            &backend,
        )?;

        assert!(!report.active);
        assert_eq!(report.reason, COW_REASON_UNSUPPORTED_FILESYSTEM);
        assert_eq!(report.fallback_files, 1);
        Ok(())
    }

    #[test]
    fn skips_donor_with_worktree_local_config_or_dirty_gitattributes() -> TestResult {
        let (root_dir, repo, commit_id) = init_repo_with_files(&[("a.txt", b"alpha\n")])?;
        fs::write(root_dir.path().join(".gitattributes"), "* text=auto\n")?;

        let wt_parent = TestDir::new("wt-attr")?;
        let wt_path = wt_parent.path().join("sq-attr");
        let linked = register_empty_worktree(&repo, "sq-attr", &wt_path)?;

        let backend = FakeRefsBackend::new_refs(&[
            (root_dir.path(), 0x1111, true),
            (wt_parent.path(), 0x1111, true),
        ]);

        let report = materialize_worktree_with_backend(
            &repo,
            &linked,
            &wt_path,
            commit_id,
            None,
            |oid, _| blob_bytes(&linked, oid),
            &backend,
        )?;

        assert!(!report.active);
        assert_eq!(report.reason, COW_REASON_NO_MATCHING_DONOR);
        assert_eq!(report.fallback_files, 1);
        Ok(())
    }

    #[test]
    fn falls_back_only_for_failed_clone_and_preserves_other_cloned_files() -> TestResult {
        let large_a = vec![b'A'; 8192];
        let large_b = vec![b'B'; 8192];
        let (root_dir, repo, commit_id) =
            init_repo_with_files(&[("keep.bin", &large_a), ("fail.bin", &large_b)])?;
        let wt_parent = TestDir::new("wt-partial")?;
        let wt_path = wt_parent.path().join("sq-partial");
        let linked = register_empty_worktree(&repo, "sq-partial", &wt_path)?;

        let mut backend = FakeRefsBackend::new_refs(&[
            (root_dir.path(), 0x1111, true),
            (wt_parent.path(), 0x1111, true),
        ]);
        backend.fail_clone_paths.insert(PathBuf::from("fail.bin"));

        let report = materialize_worktree_with_backend(
            &repo,
            &linked,
            &wt_path,
            commit_id,
            None,
            |oid, _| blob_bytes(&linked, oid),
            &backend,
        )?;

        assert!(report.active);
        assert_eq!(report.cloned_files, 1);
        assert_eq!(report.fallback_files, 1);
        assert_eq!(fs::read(wt_path.join("keep.bin"))?, large_a);
        assert_eq!(fs::read(wt_path.join("fail.bin"))?, large_b);
        assert!(linked.statuses(None)?.is_empty());
        Ok(())
    }

    #[test]
    fn materializes_only_selected_cone_entries_for_sparse_sidequests() -> TestResult {
        let large = vec![b'X'; 8192];
        let (root_dir, repo, commit_id) = init_repo_with_files(&[
            ("root.txt", b"root\n"),
            ("pkg-a/big.bin", &large),
            ("pkg-b/ignored.bin", &large),
        ])?;
        let wt_parent = TestDir::new("wt-sparse")?;
        let wt_path = wt_parent.path().join("sq-sparse");
        let linked = register_empty_worktree(&repo, "sq-sparse", &wt_path)?;

        let backend = FakeRefsBackend::new_refs(&[
            (root_dir.path(), 0x1111, true),
            (wt_parent.path(), 0x1111, true),
        ]);

        let report = materialize_worktree_with_backend(
            &repo,
            &linked,
            &wt_path,
            commit_id,
            Some(&["pkg-a"]),
            |oid, _| blob_bytes(&linked, oid),
            &backend,
        )?;

        assert!(report.active);
        assert_eq!(report.cloned_files, 1);
        assert_eq!(report.resident_files, 1);
        assert_eq!(report.fallback_files, 0);
        assert_eq!(
            collect_worktree_files(&wt_path)?,
            vec!["pkg-a/big.bin".to_owned(), "root.txt".to_owned()]
        );
        let index = linked.index()?;
        let root_entry = index
            .get_path(Path::new("root.txt"), 0)
            .ok_or("root entry missing from index")?;
        assert_eq!(
            root_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
            0
        );
        let selected_entry = index
            .get_path(Path::new("pkg-a/big.bin"), 0)
            .ok_or("selected entry missing from index")?;
        assert_eq!(
            selected_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
            0
        );
        let skipped = index
            .get_path(Path::new("pkg-b/ignored.bin"), 0)
            .ok_or("sparse entry missing from index")?;
        assert_ne!(
            skipped.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
            0,
            "unselected sparse entry must carry SKIP_WORKTREE in index"
        );
        let sparse_patterns =
            fs::read_to_string(linked.path().join("info").join("sparse-checkout"))?;
        assert!(sparse_patterns.contains("/pkg-a/\n"));
        // libgit2's raw statuses() does not filter SKIP_WORKTREE entries; verify every
        // non-skipped entry is clean while skipped entries remain omitted from disk.
        let non_skipped_dirty: Vec<(String, Status)> = linked
            .statuses(None)?
            .iter()
            .filter_map(|entry| {
                let path = entry.path().ok()?.to_owned();
                let is_skipped = index
                    .get_path(Path::new(&path), 0)
                    .is_some_and(|idx_entry| {
                        idx_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
                    });
                (!is_skipped).then_some((path, entry.status()))
            })
            .collect();
        assert_eq!(
            non_skipped_dirty,
            Vec::new(),
            "materialized sparse entries must be clean"
        );
        Ok(())
    }

    #[test]
    fn skips_cow_clone_when_gitattributes_requires_eol_conversion() -> TestResult {
        let root_dir = TestDir::new("eol-disqualify")?;
        let mut options = git2::RepositoryInitOptions::new();
        options.initial_head("main");
        let repo = Repository::init_opts(root_dir.path(), &options)?;
        let mut config = repo.config()?;
        config.set_str("user.name", "Soda CoW Test")?;
        config.set_str("user.email", "soda-cow@example.invalid")?;
        config.set_bool("core.autocrlf", false)?;

        let file_path = root_dir.path().join("file.txt");
        fs::write(&file_path, b"base\0\n")?;
        fs::write(root_dir.path().join(".gitattributes"), b"* text eol=crlf\n")?;
        let older = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
        fs::OpenOptions::new()
            .write(true)
            .open(&file_path)?
            .set_modified(older)?;

        let mut index = repo.index()?;
        index.add_all(["*"], git2::IndexAddOption::DEFAULT, None)?;
        index.write()?;
        let tree_id = index.write_tree()?;
        let tree = repo.find_tree(tree_id)?;
        let sig = git2::Signature::now("Soda CoW Test", "soda-cow@example.invalid")?;
        let head_oid = repo.commit(Some("HEAD"), &sig, &sig, "base", &tree, &[])?;

        let wt_dir = TestDir::new("eol-disqualify-wt")?;
        let wt_path = wt_dir.path().join("child");
        let linked = register_empty_worktree(&repo, "eol-disqualify-wt", &wt_path)?;
        let backend = FakeRefsBackend::new_refs(&[(root_dir.path(), 7, true), (&wt_path, 7, true)]);

        let _report = materialize_worktree_with_backend(
            &repo,
            &linked,
            &wt_path,
            head_oid,
            None,
            |oid, _rel| blob_bytes(&repo, oid),
            &backend,
        )?;

        assert_eq!(
            fs::read(wt_path.join("file.txt"))?,
            b"base\0\r\n",
            "worktree_cow must not bypass .gitattributes text/eol conversion by cloning unconverted donor bytes"
        );
        Ok(())
    }

    fn collect_worktree_files(root: &Path) -> TestResult<Vec<String>> {
        let mut files = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.file_name().and_then(|name| name.to_str()) == Some(".git") {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let rel = path
                        .strip_prefix(root)?
                        .to_string_lossy()
                        .replace('\\', "/");
                    files.push(rel);
                }
            }
        }
        files.sort();
        Ok(files)
    }
}

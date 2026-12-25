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
use std::sync::atomic::{AtomicUsize, Ordering};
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
/// Minimum eligible files before spawning parallel CoW workers.
/// Measured on ReFS Dev Drive (`P:\`) and aligned with `parallel_checkout.rs` (<15ms sequential below 32 files).
const PARALLEL_COW_MIN_FILES: usize = 32;
/// Work-stealing chunk size per worker thread.
/// Measured on ReFS Dev Drive (`P:\`) with 301 files (7 MB, `* text=auto eol=lf`): ~986ms debug end-to-end.
const COW_WORKER_CHUNK_SIZE: usize = 16;
/// Maximum concurrent worker threads for ReFS block cloning and byte verification.
/// Matches `parallel_checkout.rs` 16-worker NVMe scaling ceiling.
const MAX_PARALLEL_COW_WORKERS: usize = 16;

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
    pub cluster_size_bytes: Option<u32>,
    #[serde(default)]
    pub cloned_bytes: u64,
    #[serde(default)]
    pub shared_bytes: u64,
    #[serde(default)]
    pub resident_bytes: u64,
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
            cluster_size_bytes: None,
            cloned_bytes: 0,
            shared_bytes: 0,
            resident_bytes: 0,
            donor_path: None,
        }
    }
}

/// Returns the full-cluster byte count eligible for extent sharing.
///
/// ReFS shares full clusters via `FSCTL_DUPLICATE_EXTENTS_TO_FILE` and keeps
/// any partial trailing cluster private to each file.
pub(crate) const fn shared_bytes_for_file(bytes: u64, cluster_size: u32) -> u64 {
    if cluster_size == 0 {
        return 0;
    }
    let cluster = cluster_size as u64;
    (bytes / cluster) * cluster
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
    BlockCloned { bytes: u64, cluster_size: u32 },
    ResidentCopied { bytes: u64 },
    EmptyCreated,
}

/// Abstraction over platform-specific CoW file operations so materialization logic
/// can be verified on non-ReFS hosts with an in-memory/filesystem fake backend.
pub trait CowBackend: Sync {
    type DirHandle: Sync;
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
            soda_windows::cow::CloneOutcome::BlockCloned {
                bytes,
                cluster_size,
            } => CowCloneOutcome::BlockCloned {
                bytes,
                cluster_size,
            },
            soda_windows::cow::CloneOutcome::CopiedResident { bytes } => {
                CowCloneOutcome::ResidentCopied { bytes }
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
pub fn materialize_worktree_with_backend<B, F, R>(
    source_repo: &Repository,
    linked_repo: &Repository,
    worktree_path: &Path,
    target: Oid,
    sparse_paths: Option<&[&str]>,
    create_expected_reader: F,
    backend: &B,
) -> Result<WorktreeCowReport, WorktreeCowError>
where
    B: CowBackend,
    F: Fn() -> Result<R, String> + Sync,
    R: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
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

    if sparse_paths.is_some() {
        stage_index_entries(&mut index, &mut all_entries, sparse_paths)?;
    }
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
                DonorMaterializeContext {
                    linked_repo,
                    worktree_path,
                    index: &mut index,
                    all_entries: &mut all_entries,
                    selected_indices: &selected_indices,
                    sparse_paths,
                },
                donor,
                &create_expected_reader,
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
    has_eol_conversion_config: bool,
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
    let has_eol_conversion_config = donor_has_eol_conversion_config(&donor_repo);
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
        has_eol_conversion_config,
    })
}

struct CowWorkItem {
    entry_idx: usize,
    rel_path: PathBuf,
    destination: PathBuf,
    blob_oid: Oid,
    donor_file_size: u32,
    donor_mtime_seconds: i32,
    donor_mtime_nanoseconds: u32,
    require_byte_verification: bool,
}

fn cow_worker_count(item_count: usize) -> usize {
    if item_count < PARALLEL_COW_MIN_FILES {
        return 1;
    }
    let available = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    let max_useful = item_count.div_ceil(COW_WORKER_CHUNK_SIZE).max(1);
    available.clamp(1, MAX_PARALLEL_COW_WORKERS).min(max_useful)
}

struct DonorMaterializeContext<'a> {
    linked_repo: &'a Repository,
    worktree_path: &'a Path,
    index: &'a mut git2::Index,
    all_entries: &'a mut [IndexEntry],
    selected_indices: &'a [usize],
    sparse_paths: Option<&'a [&'a str]>,
}

fn materialize_from_donor<B, F, R>(
    ctx: DonorMaterializeContext<'_>,
    donor: SelectedDonor<B::DirHandle>,
    create_expected_reader: &F,
    backend: &B,
) -> Result<WorktreeCowReport, WorktreeCowError>
where
    B: CowBackend,
    F: Fn() -> Result<R, String> + Sync,
    R: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
{
    let DonorMaterializeContext {
        linked_repo,
        worktree_path,
        index,
        all_entries,
        selected_indices,
        sparse_paths,
    } = ctx;
    let donor_head_tree = donor.repo.find_tree(donor.head_tree_id)?;
    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    let mut fallback_indices: Vec<usize> = Vec::new();
    let mut work_items: Vec<CowWorkItem> = Vec::with_capacity(selected_indices.len());

    for &entry_idx in selected_indices {
        let entry = &all_entries[entry_idx];
        match prepare_cow_work_item(
            &donor,
            &donor_head_tree,
            worktree_path,
            entry_idx,
            entry,
            &mut created_dirs,
        ) {
            Some(item) => work_items.push(item),
            None => fallback_indices.push(entry_idx),
        }
    }

    let resolved = execute_cow_work_items(
        &work_items,
        &donor.root_handle,
        donor.index_mtime,
        create_expected_reader,
        backend,
    );

    let mut cloned_files = 0usize;
    let mut resident_files = 0usize;
    let mut empty_files = 0usize;
    let mut cluster_size_bytes: Option<u32> = None;
    let mut cloned_bytes = 0u64;
    let mut shared_bytes = 0u64;
    let mut resident_bytes = 0u64;

    for (item, result) in work_items.iter().zip(resolved) {
        match result {
            Some((outcome, dest_stat)) => {
                let entry = &mut all_entries[item.entry_idx];
                entry.ctime = IndexTime::new(dest_stat.ctime_seconds, dest_stat.ctime_nanoseconds);
                entry.mtime = IndexTime::new(dest_stat.mtime_seconds, dest_stat.mtime_nanoseconds);
                entry.file_size = dest_stat.file_size as u32;
                match outcome {
                    CowCloneOutcome::BlockCloned {
                        bytes,
                        cluster_size,
                    } => {
                        cloned_files += 1;
                        if cluster_size > 0 {
                            cluster_size_bytes = Some(cluster_size);
                        }
                        cloned_bytes = cloned_bytes.saturating_add(bytes);
                        shared_bytes =
                            shared_bytes.saturating_add(shared_bytes_for_file(bytes, cluster_size));
                    }
                    CowCloneOutcome::ResidentCopied { bytes } => {
                        resident_files += 1;
                        resident_bytes = resident_bytes.saturating_add(bytes);
                    }
                    CowCloneOutcome::EmptyCreated => empty_files += 1,
                }
            }
            None => fallback_indices.push(item.entry_idx),
        }
    }
    fallback_indices.sort_unstable();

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
        cluster_size_bytes,
        cloned_bytes,
        shared_bytes,
        resident_bytes,
        donor_path: active.then(|| donor.path.to_string_lossy().into_owned()),
    })
}

fn prepare_cow_work_item<D>(
    donor: &SelectedDonor<D>,
    donor_head_tree: &Tree<'_>,
    worktree_path: &Path,
    entry_idx: usize,
    entry: &IndexEntry,
    created_dirs: &mut HashSet<PathBuf>,
) -> Option<CowWorkItem> {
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

    let require_byte_verification =
        donor.has_eol_conversion_config || has_content_conversion_attribute(&donor.repo, &rel_path);

    let destination = worktree_path.join(&rel_path);
    if let Some(parent) = destination.parent() {
        if created_dirs.insert(parent.to_path_buf()) {
            fs::create_dir_all(parent).ok()?;
        }
    }

    Some(CowWorkItem {
        entry_idx,
        rel_path,
        destination,
        blob_oid: entry.id,
        donor_file_size: donor_index_entry.file_size,
        donor_mtime_seconds: donor_index_entry.mtime.seconds(),
        donor_mtime_nanoseconds: donor_index_entry.mtime.nanoseconds(),
        require_byte_verification,
    })
}

fn execute_cow_work_items<B, F, R>(
    work_items: &[CowWorkItem],
    donor_root_handle: &B::DirHandle,
    donor_index_mtime: Option<(i32, u32)>,
    create_expected_reader: &F,
    backend: &B,
) -> Vec<Option<(CowCloneOutcome, CowFileStat)>>
where
    B: CowBackend,
    F: Fn() -> Result<R, String> + Sync,
    R: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
{
    let _sample = crate::perf::sample("file:copy-tree");
    let mut resolved = vec![None; work_items.len()];
    let worker_count = cow_worker_count(work_items.len());
    if worker_count <= 1 {
        let mut expected_reader: Option<Result<R, String>> = None;
        for (idx, item) in work_items.iter().enumerate() {
            resolved[idx] = clone_prepared_item(
                item,
                donor_root_handle,
                donor_index_mtime,
                &mut expected_reader,
                create_expected_reader,
                backend,
            );
        }
        return resolved;
    }

    let next_index = AtomicUsize::new(0);
    let worker_outputs = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            handles.push(scope.spawn(|| {
                let mut local_results: Vec<(usize, (CowCloneOutcome, CowFileStat))> = Vec::new();
                let mut expected_reader: Option<Result<R, String>> = None;
                loop {
                    let start = next_index.fetch_add(COW_WORKER_CHUNK_SIZE, Ordering::Relaxed);
                    if start >= work_items.len() {
                        break;
                    }
                    let end = (start + COW_WORKER_CHUNK_SIZE).min(work_items.len());
                    for (offset, item) in work_items[start..end].iter().enumerate() {
                        if let Some(outcome) = clone_prepared_item(
                            item,
                            donor_root_handle,
                            donor_index_mtime,
                            &mut expected_reader,
                            create_expected_reader,
                            backend,
                        ) {
                            local_results.push((start + offset, outcome));
                        }
                    }
                }
                local_results
            }));
        }

        let mut all_outputs = Vec::with_capacity(handles.len());
        for handle in handles {
            if let Ok(local_results) = handle.join() {
                all_outputs.push(local_results);
            }
        }
        all_outputs
    });

    for local_results in worker_outputs {
        for (idx, outcome) in local_results {
            resolved[idx] = Some(outcome);
        }
    }
    resolved
}

fn clone_prepared_item<B, F, R>(
    item: &CowWorkItem,
    donor_root_handle: &B::DirHandle,
    donor_index_mtime: Option<(i32, u32)>,
    expected_reader: &mut Option<Result<R, String>>,
    create_expected_reader: &F,
    backend: &B,
) -> Option<(CowCloneOutcome, CowFileStat)>
where
    B: CowBackend,
    F: Fn() -> Result<R, String>,
    R: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
{
    let donor_file = backend
        .open_relative_regular_file_locked(donor_root_handle, &item.rel_path)
        .ok()?;
    let donor_stat = backend.stat_open_file(&donor_file).ok()?;

    if !donor_file_is_clean(
        &donor_file,
        donor_stat,
        item,
        donor_index_mtime,
        expected_reader,
        create_expected_reader,
        backend,
    ) {
        return None;
    }

    backend.clone_open_file(&donor_file, &item.destination).ok()
}

fn donor_file_is_clean<B, F, R>(
    donor_file: &B::FileHandle,
    donor_stat: CowFileStat,
    item: &CowWorkItem,
    donor_index_mtime: Option<(i32, u32)>,
    expected_reader: &mut Option<Result<R, String>>,
    create_expected_reader: &F,
    backend: &B,
) -> bool
where
    B: CowBackend,
    F: Fn() -> Result<R, String>,
    R: Fn(Oid, &Path) -> Result<Vec<u8>, String>,
{
    // WHY: Operations like sd submit and git read-tree write zeroed stat fields into .git/index.
    // When stat metadata is unpopulated, skip stat comparison and verify locked bytes directly.
    let index_stat_unpopulated = item.donor_file_size == 0
        && item.donor_mtime_seconds == 0
        && item.donor_mtime_nanoseconds == 0;
    if !index_stat_unpopulated {
        let size_matches = (donor_stat.file_size as u32) == item.donor_file_size;
        let mtime_sec_matches = donor_stat.mtime_seconds == item.donor_mtime_seconds;
        if !size_matches || !mtime_sec_matches {
            return false;
        }

        let mtime_nsec_matches = donor_stat.mtime_nanoseconds == item.donor_mtime_nanoseconds;
        let strictly_older_than_index = donor_index_mtime.is_some_and(|(idx_sec, idx_nsec)| {
            (donor_stat.mtime_seconds, donor_stat.mtime_nanoseconds) < (idx_sec, idx_nsec)
        });
        // WHY: When EOL conversion rules apply (text, eol, or core.autocrlf), a donor file
        // committed without re-checkout can have a matching index stat while holding unconverted
        // line endings on disk. Always verify locked bytes against expected checkout output.
        if !item.require_byte_verification
            && mtime_nsec_matches
            && strictly_older_than_index
            && donor_stat.file_size < u64::from(u32::MAX)
        {
            return true;
        }
    }

    // Racy-clean or sub-second truncated index entry: verify exact working-tree
    // bytes while holding the donor's non-write-shared handle.
    let reader = expected_reader.get_or_insert_with(create_expected_reader);
    let Ok(read_expected) = reader.as_ref() else {
        return false;
    };
    let Ok(expected) = read_expected(item.blob_oid, &item.rel_path) else {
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

fn donor_has_eol_conversion_config(repo: &Repository) -> bool {
    let Ok(config) = repo.config() else {
        return true;
    };
    match config.get_string("core.autocrlf") {
        Ok(value) => !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "false" | "no" | "off" | "0" | ""
        ),
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(_) => true,
    }
}

fn has_disqualifying_attribute(repo: &Repository, rel_path: &Path) -> bool {
    // WHY: text, eol, ident, and working-tree-encoding are verified against expected checkout
    // bytes instead of disqualified, while custom filter drivers and legacy crlf fall back.
    let flags = AttrCheckFlags::INDEX_ONLY;
    for attr in ["filter", "crlf"] {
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

fn has_content_conversion_attribute(repo: &Repository, rel_path: &Path) -> bool {
    let flags = AttrCheckFlags::INDEX_ONLY;
    for attr in ["text", "eol", "working-tree-encoding", "ident"] {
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
    let _sample = crate::perf::sample("git:checkout");
    if indices.is_empty() {
        return Ok(());
    }
    let remaining_storage: Vec<usize>;
    let libgit2_indices = match crate::parallel_checkout::try_checkout_selected_index_entries(
        linked_repo,
        index,
        all_entries,
        indices,
    ) {
        Ok(Some(remaining)) if remaining.is_empty() => return Ok(()),
        Ok(Some(remaining)) => {
            remaining_storage = remaining;
            remaining_storage.as_slice()
        }
        Ok(None) => indices,
        Err(error) => {
            return Err(git2::Error::from_str(&format!("{error:?}")));
        }
    };
    let mut checkout = CheckoutBuilder::new();
    checkout
        .force()
        .disable_pathspec_match(true)
        .update_index(true);
    // WHY: Pushing every path in a full checkout forces libgit2 into O(N^2) pathspec matching.
    if libgit2_indices.len() < all_entries.len() {
        for &idx in libgit2_indices {
            checkout.path(&all_entries[idx].path);
        }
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
#[path = "worktree_cow_tests.rs"]
mod tests;

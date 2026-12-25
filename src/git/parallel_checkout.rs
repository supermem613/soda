#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
#[cfg(windows)]
use std::time::{SystemTime, UNIX_EPOCH};

use git2::build::CheckoutBuilder;
use git2::{IndexEntry, IndexTime, ObjectType, Oid, Repository, TreeWalkMode, TreeWalkResult};

use crate::checkout_form::{
    AutoCrlfPolicy, CheckoutEolAttr, CheckoutEolInputs, CheckoutTextAttr, CoreEolPolicy,
    WorktreeEolMode,
};
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ParallelCheckoutErrorDetails {
    pub(crate) code: String,
    pub(crate) message: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ParallelCheckoutError {
    Checkout(ParallelCheckoutErrorDetails),
    Config(ParallelCheckoutErrorDetails),
    Attributes(ParallelCheckoutErrorDetails),
}
use crate::transport_trace::{TransportTrace, TRACE_PROGRESS_INTERVAL};

const PROGRESS_DETAIL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(120);
// Measured on 4,000-file packed repo on Windows NTFS: parallel checkout beats libgit2 by 3.1x-3.3x
// (2.6s vs 8.5s), while tiny repos (<32 files) finish in <15ms on libgit2 without thread-spawn cost.
const PARALLEL_CHECKOUT_MIN_FILES: usize = 32;
// 32-file chunks keep atomic cursor contention below 0.1% while keeping adjacent pack-offset
// delta chains on the same worker thread.
const WORKER_CHUNK_SIZE: usize = 32;
// Per-worker delta-base cache: 64 entries / 16 MiB cap covers deep Git delta chains (default depth 50)
// while keeping total memory bounded to <=256 MiB at the 16-worker ceiling.
const DELTA_CACHE_MAX_ENTRIES: usize = 64;
const DELTA_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
const DELTA_CACHE_MAX_ENTRY_BYTES: usize = 2 * 1024 * 1024;
// Measured on Windows 16-core NVMe: NTFS CreateFile/Defender scales well up to 16 workers without
// oversubscribing the OS thread pool on high-core hosts.
const MAX_PARALLEL_CHECKOUT_WORKERS: usize = 16;

#[cfg(windows)]
// Switch to verbatim \\?\ paths before Windows MAX_PATH (260 UTF-16 code units, 248 for directories).
const WINDOWS_LONG_PATH_THRESHOLD: usize = 240;

#[derive(Clone, Debug)]
struct CheckoutWorkItem {
    rel_path: String,
    rel_bytes: Vec<u8>,
    oid: Oid,
    gix_oid: gix_hash::ObjectId,
    mode: u32,
    eol_mode: WorktreeEolMode,
    pack_sort_key: (usize, u64),
}

#[derive(Clone, Debug)]
struct CheckedOutStat {
    rel_bytes: Vec<u8>,
    oid: Oid,
    mode: u32,
    ctime: IndexTime,
    mtime: IndexTime,
    dev: u32,
    ino: u32,
    uid: u32,
    gid: u32,
    file_size: u32,
}

#[derive(Default)]
struct BoundedDeltaCache {
    entries: HashMap<(u32, u64), (gix_object::Kind, Vec<u8>)>,
    order: VecDeque<(u32, u64)>,
    total_bytes: usize,
}

impl gix_pack::cache::DecodeEntry for BoundedDeltaCache {
    fn put(
        &mut self,
        pack_id: u32,
        offset: u64,
        data: &[u8],
        kind: gix_object::Kind,
        _compressed_size: usize,
    ) {
        if data.len() > DELTA_CACHE_MAX_ENTRY_BYTES {
            return;
        }
        let key = (pack_id, offset);
        if self.entries.contains_key(&key) {
            return;
        }
        while self.entries.len() >= DELTA_CACHE_MAX_ENTRIES
            || self.total_bytes.saturating_add(data.len()) > DELTA_CACHE_MAX_BYTES
        {
            let Some(evict) = self.order.pop_front() else {
                break;
            };
            if let Some((_, bytes)) = self.entries.remove(&evict) {
                self.total_bytes = self.total_bytes.saturating_sub(bytes.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(data.len());
        self.entries.insert(key, (kind, data.to_vec()));
        self.order.push_back(key);
    }

    fn get(
        &mut self,
        pack_id: u32,
        offset: u64,
        out: &mut Vec<u8>,
    ) -> Option<(gix_object::Kind, usize)> {
        let (kind, data) = self.entries.get(&(pack_id, offset))?;
        out.clear();
        out.extend_from_slice(data);
        Some((*kind, data.len()))
    }
}

pub(crate) fn checkout_fresh_clone_head(
    repository: &Repository,
    trace: Option<Arc<TransportTrace>>,
) -> Result<(), ParallelCheckoutError> {
    checkout_fresh_clone_head_with_threshold(repository, trace, PARALLEL_CHECKOUT_MIN_FILES)
}

pub(crate) fn checkout_fresh_clone_head_with_threshold(
    repository: &Repository,
    trace: Option<Arc<TransportTrace>>,
    min_parallel_files: usize,
) -> Result<(), ParallelCheckoutError> {
    let _sample = crate::perf::sample("git:checkout");
    let Some(workdir) = repository.workdir() else {
        return run_libgit2_checkout_head(repository, trace, None);
    };

    let head = repository
        .head()
        .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    let tree = head
        .peel_to_tree()
        .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    reject_reserved_soda_tree_paths(&tree)?;

    let config = repository
        .config()
        .map_err(|error| ParallelCheckoutError::Config(checkout_error_details(error)))?
        .snapshot()
        .map_err(|error| ParallelCheckoutError::Config(checkout_error_details(error)))?;

    let autocrlf =
        match AutoCrlfPolicy::parse_config(config.get_string("core.autocrlf").ok().as_deref()) {
            Ok(policy) => policy,
            Err(_) => return run_libgit2_checkout_head(repository, trace, None),
        };
    let core_eol = match CoreEolPolicy::parse_config(config.get_string("core.eol").ok().as_deref())
    {
        Ok(policy) => policy,
        Err(_) => return run_libgit2_checkout_head(repository, trace, None),
    };
    let core_longpaths = config.get_bool("core.longpaths").unwrap_or(false);
    let ignore_case = config
        .get_bool("core.ignorecase")
        .unwrap_or(cfg!(any(windows, target_os = "macos")));

    let mut raw_entries: Vec<(String, Oid, u32)> = Vec::new();
    let mut gitattributes_blobs: Vec<(String, Oid)> = Vec::new();
    let mut fallback_paths: Vec<String> = Vec::new();
    let mut unique_dirs: HashSet<String> = HashSet::new();
    let mut unsupported_entry = false;
    let mut seen_folded_paths: HashSet<String> = HashSet::new();
    let mut seen_folded_dirs: HashSet<String> = HashSet::new();

    let walk_result = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        let Ok(name) = entry.name() else {
            unsupported_entry = true;
            return TreeWalkResult::Abort;
        };
        if !is_safe_path_component(name) {
            unsupported_entry = true;
            return TreeWalkResult::Abort;
        }
        let rel_path = if root.is_empty() {
            name.to_owned()
        } else {
            format!("{root}{name}")
        };
        match entry.kind() {
            Some(ObjectType::Tree) => {
                if ignore_case {
                    let folded =
                        crate::workspace_paths::fold_workspace_path_for_case_comparison(&rel_path);
                    if seen_folded_paths.contains(&folded) || !seen_folded_dirs.insert(folded) {
                        unsupported_entry = true;
                        return TreeWalkResult::Abort;
                    }
                }
                unique_dirs.insert(rel_path);
                TreeWalkResult::Ok
            }
            Some(ObjectType::Blob) => {
                if ignore_case {
                    let folded =
                        crate::workspace_paths::fold_workspace_path_for_case_comparison(&rel_path);
                    if seen_folded_dirs.contains(&folded) || !seen_folded_paths.insert(folded) {
                        unsupported_entry = true;
                        return TreeWalkResult::Abort;
                    }
                }
                if name == ".gitattributes" {
                    gitattributes_blobs.push((root.to_owned(), entry.id()));
                }
                let mode = entry.filemode() as u32;
                if mode == 0o100644 || mode == 0o100755 {
                    raw_entries.push((rel_path, entry.id(), mode));
                } else {
                    // Symlinks (0o120000) and any other non-regular blob modes delegate to libgit2.
                    fallback_paths.push(rel_path);
                }
                TreeWalkResult::Ok
            }
            Some(ObjectType::Commit) => {
                if ignore_case {
                    let folded =
                        crate::workspace_paths::fold_workspace_path_for_case_comparison(&rel_path);
                    if seen_folded_dirs.contains(&folded) || !seen_folded_paths.insert(folded) {
                        unsupported_entry = true;
                        return TreeWalkResult::Abort;
                    }
                }
                // Submodules / gitlinks delegate to libgit2.
                fallback_paths.push(rel_path);
                TreeWalkResult::Ok
            }
            _ => {
                unsupported_entry = true;
                TreeWalkResult::Abort
            }
        }
    });
    // TreeWalkResult::Abort surfaces as git2::ErrorCode::User; delegate to libgit2 so it
    // preserves native validation errors and fallback semantics.
    if unsupported_entry {
        return run_libgit2_checkout_head(repository, trace, None);
    }
    walk_result.map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;

    if raw_entries.len() < min_parallel_files {
        return run_libgit2_checkout_head(repository, trace, None);
    }

    let bundles = load_pack_bundles(repository.commondir());
    let attr_matcher =
        match CheckoutAttrMatcher::load(repository, &config, &gitattributes_blobs, ignore_case)? {
            Some(matcher) => matcher,
            None => {
                // Unsupported .gitattributes syntax (e.g., custom [attr] macros or quoted patterns).
                return run_libgit2_checkout_head(repository, trace, None);
            }
        };

    let mut index = repository
        .index()
        .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    if !fallback_paths.is_empty() {
        index
            .read_tree(&tree)
            .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    }

    let default_eol_mode = CheckoutEolInputs {
        text: CheckoutTextAttr::Unspecified,
        eol: CheckoutEolAttr::Unspecified,
        autocrlf,
        core_eol,
    }
    .resolve_worktree_eol_mode();

    let mut work_items: Vec<CheckoutWorkItem> = Vec::with_capacity(raw_entries.len());
    for (rel_path, oid, mode) in raw_entries {
        let eol_mode = if attr_matcher.is_empty() {
            default_eol_mode
        } else {
            match attr_matcher.resolve_eol_mode(&rel_path, autocrlf, core_eol) {
                Some(mode) => mode,
                None => {
                    fallback_paths.push(rel_path);
                    continue;
                }
            }
        };

        let gix_oid = gix_hash::ObjectId::from_bytes_or_panic(oid.as_bytes());
        let pack_sort_key = lookup_pack_sort_key(&bundles, gix_oid.as_ref());
        let rel_bytes = rel_path.as_bytes().to_vec();
        work_items.push(CheckoutWorkItem {
            rel_path,
            rel_bytes,
            oid,
            gix_oid,
            mode,
            eol_mode,
            pack_sort_key,
        });
    }

    if !fallback_paths.is_empty() && index.is_empty() {
        index
            .read_tree(&tree)
            .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    }

    if work_items.len() < min_parallel_files {
        return run_libgit2_checkout_head(repository, trace, None);
    }

    #[cfg(windows)]
    if !core_longpaths {
        let base_len = workdir.as_os_str().len() + 1;
        if work_items
            .iter()
            .any(|item| base_len + item.rel_path.len() >= 260)
        {
            return run_libgit2_checkout_head(repository, trace, None);
        }
    }

    let total_files = work_items.len() + fallback_paths.len();
    let canonical_workdir = fs::canonicalize(workdir).unwrap_or_else(|_| workdir.to_path_buf());
    #[cfg(windows)]
    let windows_dev = windows_drive_index(&canonical_workdir);
    #[cfg(not(windows))]
    let windows_dev = 0u32;

    // Create all unique directories up front in sorted parent-before-child order
    // so parallel file writers never race on directory creation.
    let mut sorted_dirs: Vec<String> = unique_dirs.into_iter().collect();
    sorted_dirs.sort_unstable();
    for rel_dir in &sorted_dirs {
        let target_dir = resolve_target_path(workdir, &canonical_workdir, rel_dir, core_longpaths);
        fs::create_dir_all(&target_dir).map_err(|error| {
            ParallelCheckoutError::Checkout(ParallelCheckoutErrorDetails {
                code: format!("Io({:?})", error.kind()),
                message: format!(
                    "failed to create directory {}: {error}",
                    target_dir.display()
                ),
            })
        })?;
    }

    // Sort work items by pack offset so chunks exhibit sequential pack reads and
    // high per-worker delta-base cache hit rates.
    let mut order: Vec<usize> = (0..work_items.len()).collect();
    order.sort_unstable_by_key(|&idx| work_items[idx].pack_sort_key);

    let worker_count = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(4)
        .clamp(1, MAX_PARALLEL_CHECKOUT_WORKERS)
        .min(work_items.len().div_ceil(WORKER_CHUNK_SIZE).max(1));

    let next_cursor = AtomicUsize::new(0);
    let completed_count = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    let collision_detected = AtomicBool::new(false);
    let progress_state = Mutex::new((None::<Instant>, None::<Instant>));
    let first_error: Mutex<Option<ParallelCheckoutError>> = Mutex::new(None);
    let git_dir = repository.path().to_path_buf();

    let mut per_worker_stats: Vec<Vec<(usize, CheckedOutStat)>> = Vec::with_capacity(worker_count);

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let work_items = &work_items;
            let order = &order;
            let bundles = &bundles;
            let next_cursor = &next_cursor;
            let completed_count = &completed_count;
            let cancelled = &cancelled;
            let collision_detected = &collision_detected;
            let progress_state = &progress_state;
            let first_error = &first_error;
            let trace = trace.clone();
            let git_dir = &git_dir;
            let canonical_workdir = &canonical_workdir;

            handles.push(scope.spawn(move || {
                let mut local_stats: Vec<(usize, CheckedOutStat)> = Vec::new();
                let mut inflate = gix_zlib::Inflate::default();
                let mut cache = BoundedDeltaCache::default();
                let mut raw_buf: Vec<u8> = Vec::with_capacity(64 * 1024);
                let mut eol_buf: Vec<u8> = Vec::new();
                let mut loose_repo: Option<Repository> = None;

                while !cancelled.load(Ordering::Relaxed) {
                    let start = next_cursor.fetch_add(WORKER_CHUNK_SIZE, Ordering::Relaxed);
                    if start >= order.len() {
                        break;
                    }
                    let end = (start + WORKER_CHUNK_SIZE).min(order.len());
                    let env = CheckoutEnv {
                        workdir,
                        canonical_workdir,
                        core_longpaths,
                        windows_dev,
                        bundles,
                        git_dir,
                    };
                    for &item_idx in &order[start..end] {
                        if cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        let item = &work_items[item_idx];
                        let mut scratch = CheckoutScratch {
                            loose_repo: &mut loose_repo,
                            inflate: &mut inflate,
                            cache: &mut cache,
                            raw_buf: &mut raw_buf,
                            eol_buf: &mut eol_buf,
                        };
                        match checkout_single_item(item, &env, &mut scratch) {
                            Ok(stat) => {
                                local_stats.push((item_idx, stat));
                                let done = completed_count.fetch_add(1, Ordering::Relaxed) + 1;
                                maybe_emit_checkout_progress(
                                    done,
                                    total_files,
                                    progress_state,
                                    trace.as_deref(),
                                );
                            }
                            Err(CheckoutItemError::Collision) => {
                                collision_detected.store(true, Ordering::Relaxed);
                                cancelled.store(true, Ordering::Relaxed);
                                break;
                            }
                            Err(CheckoutItemError::Fatal(error)) => {
                                cancelled.store(true, Ordering::Relaxed);
                                let mut slot =
                                    first_error.lock().unwrap_or_else(|e| e.into_inner());
                                if slot.is_none() {
                                    *slot = Some(error);
                                }
                                break;
                            }
                        }
                    }
                }

                local_stats
            }));
        }

        for handle in handles {
            match handle.join() {
                Ok(stats) => per_worker_stats.push(stats),
                Err(_) => {
                    cancelled.store(true, Ordering::Relaxed);
                    let mut slot = first_error.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_none() {
                        *slot = Some(ParallelCheckoutError::Checkout(
                            ParallelCheckoutErrorDetails {
                                code: "WorkerPanic".to_owned(),
                                message: "parallel checkout worker panicked".to_owned(),
                            },
                        ));
                    }
                }
            }
        }
    });

    if let Some(error) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(error);
    }

    if collision_detected.load(Ordering::Relaxed) {
        return run_libgit2_checkout_head(repository, trace, None);
    }

    // Reorder stats into original tree-walk (canonical Git index) order so
    // git2::Index::add appends in O(1) without shifting entries.
    let mut ordered_stats: Vec<Option<CheckedOutStat>> = vec![None; work_items.len()];
    for worker_stats in per_worker_stats {
        for (item_idx, stat) in worker_stats {
            ordered_stats[item_idx] = Some(stat);
        }
    }

    for stat in ordered_stats.into_iter().flatten() {
        let entry = IndexEntry {
            ctime: stat.ctime,
            mtime: stat.mtime,
            dev: stat.dev,
            ino: stat.ino,
            mode: stat.mode,
            uid: stat.uid,
            gid: stat.gid,
            file_size: stat.file_size,
            id: stat.oid,
            flags: 0,
            flags_extended: 0,
            path: stat.rel_bytes,
        };
        index
            .add(&entry)
            .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    }

    index
        .write()
        .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;

    if !fallback_paths.is_empty() {
        run_libgit2_checkout_head(repository, trace.clone(), Some(&fallback_paths))?;
    }

    // Guarantee final 100% progress and trace events.
    emit_final_checkout_progress(total_files, trace.as_deref());
    Ok(())
}

/// Materializes selected regular index entries in parallel into a freshly created worktree.
///
/// Returns `Ok(None)` when parallel checkout cannot safely handle the batch so the caller can
/// delegate to `libgit2::Repository::checkout_index`. Returns `Ok(Some(remaining))` with any
/// non-regular or custom-filter indices still requiring `libgit2` checkout after updating `index`.
pub(crate) fn try_checkout_selected_index_entries(
    repository: &Repository,
    index: &mut git2::Index,
    all_entries: &[IndexEntry],
    indices: &[usize],
) -> Result<Option<Vec<usize>>, ParallelCheckoutError> {
    let _sample = crate::perf::sample("git:checkout");
    if indices.len() < PARALLEL_CHECKOUT_MIN_FILES {
        return Ok(None);
    }
    let Some(workdir) = repository.workdir() else {
        return Ok(None);
    };

    let config = repository
        .config()
        .map_err(|error| ParallelCheckoutError::Config(checkout_error_details(error)))?
        .snapshot()
        .map_err(|error| ParallelCheckoutError::Config(checkout_error_details(error)))?;

    let Ok(autocrlf) =
        AutoCrlfPolicy::parse_config(config.get_string("core.autocrlf").ok().as_deref())
    else {
        return Ok(None);
    };
    let Ok(core_eol) = CoreEolPolicy::parse_config(config.get_string("core.eol").ok().as_deref())
    else {
        return Ok(None);
    };
    let core_longpaths = config.get_bool("core.longpaths").unwrap_or(false);
    let ignore_case = config
        .get_bool("core.ignorecase")
        .unwrap_or(cfg!(any(windows, target_os = "macos")));

    let mut gitattributes_blobs: Vec<(String, Oid)> = Vec::new();
    for entry in all_entries {
        if entry.path == b".gitattributes" {
            gitattributes_blobs.push((String::new(), entry.id));
        } else if entry.path.ends_with(b"/.gitattributes") {
            let Ok(path_str) = std::str::from_utf8(&entry.path) else {
                return Ok(None);
            };
            let prefix_len = path_str.len() - ".gitattributes".len();
            gitattributes_blobs.push((path_str[..prefix_len].to_owned(), entry.id));
        }
    }

    let mut unique_dirs: HashSet<String> = HashSet::new();
    let mut seen_folded_paths: HashSet<String> = HashSet::new();
    let mut seen_folded_dirs: HashSet<String> = HashSet::new();
    let mut raw_entries: Vec<(usize, String, Oid, u32)> = Vec::with_capacity(indices.len());
    let mut fallback_indices: Vec<usize> = Vec::new();

    for &idx in indices {
        let entry = &all_entries[idx];
        let Ok(rel_path) = std::str::from_utf8(&entry.path) else {
            return Ok(None);
        };
        for component in rel_path.split('/') {
            if !is_safe_path_component(component) {
                return Ok(None);
            }
        }
        let mut cursor = rel_path;
        while let Some(slash) = cursor.rfind('/') {
            let dir = &rel_path[..slash];
            if !unique_dirs.insert(dir.to_owned()) {
                break;
            }
            if ignore_case {
                let folded = crate::workspace_paths::fold_workspace_path_for_case_comparison(dir);
                if seen_folded_paths.contains(&folded) || !seen_folded_dirs.insert(folded) {
                    return Ok(None);
                }
            }
            cursor = dir;
        }
        if ignore_case {
            let folded = crate::workspace_paths::fold_workspace_path_for_case_comparison(rel_path);
            if seen_folded_dirs.contains(&folded) || !seen_folded_paths.insert(folded) {
                return Ok(None);
            }
        }
        if entry.mode == 0o100644 || entry.mode == 0o100755 {
            raw_entries.push((idx, rel_path.to_owned(), entry.id, entry.mode));
        } else {
            fallback_indices.push(idx);
        }
    }

    if raw_entries.len() < PARALLEL_CHECKOUT_MIN_FILES {
        return Ok(None);
    }

    let bundles = load_pack_bundles(repository.commondir());
    let Some(attr_matcher) =
        CheckoutAttrMatcher::load(repository, &config, &gitattributes_blobs, ignore_case)?
    else {
        return Ok(None);
    };

    let default_eol_mode = CheckoutEolInputs {
        text: CheckoutTextAttr::Unspecified,
        eol: CheckoutEolAttr::Unspecified,
        autocrlf,
        core_eol,
    }
    .resolve_worktree_eol_mode();

    let mut work_items: Vec<CheckoutWorkItem> = Vec::with_capacity(raw_entries.len());
    for (idx, rel_path, oid, mode) in raw_entries {
        let eol_mode = if attr_matcher.is_empty() {
            default_eol_mode
        } else {
            match attr_matcher.resolve_eol_mode(&rel_path, autocrlf, core_eol) {
                Some(mode) => mode,
                None => {
                    fallback_indices.push(idx);
                    continue;
                }
            }
        };

        let gix_oid = gix_hash::ObjectId::from_bytes_or_panic(oid.as_bytes());
        let pack_sort_key = lookup_pack_sort_key(&bundles, gix_oid.as_ref());
        let rel_bytes = rel_path.as_bytes().to_vec();
        work_items.push(CheckoutWorkItem {
            rel_path,
            rel_bytes,
            oid,
            gix_oid,
            mode,
            eol_mode,
            pack_sort_key,
        });
    }

    if work_items.len() < PARALLEL_CHECKOUT_MIN_FILES {
        return Ok(None);
    }

    #[cfg(windows)]
    if !core_longpaths {
        let base_len = workdir.as_os_str().len() + 1;
        if work_items
            .iter()
            .any(|item| base_len + item.rel_path.len() >= 260)
        {
            return Ok(None);
        }
    }

    let canonical_workdir = fs::canonicalize(workdir).unwrap_or_else(|_| workdir.to_path_buf());
    #[cfg(windows)]
    let windows_dev = windows_drive_index(&canonical_workdir);
    #[cfg(not(windows))]
    let windows_dev = 0u32;

    let mut sorted_dirs: Vec<String> = unique_dirs.into_iter().collect();
    sorted_dirs.sort_unstable();
    for rel_dir in &sorted_dirs {
        let target_dir = resolve_target_path(workdir, &canonical_workdir, rel_dir, core_longpaths);
        fs::create_dir_all(&target_dir).map_err(|error| {
            ParallelCheckoutError::Checkout(ParallelCheckoutErrorDetails {
                code: format!("Io({:?})", error.kind()),
                message: format!(
                    "failed to create directory {}: {error}",
                    target_dir.display()
                ),
            })
        })?;
    }

    let mut order: Vec<usize> = (0..work_items.len()).collect();
    order.sort_unstable_by_key(|&idx| work_items[idx].pack_sort_key);

    let worker_count = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(4)
        .clamp(1, MAX_PARALLEL_CHECKOUT_WORKERS)
        .min(work_items.len().div_ceil(WORKER_CHUNK_SIZE).max(1));

    let next_cursor = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    let collision_detected = AtomicBool::new(false);
    let first_error: Mutex<Option<ParallelCheckoutError>> = Mutex::new(None);
    let git_dir = repository.path().to_path_buf();
    let mut per_worker_stats: Vec<Vec<(usize, CheckedOutStat)>> = Vec::with_capacity(worker_count);

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            let work_items = &work_items;
            let order = &order;
            let bundles = &bundles;
            let next_cursor = &next_cursor;
            let cancelled = &cancelled;
            let collision_detected = &collision_detected;
            let first_error = &first_error;
            let git_dir = &git_dir;
            let canonical_workdir = &canonical_workdir;

            handles.push(scope.spawn(move || {
                let mut local_stats: Vec<(usize, CheckedOutStat)> = Vec::new();
                let mut inflate = gix_zlib::Inflate::default();
                let mut cache = BoundedDeltaCache::default();
                let mut raw_buf: Vec<u8> = Vec::with_capacity(64 * 1024);
                let mut eol_buf: Vec<u8> = Vec::new();
                let mut loose_repo: Option<Repository> = None;

                while !cancelled.load(Ordering::Relaxed) {
                    let start = next_cursor.fetch_add(WORKER_CHUNK_SIZE, Ordering::Relaxed);
                    if start >= order.len() {
                        break;
                    }
                    let end = (start + WORKER_CHUNK_SIZE).min(order.len());
                    let env = CheckoutEnv {
                        workdir,
                        canonical_workdir,
                        core_longpaths,
                        windows_dev,
                        bundles,
                        git_dir,
                    };
                    for &item_idx in &order[start..end] {
                        if cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        let item = &work_items[item_idx];
                        let mut scratch = CheckoutScratch {
                            loose_repo: &mut loose_repo,
                            inflate: &mut inflate,
                            cache: &mut cache,
                            raw_buf: &mut raw_buf,
                            eol_buf: &mut eol_buf,
                        };
                        match checkout_single_item(item, &env, &mut scratch) {
                            Ok(stat) => local_stats.push((item_idx, stat)),
                            Err(CheckoutItemError::Collision) => {
                                collision_detected.store(true, Ordering::Relaxed);
                                cancelled.store(true, Ordering::Relaxed);
                                break;
                            }
                            Err(CheckoutItemError::Fatal(error)) => {
                                cancelled.store(true, Ordering::Relaxed);
                                let mut slot =
                                    first_error.lock().unwrap_or_else(|e| e.into_inner());
                                if slot.is_none() {
                                    *slot = Some(error);
                                }
                                break;
                            }
                        }
                    }
                }

                local_stats
            }));
        }

        for handle in handles {
            match handle.join() {
                Ok(stats) => per_worker_stats.push(stats),
                Err(_) => {
                    cancelled.store(true, Ordering::Relaxed);
                    let mut slot = first_error.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.is_none() {
                        *slot = Some(ParallelCheckoutError::Checkout(
                            ParallelCheckoutErrorDetails {
                                code: "WorkerPanic".to_owned(),
                                message: "parallel checkout worker panicked".to_owned(),
                            },
                        ));
                    }
                }
            }
        }
    });

    if let Some(error) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(error);
    }
    if collision_detected.load(Ordering::Relaxed) {
        return Ok(None);
    }

    let mut ordered_stats: Vec<Option<CheckedOutStat>> = vec![None; work_items.len()];
    for worker_stats in per_worker_stats {
        for (item_idx, stat) in worker_stats {
            ordered_stats[item_idx] = Some(stat);
        }
    }

    for stat in ordered_stats.into_iter().flatten() {
        let entry = IndexEntry {
            ctime: stat.ctime,
            mtime: stat.mtime,
            dev: stat.dev,
            ino: stat.ino,
            mode: stat.mode,
            uid: stat.uid,
            gid: stat.gid,
            file_size: stat.file_size,
            id: stat.oid,
            flags: 0,
            flags_extended: 0,
            path: stat.rel_bytes,
        };
        index
            .add(&entry)
            .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    }

    if fallback_indices.is_empty() {
        index
            .write()
            .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    }
    fallback_indices.sort_unstable();
    Ok(Some(fallback_indices))
}

enum CheckoutItemError {
    Collision,
    Fatal(ParallelCheckoutError),
}

struct CheckoutEnv<'a> {
    workdir: &'a Path,
    canonical_workdir: &'a Path,
    core_longpaths: bool,
    windows_dev: u32,
    bundles: &'a [gix_pack::Bundle],
    git_dir: &'a Path,
}

struct CheckoutScratch<'a> {
    loose_repo: &'a mut Option<Repository>,
    inflate: &'a mut gix_zlib::Inflate,
    cache: &'a mut BoundedDeltaCache,
    raw_buf: &'a mut Vec<u8>,
    eol_buf: &'a mut Vec<u8>,
}

fn checkout_single_item(
    item: &CheckoutWorkItem,
    env: &CheckoutEnv<'_>,
    scratch: &mut CheckoutScratch<'_>,
) -> Result<CheckedOutStat, CheckoutItemError> {
    let CheckoutEnv {
        workdir,
        canonical_workdir,
        core_longpaths,
        windows_dev,
        bundles,
        git_dir,
    } = *env;
    let CheckoutScratch {
        loose_repo,
        inflate,
        cache,
        raw_buf,
        eol_buf,
    } = scratch;
    read_blob_bytes(item, bundles, git_dir, loose_repo, inflate, cache, raw_buf)
        .map_err(CheckoutItemError::Fatal)?;

    let output_bytes: &[u8] = match item.eol_mode {
        WorktreeEolMode::Preserve => raw_buf.as_slice(),
        WorktreeEolMode::CrlfAuto => {
            if crate::checkout_form::automatic_checkout_preserves_bytes(raw_buf) {
                raw_buf.as_slice()
            } else {
                expand_lf_to_crlf(raw_buf, eol_buf)
            }
        }
        WorktreeEolMode::CrlfExact => expand_lf_to_crlf(raw_buf, eol_buf),
    };

    let target_path =
        resolve_target_path(workdir, canonical_workdir, &item.rel_path, core_longpaths);

    let metadata = {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target_path)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::AlreadyExists {
                    CheckoutItemError::Collision
                } else {
                    CheckoutItemError::Fatal(ParallelCheckoutError::Checkout(
                        ParallelCheckoutErrorDetails {
                            code: format!("Io({:?})", error.kind()),
                            message: format!("failed to create {}: {error}", target_path.display()),
                        },
                    ))
                }
            })?;
        if !output_bytes.is_empty() {
            file.write_all(output_bytes).map_err(|error| {
                CheckoutItemError::Fatal(ParallelCheckoutError::Checkout(
                    ParallelCheckoutErrorDetails {
                        code: format!("Io({:?})", error.kind()),
                        message: format!("failed to write {}: {error}", target_path.display()),
                    },
                ))
            })?;
        }
        #[cfg(unix)]
        if item.mode == 0o100755 {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o755))
                .map_err(|error| {
                    CheckoutItemError::Fatal(ParallelCheckoutError::Checkout(
                        ParallelCheckoutErrorDetails {
                            code: format!("Io({:?})", error.kind()),
                            message: format!(
                                "failed to set executable mode on {}: {error}",
                                target_path.display()
                            ),
                        },
                    ))
                })?;
        }
        file.metadata().map_err(|error| {
            CheckoutItemError::Fatal(ParallelCheckoutError::Checkout(
                ParallelCheckoutErrorDetails {
                    code: format!("Io({:?})", error.kind()),
                    message: format!("failed to stat {}: {error}", target_path.display()),
                },
            ))
        })?
    };

    Ok(stat_from_metadata(item, &metadata, windows_dev))
}

fn read_blob_bytes(
    item: &CheckoutWorkItem,
    bundles: &[gix_pack::Bundle],
    git_dir: &Path,
    loose_repo: &mut Option<Repository>,
    inflate: &mut gix_zlib::Inflate,
    cache: &mut BoundedDeltaCache,
    raw_buf: &mut Vec<u8>,
) -> Result<(), ParallelCheckoutError> {
    raw_buf.clear();
    let (bundle_idx, _) = item.pack_sort_key;
    if let Some(bundle) = bundles.get(bundle_idx) {
        if let Some((data, _)) = bundle
            .find(item.gix_oid.as_ref(), raw_buf, inflate, cache)
            .map_err(|error| {
                ParallelCheckoutError::Checkout(ParallelCheckoutErrorDetails {
                    code: "PackDecode".to_owned(),
                    message: format!("failed to decode blob {} from pack: {error}", item.rel_path),
                })
            })?
        {
            if data.kind != gix_object::Kind::Blob {
                return Err(ParallelCheckoutError::Checkout(
                    ParallelCheckoutErrorDetails {
                        code: "InvalidObject".to_owned(),
                        message: format!(
                            "expected blob for {}, found {}",
                            item.rel_path, data.kind
                        ),
                    },
                ));
            }
            return Ok(());
        }
    }

    // Fallback for loose objects (e.g., local clones or non-packed blobs).
    let repo = match loose_repo {
        Some(repo) => repo,
        None => {
            let opened = Repository::open(git_dir)
                .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
            loose_repo.insert(opened)
        }
    };
    let blob = repo
        .find_blob(item.oid)
        .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))?;
    raw_buf.extend_from_slice(blob.content());
    Ok(())
}

fn expand_lf_to_crlf<'a>(input: &'a [u8], scratch: &'a mut Vec<u8>) -> &'a [u8] {
    if !input.contains(&b'\n') {
        return input;
    }
    scratch.clear();
    scratch.reserve(input.len() + input.len() / 16);
    let mut prev = 0u8;
    for &byte in input {
        if byte == b'\n' && prev != b'\r' {
            scratch.push(b'\r');
        }
        scratch.push(byte);
        prev = byte;
    }
    scratch.as_slice()
}

fn load_pack_bundles(git_dir: &Path) -> Vec<gix_pack::Bundle> {
    let pack_dir = git_dir.join("objects").join("pack");
    let Ok(entries) = fs::read_dir(&pack_dir) else {
        return Vec::new();
    };
    let mut idx_paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("idx"))
        .collect();
    idx_paths.sort();
    idx_paths
        .into_iter()
        .filter_map(|idx_path| gix_pack::Bundle::at(&idx_path, gix_hash::Kind::Sha1).ok())
        .collect()
}

fn lookup_pack_sort_key(bundles: &[gix_pack::Bundle], oid: &gix_hash::oid) -> (usize, u64) {
    for (bundle_idx, bundle) in bundles.iter().enumerate() {
        if let Some(entry_idx) = bundle.index.lookup(oid) {
            return (bundle_idx, bundle.index.pack_offset_at_index(entry_idx));
        }
    }
    (usize::MAX, u64::MAX)
}

#[derive(Clone, Debug)]
enum ParsedAttrState {
    Set,
    Unset,
    Unspecified,
    Value(String),
}

#[derive(Clone, Debug, Default)]
struct ParsedAttrAssignments {
    text: Option<ParsedAttrState>,
    eol: Option<ParsedAttrState>,
    filter: Option<ParsedAttrState>,
    ident: Option<ParsedAttrState>,
    working_tree_encoding: Option<ParsedAttrState>,
}

struct ParsedAttrRule {
    pattern: gix_glob::Pattern,
    assignments: ParsedAttrAssignments,
}

struct CheckoutAttrMatcher {
    case: gix_glob::pattern::Case,
    info_rules: Vec<ParsedAttrRule>,
    tree_rules_by_dir: HashMap<String, Vec<ParsedAttrRule>>,
    global_rules: Vec<ParsedAttrRule>,
}

impl CheckoutAttrMatcher {
    fn load(
        repository: &Repository,
        config: &git2::Config,
        gitattributes_blobs: &[(String, Oid)],
        ignore_case: bool,
    ) -> Result<Option<Self>, ParallelCheckoutError> {
        let case = if ignore_case {
            gix_glob::pattern::Case::Fold
        } else {
            gix_glob::pattern::Case::Sensitive
        };

        let info_path = repository.commondir().join("info").join("attributes");
        let info_rules = match fs::read(&info_path) {
            Ok(bytes) => match parse_attr_file(&bytes) {
                Some(rules) => rules,
                None => return Ok(None),
            },
            Err(_) => Vec::new(),
        };

        let mut tree_rules_by_dir: HashMap<String, Vec<ParsedAttrRule>> = HashMap::new();
        for (dir_prefix, oid) in gitattributes_blobs {
            let blob = repository.find_blob(*oid).map_err(|error| {
                ParallelCheckoutError::Attributes(checkout_error_details(error))
            })?;
            let Some(rules) = parse_attr_file(blob.content()) else {
                return Ok(None);
            };
            if !rules.is_empty() {
                tree_rules_by_dir.insert(dir_prefix.clone(), rules);
            }
        }

        let global_rules = if let Ok(path) = config.get_path("core.attributesfile") {
            match fs::read(&path) {
                Ok(bytes) => match parse_attr_file(&bytes) {
                    Some(rules) => rules,
                    None => return Ok(None),
                },
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };

        Ok(Some(Self {
            case,
            info_rules,
            tree_rules_by_dir,
            global_rules,
        }))
    }

    fn is_empty(&self) -> bool {
        self.info_rules.is_empty()
            && self.tree_rules_by_dir.is_empty()
            && self.global_rules.is_empty()
    }

    fn resolve_eol_mode(
        &self,
        rel_path: &str,
        autocrlf: AutoCrlfPolicy,
        core_eol: Option<CoreEolPolicy>,
    ) -> Option<WorktreeEolMode> {
        let mut resolved = ParsedAttrAssignments::default();

        // Precedence highest -> lowest:
        // 1. .git/info/attributes
        // 2. .gitattributes from deepest ancestor directory up to root
        // 3. core.attributesfile
        apply_rules(&self.info_rules, rel_path, self.case, &mut resolved);

        if !self.tree_rules_by_dir.is_empty() {
            let mut cursor = rel_path;
            while let Some(slash) = cursor.rfind('/') {
                let dir_prefix = &rel_path[..=slash];
                if let Some(rules) = self.tree_rules_by_dir.get(dir_prefix) {
                    let sub_path = &rel_path[slash + 1..];
                    apply_rules(rules, sub_path, self.case, &mut resolved);
                }
                cursor = &rel_path[..slash];
            }
            if let Some(rules) = self.tree_rules_by_dir.get("") {
                apply_rules(rules, rel_path, self.case, &mut resolved);
            }
        }

        apply_rules(&self.global_rules, rel_path, self.case, &mut resolved);

        // Delegate files needing custom filters, ident, or working-tree-encoding to libgit2.
        if is_active_attr(&resolved.filter)
            || matches!(resolved.ident, Some(ParsedAttrState::Set))
            || is_active_attr(&resolved.working_tree_encoding)
        {
            return None;
        }

        let text = match &resolved.text {
            None | Some(ParsedAttrState::Unspecified) => CheckoutTextAttr::Unspecified,
            Some(ParsedAttrState::Set) => CheckoutTextAttr::Set,
            Some(ParsedAttrState::Unset) => CheckoutTextAttr::Unset,
            Some(ParsedAttrState::Value(value)) => CheckoutTextAttr::parse_value(value).ok()?,
        };
        let eol = match &resolved.eol {
            None | Some(ParsedAttrState::Unspecified) => CheckoutEolAttr::Unspecified,
            Some(ParsedAttrState::Set | ParsedAttrState::Unset) => return None,
            Some(ParsedAttrState::Value(value)) => CheckoutEolAttr::parse_value(value).ok()?,
        };

        Some(
            CheckoutEolInputs {
                text,
                eol,
                autocrlf,
                core_eol,
            }
            .resolve_worktree_eol_mode(),
        )
    }
}

fn is_active_attr(state: &Option<ParsedAttrState>) -> bool {
    matches!(
        state,
        Some(ParsedAttrState::Set | ParsedAttrState::Value(_))
    )
}

fn apply_rules(
    rules: &[ParsedAttrRule],
    relative_path: &str,
    case: gix_glob::pattern::Case,
    resolved: &mut ParsedAttrAssignments,
) {
    if rules.is_empty() {
        return;
    }
    let path_bstr: &gix_object::bstr::BStr = relative_path.as_bytes().into();
    let basename_start = relative_path.rfind('/').map(|pos| pos + 1);
    for rule in rules.iter().rev() {
        if rule.pattern.matches_repo_relative_path(
            path_bstr,
            basename_start,
            Some(false),
            case,
            gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
        ) {
            if resolved.text.is_none() {
                resolved.text = rule.assignments.text.clone();
            }
            if resolved.eol.is_none() {
                resolved.eol = rule.assignments.eol.clone();
            }
            if resolved.filter.is_none() {
                resolved.filter = rule.assignments.filter.clone();
            }
            if resolved.ident.is_none() {
                resolved.ident = rule.assignments.ident.clone();
            }
            if resolved.working_tree_encoding.is_none() {
                resolved.working_tree_encoding = rule.assignments.working_tree_encoding.clone();
            }
            if resolved.text.is_some()
                && resolved.eol.is_some()
                && resolved.filter.is_some()
                && resolved.ident.is_some()
                && resolved.working_tree_encoding.is_some()
            {
                break;
            }
        }
    }
}

fn parse_attr_file(bytes: &[u8]) -> Option<Vec<ParsedAttrRule>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rules = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Custom attribute macros and C-quoted patterns fall back to libgit2.
        if line.starts_with("[attr]") || line.starts_with('"') {
            return None;
        }
        let mut parts = line.split_whitespace();
        let Some(pattern_str) = parts.next() else {
            continue;
        };
        if pattern_str.starts_with('!') || pattern_str.contains('\\') {
            return None;
        }
        let pattern = gix_glob::Pattern::from_bytes_without_negation(pattern_str.as_bytes())?;
        let mut assignments = ParsedAttrAssignments::default();
        let mut has_relevant = false;
        for token in parts {
            match token {
                "binary" => {
                    // Git built-in macro: binary = -diff -merge -text
                    assignments.text = Some(ParsedAttrState::Unset);
                    has_relevant = true;
                }
                _ if token.strip_prefix('-') == Some("binary") => {
                    assignments.text = Some(ParsedAttrState::Set);
                    has_relevant = true;
                }
                "!binary" => {
                    assignments.text = Some(ParsedAttrState::Unspecified);
                    has_relevant = true;
                }
                "crlf" => {
                    assignments.text = Some(ParsedAttrState::Set);
                    has_relevant = true;
                }
                _ if token.strip_prefix('-') == Some("crlf") => {
                    assignments.text = Some(ParsedAttrState::Unset);
                    has_relevant = true;
                }
                "!crlf" => {
                    assignments.text = Some(ParsedAttrState::Unspecified);
                    has_relevant = true;
                }
                "crlf=input" => {
                    assignments.text = Some(ParsedAttrState::Set);
                    assignments.eol = Some(ParsedAttrState::Value("lf".to_owned()));
                    has_relevant = true;
                }
                _ => {
                    let (name, state) = if let Some(rest) = token.strip_prefix('-') {
                        (rest, ParsedAttrState::Unset)
                    } else if let Some(rest) = token.strip_prefix('!') {
                        (rest, ParsedAttrState::Unspecified)
                    } else if let Some((k, v)) = token.split_once('=') {
                        (k, ParsedAttrState::Value(v.to_owned()))
                    } else {
                        (token, ParsedAttrState::Set)
                    };
                    match name {
                        "text" => {
                            assignments.text = Some(state);
                            has_relevant = true;
                        }
                        "eol" => {
                            assignments.eol = Some(state);
                            has_relevant = true;
                        }
                        "filter" => {
                            assignments.filter = Some(state);
                            has_relevant = true;
                        }
                        "ident" => {
                            assignments.ident = Some(state);
                            has_relevant = true;
                        }
                        "working-tree-encoding" => {
                            assignments.working_tree_encoding = Some(state);
                            has_relevant = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        if has_relevant {
            rules.push(ParsedAttrRule {
                pattern,
                assignments,
            });
        }
    }
    Some(rules)
}

fn is_safe_path_component(component: &str) -> bool {
    if crate::workspace_paths::is_reserved_soda_component(component) {
        return false;
    }
    let common_safe = !(component.is_empty()
        || component == "."
        || component == ".."
        || component.eq_ignore_ascii_case(".git")
        || component.contains('\0')
        || component.contains('/'));
    #[cfg(not(windows))]
    {
        common_safe
    }
    #[cfg(windows)]
    {
        if !common_safe {
            return false;
        }
        if component.contains('\\')
            || component.contains(':')
            || component.ends_with('.')
            || component.ends_with(' ')
        {
            return false;
        }
        let stem = component.split('.').next().unwrap_or(component);
        let upper = stem.to_ascii_uppercase();
        !(matches!(
            upper.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        ) || upper.starts_with("GIT~"))
    }
}

fn resolve_target_path(
    workdir: &Path,
    canonical_workdir: &Path,
    rel_path: &str,
    core_longpaths: bool,
) -> PathBuf {
    #[cfg(windows)]
    {
        let rel_native = rel_path.replace('/', "\\");
        let joined = workdir.join(&rel_native);
        if core_longpaths {
            let joined_len = joined.as_os_str().len();
            if joined_len >= WINDOWS_LONG_PATH_THRESHOLD {
                return canonical_workdir.join(&rel_native);
            }
        }
        joined
    }
    #[cfg(not(windows))]
    {
        let _ = (canonical_workdir, core_longpaths);
        workdir.join(rel_path)
    }
}

fn stat_from_metadata(
    item: &CheckoutWorkItem,
    metadata: &fs::Metadata,
    windows_dev: u32,
) -> CheckedOutStat {
    #[cfg(unix)]
    {
        let _ = windows_dev;
        use std::os::unix::fs::MetadataExt;
        CheckedOutStat {
            rel_bytes: item.rel_bytes.clone(),
            oid: item.oid,
            mode: item.mode,
            ctime: IndexTime::new(metadata.ctime() as i32, metadata.ctime_nsec() as u32),
            mtime: IndexTime::new(metadata.mtime() as i32, metadata.mtime_nsec() as u32),
            dev: metadata.dev() as u32,
            ino: metadata.ino() as u32,
            uid: metadata.uid(),
            gid: metadata.gid(),
            file_size: metadata.size() as u32,
        }
    }
    #[cfg(windows)]
    {
        let ctime = system_time_to_index_time(metadata.created().ok());
        let mtime = system_time_to_index_time(metadata.modified().ok());
        CheckedOutStat {
            rel_bytes: item.rel_bytes.clone(),
            oid: item.oid,
            mode: item.mode,
            ctime,
            mtime,
            dev: windows_dev,
            ino: 0,
            uid: 0,
            gid: 0,
            file_size: metadata.len() as u32,
        }
    }
}

#[cfg(windows)]
fn windows_drive_index(canonical_workdir: &Path) -> u32 {
    let text = canonical_workdir.to_string_lossy();
    let stripped = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        let letter = bytes[0].to_ascii_uppercase();
        if letter.is_ascii_uppercase() {
            return (letter - b'A') as u32;
        }
    }
    0
}

#[cfg(windows)]
fn system_time_to_index_time(time: Option<SystemTime>) -> IndexTime {
    let Some(time) = time else {
        return IndexTime::new(0, 0);
    };
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => IndexTime::new(duration.as_secs() as i32, duration.subsec_nanos()),
        Err(_) => IndexTime::new(0, 0),
    }
}

fn maybe_emit_checkout_progress(
    completed: usize,
    total: usize,
    state: &Mutex<(Option<Instant>, Option<Instant>)>,
    trace: Option<&TransportTrace>,
) {
    if total == 0 || completed >= total {
        return;
    }
    let Ok(mut guard) = state.try_lock() else {
        return;
    };
    let now = Instant::now();
    let should_emit = guard
        .0
        .map(|previous| now.duration_since(previous) >= PROGRESS_DETAIL_INTERVAL)
        .unwrap_or(true);
    if should_emit {
        guard.0 = Some(now);
        crate::progress::detail(format_checkout_progress(completed, total));
    }
    if let Some(trace) = trace {
        let should_trace = guard
            .1
            .map(|previous| now.duration_since(previous) >= TRACE_PROGRESS_INTERVAL)
            .unwrap_or(true);
        if should_trace {
            guard.1 = Some(now);
            trace.checkout_progress(completed, total);
        }
    }
}

fn emit_final_checkout_progress(total: usize, trace: Option<&TransportTrace>) {
    if total == 0 {
        return;
    }
    crate::progress::detail(format_checkout_progress(total, total));
    if let Some(trace) = trace {
        trace.checkout_progress(total, total);
    }
}

fn format_checkout_progress(completed: usize, total: usize) -> String {
    let pct = completed.saturating_mul(100) / total.max(1);
    format!("Checking out files {completed}/{total} ({pct}%)")
}

fn reject_reserved_soda_tree_paths(tree: &git2::Tree<'_>) -> Result<(), ParallelCheckoutError> {
    let mut blocked_path: Option<String> = None;
    let walk_result = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        if let Ok(name) = entry.name() {
            if crate::workspace_paths::is_reserved_soda_component(name) {
                blocked_path = Some(if root.is_empty() {
                    name.to_owned()
                } else {
                    format!("{root}{name}")
                });
                return TreeWalkResult::Abort;
            }
        }
        TreeWalkResult::Ok
    });
    if let Some(rel_path) = blocked_path {
        return Err(ParallelCheckoutError::Checkout(
            ParallelCheckoutErrorDetails {
                code: "ReservedSodaPath".to_owned(),
                message: format!("refusing to check out reserved Soda metadata path '{rel_path}'"),
            },
        ));
    }
    walk_result.map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))
}

fn run_libgit2_checkout_head(
    repository: &Repository,
    trace: Option<Arc<TransportTrace>>,
    only_paths: Option<&[String]>,
) -> Result<(), ParallelCheckoutError> {
    let _sample = crate::perf::sample("git:checkout");
    if let Ok(tree) = repository.head().and_then(|head| head.peel_to_tree()) {
        reject_reserved_soda_tree_paths(&tree)?;
    }
    let checkout_trace = trace;
    let mut last_checkout_emitted: Option<Instant> = None;
    let mut last_checkout_traced: Option<Instant> = None;
    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    if let Some(paths) = only_paths {
        checkout.disable_pathspec_match(true);
        for path in paths {
            checkout.path(path);
        }
    } else {
        checkout.progress(move |_, completed, total| {
            if total == 0 {
                return;
            }
            let now = Instant::now();
            let should_emit = completed == total
                || last_checkout_emitted
                    .map(|previous| now.duration_since(previous) >= PROGRESS_DETAIL_INTERVAL)
                    .unwrap_or(true);
            if should_emit {
                last_checkout_emitted = Some(now);
                crate::progress::detail(format_checkout_progress(completed, total));
            }
            if let Some(trace) = &checkout_trace {
                let should_trace = completed == total
                    || last_checkout_traced
                        .map(|previous| now.duration_since(previous) >= TRACE_PROGRESS_INTERVAL)
                        .unwrap_or(true);
                if should_trace {
                    last_checkout_traced = Some(now);
                    trace.checkout_progress(completed, total);
                }
            }
        });
    }
    repository
        .checkout_head(Some(&mut checkout))
        .map_err(|error| ParallelCheckoutError::Checkout(checkout_error_details(error)))
}

fn checkout_error_details(error: git2::Error) -> ParallelCheckoutErrorDetails {
    ParallelCheckoutErrorDetails {
        code: format!("{:?}", error.code()),
        message: error.message().to_owned(),
    }
}

#[cfg(test)]
#[path = "parallel_checkout_tests.rs"]
mod tests;

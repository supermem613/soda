use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::MergeFileInput;
use serde_json::{json, Value};

use crate::chunks::DEFAULT_CL;
use crate::conflicts::{depot_to_repo_relative, read_carried_conflicts, CarriedConflict, SideRef};
use crate::dpk::{DpkAction, DpkFileType};
use crate::git_engine::{GitFileMode, GitRepository};
use crate::shelf::{self, ShelfArchive, ShelfFileRecord};
use crate::shelf_manifest::{self, ShelfManifest};
use crate::sidecar::{
    OpenedFile, PendingChangelist, PendingChangelistBlock, PendingState, PENDING_VERSION,
};
use crate::workspace::{normalize_workspace_path, validate_changelist_name};
use crate::workspace_init::{
    cli_workspace, cli_workspace_from_repository_with_transaction_barrier,
    cli_workspace_with_transaction_barrier, WorkspaceContext,
};
use crate::workspace_paths::WorkspacePaths;

const USAGE: &str = "usage: shelf restore [id] [-c <target-cl>] [-p] [-n] [-d <text>] [-f]";

#[derive(Debug)]
pub enum ShelfRestoreError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for ShelfRestoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ShelfRestoreError {}

#[derive(Debug, Default)]
struct RestoreOptions {
    shelf_id: Option<String>,
    target_cl: Option<String>,
    keep: bool,
    dry_run: bool,
    description: Option<String>,
    force: bool,
}

#[derive(Clone, Debug)]
struct PlannedFile {
    path: String,
    depot_path: String,
    action: String,
    file_type: String,
    have_rev: String,
    content: Option<Vec<u8>>,
    snapshot_bytes: Option<Option<Vec<u8>>>,
    outcome: &'static str,
    reason: String,
    conflict: Option<ConflictSides>,
    moved_from: Option<MoveSource>,
    /// False if the restored content is what HEAD has, so there is nothing to submit.
    opened: bool,
    /// The path had this mode in HEAD. A conflict keeps it for each side.
    mode: Option<String>,
}

#[derive(Clone, Debug)]
struct MoveSource {
    path: String,
    snapshot: Option<Vec<u8>>,
    /// False if the same shelf writes another file to the source path.
    remove: bool,
}

/// The sides of a conflict in checkout form. An absent side is a deleted file.
#[derive(Clone, Debug)]
struct ConflictSides {
    base: Option<Vec<u8>>,
    head: Option<Vec<u8>>,
    shelved: Option<Vec<u8>>,
}

/// What HEAD, the shelf, and the commit below the shelf say about one path.
struct Sides<'a> {
    /// `None` if the shelf cannot prove what it changed.
    base: Option<Option<&'a [u8]>>,
    head: Option<&'a [u8]>,
    /// The bytes from the worktree at save time.
    shelved: Option<&'a [u8]>,
    binary: bool,
}

struct Combined {
    content: Option<Vec<u8>>,
    reason: &'static str,
    conflict: Option<ConflictSides>,
}

#[derive(Clone, Debug)]
struct RestorePlan {
    shelf_id: String,
    source_cl: String,
    target_cl: String,
    inferred: bool,
    head: String,
    /// The commit below the shelf, or an empty string for a shelf that did not record it.
    base: String,
    files: Vec<PlannedFile>,
}

#[derive(Debug)]
struct FileSnapshot {
    path: PathBuf,
    bytes: Option<Vec<u8>>,
}

struct PreflightRequest<'a> {
    context: &'a WorkspaceContext,
    archive: &'a ShelfArchive,
    shelf_id: String,
    source_cl: String,
    target_cl: String,
    inferred: bool,
    existing_conflicts: &'a [CarriedConflict],
    pending: &'a PendingState,
    options: &'a RestoreOptions,
}

struct ApplyRequest<'a> {
    context: &'a WorkspaceContext,
    paths: &'a WorkspacePaths,
    archive: &'a ShelfArchive,
    plan: &'a RestorePlan,
    pending_before: PendingState,
    conflicts_path: &'a Path,
    keep: bool,
    description_override: Option<&'a str>,
    created_at: &'a str,
}

pub fn run(args: &[String], repo_root: &Path) -> Result<Value, ShelfRestoreError> {
    run_with_lock_options(args, repo_root, crate::locks::LockOptions::default())
}

pub(crate) fn run_with_repository(
    args: &[String],
    repo_root: &Path,
    discovered_repository: Option<GitRepository>,
) -> Result<Value, ShelfRestoreError> {
    run_with_lock_options_and_repository(
        args,
        repo_root,
        crate::locks::LockOptions::default(),
        discovered_repository,
        true,
    )
}

fn run_with_lock_options(
    args: &[String],
    repo_root: &Path,
    lock_options: crate::locks::LockOptions,
) -> Result<Value, ShelfRestoreError> {
    run_with_lock_options_and_repository(args, repo_root, lock_options, None, false)
}

fn run_with_lock_options_and_repository(
    args: &[String],
    repo_root: &Path,
    lock_options: crate::locks::LockOptions,
    discovered_repository: Option<GitRepository>,
    enforce_barrier: bool,
) -> Result<Value, ShelfRestoreError> {
    let options = parse_options(args)?;
    if options.description.is_some() && !options.dry_run {
        return Err(ShelfRestoreError::Invalid(
            "-d <text> requires -n.".to_owned(),
        ));
    }
    let context = if enforce_barrier {
        match discovered_repository {
            Some(repository) => {
                crate::snapshot::assert_native_ownership_for_repository(&repository)
                    .map_err(failed)?;
                cli_workspace_from_repository_with_transaction_barrier(repository, timestamp_now())
                    .map_err(failed)?
            }
            None => {
                crate::snapshot::assert_native_ownership_before_context(repo_root)
                    .map_err(failed)?;
                cli_workspace_with_transaction_barrier(repo_root, timestamp_now())
                    .map_err(failed)?
            }
        }
    } else {
        crate::snapshot::assert_native_ownership_before_context(repo_root).map_err(failed)?;
        cli_workspace(repo_root, timestamp_now()).map_err(failed)?
    };
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let resources = [
        crate::locks::LockResource::worktree(context.store.workspace_root(), &context.worktree),
        crate::locks::LockResource::repo_shelves(context.store.workspace_root()),
    ];
    crate::locks::run_guarded_resources(&resources, lock_options, || {
        restore_locked(&context, &paths, options)
    })
    .map_err(|error| ShelfRestoreError::Failed(error.to_string()))
}

fn parse_options(args: &[String]) -> Result<RestoreOptions, ShelfRestoreError> {
    let mut options = RestoreOptions::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-c" => {
                if options.target_cl.is_some() {
                    return invalid("duplicate -c option");
                }
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(ShelfRestoreError::Invalid(USAGE.to_owned()));
                };
                if value.is_empty() || value.starts_with('-') {
                    return invalid("target changelist must be a non-empty name");
                }
                options.target_cl = Some(value.clone());
            }
            "-d" => {
                if options.description.is_some() {
                    return invalid("duplicate -d option");
                }
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(ShelfRestoreError::Invalid(USAGE.to_owned()));
                };
                options.description = Some(value.clone());
            }
            "-p" => {
                if options.keep {
                    return invalid("duplicate -p option");
                }
                options.keep = true;
            }
            "-n" => {
                if options.dry_run {
                    return invalid("duplicate -n option");
                }
                options.dry_run = true;
            }
            "-f" => {
                if options.force {
                    return invalid("duplicate -f option");
                }
                options.force = true;
            }
            argument if argument.starts_with('-') => {
                return Err(ShelfRestoreError::Invalid(format!(
                    "unknown shelf restore option '{argument}'; {USAGE}"
                )));
            }
            shelf_id => {
                if options.shelf_id.is_some() {
                    return invalid("shelf restore accepts at most one shelf id");
                }
                options.shelf_id = Some(shelf_id.to_owned());
            }
        }
        index += 1;
    }
    if let Some(id) = options.shelf_id.as_deref() {
        if !shelf::is_valid_shelf_id(id) {
            return invalid(format!("invalid shelf id {id}"));
        }
    }
    Ok(options)
}

fn restore_locked(
    context: &WorkspaceContext,
    paths: &WorkspacePaths,
    options: RestoreOptions,
) -> Result<Value, String> {
    crate::snapshot::assert_workspace_ownership_supported(&context.store.workspace_root())?;
    let timestamp = timestamp_now();
    let manifest = shelf_manifest::read_manifest(paths).map_err(|error| error.to_string())?;
    let (shelf_id, inferred) = resolve_shelf_id(options.shelf_id.as_deref(), &manifest)?;
    let entry = manifest
        .shelves
        .get(&shelf_id)
        .ok_or_else(|| format!("no shelf {shelf_id}"))?
        .clone();
    let archive = shelf::read_shelf_archive(paths, &shelf_id).map_err(|error| error.to_string())?;
    let target_cl = resolve_target_cl(&options)?;
    let pending_before = context
        .store
        .read(timestamp.clone())
        .map_err(|error| error.to_string())?;
    crate::snapshot::assert_native_ownership_supported(&pending_before)?;
    let conflicts_path = paths.conflicts_path(&context.worktree);
    let existing_conflicts =
        read_carried_conflicts(&conflicts_path).map_err(|error| error.to_string())?;
    let mut phases = crate::perf::Steps::start("shelf:check-files");
    crate::perf::event("shelf:files", archive.files.len());
    let plan = preflight(PreflightRequest {
        context,
        archive: &archive,
        shelf_id,
        source_cl: entry.source_cl,
        target_cl,
        inferred,
        existing_conflicts: &existing_conflicts,
        pending: &pending_before,
        options: &options,
    })?;

    if options.dry_run {
        return Ok(json!([render_plan(&plan, &options)]));
    }

    phases.next("shelf:restore-files");
    apply_plan(ApplyRequest {
        context,
        paths,
        archive: &archive,
        plan: &plan,
        pending_before,
        conflicts_path: &conflicts_path,
        keep: options.keep,
        description_override: options.description.as_deref(),
        created_at: &timestamp,
    })
}

fn resolve_shelf_id(
    explicit: Option<&str>,
    manifest: &ShelfManifest,
) -> Result<(String, bool), String> {
    if let Some(id) = explicit {
        return Ok((id.to_owned(), false));
    }
    match manifest.shelves.keys().collect::<Vec<_>>().as_slice() {
        [id] => Ok(((*id).clone(), true)),
        [] => Err("no shelf to restore".to_owned()),
        ids => Err(format!(
            "ambiguous shelf; candidates: {}",
            ids.iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn resolve_target_cl(options: &RestoreOptions) -> Result<String, String> {
    let target = options.target_cl.as_deref().unwrap_or(DEFAULT_CL);
    validate_changelist_name(target).map_err(|error| error.to_string())?;
    Ok(target.to_owned())
}

fn preflight(request: PreflightRequest<'_>) -> Result<RestorePlan, String> {
    let PreflightRequest {
        context,
        archive,
        shelf_id,
        source_cl,
        target_cl,
        inferred,
        existing_conflicts,
        pending,
        options,
    } = request;
    let head = context
        .repository
        .head_commit()
        .map_err(|error| error.to_string())?;
    let head_tree = context
        .repository
        .tree_for_commit(head)
        .map_err(|error| error.to_string())?;
    let mut checkout_session = context
        .repository
        .checkout_worktree_form_session()
        .map_err(|error| error.to_string())?;
    // One session for all files, because a Git filter process is slow to start.
    let mut clean_session = context.repository.read_only_clean_session();
    let mut untracked_paths = HashSet::new();
    let mut pending_paths = HashSet::new();
    for cl in pending.changelists.values() {
        for opened in &cl.files {
            let normalized = normalize_workspace_path(&opened.workspace_path);
            if opened.action == crate::remove_ops::UNTRACK_ACTION {
                untracked_paths.insert(normalized.clone());
            }
            pending_paths.insert(normalized);
        }
    }
    // The commit can be gone after a cleanup of the repository.
    let base_tree = archive
        .metadata
        .provenance
        .get(shelf::BASE_COMMIT)
        .and_then(|commit| commit.parse::<git2::Oid>().ok())
        .and_then(|commit| context.repository.tree_for_commit(commit).ok());
    let conflict_paths = existing_conflicts
        .iter()
        .map(|entry| entry.path.as_str())
        .collect::<HashSet<_>>();
    let preflight_ctx = PreflightContext {
        context,
        head_tree: &head_tree,
        base_tree: base_tree.as_ref(),
        written: archive
            .files
            .iter()
            .filter(|file| file.action != DpkAction::Delete)
            .map(|file| normalize_workspace_path(&depot_to_repo_relative(&file.depot_path)))
            .collect(),
        options,
        conflict_paths: &conflict_paths,
        untracked_paths: &untracked_paths,
        pending_paths: &pending_paths,
    };
    let mut files = preflight_ctx.separate_blocked_moves(archive)?;
    files.sort_by(|left, right| left.depot_path.cmp(&right.depot_path));
    let mut symlink_guard = crate::workspace_paths::SymlinkAncestorGuard::new(&context.repo_root);
    let mut planned = Vec::with_capacity(files.len());
    for file in files {
        planned.push(preflight_file(
            &preflight_ctx,
            &mut symlink_guard,
            &mut checkout_session,
            &mut clean_session,
            &file,
        )?);
    }
    clean_session.finish().map_err(|error| error.to_string())?;
    Ok(RestorePlan {
        shelf_id,
        source_cl,
        target_cl,
        inferred,
        head: head.to_string(),
        base: archive
            .metadata
            .provenance
            .get(shelf::BASE_COMMIT)
            .cloned()
            .unwrap_or_default(),
        files: planned,
    })
}

struct PreflightContext<'a> {
    context: &'a WorkspaceContext,
    head_tree: &'a git2::Tree<'a>,
    base_tree: Option<&'a git2::Tree<'a>>,
    /// The folded paths that the shelf adds or changes.
    written: HashSet<String>,
    options: &'a RestoreOptions,
    conflict_paths: &'a HashSet<&'a str>,
    untracked_paths: &'a HashSet<String>,
    pending_paths: &'a HashSet<String>,
}

impl PreflightContext<'_> {
    fn head_blob(&self, path: &str) -> Result<Option<(git2::Oid, Vec<u8>)>, String> {
        self.context
            .repository
            .read_blob_from_tree(self.head_tree, Path::new(path))
            .map_err(|error| error.to_string())
    }

    /// Returns the blob below the shelf, or `None` if the shelf does not know its commit.
    fn base_blob(&self, path: &str) -> Result<Option<Option<Vec<u8>>>, String> {
        let Some(tree) = self.base_tree else {
            return Ok(None);
        };
        self.context
            .repository
            .read_blob_from_tree(tree, Path::new(path))
            .map(|blob| Some(blob.map(|(_, bytes)| bytes)))
            .map_err(|error| error.to_string())
    }

    /// Returns one record for each file to restore.
    ///
    /// A rename is one file. If HEAD got its own file at the new path while the old path is still
    /// there, a rename would hide one of the two, so it becomes an added and a deleted file.
    fn separate_blocked_moves(
        &self,
        archive: &ShelfArchive,
    ) -> Result<Vec<ShelfFileRecord>, String> {
        let mut files = archive.opened_files().cloned().collect::<Vec<_>>();
        if self.options.force {
            return Ok(files);
        }
        for file in &mut files {
            let Some(source) = file.moved_from.clone() else {
                continue;
            };
            let path = depot_to_repo_relative(&file.depot_path);
            let Some((_, target)) = self.head_blob(&path)? else {
                continue;
            };
            let blocked = self.head_blob(&depot_to_repo_relative(&source))?.is_some()
                && self.base_blob(&path)?.flatten().as_deref() != Some(target.as_slice());
            if blocked {
                file.moved_from = None;
            }
        }
        let paired = files
            .iter()
            .filter_map(|file| file.moved_from.clone())
            .collect::<HashSet<_>>();
        let present = files
            .iter()
            .map(|file| file.depot_path.clone())
            .collect::<HashSet<_>>();
        files.extend(
            archive
                .files
                .iter()
                .filter(|file| {
                    !paired.contains(&file.depot_path) && !present.contains(&file.depot_path)
                })
                .cloned(),
        );
        Ok(files)
    }
}

fn case_only_rename(path: &str, source: &str) -> bool {
    path != source && normalize_workspace_path(path) == normalize_workspace_path(source)
}

fn preflight_file(
    preflight_ctx: &PreflightContext<'_>,
    symlink_guard: &mut crate::workspace_paths::SymlinkAncestorGuard<'_>,
    checkout_session: &mut crate::git_engine::CheckoutWorktreeFormSession<'_>,
    clean_session: &mut crate::git_engine::WorktreeCleanSession<'_>,
    file: &ShelfFileRecord,
) -> Result<PlannedFile, String> {
    let context = preflight_ctx.context;
    let options = preflight_ctx.options;
    let path = depot_to_repo_relative(&file.depot_path);
    validate_repo_relative_path(&path)?;
    symlink_guard.check(&path)?;
    let folded = normalize_workspace_path(&path);
    if preflight_ctx.untracked_paths.contains(&folded) {
        return Err(format!(
            "{} - has a pending keep-local removal (untrack); submit or revert it before restoring a shelf",
            file.depot_path
        ));
    }
    let path_ref = Path::new(&path);
    let absolute = context.repo_root.join(path_ref);
    let head_blob = preflight_ctx.head_blob(&path)?;
    let case_only = file
        .moved_from
        .as_deref()
        .is_some_and(|source| case_only_rename(&path, &depot_to_repo_relative(source)));
    let current = if case_only && head_blob.is_none() {
        // Both names can be one file on disk. The check of the rename source covers its bytes.
        None
    } else {
        read_current_file(&absolute)?
    };
    let have_rev = head_blob
        .as_ref()
        .map_or_else(|| "0".to_owned(), |(oid, _)| oid.to_string());
    let head_bytes = head_blob
        .as_ref()
        .map(|(_, bytes)| checkout_session.worktree_form_from_bytes(path_ref, bytes))
        .transpose()
        .map_err(|error| error.to_string())?;
    // A clean file can have other line endings than a checkout writes, so compare as Git does.
    let current_is_head = current.as_deref() == head_bytes.as_deref()
        || match (&current, &head_blob) {
            (Some(current), Some((_, head))) => {
                clean_session
                    .clean_worktree_form(path_ref, current)
                    .map_err(|error| error.to_string())?
                    .as_slice()
                    == head.as_slice()
            }
            _ => false,
        };
    if !matches!(
        file.action,
        DpkAction::Add | DpkAction::Edit | DpkAction::Delete
    ) {
        return Err(format!("{} - unsupported shelf action", file.depot_path));
    }
    if file.action != DpkAction::Delete && file.changed.is_none() {
        return Err(format!(
            "{} - shelf archive is missing the changed payload",
            file.depot_path
        ));
    }
    if file.action == DpkAction::Edit && file.original.is_none() {
        return Err(format!(
            "{} - shelf archive is missing the original payload required for restore",
            file.depot_path
        ));
    }
    // Changed facets contain worktree bytes. Only original facets are canonical.
    let shelved = file.changed.as_deref();
    let already_present = shelved.is_some() && current.as_deref() == shelved;
    if current.is_some() && !current_is_head && !already_present {
        return Err(local_wip_refusal(&path));
    }

    let source = file.moved_from.as_deref().map(depot_to_repo_relative);
    let moved_from = match &source {
        Some(source) => Some(preflight_move_source(
            preflight_ctx,
            symlink_guard,
            checkout_session,
            clean_session,
            &path,
            source,
        )?),
        None => None,
    };
    let source_head = match &source {
        Some(source) => preflight_ctx.head_blob(source)?,
        None => None,
    };
    let base_path = source.as_deref().unwrap_or(&path);
    let base = match &file.original {
        Some(original) => Some(Some(original.clone())),
        None => preflight_ctx.base_blob(base_path)?,
    };
    // A rename changes the content of its source. If HEAD has no source, HEAD renamed or deleted
    // the file too, and only the new path can show which.
    let moves_source = source_head.is_some();
    let compared = if moves_source {
        &source_head
    } else {
        &head_blob
    };
    let combined = combine(
        path_ref,
        checkout_session,
        clean_session,
        &Sides {
            base: base.as_ref().map(Option::as_deref),
            head: compared.as_ref().map(|(_, bytes)| bytes.as_slice()),
            shelved,
            binary: file.file_type == DpkFileType::Binary,
        },
        options.force,
    )?;
    let conflicted = combined.conflict.is_some();
    let content = match combined.content {
        Some(_) if already_present && !conflicted => current.clone(),
        content => content,
    };
    let action = if moves_source {
        "move"
    } else {
        match (&content, head_blob.is_some()) {
            (None, _) => "delete",
            (Some(_), true) => "edit",
            (Some(_), false) => "add",
        }
    };
    let unchanged = match (&content, &head_blob) {
        (None, None) => true,
        (Some(content), Some((_, head))) => {
            clean_session
                .clean_worktree_form(path_ref, content)
                .map_err(|error| error.to_string())?
                == *head
        }
        _ => false,
    };
    let opened = conflicted || moves_source || !unchanged;
    let mode_path = if moves_source { base_path } else { &path };
    let mode = match GitRepository::read_file_mode_from_tree(
        preflight_ctx.head_tree,
        Path::new(mode_path),
    )
    .map_err(|error| error.to_string())?
    {
        GitFileMode::Executable => "100755",
        _ => "100644",
    };
    let reason = match (&content, already_present && !conflicted) {
        (None, _) if current.is_none() => "already absent",
        (Some(_), true) => "shelved payload already present",
        _ => combined.reason,
    };

    Ok(PlannedFile {
        path: path.clone(),
        depot_path: file.depot_path.clone(),
        action: action.to_owned(),
        file_type: file.file_type.as_str().to_owned(),
        have_rev: if moves_source {
            source_head.map_or_else(|| "0".to_owned(), |(oid, _)| oid.to_string())
        } else {
            have_rev
        },
        outcome: match (conflicted, &content) {
            (true, _) => "conflict",
            (false, None) => "delete",
            (false, Some(_)) => "write",
        },
        content,
        snapshot_bytes: Some(current),
        reason: if preflight_ctx.conflict_paths.contains(path.as_str()) {
            format!("{reason}; existing carried conflict preserved")
        } else if file.action != DpkAction::Delete && preflight_ctx.pending_paths.contains(&path) {
            format!("{reason}; existing pending record replaced")
        } else {
            reason.to_owned()
        },
        conflict: combined.conflict,
        moved_from: moved_from.filter(|_| moves_source),
        opened,
        mode: Some(mode.to_owned()),
    })
}

/// Checks that the restore can remove the old path of a rename.
fn preflight_move_source(
    preflight_ctx: &PreflightContext<'_>,
    symlink_guard: &mut crate::workspace_paths::SymlinkAncestorGuard<'_>,
    checkout_session: &mut crate::git_engine::CheckoutWorktreeFormSession<'_>,
    clean_session: &mut crate::git_engine::WorktreeCleanSession<'_>,
    path: &str,
    source: &str,
) -> Result<MoveSource, String> {
    validate_repo_relative_path(source)?;
    symlink_guard.check(source)?;
    let folded = normalize_workspace_path(source);
    if preflight_ctx.untracked_paths.contains(&folded) {
        return Err(format!(
            "{source} - has a pending keep-local removal (untrack); submit or revert it before restoring a shelf"
        ));
    }
    let snapshot = read_current_file(&preflight_ctx.context.repo_root.join(source))?;
    // Another record of the shelf checks and writes this path.
    let reused = !case_only_rename(path, source) && preflight_ctx.written.contains(&folded);
    if let (Some(current), false) = (&snapshot, reused) {
        let clean = match preflight_ctx.head_blob(source)? {
            Some((_, head)) => {
                checkout_session
                    .worktree_form_from_bytes(Path::new(source), &head)
                    .map_err(|error| error.to_string())?
                    == *current
                    || clean_session
                        .clean_worktree_form(Path::new(source), current)
                        .map_err(|error| error.to_string())?
                        == head
            }
            None => false,
        };
        // A case-only rename that is already done has the shelved bytes at the same place.
        if !clean && !case_only_rename(path, source) {
            return Err(local_wip_refusal(source));
        }
    }
    Ok(MoveSource {
        path: source.to_owned(),
        snapshot,
        remove: !reused,
    })
}

/// Joins the shelved change with the change that HEAD got after the shelf was saved.
///
/// INVARIANT: If both sides changed the file in different ways and the lines do not merge, the
/// result is a conflict. No side is dropped without a report.
fn combine(
    path: &Path,
    checkout_session: &mut crate::git_engine::CheckoutWorktreeFormSession<'_>,
    clean_session: &mut crate::git_engine::WorktreeCleanSession<'_>,
    sides: &Sides<'_>,
    force: bool,
) -> Result<Combined, String> {
    let settled = |content: Option<&[u8]>, reason| Combined {
        content: content.map(<[u8]>::to_vec),
        reason,
        conflict: None,
    };
    if force {
        return Ok(settled(sides.shelved, "forced whole-file application"));
    }
    let clean = sides
        .shelved
        .map(|bytes| clean_session.clean_worktree_form(path, bytes))
        .transpose()
        .map_err(|error| error.to_string())?;
    let same_as_head = clean.as_deref() == sides.head;
    // An old shelf does not say what a deleted binary file or a replaced file contained.
    let base_is_head = match sides.base {
        Some(base) => base == sides.head,
        None => sides.shelved.is_none() || sides.head.is_none(),
    };
    if same_as_head || base_is_head {
        let reason = match (sides.shelved, sides.head) {
            (None, _) => "clean delete",
            (Some(_), None) => "clean add",
            (Some(_), Some(_)) => "clean write",
        };
        return Ok(settled(sides.shelved, reason));
    }

    if clean.is_some() && sides.head.is_some() && sides.base == Some(clean.as_deref()) {
        let head = sides
            .head
            .map(|bytes| checkout_session.worktree_form_from_bytes(path, bytes))
            .transpose()
            .map_err(|error| error.to_string())?;
        return Ok(settled(
            head.as_deref(),
            "the shelf did not change the content",
        ));
    }

    // All sides get the checkout form. A shelf keeps the bytes of the worktree, and a difference
    // in line endings would make each line a conflict.
    let mut form = |bytes: Option<&[u8]>| {
        bytes
            .map(|bytes| checkout_session.worktree_form_from_bytes(path, bytes))
            .transpose()
            .map_err(|error| error.to_string())
    };
    let base = form(sides.base.flatten())?;
    let head = form(sides.head)?;
    let shelved = form(clean.as_deref())?;
    let content = match (&head, &shelved) {
        // Markers would damage a binary file, so one complete side stays in the worktree.
        _ if sides.binary
            || [&base, &head]
                .into_iter()
                .flatten()
                .any(|side| side.contains(&0)) =>
        {
            sides
                .shelved
                .map(<[u8]>::to_vec)
                .or_else(|| head.clone())
                .unwrap_or_default()
        }
        (Some(head), Some(shelved)) => {
            let (bytes, conflict) =
                merge_payload(base.as_deref().unwrap_or_default(), head, shelved)?;
            if !conflict {
                return Ok(Combined {
                    content: Some(bytes),
                    reason: "three-way merge applied",
                    conflict: None,
                });
            }
            bytes
        }
        _ => marked_sides(
            head.as_deref().unwrap_or_default(),
            shelved.as_deref().unwrap_or_default(),
        ),
    };
    Ok(Combined {
        content: Some(content),
        reason: "three-way merge conflict; carried conflict will block submit",
        conflict: Some(ConflictSides {
            base,
            head,
            shelved,
        }),
    })
}

/// Shows a file that one side deleted. A line merge can hide that the file is absent.
fn marked_sides(head: &[u8], shelved: &[u8]) -> Vec<u8> {
    let mut bytes = b"<<<<<<< current\n".to_vec();
    for (side, fence) in [(head, "=======\n"), (shelved, ">>>>>>> shelf\n")] {
        bytes.extend_from_slice(side);
        if !side.is_empty() && !side.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(fence.as_bytes());
    }
    bytes
}

fn merge_payload(base: &[u8], head: &[u8], shelved: &[u8]) -> Result<(Vec<u8>, bool), String> {
    let mut ancestor = MergeFileInput::new();
    ancestor.content(base);
    let mut ours = MergeFileInput::new();
    ours.content(head);
    let mut theirs = MergeFileInput::new();
    theirs.content(shelved);
    let mut options = git2::MergeFileOptions::new();
    options
        .style_diff3(true)
        .ancestor_label("base")
        .our_label("current")
        .their_label("shelf");
    let result = git2::merge_file(&ancestor, &ours, &theirs, Some(&mut options))
        .map_err(|error| error.to_string())?;
    Ok((result.content().to_vec(), !result.is_automergeable()))
}

fn apply_plan(request: ApplyRequest<'_>) -> Result<Value, String> {
    apply_plan_with_ops(request, apply_worktree_files, consume_shelf)
}

fn apply_plan_with_ops<FApply, FConsume>(
    request: ApplyRequest<'_>,
    apply_files: FApply,
    consume: FConsume,
) -> Result<Value, String>
where
    FApply: FnOnce(&WorkspaceContext, &[PlannedFile]) -> Result<(), String>,
    FConsume: FnOnce(&WorkspacePaths, &str, &ShelfArchive) -> Result<(), String>,
{
    let ApplyRequest {
        context,
        paths,
        archive,
        plan,
        pending_before,
        conflicts_path,
        keep,
        description_override,
        created_at,
    } = request;
    let mut snapshots = plan
        .files
        .iter()
        .map(|file| {
            let path = context.repo_root.join(&file.path);
            let bytes = match &file.snapshot_bytes {
                Some(snapshot) => snapshot.clone(),
                None => read_current_file(&path)?,
            };
            Ok(FileSnapshot { bytes, path })
        })
        .collect::<Result<Vec<_>, String>>()?;
    snapshots.extend(
        plan.files
            .iter()
            .filter_map(|file| file.moved_from.as_ref())
            .filter(|source| source.remove)
            .map(|source| FileSnapshot {
                path: context.repo_root.join(&source.path),
                bytes: source.snapshot.clone(),
            }),
    );
    // A rollback removes files first, because a case-only rename has two names for one file.
    snapshots.sort_by_key(|snapshot| snapshot.bytes.is_some());
    let conflicts_before = read_optional_bytes(conflicts_path)?;
    let pending_path = context.store.pending_path();
    let pending_before_bytes = read_optional_bytes(&pending_path)?;
    let mut pending_after = pending_before.clone();
    update_pending(
        &mut pending_after,
        plan,
        archive,
        description_override,
        &timestamp_now(),
    )?;
    let mut conflict_entries =
        read_carried_conflicts(conflicts_path).map_err(|error| error.to_string())?;
    for file in &plan.files {
        let Some(sides) = &file.conflict else {
            continue;
        };
        if !conflict_entries.iter().any(|entry| entry.path == file.path) {
            let materialized = file
                .content
                .as_deref()
                .ok_or_else(|| format!("cannot prove the shelf conflict view for {}", file.path))?;
            let encode =
                |side: &Option<Vec<u8>>| side.as_deref().map(crate::conflicts::encode_base64);
            let mode = |side: &Option<Vec<u8>>| side.as_ref().and(file.mode.clone());
            let side_ref = |name: &str, kind: &str, current: bool, commit: &str| SideRef {
                r#ref: name.to_owned(),
                name: name.to_owned(),
                kind: kind.to_owned(),
                location: "local".to_owned(),
                current,
                commit: commit.to_owned(),
                extra: BTreeMap::new(),
            };
            conflict_entries.push(CarriedConflict {
                path: file.path.clone(),
                current_ref: Some(side_ref(&plan.head, "commit", true, &plan.head)),
                other_ref: Some(side_ref(&plan.shelf_id, "shelf", false, &plan.base)),
                cls: vec![plan.target_cl.clone()],
                base: encode(&sides.base),
                ours: encode(&sides.head),
                theirs: encode(&sides.shelved),
                base_mode: mode(&sides.base),
                ours_mode: mode(&sides.head),
                theirs_mode: mode(&sides.shelved),
                materialized: Some(crate::conflicts::encode_base64(materialized)),
                view_flushed: Some(false),
                created_at: created_at.to_owned(),
                origin: Some("carry".to_owned()),
                triple_hash: None,
                decisions: None,
                extra: BTreeMap::new(),
            });
        }
    }
    conflict_entries.sort_by(|left, right| left.path.cmp(&right.path));

    write_conflicts_if_changed(conflicts_path, &conflicts_before, &conflict_entries)?;
    if let Err(error) = apply_files(context, &plan.files) {
        let rollback_files_error = rollback_files(&snapshots);
        let rollback_conflicts_error = restore_optional_bytes(conflicts_path, conflicts_before);
        return Err(combine_failures(
            "worktree publication failed",
            error,
            [rollback_files_error, rollback_conflicts_error],
        ));
    }
    if plan.files.iter().any(|file| file.conflict.is_some()) {
        for entry in &mut conflict_entries {
            if plan
                .files
                .iter()
                .any(|file| file.conflict.is_some() && file.path == entry.path)
            {
                entry.view_flushed = Some(true);
            }
        }
        if let Err(error) =
            write_conflicts_if_changed(conflicts_path, &conflicts_before, &conflict_entries)
        {
            let rollback_files_error = rollback_files(&snapshots);
            let rollback_conflicts_error = restore_optional_bytes(conflicts_path, conflicts_before);
            return Err(combine_failures(
                "conflict publication failed",
                error,
                [rollback_files_error, rollback_conflicts_error],
            ));
        }
    }
    if let Err(error) =
        crate::workspace_store::WorkspaceStore::write_pending_to_path(&pending_path, &pending_after)
    {
        let rollback_files_error = rollback_files(&snapshots);
        let rollback_conflicts_error = restore_optional_bytes(conflicts_path, conflicts_before);
        let rollback_pending_error = restore_optional_bytes(&pending_path, pending_before_bytes);
        return Err(combine_failures(
            "pending publication failed",
            error.to_string(),
            [
                rollback_files_error,
                rollback_conflicts_error,
                rollback_pending_error,
            ],
        ));
    }

    let mut cleanup_error = None;
    if !keep {
        if let Err(error) = consume(paths, plan.shelf_id.as_str(), archive) {
            cleanup_error = Some(error);
        }
    }

    let mut record = serde_json::Map::new();
    record.insert("action".to_owned(), json!("restored"));
    record.insert("id".to_owned(), json!(plan.shelf_id));
    record.insert("sourceCl".to_owned(), json!(plan.source_cl));
    record.insert("targetCl".to_owned(), json!(plan.target_cl));
    record.insert("inferred".to_owned(), json!(plan.inferred));
    record.insert("kept".to_owned(), json!(keep));
    record.insert(
        "conflicts".to_owned(),
        json!(plan
            .files
            .iter()
            .filter(|file| file.conflict.is_some())
            .count()),
    );
    record.insert(
        "files".to_owned(),
        json!(plan.files.iter().map(render_file).collect::<Vec<_>>()),
    );
    if let Some(error) = cleanup_error {
        record.insert("cleanupPending".to_owned(), json!(true));
        record.insert("cleanupError".to_owned(), json!(error));
    }

    Ok(Value::Array(vec![Value::Object(record)]))
}

fn update_pending(
    pending: &mut PendingState,
    plan: &RestorePlan,
    archive: &ShelfArchive,
    description_override: Option<&str>,
    timestamp: &str,
) -> Result<(), String> {
    if pending.version != PENDING_VERSION {
        return Err(format!(
            "unsupported pending sidecar version {}; expected {PENDING_VERSION}",
            pending.version
        ));
    }
    let description = description_override
        .map(str::to_owned)
        .unwrap_or_else(|| archive.metadata.descriptions.join("\n"));
    let restored_paths = plan
        .files
        .iter()
        .flat_map(|file| {
            let source = file.moved_from.as_ref().map(|source| &source.path);
            std::iter::once(&file.path).chain(source)
        })
        .map(|path| normalize_workspace_path(path))
        .collect::<HashSet<_>>();
    for (name, other) in &mut pending.changelists {
        if name == &plan.target_cl {
            continue;
        }
        other.files.retain(|file| {
            !restored_paths.contains(&normalize_workspace_path(&file.workspace_path))
        });
    }
    let changelist = pending
        .changelists
        .entry(plan.target_cl.clone())
        .or_insert_with(|| PendingChangelist {
            description: description.clone(),
            files: Vec::new(),
            created_at: timestamp.to_owned(),
            updated_at: timestamp.to_owned(),
            blocks: None,
        });
    if description_override.is_some() || changelist.description.trim().is_empty() {
        changelist.description = description;
    }
    changelist
        .files
        .retain(|file| !restored_paths.contains(&normalize_workspace_path(&file.workspace_path)));
    for file in plan.files.iter().filter(|file| file.opened) {
        changelist.files.push(OpenedFile {
            workspace_path: file.path.clone(),
            depot_path: file.depot_path.clone(),
            action: file.action.clone(),
            file_type: file.file_type.clone(),
            have_rev: file.have_rev.clone(),
            opened_at: timestamp.to_owned(),
            auto: None,
            moved_from: file.moved_from.as_ref().map(|source| source.path.clone()),
        });
    }
    changelist.updated_at = timestamp.to_owned();
    add_provenance_blocks(changelist, &archive.metadata.provenance);
    Ok(())
}

fn add_provenance_blocks(
    changelist: &mut PendingChangelist,
    provenance: &BTreeMap<String, String>,
) {
    let Some(operations) = provenance.get("BlockedOperations") else {
        return;
    };
    for operation in operations
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let reason = provenance.get(&format!("Block{operation}Reason")).cloned();
        let blocks = changelist.blocks.get_or_insert_with(Vec::new);
        if !blocks.iter().any(|block| block.op == operation) {
            blocks.push(PendingChangelistBlock {
                op: operation.to_owned(),
                reason,
            });
        }
    }
}

fn apply_worktree_files(context: &WorkspaceContext, files: &[PlannedFile]) -> Result<(), String> {
    let mut symlink_guard = crate::workspace_paths::SymlinkAncestorGuard::new(&context.repo_root);
    // The old path of a rename goes first. It can be the same file with another case, or a folder
    // name that the new path needs.
    for source in files
        .iter()
        .filter_map(|file| file.moved_from.as_ref())
        .filter(|source| source.remove && source.snapshot.is_some())
    {
        symlink_guard.check(&source.path)?;
        let path = context.repo_root.join(&source.path);
        fs::remove_file(&path)
            .map_err(|error| format!("could not remove {}: {error}", path.display()))?;
        for parent in path.ancestors().skip(1) {
            if parent == context.repo_root || fs::remove_dir(parent).is_err() {
                break;
            }
        }
    }
    let mut symlink_guard = crate::workspace_paths::SymlinkAncestorGuard::new(&context.repo_root);
    for file in files {
        validate_repo_relative_path(&file.path)?;
        symlink_guard.check(&file.path)?;
        let path = context.repo_root.join(&file.path);
        match file.content.as_deref() {
            Some(bytes) => {
                if let Some(parent) = path.parent() {
                    if !symlink_guard.is_verified_dir(parent) {
                        fs::create_dir_all(parent).map_err(|error| {
                            format!(
                                "could not create parent directory {}: {error}",
                                parent.display()
                            )
                        })?;
                    }
                }
                fs::write(&path, bytes)
                    .map_err(|error| format!("could not write {}: {error}", path.display()))?;
            }
            None => match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!("could not delete {}: {error}", path.display()));
                }
            },
        }
    }
    Ok(())
}

fn write_conflicts_if_changed(
    path: &Path,
    _before: &Option<Vec<u8>>,
    entries: &[CarriedConflict],
) -> Result<(), String> {
    if entries.is_empty() {
        return Ok(());
    }
    crate::conflicts::write_conflict_store(path, entries.to_vec())
        .map_err(|error| error.to_string())
}

fn consume_shelf(
    paths: &WorkspacePaths,
    shelf_id: &str,
    archive: &ShelfArchive,
) -> Result<(), String> {
    let archive_path = paths.shelf_archive_path(shelf_id);
    shelf::remove_shelf_archive(paths, shelf_id).map_err(|error| error.to_string())?;
    if let Err(error) = shelf_manifest::remove_manifest_entry(paths, shelf_id) {
        let restore = shelf::write_shelf_archive(paths, shelf_id, archive);
        return Err(match restore {
            Ok(()) => format!("could not remove shelf manifest entry: {error}"),
            Err(restore_error) => format!(
                "could not remove shelf manifest entry: {error}; shelf archive recovery failed: {restore_error}"
            ),
        });
    }
    if archive_path.exists() {
        return Err("shelf archive remained after consumption".to_owned());
    }
    Ok(())
}

fn render_plan(plan: &RestorePlan, options: &RestoreOptions) -> Value {
    let explain = options.description.is_some();
    let mut preview = json!({
        "dryRun": true,
        "explain": explain,
        "force": options.force,
        "id": plan.shelf_id,
        "cl": plan.target_cl,
        "inferred": plan.inferred,
        "fileCount": plan.files.len(),
        "paths": plan.files.iter().map(|file| &file.path).collect::<Vec<_>>(),
        "plan": plan
            .files
            .iter()
            .map(|file| render_plan_file(file, &plan.target_cl, explain, options.force))
            .collect::<Vec<_>>(),
        "conflictCount": plan.files.iter().filter(|file| file.conflict.is_some()).count(),
    });
    if plan.files.is_empty() {
        preview["reason"] = json!("no files would be restored");
    }
    preview
}

fn render_plan_file(file: &PlannedFile, target_cl: &str, explain: bool, force: bool) -> Value {
    let outcome = if file.conflict.is_some() {
        "conflict"
    } else if file.action == "delete" {
        "clean-delete"
    } else {
        "clean-write"
    };
    let mut entry = json!({
        "path": file.path,
        "action": file.action,
        "outcome": outcome,
    });
    if let Some(source) = &file.moved_from {
        entry["oldPath"] = json!(source.path);
    }
    if explain {
        entry["reason"] = json!(format!(
            "planned {} {} into {}{}",
            outcome,
            file.path,
            target_cl,
            if force { " (-f whole-file)" } else { "" }
        ));
    }
    entry
}

fn render_file(file: &PlannedFile) -> Value {
    let mut value = json!({
        "path": file.path,
        "depotPath": file.depot_path,
        "action": file.action,
        "type": file.file_type,
        "haveRev": file.have_rev,
        "outcome": file.outcome,
        "reason": file.reason,
    });
    if let Some(source) = &file.moved_from {
        value["oldPath"] = json!(source.path);
    }
    value
}

fn read_current_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.file_type().is_file() => Err(format!(
            "workspace path {} is not a regular file",
            path.display()
        )),
        Ok(_) => fs::read(path)
            .map(Some)
            .map_err(|error| format!("could not read workspace file {}: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "could not inspect workspace file {}: {error}",
            path.display()
        )),
    }
}

fn read_optional_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

fn restore_optional_bytes(path: &Path, bytes: Option<Vec<u8>>) -> Result<(), String> {
    match bytes {
        Some(bytes) => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    format!(
                        "could not restore parent directory {}: {error}",
                        parent.display()
                    )
                })?;
            }
            fs::write(path, bytes)
                .map_err(|error| format!("could not restore {}: {error}", path.display()))
        }
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!(
                "could not remove {} during rollback: {error}",
                path.display()
            )),
        },
    }
}

fn rollback_files(snapshots: &[FileSnapshot]) -> Result<(), String> {
    let mut errors = Vec::new();
    for snapshot in snapshots {
        if let Err(error) = restore_optional_bytes(&snapshot.path, snapshot.bytes.clone()) {
            errors.push(error);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn combine_failures<const N: usize>(
    operation: &str,
    error: String,
    rollbacks: [Result<(), String>; N],
) -> String {
    let failures = rollbacks
        .into_iter()
        .filter_map(Result::err)
        .collect::<Vec<_>>();
    if failures.is_empty() {
        format!("{operation}: {error}")
    } else {
        format!(
            "{operation}: {error}; rollback failed: {}",
            failures.join("; ")
        )
    }
}

fn validate_repo_relative_path(path: &str) -> Result<(), String> {
    let normalized = normalize_workspace_path(path);
    if normalized.is_empty()
        || normalized == "."
        || normalized.starts_with('/')
        || normalized.contains(':')
        || normalized.contains('\0')
        || normalized
            .split('/')
            .any(|component| !crate::workspace_paths::is_safe_repo_path_component(component))
    {
        return Err(format!(
            "shelf path '{path}' must stay inside the repository"
        ));
    }
    Ok(())
}

fn local_wip_refusal(path: &str) -> String {
    format!(
        "refusing to overwrite local work in {path}; current workspace bytes differ from both HEAD and the shelved payload; move the local file aside or revert it before restoring"
    )
}

fn timestamp_now() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .unwrap_or_else(|_| "0".to_owned())
}

fn invalid(message: impl Into<String>) -> Result<RestoreOptions, ShelfRestoreError> {
    Err(ShelfRestoreError::Invalid(message.into()))
}

fn failed(error: impl fmt::Display) -> ShelfRestoreError {
    ShelfRestoreError::Failed(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{parse_options, run};
    use crate::shelf::{
        self, ShelfAction, ShelfArchive, ShelfFileRecord, ShelfFileType, ShelfMetadata,
    };
    use crate::shelf_manifest::{self, ShelfManifest, ShelfManifestEntry};
    use crate::test_support::{Required, RequiredErr};
    use crate::workspace_init::cli_workspace;
    use crate::workspace_paths::WorkspacePaths;
    use git2::{Repository, Signature};
    use std::fs;
    use std::path::Path;
    use std::path::PathBuf;

    struct RestoreRepository {
        root: PathBuf,
    }

    impl RestoreRepository {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("soda-shelf-restore-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&root).required("create restore test repository");
            let repository = Repository::init(&root).required("initialize restore test repository");
            fs::write(root.join("file.txt"), b"head\n").required("write restore test file");
            let mut index = repository.index().required("read restore test index");
            index
                .add_path(Path::new("file.txt"))
                .required("stage restore test file");
            let tree_id = index.write_tree().required("write restore test tree");
            index.write().required("persist restore test index");
            let tree = repository
                .find_tree(tree_id)
                .required("find restore test tree");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")
                .required("create restore test signature");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "restore test commit",
                    &tree,
                    &[],
                )
                .required("create restore test commit");
            Self { root }
        }
    }

    impl Drop for RestoreRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).required("remove restore test repository");
        }
    }

    fn install_restore_shelf(root: &Path, shelf_id: &str) -> (Vec<u8>, Vec<u8>) {
        let paths = WorkspacePaths::from_repo_root(root);
        let archive = ShelfArchive::new(
            ShelfMetadata::new(
                "perforce:1666",
                "marcus",
                "client",
                1_758_000_000,
                vec!["restore description".to_owned()],
            ),
            vec![ShelfFileRecord::new(
                ShelfAction::Edit,
                ShelfFileType::Text,
                "//depot/file.txt",
                Some(b"shelved\n".to_vec()),
                Some(b"head\n".to_vec()),
            )],
        );
        shelf::write_shelf_archive(&paths, shelf_id, &archive)
            .required("write restore test shelf archive");
        let mut manifest = ShelfManifest::default();
        manifest.shelves.insert(
            shelf_id.to_owned(),
            ShelfManifestEntry {
                id: shelf_id.to_owned(),
                source_cl: "source".to_owned(),
                name: "restore shelf".to_owned(),
                timestamp: "seed".to_owned(),
                extra: Default::default(),
            },
        );
        shelf_manifest::write_manifest(&paths, &manifest)
            .required("write restore test shelf manifest");
        (
            fs::read(paths.shelf_archive_path(shelf_id))
                .required("read restore test shelf archive"),
            fs::read(paths.shelf_manifest_path()).required("read restore test shelf manifest"),
        )
    }

    #[test]
    fn shelf_restore_options_accept_all_supported_flags() {
        let options = parse_options(&[
            "s-0123456789".to_owned(),
            "-c".to_owned(),
            "feature".to_owned(),
            "-p".to_owned(),
            "-n".to_owned(),
            "-d".to_owned(),
            "restore".to_owned(),
            "-f".to_owned(),
        ])
        .required("restore options should parse");
        assert_eq!(options.shelf_id.as_deref(), Some("s-0123456789"));
        assert_eq!(options.target_cl.as_deref(), Some("feature"));
        assert_eq!(options.description.as_deref(), Some("restore"));
        assert!(options.keep);
        assert!(options.dry_run);
        assert!(options.force);
    }

    #[test]
    fn shelf_restore_options_reject_duplicate_and_unknown_flags() {
        assert!(parse_options(&["-p".to_owned(), "-p".to_owned()]).is_err());
        assert!(parse_options(&["--unknown".to_owned()]).is_err());
        assert!(parse_options(&["s-0123456789".to_owned(), "other".to_owned()]).is_err());
    }

    #[test]
    fn merge_payload_reports_conflicting_whole_file_changes() {
        let (bytes, conflict) = super::merge_payload(b"base\n", b"head\n", b"shelved\n")
            .required("merge should complete");
        assert!(conflict);
        assert_eq!(
            String::from_utf8_lossy(&bytes),
            "<<<<<<< current\nhead\n||||||| base\nbase\n=======\nshelved\n>>>>>>> shelf\n"
        );
    }

    #[test]
    fn shelf_restore_refusal_keep_and_default_consumption_retain_expected_artifacts() {
        let repository = RestoreRepository::new();
        let root = repository.root.as_path();
        let shelf_id = "s-0123456789";
        cli_workspace(root, "seed").required("initialize restore test workspace");
        let (archive_before, manifest_before) = install_restore_shelf(root, shelf_id);
        let paths = WorkspacePaths::from_repo_root(root);

        fs::write(root.join("file.txt"), b"local work\n").required("write local restore work");
        let refusal =
            run(&[shelf_id.to_owned()], root).required_err("restore should refuse local work");
        assert!(
            refusal
                .to_string()
                .contains("refusing to overwrite local work"),
            "unexpected restore refusal: {refusal}"
        );
        assert_eq!(
            fs::read(paths.shelf_archive_path(shelf_id))
                .required("read archive after refused restore"),
            archive_before
        );
        assert_eq!(
            fs::read(paths.shelf_manifest_path()).required("read manifest after refused restore"),
            manifest_before
        );
        assert_eq!(
            fs::read(root.join("file.txt")).required("read file after refused restore"),
            b"local work\n"
        );

        fs::write(root.join("file.txt"), b"head\n").required("restore clean test file");
        let kept = run(&[shelf_id.to_owned(), "-p".to_owned()], root)
            .required("keep restore should succeed");
        assert_eq!(kept[0]["kept"], true);
        assert_eq!(
            fs::read(root.join("file.txt")).required("read file after kept restore"),
            b"shelved\n"
        );
        assert_eq!(
            fs::read(paths.shelf_archive_path(shelf_id))
                .required("read archive after kept restore"),
            archive_before
        );
        assert_eq!(
            fs::read(paths.shelf_manifest_path()).required("read manifest after kept restore"),
            manifest_before
        );

        let restored = run(&[], root).required("default restore should succeed");
        assert_eq!(restored[0]["kept"], false);
        assert_eq!(
            [
                restored[0]["files"][0]["outcome"].as_str(),
                restored[0]["files"][0]["reason"].as_str(),
            ],
            [
                Some("write"),
                Some("shelved payload already present; existing pending record replaced"),
            ]
        );
        assert_eq!(
            fs::read(root.join("file.txt")).required("read file after default restore"),
            b"shelved\n"
        );
        assert!(!paths.shelf_archive_path(shelf_id).exists());
        let manifest =
            shelf_manifest::read_manifest(&paths).required("read manifest after default restore");
        assert!(!manifest.shelves.contains_key(shelf_id));
        let pending = cli_workspace(root, "verify")
            .required("reopen restore test workspace")
            .store
            .read("verify")
            .required("read pending after default restore");
        assert_eq!(
            pending
                .changelists
                .get("default")
                .required("read default changelist")
                .files
                .iter()
                .map(|file| file.workspace_path.as_str())
                .collect::<Vec<_>>(),
            vec!["file.txt"]
        );
    }

    #[test]
    fn shelf_restore_contends_on_repo_shelves_lock() {
        let repository = RestoreRepository::new();
        let root = repository.root.as_path();
        let shelf_id = "s-0123456789";
        cli_workspace(root, "seed").required("initialize restore test workspace");
        install_restore_shelf(root, shelf_id);
        let paths = WorkspacePaths::from_repo_root(root);
        let fast = crate::locks::LockOptions::default()
            .with_max_retries(0)
            .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);
        let mut held = crate::locks::acquire_resource(
            &crate::locks::LockResource::repo_shelves(paths.root()),
            fast.clone(),
        )
        .required("hold repo shelves lock");
        let error =
            super::run_with_lock_options(&[shelf_id.to_owned(), "-p".to_owned()], root, fast)
                .required_err("shelf restore must contend on repo shelves lock");
        assert!(matches!(error, super::ShelfRestoreError::Failed(_)));
        held.release().required("release repo shelves lock");
    }

    #[test]
    fn shelf_restore_rolls_back_conflicts_when_worktree_publication_fails() {
        let repository = RestoreRepository::new();
        let root = repository.root.as_path();
        let shelf_id = "s-conflict11";
        let context = cli_workspace(root, "seed").required("initialize restore test workspace");
        let paths = WorkspacePaths::from_repo_root(root);
        let conflicts_path = paths.conflicts_path(&context.worktree);
        let pending_before = context.store.read("seed").required("read pending before");
        let archive = ShelfArchive::new(
            ShelfMetadata::new(
                "perforce:1666",
                "marcusm",
                "client",
                1_758_000_000,
                vec!["conflict shelf".to_owned()],
            ),
            vec![ShelfFileRecord::new(
                ShelfAction::Edit,
                ShelfFileType::Text,
                "//depot/file.txt",
                Some(b"b\n".to_vec()),
                Some(b"base\n".to_vec()),
            )],
        );
        let plan = super::RestorePlan {
            shelf_id: shelf_id.to_owned(),
            source_cl: "default".to_owned(),
            target_cl: "default".to_owned(),
            inferred: false,
            head: "a".repeat(40),
            base: "b".repeat(40),
            files: vec![super::PlannedFile {
                path: "file.txt".to_owned(),
                depot_path: "//depot/file.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0000000".to_owned(),
                snapshot_bytes: None,
                outcome: "conflict",
                reason: "three-way conflict".to_owned(),
                conflict: Some(super::ConflictSides {
                    base: Some(b"base\n".to_vec()),
                    head: Some(b"a\n".to_vec()),
                    shelved: Some(b"b\n".to_vec()),
                }),
                moved_from: None,
                opened: true,
                mode: Some("100644".to_owned()),
                content: Some(b"<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n".to_vec()),
            }],
        };
        let error = super::apply_plan_with_ops(
            super::ApplyRequest {
                context: &context,
                paths: &paths,
                plan: &plan,
                archive: &archive,
                pending_before,
                conflicts_path: &conflicts_path,
                keep: true,
                description_override: None,
                created_at: "2026-09-12T00:00:00Z",
            },
            |_ctx, _files| Err("injected worktree write failure".to_owned()),
            |_paths, _id, _archive| Ok(()),
        )
        .required_err("worktree publication failure must return error");
        assert!(error.contains("injected worktree write failure"));
        assert!(
            !conflicts_path.exists(),
            "conflicts.json written before worktree publication must be rolled back on failure"
        );
    }

    #[test]
    fn shelf_restore_post_commit_consume_failure_returns_ok_with_cleanup_pending() {
        let repository = RestoreRepository::new();
        let root = repository.root.as_path();
        let shelf_id = "s-cleanup22";
        let context = cli_workspace(root, "seed").required("initialize restore test workspace");
        let paths = WorkspacePaths::from_repo_root(root);
        let conflicts_path = paths.conflicts_path(&context.worktree);
        let pending_before = context.store.read("seed").required("read pending before");
        let archive = ShelfArchive::new(
            ShelfMetadata::new(
                "perforce:1666",
                "marcusm",
                "client",
                1_758_000_000,
                vec!["clean shelf".to_owned()],
            ),
            vec![ShelfFileRecord::new(
                ShelfAction::Edit,
                ShelfFileType::Text,
                "//depot/file.txt",
                Some(b"restored-after-commit\n".to_vec()),
                Some(b"head\n".to_vec()),
            )],
        );
        let plan = super::RestorePlan {
            shelf_id: shelf_id.to_owned(),
            source_cl: "default".to_owned(),
            target_cl: "default".to_owned(),
            inferred: false,
            head: "a".repeat(40),
            base: "b".repeat(40),
            files: vec![super::PlannedFile {
                path: "file.txt".to_owned(),
                depot_path: "//depot/file.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: "0000000".to_owned(),
                snapshot_bytes: None,
                outcome: "write",
                reason: "clean apply".to_owned(),
                conflict: None,
                moved_from: None,
                opened: true,
                mode: Some("100644".to_owned()),
                content: Some(b"restored-after-commit\n".to_vec()),
            }],
        };
        let receipt = super::apply_plan_with_ops(
            super::ApplyRequest {
                context: &context,
                paths: &paths,
                plan: &plan,
                archive: &archive,
                pending_before,
                conflicts_path: &conflicts_path,
                keep: false,
                description_override: None,
                created_at: "2026-09-12T00:00:00Z",
            },
            super::apply_worktree_files,
            |_paths, _id, _archive| Err("injected shelf consume failure".to_owned()),
        )
        .required("post-commit shelf cleanup failure must still return committed receipt");
        assert_eq!(receipt[0]["action"], "restored");
        assert_eq!(receipt[0]["cleanupPending"], true);
        assert!(receipt[0]["cleanupError"]
            .as_str()
            .required("cleanupError string")
            .contains("injected shelf consume failure"));
        assert_eq!(
            fs::read(root.join("file.txt")).required("read committed file"),
            b"restored-after-commit\n"
        );
    }

    #[test]
    fn shelf_validate_repo_relative_path_rejects_vcs_metadata_and_unsafe_paths() {
        for unsafe_path in [
            ".git/hooks/pre-commit",
            ".GIT/config",
            ".git./config",
            "sub/.git/config",
            "GIT~1/config",
            ".sd/config.json",
            ".SD/config.json",
            "SD~1/config.json",
            "C:/Windows/win.ini",
            "foo\0bar.txt",
        ] {
            assert!(
                super::validate_repo_relative_path(unsafe_path).is_err(),
                "expected shelf path {unsafe_path:?} to be rejected"
            );
        }
    }
}

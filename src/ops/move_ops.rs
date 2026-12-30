use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use git2::Oid;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::sidecar::{OpenedFile, PendingChangelist, PendingState};
use crate::workspace::classify_workspace_file;
use crate::workspace::{
    normalize_workspace_path, normalize_workspace_path_preserving_case,
    same_workspace_path_for_case_mode, validate_changelist_name,
};
use crate::workspace_init::WorkspaceContext;

const DEFAULT_CHANGELIST: &str = "default";
const USAGE: &str = "usage: move [-f] [-n] [-c <changelist>] <source...> <destination>";

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MoveOptions {
    pub force: bool,
    pub dry_run: bool,
    pub changelist: Option<String>,
    pub sources: Vec<String>,
    pub destination: String,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PlannedFileMove {
    pub from: String,
    pub to: String,
    pub case_only: bool,
    pub already_renamed_on_disk: bool,
    pub overwrites_existing: bool,
    pub overwrite_actual_to: Option<String>,
    pub disk_from: String,
    pub origin_head_path: Option<String>,
    pub target_changelists: Vec<String>,
    pub resulting_action: String,
    pub via_dir_rename: bool,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PlannedDirRename {
    pub from_actual: String,
    pub to: String,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct MovePlan {
    pub files: Vec<PlannedFileMove>,
    pub dir_renames: Vec<PlannedDirRename>,
    pub cleanup_dirs: Vec<String>,
    pub empty_dir_moves: Vec<(String, String)>,
}

#[derive(Debug)]
pub enum MoveError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for MoveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for MoveError {}

pub fn parse_args(args: &[String]) -> Result<MoveOptions, MoveError> {
    let mut force = false;
    let mut dry_run = false;
    let mut changelist = None;
    let mut positionals = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-f" => force = true,
            "-n" => dry_run = true,
            "-c" => {
                let Some(value) = iter.next() else {
                    return Err(MoveError::Invalid(USAGE.to_owned()));
                };
                changelist = Some(value.clone());
            }
            "--" => {
                positionals.extend(iter.cloned());
                break;
            }
            flag if flag.starts_with('-') => {
                return Err(MoveError::Invalid(USAGE.to_owned()));
            }
            _ => positionals.push(arg.clone()),
        }
    }
    if positionals.len() < 2 {
        return Err(MoveError::Invalid(USAGE.to_owned()));
    }
    if let Some(cl) = &changelist {
        validate_changelist_name(cl).map_err(|error| MoveError::Invalid(error.to_string()))?;
    }
    let destination = positionals.pop().unwrap_or_default();
    Ok(MoveOptions {
        force,
        dry_run,
        changelist,
        sources: positionals,
        destination,
    })
}

pub fn plan_moves(
    context: &WorkspaceContext,
    state: &PendingState,
    options: &MoveOptions,
) -> Result<MovePlan, MoveError> {
    let _sample = crate::perf::sample("move:plan");
    let canonical_root = fs::canonicalize(&context.repo_root).map_err(|error| {
        MoveError::Failed(format!("could not resolve repository root: {error}"))
    })?;
    let head = context
        .repository
        .optional_head_commit()
        .map_err(|error| MoveError::Failed(error.to_string()))?;
    let head_paths: BTreeSet<String> = match head {
        Some(head_oid) => context
            .repository
            .list_tree(head_oid)
            .map_err(|error| MoveError::Failed(error.to_string()))?
            .into_iter()
            .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
            .map(|entry| entry.path)
            .collect(),
        None => BTreeSet::new(),
    };
    let mut head_by_folded: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in &head_paths {
        head_by_folded
            .entry(normalize_workspace_path(path))
            .or_default()
            .push(path.clone());
    }

    let worktree_status = context
        .repository
        .worktree_status()
        .map_err(|error| MoveError::Failed(error.to_string()))?;

    let (dst_rel, dst_trailing_slash) =
        normalize_repo_rel(&context.repo_root, &options.destination)?;
    let dst_abs = context.repo_root.join(&dst_rel);
    let dst_is_dir = dst_abs.is_dir();

    if options.sources.len() > 1 && !dst_is_dir {
        return Err(MoveError::Invalid(format!(
            "destination '{dst_rel}' must be an existing directory when moving multiple sources"
        )));
    }
    if dst_trailing_slash && !dst_is_dir {
        return Err(MoveError::Invalid(format!(
            "destination directory '{dst_rel}' does not exist"
        )));
    }

    let mut raw_pairs: Vec<(String, String, bool)> = Vec::new();
    let mut dir_renames = Vec::new();
    let mut cleanup_dirs = Vec::new();
    let mut empty_dir_moves = Vec::new();

    for raw_source in &options.sources {
        let (src_rel, _) = normalize_repo_rel(&context.repo_root, raw_source)?;
        let src_abs = context.repo_root.join(&src_rel);
        let single_source = options.sources.len() == 1;
        let same_folded_root =
            single_source && same_workspace_path_for_case_mode(&src_rel, &dst_rel, true);

        let head_has_src_dir = has_prefix_in_set(&head_paths, &src_rel);
        let pending_has_src_dir = has_prefix_in_pending(state, &context.repo_root, &src_rel);
        let src_is_dir = src_abs.is_dir()
            || (same_folded_root && dst_is_dir && (head_has_src_dir || pending_has_src_dir));

        if src_is_dir {
            let target_dir = if same_folded_root {
                if src_rel == dst_rel {
                    return Err(MoveError::Invalid(format!(
                        "source and destination are the same path: {src_rel}"
                    )));
                }
                dst_rel.clone()
            } else if dst_is_dir {
                if is_descendant_path(&dst_rel, &src_rel) {
                    return Err(MoveError::Invalid(format!(
                        "cannot move directory '{src_rel}' into itself"
                    )));
                }
                let basename = path_basename(&src_rel)?;
                format!("{dst_rel}/{basename}")
            } else {
                if dst_abs.exists() && !dst_abs.is_dir() {
                    return Err(MoveError::Invalid(format!(
                        "cannot overwrite file '{dst_rel}' with directory '{src_rel}'"
                    )));
                }
                if is_descendant_path(&dst_rel, &src_rel) {
                    return Err(MoveError::Invalid(format!(
                        "cannot move directory '{src_rel}' into itself"
                    )));
                }
                dst_rel.clone()
            };

            let dir_case_only = same_workspace_path_for_case_mode(&src_rel, &target_dir, true);
            let actual_dir = match exact_disk_rel(&context.repo_root, &canonical_root, &src_rel)? {
                Some(actual) => Some(actual),
                None if dir_case_only => {
                    exact_disk_rel(&context.repo_root, &canonical_root, &target_dir)?
                }
                None => None,
            };
            let dir_already_renamed = dir_case_only
                && actual_dir
                    .as_deref()
                    .is_some_and(|actual| actual == target_dir);
            if dir_case_only && !dir_already_renamed {
                let from_actual = actual_dir.clone().ok_or_else(|| {
                    MoveError::Invalid(format!("source does not exist: {src_rel}"))
                })?;
                dir_renames.push(PlannedDirRename {
                    from_actual,
                    to: target_dir.clone(),
                });
            }

            let walk_root_rel = if dir_already_renamed {
                target_dir.clone()
            } else {
                actual_dir.unwrap_or_else(|| src_rel.clone())
            };
            let disk_files =
                collect_disk_files(&context.repo_root, &canonical_root, &walk_root_rel)?;
            if disk_files.is_empty() {
                if !dir_case_only {
                    empty_dir_moves.push((src_rel.clone(), target_dir.clone()));
                }
                continue;
            }
            for disk_file in disk_files {
                let suffix = strip_prefix_folded(&disk_file, &walk_root_rel).ok_or_else(|| {
                    MoveError::Failed(format!(
                        "could not compute relative path for '{disk_file}' under '{walk_root_rel}'"
                    ))
                })?;
                let logical_from = format!("{src_rel}/{suffix}");
                let logical_to = format!("{target_dir}/{suffix}");
                raw_pairs.push((logical_from, logical_to, dir_case_only));
            }
            if !dir_case_only {
                cleanup_dirs.push(src_rel);
            }
        } else {
            let target_file = if !same_folded_root && dst_is_dir {
                let basename = path_basename(&src_rel)?;
                format!("{dst_rel}/{basename}")
            } else {
                dst_rel.clone()
            };
            raw_pairs.push((src_rel, target_file, false));
        }
    }

    let mut moving_from_folded = BTreeSet::new();
    for (from, _, _) in &raw_pairs {
        moving_from_folded.insert(normalize_workspace_path(from));
    }

    let mut seen_destinations_folded = BTreeSet::new();
    let mut planned = Vec::with_capacity(raw_pairs.len());

    for (raw_from, to, via_dir_rename) in raw_pairs {
        let to_folded = normalize_workspace_path(&to);
        let case_only = same_workspace_path_for_case_mode(&raw_from, &to, true);

        if !seen_destinations_folded.insert(to_folded.clone()) {
            return Err(MoveError::Invalid(format!(
                "duplicate destination path: {to}"
            )));
        }

        // Resolve canonical source path against HEAD / pending / disk when not case-only.
        let from = if case_only {
            raw_from.clone()
        } else {
            resolve_canonical_source(
                &context.repo_root,
                &canonical_root,
                &raw_from,
                &head_paths,
                &head_by_folded,
                state,
            )?
        };

        if from == to {
            return Err(MoveError::Invalid(format!(
                "source and destination are the same path: {from}"
            )));
        }

        // Reject staged index changes on source or destination.
        for candidate in [&from, &to] {
            let candidate_folded = normalize_workspace_path(candidate);
            if worktree_status.iter().any(|entry| {
                normalize_workspace_path(&entry.path) == candidate_folded
                    && (!entry.staged.is_empty() || entry.conflicted)
            }) {
                return Err(MoveError::Invalid(format!(
                    "{candidate} has staged or conflicted changes in the git index"
                )));
            }
        }

        let actual_disk_from = match exact_disk_rel(&context.repo_root, &canonical_root, &from)? {
            Some(actual) => Some(actual),
            None if case_only => exact_disk_rel(&context.repo_root, &canonical_root, &to)?,
            None => None,
        };
        let from_is_tracked_exact = head_paths.contains(&from);
        let existing_entries =
            find_opened_entries_for_source(state, &context.repo_root, &from, case_only);

        let (already_renamed_on_disk, disk_from) = if case_only {
            let Some(actual) = actual_disk_from else {
                return Err(MoveError::Invalid(format!("source does not exist: {from}")));
            };
            if !context.repo_root.join(&actual).is_file() {
                return Err(MoveError::Invalid(format!("source is not a file: {from}")));
            }
            if actual == to {
                if !from_is_tracked_exact && existing_entries.is_empty() {
                    return Err(MoveError::Invalid(format!(
                        "path '{to}' already has that casing in HEAD and on disk"
                    )));
                }
                (true, actual)
            } else {
                (false, actual)
            }
        } else {
            let Some(actual) = actual_disk_from else {
                return Err(MoveError::Invalid(format!("source does not exist: {from}")));
            };
            if !context.repo_root.join(&actual).is_file() {
                return Err(MoveError::Invalid(format!("source is not a file: {from}")));
            }
            (false, actual)
        };

        let mut overwrites_existing = false;
        let mut overwrite_actual_to = None;
        if !case_only {
            let to_abs = context.repo_root.join(&to);
            if to_abs.is_dir() {
                return Err(MoveError::Invalid(format!(
                    "cannot overwrite directory '{to}' with file '{from}'"
                )));
            }
            if let Some(actual_to) = exact_disk_rel(&context.repo_root, &canonical_root, &to)? {
                if actual_to != to && !options.force {
                    return Err(MoveError::Invalid(format!(
                        "destination '{to}' collides in case with existing path '{actual_to}'"
                    )));
                }
                if !options.force {
                    return Err(MoveError::Invalid(format!(
                        "destination already exists: {to} (use -f to overwrite)"
                    )));
                }
                overwrites_existing = true;
                overwrite_actual_to = Some(actual_to);
            }
            if let Some(siblings) = head_by_folded.get(&to_folded) {
                for sibling in siblings {
                    if sibling != &to
                        && !moving_from_folded.contains(&normalize_workspace_path(sibling))
                        && !options.force
                    {
                        return Err(MoveError::Invalid(format!(
                            "destination '{to}' collides in case with tracked path '{sibling}'"
                        )));
                    }
                }
            }
        }

        let origin_head_path = existing_entries
            .iter()
            .find_map(|(_, file)| file.moved_from.clone())
            .or_else(|| from_is_tracked_exact.then(|| from.clone()));

        let target_changelists = if let Some(cl) = &options.changelist {
            vec![cl.clone()]
        } else if !existing_entries.is_empty() {
            let mut cls = BTreeSet::new();
            for (cl, _) in &existing_entries {
                cls.insert(cl.clone());
            }
            cls.into_iter().collect()
        } else {
            vec![DEFAULT_CHANGELIST.to_owned()]
        };

        let resulting_action = match &origin_head_path {
            Some(origin) if origin == &to => {
                // Moved back to original HEAD path: compare disk bytes with HEAD bytes.
                let disk_bytes = fs::read(context.repo_root.join(&disk_from)).map_err(|error| {
                    MoveError::Failed(format!("could not read '{disk_from}': {error}"))
                })?;
                let head_bytes = context
                    .repository
                    .read_head_worktree_form(origin)
                    .map_err(|error| MoveError::Failed(error.to_string()))?;
                if head_bytes.as_deref() == Some(disk_bytes.as_slice()) {
                    "clean".to_owned()
                } else {
                    "edit".to_owned()
                }
            }
            Some(_) => "move".to_owned(),
            None => "add".to_owned(),
        };

        planned.push(PlannedFileMove {
            from,
            to,
            case_only,
            already_renamed_on_disk,
            overwrites_existing,
            overwrite_actual_to,
            disk_from,
            origin_head_path,
            target_changelists,
            resulting_action,
            via_dir_rename,
        });
    }

    Ok(MovePlan {
        files: planned,
        dir_renames,
        cleanup_dirs,
        empty_dir_moves,
    })
}

pub fn snapshot_paths(plan: &MovePlan) -> Vec<String> {
    let mut paths = BTreeSet::new();
    for item in &plan.files {
        paths.insert(item.from.clone());
        paths.insert(item.to.clone());
        paths.insert(item.disk_from.clone());
        if let Some(actual_to) = &item.overwrite_actual_to {
            paths.insert(actual_to.clone());
        }
    }
    paths.into_iter().collect()
}

struct StagedOverwriteBackup {
    original_path: PathBuf,
    temp_path: PathBuf,
}

struct PerformedFileMove {
    from: PathBuf,
    to: PathBuf,
    case_only: bool,
    backup: Option<StagedOverwriteBackup>,
}

/// Holds staged disk moves and sibling overwrite backups until `apply_pending_moves` commits.
/// Call `commit()` after metadata commit succeeds, or `rollback()` to restore files on failure.
pub struct DiskMoveTransaction {
    repo_root: PathBuf,
    performed_dir_renames: Vec<(PathBuf, PathBuf)>,
    performed_file_moves: Vec<PerformedFileMove>,
    cleanup_dirs: Vec<String>,
}

impl DiskMoveTransaction {
    /// Finalizes disk moves after pending metadata commit succeeds: removes staged overwrite
    /// backups and prunes empty source directories.
    pub fn commit(self) {
        for item in &self.performed_file_moves {
            if let Some(backup) = &item.backup {
                let _ = fs::remove_file(&backup.temp_path);
            }
        }
        for dir in &self.cleanup_dirs {
            remove_empty_dirs_under(&self.repo_root, &self.repo_root.join(dir));
        }
    }

    /// Reverses every performed file move, restores sibling overwrite backups, and reverses
    /// directory renames. Returns `Err(errors)` if any step could not be restored cleanly.
    pub fn rollback(self) -> Result<(), Vec<String>> {
        rollback_disk_moves(&self.performed_file_moves, &self.performed_dir_renames)
    }
}

pub struct DiskMoveFailure {
    pub error: MoveError,
    pub rollback_errors: Vec<String>,
}

pub fn execute_disk_moves(
    repo_root: &Path,
    plan: &MovePlan,
) -> Result<DiskMoveTransaction, DiskMoveFailure> {
    let _sample = crate::perf::sample("move:rename-files");
    let mut performed_dir_renames: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut performed_file_moves: Vec<PerformedFileMove> = Vec::new();

    for dir_rename in &plan.dir_renames {
        let from_abs = repo_root.join(&dir_rename.from_actual);
        let to_abs = repo_root.join(&dir_rename.to);
        if let Err(error) = two_step_rename(&from_abs, &to_abs) {
            let rollback_errors =
                rollback_disk_moves(&performed_file_moves, &performed_dir_renames)
                    .err()
                    .unwrap_or_default();
            return Err(DiskMoveFailure {
                error,
                rollback_errors,
            });
        }
        performed_dir_renames.push((from_abs, to_abs));
    }

    for (from_dir, to_dir) in &plan.empty_dir_moves {
        let from_abs = repo_root.join(from_dir);
        let to_abs = repo_root.join(to_dir);
        if let Some(parent) = to_abs.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                let rollback_errors =
                    rollback_disk_moves(&performed_file_moves, &performed_dir_renames)
                        .err()
                        .unwrap_or_default();
                return Err(DiskMoveFailure {
                    error: MoveError::Failed(format!(
                        "could not create directory {}: {error}",
                        parent.display()
                    )),
                    rollback_errors,
                });
            }
        }
        if let Err(error) = fs::rename(&from_abs, &to_abs) {
            let rollback_errors =
                rollback_disk_moves(&performed_file_moves, &performed_dir_renames)
                    .err()
                    .unwrap_or_default();
            return Err(DiskMoveFailure {
                error: MoveError::Failed(format!(
                    "could not move directory '{}' to '{}': {error}",
                    from_dir, to_dir
                )),
                rollback_errors,
            });
        }
        performed_dir_renames.push((from_abs, to_abs));
    }

    for item in &plan.files {
        if item.via_dir_rename || item.already_renamed_on_disk {
            continue;
        }
        let from_abs = repo_root.join(&item.disk_from);
        let to_abs = repo_root.join(&item.to);
        if item.case_only {
            if let Err(error) = two_step_rename(&from_abs, &to_abs) {
                let rollback_errors =
                    rollback_disk_moves(&performed_file_moves, &performed_dir_renames)
                        .err()
                        .unwrap_or_default();
                return Err(DiskMoveFailure {
                    error,
                    rollback_errors,
                });
            }
            performed_file_moves.push(PerformedFileMove {
                from: from_abs,
                to: to_abs,
                case_only: true,
                backup: None,
            });
        } else {
            if let Some(parent) = to_abs.parent() {
                if let Err(error) = fs::create_dir_all(parent) {
                    let rollback_errors =
                        rollback_disk_moves(&performed_file_moves, &performed_dir_renames)
                            .err()
                            .unwrap_or_default();
                    return Err(DiskMoveFailure {
                        error: MoveError::Failed(format!(
                            "could not create directory {}: {error}",
                            parent.display()
                        )),
                        rollback_errors,
                    });
                }
            }
            let backup = if item.overwrites_existing {
                let overwrite_abs =
                    repo_root.join(item.overwrite_actual_to.as_deref().unwrap_or(&item.to));
                if overwrite_abs.exists() {
                    let parent = overwrite_abs.parent().unwrap_or_else(|| Path::new("."));
                    let temp_path = parent.join(format!(".sd-move-backup-{}", Uuid::new_v4()));
                    if let Err(error) = fs::rename(&overwrite_abs, &temp_path) {
                        let rollback_errors =
                            rollback_disk_moves(&performed_file_moves, &performed_dir_renames)
                                .err()
                                .unwrap_or_default();
                        return Err(DiskMoveFailure {
                            error: MoveError::Failed(format!(
                                "could not stage backup of destination '{}' before overwrite: {error}",
                                item.to
                            )),
                            rollback_errors,
                        });
                    }
                    Some(StagedOverwriteBackup {
                        original_path: overwrite_abs,
                        temp_path,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            if let Err(error) = fs::rename(&from_abs, &to_abs) {
                let mut rollback_errors = Vec::new();
                if let Some(staged) = backup {
                    if let Err(restore_err) = fs::rename(&staged.temp_path, &staged.original_path) {
                        rollback_errors.push(format!(
                            "restore backup '{}' -> '{}': {restore_err}",
                            staged.temp_path.display(),
                            staged.original_path.display()
                        ));
                    }
                }
                if let Err(mut prior_errors) =
                    rollback_disk_moves(&performed_file_moves, &performed_dir_renames)
                {
                    rollback_errors.append(&mut prior_errors);
                }
                return Err(DiskMoveFailure {
                    error: MoveError::Failed(format!(
                        "could not move '{}' to '{}': {error}",
                        item.from, item.to
                    )),
                    rollback_errors,
                });
            }
            performed_file_moves.push(PerformedFileMove {
                from: from_abs,
                to: to_abs,
                case_only: false,
                backup,
            });
        }
    }

    Ok(DiskMoveTransaction {
        repo_root: repo_root.to_path_buf(),
        performed_dir_renames,
        performed_file_moves,
        cleanup_dirs: plan.cleanup_dirs.clone(),
    })
}

pub fn apply_pending_moves(
    context: &WorkspaceContext,
    plan: &MovePlan,
    options: &MoveOptions,
    timestamp: &str,
) -> Result<PendingState, MoveError> {
    let _sample = crate::perf::sample("move:update-pending");
    let head = context
        .repository
        .optional_head_commit()
        .map_err(|error| MoveError::Failed(error.to_string()))?;

    let mut head_oids: BTreeMap<String, Oid> = BTreeMap::new();
    if let Some(head_oid) = head {
        for item in &plan.files {
            if let Some(origin) = &item.origin_head_path {
                if let Some(blob_oid) = context
                    .repository
                    .lookup_blob_at(head_oid, Path::new(origin))
                    .map_err(|error| MoveError::Failed(error.to_string()))?
                {
                    head_oids.insert(origin.clone(), blob_oid);
                }
            }
        }
    }

    let mut file_types: BTreeMap<String, String> = BTreeMap::new();
    for item in &plan.files {
        if item.resulting_action != "clean" {
            let file_type = classify_workspace_file(context.repo_root.join(&item.to))
                .map_err(|error| MoveError::Failed(error.to_string()))?;
            file_types.insert(item.to.clone(), file_type.as_str().to_owned());
        }
    }

    let repo_root = context.repo_root.clone();
    let explicit_cl = options.changelist.clone();
    let files = plan.files.clone();
    let ts = timestamp.to_owned();

    context
        .store
        .with_pending_lock(timestamp, move |state| {
            if let Some(target_cl) = &explicit_cl {
                state
                    .changelists
                    .entry(target_cl.clone())
                    .or_insert_with(|| PendingChangelist {
                        description: String::new(),
                        files: Vec::new(),
                        created_at: ts.clone(),
                        updated_at: ts.clone(),
                        blocks: None,
                    });
            }

            let mut touched_cls = BTreeSet::new();

            // Remove old entries for `from` (and overwritten `to`) from all changelists.
            // WHY: One pass for the whole plan keeps a move of many opened files linear.
            let mut removed_folded = HashSet::new();
            let mut removed_exact = HashSet::new();
            for item in &files {
                if item.case_only {
                    removed_exact.insert(item.from.as_str());
                    removed_exact.insert(item.to.as_str());
                } else {
                    removed_folded.insert(normalize_workspace_path(&item.from));
                }
                if item.overwrites_existing {
                    removed_folded.insert(normalize_workspace_path(&item.to));
                }
            }
            for (cl_name, cl) in &mut state.changelists {
                let before_len = cl.files.len();
                cl.files.retain(|file| {
                    let rel = pending_rel(&repo_root, &file.workspace_path);
                    !removed_exact.contains(rel.as_str())
                        && !removed_folded.contains(&normalize_workspace_path(&rel))
                });
                if cl.files.len() != before_len {
                    touched_cls.insert(cl_name.clone());
                }
            }

            for item in &files {
                let old_depot = format!("//depot/{}", item.from);
                let new_depot = format!("//depot/{}", item.to);

                // Transfer or drop chunk ownership.
                if let Some(chunk_ownership) = state.chunk_ownership.as_mut() {
                    if item.overwrites_existing {
                        remove_case_key(chunk_ownership, &new_depot);
                    }
                    let moved_chunks = remove_case_key(chunk_ownership, &old_depot);
                    if let Some(assignments) = moved_chunks {
                        if explicit_cl.is_none() && item.resulting_action != "clean" {
                            chunk_ownership.insert(new_depot.clone(), assignments);
                        }
                    }
                    if chunk_ownership.is_empty() {
                        state.chunk_ownership = None;
                    }
                }

                // Transfer or drop typed ownership checkpoints.
                if let Some(ownership) = state.ownership.as_mut() {
                    if item.overwrites_existing {
                        remove_case_key(ownership, &new_depot);
                    }
                    let moved_checkpoint = remove_case_key(ownership, &old_depot);
                    if let Some(checkpoint) = moved_checkpoint {
                        if item.resulting_action != "clean" {
                            ownership.insert(new_depot.clone(), checkpoint);
                        }
                    }
                    if ownership.is_empty() {
                        state.ownership = None;
                    }
                }

                if item.resulting_action == "clean" {
                    continue;
                }

                let have_rev = item
                    .origin_head_path
                    .as_ref()
                    .and_then(|origin| head_oids.get(origin))
                    .map_or_else(|| "0".to_owned(), ToString::to_string);
                let file_type = file_types
                    .get(&item.to)
                    .cloned()
                    .unwrap_or_else(|| "text".to_owned());
                let moved_from = if item.resulting_action == "move" {
                    item.origin_head_path.clone()
                } else {
                    None
                };

                for cl_name in &item.target_changelists {
                    let cl = state.changelists.entry(cl_name.clone()).or_insert_with(|| {
                        PendingChangelist {
                            description: String::new(),
                            files: Vec::new(),
                            created_at: ts.clone(),
                            updated_at: ts.clone(),
                            blocks: None,
                        }
                    });
                    cl.files.push(OpenedFile {
                        workspace_path: item.to.clone(),
                        depot_path: new_depot.clone(),
                        action: item.resulting_action.clone(),
                        file_type: file_type.clone(),
                        have_rev: have_rev.clone(),
                        opened_at: ts.clone(),
                        auto: Some(false),
                        moved_from: moved_from.clone(),
                    });
                    touched_cls.insert(cl_name.clone());
                }
            }

            for cl_name in touched_cls {
                if let Some(cl) = state.changelists.get_mut(&cl_name) {
                    cl.updated_at = ts.clone();
                }
            }

            Ok(state.clone())
        })
        .map_err(|error| MoveError::Failed(error.to_string()))
}

pub fn render_output(plan: &MovePlan, dry_run: bool, event_id: Option<&str>) -> Value {
    let moves = plan
        .files
        .iter()
        .map(|item| {
            let primary_cl = item
                .target_changelists
                .first()
                .cloned()
                .unwrap_or_else(|| DEFAULT_CHANGELIST.to_owned());
            let mut record = json!({
                "from": item.from,
                "to": item.to,
                "action": item.resulting_action,
                "cl": primary_cl,
                "caseOnly": item.case_only,
            });
            if item.target_changelists.len() > 1 {
                record["changelists"] = json!(item.target_changelists);
            }
            if item.already_renamed_on_disk {
                record["alreadyRenamedOnDisk"] = Value::Bool(true);
            }
            if item.overwrites_existing {
                record["overwrote"] = Value::Bool(true);
            }
            record
        })
        .collect::<Vec<_>>();
    let mut output = json!({
        "dryRun": dry_run,
        "count": moves.len(),
        "moves": moves,
    });
    if let Some(event_id) = event_id {
        output["eventId"] = Value::String(event_id.to_owned());
    }
    output
}

fn two_step_rename(from: &Path, to: &Path) -> Result<(), MoveError> {
    let parent = to.parent().unwrap_or_else(|| Path::new("."));
    let temp = parent.join(format!(".sd-move-{}", Uuid::new_v4()));
    fs::rename(from, &temp).map_err(|error| {
        MoveError::Failed(format!(
            "could not stage case-only rename '{}' -> '{}': {error}",
            from.display(),
            to.display()
        ))
    })?;
    if let Err(error) = fs::rename(&temp, to) {
        let _ = fs::rename(&temp, from);
        return Err(MoveError::Failed(format!(
            "could not complete case-only rename '{}' -> '{}': {error}",
            from.display(),
            to.display()
        )));
    }
    Ok(())
}

fn rollback_disk_moves(
    file_moves: &[PerformedFileMove],
    dir_renames: &[(PathBuf, PathBuf)],
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    for item in file_moves.iter().rev() {
        if let Some(parent) = item.from.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                errors.push(format!(
                    "create parent directory '{}' for rollback: {error}",
                    parent.display()
                ));
                continue;
            }
        }
        let move_back = if item.case_only {
            two_step_rename(&item.to, &item.from).map_err(|error| error.to_string())
        } else {
            fs::rename(&item.to, &item.from).map_err(|error| error.to_string())
        };
        if let Err(error) = move_back {
            errors.push(format!(
                "restore moved file '{}' -> '{}': {error}",
                item.to.display(),
                item.from.display()
            ));
            continue;
        }
        if let Some(backup) = &item.backup {
            if let Err(error) = fs::rename(&backup.temp_path, &backup.original_path) {
                errors.push(format!(
                    "restore overwritten backup '{}' -> '{}': {error}",
                    backup.temp_path.display(),
                    backup.original_path.display()
                ));
            }
        }
    }
    for (from, to) in dir_renames.iter().rev() {
        let restore = two_step_rename(to, from).or_else(|_| {
            fs::rename(to, from).map_err(|error| MoveError::Failed(error.to_string()))
        });
        if let Err(error) = restore {
            errors.push(format!(
                "restore directory '{}' -> '{}': {error}",
                to.display(),
                from.display()
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn remove_empty_dirs_under(repo_root: &Path, dir: &Path) {
    if !dir.is_dir() || dir == repo_root {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                remove_empty_dirs_under(repo_root, &path);
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

fn normalize_repo_rel(repo_root: &Path, raw: &str) -> Result<(String, bool), MoveError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MoveError::Invalid("path must not be empty".to_owned()));
    }
    let trailing_slash = trimmed.ends_with('/') || trimmed.ends_with('\\');
    let candidate = Path::new(trimmed);
    let relative = if candidate.is_absolute() {
        let stripped = candidate.strip_prefix(repo_root).map_err(|_| {
            MoveError::Invalid(format!("path '{trimmed}' is outside the repository root"))
        })?;
        stripped.to_path_buf()
    } else {
        PathBuf::from(trimmed.replace('\\', "/"))
    };

    let mut components = Vec::new();
    for component in relative.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                let text = part.to_str().ok_or_else(|| {
                    MoveError::Invalid(format!("path '{trimmed}' contains invalid UTF-8"))
                })?;
                components.push(text.to_owned());
            }
            Component::ParentDir => {
                if components.pop().is_none() {
                    return Err(MoveError::Invalid(format!(
                        "path '{trimmed}' escapes the repository root"
                    )));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(MoveError::Invalid(format!(
                    "path '{trimmed}' is outside the repository root"
                )));
            }
        }
    }
    if components.is_empty() {
        return Err(MoveError::Invalid(format!(
            "path '{trimmed}' refers to the repository root"
        )));
    }
    let first_lower = components[0].to_ascii_lowercase();
    if first_lower == ".git" || first_lower == ".sd" {
        return Err(MoveError::Invalid(format!(
            "cannot move internal metadata path '{}'",
            components.join("/")
        )));
    }
    Ok((components.join("/"), trailing_slash))
}

fn exact_disk_rel(
    repo_root: &Path,
    canonical_root: &Path,
    rel: &str,
) -> Result<Option<String>, MoveError> {
    let candidate = repo_root.join(rel);
    if !candidate.exists() {
        return Ok(None);
    }
    let canonical = fs::canonicalize(&candidate)
        .map_err(|error| MoveError::Failed(format!("could not inspect '{rel}': {error}")))?;
    let stripped = canonical.strip_prefix(canonical_root).map_err(|_| {
        MoveError::Invalid(format!("path '{rel}' resolves outside the repository root"))
    })?;
    let joined = stripped
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/");
    if joined.is_empty() {
        return Ok(None);
    }
    Ok(Some(joined))
}

fn collect_disk_files(
    repo_root: &Path,
    canonical_root: &Path,
    dir_rel: &str,
) -> Result<Vec<String>, MoveError> {
    let dir_abs = repo_root.join(dir_rel);
    if !dir_abs.is_dir() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    let mut stack = vec![dir_abs];
    while let Some(current) = stack.pop() {
        let entries = fs::read_dir(&current).map_err(|error| {
            MoveError::Failed(format!(
                "could not read directory {}: {error}",
                current.display()
            ))
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                MoveError::Failed(format!("could not read directory entry: {error}"))
            })?;
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                if name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".sd") {
                    continue;
                }
            }
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                let canonical = fs::canonicalize(&path).map_err(|error| {
                    MoveError::Failed(format!("could not inspect {}: {error}", path.display()))
                })?;
                if let Ok(stripped) = canonical.strip_prefix(canonical_root) {
                    let joined = stripped
                        .components()
                        .filter_map(|component| component.as_os_str().to_str())
                        .collect::<Vec<_>>()
                        .join("/");
                    if !joined.is_empty() {
                        files.push(joined);
                    }
                }
            }
        }
    }
    files.sort();
    Ok(files)
}

fn resolve_canonical_source(
    repo_root: &Path,
    canonical_root: &Path,
    raw_from: &str,
    head_paths: &BTreeSet<String>,
    head_by_folded: &BTreeMap<String, Vec<String>>,
    state: &PendingState,
) -> Result<String, MoveError> {
    if head_paths.contains(raw_from) {
        return Ok(raw_from.to_owned());
    }
    let folded = normalize_workspace_path(raw_from);
    for changelist in state.changelists.values() {
        for file in &changelist.files {
            let rel = pending_rel(repo_root, &file.workspace_path);
            if normalize_workspace_path(&rel) == folded {
                return Ok(rel);
            }
        }
    }
    if let Some(matches) = head_by_folded.get(&folded) {
        if matches.len() == 1 {
            return Ok(matches[0].clone());
        }
    }
    if let Some(actual) = exact_disk_rel(repo_root, canonical_root, raw_from)? {
        return Ok(actual);
    }
    Ok(raw_from.to_owned())
}

fn find_opened_entries_for_source<'a>(
    state: &'a PendingState,
    repo_root: &Path,
    from: &str,
    case_only: bool,
) -> Vec<(String, &'a OpenedFile)> {
    let from_folded = normalize_workspace_path(from);
    let mut matches = Vec::new();
    for (cl_name, cl) in &state.changelists {
        for file in &cl.files {
            let rel = pending_rel(repo_root, &file.workspace_path);
            let is_match = if case_only {
                rel == from
            } else {
                normalize_workspace_path(&rel) == from_folded
            };
            if is_match {
                matches.push((cl_name.clone(), file));
            }
        }
    }
    matches
}

fn pending_rel(repo_root: &Path, workspace_path: &str) -> String {
    let path = Path::new(workspace_path);
    if path.is_absolute() {
        if let Ok(stripped) = path.strip_prefix(repo_root) {
            return normalize_workspace_path_preserving_case(&stripped.to_string_lossy());
        }
    }
    normalize_workspace_path_preserving_case(workspace_path)
}

fn has_prefix_in_set(paths: &BTreeSet<String>, dir: &str) -> bool {
    let prefix = format!("{dir}/");
    paths.iter().any(|path| path.starts_with(&prefix))
}

fn has_prefix_in_pending(state: &PendingState, repo_root: &Path, dir: &str) -> bool {
    let prefix = format!("{dir}/");
    state.changelists.values().any(|cl| {
        cl.files
            .iter()
            .any(|file| pending_rel(repo_root, &file.workspace_path).starts_with(&prefix))
    })
}

fn is_descendant_path(candidate: &str, ancestor: &str) -> bool {
    let candidate_folded = normalize_workspace_path(candidate);
    let ancestor_folded = normalize_workspace_path(ancestor);
    candidate_folded == ancestor_folded
        || candidate_folded.starts_with(&format!("{ancestor_folded}/"))
}

fn path_basename(path: &str) -> Result<&str, MoveError> {
    path.rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| MoveError::Invalid(format!("invalid path: {path}")))
}

fn strip_prefix_folded<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let prefix_with_slash = format!("{prefix}/");
    if let Some(rest) = path.strip_prefix(&prefix_with_slash) {
        return Some(rest);
    }
    let path_folded = normalize_workspace_path(path);
    let prefix_folded = normalize_workspace_path(&prefix_with_slash);
    if path_folded.starts_with(&prefix_folded) && path.len() > prefix_with_slash.len() {
        return Some(&path[prefix_with_slash.len()..]);
    }
    None
}

fn remove_case_key<V>(map: &mut BTreeMap<String, V>, target: &str) -> Option<V> {
    if let Some(value) = map.remove(target) {
        return Some(value);
    }
    let folded = normalize_workspace_path(target);
    let matched_key = map
        .keys()
        .find(|key| normalize_workspace_path(key) == folded)
        .cloned()?;
    map.remove(&matched_key)
}

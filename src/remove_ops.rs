use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::conflicts::read_carried_conflicts;
use crate::git_engine::{GitRepository, GitTreeEntry};
use crate::sidecar::{OpenedFile, PendingChangelist, PendingState};
use crate::workspace::{
    classify_workspace_file, normalize_workspace_path, validate_changelist_name, DEFAULT_CHANGELIST,
};
use crate::workspace_init::WorkspaceContext;
use crate::workspace_paths::WorkspacePaths;

const USAGE: &str = "usage: remove [-k] [-n] [-c <changelist>] <path>...";
pub(crate) const UNTRACK_ACTION: &str = "untrack";

#[derive(Debug)]
pub enum RemoveError {
    Invalid(String),
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct RemoveOptions {
    pub dry_run: bool,
    pub keep_local: bool,
    pub changelist: Option<String>,
    pub operands: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PlannedRemoveFile {
    pub path: String,
    pub head_oid: String,
    pub file_type: String,
}

#[derive(Debug, Clone)]
pub struct RemovePlan {
    pub keep_local: bool,
    pub changelist: String,
    pub files: Vec<PlannedRemoveFile>,
}

struct TreeIndex {
    exact: BTreeMap<String, Vec<String>>,
    prefixes: BTreeMap<String, BTreeSet<String>>,
    dirs: BTreeSet<String>,
    modes: BTreeMap<String, i32>,
    oids: BTreeMap<String, String>,
}

pub fn parse_args(args: &[String]) -> Result<RemoveOptions, RemoveError> {
    let mut dry_run = false;
    let mut keep_local = false;
    let mut changelist = None;
    let mut operands = Vec::new();
    let mut iter = args.iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        match arg {
            "-n" => dry_run = true,
            "-k" => keep_local = true,
            "-c" => {
                let name = iter
                    .next()
                    .ok_or_else(|| RemoveError::Invalid(USAGE.to_owned()))?;
                changelist = Some(name.to_owned());
            }
            "--" => {
                operands.extend(iter.map(str::to_owned));
                break;
            }
            flag if flag.starts_with('-') => return Err(RemoveError::Invalid(USAGE.to_owned())),
            operand => operands.push(operand.to_owned()),
        }
    }
    if operands.is_empty() {
        return Err(RemoveError::Invalid(USAGE.to_owned()));
    }
    if operands.iter().any(|operand| operand.trim().is_empty()) {
        return Err(RemoveError::Invalid(
            "remove path must not be empty".to_owned(),
        ));
    }
    if let Some(name) = changelist.as_deref() {
        validate_changelist_name(name).map_err(|error| RemoveError::Invalid(error.to_string()))?;
    }
    Ok(RemoveOptions {
        dry_run,
        keep_local,
        changelist,
        operands,
    })
}

pub fn plan_remove(
    context: &WorkspaceContext,
    pending: &PendingState,
    requested_root: &Path,
    options: &RemoveOptions,
) -> Result<RemovePlan, RemoveError> {
    let head = context
        .repository
        .head_commit()
        .map_err(|error| RemoveError::Failed(error.to_string()))?;
    let entries = context
        .repository
        .list_tree(head)
        .map_err(|error| RemoveError::Failed(error.to_string()))?;
    let index = build_index(entries);
    let mut selected = BTreeSet::new();
    for operand in &options.operands {
        let matches = resolve_operand(operand, &context.repository, requested_root, &index)?;
        for path in matches {
            validate_tracked_mode(&index, &path, operand, options.keep_local)?;
            validate_worktree_file(&context.repo_root, &path)?;
            selected.insert(path);
        }
    }
    check_case_ambiguity(&index, &selected)?;

    let staged = context
        .repository
        .staged_index_paths()
        .map_err(|error| RemoveError::Failed(error.to_string()))?;
    for path in &selected {
        let folded = normalize_workspace_path(path);
        if staged
            .iter()
            .any(|item| normalize_workspace_path(item) == folded)
        {
            return Err(RemoveError::Invalid(format!(
                "remove path '{path}' has staged or unmerged content"
            )));
        }
    }

    if options.keep_local {
        for path in &selected {
            match context.repository.is_path_ignored(path) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(RemoveError::Invalid(format!(
                        "remove path '{path}' is not ignored"
                    )));
                }
                Err(error) => return Err(RemoveError::Failed(error.to_string())),
            }
        }
    } else {
        let paths: Vec<&str> = selected.iter().map(String::as_str).collect();
        let dirty = context
            .repository
            .worktree_diff_paths_scoped(head, &paths)
            .map_err(|error| RemoveError::Failed(error.to_string()))?;
        for path in &selected {
            let folded = normalize_workspace_path(path);
            if dirty
                .iter()
                .any(|item| normalize_workspace_path(item) == folded)
            {
                return Err(RemoveError::Invalid(format!(
                    "remove path '{path}' has worktree changes"
                )));
            }
        }
    }

    let changelist = options
        .changelist
        .clone()
        .unwrap_or_else(|| DEFAULT_CHANGELIST.to_owned());
    let selected_vec: Vec<String> = selected.into_iter().collect();
    validate_ownership_and_conflicts(
        context,
        pending,
        &selected_vec,
        &changelist,
        options.keep_local,
    )?;

    let mut files = Vec::with_capacity(selected_vec.len());
    for path in selected_vec {
        let head_oid = index
            .oids
            .get(&path)
            .cloned()
            .ok_or_else(|| RemoveError::Failed(format!("missing HEAD blob for '{path}'")))?;
        let file_type = classify_workspace_file(context.repo_root.join(&path))
            .map_err(|error| RemoveError::Failed(error.to_string()))?
            .as_str()
            .to_owned();
        files.push(PlannedRemoveFile {
            path,
            head_oid,
            file_type,
        });
    }

    Ok(RemovePlan {
        keep_local: options.keep_local,
        changelist,
        files,
    })
}

pub fn snapshot_paths(plan: &RemovePlan) -> Vec<String> {
    if plan.keep_local {
        // Keep-local removals never capture or overwrite retained worktree bytes.
        Vec::new()
    } else {
        plan.files.iter().map(|file| file.path.clone()).collect()
    }
}

pub fn execute_plain_disk_deletes(
    repo_root: &Path,
    plan: &RemovePlan,
) -> Result<Vec<(PathBuf, Vec<u8>)>, RemoveError> {
    if plan.keep_local {
        return Ok(Vec::new());
    }
    let mut backups = Vec::with_capacity(plan.files.len());
    for item in &plan.files {
        let absolute = repo_root.join(&item.path);
        let bytes = fs::read(&absolute).map_err(|error| {
            RemoveError::Failed(format!("could not read '{}': {error}", item.path))
        })?;
        backups.push((absolute, bytes));
    }
    let mut deleted: Vec<(PathBuf, Vec<u8>)> = Vec::with_capacity(backups.len());
    for (absolute, bytes) in backups {
        if let Err(error) = fs::remove_file(&absolute) {
            let _ = restore_disk_backups(&deleted);
            return Err(RemoveError::Failed(format!(
                "could not remove '{}': {error}",
                absolute.display()
            )));
        }
        deleted.push((absolute, bytes));
    }
    Ok(deleted)
}

pub fn restore_disk_backups(backups: &[(PathBuf, Vec<u8>)]) -> Result<(), RemoveError> {
    for (path, bytes) in backups.iter().rev() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                RemoveError::Failed(format!(
                    "could not restore parent '{}': {error}",
                    parent.display()
                ))
            })?;
        }
        fs::write(path, bytes).map_err(|error| {
            RemoveError::Failed(format!("could not restore '{}': {error}", path.display()))
        })?;
    }
    Ok(())
}

pub fn apply_pending_removes(
    context: &WorkspaceContext,
    plan: &RemovePlan,
    timestamp: &str,
) -> Result<(), RemoveError> {
    let repo_root = context.repo_root.clone();
    let target_cl = plan.changelist.clone();
    let keep_local = plan.keep_local;
    let files = plan.files.clone();
    let selected_paths: Vec<String> = files.iter().map(|item| item.path.clone()).collect();
    let ts = timestamp.to_owned();
    let workspace_root = context.store.workspace_root();
    let worktree = context.worktree.clone();
    let action = if keep_local { UNTRACK_ACTION } else { "delete" };

    context
        .store
        .with_pending_lock(timestamp, move |state| {
            if let Err(error) = validate_ownership_and_conflicts_raw(
                &repo_root,
                &workspace_root,
                &worktree,
                state,
                &selected_paths,
                &target_cl,
                keep_local,
            ) {
                return Err(crate::workspace_store::WorkspaceStoreError::Reconcile(
                    match error {
                        RemoveError::Invalid(message) | RemoveError::Failed(message) => message,
                    },
                ));
            }
            if keep_local {
                let selected_folded: BTreeSet<String> = selected_paths
                    .iter()
                    .map(|path| normalize_workspace_path(path))
                    .collect();
                if let Some(default_cl) = state.changelists.get_mut(DEFAULT_CHANGELIST) {
                    let before = default_cl.files.len();
                    default_cl.files.retain(|file| {
                        let rel = pending_rel(&repo_root, &file.workspace_path);
                        let is_selected = selected_folded.contains(&normalize_workspace_path(&rel));
                        !(is_selected && file.action == "edit" && file.auto == Some(true))
                    });
                    if default_cl.files.len() != before {
                        default_cl.updated_at = ts.clone();
                    }
                }
            }
            let changelist = state
                .changelists
                .entry(target_cl.clone())
                .or_insert_with(|| PendingChangelist {
                    description: String::new(),
                    files: Vec::new(),
                    created_at: ts.clone(),
                    updated_at: ts.clone(),
                    blocks: None,
                });
            for item in &files {
                changelist.files.push(OpenedFile {
                    workspace_path: item.path.clone(),
                    depot_path: format!("//depot/{}", item.path),
                    action: action.to_owned(),
                    file_type: item.file_type.clone(),
                    have_rev: item.head_oid.clone(),
                    opened_at: ts.clone(),
                    auto: None,
                    moved_from: None,
                });
            }
            changelist.updated_at = ts.clone();
            Ok(())
        })
        .map_err(|error| RemoveError::Failed(error.to_string()))?;
    Ok(())
}

pub fn render_output(plan: &RemovePlan, dry_run: bool, event_id: Option<&str>) -> Value {
    let files: Vec<&str> = plan.files.iter().map(|item| item.path.as_str()).collect();
    let mut record = serde_json::Map::new();
    record.insert("dryRun".to_owned(), json!(dry_run));
    record.insert("keepLocal".to_owned(), json!(plan.keep_local));
    record.insert("changelist".to_owned(), json!(plan.changelist));
    record.insert("files".to_owned(), json!(files));
    if let Some(event_id) = event_id {
        record.insert("eventId".to_owned(), json!(event_id));
    }
    Value::Object(record)
}

fn validate_ownership_and_conflicts(
    context: &WorkspaceContext,
    pending: &PendingState,
    selected: &[String],
    target_cl: &str,
    keep_local: bool,
) -> Result<(), RemoveError> {
    validate_ownership_and_conflicts_raw(
        &context.repo_root,
        &context.store.workspace_root(),
        &context.worktree,
        pending,
        selected,
        target_cl,
        keep_local,
    )
}

fn validate_ownership_and_conflicts_raw(
    repo_root: &Path,
    workspace_root: &Path,
    worktree: &str,
    pending: &PendingState,
    selected: &[String],
    _target_cl: &str,
    keep_local: bool,
) -> Result<(), RemoveError> {
    let paths = WorkspacePaths::new(workspace_root);
    let carried = read_carried_conflicts(&paths.conflicts_path(worktree))
        .map_err(|error| RemoveError::Failed(error.to_string()))?;
    for path in selected {
        let folded = normalize_workspace_path(path);
        if carried
            .iter()
            .any(|conflict| normalize_workspace_path(&conflict.path) == folded)
        {
            return Err(RemoveError::Invalid(format!(
                "remove path '{path}' has an unresolved carried conflict"
            )));
        }
        let depot = format!("//depot/{path}");
        let depot_folded = normalize_workspace_path(&depot);
        if pending.chunk_ownership.as_ref().is_some_and(|ownership| {
            ownership.iter().any(|(key, assignments)| {
                normalize_workspace_path(key) == depot_folded && !assignments.is_empty()
            })
        }) || pending.ownership.as_ref().is_some_and(|ownership| {
            ownership
                .keys()
                .any(|key| normalize_workspace_path(key) == depot_folded)
        }) {
            return Err(RemoveError::Invalid(format!(
                "remove path '{path}' has explicit chunk ownership"
            )));
        }
        for (cl_name, cl) in &pending.changelists {
            for opened in &cl.files {
                let opened_rel = pending_rel(repo_root, &opened.workspace_path);
                let matches_path = normalize_workspace_path(&opened_rel) == folded;
                let matches_moved_from = opened.moved_from.as_deref().is_some_and(|origin| {
                    normalize_workspace_path(&pending_rel(repo_root, origin)) == folded
                });
                if !matches_path && !matches_moved_from {
                    continue;
                }
                let transferable_auto_edit = keep_local
                    && matches_path
                    && !matches_moved_from
                    && cl_name == DEFAULT_CHANGELIST
                    && opened.action == "edit"
                    && opened.auto == Some(true);
                if !transferable_auto_edit {
                    return Err(RemoveError::Invalid(format!(
                        "remove path '{path}' is already opened in changelist '{cl_name}'"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn pending_rel(repo_root: &Path, raw: &str) -> String {
    let candidate = Path::new(raw);
    if candidate.is_absolute() {
        if let Ok(stripped) = candidate.strip_prefix(repo_root) {
            return stripped.to_string_lossy().replace('\\', "/");
        }
    }
    raw.replace('\\', "/")
}

fn add_exact(exact: &mut BTreeMap<String, Vec<String>>, canonical: &str) {
    let entries = exact
        .entry(normalize_workspace_path(canonical))
        .or_default();
    if !entries.iter().any(|existing| existing == canonical) {
        entries.push(canonical.to_owned());
    }
}

fn build_index(entries: Vec<GitTreeEntry>) -> TreeIndex {
    let mut exact: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut prefixes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut dirs = BTreeSet::new();
    let mut modes = BTreeMap::new();
    let mut oids = BTreeMap::new();
    for entry in entries {
        let canonical = entry.path.replace('\\', "/");
        let is_dir = entry.mode == 0o040000 || entry.kind == Some(git2::ObjectType::Tree);
        if is_dir {
            dirs.insert(canonical.clone());
            add_exact(&mut exact, &canonical);
        } else {
            modes.insert(canonical.clone(), entry.mode);
            oids.insert(canonical.clone(), entry.oid.to_string());
            add_exact(&mut exact, &canonical);
            prefixes
                .entry(String::new())
                .or_default()
                .insert(canonical.clone());
        }
        let components: Vec<&str> = canonical.split('/').collect();
        let mut parent = String::new();
        for component in components.iter().take(components.len().saturating_sub(1)) {
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(component);
            dirs.insert(parent.clone());
            add_exact(&mut exact, &parent);
            if !is_dir {
                prefixes
                    .entry(normalize_workspace_path(&parent))
                    .or_default()
                    .insert(canonical.clone());
            }
        }
    }
    TreeIndex {
        exact,
        prefixes,
        dirs,
        modes,
        oids,
    }
}

fn validate_raw_operand(raw: &str) -> Result<(), RemoveError> {
    let normalized = raw.replace('\\', "/");
    if normalized == "//depot"
        || normalized == "//depot/"
        || normalized.starts_with("//depot/")
        || normalized.split('/').any(|component| {
            component.eq_ignore_ascii_case(".git") || component.eq_ignore_ascii_case(".sd")
        })
    {
        return Err(RemoveError::Invalid(format!("path '{raw}' is not allowed")));
    }
    Ok(())
}

fn validate_tracked_mode(
    index: &TreeIndex,
    path: &str,
    operand: &str,
    keep_local: bool,
) -> Result<(), RemoveError> {
    match index.modes.get(path).copied() {
        Some(0o100644) => Ok(()),
        Some(0o100755) if keep_local => Ok(()),
        Some(0o100755) => Err(RemoveError::Invalid(format!(
            "executable Git file '{path}' is unsupported in plain remove"
        ))),
        Some(0o120000) => Err(RemoveError::Invalid(format!(
            "symlink selection '{path}' is unsupported"
        ))),
        Some(0o160000) => Err(RemoveError::Invalid(format!(
            "Gitlink selection '{path}' is unsupported"
        ))),
        Some(_) => Err(RemoveError::Invalid(format!(
            "non-regular Git selection '{path}' is unsupported"
        ))),
        None => Err(RemoveError::Invalid(format!(
            "no tracked file matches '{operand}'"
        ))),
    }
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

fn validate_worktree_file(root: &Path, relative: &str) -> Result<(), RemoveError> {
    if relative.is_empty()
        || relative.split('/').any(|component| {
            matches!(component, "." | ".." | "")
                || component.eq_ignore_ascii_case(".git")
                || component.eq_ignore_ascii_case(".sd")
        })
    {
        return Err(RemoveError::Invalid(format!(
            "unsafe remove path '{relative}'"
        )));
    }
    let components: Vec<&str> = relative.split('/').collect();
    let mut current = root.to_path_buf();
    for (position, component) in components.iter().enumerate() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_reparse_point(&metadata) {
                    return Err(RemoveError::Invalid(format!(
                        "reparse-point remove path '{relative}' is unsupported"
                    )));
                }
                if metadata.file_type().is_symlink() {
                    return Err(RemoveError::Invalid(format!(
                        "symlink remove path '{relative}' is unsupported"
                    )));
                }
                if position + 1 < components.len() && !metadata.is_dir() {
                    return Err(RemoveError::Invalid(format!(
                        "remove path '{relative}' crosses a non-directory component"
                    )));
                }
                if position + 1 == components.len() && !metadata.is_file() {
                    return Err(RemoveError::Invalid(format!(
                        "remove path '{relative}' is not a regular worktree file"
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(RemoveError::Invalid(format!(
                    "remove path '{relative}' is missing from the worktree"
                )));
            }
            Err(error) => return Err(RemoveError::Failed(error.to_string())),
        }
    }
    Ok(())
}

fn relative_from_invocation(
    raw: &str,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<String, RemoveError> {
    validate_raw_operand(raw)?;
    let relative =
        crate::files::repo_relative_literal(raw, repository, requested_root).map_err(|error| {
            match error {
                crate::files::FilesError::Invalid(message) => RemoveError::Invalid(message),
                crate::files::FilesError::Failed(message) => RemoveError::Failed(message),
            }
        })?;
    if !relative.is_empty()
        && relative.split('/').any(|component| {
            matches!(component, "." | ".." | "")
                || component.eq_ignore_ascii_case(".git")
                || component.eq_ignore_ascii_case(".sd")
        })
    {
        return Err(RemoveError::Invalid(format!("path '{raw}' is not allowed")));
    }
    Ok(relative)
}

fn resolve_operand(
    operand: &str,
    repository: &GitRepository,
    requested_root: &Path,
    index: &TreeIndex,
) -> Result<Vec<String>, RemoveError> {
    validate_raw_operand(operand)?;
    let normalized = operand.replace('\\', "/");
    let (base, recursive) = if normalized == "." || normalized == "..." {
        (".".to_owned(), true)
    } else if let Some(prefix) = normalized.strip_suffix("/...") {
        let trimmed = prefix.trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(RemoveError::Invalid(format!(
                "path '{operand}' is not allowed"
            )));
        }
        (trimmed.to_owned(), true)
    } else if normalized.ends_with('/') {
        let trimmed = normalized.trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(RemoveError::Invalid(format!(
                "path '{operand}' is not allowed"
            )));
        }
        (trimmed.to_owned(), true)
    } else {
        (normalized, false)
    };
    let relative = relative_from_invocation(&base, repository, requested_root)?;
    let key = normalize_workspace_path(&relative);
    let candidates = index.exact.get(&key).map(Vec::as_slice).unwrap_or(&[]);
    if candidates.len() > 1 {
        return Err(RemoveError::Invalid(format!(
            "remove path is ambiguous: '{operand}'"
        )));
    }
    if recursive {
        if !relative.is_empty()
            && !candidates
                .first()
                .is_some_and(|candidate| index.dirs.contains(candidate))
        {
            return Err(RemoveError::Invalid(format!(
                "no tracked file matches '{operand}'"
            )));
        }
        let prefix = if relative.is_empty() { "" } else { &key };
        let matches = index.prefixes.get(prefix).cloned().unwrap_or_default();
        if matches.is_empty() {
            return Err(RemoveError::Invalid(format!(
                "no tracked file matches '{operand}'"
            )));
        }
        return Ok(matches.into_iter().collect());
    }
    match candidates.first() {
        Some(candidate) if index.dirs.contains(candidate) => {
            let matches = index.prefixes.get(&key).cloned().unwrap_or_default();
            if matches.is_empty() {
                Err(RemoveError::Invalid(format!(
                    "no tracked file matches '{operand}'"
                )))
            } else {
                Ok(matches.into_iter().collect())
            }
        }
        Some(candidate) => Ok(vec![candidate.clone()]),
        None => Err(RemoveError::Invalid(format!(
            "no tracked file matches '{operand}'"
        ))),
    }
}

fn check_case_ambiguity(index: &TreeIndex, selected: &BTreeSet<String>) -> Result<(), RemoveError> {
    for canonical in selected {
        let key = normalize_workspace_path(canonical);
        if index.exact.get(&key).is_some_and(|items| items.len() > 1) {
            return Err(RemoveError::Invalid(format!(
                "remove path is ambiguous: '{canonical}'"
            )));
        }
        let components: Vec<&str> = canonical.split('/').collect();
        let mut parent = String::new();
        for component in components.iter().take(components.len().saturating_sub(1)) {
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(component);
            let dirs = index
                .exact
                .get(&normalize_workspace_path(&parent))
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| index.dirs.contains(*item))
                        .count()
                })
                .unwrap_or(0);
            if dirs > 1 {
                return Err(RemoveError::Invalid(format!(
                    "remove path is ambiguous: '{canonical}'"
                )));
            }
        }
    }
    Ok(())
}

mod execute;
mod selectors;

pub use self::execute::{
    apply_pending_removes, execute_plain_disk_deletes, restore_disk_backups, snapshot_paths,
};

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{json, Value};

use crate::sidecar::PendingState;
use crate::workspace::{
    classify_workspace_file, normalize_workspace_path, validate_changelist_name, DEFAULT_CHANGELIST,
};
use crate::workspace_init::WorkspaceContext;

pub(crate) use crate::workspace::UNTRACK_ACTION;

use self::execute::validate_ownership_and_conflicts;
use self::selectors::{
    build_index, check_case_ambiguity, resolve_operand, scope_queries_for_operands,
    validate_tracked_mode, validate_worktree_file,
};

const USAGE: &str = "usage: remove [-u] [-n] [-c <changelist>] <path>...";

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
            "-u" => keep_local = true,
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

pub fn scope_pathspecs_for_operands(
    repository: &crate::git_engine::GitRepository,
    requested_root: &Path,
    operands: &[String],
) -> Option<Vec<String>> {
    scope_queries_for_operands(repository, requested_root, operands).map(|queries| {
        queries
            .into_iter()
            .map(|(prefix, _)| prefix)
            .collect::<Vec<_>>()
    })
}

fn load_plan_tree_entries(
    repository: &crate::git_engine::GitRepository,
    head: git2::Oid,
    requested_root: &Path,
    operands: &[String],
) -> Result<Vec<crate::git_engine::GitTreeEntry>, RemoveError> {
    if let Some(queries) = scope_queries_for_operands(repository, requested_root, operands) {
        let mut scoped_entries = BTreeMap::new();
        let mut all_hit = true;
        for (prefix, direct_children_only) in &queries {
            if repository
                .tree_prefix_has_case_collision(head, prefix)
                .map_err(|error| RemoveError::Failed(error.to_string()))?
            {
                all_hit = false;
                break;
            }
            let batch = repository
                .list_tree_prefix(head, Some(prefix), *direct_children_only)
                .map_err(|error| RemoveError::Failed(error.to_string()))?;
            if batch.is_empty() {
                all_hit = false;
                break;
            }
            for entry in batch {
                scoped_entries.entry(entry.path.clone()).or_insert(entry);
            }
        }
        if all_hit && !scoped_entries.is_empty() {
            return Ok(scoped_entries.into_values().collect());
        }
    }
    repository
        .list_tree(head)
        .map_err(|error| RemoveError::Failed(error.to_string()))
}

pub fn plan_remove(
    context: &WorkspaceContext,
    pending: &PendingState,
    requested_root: &Path,
    options: &RemoveOptions,
) -> Result<RemovePlan, RemoveError> {
    // A repository without commits tracks no files.
    if let (None, Some(operand)) = (&context.repository.info().head, options.operands.first()) {
        return Err(RemoveError::Invalid(format!(
            "no tracked file matches '{operand}'"
        )));
    }
    let head = context
        .repository
        .head_commit()
        .map_err(|error| RemoveError::Failed(error.to_string()))?;
    let entries =
        load_plan_tree_entries(&context.repository, head, requested_root, &options.operands)?;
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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::chunks::{align_lines, drop_assignments, ChunkAssignment};
use crate::git_engine::{rel_repo_path, GitErrorDetails, GitRepository, GitRepositoryError};
use crate::sidecar::{OpenedFile, PendingState};
use crate::workspace::{
    normalize_workspace_path, prune_empty_named_changelists, DEFAULT_CHANGELIST,
};
use crate::workspace_ops::chunk_carry::{edited_hunks_and_claims, UndecidedHunk};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MissingWorkspaceHeal {
    Drop,
    RestoreHead,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MissingWorkspaceOpenedRecord {
    pub cl_name: String,
    pub workspace_path: String,
    pub depot_path: String,
    pub repo_rel: String,
    pub action: String,
    pub heal: MissingWorkspaceHeal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MissingWorkspaceOpenedAudit {
    pub records: Vec<MissingWorkspaceOpenedRecord>,
}

#[derive(Clone, Debug, Eq, PartialEq, Default)]
pub struct MissingWorkspaceOpenedRepairResult {
    pub dropped: Vec<MissingWorkspaceOpenedRecord>,
    pub restored: Vec<MissingWorkspaceOpenedRecord>,
    pub retained: Vec<MissingWorkspaceOpenedRecord>,
}

#[derive(Debug)]
pub enum WorkspaceRepairError {
    Git(GitRepositoryError),
    RestoreVerification { path: String },
    MissingDefaultChangelist,
}

impl fmt::Display for WorkspaceRepairError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Git(error) => error.fmt(formatter),
            Self::RestoreVerification { path } => {
                write!(
                    formatter,
                    "restored workspace path is still missing: {path}"
                )
            }
            Self::MissingDefaultChangelist => write!(formatter, "missing default changelist"),
        }
    }
}

impl std::error::Error for WorkspaceRepairError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Git(error) => Some(error),
            Self::RestoreVerification { .. } | Self::MissingDefaultChangelist => None,
        }
    }
}

impl From<GitRepositoryError> for WorkspaceRepairError {
    fn from(error: GitRepositoryError) -> Self {
        Self::Git(error)
    }
}

pub(crate) struct StaleChunkAssignments {
    pub(crate) path: String,
    pub(crate) hunks: Vec<UndecidedHunk>,
    file: OpenedFile,
    claims: Vec<ChunkAssignment>,
}

pub(crate) fn audit_stale_chunk_assignments(
    state: &PendingState,
    repository: &GitRepository,
) -> Result<Vec<StaleChunkAssignments>, WorkspaceRepairError> {
    let Some(ownership) = state.chunk_ownership.as_ref() else {
        return Ok(Vec::new());
    };
    if state.ownership.is_some() || state.transition.is_some() {
        return Ok(Vec::new());
    }

    let opened: BTreeMap<_, _> = state
        .changelists
        .values()
        .flat_map(|change| &change.files)
        .filter(|file| matches!(file.action.as_str(), "edit" | "move"))
        .map(|file| (&file.depot_path, file))
        .collect();
    let mut issues = Vec::new();
    for (depot_path, assignments) in ownership {
        if !assignments
            .iter()
            .any(|claim| claim.cl != DEFAULT_CHANGELIST)
        {
            continue;
        }
        let Some(&file) = opened.get(depot_path) else {
            continue;
        };
        let path = repository_relative_path(repository, &file.workspace_path)?;
        let head_path = repository_relative_path(repository, file.head_workspace_path())?;
        let Some(head) = repository.read_head_worktree_form(&head_path)? else {
            continue;
        };
        let Some(work) = repository.read_worktree_bytes(&path)? else {
            continue;
        };
        let (hunks, claims) =
            edited_hunks_and_claims(&align_lines(&head, &work), assignments, DEFAULT_CHANGELIST);
        if !hunks.is_empty() {
            issues.push(StaleChunkAssignments {
                path,
                hunks,
                file: file.clone(),
                claims,
            });
        }
    }
    Ok(issues)
}

pub(crate) fn repair_stale_chunk_assignments(
    state: &mut PendingState,
    repository: &GitRepository,
    timestamp: &str,
) -> Result<(Vec<StaleChunkAssignments>, bool), WorkspaceRepairError> {
    let issues = audit_stale_chunk_assignments(state, repository)?;
    if issues.is_empty() {
        return Ok((issues, false));
    }
    let Some(ownership) = state.chunk_ownership.as_mut() else {
        return Ok((issues, false));
    };
    for issue in &issues {
        let path = &issue.file.depot_path;
        let Some(assignments) = ownership.get_mut(path) else {
            continue;
        };
        for claim in &issue.claims {
            // Matching consumes identical claims in order. Release only the unmatched copies.
            if let Some(index) = assignments
                .iter()
                .rposition(|assignment| assignment == claim)
            {
                assignments.remove(index);
            }
        }
        let owners: BTreeSet<_> = issue.claims.iter().map(|claim| claim.cl.as_str()).collect();
        for owner in owners {
            if !assignments.iter().any(|claim| claim.cl == owner) {
                if let Some(change) = state.changelists.get_mut(owner) {
                    change.files.retain(|file| &file.depot_path != path);
                    change.updated_at = timestamp.to_owned();
                }
            }
        }
        if assignments.is_empty() {
            ownership.remove(path);
        }

        let default = state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .ok_or(WorkspaceRepairError::MissingDefaultChangelist)?;
        if !default.files.iter().any(|file| &file.depot_path == path) {
            default.files.push(issue.file.clone());
        }
        default.updated_at = timestamp.to_owned();
    }
    if ownership.is_empty() {
        state.chunk_ownership = None;
    }
    Ok((issues, true))
}

pub fn audit_missing_workspace_opened(
    state: &PendingState,
    repository: &GitRepository,
) -> Result<MissingWorkspaceOpenedAudit, WorkspaceRepairError> {
    let mut records = Vec::new();
    for (cl_name, changelist) in &state.changelists {
        for file in &changelist.files {
            if let Some(record) = classify_missing(repository, cl_name, file)? {
                records.push(record);
            }
        }
    }
    Ok(MissingWorkspaceOpenedAudit { records })
}

pub fn repair_missing_workspace_opened(
    state: &mut PendingState,
    repository: &GitRepository,
    timestamp: &str,
) -> Result<MissingWorkspaceOpenedRepairResult, WorkspaceRepairError> {
    repair_state(state, repository, timestamp).map(|(result, _)| result)
}

pub(crate) fn repair_state(
    state: &mut PendingState,
    repository: &GitRepository,
    timestamp: &str,
) -> Result<(MissingWorkspaceOpenedRepairResult, bool), WorkspaceRepairError> {
    repair_state_with_restoration(state, repository, timestamp, true)
}

pub(crate) fn reconcile_state(
    state: &mut PendingState,
    repository: &GitRepository,
    timestamp: &str,
) -> Result<(MissingWorkspaceOpenedRepairResult, bool), WorkspaceRepairError> {
    repair_state_with_restoration(state, repository, timestamp, false)
}

fn repair_state_with_restoration(
    state: &mut PendingState,
    repository: &GitRepository,
    timestamp: &str,
    restore_missing_edits: bool,
) -> Result<(MissingWorkspaceOpenedRepairResult, bool), WorkspaceRepairError> {
    let audit = audit_missing_workspace_opened(state, repository)?;
    if audit.records.is_empty() {
        return Ok((MissingWorkspaceOpenedRepairResult::default(), false));
    }

    let records: BTreeMap<(String, String), MissingWorkspaceOpenedRecord> = audit
        .records
        .into_iter()
        .map(|record| {
            (
                (
                    record.cl_name.clone(),
                    normalize_workspace_path(&record.workspace_path),
                ),
                record,
            )
        })
        .collect();
    let head = records
        .values()
        .any(|record| restore_missing_edits && record.heal == MissingWorkspaceHeal::RestoreHead)
        .then(|| repository.head_commit())
        .transpose()?;

    let mut result = MissingWorkspaceOpenedRepairResult::default();
    let mut assignments_to_drop = Vec::new();
    let mut changed = false;

    for (cl_name, changelist) in &mut state.changelists {
        let files = std::mem::take(&mut changelist.files);
        let mut retained_files = Vec::with_capacity(files.len());
        for mut file in files {
            let key = (
                cl_name.clone(),
                normalize_workspace_path(&file.workspace_path),
            );
            let Some(record) = records.get(&key) else {
                retained_files.push(file);
                continue;
            };

            if !is_missing(repository, &record.repo_rel)? {
                retained_files.push(file);
                continue;
            }

            match record.heal {
                MissingWorkspaceHeal::Drop => {
                    assignments_to_drop.push((file.depot_path.clone(), cl_name.clone()));
                    result.dropped.push(record.clone());
                    changed = true;
                }
                MissingWorkspaceHeal::RestoreHead if !restore_missing_edits => {
                    // A filesystem deletion is a whole-file change, not a request to restore HEAD.
                    if let Some(moved_from) = file.moved_from.take() {
                        assignments_to_drop.push((file.depot_path.clone(), cl_name.clone()));
                        file.workspace_path = moved_from.clone();
                        file.depot_path = format!("//depot/{moved_from}");
                    } else {
                        assignments_to_drop.push((file.depot_path.clone(), cl_name.clone()));
                    }
                    file.action = "delete".to_owned();
                    retained_files.push(file);
                    result.retained.push(record.clone());
                    changed = true;
                }
                MissingWorkspaceHeal::RestoreHead => {
                    let Some(target) = head else {
                        return Err(WorkspaceRepairError::RestoreVerification {
                            path: record.workspace_path.clone(),
                        });
                    };
                    let restore_rel = if let Some(moved_from) = file.moved_from.as_deref() {
                        repository_relative_path(repository, moved_from)?
                    } else {
                        record.repo_rel.clone()
                    };
                    repository.checkout_path(target, Path::new(&restore_rel))?;
                    if is_missing(repository, &restore_rel)? {
                        retained_files.push(file);
                        result.retained.push(record.clone());
                    } else {
                        if let Some(moved_from) = file.moved_from.take() {
                            file.workspace_path = moved_from.clone();
                            file.depot_path = format!("//depot/{moved_from}");
                            file.action = "edit".to_owned();
                            changed = true;
                        }
                        retained_files.push(file);
                        result.restored.push(record.clone());
                    }
                }
            }
        }
        if retained_files.len() != changelist.files.len() {
            changelist.updated_at = timestamp.to_owned();
        }
        changelist.files = retained_files;
    }

    if let Some(ownership) = state.chunk_ownership.as_mut() {
        for (depot_path, cl_name) in assignments_to_drop {
            drop_assignments(ownership, &depot_path, &cl_name);
        }
        if ownership.is_empty() {
            state.chunk_ownership = None;
        }
    }

    if changed {
        let removed = prune_empty_named_changelists(state);
        changed = !removed.is_empty() || changed;
    }

    Ok((result, changed))
}

fn classify_missing(
    repository: &GitRepository,
    cl_name: &str,
    file: &OpenedFile,
) -> Result<Option<MissingWorkspaceOpenedRecord>, WorkspaceRepairError> {
    if file.action == "delete" || file.action == crate::workspace::UNTRACK_ACTION {
        return Ok(None);
    }

    let repo_rel = repository_relative_path(repository, &file.workspace_path)?;
    if !is_missing(repository, &repo_rel)? {
        return Ok(None);
    }

    let heal = if file.action == "edit" {
        match repository.read_head_worktree_form(Path::new(&repo_rel)) {
            Ok(Some(_)) => MissingWorkspaceHeal::RestoreHead,
            Ok(None) => MissingWorkspaceHeal::Drop,
            Err(error) if is_unborn_head(&error) => MissingWorkspaceHeal::Drop,
            Err(error) => return Err(error.into()),
        }
    } else if file.action == "move" {
        let head_rel = repository_relative_path(repository, file.head_workspace_path())?;
        match repository.read_head_worktree_form(Path::new(&head_rel)) {
            Ok(Some(_)) => MissingWorkspaceHeal::RestoreHead,
            Ok(None) => MissingWorkspaceHeal::Drop,
            Err(error) if is_unborn_head(&error) => MissingWorkspaceHeal::Drop,
            Err(error) => return Err(error.into()),
        }
    } else {
        MissingWorkspaceHeal::Drop
    };

    Ok(Some(MissingWorkspaceOpenedRecord {
        cl_name: cl_name.to_owned(),
        workspace_path: file.workspace_path.clone(),
        depot_path: file.depot_path.clone(),
        repo_rel,
        action: file.action.clone(),
        heal,
    }))
}

fn repository_relative_path(
    repository: &GitRepository,
    workspace_path: &str,
) -> Result<String, WorkspaceRepairError> {
    let path = Path::new(workspace_path);
    let relative = if path.is_absolute() {
        let Some(worktree) = repository.info().worktree.as_deref() else {
            return Err(GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
            .into());
        };
        PathBuf::from(rel_repo_path(path, worktree))
    } else {
        path.to_path_buf()
    };
    let relative = relative.to_string_lossy().replace('\\', "/");
    if relative.is_empty() {
        return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "InvalidPath".to_owned(),
            message: "workspace path must not be empty".to_owned(),
        })
        .into());
    }
    Ok(relative)
}

fn is_missing(repository: &GitRepository, repo_rel: &str) -> Result<bool, WorkspaceRepairError> {
    // WHY: This check runs for each opened file in every command. The first read of a new file can
    // wait 9 ms for a virus scanner, so a read of 6,000 restored files took 52 s.
    let is_file = repository
        .info()
        .worktree
        .as_deref()
        .and_then(|root| std::fs::metadata(root.join(repo_rel)).ok())
        .is_some_and(|metadata| metadata.is_file());
    if is_file {
        return Ok(false);
    }
    match repository.read_worktree_bytes(Path::new(repo_rel)) {
        Ok(Some(_)) => Ok(false),
        Ok(None) => Ok(true),
        Err(error) if is_absence_error(&error) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

fn is_absence_error(error: &GitRepositoryError) -> bool {
    matches!(
        error,
        GitRepositoryError::Status(details)
            if matches!(
                details.code.as_str(),
                "Io(NotFound)"
                    | "Io(NotADirectory)"
                    | "Io(NoSuchFileOrDirectory)"
                    | "Io(PathNotFound)"
            )
    )
}

fn is_unborn_head(error: &GitRepositoryError) -> bool {
    matches!(
        error,
        GitRepositoryError::Reference(details) if details.code == "UnbornHead"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git_engine::GitRepository;
    use crate::sidecar::{self, ChunkAssignment};
    use crate::test_support::Required;
    use crate::workspace_paths::WorkspacePaths;
    use crate::workspace_store::WorkspaceStore;
    use git2::{Repository, Signature};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[cfg(windows)]
    #[test]
    fn a_file_that_another_program_holds_is_not_missing() {
        use std::os::windows::fs::OpenOptionsExt;

        let (_store, root, repository) = fixture("held-file");
        fs::write(root.join("held.txt"), b"held\n").required("write held file");
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(root.join("held.txt"))
            .required("hold the file");
        // A read fails here, so this result proves that the check does not read the file.
        assert!(!is_missing(&repository, "held.txt").required("check held file"));
        assert!(is_missing(&repository, "gone.txt").required("check missing file"));
    }

    fn fixture(name: &str) -> (WorkspaceStore, PathBuf, GitRepository) {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("soda-workspace-repair-{name}-{id}"));
        if root.exists() {
            fs::remove_dir_all(&root).required("remove previous repair fixture");
        }
        fs::create_dir_all(&root).required("create repair fixture");
        let repository = Repository::init(&root).required("initialize repair fixture");
        fs::write(root.join("tracked.txt"), b"head bytes\n").required("write tracked fixture");
        let mut index = repository.index().required("read fixture index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage tracked fixture");
        let tree = index.write_tree().required("write fixture tree");
        let tree = repository.find_tree(tree).required("read fixture tree");
        let signature =
            Signature::now("soda test", "soda-test@example.com").required("create signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[])
            .required("commit repair fixture");
        drop(tree);
        drop(repository);

        let store = WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), "main");
        let repository = GitRepository::discover(&root).required("discover repair fixture");
        (store, root, repository)
    }

    fn opened(path: &str, action: &str) -> OpenedFile {
        OpenedFile {
            workspace_path: path.to_owned(),
            depot_path: format!("//depot/{path}"),
            action: action.to_owned(),
            file_type: "text".to_owned(),
            have_rev: "head".to_owned(),
            opened_at: "2026-09-13T21:00:00.000Z".to_owned(),
            auto: None,
            moved_from: None,
        }
    }

    fn remove_fixture(root: PathBuf) {
        fs::remove_dir_all(root).required("remove repair fixture");
    }

    #[test]
    fn missing_workspace_repair_drops_missing_add() {
        let (store, root, repository) = fixture("missing-add");
        store
            .open_file("default", opened("ghost.txt", "add"), "opened")
            .required("open missing add");

        let result = store
            .repair_missing_workspace_opened(&repository, "repaired")
            .required("repair missing add");
        assert_eq!(result.dropped.len(), 1);
        assert_eq!(result.dropped[0].heal, MissingWorkspaceHeal::Drop);
        // A missing file must not pass through the store's default-state fallback.
        let bytes = fs::read(store.pending_path()).required("read persisted repaired state");
        let persisted: PendingState =
            serde_json::from_slice(&bytes).required("parse persisted repaired state");
        assert!(persisted.changelists["default"].files.is_empty());
        remove_fixture(root);
    }

    #[test]
    fn missing_workspace_repair_restores_edit_from_head() {
        let (store, root, repository) = fixture("restorable-edit");
        store
            .open_file("default", opened("tracked.txt", "edit"), "opened")
            .required("open missing edit");
        fs::remove_file(root.join("tracked.txt")).required("remove tracked file");
        repository
            .set_local_config_value("core.autocrlf", "false")
            .required("set deterministic checkout policy");
        let result = store
            .repair_missing_workspace_opened(&repository, "repaired")
            .required("repair restorable edit");
        assert_eq!(result.restored.len(), 1);
        assert_eq!(
            fs::read(root.join("tracked.txt")).required("read restored file"),
            b"head bytes\n"
        );
        remove_fixture(root);
    }

    #[test]
    fn missing_workspace_repair_drops_unrestorable_edit() {
        let (store, root, repository) = fixture("unrestorable-edit");
        store
            .open_file("default", opened("never.txt", "edit"), "opened")
            .required("open unrestorable edit");

        let result = store
            .repair_missing_workspace_opened(&repository, "repaired")
            .required("repair unrestorable edit");
        assert_eq!(result.dropped.len(), 1);
        assert_eq!(result.dropped[0].heal, MissingWorkspaceHeal::Drop);
        remove_fixture(root);
    }

    #[test]
    fn missing_workspace_repair_excludes_delete_records() {
        let (store, root, repository) = fixture("delete-exclusion");
        store
            .open_file("default", opened("deleted.txt", "delete"), "opened")
            .required("open delete");

        let result = store
            .repair_missing_workspace_opened(&repository, "repaired")
            .required("repair delete exclusion");
        assert!(result.dropped.is_empty());
        assert!(result.restored.is_empty());
        assert_eq!(
            store
                .read("read")
                .required("read delete exclusion state")
                .changelists["default"]
                .files
                .len(),
            1
        );
        remove_fixture(root);
    }

    #[test]
    fn missing_workspace_repair_cleans_chunk_assignments() {
        let (store, root, repository) = fixture("chunk-cleanup");
        store
            .create_changelist("feature", "Feature work", "created")
            .required("create feature changelist");
        store
            .open_file("feature", opened("ghost.txt", "add"), "opened")
            .required("open feature missing add");
        let mut state = store.read("read").required("read chunk cleanup state");
        state
            .chunk_ownership
            .get_or_insert_with(BTreeMap::new)
            .insert(
                "//depot/ghost.txt".to_owned(),
                vec![ChunkAssignment {
                    head_start: 0,
                    head_lines: 1,
                    cl: "feature".to_owned(),
                    sig: None,
                }],
            );
        sidecar::write_pending(&store.pending_path(), &state).required("persist chunk assignment");

        let result = store
            .repair_missing_workspace_opened(&repository, "repaired")
            .required("repair chunk cleanup");
        assert_eq!(result.dropped.len(), 1);
        let state = store.read("read").required("read cleaned chunk state");
        assert!(state.chunk_ownership.is_none());
        assert!(!state.changelists.contains_key("feature"));
        remove_fixture(root);
    }

    #[test]
    fn missing_workspace_repair_second_call_is_idempotent() {
        let (store, root, repository) = fixture("idempotent");
        store
            .open_file("default", opened("ghost.txt", "add"), "opened")
            .required("open idempotent ghost");
        let first = store
            .repair_missing_workspace_opened(&repository, "repaired")
            .required("first idempotent repair");
        let after_first =
            fs::read_to_string(store.pending_path()).required("read after first repair");
        let second = store
            .repair_missing_workspace_opened(&repository, "repaired-again")
            .required("second idempotent repair");
        let after_second =
            fs::read_to_string(store.pending_path()).required("read after second repair");

        assert_eq!(first.dropped.len(), 1);
        assert!(second.dropped.is_empty());
        assert!(second.restored.is_empty());
        assert!(second.retained.is_empty());
        assert_eq!(after_first, after_second);
        remove_fixture(root);
    }
}

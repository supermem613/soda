use super::WorkspaceContext;
use crate::sidecar::{OpenedFile, PendingState};
use crate::workspace::{
    classify_workspace_bytes, classify_workspace_file, normalize_workspace_path, DEFAULT_CHANGELIST,
};
use crate::CliCommandError;
use git2::{Status, StatusOptions};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

struct ScopedStatusPlan {
    changes: Vec<(String, git2::Status)>,
    fallback: Vec<String>,
}

fn scoped_status_scan_plan(
    repository: &crate::git_engine::GitRepository,
    specs: &[String],
) -> Result<ScopedStatusPlan, CliCommandError> {
    let mut unique_specs = Vec::<&str>::new();
    let mut seen_specs = BTreeSet::<String>::new();
    for spec in specs {
        if seen_specs.insert(spec.clone()) {
            unique_specs.push(spec);
        }
    }
    // WHY: Resolving HEAD before the one-path status scan added 14 ms to preview.
    // One path must use that scan without the read. The read also fails submit when HEAD is not a commit.
    // Two or more paths still resolve HEAD and use the direct probe.
    if unique_specs.len() < 2 {
        return Ok(ScopedStatusPlan {
            changes: Vec::new(),
            fallback: unique_specs.into_iter().map(str::to_owned).collect(),
        });
    }

    let Some(head) = repository
        .optional_head_commit()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
    else {
        return Ok(ScopedStatusPlan {
            changes: Vec::new(),
            fallback: unique_specs.into_iter().map(str::to_owned).collect(),
        });
    };

    let index = repository
        .native_repository()
        .index()
        .map_err(|error| CliCommandError::Failed(format!("could not read Git index: {error}")))?;
    let mut probe_specs = Vec::<&str>::new();
    let mut probe_positions = Vec::<usize>::new();
    let mut skip_worktree = vec![false; unique_specs.len()];
    for (position, spec) in unique_specs.iter().enumerate() {
        if index.get_path(Path::new(spec), 0).is_some_and(|entry| {
            entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
        }) {
            skip_worktree[position] = true;
        } else {
            probe_specs.push(spec);
            probe_positions.push(position);
        }
    }

    let mut decisions = vec![None; unique_specs.len()];
    if !probe_specs.is_empty() {
        repository
            .probe_tracked_regular_worktree_statuses(head, &probe_specs, |position, outcome| {
                let unique_position = probe_positions[position];
                decisions[unique_position] = match outcome {
                    Some((_, Some(_))) => Some(Status::WT_MODIFIED),
                    Some((_, None)) => Some(Status::WT_DELETED),
                    None => Some(Status::empty()),
                };
            })
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    }

    let mut changes = Vec::new();
    let mut fallback = Vec::new();
    for (position, spec) in unique_specs.iter().enumerate() {
        if skip_worktree[position] {
            fallback.push((*spec).to_owned());
        } else {
            match decisions[position] {
                Some(status) if status.is_empty() => {}
                Some(status) => changes.push(((*spec).to_owned(), status)),
                None => fallback.push((*spec).to_owned()),
            }
        }
    }
    Ok(ScopedStatusPlan { changes, fallback })
}

pub(crate) fn reconcile_auto_discovered_submit_files(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    pathspecs: Option<&[String]>,
) -> Result<bool, CliCommandError> {
    reconcile_auto_discovered_submit_files_scoped(
        context,
        state,
        timestamp,
        &BTreeSet::new(),
        pathspecs,
    )
}

pub(crate) fn reconcile_auto_discovered_submit_files_forced(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    forced_paths: &BTreeSet<String>,
) -> Result<bool, CliCommandError> {
    reconcile_auto_discovered_submit_files_scoped(context, state, timestamp, forced_paths, None)
}

pub(crate) fn reconcile_auto_discovered_submit_files_scoped(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    forced_paths: &BTreeSet<String>,
    pathspecs: Option<&[String]>,
) -> Result<bool, CliCommandError> {
    let mut phases = crate::perf::Steps::start("reconcile:scan-status");
    let repository = context.repository.native_repository();
    let scoped = pathspecs
        .filter(|specs| !specs.is_empty() && specs.iter().all(|spec| !spec.contains('\0')));
    let plan = scoped
        .map(|specs| scoped_status_scan_plan(&context.repository, specs))
        .transpose()?;
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    if let Some(plan) = plan.as_ref() {
        options.disable_pathspec_match(true);
        for spec in &plan.fallback {
            options.pathspec(spec);
        }
    }
    let fast_repo = if scoped.is_some() {
        None
    } else {
        context
            .repository
            .open_fast_clean_status_repository()
            .map_err(|error| {
                CliCommandError::Failed(format!("could not read worktree status: {error}"))
            })?
    };
    if fast_repo.is_some() {
        options.no_refresh(true);
    }
    let status_repository = fast_repo.as_ref().unwrap_or(repository);
    let statuses = if scoped.is_some() && plan.as_ref().is_some_and(|plan| plan.fallback.is_empty())
    {
        None
    } else {
        let _phase = crate::perf::span("status:libgit2-scan");
        Some(
            status_repository
                .statuses(Some(&mut options))
                .map_err(|error| {
                    CliCommandError::Failed(format!("could not read worktree status: {error}"))
                })?,
        )
    };
    phases.next("reconcile:classify");
    let head_tree = repository.head().and_then(|head| head.peel_to_tree()).ok();
    let mut moved_from_paths = BTreeSet::new();
    let mut untrack_paths = BTreeSet::new();
    let mut default_opened_paths = std::collections::HashSet::new();
    let mut named_files_by_path = std::collections::HashMap::<String, Vec<&OpenedFile>>::new();
    for (name, changelist) in &state.changelists {
        for file in &changelist.files {
            if name == DEFAULT_CHANGELIST {
                default_opened_paths.insert(normalize_workspace_path(&file.workspace_path));
            } else {
                named_files_by_path
                    .entry(normalize_workspace_path(&file.workspace_path))
                    .or_default()
                    .push(file);
            }
            if file.action == "move" {
                if let Some(moved_from) = file.moved_from.as_deref() {
                    moved_from_paths.insert(normalize_workspace_path(moved_from));
                }
            } else if file.action == crate::workspace::UNTRACK_ACTION {
                untrack_paths.insert(normalize_workspace_path(&file.workspace_path));
            }
        }
    }
    let mut discovered = Vec::<OpenedFile>::new();
    let mut untyped = Vec::<(usize, PathBuf)>::new();
    let mut has_staged_or_conflicted = false;
    let mut normalizer = context.repository.worktree_status_normalizer();
    let mut status_entries = Vec::<(String, Status, bool)>::new();
    let mut direct_paths = BTreeSet::<String>::new();
    if let Some(plan) = plan.as_ref() {
        for (path, status) in &plan.changes {
            let workspace_path = path.replace('\\', "/");
            let normalized_path = normalize_workspace_path(&workspace_path);
            if direct_paths.insert(normalized_path) {
                status_entries.push((workspace_path, *status, false));
            }
        }
    }
    if let Some(statuses) = statuses.as_ref() {
        for entry in statuses.iter() {
            let raw_status = entry.status();
            if raw_status.intersects(
                Status::INDEX_NEW
                    | Status::INDEX_MODIFIED
                    | Status::INDEX_DELETED
                    | Status::INDEX_RENAMED
                    | Status::INDEX_TYPECHANGE
                    | Status::CONFLICTED,
            ) {
                has_staged_or_conflicted = true;
            }
            let raw_path = entry.path().map_err(|error| {
                CliCommandError::Failed(format!("could not read Git worktree path: {error}"))
            })?;
            let workspace_path = raw_path.replace('\\', "/");
            let normalized_path = normalize_workspace_path(&workspace_path);
            if !direct_paths.contains(&normalized_path) {
                status_entries.push((workspace_path, raw_status, true));
            }
        }
    }
    if !direct_paths.is_empty() {
        status_entries.sort_by(|left, right| left.0.cmp(&right.0));
    }

    for (workspace_path, raw_status, from_git) in status_entries {
        let normalized_path = normalize_workspace_path(&workspace_path);
        if normalized_path == ".sd" || normalized_path.starts_with(".sd/") {
            continue;
        }
        if crate::git_engine::is_nested_repository_entry(&workspace_path) {
            continue;
        }
        if moved_from_paths.contains(&normalized_path)
            || untrack_paths.contains(&normalized_path)
            || default_opened_paths.contains(&normalized_path)
        {
            continue;
        }
        let status = if forced_paths.contains(&normalized_path) {
            let mut forced = raw_status;
            if !forced.intersects(
                Status::WT_MODIFIED
                    | Status::WT_NEW
                    | Status::WT_DELETED
                    | Status::WT_RENAMED
                    | Status::WT_TYPECHANGE,
            ) {
                forced.insert(Status::WT_MODIFIED);
            }
            forced
        } else {
            if from_git {
                let _sample = crate::perf::sample("reconcile:normalize-file");
                normalizer
                    .normalize(Path::new(&workspace_path), raw_status)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?
            } else {
                raw_status
            }
        };
        if !status.intersects(
            Status::WT_NEW
                | Status::WT_MODIFIED
                | Status::WT_DELETED
                | Status::WT_RENAMED
                | Status::WT_TYPECHANGE,
        ) {
            continue;
        }
        if !state.changelists.contains_key(DEFAULT_CHANGELIST) {
            return Err(CliCommandError::Failed(
                "default changelist does not exist".to_owned(),
            ));
        }

        let named_files = named_files_by_path
            .get(&normalized_path)
            .map_or(&[][..], Vec::as_slice);
        let action = if status.contains(Status::WT_RENAMED) {
            "move"
        } else if status.contains(Status::WT_NEW) {
            "add"
        } else if status.contains(Status::WT_DELETED) {
            "delete"
        } else {
            "edit"
        };
        if !named_files.is_empty() {
            // WHY: Without assigned chunks the named changelist owns the whole file, so its
            // contents do not matter. Reading them was the largest cost of a bulk revert.
            if !named_files
                .iter()
                .any(|file| crate::workspace_ops::has_chunk_assignments(state, &file.depot_path))
            {
                continue;
            }
            let head = context
                .repository
                .read_head_worktree_form(Path::new(&workspace_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let work = context
                .repository
                .read_worktree_bytes(Path::new(&workspace_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if !named_files.iter().any(|file| {
                crate::workspace_ops::file_has_visible_chunks_for_changelist(
                    state,
                    DEFAULT_CHANGELIST,
                    file,
                    head.as_deref(),
                    work.as_deref(),
                )
            }) {
                continue;
            }
        }

        let head_entry = if action == "add" {
            None
        } else {
            head_tree
                .as_ref()
                .and_then(|tree| tree.get_path(Path::new(&workspace_path)).ok())
        };
        let file_type = if action == "delete" {
            head_entry
                .as_ref()
                .and_then(|entry| repository.find_blob(entry.id()).ok())
                .map(|blob| classify_workspace_bytes(Path::new(&workspace_path), blob.content()))
                .unwrap_or_else(|| classify_workspace_bytes(Path::new(&workspace_path), &[]))
                .as_str()
                .to_owned()
        } else {
            untyped.push((discovered.len(), context.repo_root.join(&workspace_path)));
            String::new()
        };
        let have_rev = if action == "add" {
            "0".to_owned()
        } else {
            head_entry
                .as_ref()
                .map(|entry| entry.id().to_string())
                .unwrap_or_else(|| "head".to_owned())
        };
        let depot_path = format!("//depot/{workspace_path}");
        discovered.push(OpenedFile {
            workspace_path,
            depot_path,
            action: action.to_owned(),
            file_type,
            have_rev,
            opened_at: timestamp.to_owned(),
            auto: Some(true),
            moved_from: None,
        });
    }
    normalizer
        .finish()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;

    phases.next("reconcile:detect-file-types");
    // WHY: The first open of a changed file waits on the virus scanner, so one thread per file
    // in turn made this the largest submit cost.
    let file_types =
        crate::parallel::map_ordered(&untyped, |(_, path)| classify_workspace_file(path));
    for ((index, _), file_type) in untyped.iter().zip(file_types) {
        file_type
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
            .as_str()
            .clone_into(&mut discovered[*index].file_type);
    }

    if !discovered.is_empty() {
        let default = state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .ok_or_else(|| {
                CliCommandError::Failed("default changelist does not exist".to_owned())
            })?;
        default.files.extend(discovered);
        default.updated_at = timestamp.to_owned();
    }
    Ok(has_staged_or_conflicted)
}

pub(crate) fn reconcile_auto_discovered_files(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
) -> Result<(), CliCommandError> {
    reconcile_auto_discovered_submit_files(context, state, timestamp, None).map(|_| ())
}

pub(crate) fn reconcile_auto_discovered_files_scoped(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    pathspecs: Option<&[String]>,
) -> Result<(), CliCommandError> {
    reconcile_auto_discovered_submit_files_scoped(
        context,
        state,
        timestamp,
        &BTreeSet::new(),
        pathspecs,
    )
    .map(|_| ())
}

pub(crate) fn reconcile_auto_discovered_files_with_lock(
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<(), crate::workspace_store::WorkspaceStoreError> {
    reconcile_auto_discovered_files_with_forced_lock(context, timestamp, &BTreeSet::new())
}

pub(crate) fn reconcile_auto_discovered_files_scoped_with_lock(
    context: &WorkspaceContext,
    timestamp: &str,
    pathspecs: Option<&[String]>,
) -> Result<(), crate::workspace_store::WorkspaceStoreError> {
    context.store.with_pending_lock(timestamp, |state| {
        reconcile_auto_discovered_submit_files_scoped(
            context,
            state,
            timestamp,
            &BTreeSet::new(),
            pathspecs,
        )
        .map(|_| ())
        .map_err(|error| crate::workspace_store::WorkspaceStoreError::Reconcile(error.message()))
    })
}

pub(crate) fn reconcile_auto_discovered_files_with_forced_lock(
    context: &WorkspaceContext,
    timestamp: &str,
    forced_paths: &BTreeSet<String>,
) -> Result<(), crate::workspace_store::WorkspaceStoreError> {
    context.store.with_pending_lock(timestamp, |state| {
        reconcile_auto_discovered_submit_files_forced(context, state, timestamp, forced_paths)
            .map(|_| ())
            .map_err(|error| {
                crate::workspace_store::WorkspaceStoreError::Reconcile(error.message())
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;
    use git2::{Repository, RepositoryInitOptions, Signature};
    use std::fs;
    use std::path::{Path, PathBuf};
    use uuid::Uuid;

    struct UniqueTempRepository {
        root: PathBuf,
    }

    impl UniqueTempRepository {
        fn new() -> Self {
            let root = std::env::temp_dir()
                .join("soda-auto-discover")
                .join(Uuid::new_v4().to_string());
            fs::create_dir_all(&root).required("create test repository directory");

            let mut options = RepositoryInitOptions::new();
            options.initial_head("main");
            let repository =
                Repository::init_opts(&root, &options).required("initialize test repository");
            let mut config = repository.config().required("open test repository config");
            config
                .set_str("core.autocrlf", "false")
                .required("disable test repository autocrlf");
            config
                .set_str("core.eol", "lf")
                .required("set test repository eol");
            config
                .set_str("user.name", "Soda Status Test")
                .required("set test repository user name");
            config
                .set_str("user.email", "soda-status@example.invalid")
                .required("set test repository user email");

            for name in ["clean.txt", "edit.txt", "delete.txt", "staged.txt"] {
                fs::write(root.join(name), format!("{name}\n"))
                    .required("write initial tracked file");
            }

            let mut index = repository.index().required("open test repository index");
            for name in ["clean.txt", "edit.txt", "delete.txt", "staged.txt"] {
                index
                    .add_path(Path::new(name))
                    .required("add initial tracked file");
            }
            index.write().required("write initial test index");

            let tree_id = index.write_tree().required("write initial test tree");
            let tree = repository
                .find_tree(tree_id)
                .required("find initial test tree");
            let signature = Signature::now("Soda Status Test", "soda-status@example.invalid")
                .required("create test signature");
            repository
                .commit(
                    Some("refs/heads/main"),
                    &signature,
                    &signature,
                    "initial status fixture",
                    &tree,
                    &[],
                )
                .required("create initial test commit");
            repository
                .set_head("refs/heads/main")
                .required("set test repository head");
            repository
                .checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
                .required("check out initial test commit");

            Self { root }
        }
    }

    impl Drop for UniqueTempRepository {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn scoped_status_scan_plan_probes_clean_modified_deleted() {
        let fixture = UniqueTempRepository::new();
        fs::write(fixture.root.join("edit.txt"), "edited\n").required("modify edit.txt");
        fs::remove_file(fixture.root.join("delete.txt")).required("delete delete.txt");

        let repository = crate::git_engine::GitRepository::discover(&fixture.root)
            .required("discover status fixture");
        let specs = vec![
            "clean.txt".to_owned(),
            "edit.txt".to_owned(),
            "delete.txt".to_owned(),
        ];
        let plan = scoped_status_scan_plan(&repository, &specs).required("scan scoped status");

        assert_eq!(
            plan.fallback,
            Vec::<String>::new(),
            "known tracked paths should not need a Git status scan"
        );
        assert_eq!(
            plan.changes,
            vec![
                ("edit.txt".to_owned(), git2::Status::WT_MODIFIED),
                ("delete.txt".to_owned(), git2::Status::WT_DELETED),
            ]
        );
    }

    #[test]
    fn scoped_status_scan_plan_retains_staged_and_untracked_fallback() {
        let fixture = UniqueTempRepository::new();
        fs::write(fixture.root.join("staged.txt"), "staged changed\n")
            .required("modify staged.txt");

        let native = Repository::open(&fixture.root).required("open staged status fixture");
        let mut index = native.index().required("open staged status fixture index");
        index
            .add_path(Path::new("staged.txt"))
            .required("stage staged.txt");
        index.write().required("write staged status fixture index");
        fs::write(fixture.root.join("untracked.txt"), "untracked\n")
            .required("write untracked.txt");

        let repository = crate::git_engine::GitRepository::discover(&fixture.root)
            .required("discover staged status fixture");
        let specs = vec!["staged.txt".to_owned(), "untracked.txt".to_owned()];
        let plan = scoped_status_scan_plan(&repository, &specs)
            .required("scan staged and untracked status");

        assert!(plan.changes.is_empty());
        assert_eq!(plan.fallback, specs);
    }

    #[test]
    fn scoped_status_scan_plan_keeps_one_tracked_path_on_status_fallback() {
        let fixture = UniqueTempRepository::new();
        fs::write(fixture.root.join("edit.txt"), "edited\n").required("modify edit.txt");

        let repository = crate::git_engine::GitRepository::discover(&fixture.root)
            .required("discover one-path status fixture");
        let plan = scoped_status_scan_plan(&repository, &["edit.txt".to_owned()])
            .required("scan one scoped path");

        assert!(
            plan.changes.is_empty(),
            "one scoped path must stay on the status scan"
        );
        assert_eq!(plan.fallback, vec!["edit.txt".to_owned()]);
    }

    #[test]
    fn scoped_status_scan_plan_one_path_does_not_require_resolvable_head() {
        let fixture = UniqueTempRepository::new();
        let blob_id = {
            let repository = Repository::open(&fixture.root).required("open one-path fixture");
            repository
                .blob(b"not-a-commit\n")
                .required("write non-commit HEAD target")
        };
        fs::write(
            fixture
                .root
                .join(".git")
                .join("refs")
                .join("heads")
                .join("main"),
            format!("{blob_id}\n"),
        )
        .required("point HEAD at a non-commit");

        let repository = crate::git_engine::GitRepository::discover(&fixture.root)
            .required("discover one-path fixture with unresolved HEAD");
        let plan = scoped_status_scan_plan(&repository, &["edit.txt".to_owned()])
            .required("one scoped path must not read HEAD");

        assert!(plan.changes.is_empty());
        assert_eq!(plan.fallback, vec!["edit.txt".to_owned()]);
    }
}

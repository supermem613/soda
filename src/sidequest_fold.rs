use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde_json::{json, Value};

use crate::config::{ConfigKey, ConfigResolver, ConfigSource};
use crate::git_engine::{GitRepository, GitRepositoryError, GitSignature, WorktreeEntry};
use crate::sidequest_registry::{
    mutate_global_sidequests, read_global_sidequests, SidequestEntry, SidequestRegistry,
    SidequestStoreError,
};

#[derive(Debug)]
pub enum SidequestFoldError {
    Disabled,
    InvalidInput(String),
    Missing(String),
    CheckFailed(Box<crate::sidequest_process::CheckFailed>),
    Store(SidequestStoreError),
    Git(GitRepositoryError),
    Io { path: PathBuf, detail: String },
    Clock(String),
}

impl fmt::Display for SidequestFoldError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => formatter.write_str(crate::config::SIDEQUEST_DISABLED_MESSAGE),
            Self::InvalidInput(message) | Self::Missing(message) | Self::Clock(message) => {
                formatter.write_str(message)
            }
            Self::CheckFailed(error) => formatter.write_str(&error.message()),
            Self::Store(error) => error.fmt(formatter),
            Self::Git(error) => error.fmt(formatter),
            Self::Io { path, detail } => write!(formatter, "{detail}: {}", path.display()),
        }
    }
}

impl std::error::Error for SidequestFoldError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::Git(error) => Some(error),
            Self::Disabled
            | Self::InvalidInput(_)
            | Self::Missing(_)
            | Self::CheckFailed(_)
            | Self::Io { .. }
            | Self::Clock(_) => None,
        }
    }
}

impl From<SidequestStoreError> for SidequestFoldError {
    fn from(error: SidequestStoreError) -> Self {
        Self::Store(error)
    }
}

impl From<crate::stream::StreamError> for SidequestFoldError {
    fn from(error: crate::stream::StreamError) -> Self {
        Self::InvalidInput(error.to_string())
    }
}

impl From<GitRepositoryError> for SidequestFoldError {
    fn from(error: GitRepositoryError) -> Self {
        Self::Git(error)
    }
}

impl From<crate::merge::MergeError> for SidequestFoldError {
    fn from(error: crate::merge::MergeError) -> Self {
        Self::InvalidInput(error.to_string())
    }
}

pub fn run(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestFoldError> {
    let verb = args.first().ok_or_else(|| {
        SidequestFoldError::InvalidInput("sidequest fold verb is required".to_owned())
    })?;

    match verb.as_str() {
        "refresh" => refresh(args, repo_root, home_dir),
        "finish" => finish(args, repo_root, home_dir).map(|value| match value {
            Value::Array(_) => value,
            record => Value::Array(vec![record]),
        }),
        other => Err(SidequestFoldError::InvalidInput(format!(
            "unknown sidequest fold verb: {other}"
        ))),
    }
}

fn require_sidequests_enabled(
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<(), SidequestFoldError> {
    let enabled = crate::config::sidequests_enabled_for_repo(repo_root, home_dir)
        .map_err(|error| SidequestFoldError::InvalidInput(error.to_string()))?;
    if !enabled {
        return Err(SidequestFoldError::Disabled);
    }
    Ok(())
}

fn refresh(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestFoldError> {
    if repo_root.is_some() {
        require_sidequests_enabled(repo_root, home_dir)?;
    }
    let name = required_name(args, "refresh")?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    require_sidequests_enabled(Some(Path::new(&entry.repo_root)), home_dir)?;
    let repository = GitRepository::discover(&entry.repo_root)?;
    let origin_tip = reference_target(&repository, &entry.origin_ref)?;
    let stream_ref = stream_reference(&entry.stream);
    let stream_tip = reference_target(&repository, &stream_ref)?;
    let sidequest_repository = GitRepository::discover(&entry.path)?;

    if origin_tip.to_string() == entry.base_sha {
        record_refresh(home_dir, &name, &entry.base_sha)?;
        return Ok(json!({
            "baseSha": entry.base_sha,
            "name": name,
            "status": "up-to-date",
        }));
    }
    ensure_clean(&sidequest_repository, &name)?;

    if stream_tip.to_string() == entry.base_sha {
        repository.update_reference_cas(&stream_ref, origin_tip, Some(stream_tip))?;
        sidequest_repository.checkout_detached(origin_tip)?;
        record_refresh(home_dir, &name, &origin_tip.to_string())?;
        return Ok(json!({
            "baseSha": origin_tip.to_string(),
            "name": name,
            "status": "refreshed",
        }));
    }

    let base = parse_commit(&entry.base_sha, "baseSha")?;
    let merge = repository.merge_commits(base, stream_tip, origin_tip)?;
    if !merge.conflicts.is_empty() {
        crate::merge::record_sidequest_refresh(crate::merge::SidequestRefreshInput {
            sidequest_path: Path::new(&entry.path),
            name: &name,
            stream_ref: &stream_ref,
            current: stream_tip,
            incoming: origin_tip,
            base,
            partial_tree: merge.partial_tree,
            conflict_list: &merge.conflicts,
        })?;
        return Ok(json!({
            "conflicts": merge
                .conflicts
                .iter()
                .map(|conflict| conflict.path.clone())
                .collect::<Vec<_>>(),
            "name": name,
            "status": "conflicted",
        }));
    }

    repository.require_commit_allowed()?;
    let signature = current_signature(
        home_dir,
        Path::new(&entry.repo_root),
        Path::new(&entry.path),
    )?;
    let refreshed_tip = repository.commit_object(
        merge.partial_tree,
        &[stream_tip, origin_tip],
        &format!("Refresh sidequest {name}"),
        &signature,
        &signature,
    )?;
    repository.update_reference_cas(&stream_ref, refreshed_tip, Some(stream_tip))?;
    sidequest_repository.checkout_detached(refreshed_tip)?;
    record_refresh(home_dir, &name, &origin_tip.to_string())?;

    Ok(json!({
        "baseSha": origin_tip.to_string(),
        "name": name,
        "status": "refreshed",
    }))
}

fn finish(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestFoldError> {
    if repo_root.is_some() {
        require_sidequests_enabled(repo_root, home_dir)?;
    }
    let options = parse_finish_args(args)?;
    if options.description.is_some()
        && options.name.is_none()
        && (options.owner.is_some() || options.all)
    {
        return Err(SidequestFoldError::InvalidInput(
            "description cannot be applied to a batch finish. One authored description cannot describe several independent folds."
                .to_owned(),
        ));
    }
    if options.name.is_none() && (options.owner.is_some() || options.all) {
        return finish_batch(&options, repo_root, home_dir);
    }
    let name = options.name.clone().ok_or_else(|| {
        SidequestFoldError::InvalidInput("sidequest finish requires a name".to_owned())
    })?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    require_sidequests_enabled(Some(Path::new(&entry.repo_root)), home_dir)?;
    if let Some(owner) = &options.owner {
        if entry.owner.as_deref() != Some(owner.as_str()) {
            return Err(SidequestFoldError::InvalidInput(format!(
                "sidequest {name} owner does not match {owner}"
            )));
        }
    }

    match entry.state.as_str() {
        "orphaned" => {
            return Err(SidequestFoldError::InvalidInput(format!(
                "sidequest {name} is orphaned and cannot be finished"
            )))
        }
        "published" => {
            return Err(SidequestFoldError::InvalidInput(format!(
                "sidequest {name} is published and cannot be finished locally"
            )))
        }
        _ => {}
    }

    if let Some(caller) = repo_root.filter(|_| entry.repo_identity.is_some()) {
        let matches = crate::workspace_init::try_repo_identity(caller)
            .ok()
            .flatten()
            .is_some_and(|identity| {
                entry
                    .repo_identity
                    .as_deref()
                    .is_some_and(|entry_identity| {
                        crate::workspace_init::same_repo_identity(entry_identity, identity.as_str())
                    })
            });
        if !matches {
            return Err(no_such_sidequest(&name));
        }
    }

    let caller = repo_root.ok_or_else(|| {
        SidequestFoldError::InvalidInput(
            "sidequest finish must run from the origin worktree or from inside the sidequest"
                .to_owned(),
        )
    })?;
    let recorded_repository = GitRepository::discover(&entry.repo_root)?;
    let origin_path = resolve_origin_path(&entry, &registry, &recorded_repository)?;
    let from_inside = same_path(caller, Path::new(&entry.path));
    let from_origin = same_path(caller, &origin_path);
    if !from_inside && !from_origin {
        return Err(SidequestFoldError::InvalidInput(
            "sidequest finish must run from the origin worktree or from inside the sidequest"
                .to_owned(),
        ));
    }
    if options.dry_run {
        return preview_finish(&entry, &origin_path, home_dir);
    }

    let bypass = finish_check_boundary(
        Path::new(&entry.repo_root),
        home_dir,
        Path::new(&entry.path),
        &entry.name,
        &entry.stream,
        options.force,
    )?;
    let repository = GitRepository::discover(&origin_path)?;
    let origin_tip = reference_target(&repository, &entry.origin_ref)?;
    let stream_ref = stream_reference(&entry.stream);
    let stream_tip = reference_target(&repository, &stream_ref)?;

    if origin_tip.to_string() != entry.base_sha {
        return Err(SidequestFoldError::InvalidInput(format!(
            "sidequest {name} must be refreshed before it can be finished"
        )));
    }

    let base = parse_commit(&entry.base_sha, "baseSha")?;
    let sidequest_path = Path::new(&entry.path);
    let sidequest_exists = path_exists(sidequest_path)?;
    if sidequest_exists {
        let sidequest_repository = GitRepository::discover(sidequest_path)?;
        ensure_clean(&sidequest_repository, &name)?;
    }

    if stream_tip == origin_tip || repository.is_ancestor(stream_tip, origin_tip)? {
        ensure_origin_fold_is_clean(&repository, &name, from_inside, &[])?;
        restore_origin_git_interlock(&origin_path)?;
        record_finish_bypass(home_dir, &entry, bypass.as_deref())?;
        let status = prune_sidequest(PruneSidequestInput {
            repository: &repository,
            stream_ref: &stream_ref,
            stream_tip,
            sidequest_exists,
            sidequest_path,
            home_dir,
            entry: &entry,
            merged_commit: origin_tip.to_string(),
            from_inside,
        })?;
        return Ok(finish_receipt(
            &name,
            origin_tip,
            &[],
            status,
            bypass.as_deref(),
        ));
    }

    let merge = repository.merge_commits(base, origin_tip, stream_tip)?;
    if !merge.conflicts.is_empty() {
        return Ok(json!({
            "conflicts": merge
                .conflicts
                .iter()
                .map(|conflict| conflict.path.clone())
                .collect::<Vec<_>>(),
            "name": name,
            "status": "conflicted",
        }));
    }
    ensure_origin_fold_is_clean(&repository, &name, from_inside, &merge.touched_paths)?;

    repository.require_commit_allowed()?;
    restore_origin_git_interlock(&origin_path)?;
    let signature = current_signature(
        home_dir,
        Path::new(&entry.repo_root),
        Path::new(&entry.repo_root),
    )?;
    let merged_commit = repository.commit_object(
        merge.partial_tree,
        &[origin_tip, stream_tip],
        &fold_message(&name, options.description.as_deref(), bypass.as_deref()),
        &signature,
        &signature,
    )?;
    repository.update_reference_cas(&entry.origin_ref, merged_commit, Some(origin_tip))?;
    if from_inside {
        repository.checkout_detached(merged_commit)?;
    } else {
        for path in &merge.touched_paths {
            repository.checkout_path_at(merged_commit, path)?;
        }
        repository.set_head_detached(merged_commit)?;
    }
    if let Some(branch) = entry.origin_ref.strip_prefix("refs/heads/") {
        repository.attach_branch(branch, merged_commit)?;
    }
    record_finish_bypass(home_dir, &entry, bypass.as_deref())?;
    let status = prune_sidequest(PruneSidequestInput {
        repository: &repository,
        stream_ref: &stream_ref,
        stream_tip,
        sidequest_exists,
        sidequest_path,
        home_dir,
        entry: &entry,
        merged_commit: merged_commit.to_string(),
        from_inside,
    })?;

    Ok(finish_receipt(
        &name,
        merged_commit,
        &[origin_tip, stream_tip],
        status,
        bypass.as_deref(),
    ))
}

fn restore_origin_git_interlock(origin_path: &Path) -> Result<(), SidequestFoldError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SidequestFoldError::Clock("system clock is before Unix epoch".to_owned()))?
        .as_millis()
        .to_string();
    crate::workspace_init::initialize(origin_path, timestamp).map_err(|error| {
        SidequestFoldError::InvalidInput(format!(
            "could not restore origin workspace metadata before sidequest cleanup: {error}"
        ))
    })?;
    crate::interlock::inspect_git_interlock(origin_path)
        .and_then(|inspection| {
            if inspection.healthy && inspection.is_managed {
                Ok(inspection)
            } else {
                crate::interlock::install_git_interlock(origin_path)
            }
        })
        .map_err(|error| {
            SidequestFoldError::InvalidInput(format!(
                "could not restore origin git interlock before sidequest cleanup: {error}"
            ))
        })?;
    Ok(())
}

fn preview_finish(
    entry: &SidequestEntry,
    origin_path: &Path,
    home_dir: &Path,
) -> Result<Value, SidequestFoldError> {
    let repository = GitRepository::discover(origin_path)?;
    let current = reference_target(&repository, &entry.origin_ref)?;
    let incoming = reference_target(&repository, &stream_reference(&entry.stream))?;
    parse_commit(&entry.base_sha, "baseSha")?;
    if path_exists(Path::new(&entry.path))? {
        ensure_clean(&GitRepository::discover(&entry.path)?, &entry.name)?;
    }
    let stale = current.to_string() != entry.base_sha;
    let resolved = ConfigResolver::new(
        home_dir,
        Some(PathBuf::from(&entry.repo_root)),
        BTreeMap::new(),
    )
    .resolve(ConfigKey::SidequestFinishCheck)
    .map_err(|error| SidequestFoldError::InvalidInput(error.to_string()))?;
    let configured = resolved
        .as_ref()
        .map(|item| item.value.as_str())
        .filter(|value| crate::sidequest_process::check_is_configured(Some(*value)));
    let check_plan =
        crate::sidequest_process::preview_check_plan(Path::new(&entry.path), configured)
            .map_err(SidequestFoldError::InvalidInput)?;
    Ok(json!({
        "status": "planned",
        "name": entry.name,
        "stream": entry.stream,
        "stale": stale,
        "current": current.to_string(),
        "incoming": incoming.to_string(),
        "base": entry.base_sha,
        "tip": incoming.to_string(),
        "finishCheck": {
            "configured": check_plan.configured,
            "mode": check_plan.mode,
            "command": check_plan.command,
            "cwd": entry.path,
        },
        "review": {
            "diffCommand": format!("sd diff -s {}", entry.name),
            "vdiffCommand": format!("sd vdiff -s {}", entry.name),
        },
        "next": [format!(
            "sd sidequest {} {}",
            if stale { "refresh" } else { "finish" },
            entry.name,
        )],
    }))
}

fn resolve_origin_path(
    entry: &SidequestEntry,
    registry: &SidequestRegistry,
    recorded_repository: &GitRepository,
) -> Result<PathBuf, SidequestFoldError> {
    let root_path = Path::new(&entry.repo_root);
    if native_worktree_name(recorded_repository)? == entry.origin_wt_name {
        return validate_origin_path(entry, root_path, recorded_repository, false);
    }

    let mut parent_paths = Vec::new();
    for candidate in registry.sidequests.values() {
        if candidate.name != entry.name
            && candidate.wt_name == entry.origin_wt_name
            && registry_entries_share_repository(entry, candidate)
        {
            push_unique_path(&mut parent_paths, Path::new(&candidate.path));
        }
    }
    if parent_paths.len() > 1 {
        return Err(SidequestFoldError::InvalidInput(format!(
            "sidequest {} has multiple registered origin worktrees named {}",
            entry.name, entry.origin_wt_name
        )));
    }
    if let Some(path) = parent_paths.first() {
        return validate_origin_path(entry, path, recorded_repository, false);
    }

    if let Some(path) = recorded_repository.registered_worktree_path(&entry.origin_wt_name)? {
        return validate_origin_path(entry, &path, recorded_repository, false);
    }
    if is_legacy_native_origin(entry, recorded_repository) {
        return validate_origin_path(entry, root_path, recorded_repository, true);
    }

    Err(SidequestFoldError::Missing(format!(
        "origin worktree {} for sidequest {} is missing",
        entry.origin_wt_name, entry.name
    )))
}

fn registry_entries_share_repository(left: &SidequestEntry, right: &SidequestEntry) -> bool {
    match (
        left.repo_identity.as_deref(),
        right.repo_identity.as_deref(),
    ) {
        (Some(left), Some(right)) => crate::workspace_init::same_repo_identity(left, right),
        _ => same_path(Path::new(&left.repo_root), Path::new(&right.repo_root)),
    }
}

fn push_unique_path(paths: &mut Vec<PathBuf>, path: &Path) {
    if !paths.iter().any(|existing| same_path(existing, path)) {
        paths.push(path.to_path_buf());
    }
}

fn native_worktree_name(repository: &GitRepository) -> Result<String, SidequestFoldError> {
    crate::workspace_init::worktree_name(repository)
        .map_err(|error| SidequestFoldError::InvalidInput(error.to_string()))
}

fn validate_origin_path(
    entry: &SidequestEntry,
    path: &Path,
    recorded_repository: &GitRepository,
    legacy_alias: bool,
) -> Result<PathBuf, SidequestFoldError> {
    if !path_exists(path)? {
        return Err(SidequestFoldError::Missing(format!(
            "origin worktree {} for sidequest {} is missing at {}",
            entry.origin_wt_name,
            entry.name,
            path.display()
        )));
    }
    let repository = GitRepository::discover(path)?;
    if !same_path(
        &repository.info().common_git_dir,
        &recorded_repository.info().common_git_dir,
    ) {
        return Err(SidequestFoldError::InvalidInput(format!(
            "origin worktree {} for sidequest {} belongs to a different repository",
            entry.origin_wt_name, entry.name
        )));
    }
    if !legacy_alias && native_worktree_name(&repository)? != entry.origin_wt_name {
        return Err(SidequestFoldError::InvalidInput(format!(
            "origin worktree at {} is not named {}",
            path.display(),
            entry.origin_wt_name
        )));
    }
    Ok(path.to_path_buf())
}

fn is_legacy_native_origin(entry: &SidequestEntry, repository: &GitRepository) -> bool {
    let info = repository.info();
    let branch = format!("refs/heads/{}", entry.origin_wt_name);
    info.git_dir == info.common_git_dir
        && info.head_name.as_deref() == Some(branch.as_str())
        && entry
            .origin_ref
            .strip_prefix("refs/heads/")
            .is_some_and(|name| !name.is_empty())
}

struct PruneSidequestInput<'a> {
    repository: &'a GitRepository,
    stream_ref: &'a str,
    stream_tip: Oid,
    sidequest_exists: bool,
    sidequest_path: &'a Path,
    home_dir: &'a Path,
    entry: &'a SidequestEntry,
    merged_commit: String,
    from_inside: bool,
}

fn prune_sidequest(input: PruneSidequestInput<'_>) -> Result<&'static str, SidequestFoldError> {
    let PruneSidequestInput {
        repository,
        stream_ref,
        stream_tip,
        sidequest_exists,
        sidequest_path,
        home_dir,
        entry,
        merged_commit,
        from_inside,
    } = input;
    repository.delete_reference(stream_ref, Some(stream_tip))?;
    if !sidequest_exists {
        remove_registry_entry(home_dir, entry)?;
        return Ok("pruned");
    }
    // A finish started inside the sidequest cannot delete its own cwd. Empty the
    // checkout, keep `.git`, and leave an orphaned husk for a later reclaim.
    if from_inside {
        hollow_worktree(sidequest_path);
        mark_orphaned(home_dir, entry, merged_commit)?;
        return Ok("orphaned");
    }
    if repository.worktree_remove_force(sidequest_path).is_err() || path_exists(sidequest_path)? {
        mark_orphaned(home_dir, entry, merged_commit)?;
        return Ok("orphaned");
    }
    remove_registry_entry(home_dir, entry)?;
    Ok("pruned")
}

fn remove_registry_entry(
    home_dir: &Path,
    expected: &SidequestEntry,
) -> Result<(), SidequestFoldError> {
    mutate_global_sidequests(home_dir, |registry| {
        if registry
            .sidequests
            .get(&expected.name)
            .is_some_and(|current| current.same_instance(expected))
        {
            registry.sidequests.remove(&expected.name);
        }
    })?;
    Ok(())
}

fn mark_orphaned(
    home_dir: &Path,
    expected: &SidequestEntry,
    merged_commit: String,
) -> Result<(), SidequestFoldError> {
    mutate_global_sidequests(home_dir, |registry| {
        if let Some(entry) = registry.sidequests.get_mut(&expected.name) {
            if entry.same_instance(expected) {
                entry.state = "orphaned".to_owned();
                entry.merged_commit = Some(merged_commit);
            }
        }
    })?;
    Ok(())
}

fn hollow_worktree(path: &Path) {
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() == ".git" {
            continue;
        }
        remove_best_effort(&entry.path());
    }
}

fn remove_best_effort(path: &Path) {
    clear_readonly(path);
    if fs::remove_dir_all(path).is_err() {
        let _ = fs::remove_file(path);
    }
}

fn clear_readonly(path: &Path) {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        let mut permissions = metadata.permissions();
        if permissions.readonly() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;

                permissions.set_mode(permissions.mode() | 0o200);
            }
            #[cfg(not(unix))]
            {
                permissions.set_readonly(!permissions.readonly());
            }
            let _ = fs::set_permissions(path, permissions);
        }
        if metadata.is_dir() {
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    clear_readonly(&entry.path());
                }
            }
        }
    }
}

fn ensure_origin_fold_is_clean(
    repository: &GitRepository,
    name: &str,
    from_inside: bool,
    footprint: &[String],
) -> Result<(), SidequestFoldError> {
    let dirty_paths = repository
        .worktree_status()?
        .into_iter()
        .filter(real_worktree_change)
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    if dirty_paths.is_empty() {
        return Ok(());
    }
    let blocks = if from_inside {
        true
    } else {
        dirty_paths.iter().any(|dirty| {
            footprint
                .iter()
                .any(|candidate| paths_collide(dirty, candidate))
        })
    };
    if blocks {
        return Err(SidequestFoldError::InvalidInput(format!(
            "the origin worktree has uncommitted changes in {}. Finishing sidequest {name} would fold over them",
            dirty_paths.join(", ")
        )));
    }
    Ok(())
}

fn paths_collide(left: &str, right: &str) -> bool {
    let left = left.replace('\\', "/");
    let right = right.replace('\\', "/");
    left == right
        || left.starts_with(&(right.clone() + "/"))
        || right.starts_with(&(left.clone() + "/"))
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn record_refresh(home_dir: &Path, name: &str, base_sha: &str) -> Result<(), SidequestFoldError> {
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(name))?;
    crate::stream::record_refreshed_sidequest(
        Path::new(&entry.repo_root),
        Path::new(&entry.path),
        &entry.stream,
    )?;
    mutate_global_sidequests(home_dir, |registry| {
        if let Some(current) = registry.sidequests.get_mut(name) {
            if current.same_instance(&entry) {
                current.base_sha = base_sha.to_owned();
            }
        }
    })?;
    Ok(())
}

fn ensure_clean(repository: &GitRepository, name: &str) -> Result<(), SidequestFoldError> {
    let dirty = repository
        .worktree_status()?
        .iter()
        .any(real_worktree_change);
    if dirty {
        return Err(SidequestFoldError::InvalidInput(format!(
            "sidequest {name} has uncommitted changes"
        )));
    }
    Ok(())
}

fn real_worktree_change(entry: &WorktreeEntry) -> bool {
    !entry.ignored && (entry.conflicted || !entry.staged.is_empty() || !entry.worktree.is_empty())
}

fn reference_target(repository: &GitRepository, name: &str) -> Result<Oid, SidequestFoldError> {
    repository.resolve_reference(name)?.target.ok_or_else(|| {
        SidequestFoldError::InvalidInput(format!("reference {name} does not point to a commit"))
    })
}

fn parse_commit(value: &str, field: &str) -> Result<Oid, SidequestFoldError> {
    Oid::from_str(value).map_err(|error| {
        SidequestFoldError::InvalidInput(format!("sidequest {field} is not a commit: {error}"))
    })
}

fn stream_reference(stream: &str) -> String {
    format!("refs/sd/streams/{stream}")
}

pub(crate) fn current_signature(
    home_dir: &Path,
    workspace_root: &Path,
    git_root: &Path,
) -> Result<GitSignature, SidequestFoldError> {
    let resolver = ConfigResolver::new(
        home_dir,
        Some(workspace_root.to_path_buf()),
        BTreeMap::new(),
    )
    .with_git_root(Some(git_root.to_path_buf()));
    let configured_name = resolver
        .resolve(ConfigKey::UserName)
        .map_err(|error| SidequestFoldError::InvalidInput(error.to_string()))?;
    let configured_email = resolver
        .resolve(ConfigKey::UserEmail)
        .map_err(|error| SidequestFoldError::InvalidInput(error.to_string()))?;
    let needs_default_name = configured_name
        .as_ref()
        .is_none_or(|value| value.source == ConfigSource::Default);
    if (needs_default_name || configured_email.is_none())
        && resolver
            .git_identity_defaults_forbidden()
            .map_err(|error| SidequestFoldError::InvalidInput(error.to_string()))?
    {
        return Err(SidequestFoldError::InvalidInput(
            "soda: Git user.useConfigOnly forbids default commit identity. Configure user.name and user.email."
                .to_owned(),
        ));
    }
    let name = match configured_name {
        Some(value) if value.source != ConfigSource::Default => value.value,
        _ => default_signature_name()?,
    };
    let email = match configured_email {
        Some(value) => value.value,
        None => default_signature_email()?,
    };
    let timestamp_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SidequestFoldError::Clock("system clock is before Unix epoch".to_owned()))?
        .as_secs() as i64;
    Ok(GitSignature {
        name,
        email,
        timestamp_seconds,
        offset_minutes: 0,
    })
}

fn default_signature_error(field: &str, detail: impl fmt::Display) -> SidequestFoldError {
    SidequestFoldError::InvalidInput(format!(
        "soda: cannot determine default user.{field}: {detail}. Configure user.{field}."
    ))
}

fn default_signature_name() -> Result<String, SidequestFoldError> {
    let name = match whoami::realname() {
        Ok(name) => name,
        Err(error) => {
            let error = std::io::Error::from(error);
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(default_signature_error("name", error));
            }
            whoami::username().map_err(|error| default_signature_error("name", error))?
        }
    };
    let mut name = name.split(',').next().unwrap_or_default().trim().to_owned();
    if name.contains('&') {
        let mut username =
            whoami::username().map_err(|error| default_signature_error("name", error))?;
        if let Some(first) = username.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        name = name.replace('&', &username);
    }
    if name.is_empty() {
        return Err(default_signature_error("name", "account name is empty"));
    }
    Ok(name)
}

fn default_signature_email() -> Result<String, SidequestFoldError> {
    let account = whoami::account().map_err(|error| default_signature_error("email", error))?;
    if account.contains('@') {
        return Ok(account);
    }
    #[cfg(unix)]
    match fs::read_to_string("/etc/mailname") {
        Ok(mailname) => {
            if let Some(domain) = mailname.lines().next().filter(|line| !line.is_empty()) {
                return Ok(format!("{account}@{domain}"));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(default_signature_error("email", error)),
    }
    let hostname = whoami::hostname().map_err(|error| default_signature_error("email", error))?;
    let domain = if hostname.contains('.') {
        hostname
    } else {
        // AI_CANONNAME is the Windows/POSIX getaddrinfo flag, not a retry or size limit.
        const AI_CANONNAME: i32 = 2;
        let hints = dns_lookup::AddrInfoHints {
            flags: AI_CANONNAME,
            ..Default::default()
        };
        let addresses = dns_lookup::getaddrinfo(Some(&hostname), None, Some(hints))
            .map_err(|error| default_signature_error("email", error))?;
        let mut domain = None;
        for address in addresses {
            let address = address.map_err(|error| default_signature_error("email", error))?;
            if let Some(name) = address.canonname.filter(|name| name.contains('.')) {
                domain = Some(name);
                break;
            }
        }
        domain.ok_or_else(|| {
            default_signature_error("email", "account has no qualified email domain")
        })?
    };
    Ok(format!("{account}@{domain}"))
}

fn parse_finish_args(args: &[String]) -> Result<FinishOptions, SidequestFoldError> {
    let mut name = None;
    let mut force = false;
    let mut all = false;
    let mut dry_run = false;
    let mut owner = None;
    let mut description = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "-f" => {
                force = true;
                index += 1;
            }
            "-a" => {
                all = true;
                index += 1;
            }
            "-n" => {
                dry_run = true;
                index += 1;
            }
            "-o" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    SidequestFoldError::InvalidInput("finish -o needs an owner".to_owned())
                })?;
                if value.is_empty() || owner.replace(value.clone()).is_some() {
                    return Err(SidequestFoldError::InvalidInput(
                        "finish -o needs one owner".to_owned(),
                    ));
                }
                index += 1;
            }
            "-d" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    SidequestFoldError::InvalidInput("finish -d needs a description".to_owned())
                })?;
                if value.trim().is_empty() || description.replace(value.clone()).is_some() {
                    return Err(SidequestFoldError::InvalidInput(
                        "finish -d needs one description".to_owned(),
                    ));
                }
                index += 1;
            }
            other if other.starts_with('-') => {
                return Err(SidequestFoldError::InvalidInput(format!(
                    "unknown finish option {other}"
                )));
            }
            other => {
                if name.replace(other.to_owned()).is_some() {
                    return Err(SidequestFoldError::InvalidInput(
                        "sidequest finish accepts one name".to_owned(),
                    ));
                }
                index += 1;
            }
        }
    }
    Ok(FinishOptions {
        name: name.filter(|value| !value.trim().is_empty()),
        force,
        all,
        dry_run,
        owner,
        description,
    })
}

struct FinishOptions {
    name: Option<String>,
    force: bool,
    all: bool,
    dry_run: bool,
    owner: Option<String>,
    description: Option<String>,
}

fn finish_batch(
    options: &FinishOptions,
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestFoldError> {
    let caller = repo_root.ok_or_else(|| {
        SidequestFoldError::InvalidInput("sidequest finish must run from a repository".to_owned())
    })?;
    let identity = match crate::workspace_init::try_repo_identity(caller) {
        Ok(Some(identity)) => identity.into_inner(),
        _ => {
            return Err(SidequestFoldError::InvalidInput(
                "no sidequests to finish in this repo".to_owned(),
            ))
        }
    };
    let registry = read_global_sidequests(home_dir)?;
    let mut names = registry
        .sidequests
        .values()
        .filter(|entry| {
            entry
                .repo_identity
                .as_deref()
                .is_some_and(|entry_identity| {
                    crate::workspace_init::same_repo_identity(entry_identity, identity.as_str())
                })
        })
        .filter(|entry| {
            options
                .owner
                .as_deref()
                .is_none_or(|owner| entry.owner.as_deref() == Some(owner))
        })
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    names.sort();
    if names.is_empty() {
        let message = match &options.owner {
            Some(owner) => format!("no sidequests found for owner {owner}"),
            None => "no sidequests to finish in this repo".to_owned(),
        };
        return Err(SidequestFoldError::InvalidInput(message));
    }

    let mut records = Vec::new();
    for name in names {
        let Some(entry) = read_global_sidequests(home_dir)?
            .sidequests
            .get(&name)
            .cloned()
        else {
            continue;
        };
        if !options.dry_run && entry.state == "active" {
            let repository = GitRepository::discover(&entry.repo_root)?;
            let origin_tip = reference_target(&repository, &entry.origin_ref)?;
            if origin_tip.to_string() != entry.base_sha {
                let refreshed = refresh(
                    &[String::from("refresh"), name.clone()],
                    Some(Path::new(&entry.repo_root)),
                    home_dir,
                )?;
                if refreshed["status"] == "conflicted" {
                    let mut receipt = refreshed;
                    receipt["status"] = json!("needs-refresh");
                    records.push(receipt);
                    continue;
                }
            }
        }
        let mut args = vec![String::from("finish"), name];
        if options.force {
            args.push(String::from("-f"));
        }
        if options.dry_run {
            args.push(String::from("-n"));
        }
        records.push(finish(&args, repo_root, home_dir)?);
    }
    Ok(Value::Array(records))
}

fn finish_check_boundary(
    repo_root: &Path,
    home_dir: &Path,
    sidequest_path: &Path,
    name: &str,
    stream: &str,
    force: bool,
) -> Result<Option<String>, SidequestFoldError> {
    let resolved = ConfigResolver::new(home_dir, Some(repo_root.to_path_buf()), BTreeMap::new())
        .resolve(ConfigKey::SidequestFinishCheck)
        .map_err(|error| SidequestFoldError::InvalidInput(error.to_string()))?;
    let configured = resolved
        .as_ref()
        .map(|item| item.value.as_str())
        .filter(|value| crate::sidequest_process::check_is_configured(Some(*value)));
    if !crate::sidequest_process::check_is_configured(configured) {
        return Ok(None);
    }
    if force {
        return Ok(Some(crate::sidequest_process::FORCE_BYPASS_NOTE.to_owned()));
    }
    match crate::sidequest_process::run_finish_check(name, sidequest_path, stream, configured)
        .map_err(SidequestFoldError::InvalidInput)?
    {
        crate::sidequest_process::CheckOutcome::Skipped
        | crate::sidequest_process::CheckOutcome::Passed => Ok(None),
        crate::sidequest_process::CheckOutcome::Failed(error) => {
            Err(SidequestFoldError::CheckFailed(Box::new(error)))
        }
    }
}

fn finish_receipt(
    name: &str,
    commit: Oid,
    parents: &[Oid],
    cleanup: &str,
    bypass: Option<&str>,
) -> Value {
    let commit = commit.to_string();
    let parents = parents.iter().map(ToString::to_string).collect::<Vec<_>>();
    json!({
        "cleanup": cleanup,
        "commit": commit.clone(),
        "finishCheck": {
            "bypassed": bypass.is_some(),
        },
        "name": name,
        "parents": parents.clone(),
        "reason": null,
        "receipt": {
            "mergeCommit": commit,
            "parents": parents,
            "reviewCommands": [
                format!("sd diff -c {commit}"),
                format!("sd vdiff -c {commit}"),
                format!("sd sidequest inspect {commit}"),
            ],
        },
        "status": "finished",
    })
}

fn record_finish_bypass(
    home_dir: &Path,
    expected: &SidequestEntry,
    bypass: Option<&str>,
) -> Result<(), SidequestFoldError> {
    let Some(note) = bypass else {
        return Ok(());
    };
    mutate_global_sidequests(home_dir, |registry| {
        if let Some(entry) = registry.sidequests.get_mut(&expected.name) {
            if entry.same_instance(expected) {
                let metadata = entry.metadata.get_or_insert_with(BTreeMap::new);
                metadata.insert("finishCheck.bypass".to_owned(), note.to_owned());
            }
        }
    })?;
    Ok(())
}

fn fold_message(name: &str, description: Option<&str>, bypass: Option<&str>) -> String {
    let subject = description
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("Fold sidequest");
    let mut message = if description.is_some() {
        format!("{subject}\n\nSidequest-Name: {name}")
    } else {
        format!("Fold sidequest {name}")
    };
    if let Some(note) = bypass {
        message.push_str("\n\n");
        message.push_str(note);
    }
    message
}

pub(crate) fn complete_refresh_after_merge(
    home_dir: &Path,
    name: &str,
    base_sha: &str,
) -> Result<(), SidequestFoldError> {
    record_refresh(home_dir, name, base_sha)
}

fn required_name(args: &[String], verb: &str) -> Result<String, SidequestFoldError> {
    match args.get(1).filter(|name| !name.trim().is_empty()) {
        Some(name) => Ok(name.clone()),
        None => Err(SidequestFoldError::InvalidInput(format!(
            "sidequest {verb} requires a name"
        ))),
    }
}

fn no_such_sidequest(name: &str) -> SidequestFoldError {
    SidequestFoldError::Missing(format!("no such sidequest {name}"))
}

fn path_exists(path: &Path) -> Result<bool, SidequestFoldError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(SidequestFoldError::Io {
            path: path.to_path_buf(),
            detail: error.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidequest_registry::SidequestEntry;
    use crate::test_support::Required;
    use git2::{IndexAddOption, Repository, Signature};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        root: PathBuf,
        repo: PathBuf,
        home: PathBuf,
        sidequest: PathBuf,
        name: String,
        base: Oid,
    }

    impl Fixture {
        fn new(label: &str) -> Result<Self, Box<dyn std::error::Error>> {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("soda-sidequest-fold-{label}-{id}"));
            let repo = root.join("repo");
            let home = root.join("home");
            let sidequest = root.join("sidequest");
            fs::create_dir_all(&repo)?;
            fs::create_dir_all(&home)?;

            let git_repository = Repository::init(&repo)?;
            let mut config = git_repository.config()?;
            config.set_str("user.name", "Soda Test")?;
            config.set_str("user.email", "soda-test@example.invalid")?;
            drop(config);
            fs::write(repo.join("README.md"), "base\n")?;
            let mut index = git_repository.index()?;
            index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
            let tree_id = index.write_tree()?;
            let tree = git_repository.find_tree(tree_id)?;
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")?;
            let base = git_repository.commit(
                Some("HEAD"),
                &signature,
                &signature,
                "initial",
                &tree,
                &[],
            )?;
            git_repository.reference("refs/heads/main", base, true, "create origin stream")?;
            git_repository.reference("refs/heads/local", base, true, "create local head")?;
            git_repository.set_head("refs/heads/main")?;
            drop(tree);
            drop(index);
            drop(git_repository);

            let wrapper = GitRepository::discover(&repo)?;
            crate::workspace_init::initialize(&repo, "sidequest-fold")?;
            crate::stream::register_sidequest_stream(&repo, "alpha", "sidequest-fold")?;
            wrapper.worktree_add_detached(&sidequest, base)?;
            crate::stream::register_sidequest_worktree(
                &repo,
                &sidequest,
                "alpha",
                "sidequest-fold",
            )?;
            Repository::open(&repo)?.set_head("refs/heads/local")?;

            let name = "alpha".to_owned();
            let entry = SidequestEntry {
                entry_id: None,
                name: name.clone(),
                path: sidequest.to_string_lossy().into_owned(),
                wt_name: name.clone(),
                origin_wt_name: "local".to_owned(),
                repo_root: repo.to_string_lossy().into_owned(),
                repo_identity: None,
                stream: name.clone(),
                origin_stream: "main".to_owned(),
                origin_ref: "refs/heads/main".to_owned(),
                base_sha: base.to_string(),
                owner: None,
                state: "active".to_owned(),
                created_at: "2026-09-27T00:00:00Z".to_owned(),
                merged_commit: None,
                setup: None,
                cow: None,
                metadata: None,
            };
            mutate_global_sidequests(&home, |registry| {
                registry.sidequests.insert(name.clone(), entry);
            })?;

            Ok(Self {
                root,
                repo,
                home,
                sidequest,
                name,
                base,
            })
        }

        fn set_origin_tip(&self, tip: Oid) {
            GitRepository::discover(&self.repo)
                .required("discover")
                .update_reference_cas("refs/heads/main", tip, Some(self.base))
                .required("origin tip");
        }

        fn set_stream_tip(&self, tip: Oid) {
            GitRepository::discover(&self.repo)
                .required("discover")
                .update_reference_cas(&stream_reference(&self.name), tip, Some(self.base))
                .required("stream tip");
        }

        fn set_base_sha(&self, base_sha: Oid) {
            mutate_global_sidequests(&self.home, |registry| {
                registry
                    .sidequests
                    .get_mut(&self.name)
                    .required("entry")
                    .base_sha = base_sha.to_string();
            })
            .required("base sha");
        }

        fn set_state(&self, state: &str) {
            mutate_global_sidequests(&self.home, |registry| {
                registry
                    .sidequests
                    .get_mut(&self.name)
                    .required("entry")
                    .state = state.to_owned();
            })
            .required("state");
        }

        fn origin_head(&self) -> Option<String> {
            GitRepository::discover(&self.repo)
                .required("discover")
                .info()
                .head
                .clone()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.root) {
                assert_eq!(
                    error.kind(),
                    std::io::ErrorKind::NotFound,
                    "failed to remove sidequest fold test fixture {}: {error}",
                    self.root.display(),
                );
            }
        }
    }

    fn args(verb: &str, name: &str) -> Vec<String> {
        vec![verb.to_owned(), name.to_owned()]
    }

    fn child_commit(repo_path: &Path, parent: Oid, path: &str, contents: &str) -> Oid {
        let repository = Repository::open(repo_path).required("open repository");
        let parent_commit = repository.find_commit(parent).required("parent");
        let parent_tree = parent_commit.tree().required("parent tree");
        let blob = repository.blob(contents.as_bytes()).required("blob");
        let mut tree_builder = repository
            .treebuilder(Some(&parent_tree))
            .required("tree builder");
        tree_builder
            .insert(path, blob, 0o100644)
            .required("tree entry");
        let tree_id = tree_builder.write().required("tree");
        let tree = repository.find_tree(tree_id).required("tree object");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
        repository
            .commit(
                None,
                &signature,
                &signature,
                "test child",
                &tree,
                &[&parent_commit],
            )
            .required("child commit")
    }

    #[test]
    fn batch_finish_refuses_one_description() {
        let error = match run(
            &[
                "finish".to_owned(),
                "-a".to_owned(),
                "-d".to_owned(),
                "one fold".to_owned(),
            ],
            None,
            Path::new("."),
        ) {
            Err(error) => error,
            Ok(value) => panic!("batch description succeeded: {value}"),
        };
        assert!(error.to_string().contains("batch finish"));
    }

    #[test]
    fn named_finish_refuses_an_owner_mismatch() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("owner")?;
        mutate_global_sidequests(&fixture.home, |registry| {
            registry
                .sidequests
                .get_mut(&fixture.name)
                .required("entry")
                .owner = Some("alice".to_owned());
        })
        .required("owner");

        let error = match run(
            &[
                "finish".to_owned(),
                fixture.name.clone(),
                "-o".to_owned(),
                "bob".to_owned(),
            ],
            Some(&fixture.repo),
            &fixture.home,
        ) {
            Err(error) => error,
            Ok(value) => panic!("owner mismatch was accepted: {value}"),
        };

        assert!(error.to_string().contains("owner does not match"));
        assert!(read_global_sidequests(&fixture.home)
            .required("registry")
            .sidequests
            .contains_key(&fixture.name));
        Ok(())
    }

    #[test]
    fn batch_finish_folds_only_the_matching_owner() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("batch")?;
        let identity = crate::workspace_init::ensure_repo_identity(&fixture.repo)
            .required("identity")
            .into_inner();
        mutate_global_sidequests(&fixture.home, |registry| {
            let entry = registry.sidequests.get_mut(&fixture.name).required("entry");
            entry.repo_identity = Some(identity);
            entry.owner = Some("alice".to_owned());
        })
        .required("scope");

        let result = run(
            &["finish".to_owned(), "-o".to_owned(), "alice".to_owned()],
            Some(&fixture.repo),
            &fixture.home,
        )?;

        assert_eq!(result[0]["status"], "finished");
        assert!(read_global_sidequests(&fixture.home)?.sidequests.is_empty());
        Ok(())
    }

    #[test]
    fn stale_finish_fails_before_registry_delete() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("stale")?;
        let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
        fixture.set_origin_tip(origin_tip);

        let error = match run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        ) {
            Err(error) => error,
            Ok(value) => panic!("stale finish succeeded: {value}"),
        };

        assert!(error.to_string().contains("refreshed"));
        assert!(read_global_sidequests(&fixture.home)?
            .sidequests
            .contains_key(&fixture.name));
        Ok(())
    }

    #[test]
    fn published_finish_fails() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("published")?;
        fixture.set_state("published");

        let error = match run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        ) {
            Err(error) => error,
            Ok(value) => panic!("published finish succeeded: {value}"),
        };

        assert!(error.to_string().contains("published"));
        assert!(error.to_string().contains("cannot be finished locally"));
        Ok(())
    }

    #[test]
    fn ancestor_finish_removes_registry_entry_without_moving_origin_head(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("ancestor")?;
        let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
        fixture.set_origin_tip(origin_tip);
        fixture.set_base_sha(origin_tip);
        let before_head = fixture.origin_head();

        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;

        assert_eq!(result[0]["status"], "finished");
        assert_eq!(result[0]["commit"], origin_tip.to_string());
        assert_eq!(result[0]["parents"], json!([]));
        assert_eq!(fixture.origin_head(), before_head);
        assert!(read_global_sidequests(&fixture.home)?.sidequests.is_empty());
        assert!(!fixture.sidequest.exists());
        Ok(())
    }

    #[test]
    fn finish_reuses_healthy_origin_owned_hooks_without_provenance(
    ) -> Result<(), Box<dyn std::error::Error>> {
        for merge in [true, false] {
            let fixture = Fixture::new(if merge { "legacy-merge" } else { "legacy-noop" })?;
            if merge {
                let tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
                fixture.set_stream_tip(tip);
            }
            let installed = crate::interlock::install_git_interlock(&fixture.repo)?;
            fs::remove_file(
                crate::workspace_paths::WorkspacePaths::from_repo_root(&fixture.repo)
                    .git_interlock_meta_path(),
            )?;
            let rejected = run(
                &args("finish", &fixture.name),
                Some(&fixture.repo),
                &fixture.home,
            )
            .expect_err(
                "Principle #8: finish must reject provenance-less legacy hooks before doctor fix",
            );
            assert!(
                rejected.to_string().contains("sd doctor fix"),
                "installed={installed:?}; rejected={rejected}"
            );

            assert!(
                !crate::interlock::migrate_legacy_interlock_for_doctor(&fixture.repo)?.is_empty()
            );
            let before = crate::interlock::inspect_git_interlock(&fixture.repo)?;
            let result = run(
                &args("finish", &fixture.name),
                Some(&fixture.repo),
                &fixture.home,
            );

            assert_eq!(
                result
                    .map(|value| value[0]["status"].clone())
                    .map_err(|error| error.to_string()),
                Ok(json!("finished")),
                "installed={installed:?}; before={before:?}",
            );
        }
        Ok(())
    }

    #[test]
    fn finish_keeps_legacy_policy_when_repair_or_relocation_needs_provenance(
    ) -> Result<(), Box<dyn std::error::Error>> {
        for inherited in [false, true] {
            let fixture = Fixture::new(if inherited {
                "shared-legacy"
            } else {
                "stale-legacy"
            })?;
            let tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
            fixture.set_stream_tip(tip);
            let owner = if inherited {
                &fixture.sidequest
            } else {
                &fixture.repo
            };
            crate::workspace_init::initialize(owner, "legacy-policy")?;
            let installed = crate::interlock::install_git_interlock(owner)?;
            fs::remove_file(
                crate::workspace_paths::WorkspacePaths::from_repo_root(owner)
                    .git_interlock_meta_path(),
            )?;
            if inherited {
                fs::remove_file(installed.hooks_dir.join("prior.path"))?;
                fs::remove_file(
                    crate::workspace_paths::WorkspacePaths::from_repo_root(&fixture.repo)
                        .git_interlock_meta_path(),
                )?;
                let inspection_err = crate::interlock::inspect_git_interlock(&fixture.repo)
                    .expect_err("Principle #8: inspect must reject provenance-less legacy hooks");
                assert!(
                    inspection_err
                        .to_string()
                        .contains("legacy Git interlock without provenance")
                        && inspection_err.to_string().contains("sd doctor fix"),
                    "{inspection_err}"
                );
            } else {
                fs::write(installed.hooks_dir.join("pre-push"), b"stale\n")?;
            }
            let before_head = fixture.origin_head();
            let before_config = fs::read(fixture.repo.join(".git").join("config"))?;

            let error = run(
                &args("finish", &fixture.name),
                Some(&fixture.repo),
                &fixture.home,
            )
            .expect_err("repair or relocation still requires original provenance");

            if inherited {
                assert!(
                    error
                        .to_string()
                        .contains("legacy Git interlock without provenance")
                        && error.to_string().contains("sd doctor fix"),
                    "{error}"
                );
            } else {
                assert!(
                    error.to_string().starts_with(
                        "could not restore origin git interlock before sidequest cleanup: missing Git interlock provenance"
                    ),
                    "{error}"
                );
            }
            assert_eq!(fixture.origin_head(), before_head);
            assert_eq!(
                fs::read(fixture.repo.join(".git").join("config"))?,
                before_config
            );
            assert_eq!(
                read_global_sidequests(&fixture.home)?.sidequests[&fixture.name].state,
                "active"
            );
        }
        Ok(())
    }

    #[test]
    fn finish_restores_origin_managed_hooks_before_pruning_sidequest(
    ) -> Result<(), Box<dyn std::error::Error>> {
        for merge in [false, true] {
            let fixture = Fixture::new(if merge { "merge-hooks" } else { "no-op-hooks" })?;
            if merge {
                let tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
                fixture.set_stream_tip(tip);
            }
            crate::workspace_init::initialize(&fixture.sidequest, "sidequest-finish")?;
            crate::interlock::ensure_git_interlock(&fixture.sidequest)?;
            let before = crate::interlock::inspect_git_interlock(&fixture.sidequest)?;
            assert!(before.healthy, "sidequest hooks must own shared protection");

            let result = run(
                &args("finish", &fixture.name),
                Some(&fixture.repo),
                &fixture.home,
            )?;

            assert_eq!(result[0]["status"], "finished");
            assert!(!fixture.sidequest.exists());
            let after = crate::interlock::inspect_git_interlock(&fixture.repo)?;
            assert!(
                after.healthy
                    && after.is_managed
                    && after.configured_hooks_path == Some(after.hooks_dir.clone()),
                "origin hooks must be restored after finish: {after:?}"
            );
            let meta = crate::workspace_init::read_repo_meta(&fixture.repo)?
                .required("origin repository metadata");
            assert_eq!(
                meta.repo_path,
                fixture.repo.to_string_lossy(),
                "origin metadata must be restored after finish"
            );
        }
        Ok(())
    }

    #[test]
    fn commit_block_refuses_sidequest_merge_writers_and_preserves_preview(
    ) -> Result<(), Box<dyn std::error::Error>> {
        for operation in ["refresh", "finish"] {
            let fixture = Fixture::new(operation)?;
            let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
            let stream_tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
            fixture.set_origin_tip(origin_tip);
            fixture.set_stream_tip(stream_tip);
            if operation == "finish" {
                fixture.set_base_sha(origin_tip);
            }
            crate::config::run_cli(
                &fixture.sidequest,
                &[
                    "set".to_owned(),
                    "commit.blocked".to_owned(),
                    "true".to_owned(),
                ],
            )
            .required("enable shared commit policy");
            let repository = GitRepository::discover(&fixture.repo)?;
            let before_head = repository.head_commit()?;
            let before_registry =
                read_global_sidequests(&fixture.home)?.sidequests[&fixture.name].clone();
            let before_contents = fs::read(fixture.sidequest.join("README.md"))?;
            if operation == "finish" {
                let preview = run(
                    &["finish".to_owned(), fixture.name.clone(), "-n".to_owned()],
                    Some(&fixture.repo),
                    &fixture.home,
                )?;
                assert_eq!(preview[0]["name"], fixture.name);
            }
            let mut command = args(operation, &fixture.name);
            if operation == "finish" {
                command.push("-f".to_owned());
            }
            let refusal = match run(&command, Some(&fixture.repo), &fixture.home) {
                Err(error) => error,
                Ok(value) => panic!("blocked sidequest {operation} succeeded: {value}"),
            };
            assert!(refusal.to_string().contains("commit.blocked=true"));
            assert_eq!(repository.head_commit()?, before_head);
            assert_eq!(
                reference_target(&repository, &stream_reference(&fixture.name))?,
                stream_tip
            );
            assert_eq!(
                reference_target(&repository, "refs/heads/main")?,
                origin_tip
            );
            assert_eq!(
                read_global_sidequests(&fixture.home)?.sidequests[&fixture.name].base_sha,
                before_registry.base_sha
            );
            assert_eq!(
                fs::read(fixture.sidequest.join("README.md"))?,
                before_contents
            );
            crate::config::run_cli(
                &fixture.sidequest,
                &[
                    "set".to_owned(),
                    "commit.blocked".to_owned(),
                    "false".to_owned(),
                ],
            )
            .required("disable shared commit policy");
            let result = run(&command, Some(&fixture.repo), &fixture.home)?;
            let result_record = if operation == "finish" {
                &result[0]
            } else {
                &result
            };
            assert_eq!(
                result_record["status"],
                if operation == "refresh" {
                    "refreshed"
                } else {
                    "finished"
                }
            );
        }
        Ok(())
    }

    #[test]
    fn commit_block_allows_sidequest_noop_and_already_folded_finish(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("no-commit-policy")?;
        crate::config::run_cli(
            &fixture.sidequest,
            &[
                "set".to_owned(),
                "commit.blocked".to_owned(),
                "true".to_owned(),
            ],
        )
        .required("block sidequest commit creation");
        let refreshed = run(
            &args("refresh", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;
        assert_eq!(refreshed["status"], "up-to-date");
        assert_eq!(refreshed["baseSha"], fixture.base.to_string());
        let finished = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;
        assert_eq!(finished[0]["commit"], fixture.base.to_string());
        assert_eq!(fixture.origin_head(), Some(fixture.base.to_string()));
        Ok(())
    }

    #[test]
    fn non_ancestor_finish_creates_ordered_merge_commit_and_removes_registry_entry(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("merge")?;
        let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
        let stream_tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
        fixture.set_origin_tip(origin_tip);
        fixture.set_base_sha(origin_tip);
        fixture.set_stream_tip(stream_tip);

        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;

        assert_eq!(result[0]["status"], "finished");
        let merged = Oid::from_str(
            result[0]["commit"]
                .as_str()
                .ok_or("merged commit is not a string")?,
        )?;
        let repository = Repository::open(&fixture.repo)?;
        let commit = repository.find_commit(merged)?;
        assert_eq!(commit.parent_id(0)?, origin_tip);
        assert_eq!(commit.parent_id(1)?, stream_tip);
        assert_eq!(repository.head()?.target(), Some(merged));
        assert!(read_global_sidequests(&fixture.home)?.sidequests.is_empty());
        assert!(!fixture.sidequest.exists());
        Ok(())
    }

    fn assert_finish_receipt_keys(receipt: &Value) -> Result<(), Box<dyn std::error::Error>> {
        let mut keys = receipt
            .as_object()
            .ok_or("finish receipt is not an object")?
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "cleanup",
                "commit",
                "finishCheck",
                "name",
                "parents",
                "reason",
                "receipt",
                "status",
            ]
        );

        let mut finish_check_keys = receipt["finishCheck"]
            .as_object()
            .ok_or("finishCheck is not an object")?
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        finish_check_keys.sort_unstable();
        assert_eq!(finish_check_keys, ["bypassed"]);

        let mut details_keys = receipt["receipt"]
            .as_object()
            .ok_or("nested receipt is not an object")?
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        details_keys.sort_unstable();
        assert_eq!(details_keys, ["mergeCommit", "parents", "reviewCommands"]);
        Ok(())
    }

    #[test]
    fn finish_success_receipt_carries_actual_graph_and_cleanup(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("receipt-merge")?;
        let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
        let stream_tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
        fixture.set_origin_tip(origin_tip);
        fixture.set_base_sha(origin_tip);
        fixture.set_stream_tip(stream_tip);

        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;
        let receipt = &result[0];
        assert_finish_receipt_keys(receipt)?;
        assert_eq!(receipt["status"], "finished");
        assert_eq!(receipt["cleanup"], "pruned");
        assert_eq!(receipt["reason"], Value::Null);
        assert_eq!(receipt["finishCheck"]["bypassed"], false);

        let merged = Oid::from_str(
            receipt["commit"]
                .as_str()
                .ok_or("merge commit is not a string")?,
        )?;
        let parents = vec![origin_tip.to_string(), stream_tip.to_string()];
        let repository = Repository::open(&fixture.repo)?;
        let commit = repository.find_commit(merged)?;
        let actual_parents = commit.parent_ids().collect::<Vec<_>>();
        assert_eq!(actual_parents, [origin_tip, stream_tip]);
        assert_eq!(receipt["parents"], json!(parents));
        assert_eq!(receipt["receipt"]["mergeCommit"], merged.to_string());
        assert_eq!(receipt["receipt"]["parents"], json!(parents));
        assert_eq!(
            receipt["receipt"]["reviewCommands"],
            json!([
                format!("sd diff -c {merged}"),
                format!("sd vdiff -c {merged}"),
                format!("sd sidequest inspect {merged}"),
            ])
        );

        let integrated = Fixture::new("receipt-integrated")?;
        let integrated_tip =
            child_commit(&integrated.repo, integrated.base, "origin.txt", "origin\n");
        integrated.set_origin_tip(integrated_tip);
        integrated.set_base_sha(integrated_tip);
        let result = run(
            &args("finish", &integrated.name),
            Some(&integrated.repo),
            &integrated.home,
        )?;
        let receipt = &result[0];
        assert_finish_receipt_keys(receipt)?;
        assert_eq!(receipt["status"], "finished");
        assert_eq!(receipt["cleanup"], "pruned");
        assert_eq!(receipt["commit"], integrated_tip.to_string());
        assert_eq!(receipt["parents"], json!([]));
        assert_eq!(
            receipt["receipt"]["mergeCommit"],
            integrated_tip.to_string()
        );
        assert_eq!(receipt["receipt"]["parents"], json!([]));
        assert_eq!(receipt["finishCheck"]["bypassed"], false);

        let inside = Fixture::new("receipt-orphaned")?;
        Repository::open(&inside.repo)?
            .checkout_head(Some(git2::build::CheckoutBuilder::default().force()))?;
        let result = run(
            &args("finish", &inside.name),
            Some(&inside.sidequest),
            &inside.home,
        )?;
        let receipt = &result[0];
        assert_finish_receipt_keys(receipt)?;
        assert_eq!(receipt["status"], "finished");
        assert_eq!(receipt["cleanup"], "orphaned");
        assert_eq!(receipt["commit"], inside.base.to_string());
        assert_eq!(receipt["finishCheck"]["bypassed"], false);
        Ok(())
    }

    #[test]
    fn finish_batch_receipts_are_flat_records() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("flat-batch")?;
        let identity = crate::workspace_init::ensure_repo_identity(&fixture.repo)?.into_inner();
        let mut entry = read_global_sidequests(&fixture.home)?
            .sidequests
            .remove(&fixture.name)
            .ok_or("fixture sidequest is missing")?;
        entry.repo_identity = Some(identity);
        mutate_global_sidequests(&fixture.home, |registry| {
            registry.sidequests.insert(fixture.name.clone(), entry);
        })?;

        let result = run(
            &["finish".to_owned(), "-a".to_owned()],
            Some(&fixture.repo),
            &fixture.home,
        )?;
        let records = result.as_array().ok_or("batch result is not an array")?;
        assert_eq!(records.len(), 1);
        for (index, record) in records.iter().enumerate() {
            assert!(record.is_object(), "batch record {index} must be an object");
        }
        assert_eq!(records[0]["name"], fixture.name);
        assert_eq!(records[0]["status"], "finished");
        assert_eq!(records[0]["cleanup"], "pruned");
        Ok(())
    }

    #[test]
    fn finished_default_stream_can_push() -> Result<(), Box<dyn std::error::Error>> {
        finished_default_stream_can_publish("push", false)
    }

    #[test]
    fn finished_default_stream_can_sync() -> Result<(), Box<dyn std::error::Error>> {
        finished_default_stream_can_publish("sync", false)
    }

    #[test]
    fn finished_default_stream_can_push_from_inside() -> Result<(), Box<dyn std::error::Error>> {
        finished_default_stream_can_publish("push", true)
    }

    #[test]
    fn finished_default_stream_can_sync_from_inside() -> Result<(), Box<dyn std::error::Error>> {
        finished_default_stream_can_publish("sync", true)
    }

    fn finished_default_stream_can_publish(
        command: &str,
        from_inside: bool,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new(&format!("{command}-{from_inside}"))?;
        let repository = Repository::open(&fixture.repo).required("open origin");
        repository
            .set_head("refs/heads/main")
            .required("attach origin");
        repository
            .checkout_head(Some(git2::build::CheckoutBuilder::default().force()))
            .required("materialize clean attached origin");
        let remote_path = fixture.root.join("remote.git");
        let remote_repository = Repository::init_bare(&remote_path).required("create remote");
        remote_repository
            .set_head("refs/heads/main")
            .required("set remote branch");
        repository
            .remote("origin", remote_path.to_str().required("remote path"))
            .required("configure origin");
        repository
            .find_remote("origin")
            .required("origin")
            .push(&["refs/heads/main:refs/heads/main"], None)
            .required("publish base");
        crate::workspace_init::initialize(&fixture.repo, "fold-publish-test")
            .required("initialize workspace");
        mutate_global_sidequests(&fixture.home, |registry| {
            let entry = registry
                .sidequests
                .get_mut(&fixture.name)
                .required("sidequest");
            entry.origin_wt_name = "main".to_owned();
            entry.origin_stream = "default".to_owned();
        })
        .required("record default origin");
        crate::remote_sync::run(command, &["-n".to_owned()], &fixture.repo)
            .required("attached origin can preview publication before finish");
        let stream_tip = child_commit(&fixture.repo, fixture.base, "side.txt", "side\n");
        fixture.set_stream_tip(stream_tip);

        let result = run(
            &args("finish", &fixture.name),
            Some(if from_inside {
                &fixture.sidequest
            } else {
                &fixture.repo
            }),
            &fixture.home,
        )
        .required("finish into default branch");
        let merged = Oid::from_str(result[0]["commit"].as_str().required("merged commit"))
            .required("merged oid");

        crate::remote_sync::run(command, &[], &fixture.repo)
            .required("finished default stream can publish");

        assert_eq!(
            remote_repository
                .find_reference("refs/heads/main")
                .required("published main")
                .target(),
            Some(merged)
        );
        assert_eq!(
            repository
                .head()
                .required("origin HEAD")
                .name()
                .required("HEAD name"),
            "refs/heads/main"
        );
        Ok(())
    }

    #[test]
    fn conflicted_refresh_records_a_continue_transaction() -> Result<(), Box<dyn std::error::Error>>
    {
        let fixture = Fixture::new("conflict")?;
        crate::workspace_init::initialize(&fixture.repo, "conflict-policy")
            .required("initialize conflict policy workspace");
        let origin_tip = child_commit(&fixture.repo, fixture.base, "README.md", "origin\n");
        let stream_tip = child_commit(&fixture.repo, fixture.base, "README.md", "side\n");
        fixture.set_origin_tip(origin_tip);
        fixture.set_stream_tip(stream_tip);
        crate::config::run_cli(
            &fixture.repo,
            &[
                "set".to_owned(),
                "commit.blocked".to_owned(),
                "true".to_owned(),
            ],
        )
        .required("allow conflict preparation under commit block");

        let result = run(
            &args("refresh", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;

        assert_eq!(result["status"], "conflicted");
        let transaction = walkdir_transaction(&fixture.repo);
        let text = fs::read_to_string(&transaction)?;
        assert!(text.contains("sidequest-refresh"));
        assert!(text.contains(&fixture.name));
        Ok(())
    }

    fn walkdir_transaction(root: &Path) -> PathBuf {
        fn visit(path: &Path) -> Option<PathBuf> {
            let entries = fs::read_dir(path).ok()?;
            for entry in entries.flatten() {
                let child = entry.path();
                if child.file_name().and_then(|name| name.to_str())
                    == Some("merge-transaction.json")
                {
                    return Some(child);
                }
                if child.is_dir() {
                    if let Some(found) = visit(&child) {
                        return Some(found);
                    }
                }
            }
            None
        }
        visit(root).required("sidequest refresh transaction")
    }

    #[test]
    fn refresh_fast_forwards_sidequest_without_moving_origin_head(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("refresh")?;
        let origin_tip = child_commit(&fixture.repo, fixture.base, "origin.txt", "origin\n");
        fixture.set_origin_tip(origin_tip);
        let before_head = fixture.origin_head();
        crate::config::run_cli(
            &fixture.repo,
            &[
                "set".to_owned(),
                "commit.blocked".to_owned(),
                "true".to_owned(),
            ],
        )
        .required("allow sidequest fast-forward under commit block");

        let result = run(
            &args("refresh", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;

        assert_eq!(result["status"], "refreshed");
        assert_eq!(fixture.origin_head(), before_head);
        let stream_tip = GitRepository::discover(&fixture.repo)
            .required("discover")
            .resolve_reference(&stream_reference(&fixture.name))
            .required("stream")
            .target;
        assert_eq!(stream_tip, Some(origin_tip));
        let registry = read_global_sidequests(&fixture.home)?;
        assert_eq!(
            registry.sidequests[&fixture.name].base_sha,
            origin_tip.to_string()
        );
        assert_eq!(
            GitRepository::discover(&fixture.sidequest)
                .required("sidequest")
                .info()
                .head
                .as_deref(),
            Some(origin_tip.to_string().as_str())
        );
        Ok(())
    }

    #[test]
    fn finish_from_inside_hollows_the_worktree_and_leaves_an_orphaned_entry(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("hollow")?;
        Repository::open(&fixture.repo)?
            .checkout_head(Some(git2::build::CheckoutBuilder::default().force()))?;

        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.sidequest),
            &fixture.home,
        )?;

        assert_eq!(result[0]["status"], "finished");
        assert_eq!(result[0]["cleanup"], "orphaned");
        let entry = &read_global_sidequests(&fixture.home)?.sidequests[&fixture.name];
        let merged = fixture.base.to_string();
        assert_eq!(result[0]["commit"], merged);
        assert_eq!(entry.state, "orphaned");
        assert_eq!(entry.merged_commit.as_deref(), Some(merged.as_str()));
        assert!(fixture.sidequest.join(".git").exists());
        assert!(!fixture.sidequest.join("README.md").exists());
        Ok(())
    }

    #[test]
    fn finish_recovers_legacy_origin_with_missing_child() -> Result<(), Box<dyn std::error::Error>>
    {
        let label = uuid::Uuid::new_v4().to_string();
        let fixture = Fixture::new(&label)?;
        fs::remove_dir_all(&fixture.sidequest).required("remove owned sidequest checkout");
        let root_head = fixture.origin_head();

        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )
        .required("finish after child checkout removal");

        assert_eq!(result[0]["status"], "finished");
        assert_eq!(result[0]["commit"], fixture.base.to_string());
        assert_eq!(result[0]["parents"], json!([]));
        assert_eq!(fixture.origin_head(), root_head);
        Ok(())
    }

    #[test]
    fn finish_inside_preserves_already_integrated_origin_checkout(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let label = uuid::Uuid::new_v4().to_string();
        let fixture = Fixture::new(&label)?;
        Repository::open(&fixture.repo)
            .required("open origin")
            .checkout_head(Some(git2::build::CheckoutBuilder::default().force()))
            .required("clean origin checkout");
        let root_head_path = fixture.repo.join(".git").join("HEAD");
        let root_head = fs::read(&root_head_path).required("read raw origin HEAD");

        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.sidequest),
            &fixture.home,
        )
        .required("finish already-integrated sidequest from inside");

        assert_eq!(result[0]["status"], "finished");
        assert_eq!(result[0]["cleanup"], "orphaned");
        assert_eq!(result[0]["commit"], fixture.base.to_string());
        assert_eq!(result[0]["parents"], json!([]));
        assert_eq!(
            fs::read(root_head_path).required("read raw origin HEAD after finish"),
            root_head
        );
        Ok(())
    }

    #[test]
    fn finish_refuses_origin_dirt_that_collides_with_the_fold(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("overlap")?;
        let stream_tip = child_commit(&fixture.repo, fixture.base, "shared.txt", "side\n");
        fixture.set_stream_tip(stream_tip);
        fs::write(fixture.repo.join("shared.txt"), "dirty\n")?;

        let error = match run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        ) {
            Err(error) => error,
            Ok(value) => panic!("finish with colliding dirt succeeded: {value}"),
        };

        assert!(error.to_string().contains("uncommitted changes"));
        assert!(read_global_sidequests(&fixture.home)?
            .sidequests
            .contains_key(&fixture.name));
        Ok(())
    }

    #[test]
    fn finish_preview_reports_configured_check() -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new(&uuid::Uuid::new_v4().to_string())?;
        fs::create_dir_all(fixture.repo.join(".sd")).required("config directory");
        fs::write(
            fixture.repo.join(".sd").join("config.json"),
            r#"{"version":1,"sidequest":{"finishCheck":"cargo test"}}"#,
        )
        .required("configure check");
        let mut preview = args("finish", &fixture.name);
        preview.push("-n".to_owned());
        let receipt = run(&preview, Some(&fixture.repo), &fixture.home).required("planned finish");
        assert_eq!(receipt[0]["status"], "planned");
        assert_eq!(receipt[0]["finishCheck"]["configured"], true);
        assert_eq!(receipt[0]["finishCheck"]["command"], "cargo test");
        assert_eq!(receipt[0]["review"]["diffCommand"], "sd diff -s alpha");
        assert_eq!(
            read_global_sidequests(&fixture.home)
                .required("registry")
                .sidequests[&fixture.name]
                .state,
            "active"
        );
        Ok(())
    }

    #[test]
    fn finish_check_failure_preserves_active_sidequest_and_force_bypasses_it(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("check")?;
        fs::create_dir_all(fixture.repo.join(".sd"))?;
        fs::write(
            fixture.repo.join(".sd").join("config.json"),
            r#"{"version":1,"sidequest":{"finishCheck":"node -e process.exit(29)"}}"#,
        )
        .required("config");

        let error = match run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        ) {
            Err(error) => error,
            Ok(value) => panic!("finish check failure was accepted: {value}"),
        };

        assert!(matches!(&error, SidequestFoldError::CheckFailed(_)));
        assert!(error.to_string().contains("exited with code 29"));
        assert_eq!(
            read_global_sidequests(&fixture.home)?.sidequests[&fixture.name].state,
            "active"
        );

        let mut forced = args("finish", &fixture.name);
        forced.push("-f".to_owned());
        let result = run(&forced, Some(&fixture.repo), &fixture.home)?;
        assert_finish_receipt_keys(&result[0])?;
        assert_eq!(result[0]["status"], "finished");
        assert_eq!(result[0]["finishCheck"], json!({"bypassed": true}));
        Ok(())
    }

    #[test]
    fn finish_runs_a_successful_configured_check_before_folding(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = Fixture::new("check-success")?;
        fs::create_dir_all(fixture.repo.join(".sd"))?;
        fs::write(
            fixture.repo.join(".sd").join("config.json"),
            r#"{"version":1,"sidequest":{"finishCheck":"node -e 0"}}"#,
        )
        .required("config");

        let result = run(
            &args("finish", &fixture.name),
            Some(&fixture.repo),
            &fixture.home,
        )?;

        assert_finish_receipt_keys(&result[0])?;
        assert_eq!(result[0]["status"], "finished");
        assert_eq!(result[0]["finishCheck"], json!({"bypassed": false}));
        Ok(())
    }
}

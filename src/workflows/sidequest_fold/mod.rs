use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde_json::{json, Value};

use crate::config::{ConfigKey, ConfigResolver, FinishMode, IntegrationMode};
use crate::git_engine::{GitRepository, GitRepositoryError, GitSignature, WorktreeEntry};
use crate::sidequest_registry::{
    mutate_global_sidequests, read_global_sidequests, SidequestEntry, SidequestRegistry,
    SidequestStoreError,
};

mod landing;
mod recovery;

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
    run_with_context(args, repo_root, home_dir, None, None, None)
}

pub(crate) fn run_with_context(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    discovered_repository: Option<GitRepository>,
    preloaded_registry: Option<SidequestRegistry>,
    prechecked_policy_repo: Option<&Path>,
) -> Result<Value, SidequestFoldError> {
    let verb = args.first().ok_or_else(|| {
        SidequestFoldError::InvalidInput("sidequest fold verb is required".to_owned())
    })?;

    let context = FoldContext {
        discovered_repository,
        preloaded_registry,
        prechecked_policy_repo: prechecked_policy_repo.map(Path::to_path_buf),
    };

    match verb.as_str() {
        "refresh" => refresh(args, repo_root, home_dir, context),
        "finish" => finish(args, repo_root, home_dir, context).map(|value| match value {
            Value::Array(_) => value,
            record => Value::Array(vec![record]),
        }),
        other => Err(SidequestFoldError::InvalidInput(format!(
            "unknown sidequest fold verb: {other}"
        ))),
    }
}

#[derive(Default)]
struct FoldContext {
    discovered_repository: Option<GitRepository>,
    preloaded_registry: Option<SidequestRegistry>,
    prechecked_policy_repo: Option<PathBuf>,
}

fn repository_matches_path(repository: &GitRepository, path: &Path) -> bool {
    repository
        .info()
        .worktree
        .as_deref()
        .is_some_and(|worktree| same_path(worktree, path))
}

fn take_or_discover_repository(
    discovered: &mut Option<GitRepository>,
    path: &Path,
) -> Result<GitRepository, SidequestFoldError> {
    if discovered
        .as_ref()
        .is_some_and(|repo| repository_matches_path(repo, path))
    {
        if let Some(repo) = discovered.take() {
            return Ok(repo);
        }
    }
    Ok(GitRepository::discover(path)?)
}

fn require_sidequests_enabled_with_context(
    repo_root: Option<&Path>,
    home_dir: &Path,
    prechecked_policy_repo: Option<&Path>,
    discovered_repository: Option<&GitRepository>,
) -> Result<(), SidequestFoldError> {
    if let (Some(root), Some(prechecked)) = (repo_root, prechecked_policy_repo) {
        if same_path(root, prechecked) {
            return Ok(());
        }
    }
    let common_git_dir = repo_root.and_then(|root| {
        discovered_repository
            .filter(|repo| repository_matches_path(repo, root))
            .map(|repo| repo.info().common_git_dir.as_path())
    });
    let enabled =
        crate::config::sidequests_enabled_for_common_git_dir(repo_root, common_git_dir, home_dir)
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
    mut context: FoldContext,
) -> Result<Value, SidequestFoldError> {
    if repo_root.is_some() {
        require_sidequests_enabled_with_context(
            repo_root,
            home_dir,
            context.prechecked_policy_repo.as_deref(),
            context.discovered_repository.as_ref(),
        )?;
    }
    let name = required_name(args, "refresh")?;
    let registry = match context.preloaded_registry.take() {
        Some(registry) => registry,
        None => read_global_sidequests(home_dir)?,
    };
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    require_sidequests_enabled_with_context(
        Some(Path::new(&entry.repo_root)),
        home_dir,
        context.prechecked_policy_repo.as_deref(),
        context.discovered_repository.as_ref(),
    )?;
    let repository = take_or_discover_repository(
        &mut context.discovered_repository,
        Path::new(&entry.repo_root),
    )?;
    let origin_tip = reference_target(&repository, &entry.origin_ref)?;
    let stream_ref = stream_reference(&entry.stream);
    let stream_tip = reference_target(&repository, &stream_ref)?;
    if entry.mode() == IntegrationMode::Rebase {
        let (_, origin) = resolve_origin_path(&entry, &registry, &repository)?;
        let origin = origin.as_ref().unwrap_or(&repository);
        check_origin(&entry, origin, origin_tip)?;
        return crate::merge::rebase::start(&entry, home_dir, stream_tip, origin_tip)
            .map_err(Into::into);
    }
    let sidequest_repository =
        take_or_discover_repository(&mut context.discovered_repository, Path::new(&entry.path))?;

    if origin_tip.to_string() == entry.base_sha {
        record_refresh(
            home_dir,
            &name,
            &entry,
            repository,
            &sidequest_repository,
            &entry.base_sha,
        )?;
        return Ok(json!({
            "baseSha": entry.base_sha,
            "name": name,
            "status": "up-to-date",
        }));
    }
    ensure_clean(&sidequest_repository, &name)?;

    if stream_tip.to_string() == entry.base_sha {
        repository.update_reference_cas(&stream_ref, origin_tip, Some(stream_tip))?;
        sidequest_repository.checkout_detached_verified_clean(origin_tip)?;
        record_refresh(
            home_dir,
            &name,
            &entry,
            repository,
            &sidequest_repository,
            &origin_tip.to_string(),
        )?;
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
    sidequest_repository.checkout_detached_verified_clean(refreshed_tip)?;
    record_refresh(
        home_dir,
        &name,
        &entry,
        repository,
        &sidequest_repository,
        &origin_tip.to_string(),
    )?;

    Ok(json!({
        "baseSha": origin_tip.to_string(),
        "name": name,
        "status": "refreshed",
    }))
}

fn check_origin(
    entry: &SidequestEntry,
    repository: &GitRepository,
    tip: Oid,
) -> Result<(), SidequestFoldError> {
    let branch = entry.origin_ref.starts_with("refs/heads/");
    let info = repository.info();
    let valid_ref = if branch {
        info.head_name.as_deref() == Some(entry.origin_ref.as_str()) && !info.detached
    } else {
        info.detached && entry.origin_ref == stream_reference(&entry.origin_stream)
    };
    let identity = crate::workspace_init::try_repo_identity_for_repository(repository)
        .map_err(|error| SidequestFoldError::InvalidInput(error.to_string()))?;
    if !valid_ref
        || repository.head_commit()? != tip
        || !identity.is_some_and(|id| {
            entry
                .repo_identity
                .as_deref()
                .is_some_and(|saved| crate::workspace_init::same_repo_identity(saved, id.as_str()))
        })
    {
        return Err(SidequestFoldError::InvalidInput(
            "recorded origin checkout no longer matches its ref or identity".to_owned(),
        ));
    }
    Ok(())
}

fn finish(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    mut context: FoldContext,
) -> Result<Value, SidequestFoldError> {
    if repo_root.is_some() {
        require_sidequests_enabled_with_context(
            repo_root,
            home_dir,
            context.prechecked_policy_repo.as_deref(),
            context.discovered_repository.as_ref(),
        )?;
    }
    let options = parse_finish_args(args)?;
    if options.finish_mode.is_some() && (options.name.is_none() || options.all) {
        return Err(SidequestFoldError::InvalidInput(
            "finish -F requires one sidequest and cannot be applied to a batch finish".to_owned(),
        ));
    }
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
    let registry = match context.preloaded_registry.take() {
        Some(registry) => registry,
        None => read_global_sidequests(home_dir)?,
    };
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    require_sidequests_enabled_with_context(
        Some(Path::new(&entry.repo_root)),
        home_dir,
        context.prechecked_policy_repo.as_deref(),
        context.discovered_repository.as_ref(),
    )?;
    if let Some(owner) = &options.owner {
        if entry.owner.as_deref() != Some(owner.as_str()) {
            return Err(SidequestFoldError::InvalidInput(format!(
                "sidequest {name} owner does not match {owner}"
            )));
        }
    }

    match entry.state.as_str() {
        "orphaned" if options.recover_fold.is_none() && entry.landing.is_none() => {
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
        let caller_identity = match context
            .discovered_repository
            .as_ref()
            .filter(|repo| repository_matches_path(repo, caller))
        {
            Some(repo) => crate::workspace_init::try_repo_identity_for_repository(repo)
                .ok()
                .flatten(),
            None => crate::workspace_init::try_repo_identity(caller)
                .ok()
                .flatten(),
        };
        let matches = caller_identity.is_some_and(|identity| {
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
    let recorded_repository = take_or_discover_repository(
        &mut context.discovered_repository,
        Path::new(&entry.repo_root),
    )?;
    let (origin_path, validated_origin_repo) =
        resolve_origin_path(&entry, &registry, &recorded_repository)?;
    let from_inside = same_path(caller, Path::new(&entry.path));
    let from_origin = same_path(caller, &origin_path);
    if !from_inside && !from_origin {
        return Err(SidequestFoldError::InvalidInput(
            "sidequest finish must run from the origin worktree or from inside the sidequest"
                .to_owned(),
        ));
    }
    if entry.mode() == IntegrationMode::Rebase {
        if options.recover_fold.is_some() {
            return Err(SidequestFoldError::InvalidInput(
                "sidequest finish -t is merge-only and cannot be used with rebase".to_owned(),
            ));
        }
        return landing::finish(
            &entry,
            &options,
            home_dir,
            &origin_path,
            validated_origin_repo.unwrap_or(recorded_repository),
            from_inside,
        );
    }
    if options.finish_mode.is_some() {
        return Err(SidequestFoldError::InvalidInput(
            "sidequest finish -F requires a local rebase sidequest".to_owned(),
        ));
    }
    if let Some(fold) = options.recover_fold {
        if !from_origin {
            return Err(SidequestFoldError::InvalidInput(
                "finish recovery must run from the recorded origin worktree".to_owned(),
            ));
        }
        let repository = validated_origin_repo.unwrap_or(recorded_repository);
        return recovery::finish(&repository, &entry, &options, fold, home_dir);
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
    let repository = match validated_origin_repo {
        Some(repo) => repo,
        None => recorded_repository,
    };
    let origin_tip = reference_target(&repository, &entry.origin_ref)?;
    let stream_ref = stream_reference(&entry.stream);
    let stream_tip = reference_target(&repository, &stream_ref)?;

    let reserved_path_error = |path: &str| {
        SidequestFoldError::InvalidInput(format!(
            "reserved Soda metadata path '{path}' is tracked. Origin was not advanced. For a prior partial finish, run sd sidequest finish {name} -t <existing-fold> from the origin worktree"
        ))
    };
    if let Some(path) = repository.reserved_soda_paths_at(stream_tip)?.first() {
        return Err(reserved_path_error(path));
    }

    if origin_tip.to_string() != entry.base_sha {
        return Err(SidequestFoldError::InvalidInput(format!(
            "sidequest {name} must be refreshed before it can be finished"
        )));
    }

    let base = parse_commit(&entry.base_sha, "baseSha")?;
    let sidequest_path = Path::new(&entry.path);
    let sidequest_exists = path_exists(sidequest_path)?;
    if sidequest_exists {
        let sidequest_repository =
            take_or_discover_repository(&mut context.discovered_repository, sidequest_path)?;
        ensure_clean(&sidequest_repository, &name)?;
    }

    if stream_tip == origin_tip || repository.is_ancestor(stream_tip, origin_tip)? {
        ensure_origin_fold_is_clean(&repository, &name, from_inside, &[])?;
        restore_origin_git_interlock(&origin_path, &repository)?;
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
            retain_receipt: false,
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
    if let Some(path) = merge
        .touched_paths
        .iter()
        .find(|path| crate::git_engine::reserved_soda_path(path))
    {
        return Err(reserved_path_error(path));
    }
    ensure_origin_fold_is_clean(&repository, &name, from_inside, &merge.touched_paths)?;

    repository.require_commit_allowed()?;
    restore_origin_git_interlock(&origin_path, &repository)?;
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
    repository.checkout_paths_at(merged_commit, &merge.touched_paths)?;
    repository.set_head_detached(merged_commit)?;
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
        retain_receipt: false,
    })?;

    Ok(finish_receipt(
        &name,
        merged_commit,
        &[origin_tip, stream_tip],
        status,
        bypass.as_deref(),
    ))
}

fn restore_origin_git_interlock(
    origin_path: &Path,
    repository: &GitRepository,
) -> Result<(), SidequestFoldError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| SidequestFoldError::Clock("system clock is before Unix epoch".to_owned()))?
        .as_millis()
        .to_string();
    crate::workspace_init::initialize_for_repository(repository, origin_path, timestamp).map_err(
        |error| {
            SidequestFoldError::InvalidInput(format!(
                "could not restore origin workspace metadata before sidequest cleanup: {error}"
            ))
        },
    )?;
    crate::interlock::inspect_git_interlock_for_repository(repository)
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
        "integrationMode": entry.mode(),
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
            "tdiffCommand": format!("sd tdiff -s {}", entry.name),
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
) -> Result<(PathBuf, Option<GitRepository>), SidequestFoldError> {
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
) -> Result<(PathBuf, Option<GitRepository>), SidequestFoldError> {
    if !path_exists(path)? {
        return Err(SidequestFoldError::Missing(format!(
            "origin worktree {} for sidequest {} is missing at {}",
            entry.origin_wt_name,
            entry.name,
            path.display()
        )));
    }
    if repository_matches_path(recorded_repository, path) {
        if !legacy_alias && native_worktree_name(recorded_repository)? != entry.origin_wt_name {
            return Err(SidequestFoldError::InvalidInput(format!(
                "origin worktree at {} is not named {}",
                path.display(),
                entry.origin_wt_name
            )));
        }
        return Ok((path.to_path_buf(), None));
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
    Ok((path.to_path_buf(), Some(repository)))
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
    retain_receipt: bool,
}

fn prune_sidequest(input: PruneSidequestInput<'_>) -> Result<&'static str, SidequestFoldError> {
    let _sample = crate::perf::sample("sidequest:remove");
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
        retain_receipt,
    } = input;
    match repository.resolve_reference(stream_ref) {
        Ok(_) => repository.delete_reference(stream_ref, Some(stream_tip))?,
        Err(error) if retain_receipt && error.is_missing_reference() => {}
        Err(error) => return Err(error.into()),
    }
    if !sidequest_exists {
        retire_registry_entry(home_dir, entry, retain_receipt.then_some(merged_commit))?;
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
    retire_registry_entry(home_dir, entry, retain_receipt.then_some(merged_commit))?;
    Ok("pruned")
}

fn retire_registry_entry(
    home_dir: &Path,
    expected: &SidequestEntry,
    receipt: Option<String>,
) -> Result<(), SidequestFoldError> {
    mutate_global_sidequests(home_dir, |registry| {
        if registry
            .sidequests
            .get(&expected.name)
            .is_some_and(|current| current.same_instance(expected))
        {
            if let Some(commit) = receipt {
                if let Some(entry) = registry.sidequests.get_mut(&expected.name) {
                    entry.state = "finished".to_owned();
                    if let Some(receipt) = &mut entry.landing {
                        receipt.mark_pruned();
                    } else {
                        entry.merged_commit = Some(commit);
                    }
                }
            } else {
                registry.sidequests.remove(&expected.name);
            }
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
                if entry.landing.is_none() {
                    entry.merged_commit = Some(merged_commit);
                }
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
    let _sample = crate::perf::sample("sidequest:check-clean");
    if !from_inside {
        if footprint.is_empty() {
            return Ok(());
        }
        if repository.origin_footprint_is_clean(footprint)? {
            return Ok(());
        }
    }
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
    // WHY: Git lists a nested repository as `dir/`. The slash would hide a collision with its files.
    // Windows and macOS write `Dir/a` into `dir/`.
    let normalize = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/');
        if cfg!(any(windows, target_os = "macos")) {
            path.to_lowercase()
        } else {
            path.to_owned()
        }
    };
    let left = normalize(left);
    let right = normalize(right);
    left == right
        || left.starts_with(&(right.clone() + "/"))
        || right.starts_with(&(left.clone() + "/"))
}

fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn record_refresh(
    home_dir: &Path,
    name: &str,
    entry: &SidequestEntry,
    origin_repository: GitRepository,
    sidequest_repository: &GitRepository,
    base_sha: &str,
) -> Result<(), SidequestFoldError> {
    crate::stream::record_refreshed_sidequest_with_repositories(
        origin_repository,
        sidequest_repository,
        &entry.stream,
    )?;
    mutate_global_sidequests(home_dir, |registry| {
        if let Some(current) = registry.sidequests.get_mut(name) {
            if current.same_instance(entry) {
                current.base_sha = base_sha.to_owned();
            }
        }
    })?;
    Ok(())
}

fn ensure_clean(repository: &GitRepository, name: &str) -> Result<(), SidequestFoldError> {
    let _sample = crate::perf::sample("sidequest:check-clean");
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
    let identity = crate::config::resolve_commit_identity(home_dir, workspace_root, git_root)
        .map_err(|error| match error {
            crate::config::CommitIdentityError::Invalid(message) => {
                SidequestFoldError::InvalidInput(message)
            }
            crate::config::CommitIdentityError::Clock(message) => {
                SidequestFoldError::Clock(message)
            }
        })?;
    Ok(GitSignature {
        name: identity.name,
        email: identity.email,
        timestamp_seconds: identity.timestamp_seconds,
        offset_minutes: 0,
    })
}

fn parse_finish_args(args: &[String]) -> Result<FinishOptions, SidequestFoldError> {
    let mut name = None;
    let mut force = false;
    let mut all = false;
    let mut dry_run = false;
    let mut owner = None;
    let mut description = None;
    let mut finish_mode = None;
    let mut recover_fold = None;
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
            "-O" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    SidequestFoldError::InvalidInput("finish -O needs an owner".to_owned())
                })?;
                if value.is_empty() || owner.replace(value.clone()).is_some() {
                    return Err(SidequestFoldError::InvalidInput(
                        "finish -O needs one owner".to_owned(),
                    ));
                }
                index += 1;
            }
            "-F" => {
                index += 1;
                let value = args.get(index).map_or("", String::as_str);
                let mode = FinishMode::parse(value).map_err(|message| {
                    SidequestFoldError::InvalidInput(format!("finish -F {message}"))
                })?;
                if finish_mode.replace(mode).is_some() {
                    return Err(SidequestFoldError::InvalidInput(
                        "finish -F accepts one mode".to_owned(),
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
            "-t" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    SidequestFoldError::InvalidInput(
                        "finish -t needs an existing fold commit".to_owned(),
                    )
                })?;
                let fold = parse_commit(value, "existing fold")?;
                if recover_fold.replace(fold).is_some() {
                    return Err(SidequestFoldError::InvalidInput(
                        "finish -t accepts one existing fold".to_owned(),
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
    if recover_fold.is_some() && (name.is_none() || all || description.is_some() || force) {
        return Err(SidequestFoldError::InvalidInput(
            "finish -t requires one named sidequest and cannot be combined with -a, -d or -f"
                .to_owned(),
        ));
    }
    Ok(FinishOptions {
        name: name.filter(|value| !value.trim().is_empty()),
        force,
        all,
        dry_run,
        owner,
        description,
        finish_mode,
        recover_fold,
    })
}

struct FinishOptions {
    name: Option<String>,
    force: bool,
    all: bool,
    dry_run: bool,
    owner: Option<String>,
    description: Option<String>,
    finish_mode: Option<FinishMode>,
    recover_fold: Option<Oid>,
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
        .filter(|entry| entry.state != "finished")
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
        if !options.dry_run && entry.state == "active" && entry.landing.is_none() {
            let repository = GitRepository::discover(&entry.repo_root)?;
            let origin_tip = reference_target(&repository, &entry.origin_ref)?;
            if origin_tip.to_string() != entry.base_sha {
                if entry.mode() == IntegrationMode::Rebase {
                    records.push(json!({"name": name, "status": "needs-refresh",
                        "integrationMode": entry.mode(), "next": [format!("sd sidequest refresh {name}")]}));
                    continue;
                }
                let refreshed = refresh(
                    &[String::from("refresh"), name.clone()],
                    Some(Path::new(&entry.repo_root)),
                    home_dir,
                    FoldContext::default(),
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
        let mut record = finish(&args, repo_root, home_dir, FoldContext::default())?;
        if options.dry_run && entry.mode() == IntegrationMode::Rebase && record["stale"] == true {
            record["status"] = json!("needs-refresh");
        }
        records.push(record);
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
mod tests;

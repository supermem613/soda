use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::workspace_init::{initialize_for_repository, RepoMeta};
use crate::workspace_paths::WorkspacePaths;

#[derive(Debug)]
pub enum LifecycleError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for LifecycleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for LifecycleError {}

pub fn run(
    command: &str,
    args: &[String],
    invocation_root: &Path,
) -> Result<Value, LifecycleError> {
    match command {
        "init" => init(invocation_root, args),
        "connect" => connect(invocation_root, args),
        "clone" => clone_repository(invocation_root, args),
        "uninit" => uninit(invocation_root, args),
        _ => Err(LifecycleError::Invalid(format!(
            "unsupported lifecycle command '{command}'"
        ))),
    }
}

pub fn init(invocation_root: &Path, args: &[String]) -> Result<Value, LifecycleError> {
    let explicit_path = match args {
        [] => None,
        [path] => Some(path.as_str()),
        _ => return Err(usage("init [path]")),
    };
    let prepared = prepare_init_worktree(invocation_root, explicit_path)?;
    if let Err(error) = initialize(&prepared.repository_root) {
        return Err(rollback_init(
            &prepared.rollback,
            &prepared.repository_root,
            error,
        ));
    }
    let repo_root = prepared
        .repository_root
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_owned();
    Ok(json!({
        "repoRoot": repo_root,
        "branch": prepared.branch,
    }))
}

pub fn connect(invocation_root: &Path, args: &[String]) -> Result<Value, LifecycleError> {
    let (source, path) = match args {
        [] => (None, None),
        [source] => (Some(source), None),
        [source, path] => (Some(source), Some(path)),
        _ => return Err(usage("connect <remote> [path]")),
    };
    // An explicit path does not search the parent directories. A wrong path must not connect the
    // repository that contains it.
    let repository = match path {
        Some(path) => GitRepository::open(invocation_root.join(path)),
        None => GitRepository::discover(invocation_root),
    }
    .map_err(|error| failed(format!("could not discover repository: {error}")))?;
    let (repository_root, _) = extract_worktree_and_branch(&repository)?;
    let remote = source
        .map(|source| resolve_remote_source(invocation_root, source))
        .transpose()?;

    let rollback = existing_repo_init_rollback(&repository, &repository_root);
    let metadata = match initialize(&repository_root) {
        Ok(metadata) => metadata,
        Err(error) => return Err(rollback_init(&rollback, &repository_root, error)),
    };
    if let Some(remote) = remote {
        let repository = GitRepository::discover(&repository_root)
            .map_err(|error| failed(format!("could not open repository: {error}")))?;
        repository
            .connect_origin(&remote)
            .map_err(|error| failed(format!("could not connect repository: {error}")))?;
        Ok(json!([{
            "action": "connected",
            "repoId": metadata.repo_id,
            "repoPath": repository_root.to_string_lossy(),
            "originUrl": remote,
        }]))
    } else {
        Ok(initialized_output("connected", &repository_root, &metadata))
    }
}

pub fn clone_repository(invocation_root: &Path, args: &[String]) -> Result<Value, LifecycleError> {
    let mut branch = None;
    let mut depth = None;
    let mut positionals = Vec::new();
    let mut arguments = args.iter();
    let mut literal = false;
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--" if !literal => literal = true,
            "-b" if !literal => {
                if branch.is_some() {
                    return Err(invalid("clone accepts -b only once"));
                }
                let value = arguments
                    .next()
                    .ok_or_else(|| invalid("clone -b requires a branch"))?;
                if !git2::Reference::is_valid_name(&format!("refs/heads/{value}"))
                    || value.starts_with('-')
                {
                    return Err(invalid(format!("invalid clone branch '{value}'")));
                }
                branch = Some(value.as_str());
            }
            "-m" if !literal => {
                if depth.is_some() {
                    return Err(invalid("clone accepts -m only once"));
                }
                let value = arguments
                    .next()
                    .ok_or_else(|| invalid("clone -m requires a positive integer count"))?;
                let parsed = value
                    .parse::<i32>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| {
                        invalid(format!(
                            "invalid clone depth '{value}': expected a positive integer"
                        ))
                    })?;
                depth = Some(parsed);
            }
            flag if !literal && flag.starts_with('-') => {
                return Err(invalid(format!("unknown clone flag '{flag}'")));
            }
            _ => positionals.push(argument),
        }
    }
    let (source, destination) = match positionals.as_slice() {
        [source] => {
            let url = resolve_clone_source(invocation_root, source)?;
            let destination = invocation_root.join(clone_name(&url).ok_or_else(|| {
                invalid("clone source does not provide a destination directory name")
            })?);
            (url, destination)
        }
        [source, destination] => (
            resolve_clone_source(invocation_root, source)?,
            resolve_destination(invocation_root, destination)?,
        ),
        _ => {
            return Err(usage(
                "clone [-b <branch>] [-m <count>] <repository-or-url> [destination]",
            ))
        }
    };
    validate_clone_destination(&destination)?;
    let destination_was_present = destination.exists();

    crate::progress::phase("Cloning repository");
    let repository =
        match GitRepository::clone_repository_with_options(&source, &destination, branch, depth) {
            Ok(repository) => repository,
            Err(error) => {
                return Err(cleanup_after_failure(
                    &destination,
                    destination_was_present,
                    failed(format!("could not clone repository: {error}")),
                ));
            }
        };
    let repository_root = repository
        .info()
        .worktree
        .clone()
        .ok_or_else(|| failed("cloned repository has no worktree".to_owned()))?;
    crate::progress::phase("Initializing workspace");
    let metadata = match initialize(&repository_root) {
        Ok(metadata) => metadata,
        Err(error) => {
            return Err(cleanup_after_failure(
                &destination,
                destination_was_present,
                error,
            ));
        }
    };
    if let Some(branch) = branch {
        if let Err(error) = crate::stream::run(
            &["bind".to_owned(), format!("origin/{branch}")],
            &repository_root,
        ) {
            return Err(cleanup_after_failure(
                &destination,
                destination_was_present,
                failed(format!("could not bind cloned branch: {error}")),
            ));
        }
    }

    Ok(json!([{
        "action": "cloned",
        "repoId": metadata.repo_id,
        "repoPath": repository_root.to_string_lossy(),
        "originUrl": source,
    }]))
}

pub fn uninit(invocation_root: &Path, args: &[String]) -> Result<Value, LifecycleError> {
    if !args.is_empty() {
        return Err(usage("uninit"));
    }
    let repository = GitRepository::discover(invocation_root)
        .map_err(|error| failed(format!("could not discover repository: {error}")))?;
    let paths = WorkspacePaths::from_common_git_dir(&repository.info().common_git_dir)
        .ok_or_else(|| failed("repository common git directory has no parent".to_owned()))?;
    let workspace_root = paths.root().to_path_buf();
    let repository_root = repository
        .info()
        .worktree
        .clone()
        .ok_or_else(|| failed("uninit requires a repository worktree".to_owned()))?;

    match fs::symlink_metadata(&workspace_root) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(failed(format!(
                "refusing to remove symbolic-link workspace {}",
                workspace_root.display()
            )));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(failed(format!(
                "refusing to remove non-directory workspace {}",
                workspace_root.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(json!([{
                "action": "uninitialized",
                "removed": false,
                "workspacePath": workspace_root.to_string_lossy(),
            }]));
        }
        Err(error) => {
            return Err(failed(format!(
                "could not inspect workspace {}: {error}",
                workspace_root.display()
            )));
        }
    }

    let worktree_hooks_dir =
        WorkspacePaths::from_repo_root(&repository_root).git_interlock_hooks_dir();
    let common_hooks_dir = paths.git_interlock_hooks_dir();
    let default_hooks_dir = repository.info().common_git_dir.join("hooks");
    // WHY: Refuse BEFORE uninstalling the interlock whenever any active, default (.git/hooks), or post-uninstall
    // hooks path would target inside .sd so refused uninit leaves managed hook scripts and config untouched.
    let mut preflight_hooks_paths =
        crate::interlock::preflight_uninit_hooks_paths(&repository, &repository_root)
            .map_err(|error| failed(format!("could not inspect core.hooksPath: {error}")))?;
    preflight_hooks_paths.push((repository_root.clone(), default_hooks_dir.clone()));
    ensure_no_hooks_paths_inside_workspace(
        &preflight_hooks_paths,
        &workspace_root,
        &common_hooks_dir,
        &worktree_hooks_dir,
    )?;

    let interlock = crate::interlock::uninstall_git_interlock(&repository_root)
        .map_err(|error| failed(format!("could not uninstall git interlock: {error}")))?;
    let mut active_hooks_paths =
        crate::interlock::configured_hooks_paths_for_repository(&repository, &repository_root)
            .map_err(|error| failed(format!("could not inspect core.hooksPath: {error}")))?;
    if let Some(retained_path) = interlock.retained_configured_hooks_path.as_ref() {
        active_hooks_paths.push((repository_root.clone(), retained_path.clone()));
    }
    active_hooks_paths.push((repository_root.clone(), default_hooks_dir));
    ensure_no_hooks_paths_inside_workspace(
        &active_hooks_paths,
        &workspace_root,
        &common_hooks_dir,
        &worktree_hooks_dir,
    )?;
    let removal = crate::perf::span("file:remove-tree");
    fs::remove_dir_all(&workspace_root).map_err(|error| {
        failed(format!(
            "could not remove workspace {}: {error}",
            workspace_root.display()
        ))
    })?;
    drop(removal);
    crate::undo::remove_all_pins(&repository_root)
        .map_err(|error| failed(format!("could not remove operation refs: {error}")))?;
    let mut output = json!([{
        "action": "uninitialized",
        "removed": true,
        "workspacePath": workspace_root.to_string_lossy(),
    }]);
    if let Some(retained_path) = interlock.retained_configured_hooks_path {
        output[0]["interlock"] = json!({
            "retainedHooksPath": retained_path.to_string_lossy(),
        });
    }
    Ok(output)
}

fn ensure_no_hooks_paths_inside_workspace(
    hooks_paths: &[(PathBuf, PathBuf)],
    workspace_root: &Path,
    common_hooks_dir: &Path,
    worktree_hooks_dir: &Path,
) -> Result<(), LifecycleError> {
    for (base_root, configured_path) in hooks_paths {
        let within_workspace =
            crate::interlock::is_configured_path_within(base_root, configured_path, workspace_root)
                .map_err(|error| failed(format!("could not inspect core.hooksPath: {error}")))?;
        let targets_common_hooks = crate::interlock::is_configured_managed_hooks_path(
            base_root,
            configured_path,
            common_hooks_dir,
        )
        .map_err(|error| failed(format!("could not inspect core.hooksPath: {error}")))?;
        let targets_worktree_hooks = crate::interlock::is_configured_managed_hooks_path(
            base_root,
            configured_path,
            worktree_hooks_dir,
        )
        .map_err(|error| failed(format!("could not inspect core.hooksPath: {error}")))?;
        if within_workspace || targets_common_hooks || targets_worktree_hooks {
            return Err(failed(format!(
                "refusing to remove workspace {} while core.hooksPath still targets {} inside the workspace; update core.hooksPath or run `sd doctor fix` first",
                workspace_root.display(),
                configured_path.display()
            )));
        }
    }
    Ok(())
}

fn initialize(repository_root: &Path) -> Result<RepoMeta, LifecycleError> {
    let timestamp = timestamp_now()?;
    // Each open reads many small files, so all steps use one open repository.
    let repository = GitRepository::discover(repository_root)
        .map_err(|error| failed(format!("could not initialize workspace: {error}")))?;
    let metadata = initialize_for_repository(&repository, repository_root, timestamp.clone())
        .map_err(|error| failed(format!("could not initialize workspace: {error}")))?;
    crate::interlock::install_git_interlock_with_repository(&repository)
        .map_err(|error| failed(format!("could not install git interlock: {error}")))?;
    let context =
        crate::workspace_init::cli_workspace_from_repository(repository, timestamp.clone())
            .map_err(|error| failed(format!("could not load initialized workspace: {error}")))?;
    crate::stream::current_binding(&context, &timestamp)
        .map_err(|error| failed(format!("could not initialize stream binding: {error}")))?;
    Ok(metadata)
}

enum InitRollback {
    None,
    CreatedDirectory(PathBuf),
    CreatedGitDir {
        git_dir: PathBuf,
        created_workspaces: Vec<PathBuf>,
    },
    CreatedWorkspace(Vec<PathBuf>),
}

struct PreparedInitWorktree {
    repository_root: PathBuf,
    branch: String,
    rollback: InitRollback,
}

fn existing_repo_init_rollback(repository: &GitRepository, repository_root: &Path) -> InitRollback {
    let mut created = Vec::new();
    let worktree_sd = repository_root.join(".sd");
    if !worktree_sd.exists() {
        created.push(worktree_sd.clone());
    }
    if let Some(common_sd) = WorkspacePaths::from_common_git_dir(&repository.info().common_git_dir)
        .map(|paths| paths.root().to_path_buf())
    {
        if !common_sd.exists() && !crate::workspace_paths::paths_equal(&common_sd, &worktree_sd) {
            created.push(common_sd);
        }
    }
    if created.is_empty() {
        InitRollback::None
    } else {
        InitRollback::CreatedWorkspace(created)
    }
}

fn prepare_init_worktree(
    invocation_root: &Path,
    explicit_path: Option<&str>,
) -> Result<PreparedInitWorktree, LifecycleError> {
    let _sample = crate::perf::sample("init:prepare-repository");
    match explicit_path {
        None => {
            let metadata = fs::metadata(invocation_root).map_err(|error| {
                invalid(format!(
                    "repository path {} is not accessible: {error}",
                    invocation_root.display()
                ))
            })?;
            if !metadata.is_dir() {
                return Err(invalid("repository path must be a directory"));
            }
            match GitRepository::discover(invocation_root) {
                Ok(repository) => {
                    let (repository_root, branch) = extract_worktree_and_branch(&repository)?;
                    let rollback = existing_repo_init_rollback(&repository, &repository_root);
                    Ok(PreparedInitWorktree {
                        repository_root,
                        branch,
                        rollback,
                    })
                }
                Err(GitRepositoryError::Discover(ref details)) if details.code == "NotFound" => {
                    init_in_existing_directory(invocation_root)
                }
                Err(error) => Err(failed(format!("could not discover repository: {error}"))),
            }
        }
        Some(raw) => {
            if raw.trim().is_empty() {
                return Err(invalid("repository path must not be empty"));
            }
            let target = resolve_path(invocation_root, raw);
            match fs::metadata(&target) {
                Ok(metadata) => {
                    if !metadata.is_dir() {
                        return Err(invalid("repository path must be a directory"));
                    }
                    match GitRepository::open(&target) {
                        Ok(repository) => {
                            let (repository_root, branch) =
                                extract_worktree_and_branch(&repository)?;
                            let rollback =
                                existing_repo_init_rollback(&repository, &repository_root);
                            Ok(PreparedInitWorktree {
                                repository_root,
                                branch,
                                rollback,
                            })
                        }
                        Err(GitRepositoryError::Discover(ref details))
                            if details.code == "NotFound" =>
                        {
                            init_in_existing_directory(&target)
                        }
                        Err(error) => Err(failed(format!("could not open repository: {error}"))),
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let repository = match GitRepository::init(&target) {
                        Ok(repository) => repository,
                        Err(error) => {
                            return Err(cleanup_after_failure(
                                &target,
                                false,
                                failed(format!("could not initialize repository: {error}")),
                            ));
                        }
                    };
                    let (repository_root, branch) = extract_worktree_and_branch(&repository)?;
                    Ok(PreparedInitWorktree {
                        repository_root,
                        branch,
                        rollback: InitRollback::CreatedDirectory(target),
                    })
                }
                Err(error) => Err(invalid(format!(
                    "repository path {} is not accessible: {error}",
                    target.display()
                ))),
            }
        }
    }
}

fn init_in_existing_directory(target: &Path) -> Result<PreparedInitWorktree, LifecycleError> {
    let git_dir = target.join(".git");
    let git_existed = git_dir.exists();
    let sd_existed = target.join(".sd").exists();
    let repository = match GitRepository::init(target) {
        Ok(repository) => repository,
        Err(error) => {
            let primary = failed(format!("could not initialize repository: {error}"));
            if git_existed {
                return Err(primary);
            }
            return Err(cleanup_after_failure(&git_dir, false, primary));
        }
    };
    let (repository_root, branch) = extract_worktree_and_branch(&repository)?;
    Ok(PreparedInitWorktree {
        repository_root: repository_root.clone(),
        branch,
        rollback: if git_existed {
            existing_repo_init_rollback(&repository, &repository_root)
        } else {
            let mut created_workspaces = Vec::new();
            if !sd_existed {
                created_workspaces.push(repository_root.join(".sd"));
            }
            InitRollback::CreatedGitDir {
                git_dir,
                created_workspaces,
            }
        },
    })
}

fn rollback_init(
    rollback: &InitRollback,
    repository_root: &Path,
    primary_error: LifecycleError,
) -> LifecycleError {
    match rollback {
        InitRollback::None => primary_error,
        InitRollback::CreatedDirectory(path) => cleanup_after_failure(path, false, primary_error),
        InitRollback::CreatedWorkspace(sd_dirs) => {
            let mut cleanup_errors = Vec::new();
            for sd_dir in sd_dirs {
                if let Err(error) = cleanup_created_destination(sd_dir, false) {
                    cleanup_errors.push(format!("{}: {error}", sd_dir.display()));
                }
            }
            if cleanup_errors.is_empty() {
                primary_error
            } else {
                failed(format!(
                    "{primary_error}; additionally could not clean up {}: {}",
                    repository_root.display(),
                    cleanup_errors.join("; ")
                ))
            }
        }
        InitRollback::CreatedGitDir {
            git_dir,
            created_workspaces,
        } => {
            let mut cleanup_errors = Vec::new();
            for sd_dir in created_workspaces {
                if let Err(error) = cleanup_created_destination(sd_dir, false) {
                    cleanup_errors.push(format!("{}: {error}", sd_dir.display()));
                }
            }
            if let Err(error) = cleanup_created_destination(git_dir, false) {
                cleanup_errors.push(format!("{}: {error}", git_dir.display()));
            }
            if cleanup_errors.is_empty() {
                primary_error
            } else {
                failed(format!(
                    "{primary_error}; additionally could not clean up {}: {}",
                    repository_root.display(),
                    cleanup_errors.join("; ")
                ))
            }
        }
    }
}

fn extract_worktree_and_branch(
    repository: &GitRepository,
) -> Result<(PathBuf, String), LifecycleError> {
    let info = repository.info();
    if info.bare {
        return Err(invalid("lifecycle commands require a non-bare repository"));
    }
    let worktree = info
        .worktree
        .clone()
        .ok_or_else(|| invalid("lifecycle commands require a repository worktree"))?;
    let branch = info
        .head_name
        .as_deref()
        .and_then(|name| name.strip_prefix("refs/heads/"))
        .filter(|name| !name.is_empty())
        .unwrap_or("main")
        .to_owned();
    Ok((worktree, branch))
}

fn discover_worktree(path: &Path) -> Result<PathBuf, LifecycleError> {
    let repository = GitRepository::discover(path)
        .map_err(|error| failed(format!("could not discover repository: {error}")))?;
    extract_worktree_and_branch(&repository).map(|(worktree, _)| worktree)
}

fn resolve_destination(invocation_root: &Path, raw: &str) -> Result<PathBuf, LifecycleError> {
    if raw.trim().is_empty() {
        return Err(invalid("clone destination must not be empty".to_owned()));
    }
    Ok(resolve_path(invocation_root, raw))
}

fn resolve_remote_source(invocation_root: &Path, raw: &str) -> Result<String, LifecycleError> {
    if raw.trim().is_empty() {
        return Err(invalid("connect source must not be empty".to_owned()));
    }
    if is_supported_remote(raw) {
        return Ok(raw.to_owned());
    }
    if let Some(path) = local_source_path(invocation_root, raw)? {
        let _ = discover_worktree(&path)?;
        return Ok(path.to_string_lossy().into_owned());
    }
    Err(invalid(
        "connect source must be a repository path or a supported URL".to_owned(),
    ))
}

fn resolve_clone_source(invocation_root: &Path, raw: &str) -> Result<String, LifecycleError> {
    if raw.trim().is_empty() {
        return Err(invalid("clone source must not be empty".to_owned()));
    }
    if is_supported_remote(raw) {
        return Ok(raw.to_owned());
    }
    if let Some(path) = local_source_path(invocation_root, raw)? {
        let _ = discover_worktree(&path)?;
        return Ok(path.to_string_lossy().into_owned());
    }
    Err(invalid(
        "clone source must be a repository path or a supported URL".to_owned(),
    ))
}

fn local_source_path(invocation_root: &Path, raw: &str) -> Result<Option<PathBuf>, LifecycleError> {
    // Windows rejects URL syntax as a filename before remote resolution can run.
    if raw.contains("://") && is_supported_remote(raw) {
        return Ok(None);
    }
    let candidate = if let Some(path) = raw.strip_prefix("file://") {
        if path.is_empty() {
            return Err(invalid("file URL must include a path".to_owned()));
        }
        PathBuf::from(path.trim_start_matches('/'))
    } else {
        resolve_path(invocation_root, raw)
    };
    match fs::metadata(&candidate) {
        Ok(metadata) if metadata.is_dir() => Ok(Some(candidate)),
        Ok(_) => Err(invalid(
            "local repository source must be a directory".to_owned(),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if raw.starts_with("file://") {
                Err(invalid(format!(
                    "local repository source {} does not exist",
                    candidate.display()
                )))
            } else {
                Ok(None)
            }
        }
        Err(error) => Err(invalid(format!(
            "could not inspect local repository source {}: {error}",
            candidate.display()
        ))),
    }
}

fn validate_clone_destination(destination: &Path) -> Result<(), LifecycleError> {
    if destination.exists() {
        let metadata = fs::metadata(destination).map_err(|error| {
            invalid(format!(
                "clone destination {} is not accessible: {error}",
                destination.display()
            ))
        })?;
        if !metadata.is_dir() {
            return Err(invalid("clone destination must be a directory".to_owned()));
        }
        let mut entries = fs::read_dir(destination).map_err(|error| {
            invalid(format!(
                "could not inspect clone destination {}: {error}",
                destination.display()
            ))
        })?;
        if entries
            .next()
            .transpose()
            .map_err(|error| {
                invalid(format!(
                    "could not inspect clone destination {}: {error}",
                    destination.display()
                ))
            })?
            .is_some()
        {
            return Err(invalid(
                "clone destination must not contain existing entries".to_owned(),
            ));
        }
    } else if let Some(parent) = destination.parent() {
        let metadata = fs::metadata(parent).map_err(|error| {
            invalid(format!(
                "clone destination parent {} is not accessible: {error}",
                parent.display()
            ))
        })?;
        if !metadata.is_dir() {
            return Err(invalid(
                "clone destination parent must be a directory".to_owned(),
            ));
        }
    }
    Ok(())
}

fn cleanup_after_failure(
    destination: &Path,
    was_present: bool,
    primary_error: LifecycleError,
) -> LifecycleError {
    match cleanup_created_destination(destination, was_present) {
        Ok(()) => primary_error,
        Err(cleanup_error) => failed(format!(
            "{primary_error}; additionally could not remove clone destination {}: {cleanup_error}",
            destination.display()
        )),
    }
}

fn cleanup_created_destination(destination: &Path, was_present: bool) -> io::Result<()> {
    if !was_present && destination.is_dir() {
        #[cfg(windows)]
        let removable = fs::canonicalize(destination).unwrap_or_else(|_| destination.to_path_buf());
        #[cfg(not(windows))]
        let removable = destination.to_path_buf();
        fs::remove_dir_all(removable)?;
    }
    Ok(())
}

fn clone_name(source: &str) -> Option<String> {
    let source = source.trim_end_matches(['/', '\\']);
    let source = source.rsplit_once('/').map_or(source, |(_, value)| value);
    let source = source.rsplit_once('\\').map_or(source, |(_, value)| value);
    let source = source.strip_suffix(".git").unwrap_or(source);
    (!source.is_empty()).then(|| source.to_owned())
}

fn resolve_path(base: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn is_supported_remote(raw: &str) -> bool {
    if raw.starts_with("file://") {
        return false;
    }
    if ["https://", "http://", "ssh://", "git://"]
        .iter()
        .any(|prefix| raw.starts_with(prefix))
    {
        return true;
    }
    if is_windows_drive_source(raw) {
        return false;
    }
    raw.split_once(':').is_some_and(|(authority, path)| {
        !authority.is_empty()
            && !authority.contains(['/', '\\'])
            && !path.is_empty()
            && !path.starts_with("//")
    })
}

fn is_windows_drive_source(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn timestamp_now() -> Result<String, LifecycleError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failed("system clock is before Unix epoch".to_owned()))?;
    Ok(elapsed.as_millis().to_string())
}

fn initialized_output(action: &str, repository_root: &Path, metadata: &RepoMeta) -> Value {
    json!([{
        "action": action,
        "repoId": metadata.repo_id,
        "repoPath": repository_root.to_string_lossy(),
    }])
}

fn usage(command: &str) -> LifecycleError {
    invalid(format!("usage: sd {command}"))
}

fn invalid(message: impl Into<String>) -> LifecycleError {
    LifecycleError::Invalid(message.into())
}

fn failed(message: impl Into<String>) -> LifecycleError {
    LifecycleError::Failed(message.into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{render_at, INVALID_INPUT_EXIT_CODE, SUCCESS_EXIT_CODE};
    use git2::{Repository, RepositoryInitOptions, Signature};
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEMP_DIR_COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDirectory {
        path: PathBuf,
    }

    impl TempDirectory {
        fn new(name: &str) -> Self {
            let unique = checked_test_result(
                SystemTime::now().duration_since(UNIX_EPOCH),
                "test clock is before Unix epoch",
            )
            .as_nanos();
            let sequence = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "soda-lifecycle-{name}-{}-{unique}-{sequence}",
                std::process::id()
            ));
            checked_test_result(fs::create_dir_all(&path), "create temp lifecycle dir");
            let path = checked_test_result(fs::canonicalize(&path), "canonicalize temp dir");
            Self { path }
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            if self.path.exists() {
                checked_test_result(
                    cleanup_created_destination(&self.path, false),
                    "remove temp lifecycle dir",
                );
            }
        }
    }

    struct TestRepository {
        root: PathBuf,
    }

    fn checked_test_result<T, E: fmt::Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{}: {}", context, error),
        }
    }

    fn checked_test_option<T>(option: Option<T>, context: &str) -> T {
        match option {
            Some(value) => value,
            None => panic!("{}", context),
        }
    }

    impl TestRepository {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join("soda-lifecycle-tests")
                .join(format!("{name}-{}", uuid::Uuid::new_v4()));
            checked_test_result(fs::create_dir_all(&root), "create lifecycle test root");
            let root =
                checked_test_result(fs::canonicalize(&root), "canonicalize lifecycle test root");
            let mut init_options = RepositoryInitOptions::new();
            init_options.initial_head("main");
            let repository = checked_test_result(
                Repository::init_opts(&root, &init_options),
                "initialize lifecycle test repo",
            );
            checked_test_result(
                fs::write(root.join("README"), b"lifecycle\n"),
                "write lifecycle test file",
            );
            let mut index = checked_test_result(repository.index(), "read lifecycle test index");
            checked_test_result(
                index.add_path(Path::new("README")),
                "stage lifecycle test file",
            );
            let tree_id = checked_test_result(index.write_tree(), "write lifecycle test tree");
            checked_test_result(index.write(), "persist lifecycle test index");
            let tree =
                checked_test_result(repository.find_tree(tree_id), "find lifecycle test tree");
            let signature = checked_test_result(
                Signature::now("Soda Test", "soda-test@example.invalid"),
                "create lifecycle test signature",
            );
            checked_test_result(
                repository.commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "lifecycle test",
                    &tree,
                    &[],
                ),
                "create lifecycle test commit",
            );
            Self { root }
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            checked_test_result(fs::remove_dir_all(&self.root), "remove lifecycle test repo");
        }
    }

    fn output_value(output: &crate::CliOutput) -> Value {
        checked_test_result(
            serde_json::from_str(&output.stdout),
            "parse lifecycle output",
        )
    }

    #[test]
    fn init_is_idempotent_and_uninit_removes_only_workspace_state() {
        let repository = TestRepository::new("init");
        let first = render_at(&repository.root, ["init"]);
        assert_eq!(first.exit_code, SUCCESS_EXIT_CODE);
        assert!(repository.root.join(".sd").is_dir());
        let first_value = output_value(&first);
        assert_eq!(first_value["data"]["branch"], "main");
        let repo_root = checked_test_option(
            first_value["data"]["repoRoot"].as_str(),
            "init repoRoot must be a string",
        );
        assert!(!repo_root.is_empty());
        assert!(!repo_root.ends_with(['\\', '/']));

        let second = render_at(&repository.root, ["init"]);
        assert_eq!(second.exit_code, SUCCESS_EXIT_CODE);
        assert_eq!(output_value(&second)["data"], first_value["data"]);

        checked_test_result(
            fs::write(repository.root.join("keep.txt"), b"keep\n"),
            "write keep file",
        );
        let uninit = render_at(&repository.root, ["uninit"]);
        assert_eq!(uninit.exit_code, SUCCESS_EXIT_CODE);
        assert!(!repository.root.join(".sd").exists());
        assert_eq!(
            checked_test_result(fs::read(repository.root.join("keep.txt")), "read keep file",),
            b"keep\n"
        );
    }

    #[test]
    fn lifecycle_interlock_install_and_uninit_restores_prior_hooks_path() {
        let repository = TestRepository::new("interlock-lifecycle");
        let prior_hooks_path = repository.root.join("custom-hooks");
        let user_hook_path = prior_hooks_path.join("user-hook");
        checked_test_result(
            fs::create_dir_all(&prior_hooks_path),
            "create prior hooks directory",
        );
        checked_test_result(
            fs::write(&user_hook_path, b"user hook\n"),
            "write user hook",
        );
        let lifecycle_repository = checked_test_result(
            Repository::open(&repository.root),
            "open lifecycle repository",
        );
        let mut lifecycle_config =
            checked_test_result(lifecycle_repository.config(), "open lifecycle config");
        checked_test_result(
            lifecycle_config.set_str("core.hooksPath", "custom-hooks"),
            "set prior hooks path",
        );

        let initialized = render_at(&repository.root, ["init"]);
        assert_eq!(
            initialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            initialized.stdout
        );

        let inspection = checked_test_result(
            crate::interlock::inspect_git_interlock(&repository.root),
            "inspect interlock",
        );
        assert_eq!(
            inspection.status,
            crate::interlock::GitInterlockStatus::Healthy
        );
        assert!(inspection
            .hooks
            .iter()
            .all(|hook| hook.exists && hook.matches));

        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let metadata = checked_test_result(
            crate::interlock_meta::read_interlock_meta(&workspace.git_interlock_meta_path()),
            "read interlock metadata",
        );
        assert_eq!(metadata.prior_hooks_path, "custom-hooks");

        let uninitialized = render_at(&repository.root, ["uninit"]);
        assert_eq!(
            uninitialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            uninitialized.stdout
        );
        let restored_config = checked_test_result(
            Repository::open(&repository.root),
            "reopen lifecycle repository",
        );
        let restored_config =
            checked_test_result(restored_config.config(), "open restored lifecycle config");
        let restored = checked_test_result(
            restored_config.get_string("core.hooksPath"),
            "read restored hooks path",
        );
        assert_eq!(restored, "custom-hooks");
        assert!(!workspace.git_interlock_hooks_dir().exists());
        assert!(user_hook_path.is_file());
        assert!(!workspace.root().exists());
    }

    #[test]
    fn uninit_retains_external_hooks_path_after_interlock_ownership_changes() {
        let repository = TestRepository::new("interlock-retain");
        let initialized = render_at(&repository.root, ["init"]);
        assert_eq!(
            initialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            initialized.stdout
        );

        let external_hooks_path = repository.root.join("external-hooks");
        let external_hook = external_hooks_path.join("pre-commit");
        checked_test_result(
            fs::create_dir_all(&external_hooks_path),
            "create external hooks directory",
        );
        checked_test_result(
            fs::write(&external_hook, b"external hook\n"),
            "write external hook",
        );
        let retained_config = checked_test_result(
            Repository::open(&repository.root),
            "open retained-hooks repository",
        );
        let mut retained_config =
            checked_test_result(retained_config.config(), "open retained-hooks config");
        checked_test_result(
            retained_config.set_str(
                "core.hooksPath",
                checked_test_option(external_hooks_path.to_str(), "render external hooks path"),
            ),
            "take external hooks ownership",
        );

        let uninitialized = render_at(&repository.root, ["uninit"]);
        assert_eq!(
            uninitialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            uninitialized.stdout
        );
        let retained_config = checked_test_result(
            Repository::open(&repository.root),
            "reopen retained-hooks repository",
        );
        let retained_config = checked_test_result(
            retained_config.config(),
            "open retained-hooks restored config",
        );
        let retained = checked_test_result(
            retained_config.get_string("core.hooksPath"),
            "read retained hooks path",
        );
        assert_eq!(PathBuf::from(retained), external_hooks_path);
        assert_eq!(
            checked_test_result(fs::read(&external_hook), "read retained external hook",),
            b"external hook\n"
        );
        assert!(!repository.root.join(".sd").exists());
    }

    #[test]
    fn invalid_clone_refuses_before_destination_mutation() {
        let repository = TestRepository::new("invalid-clone");
        let destination = repository.root.join("clone-destination");
        let output = render_at(
            &repository.root,
            [
                "clone",
                "not-a-supported-source",
                checked_test_option(destination.to_str(), "render clone destination path"),
            ],
        );
        assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
        assert_eq!(output_value(&output)["ok"], false);
        assert!(!destination.exists());
    }

    #[test]
    fn remote_urls_resolve_for_clone_and_connect() {
        let repository = TestRepository::new("remote-sources");
        for source in [
            "https://github.com/supermem613/industry",
            "http://example.invalid/team/repository.git",
            "ssh://git@example.invalid/team/repository.git",
            "git://example.invalid/team/repository.git",
            "git@example.invalid:team/repository.git",
            "git@example.invalid:/srv/repository.git",
            "example.invalid:team/repository.git",
        ] {
            assert_eq!(
                checked_test_result(
                    resolve_clone_source(&repository.root, source),
                    "resolve remote clone source",
                ),
                source
            );
            assert_eq!(
                checked_test_result(
                    resolve_remote_source(&repository.root, source),
                    "resolve remote connect source",
                ),
                source
            );
        }
        assert!(is_supported_remote(
            "git@example.invalid:team/repository.git"
        ));
        assert!(!is_supported_remote("C:\\repo"));
        assert!(!is_supported_remote("C:/repo"));
        assert!(!is_supported_remote("C:repo"));
    }

    #[test]
    fn remote_url_connect_preserves_origin() {
        let repository = TestRepository::new("remote-connect");
        let source = "https://github.com/supermem613/industry";
        let connected = render_at(&repository.root, ["connect", source]);
        assert_eq!(
            connected.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            connected.stdout
        );
        assert_eq!(output_value(&connected)["data"][0]["originUrl"], source);
        assert_eq!(
            Repository::open(&repository.root)
                .and_then(|repository| {
                    repository
                        .find_remote("origin")
                        .and_then(|remote| remote.url().map(str::to_owned))
                })
                .map_err(|error| error.to_string()),
            Ok(source.to_owned())
        );
    }

    #[test]
    fn local_clone_and_file_connect_use_native_git2() {
        let source = TestRepository::new("source");
        let destination_parent = TestRepository::new("destination-parent");
        let destination = destination_parent.root.join("copy");
        let source_text = source.root.to_string_lossy().into_owned();
        let cloned = render_at(
            &destination_parent.root,
            [
                "clone",
                source_text.as_str(),
                checked_test_option(destination.to_str(), "render clone destination path"),
            ],
        );
        assert_eq!(cloned.exit_code, SUCCESS_EXIT_CODE, "{}", cloned.stdout);
        assert!(destination.join(".sd").is_dir());
        assert!(destination.join("README").is_file());

        let connected = render_at(
            &destination,
            [
                "connect",
                checked_test_option(source.root.to_str(), "render source repository path"),
            ],
        );
        assert_eq!(
            connected.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            connected.stdout
        );
        let repository =
            checked_test_result(Repository::open(&destination), "open connected repository");
        let remote = checked_test_result(repository.find_remote("origin"), "read connected origin");
        assert_eq!(
            remote.url(),
            Ok(checked_test_option(
                source.root.to_str(),
                "render source repository path",
            ))
        );
    }

    #[test]
    fn lifecycle_invalid_shapes_keep_existing_workspace() {
        let repository = TestRepository::new("invalid-shapes");
        let initialized = render_at(&repository.root, ["init"]);
        assert_eq!(initialized.exit_code, SUCCESS_EXIT_CODE);
        let before = checked_test_result(
            fs::read(repository.root.join(".sd").join("repo-id")),
            "read lifecycle identity",
        );

        let invalid = render_at(&repository.root, ["uninit", "unexpected"]);
        assert_eq!(invalid.exit_code, INVALID_INPUT_EXIT_CODE);
        assert_eq!(
            checked_test_result(
                fs::read(repository.root.join(".sd").join("repo-id")),
                "read identity",
            ),
            before
        );

        let failed = render_at(&repository.root, ["connect", ""]);
        assert_eq!(failed.exit_code, INVALID_INPUT_EXIT_CODE);
        assert_eq!(output_value(&failed)["command"], "connect");
        assert_eq!(output_value(&failed)["ok"], false);
    }

    #[test]
    fn clone_checks_out_files_beyond_windows_max_path() {
        struct TempDirGuard {
            root: PathBuf,
        }

        impl Drop for TempDirGuard {
            fn drop(&mut self) {
                let removable = fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
                let _ = fs::remove_dir_all(removable);
            }
        }

        let sandbox = TempDirGuard {
            root: std::env::temp_dir()
                .join(format!("sd-clone-long-paths-{}", uuid::Uuid::new_v4())),
        };
        checked_test_result(fs::create_dir_all(&sandbox.root), "create sandbox root");

        let source_path = sandbox.root.join("MIPDSProto-source");
        let source = checked_test_result(
            Repository::init(&source_path),
            "initialize long-path source fixture repository",
        );
        // Modeled on the reported MIPDSProto checkout failure under tools/industry/src/classifier/...
        let segments = [
            "tools",
            "industry",
            "src",
            "classifier",
            "segment-a-0123456789abcdef",
            "segment-b-0123456789abcdef",
            "segment-c-0123456789abcdef",
            "segment-d-0123456789abcdef",
            "segment-e-0123456789abcdef",
            "segment-f-0123456789abcdef",
            "segment-g-0123456789abcdef",
            "segment-h-0123456789abcdef",
        ];
        let file_name = "classifier_model_definition.txt";
        let expected_contents = b"classifier fixture";
        let blob_id = checked_test_result(source.blob(expected_contents), "create long-path blob");
        let mut current_tree = {
            let mut builder =
                checked_test_result(source.treebuilder(None), "create leaf tree builder");
            checked_test_result(
                builder.insert(file_name, blob_id, 0o100644),
                "insert long-path file into leaf tree",
            );
            checked_test_result(builder.write(), "write leaf tree")
        };
        for segment in segments.iter().rev() {
            let mut builder =
                checked_test_result(source.treebuilder(None), "create parent tree builder");
            checked_test_result(
                builder.insert(*segment, current_tree, 0o040000),
                "insert subtree into parent tree",
            );
            current_tree = checked_test_result(builder.write(), "write parent tree");
        }
        let tree = checked_test_result(source.find_tree(current_tree), "find root fixture tree");
        let signature = checked_test_result(
            Signature::now("Soda Test", "soda-test@example.invalid"),
            "create long-path fixture signature",
        );
        checked_test_result(
            source.commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "add file beyond windows max_path",
                &tree,
                &[],
            ),
            "commit long-path fixture tree",
        );
        checked_test_result(
            source.set_head("refs/heads/main"),
            "point source HEAD to main",
        );

        let destination = sandbox.root.join("MIPDSProto");
        let mut relative_path = PathBuf::new();
        for segment in segments {
            relative_path.push(segment);
        }
        relative_path.push(file_name);
        let target_full_path = destination.join(&relative_path);
        assert!(
            target_full_path.to_string_lossy().len() > 260,
            "fixture path must exceed Windows MAX_PATH (260 chars): {}",
            target_full_path.display()
        );

        let cloned = render_at(
            &sandbox.root,
            [
                "clone",
                checked_test_option(source_path.to_str(), "render source fixture path"),
                checked_test_option(destination.to_str(), "render clone destination path"),
            ],
        );
        assert_eq!(cloned.exit_code, SUCCESS_EXIT_CODE, "{}", cloned.stdout);
        assert!(destination.join(".sd").is_dir());

        let canonical_destination = checked_test_result(
            fs::canonicalize(&destination),
            "canonicalize cloned destination",
        );
        let checked_out_file = canonical_destination.join(&relative_path);
        assert_eq!(
            checked_test_result(
                fs::read(&checked_out_file),
                "read checked-out long-path file"
            ),
            expected_contents
        );

        let status = render_at(&destination, ["status"]);
        assert_eq!(status.exit_code, SUCCESS_EXIT_CODE, "{}", status.stdout);

        #[cfg(windows)]
        {
            let cloned_repository = checked_test_result(
                Repository::open(&destination),
                "open cloned repository to verify local core.longpaths",
            );
            let local_config = checked_test_result(
                cloned_repository
                    .config()
                    .and_then(|config| config.open_level(git2::ConfigLevel::Local)),
                "open cloned local git config",
            );
            assert!(checked_test_result(
                local_config.get_bool("core.longpaths"),
                "read persisted core.longpaths from cloned local config",
            ));
        }
    }

    #[test]
    fn cleanup_created_destination_removes_paths_beyond_windows_max_path() {
        let destination =
            std::env::temp_dir().join(format!("sd-clone-cleanup-{}", uuid::Uuid::new_v4()));
        checked_test_result(fs::create_dir_all(&destination), "create cleanup root");
        let canonical =
            checked_test_result(fs::canonicalize(&destination), "canonicalize cleanup root");
        let mut deep_dir = canonical;
        for index in 0..9 {
            deep_dir.push(format!("segment-{index}-0123456789abcdef0123456789"));
        }
        let deep_file = deep_dir.join("deep_file.txt");
        assert!(
            deep_file.to_string_lossy().len() > 260,
            "cleanup fixture path must exceed 260 chars: {}",
            deep_file.display()
        );
        checked_test_result(
            fs::create_dir_all(&deep_dir),
            "create deep cleanup directory",
        );
        checked_test_result(fs::write(&deep_file, b"cleanup"), "write deep cleanup file");

        checked_test_result(
            cleanup_created_destination(&destination, false),
            "remove created destination with long paths",
        );
        assert!(!destination.exists());
    }

    #[test]
    fn init_creates_git_and_soda_workspace_in_empty_non_git_directory() {
        let dir = TempDirectory::new("empty-init");
        let first = render_at(&dir.path, ["init"]);
        assert_eq!(first.exit_code, SUCCESS_EXIT_CODE, "{}", first.stdout);
        assert!(dir.path.join(".git").is_dir());
        assert!(dir.path.join(".sd").is_dir());

        let first_value = output_value(&first);
        let branch = checked_test_option(
            first_value["data"]["branch"].as_str(),
            "init branch must be a string",
        );
        assert!(!branch.is_empty());
        let repo_root = checked_test_option(
            first_value["data"]["repoRoot"].as_str(),
            "init repoRoot must be a string",
        );
        assert!(!repo_root.ends_with(['\\', '/']));
        assert_eq!(
            checked_test_result(
                fs::canonicalize(repo_root),
                "canonicalize reported repoRoot"
            ),
            dir.path
        );

        let repository = checked_test_result(
            Repository::open(&dir.path),
            "open newly initialized git repository",
        );
        assert!(!repository.is_bare());
        let head = checked_test_result(repository.find_reference("HEAD"), "read HEAD reference");
        assert_eq!(
            checked_test_result(head.symbolic_target(), "read HEAD symbolic target"),
            Some(format!("refs/heads/{branch}").as_str())
        );

        let exclude = checked_test_result(
            fs::read_to_string(repository.commondir().join("info").join("exclude")),
            "read git exclude file",
        );
        assert!(exclude.lines().any(|line| line.trim() == "/.sd/"));

        let local_config = checked_test_result(
            repository
                .config()
                .and_then(|config| config.open_level(git2::ConfigLevel::Local)),
            "open local git config",
        );
        let hooks_path = checked_test_result(
            local_config.get_string("core.hooksPath"),
            "read interlock core.hooksPath",
        );
        assert!(hooks_path.contains(".sd"));

        let repo_id_before = checked_test_result(
            fs::read_to_string(dir.path.join(".sd").join("repo-id")),
            "read repo-id before second init",
        );
        let second = render_at(&dir.path, ["init"]);
        assert_eq!(second.exit_code, SUCCESS_EXIT_CODE, "{}", second.stdout);
        assert_eq!(output_value(&second)["data"], first_value["data"]);
        let repo_id_after = checked_test_result(
            fs::read_to_string(dir.path.join(".sd").join("repo-id")),
            "read repo-id after second init",
        );
        assert_eq!(repo_id_before, repo_id_after);
    }

    #[test]
    fn init_in_non_git_directory_with_files_supports_status_submit_doctor_and_uninit() {
        let dir = TempDirectory::new("files-init");
        let file_path = dir.path.join("hello.txt");
        checked_test_result(fs::write(&file_path, b"hello soda\n"), "write initial file");

        let initialized = render_at(&dir.path, ["init"]);
        assert_eq!(
            initialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            initialized.stdout
        );
        assert_eq!(
            checked_test_result(fs::read(&file_path), "read preserved initial file"),
            b"hello soda\n"
        );

        let status = render_at(&dir.path, ["status"]);
        assert_eq!(status.exit_code, SUCCESS_EXIT_CODE, "{}", status.stdout);
        let status_value = output_value(&status);
        assert_eq!(status_value["ok"], true);
        assert!(
            status.stdout.contains("hello.txt"),
            "status output must include hello.txt: {}",
            status.stdout
        );

        let doctor = render_at(&dir.path, ["doctor"]);
        assert_eq!(doctor.exit_code, SUCCESS_EXIT_CODE, "{}", doctor.stdout);
        assert_eq!(output_value(&doctor)["ok"], true);

        let repository = checked_test_result(
            Repository::open(&dir.path),
            "open repository to configure local commit identity",
        );
        let mut local_config = checked_test_result(
            repository
                .config()
                .and_then(|config| config.open_level(git2::ConfigLevel::Local)),
            "open local config for test identity",
        );
        checked_test_result(
            local_config.set_str("user.name", "Soda Test"),
            "set local user.name",
        );
        checked_test_result(
            local_config.set_str("user.email", "soda-test@example.invalid"),
            "set local user.email",
        );

        let submitted = render_at(&dir.path, ["submit", "-d", "Initial commit"]);
        assert_eq!(
            submitted.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            submitted.stdout
        );
        assert_eq!(output_value(&submitted)["ok"], true);

        let repository = checked_test_result(
            Repository::open(&dir.path),
            "reopen repository after initial submit",
        );
        let head_commit = checked_test_result(
            repository.head().and_then(|head| head.peel_to_commit()),
            "read initial commit from HEAD",
        );
        assert_eq!(
            checked_test_result(head_commit.message(), "read initial commit message").trim(),
            "Initial commit"
        );

        let uninit = render_at(&dir.path, ["uninit"]);
        assert_eq!(uninit.exit_code, SUCCESS_EXIT_CODE, "{}", uninit.stdout);
        assert!(dir.path.join(".git").is_dir());
        assert_eq!(
            checked_test_result(fs::read(&file_path), "read file after uninit"),
            b"hello soda\n"
        );
    }

    #[test]
    fn init_with_explicit_new_path_creates_directory_and_initializes_repository() {
        let parent = TempDirectory::new("new-path-parent");
        let target = parent.path.join("nested").join("new-repo");
        let target_str = checked_test_option(target.to_str(), "format target path");

        let initialized = render_at(&parent.path, ["init", target_str]);
        assert_eq!(
            initialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            initialized.stdout
        );
        assert!(target.join(".git").is_dir());
        assert!(target.join(".sd").is_dir());
        let value = output_value(&initialized);
        let repo_root = checked_test_option(
            value["data"]["repoRoot"].as_str(),
            "init repoRoot must be a string",
        );
        assert_eq!(
            checked_test_result(fs::canonicalize(repo_root), "canonicalize new repoRoot"),
            checked_test_result(fs::canonicalize(&target), "canonicalize target path")
        );
    }

    #[test]
    fn init_with_explicit_path_inside_existing_repo_initializes_target_directly() {
        let parent = TestRepository::new("explicit-nested-init");
        let sub = parent.root.join("child-repo");
        checked_test_result(fs::create_dir_all(&sub), "create child directory");

        let initialized = render_at(&parent.root, ["init", "child-repo"]);
        assert_eq!(
            initialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            initialized.stdout
        );
        assert!(sub.join(".git").is_dir());
        assert!(sub.join(".sd").is_dir());
        let value = output_value(&initialized);
        let repo_root = checked_test_option(
            value["data"]["repoRoot"].as_str(),
            "init repoRoot must be a string",
        );
        assert_eq!(
            checked_test_result(fs::canonicalize(repo_root), "canonicalize child repoRoot"),
            checked_test_result(fs::canonicalize(&sub), "canonicalize child path")
        );
    }

    #[test]
    fn init_without_path_from_subdirectory_adopts_enclosing_repository() {
        let repo = TestRepository::new("subdir-adopt");
        let nested = repo.root.join("deep").join("sub");
        checked_test_result(fs::create_dir_all(&nested), "create nested subdirectory");

        let initialized = render_at(&nested, ["init"]);
        assert_eq!(
            initialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            initialized.stdout
        );
        assert!(repo.root.join(".sd").is_dir());
        let value = output_value(&initialized);
        let repo_root = checked_test_option(
            value["data"]["repoRoot"].as_str(),
            "init repoRoot must be a string",
        );
        assert_eq!(
            checked_test_result(fs::canonicalize(repo_root), "canonicalize adopted repoRoot"),
            repo.root
        );
    }

    #[test]
    fn init_rejects_file_path_and_bare_repository() {
        let dir = TempDirectory::new("invalid-init");
        let file = dir.path.join("plain-file.txt");
        checked_test_result(fs::write(&file, b"file\n"), "write plain file");
        let file_init = render_at(&dir.path, ["init", "plain-file.txt"]);
        assert_eq!(
            file_init.exit_code, INVALID_INPUT_EXIT_CODE,
            "{}",
            file_init.stdout
        );

        let bare_dir = dir.path.join("bare.git");
        checked_test_result(Repository::init_bare(&bare_dir), "create bare repository");
        let bare_cwd = render_at(&bare_dir, ["init"]);
        assert_eq!(
            bare_cwd.exit_code, INVALID_INPUT_EXIT_CODE,
            "{}",
            bare_cwd.stdout
        );
        let bare_explicit = render_at(&dir.path, ["init", "bare.git"]);
        assert_eq!(
            bare_explicit.exit_code, INVALID_INPUT_EXIT_CODE,
            "{}",
            bare_explicit.stdout
        );
    }

    #[test]
    fn resolve_initial_branch_name_falls_back_to_main_when_unset_or_invalid() {
        use crate::git_engine::resolve_initial_branch_name;
        assert_eq!(resolve_initial_branch_name(None), "main");
        assert_eq!(resolve_initial_branch_name(Some("")), "main");
        assert_eq!(resolve_initial_branch_name(Some("   ")), "main");
        assert_eq!(resolve_initial_branch_name(Some("bad..name")), "main");
        assert_eq!(resolve_initial_branch_name(Some(" trunk ")), "trunk");
    }

    #[test]
    fn clone_depth_flag_validates_positive_integer_and_rejects_long_switch() {
        let source = TestRepository::new("depth-source");
        let parent = TestRepository::new("depth-parent");
        let source_text = source.root.to_string_lossy().into_owned();
        let destination = parent.root.join("clone-dest");
        let dest_text = destination.to_string_lossy().into_owned();

        for bad_args in [
            vec!["clone", "-m"],
            vec!["clone", "-m", "0", source_text.as_str(), dest_text.as_str()],
            vec![
                "clone",
                "-m",
                "-1",
                source_text.as_str(),
                dest_text.as_str(),
            ],
            vec![
                "clone",
                "-m",
                "abc",
                source_text.as_str(),
                dest_text.as_str(),
            ],
            vec![
                "clone",
                "-m",
                "1",
                "-d",
                "2",
                source_text.as_str(),
                dest_text.as_str(),
            ],
            vec![
                "clone",
                "--depth",
                "1",
                source_text.as_str(),
                dest_text.as_str(),
            ],
        ] {
            let output = render_at(&parent.root, bad_args.clone());
            assert_eq!(
                output.exit_code, INVALID_INPUT_EXIT_CODE,
                "expected invalid input for {bad_args:?}: {}",
                output.stdout
            );
            assert_eq!(output_value(&output)["ok"], false);
            assert!(
                !destination.exists(),
                "destination must not be created for invalid args {bad_args:?}"
            );
        }

        // Valid -d syntax on a local path fails cleanly in libgit2 local transport
        // (not as an unknown flag) and removes any partial destination directory.
        let local_shallow = render_at(
            &parent.root,
            ["clone", "-m", "1", source_text.as_str(), dest_text.as_str()],
        );
        assert_eq!(
            local_shallow.exit_code, 1,
            "expected runtime refusal for local shallow clone: {}",
            local_shallow.stdout
        );
        let error_text = output_value(&local_shallow)["error"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            error_text.contains("shallow"),
            "expected local transport shallow error, got: {error_text}"
        );
        assert!(
            !destination.exists(),
            "failed shallow local clone must clean up partial destination"
        );
    }
}

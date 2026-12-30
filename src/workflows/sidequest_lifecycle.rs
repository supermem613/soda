use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::sidequest_registry::{
    mutate_global_sidequests, read_global_sidequests, try_mutate_global_sidequests, SidequestEntry,
    SidequestMutateError, SidequestRegistry, SidequestStoreError,
};

#[derive(Debug)]
pub enum SidequestLifecycleError {
    Disabled,
    InvalidInput(String),
    Missing(String),
    CheckFailed(Box<crate::sidequest_process::CheckFailed>),
    ReclaimRetained {
        message: String,
        results: Vec<Value>,
    },
    Store(SidequestStoreError),
    Git(GitRepositoryError),
    Io {
        path: PathBuf,
        detail: String,
    },
}

impl fmt::Display for SidequestLifecycleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disabled => formatter.write_str(crate::config::SIDEQUEST_DISABLED_MESSAGE),
            Self::InvalidInput(message)
            | Self::Missing(message)
            | Self::ReclaimRetained { message, .. } => formatter.write_str(message),
            Self::CheckFailed(error) => formatter.write_str(&error.message()),
            Self::Store(error) => error.fmt(formatter),
            Self::Git(error) => error.fmt(formatter),
            Self::Io { path, detail } => write!(formatter, "{detail}: {}", path.display()),
        }
    }
}

impl std::error::Error for SidequestLifecycleError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::Git(error) => Some(error),
            Self::Disabled
            | Self::InvalidInput(_)
            | Self::Missing(_)
            | Self::CheckFailed(_)
            | Self::ReclaimRetained { .. }
            | Self::Io { .. } => None,
        }
    }
}

impl From<SidequestStoreError> for SidequestLifecycleError {
    fn from(error: SidequestStoreError) -> Self {
        Self::Store(error)
    }
}

impl From<GitRepositoryError> for SidequestLifecycleError {
    fn from(error: GitRepositoryError) -> Self {
        Self::Git(error)
    }
}

pub fn run(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    run_with_context(args, repo_root, home_dir, None, None, None)
}

pub(crate) fn run_with_context(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    discovered_repository: Option<GitRepository>,
    preloaded_registry: Option<SidequestRegistry>,
    prechecked_policy_repo: Option<&Path>,
) -> Result<Value, SidequestLifecycleError> {
    let verb = args.first().ok_or_else(|| {
        SidequestLifecycleError::InvalidInput("sidequest verb is required".to_owned())
    })?;

    match verb.as_str() {
        "abandon" => abandon(args, repo_root, home_dir),
        "reclaim" => reclaim(args, repo_root, home_dir),
        "recover" => recover(args, repo_root, home_dir),
        "close" => close(args, home_dir),
        "refresh" | "finish" => fold(
            args,
            repo_root,
            home_dir,
            discovered_repository,
            preloaded_registry,
            prechecked_policy_repo,
        ),
        other => Err(SidequestLifecycleError::InvalidInput(format!(
            "unknown sidequest lifecycle verb: {other}"
        ))),
    }
}

struct EmptySidequestDirectory {
    #[cfg(windows)]
    directory: soda_windows::file_id::ReferenceLockHandle,
    #[cfg(unix)]
    parent_fd: std::os::fd::OwnedFd,
    #[cfg(unix)]
    leaf_name: std::ffi::OsString,
}

impl EmptySidequestDirectory {
    fn open(path: &Path) -> std::io::Result<Self> {
        let invalid = || {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "sidequest cleanup path must name a directory below its filesystem root",
            )
        };
        let absolute = std::path::absolute(path)?;
        let root = absolute.ancestors().last().ok_or_else(invalid)?;
        let relative = absolute.strip_prefix(root).map_err(|_| invalid())?;
        #[cfg(windows)]
        {
            let directory = soda_windows::file_id::open_reference_lock_no_follow(root, relative)?;
            if !directory.file().metadata()?.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "sidequest cleanup path is not a directory",
                ));
            }
            let identity = soda_windows::file_id::file_identity_from_file(directory.file())?;
            drop(directory);
            let directory = soda_windows::file_id::open_exclusive_if_identity_matches(
                root, relative, &identity,
            )?
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "sidequest cleanup directory changed or is still in use",
                )
            })?;
            Ok(Self { directory })
        }
        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags};

            let leaf_name = relative.file_name().ok_or_else(invalid)?.to_os_string();
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut parent_fd = rustix::fs::open(root, flags, Mode::empty())?;
            for component in relative.parent().ok_or_else(invalid)?.components() {
                let std::path::Component::Normal(name) = component else {
                    return Err(invalid());
                };
                parent_fd = rustix::fs::openat(&parent_fd, name, flags, Mode::empty())?;
            }
            let _directory = rustix::fs::openat(&parent_fd, &leaf_name, flags, Mode::empty())?;
            Ok(Self {
                parent_fd,
                leaf_name,
            })
        }
    }

    fn remove(self) -> std::io::Result<()> {
        // Keep the validated parent bound until nonrecursive removal completes.
        #[cfg(windows)]
        {
            if soda_windows::file_id::delete_open_file(self.directory.file())? {
                Ok(())
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "sidequest cleanup directory could not be removed while in use",
                ))
            }
        }
        #[cfg(unix)]
        {
            rustix::fs::unlinkat(
                &self.parent_fd,
                &self.leaf_name,
                rustix::fs::AtFlags::REMOVEDIR,
            )
            .map_err(std::io::Error::from)
        }
    }
}

pub(crate) fn remove_empty_sidequest_directory(path: &Path) -> std::io::Result<()> {
    EmptySidequestDirectory::open(path)?.remove()
}

fn abandon(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    let options = parse_abandon_args(args)?;
    if options.name.is_none() {
        let Some(owner) = options.owner else {
            return Err(no_such_sidequest(""));
        };
        return abandon_owner(&owner, repo_root, home_dir);
    }
    let name = options.name.ok_or_else(|| no_such_sidequest(""))?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    if let Some(owner) = &options.owner {
        if entry.owner.as_deref() != Some(owner.as_str()) {
            return Err(SidequestLifecycleError::InvalidInput(format!(
                "sidequest {name} owner does not match {owner}"
            )));
        }
    }

    if path_exists(Path::new(&entry.path))? {
        let repository = GitRepository::discover(&entry.repo_root)?;
        if let Err(error) = repository.worktree_remove_force(&entry.path) {
            if !error.is_missing_reference() {
                return Err(error.into());
            }
            let path = Path::new(&entry.path);
            // Native pruning can remove registration before Windows permits root removal.
            remove_empty_sidequest_directory(path).map_err(|error| {
                SidequestLifecycleError::Io {
                    path: path.to_path_buf(),
                    detail: error.to_string(),
                }
            })?;
        }
    }

    remove_entry_if_same(home_dir, &entry)?;
    Ok(json!({ "name": name, "status": "abandoned" }))
}

fn remove_entry_if_same(
    home_dir: &Path,
    expected: &SidequestEntry,
) -> Result<(), SidequestLifecycleError> {
    try_mutate_global_sidequests(home_dir, |registry| {
        match registry.sidequests.get(&expected.name) {
            Some(current) if current.same_instance(expected) => {
                registry.sidequests.remove(&expected.name);
                Ok(())
            }
            Some(_) => Err(SidequestLifecycleError::InvalidInput(format!(
                "sidequest {} was replaced concurrently; refusing to remove newer registration",
                expected.name
            ))),
            None => Ok(()),
        }
    })
    .map_err(|error| match error {
        SidequestMutateError::Store(store) => SidequestLifecycleError::Store(store),
        SidequestMutateError::Rejected(rejected) => rejected,
    })
}

enum ReclaimScope {
    Global,
    Repo { identity: String },
    Hidden,
}

fn resolve_reclaim_scope(
    repo_root: Option<&Path>,
) -> Result<ReclaimScope, SidequestLifecycleError> {
    let Some(root) = repo_root else {
        return Ok(ReclaimScope::Global);
    };
    match crate::workspace_init::try_repo_identity(root) {
        Ok(Some(identity)) => Ok(ReclaimScope::Repo {
            identity: identity.into_inner(),
        }),
        Ok(None) => Ok(ReclaimScope::Hidden),
        // Outside any Git repository, reclaim walks the global registry context.
        Err(crate::workspace_init::WorkspaceInitError::Discovery(_)) => Ok(ReclaimScope::Global),
        Err(error) => Err(SidequestLifecycleError::InvalidInput(error.to_string())),
    }
}

fn entry_in_reclaim_scope(entry: &SidequestEntry, scope: &ReclaimScope) -> bool {
    match scope {
        ReclaimScope::Global => true,
        ReclaimScope::Hidden => false,
        ReclaimScope::Repo { identity } => entry
            .repo_identity
            .as_deref()
            .is_some_and(|stored| crate::workspace_init::same_repo_identity(stored, identity)),
    }
}

fn parse_reclaim_args(args: &[String]) -> Result<Option<String>, SidequestLifecycleError> {
    let mut name = None;
    for arg in args.iter().skip(1) {
        if arg.starts_with('-') {
            return Err(SidequestLifecycleError::InvalidInput(format!(
                "unknown reclaim option {arg}"
            )));
        }
        if arg.trim().is_empty() {
            return Err(SidequestLifecycleError::InvalidInput(
                "sidequest reclaim name must not be empty".to_owned(),
            ));
        }
        if name.replace(arg.clone()).is_some() {
            return Err(SidequestLifecycleError::InvalidInput(
                "sidequest reclaim accepts at most one name".to_owned(),
            ));
        }
    }
    Ok(name)
}

fn reclaim_item(name: &str, path: &str, status: &str, reason: Option<String>) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("name".to_owned(), json!(name));
    object.insert("path".to_owned(), json!(path));
    object.insert("status".to_owned(), json!(status));
    if let Some(reason) = reason {
        object.insert("reason".to_owned(), json!(reason));
    }
    Value::Object(object)
}

enum VerifiedOrphan {
    EmptyDir,
    FinishHusk(GitRepository),
    Worktree(GitRepository),
}

pub(crate) fn is_finish_husk(entry: &SidequestEntry, path: &Path) -> bool {
    matches!(
        verify_orphan_directory(entry, path),
        Ok(VerifiedOrphan::FinishHusk(_))
    )
}

fn verify_orphan_directory(entry: &SidequestEntry, path: &Path) -> Result<VerifiedOrphan, String> {
    let read_dir = fs::read_dir(path).map_err(|error| {
        format!(
            "could not read orphan directory {}: {error}",
            path.display()
        )
    })?;
    let mut entry_names = Vec::new();
    for item in read_dir {
        let item = item.map_err(|error| {
            format!(
                "could not enumerate orphan directory {}: {error}",
                path.display()
            )
        })?;
        entry_names.push(item.file_name());
    }
    if entry_names.is_empty() {
        return Ok(VerifiedOrphan::EmptyDir);
    }

    let dot_git = path.join(".git");
    let dot_git_meta = fs::symlink_metadata(&dot_git).map_err(|_| {
        "orphan directory is not a verified sidequest worktree for this repository".to_owned()
    })?;
    if dot_git_meta.file_type().is_symlink() || !dot_git_meta.is_file() {
        return Err(
            "orphan directory is not a verified sidequest worktree for this repository".to_owned(),
        );
    }
    let dot_git_text = fs::read_to_string(&dot_git)
        .map_err(|error| format!("could not read orphan .git pointer: {error}"))?;
    let Some(raw_gitdir) = dot_git_text
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Err(
            "orphan directory is not a verified sidequest worktree for this repository".to_owned(),
        );
    };
    let resolved_gitdir = {
        let candidate = Path::new(raw_gitdir);
        if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            path.join(candidate)
        }
    };
    let repository = GitRepository::discover(&entry.repo_root).map_err(|error| {
        format!(
            "could not verify owning repository {}: {error}",
            entry.repo_root
        )
    })?;
    let worktrees_admin_dir =
        crate::interlock::normalize_path(&repository.info().common_git_dir.join("worktrees"));
    let normalized_gitdir = crate::interlock::normalize_path(&resolved_gitdir);
    if !path_is_descendant(&normalized_gitdir, &worktrees_admin_dir) {
        return Err(
            "orphan directory does not belong to the registered owning repository".to_owned(),
        );
    }
    let is_husk_only = entry_names.len() == 1 && entry_names[0] == ".git";
    if is_husk_only {
        Ok(VerifiedOrphan::FinishHusk(repository))
    } else {
        Ok(VerifiedOrphan::Worktree(repository))
    }
}

fn path_is_descendant(candidate: &Path, parent: &Path) -> bool {
    let candidate_norm = normalize_comparable_components(candidate);
    let parent_norm = normalize_comparable_components(parent);
    if candidate_norm.len() <= parent_norm.len() {
        return false;
    }
    candidate_norm
        .iter()
        .zip(parent_norm.iter())
        .all(|(left, right)| left == right)
}

fn path_is_same_or_descendant(candidate: &Path, ancestor: &Path) -> bool {
    let candidate_norm = normalize_comparable_components(candidate);
    let ancestor_norm = normalize_comparable_components(ancestor);
    if candidate_norm.len() < ancestor_norm.len() {
        return false;
    }
    candidate_norm
        .iter()
        .zip(ancestor_norm.iter())
        .all(|(left, right)| left == right)
}

fn normalize_comparable_components(path: &Path) -> Vec<String> {
    let normalized = crate::interlock::normalize_path(path);
    normalized
        .components()
        .map(|component| {
            let text = component.as_os_str().to_string_lossy();
            if cfg!(windows) {
                text.to_ascii_lowercase()
            } else {
                text.into_owned()
            }
        })
        .collect()
}

fn is_pinned_workspace(orphan_path: &Path, repo_root: Option<&Path>) -> bool {
    if let Some(root) = repo_root {
        if path_is_same_or_descendant(root, orphan_path) {
            return true;
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if path_is_same_or_descendant(&cwd, orphan_path) {
            return true;
        }
    }
    false
}

fn clear_readonly_flag(path: &Path) {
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
    }
}

fn remove_orphan_registry_entry(
    home_dir: &Path,
    expected: &SidequestEntry,
) -> Result<(), SidequestLifecycleError> {
    mutate_global_sidequests(home_dir, |registry| {
        if let Some(current) = registry
            .sidequests
            .get_mut(&expected.name)
            .filter(|current| current.same_instance(expected) && current.state == "orphaned")
        {
            if let Some(receipt) = &mut current.landing {
                receipt.mark_pruned();
                current.state = "finished".to_owned();
            } else {
                registry.sidequests.remove(&expected.name);
            }
        }
    })?;
    Ok(())
}

fn reclaim_orphan_entry(
    entry: &SidequestEntry,
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<(Value, bool), SidequestLifecycleError> {
    let path = Path::new(&entry.path);
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Ok((
                reclaim_item(
                    &entry.name,
                    &entry.path,
                    "retained",
                    Some(format!("could not inspect orphan path: {error}")),
                ),
                true,
            ));
        }
    };

    let Some(metadata) = metadata else {
        remove_orphan_registry_entry(home_dir, entry)?;
        return Ok((
            reclaim_item(&entry.name, &entry.path, "removed", None),
            false,
        ));
    };

    if metadata.file_type().is_symlink() {
        return Ok((
            reclaim_item(
                &entry.name,
                &entry.path,
                "retained",
                Some("orphan path is a symbolic link and was not deleted".to_owned()),
            ),
            true,
        ));
    }
    if !metadata.is_dir() {
        return Ok((
            reclaim_item(
                &entry.name,
                &entry.path,
                "retained",
                Some("orphan path is not a directory".to_owned()),
            ),
            true,
        ));
    }
    if is_pinned_workspace(path, repo_root) {
        return Ok((
            reclaim_item(
                &entry.name,
                &entry.path,
                "retained",
                Some("sidequest directory is pinned by the current workspace".to_owned()),
            ),
            true,
        ));
    }

    let verified = match verify_orphan_directory(entry, path) {
        Ok(verified) => verified,
        Err(reason) => {
            return Ok((
                reclaim_item(&entry.name, &entry.path, "retained", Some(reason)),
                true,
            ));
        }
    };

    let mut removal_error: Option<String> = None;
    match verified {
        VerifiedOrphan::EmptyDir => {
            clear_readonly_flag(path);
            if let Err(error) = fs::remove_dir(path) {
                removal_error = Some(format!("could not remove empty orphan directory: {error}"));
            }
        }
        VerifiedOrphan::FinishHusk(repository) => {
            if let Err(error) = repository.worktree_remove_force(path) {
                removal_error = Some(error.to_string());
            }
            if path_exists(path)? {
                // Finish husks whose Git worktree admin metadata was already pruned still contain
                // only `.git`. Remove `.git` and the empty husk directory cleanly.
                let dot_git = path.join(".git");
                clear_readonly_flag(&dot_git);
                if let Err(error) = fs::remove_file(&dot_git) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        removal_error = Some(format!("could not remove husk .git file: {error}"));
                    }
                }
                clear_readonly_flag(path);
                if let Err(error) = fs::remove_dir(path) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        removal_error =
                            Some(format!("could not remove orphan husk directory: {error}"));
                    }
                }
            }
        }
        VerifiedOrphan::Worktree(repository) => {
            if let Err(error) = repository.worktree_remove_force(path) {
                removal_error = Some(error.to_string());
            }
        }
    }

    if path_exists(path)? {
        let reason = removal_error.unwrap_or_else(|| {
            "orphan directory still exists after removal attempt and may be pinned".to_owned()
        });
        return Ok((
            reclaim_item(&entry.name, &entry.path, "retained", Some(reason)),
            true,
        ));
    }

    remove_orphan_registry_entry(home_dir, entry)?;
    Ok((
        reclaim_item(&entry.name, &entry.path, "removed", None),
        false,
    ))
}

fn reclaim(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    let target_name = parse_reclaim_args(args)?;
    let scope = resolve_reclaim_scope(repo_root)?;
    let registry = read_global_sidequests(home_dir)?;

    let mut results = Vec::new();
    let mut retained_count = 0usize;

    if let Some(name) = target_name {
        match registry.sidequests.get(&name) {
            None => {
                results.push(reclaim_item(
                    &name,
                    "",
                    "skipped",
                    Some("not a registered sidequest".to_owned()),
                ));
            }
            Some(entry) if !entry_in_reclaim_scope(entry, &scope) => {
                results.push(reclaim_item(
                    &entry.name,
                    &entry.path,
                    "skipped",
                    Some("sidequest belongs to another repository".to_owned()),
                ));
            }
            Some(entry) if entry.state != "orphaned" => {
                results.push(reclaim_item(
                    &entry.name,
                    &entry.path,
                    "skipped",
                    Some(format!(
                        "sidequest state is '{}', not 'orphaned'",
                        entry.state
                    )),
                ));
            }
            Some(entry) => {
                let (item, retained) = reclaim_orphan_entry(entry, repo_root, home_dir)?;
                if retained {
                    retained_count += 1;
                }
                results.push(item);
            }
        }
    } else {
        for entry in registry.sidequests.values() {
            if !entry_in_reclaim_scope(entry, &scope) || entry.state != "orphaned" {
                continue;
            }
            let (item, retained) = reclaim_orphan_entry(entry, repo_root, home_dir)?;
            if retained {
                retained_count += 1;
            }
            results.push(item);
        }
    }

    if retained_count > 0 {
        return Err(SidequestLifecycleError::ReclaimRetained {
            message: format!(
                "retained {retained_count} orphaned sidequest(s) that could not be safely removed"
            ),
            results,
        });
    }

    Ok(Value::Array(results))
}

fn require_sidequests_enabled(
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<(), SidequestLifecycleError> {
    let enabled = crate::config::sidequests_enabled_for_repo(repo_root, home_dir)
        .map_err(|error| SidequestLifecycleError::InvalidInput(error.to_string()))?;
    if !enabled {
        return Err(SidequestLifecycleError::Disabled);
    }
    Ok(())
}

fn recover(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    if repo_root.is_some() {
        require_sidequests_enabled(repo_root, home_dir)?;
    }
    let name = required_name(args, "recover")?;
    let target = recovery_target(args)?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    require_sidequests_enabled(Some(Path::new(&entry.repo_root)), home_dir)?;
    let repository = GitRepository::discover(&entry.repo_root)?;
    let resolved = repository
        .resolve_commitish(&target)
        .map_err(|error| {
            SidequestLifecycleError::InvalidInput(format!(
                "recovery tip {target} is not a commit in the origin repo: {error}"
            ))
        })?
        .to_string();

    mutate_global_sidequests(home_dir, |registry| {
        if let Some(current) = registry.sidequests.get_mut(&name) {
            if current.same_instance(&entry) {
                current.base_sha = resolved.clone();
            }
        }
    })?;
    Ok(json!({
        "baseSha": resolved,
        "name": name,
        "status": "recovered",
    }))
}

fn close(args: &[String], home_dir: &Path) -> Result<Value, SidequestLifecycleError> {
    let name = required_name(args, "close")?;
    let registry = read_global_sidequests(home_dir)?;
    let entry = registry
        .sidequests
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such_sidequest(&name))?;
    mutate_global_sidequests(home_dir, |registry| {
        if let Some(current) = registry.sidequests.get_mut(&name) {
            if current.same_instance(&entry) {
                current.state = "orphaned".to_owned();
            }
        }
    })?;
    Ok(json!({ "name": name, "status": "orphaned" }))
}

fn fold(
    args: &[String],
    repo_root: Option<&Path>,
    home_dir: &Path,
    discovered_repository: Option<GitRepository>,
    preloaded_registry: Option<SidequestRegistry>,
    prechecked_policy_repo: Option<&Path>,
) -> Result<Value, SidequestLifecycleError> {
    crate::sidequest_fold::run_with_context(
        args,
        repo_root,
        home_dir,
        discovered_repository,
        preloaded_registry,
        prechecked_policy_repo,
    )
    .map_err(|error| match error {
        crate::sidequest_fold::SidequestFoldError::Disabled => SidequestLifecycleError::Disabled,
        crate::sidequest_fold::SidequestFoldError::InvalidInput(message) => {
            SidequestLifecycleError::InvalidInput(message)
        }
        crate::sidequest_fold::SidequestFoldError::Missing(message) => {
            SidequestLifecycleError::Missing(message)
        }
        crate::sidequest_fold::SidequestFoldError::CheckFailed(error) => {
            SidequestLifecycleError::CheckFailed(error)
        }
        crate::sidequest_fold::SidequestFoldError::Store(error) => {
            SidequestLifecycleError::Store(error)
        }
        crate::sidequest_fold::SidequestFoldError::Git(error) => {
            SidequestLifecycleError::Git(error)
        }
        crate::sidequest_fold::SidequestFoldError::Io { path, detail } => {
            SidequestLifecycleError::Io { path, detail }
        }
        crate::sidequest_fold::SidequestFoldError::Clock(message) => {
            SidequestLifecycleError::InvalidInput(message)
        }
    })
}

struct AbandonOptions {
    name: Option<String>,
    owner: Option<String>,
}

fn parse_abandon_args(args: &[String]) -> Result<AbandonOptions, SidequestLifecycleError> {
    let mut name = None;
    let mut owner = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "-f" => index += 1,
            "-O" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| {
                    SidequestLifecycleError::InvalidInput("abandon -O needs an owner".to_owned())
                })?;
                if value.is_empty() || owner.replace(value.clone()).is_some() {
                    return Err(SidequestLifecycleError::InvalidInput(
                        "abandon -O needs one owner".to_owned(),
                    ));
                }
                index += 1;
            }
            other if other.starts_with('-') => {
                return Err(SidequestLifecycleError::InvalidInput(format!(
                    "unknown abandon option {other}"
                )));
            }
            other => {
                if name.replace(other.to_owned()).is_some() {
                    return Err(SidequestLifecycleError::InvalidInput(
                        "sidequest abandon accepts one name".to_owned(),
                    ));
                }
                index += 1;
            }
        }
    }
    Ok(AbandonOptions {
        name: name.filter(|value| !value.trim().is_empty()),
        owner,
    })
}

fn abandon_owner(
    owner: &str,
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<Value, SidequestLifecycleError> {
    let identity = match repo_root {
        Some(root) => match crate::workspace_init::try_repo_identity(root) {
            Ok(Some(identity)) => Some(identity.into_inner()),
            Ok(None) => {
                return Err(SidequestLifecycleError::InvalidInput(format!(
                    "no sidequests found for owner {owner}"
                )))
            }
            Err(error) => {
                return Err(SidequestLifecycleError::InvalidInput(format!(
                    "no sidequests found for owner {owner}: {error}"
                )))
            }
        },
        None => None,
    };
    let registry = read_global_sidequests(home_dir)?;
    let mut names = registry
        .sidequests
        .values()
        .filter(|entry| entry.owner.as_deref() == Some(owner))
        .filter(|entry| {
            identity.as_deref().is_none_or(|identity| {
                entry
                    .repo_identity
                    .as_deref()
                    .is_some_and(|entry_identity| {
                        crate::workspace_init::same_repo_identity(entry_identity, identity)
                    })
            })
        })
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    names.sort();
    if names.is_empty() {
        return Err(SidequestLifecycleError::InvalidInput(format!(
            "no sidequests found for owner {owner}"
        )));
    }
    let mut records = Vec::new();
    for name in names {
        records.push(abandon(
            &[String::from("abandon"), name],
            repo_root,
            home_dir,
        )?);
    }
    Ok(Value::Array(records))
}

fn required_name(args: &[String], verb: &str) -> Result<String, SidequestLifecycleError> {
    match args.get(1).filter(|name| !name.trim().is_empty()) {
        Some(name) => Ok(name.clone()),
        None if verb == "abandon" => Err(no_such_sidequest("")),
        None => Err(SidequestLifecycleError::InvalidInput(format!(
            "sidequest {verb} requires a name"
        ))),
    }
}

fn recovery_target(args: &[String]) -> Result<String, SidequestLifecycleError> {
    let mut index = 2;
    while index < args.len() {
        if args[index] == "-t" {
            let target = args
                .get(index + 1)
                .filter(|target| !target.trim().is_empty());
            return target.cloned().ok_or_else(|| {
                SidequestLifecycleError::InvalidInput(
                    "sidequest recover requires -t <sha>".to_owned(),
                )
            });
        }
        index += 1;
    }
    Err(SidequestLifecycleError::InvalidInput(
        "sidequest recover requires -t <sha>".to_owned(),
    ))
}

fn no_such_sidequest(name: &str) -> SidequestLifecycleError {
    SidequestLifecycleError::Missing(format!("no such sidequest {name}"))
}

fn path_exists(path: &Path) -> Result<bool, SidequestLifecycleError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(SidequestLifecycleError::Io {
            path: path.to_path_buf(),
            detail: error.to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidequest_registry::{
        mutate_global_sidequests, read_global_sidequests, SidequestEntry,
    };
    use crate::test_support::RequiredErr;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_home(label: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("soda-sq-lifecycle-{label}-{stamp}-{id}"));
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn entry(name: &str, path: &Path, state: &str) -> SidequestEntry {
        SidequestEntry {
            entry_id: Some(format!("entry-{name}")),
            integration_mode: None,
            finish_mode: None,
            landing: None,
            name: name.to_owned(),
            path: path.to_string_lossy().into_owned(),
            wt_name: name.to_owned(),
            origin_wt_name: "origin".to_owned(),
            repo_root: path.to_string_lossy().into_owned(),
            repo_identity: None,
            stream: name.to_owned(),
            origin_stream: "main".to_owned(),
            origin_ref: "refs/heads/main".to_owned(),
            base_sha: "base".to_owned(),
            owner: None,
            state: state.to_owned(),
            created_at: "2026-09-27T00:00:00Z".to_owned(),
            merged_commit: None,
            setup: None,
            cow: None,
            metadata: Some(BTreeMap::new()),
        }
    }

    fn seed(home: &Path, entries: Vec<SidequestEntry>) -> Result<(), SidequestStoreError> {
        mutate_global_sidequests(home, |registry| {
            for entry in entries {
                registry.sidequests.insert(entry.name.clone(), entry);
            }
        })
        .map(|_| ())
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    fn directory_link(target: &Path, link: &Path) -> std::io::Result<()> {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link)?;
        #[cfg(windows)]
        {
            let created = std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()?;
            if !created.status.success() {
                return Err(std::io::Error::other(format!(
                    "could not create directory junction: {created:?}"
                )));
            }
        }
        Ok(())
    }

    fn remove_directory_link(link: &Path) -> std::io::Result<()> {
        #[cfg(unix)]
        fs::remove_file(link)?;
        #[cfg(windows)]
        fs::remove_dir(link)?;
        Ok(())
    }

    #[test]
    fn empty_sidequest_cleanup_does_not_follow_a_replaced_parent(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("abandon-parent-swap")?;
        let parent = home.join("parent");
        let worktree = parent.join("worktree");
        let outside = home.join("outside");
        let outside_worktree = outside.join("worktree");
        fs::create_dir_all(&worktree)?;
        fs::create_dir_all(&outside_worktree)?;
        let directory = EmptySidequestDirectory::open(&worktree)?;
        let moved = home.join("moved");
        let replaced = match fs::rename(&parent, &moved) {
            Ok(()) => {
                directory_link(&outside, &parent)?;
                true
            }
            Err(error) if cfg!(windows) && error.raw_os_error() == Some(32) => false,
            Err(error) => return Err(error.into()),
        };

        directory.remove()?;

        assert!(
            outside_worktree.is_dir(),
            "cleanup must preserve the redirected target"
        );
        assert!(!if replaced {
            moved.join("worktree")
        } else {
            worktree
        }
        .exists());
        if replaced {
            remove_directory_link(&parent)?;
        }
        fs::remove_dir_all(&home)?;
        Ok(())
    }

    #[test]
    fn empty_sidequest_cleanup_preserves_a_substituted_leaf(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("abandon-leaf-swap")?;
        let worktree = home.join("worktree");
        let outside = home.join("outside");
        fs::create_dir(&worktree)?;
        fs::create_dir(&outside)?;
        let directory = EmptySidequestDirectory::open(&worktree)?;
        let moved = home.join("moved");
        let replaced = match fs::rename(&worktree, &moved) {
            Ok(()) => {
                directory_link(&outside, &worktree)?;
                true
            }
            Err(error) if cfg!(windows) && error.raw_os_error() == Some(32) => false,
            Err(error) => return Err(error.into()),
        };

        let removed = directory.remove();

        if replaced {
            removed.required_err("preserve a substituted sidequest leaf");
            assert!(fs::symlink_metadata(&worktree)?.file_type().is_symlink());
            remove_directory_link(&worktree)?;
        } else {
            removed?;
        }
        assert!(outside.is_dir());
        fs::remove_dir_all(&home)?;
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn empty_sidequest_cleanup_pins_leaf_against_metadata_writers(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let home = temp_home("abandon-leaf-writer")?;
        let worktree = home.join("worktree");
        fs::create_dir(&worktree)?;
        let directory = EmptySidequestDirectory::open(&worktree)?;
        let writer = fs::OpenOptions::new()
            .write(true)
            .share_mode(7)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&worktree);

        let error = writer.required_err("deny concurrent reparse-point writers during cleanup");
        assert_eq!(error.raw_os_error(), Some(32));
        directory.remove()?;
        fs::remove_dir_all(&home)?;
        Ok(())
    }

    #[test]
    fn abandon_removes_entry_when_worktree_is_missing() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("abandon")?;
        let missing_path = home.join("missing-worktree");
        seed(&home, vec![entry("alpha", &missing_path, "active")])?;

        let result = run(&args(&["abandon", "alpha"]), None, &home)?;

        assert_eq!(result["status"], "abandoned");
        assert!(read_global_sidequests(&home)?.sidequests.is_empty());
        Ok(())
    }

    #[test]
    fn abandon_resumes_when_only_an_empty_unregistered_directory_remains(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("abandon-empty-root")?;
        let repo_root = home.join("repo");
        git2::Repository::init(&repo_root)?;
        let worktree = home.join("worktree");
        fs::create_dir(&worktree)?;
        let mut sidequest = entry("alpha", &worktree, "active");
        sidequest.repo_root = repo_root.to_string_lossy().into_owned();
        seed(&home, vec![sidequest])?;

        let result = run(&args(&["abandon", "alpha"]), Some(&repo_root), &home)?;

        assert_eq!(result, json!({ "name": "alpha", "status": "abandoned" }));
        assert!(!worktree.exists());
        assert!(read_global_sidequests(&home)?.sidequests.is_empty());
        fs::remove_dir_all(&home)?;
        Ok(())
    }

    #[test]
    fn abandon_preserves_unregistered_directories_with_remaining_work(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("abandon-nonempty-root")?;
        let repo_root = home.join("repo");
        git2::Repository::init(&repo_root)?;
        let worktree = home.join("worktree");
        fs::create_dir(&worktree)?;
        fs::write(worktree.join("pending.txt"), "preserve pending work")?;
        let mut sidequest = entry("alpha", &worktree, "active");
        sidequest.repo_root = repo_root.to_string_lossy().into_owned();
        seed(&home, vec![sidequest])?;
        let before = read_global_sidequests(&home)?.sidequests["alpha"].clone();

        run(&args(&["abandon", "alpha", "-f"]), Some(&repo_root), &home)
            .required_err("retain an unregistered directory with pending work");

        assert_eq!(
            fs::read_to_string(worktree.join("pending.txt"))?,
            "preserve pending work"
        );
        assert_eq!(read_global_sidequests(&home)?.sidequests["alpha"], before);
        fs::remove_dir_all(&home)?;
        Ok(())
    }

    #[test]
    fn abandon_preserves_redirected_unregistered_directories(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("abandon-redirected-root")?;
        let repo_root = home.join("repo");
        git2::Repository::init(&repo_root)?;
        let outside = home.join("outside");
        fs::create_dir(&outside)?;
        let link = home.join("linked");
        directory_link(&outside, &link)?;

        for path in [link.clone(), link.join("worktree")] {
            if path != link {
                fs::create_dir(&path)?;
            }
            let mut sidequest = entry("alpha", &path, "active");
            sidequest.repo_root = repo_root.to_string_lossy().into_owned();
            seed(&home, vec![sidequest])?;
            let before = read_global_sidequests(&home)?.sidequests["alpha"].clone();

            run(&args(&["abandon", "alpha", "-f"]), Some(&repo_root), &home)
                .required_err("retain a redirected unregistered sidequest path");

            assert!(path.is_dir());
            assert_eq!(read_global_sidequests(&home)?.sidequests["alpha"], before);
        }
        remove_directory_link(&link)?;
        fs::remove_dir_all(&home)?;
        Ok(())
    }

    #[test]
    fn reclaim_removes_missing_orphans_but_keeps_active_entries(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("reclaim")?;
        let orphan_path = home.join("missing-orphan");
        seed(
            &home,
            vec![
                entry("orphan", &orphan_path, "orphaned"),
                entry("active", &home.join("missing-active"), "active"),
            ],
        )?;

        let result = run(&args(&["reclaim"]), None, &home)?;

        assert_eq!(
            result,
            json!([{
                "name": "orphan",
                "path": orphan_path.to_string_lossy(),
                "status": "removed",
            }])
        );
        let registry = read_global_sidequests(&home)?;
        assert!(registry.sidequests.contains_key("active"));
        assert!(!registry.sidequests.contains_key("orphan"));
        Ok(())
    }

    #[test]
    fn abandon_cas_refuses_to_remove_concurrently_replaced_entry(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("abandon-cas")?;
        let mut stale = entry("alpha", &home.join("old-path"), "active");
        stale.entry_id = Some("entry-old".to_owned());
        let mut replacement = entry("alpha", &home.join("new-path"), "active");
        replacement.entry_id = Some("entry-new".to_owned());
        seed(&home, vec![replacement.clone()])?;

        let error = match remove_entry_if_same(&home, &stale) {
            Ok(()) => {
                return Err(std::io::Error::other(
                    "stale abandon unexpectedly deleted replacement entry",
                )
                .into())
            }
            Err(error) => error,
        };

        assert!(error.to_string().contains("replaced concurrently"));
        let stored = read_global_sidequests(&home)?;
        assert_eq!(
            stored
                .sidequests
                .get("alpha")
                .and_then(|e| e.entry_id.as_deref()),
            Some("entry-new")
        );
        Ok(())
    }

    #[test]
    fn close_marks_entry_orphaned_without_deleting_worktree(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("close")?;
        let worktree = home.join("worktree");
        fs::create_dir_all(&worktree)?;
        seed(&home, vec![entry("alpha", &worktree, "active")])?;

        let result = run(&args(&["close", "alpha"]), None, &home)?;

        assert_eq!(result["status"], "orphaned");
        assert!(worktree.exists());
        assert_eq!(
            read_global_sidequests(&home)?.sidequests["alpha"].state,
            "orphaned"
        );
        Ok(())
    }

    #[test]
    fn named_abandon_refuses_an_owner_mismatch() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("owner-mismatch")?;
        let mut owned = entry("alpha", &home.join("missing"), "active");
        owned.owner = Some("alice".to_owned());
        seed(&home, vec![owned])?;

        let error = match run(&args(&["abandon", "alpha", "-O", "bob"]), None, &home) {
            Ok(_) => {
                return Err(std::io::Error::other("owner mismatch unexpectedly succeeded").into())
            }
            Err(error) => error,
        };

        assert!(error.to_string().contains("owner does not match"));
        assert!(read_global_sidequests(&home)?
            .sidequests
            .contains_key("alpha"));
        Ok(())
    }

    #[test]
    fn abandon_owner_removes_only_matching_entries() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("owner-batch")?;
        let mut alice = entry("alpha", &home.join("missing-alpha"), "active");
        alice.owner = Some("alice".to_owned());
        let mut bob = entry("beta", &home.join("missing-beta"), "active");
        bob.owner = Some("bob".to_owned());
        seed(&home, vec![alice, bob])?;

        let result = run(&args(&["abandon", "-O", "alice"]), None, &home)?;

        let records = result
            .as_array()
            .ok_or_else(|| std::io::Error::other("batch abandon result was not an array"))?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["name"], "alpha");
        let registry = read_global_sidequests(&home)?;
        assert!(!registry.sidequests.contains_key("alpha"));
        assert!(registry.sidequests.contains_key("beta"));
        Ok(())
    }

    #[test]
    fn finish_reports_a_missing_sidequest() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("finish")?;

        let error = match run(&args(&["finish", "alpha"]), None, &home) {
            Ok(_) => {
                return Err(std::io::Error::other(
                    "finish unexpectedly succeeded for a missing sidequest",
                )
                .into())
            }
            Err(error) => error,
        };

        assert!(error.to_string().contains("no such sidequest"));
        Ok(())
    }
}

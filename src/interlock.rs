use std::fmt;
use std::fs;
use std::io;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::interlock_meta::{
    parse_interlock_provenance_for_doctor, read_interlock_provenance,
    read_interlock_provenance_for_doctor, write_interlock_meta, InterlockMetadata,
    InterlockProvenance, LegacyInterlockMetadata,
};
use crate::sidecar::SidecarError;
use crate::workspace_paths::WorkspacePaths;

const REQUIRED_HOOKS: [(&str, &str, &str); 3] = [
    ("pre-commit", "commit", "sd submit"),
    ("reference-transaction", "commit", "sd submit"),
    ("pre-push", "push", "sd push"),
];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GitInterlockStatus {
    Healthy,
    MissingCoreHooksPath,
    MissingStaleManagedHooks,
    UserOwnedHooksPath,
    DeveloperDisabled,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GitInterlockHookInspection {
    pub name: String,
    pub path: PathBuf,
    pub exists: bool,
    pub matches: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GitInterlockInspection {
    #[serde(rename = "repoRoot")]
    pub repo_root: PathBuf,
    #[serde(rename = "workspaceDir")]
    pub workspace_dir: PathBuf,
    #[serde(rename = "hooksDir")]
    pub hooks_dir: PathBuf,
    #[serde(rename = "configuredHooksPath")]
    pub configured_hooks_path: Option<PathBuf>,
    #[serde(rename = "isManaged")]
    pub is_managed: bool,
    pub installed: bool,
    pub healthy: bool,
    pub status: GitInterlockStatus,
    #[serde(rename = "developerDisabled")]
    pub developer_disabled: bool,
    #[serde(rename = "developerDisabledReason")]
    pub developer_disabled_reason: Option<String>,
    #[serde(rename = "missingHooks")]
    pub missing_hooks: Vec<String>,
    #[serde(rename = "staleHooks")]
    pub stale_hooks: Vec<String>,
    pub hooks: Vec<GitInterlockHookInspection>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct GitInterlockDeveloperInspection {
    #[serde(rename = "repoRoot")]
    pub repo_root: PathBuf,
    #[serde(rename = "hooksDir")]
    pub hooks_dir: PathBuf,
    pub disabled: bool,
    pub reason: Option<String>,
    #[serde(rename = "markerPath")]
    pub marker_path: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitInterlockUninstall {
    pub retained_configured_hooks_path: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitInterlockRebind {
    pub repo_root: PathBuf,
    pub previous_repository_root: PathBuf,
    pub metadata_path: PathBuf,
    pub backup: PathBuf,
    pub generation: u64,
}

#[derive(Debug)]
pub enum GitInterlockError {
    Git(GitRepositoryError),
    Sidecar(SidecarError),
    Io { path: PathBuf, source: io::Error },
    Invalid(String),
}

impl fmt::Display for GitInterlockError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Git(error) => write!(formatter, "{error}"),
            Self::Sidecar(error) => write!(formatter, "{error}"),
            Self::Io { path, source } => {
                write!(
                    formatter,
                    "could not update git interlock path {}: {source}",
                    path.display()
                )
            }
            Self::Invalid(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for GitInterlockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Git(error) => Some(error),
            Self::Sidecar(error) => Some(error),
            Self::Io { source, .. } => Some(source),
            Self::Invalid(_) => None,
        }
    }
}

impl From<GitRepositoryError> for GitInterlockError {
    fn from(error: GitRepositoryError) -> Self {
        Self::Git(error)
    }
}

impl From<SidecarError> for GitInterlockError {
    fn from(error: SidecarError) -> Self {
        Self::Sidecar(error)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct DeveloperDisabledState {
    disabled: bool,
    reason: Option<String>,
}

pub fn hook_body(blocked_verb: &str, guidance: &str) -> String {
    [
        "#!/bin/sh",
        "",
        "hook_dir=$(CDPATH= cd -- \"$(dirname \"$0\")\" && pwd)",
        "hook_path=$0",
        "prior_dir_file=\"$hook_dir/prior.path\"",
        "prior_hook_path=",
        "if [ -f \"$prior_dir_file\" ]; then",
        "  IFS= read -r prior_dir < \"$prior_dir_file\" || true",
        "  prior_hook_path=\"$prior_dir/$(basename \"$hook_path\")\"",
        "fi",
        "guard_path=\"$hook_dir/.dispatching-$(basename \"$hook_path\")\"",
        "",
        "if [ -f \"$guard_path\" ]; then",
        "  echo 'soda: managed hook recursion detected' >&2",
        "  exit 1",
        "fi",
        "",
        "if [ \"${SODA_GIT_INTERLOCK_ALLOW-}\" = \"1\" ] || [ \"$(git config --bool --get soda.gitInterlock.allow 2>/dev/null)\" = \"true\" ]; then",
        "  if [ -n \"$prior_hook_path\" ] && [ -f \"$prior_hook_path\" ]; then",
        "    : > \"$guard_path\"",
        "    \"$prior_hook_path\" \"$@\"",
        "    status=$?",
        "    rm -f \"$guard_path\"",
        "    exit \"$status\"",
        "  fi",
        "  exit 0",
        "fi",
        "",
        "if [ -f \"$hook_dir/.developer-disabled\" ]; then",
        "  exit 0",
        "fi",
        "",
        &format!("echo 'soda: raw git {blocked_verb} blocked in this sd-powered repo' >&2"),
        &format!("echo 'Use \"{guidance}\" instead.' >&2"),
        "exit 1",
        "",
    ]
    .join("\n")
}

pub fn inspect_git_interlock<P: AsRef<Path>>(
    repository_root: P,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let (repository, root) = open_repository(repository_root.as_ref())?;
    inspect_repository(&repository, &root)
}

pub fn inspect_developer_git_interlock<P: AsRef<Path>>(
    repository_root: P,
) -> Result<GitInterlockDeveloperInspection, GitInterlockError> {
    let (_, root) = open_repository(repository_root.as_ref())?;
    inspect_developer_git_interlock_at(&root)
}

pub fn disable_developer_git_interlock<P: AsRef<Path>>(
    repository_root: P,
    reason: &str,
) -> Result<GitInterlockDeveloperInspection, GitInterlockError> {
    let (_, root) = open_repository(repository_root.as_ref())?;
    with_hook_leases(&root, || {
        disable_developer_git_interlock_unlocked(&root, reason)
    })
}

fn disable_developer_git_interlock_unlocked(
    root: &Path,
    reason: &str,
) -> Result<GitInterlockDeveloperInspection, GitInterlockError> {
    let workspace = WorkspacePaths::from_repo_root(root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    reject_legacy_disabled_marker(&hooks_dir)?;
    install_git_interlock_unlocked(root)?;
    fs::create_dir_all(&hooks_dir).map_err(|source| io_error(&hooks_dir, source))?;
    let marker_path = hooks_dir.join(".developer-disabled");
    let marker_reason = if reason.trim().is_empty() {
        "developer bypass"
    } else {
        reason.trim()
    };
    fs::write(&marker_path, marker_reason).map_err(|source| io_error(&marker_path, source))?;
    inspect_developer_git_interlock_at(root)
}

pub fn enable_developer_git_interlock<P: AsRef<Path>>(
    repository_root: P,
) -> Result<GitInterlockDeveloperInspection, GitInterlockError> {
    let (_, root) = open_repository(repository_root.as_ref())?;
    with_hook_leases(&root, || enable_developer_git_interlock_unlocked(&root))
}

fn enable_developer_git_interlock_unlocked(
    root: &Path,
) -> Result<GitInterlockDeveloperInspection, GitInterlockError> {
    let workspace = WorkspacePaths::from_repo_root(root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    reject_legacy_disabled_marker(&hooks_dir)?;
    remove_developer_marker(&hooks_dir.join(".developer-disabled"))?;
    install_git_interlock_unlocked(root)?;
    inspect_developer_git_interlock_at(root)
}

pub fn install_git_interlock<P: AsRef<Path>>(
    repository_root: P,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let (_, root) = open_repository(repository_root.as_ref())?;
    preflight_managed_installation_provenance(&WorkspacePaths::from_repo_root(&root))?;
    with_hook_leases(&root, || install_git_interlock_unlocked(&root))
}

#[cfg(test)]
pub(crate) fn ensure_git_interlock(
    repository_root: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    ensure_git_interlock_with_repository(&repository, &root)
}

pub(crate) fn ensure_git_interlock_with_repository(
    repository: &GitRepository,
    repository_root: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let root = absolute_path(repository_root)?;
    let inspection = inspect_repository(repository, &root)?;
    if inspection.healthy || inspection.developer_disabled {
        return Ok(inspection);
    }
    with_hook_leases(&root, || {
        let inspection = inspect_repository(repository, &root)?;
        if inspection.healthy || inspection.developer_disabled {
            return Ok(inspection);
        }
        install_git_interlock_unlocked_with_repository(repository, &root)
    })
}

pub(crate) struct LegacyInterlockInspection {
    pub(crate) legacy_disabled_marker: bool,
    pub(crate) legacy_provenance: bool,
    pub(crate) legacy_hooks_dir: Option<PathBuf>,
}

impl LegacyInterlockInspection {
    pub(crate) fn has_legacy(&self) -> bool {
        self.legacy_disabled_marker || self.legacy_provenance || self.legacy_hooks_dir.is_some()
    }
}

pub(crate) fn inspect_legacy_interlock_for_doctor(
    repository_root: &Path,
) -> Result<LegacyInterlockInspection, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    let workspace = WorkspacePaths::from_repo_root(&root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    let legacy_disabled_marker = match fs::symlink_metadata(hooks_dir.join(".disabled")) {
        Ok(metadata) if metadata.file_type().is_file() => true,
        Ok(_) => {
            return Err(GitInterlockError::Invalid(format!(
                "Git interlock path must be a non-redirected file: {}",
                hooks_dir.join(".disabled").display()
            )))
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => false,
        Err(source) => return Err(io_error(&hooks_dir.join(".disabled"), source)),
    };
    let metadata_path = workspace.git_interlock_meta_path();
    let legacy_provenance = match read_interlock_provenance_for_doctor(&metadata_path) {
        Ok(InterlockProvenance::Legacy(legacy)) => {
            let managed = workspace.git_interlock_hooks_dir();
            valid_legacy_metadata(&legacy, &root, &managed)
        }
        Ok(InterlockProvenance::Native(_)) => false,
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => false,
        Err(_) => false,
    };
    let legacy_hooks_dir = legacy_hooks_dir_with_repository(&repository, &root)?;
    Ok(LegacyInterlockInspection {
        legacy_disabled_marker,
        legacy_provenance,
        legacy_hooks_dir,
    })
}

pub(crate) fn migrate_legacy_interlock_for_doctor(
    repository_root: &Path,
) -> Result<Vec<String>, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    with_hook_leases(&root, || {
        let workspace = WorkspacePaths::from_repo_root(&root);
        let hooks_dir = workspace.git_interlock_hooks_dir();
        let mut actions = Vec::new();

        let legacy_marker = hooks_dir.join(".disabled");
        match fs::symlink_metadata(&legacy_marker) {
            Ok(metadata) if metadata.file_type().is_file() => {
                let target_marker = hooks_dir.join(".developer-disabled");
                if !target_marker.exists() {
                    let raw = fs::read_to_string(&legacy_marker)
                        .map_err(|source| io_error(&legacy_marker, source))?;
                    let reason = if raw.trim().is_empty() {
                        "developer bypass"
                    } else {
                        raw.trim()
                    };
                    fs::write(&target_marker, reason)
                        .map_err(|source| io_error(&target_marker, source))?;
                }
                fs::remove_file(&legacy_marker)
                    .map_err(|source| io_error(&legacy_marker, source))?;
                actions.push("migrated legacy .disabled marker to .developer-disabled".to_owned());
            }
            Ok(_) => {
                return Err(GitInterlockError::Invalid(format!(
                    "Git interlock path must be a non-redirected file: {}",
                    legacy_marker.display()
                )));
            }
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&legacy_marker, source)),
        }

        let metadata_path = workspace.git_interlock_meta_path();
        if let Ok(InterlockProvenance::Legacy(legacy)) =
            read_interlock_provenance_for_doctor(&metadata_path)
        {
            let managed = absolute_path(&hooks_dir)?;
            if valid_legacy_metadata(&legacy, &root, &managed) {
                let current_config = slash_path(&managed);
                let native = InterlockMetadata {
                    version: 1,
                    restoration_token: restoration_token(
                        &legacy.prior_hooks_path,
                        &managed,
                        &legacy.scope,
                        legacy.generation,
                        &legacy.captured_at,
                        &current_config,
                    ),
                    prior_hooks_path: legacy.prior_hooks_path,
                    resolved_managed_path: managed,
                    repository_root: root.clone(),
                    scope: legacy.scope,
                    generation: legacy.generation,
                    captured_at: legacy.captured_at,
                    current_config,
                };
                write_interlock_meta(&metadata_path, &native)?;
                if hooks_dir.is_dir() {
                    for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
                        write_managed_hook(&hooks_dir, name, &hook_body(blocked_verb, guidance))?;
                    }
                }
                actions.push("migrated legacy git-hooks-meta.json to native provenance".to_owned());
            }
        }

        if let Some(owner_hooks_dir) = legacy_hooks_dir_with_repository(&repository, &root)? {
            let owner_root = owner_hooks_dir
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| {
                    GitInterlockError::Invalid("invalid legacy managed hook path".to_owned())
                })?
                .to_path_buf();
            let owner_workspace = WorkspacePaths::from_repo_root(&owner_root);
            let owner_managed = absolute_path(&owner_hooks_dir)?;
            let current_config = slash_path(&owner_managed);
            let captured_at = captured_at()?;
            let scope = "install-adopt-prior-hooks";
            let generation = 1;
            let native = InterlockMetadata {
                version: 1,
                restoration_token: restoration_token(
                    "",
                    &owner_managed,
                    scope,
                    generation,
                    &captured_at,
                    &current_config,
                ),
                prior_hooks_path: String::new(),
                resolved_managed_path: owner_managed.clone(),
                repository_root: owner_root.clone(),
                scope: scope.to_owned(),
                generation,
                captured_at,
                current_config,
            };
            write_interlock_meta(&owner_workspace.git_interlock_meta_path(), &native)?;
            for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
                write_managed_hook(&owner_hooks_dir, name, &hook_body(blocked_verb, guidance))?;
            }
            if !paths_equal(&owner_root, &root) {
                let local_managed = absolute_path(&hooks_dir)?;
                let local_config = slash_path(&local_managed);
                let local_captured_at = self::captured_at()?;
                let local_native = InterlockMetadata {
                    version: 1,
                    restoration_token: restoration_token(
                        "",
                        &local_managed,
                        scope,
                        generation,
                        &local_captured_at,
                        &local_config,
                    ),
                    prior_hooks_path: String::new(),
                    resolved_managed_path: local_managed,
                    repository_root: root.clone(),
                    scope: scope.to_owned(),
                    generation,
                    captured_at: local_captured_at,
                    current_config: local_config,
                };
                write_interlock_meta(&metadata_path, &local_native)?;
            }
            actions.push(
                "migrated provenance-less legacy git-hooks directory to native provenance"
                    .to_owned(),
            );
        }

        Ok(actions)
    })
}

pub(crate) fn legacy_hooks_dir_for_doctor(
    repository_root: &Path,
) -> Result<Option<PathBuf>, GitInterlockError> {
    let (repository, current_root) = open_repository(repository_root)?;
    legacy_hooks_dir_with_repository(&repository, &current_root)
}

fn legacy_hooks_dir_with_repository(
    repository: &GitRepository,
    current_root: &Path,
) -> Result<Option<PathBuf>, GitInterlockError> {
    if !non_redirected_directory(current_root, false)? {
        return Ok(None);
    }
    let current_workspace = WorkspacePaths::from_repo_root(current_root);
    if !non_redirected_directory(current_workspace.root(), true)? {
        return Ok(None);
    }
    if !provenance_record_missing(&current_workspace.git_interlock_meta_path())? {
        return Ok(None);
    }

    let Some(configured) = repository
        .local_config_value("core.hooksPath")?
        .filter(|value| !value.trim().is_empty())
    else {
        return Ok(None);
    };
    let configured_path = normalize_configured_path(current_root, &configured);
    let worktrees = repository.list_worktrees()?;
    if !worktrees
        .iter()
        .any(|worktree| paths_equal(&normalize_path(&worktree.path), current_root))
    {
        return Ok(None);
    }
    let owners = worktrees
        .iter()
        .filter(|worktree| {
            paths_equal(
                &configured_path,
                &normalize_path(
                    &WorkspacePaths::from_repo_root(&worktree.path).git_interlock_hooks_dir(),
                ),
            )
        })
        .collect::<Vec<_>>();
    let [owner] = owners.as_slice() else {
        return Ok(None);
    };
    let owner_root = normalize_path(&owner.path);
    let owner_repository = GitRepository::discover(&owner_root)?;
    let owner_repository_root = owner_repository
        .info()
        .worktree
        .as_deref()
        .map(normalize_path)
        .ok_or_else(|| GitInterlockError::Invalid("repository has no worktree".to_owned()))?;
    if !paths_equal(&owner_repository_root, &owner_root)
        || !paths_equal(
            &normalize_path(&repository.info().common_git_dir),
            &normalize_path(&owner_repository.info().common_git_dir),
        )
    {
        return Ok(None);
    }

    let owner_workspace = WorkspacePaths::from_repo_root(&owner_root);
    if !non_redirected_directory(&owner_root, false)? {
        return Ok(None);
    }
    if !non_redirected_directory(owner_workspace.root(), true)? {
        return Ok(None);
    }
    if !provenance_record_missing(&owner_workspace.git_interlock_meta_path())? {
        return Ok(None);
    }
    let owner_hooks_dir = owner_workspace.git_interlock_hooks_dir();
    if !legacy_hook_directory_healthy(&owner_hooks_dir, true)?.unwrap_or(false) {
        return Ok(None);
    }

    if !paths_equal(&owner_root, current_root) {
        let current_hooks_dir = current_workspace.git_interlock_hooks_dir();
        if !legacy_hook_directory_healthy(&current_hooks_dir, false)?.unwrap_or(true) {
            return Ok(None);
        }
    }
    Ok(Some(owner_hooks_dir))
}

fn install_git_interlock_unlocked(
    repository_root: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    install_git_interlock_unlocked_with_repository(&repository, &root)
}

fn install_git_interlock_unlocked_with_repository(
    repository: &GitRepository,
    root: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let workspace = WorkspacePaths::from_repo_root(root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    preflight_managed_installation_provenance(&workspace)?;
    let configured_hooks_path = repository.local_config_value("core.hooksPath")?;
    if !workspace.git_interlock_meta_path().exists() {
        if let Some(configured) = configured_hooks_path.as_deref() {
            resolve_adopted_prior_hooks_path(root, configured)?;
        }
    }
    fs::create_dir_all(&hooks_dir).map_err(|source| io_error(&hooks_dir, source))?;

    for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
        write_managed_hook(&hooks_dir, name, &hook_body(blocked_verb, guidance))?;
    }

    let managed_path = absolute_path(&hooks_dir)?;
    let managed_config_value = slash_path(&managed_path);
    let is_managed = configured_hooks_path
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .is_some_and(|value| paths_equal(&normalize_configured_path(root, value), &managed_path));

    if !is_managed {
        capture_prior_hooks_path(
            &workspace,
            root,
            configured_hooks_path
                .as_deref()
                .filter(|value| !value.trim().is_empty()),
            &managed_path,
            &managed_config_value,
        )?;
    }

    if configured_hooks_path
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
        || !is_managed
    {
        repository.set_local_config_value("core.hooksPath", &managed_config_value)?;
    }

    inspect_repository(repository, root)
}

fn preflight_managed_installation_provenance(
    workspace: &WorkspacePaths,
) -> Result<(), GitInterlockError> {
    let hooks_dir = workspace.git_interlock_hooks_dir();
    let mut existing_installation = false;
    for (name, _, _) in REQUIRED_HOOKS {
        let path = hooks_dir.join(name);
        match fs::read_to_string(&path) {
            Ok(body) if body == hook_body_for(name) => existing_installation = true,
            Ok(_) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&path, source)),
        }
    }

    let prior_pointer = hooks_dir.join("prior.path");
    match fs::symlink_metadata(&prior_pointer) {
        Ok(_) => existing_installation = true,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(&prior_pointer, source)),
    }

    let metadata_path = workspace.git_interlock_meta_path();
    let has_provenance = match read_interlock_provenance(&metadata_path) {
        Ok(_) => true,
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    if existing_installation && !has_provenance {
        return Err(GitInterlockError::Invalid(format!(
            "missing Git interlock provenance; restore the original provenance before repairing managed hooks ({})",
            metadata_path.display()
        )));
    }
    Ok(())
}

pub fn rebind_git_interlock(
    repository_root: &Path,
    backup: &Path,
) -> Result<GitInterlockRebind, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    require_rebind_protection(&repository, &root)?;
    with_hook_leases(&root, || {
        rebind_git_interlock_unlocked(&repository, &root, backup)
    })
}

pub(crate) fn relocate_git_interlock(root: &Path) -> Result<bool, GitInterlockError> {
    let (_, root) = open_repository(root)?;
    let workspace = WorkspacePaths::from_repo_root(&root);
    let metadata_path = workspace.git_interlock_meta_path();
    require_regular_hook_path(&metadata_path, false)?;
    let original = match fs::read_to_string(&metadata_path) {
        Ok(contents) => contents,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(io_error(&metadata_path, source)),
    };
    let provenance = parse_interlock_provenance_for_doctor(&metadata_path, &original)?;
    let managed = workspace.git_interlock_hooks_dir();
    if valid_provenance_for_doctor(&provenance, &root, &managed) {
        return Ok(false);
    }
    let previous_root = captured_repository_root_for_doctor(&provenance)?;
    let previous_managed = WorkspacePaths::from_repo_root(&previous_root).git_interlock_hooks_dir();
    // Relocation must authenticate the old binding before issuing a new one.
    if paths_equal(&previous_root, &root)
        || !valid_provenance_for_doctor(&provenance, &previous_root, &previous_managed)
    {
        return Ok(false);
    }

    with_hook_leases(&root, || {
        if fs::read_to_string(&metadata_path).map_err(|source| io_error(&metadata_path, source))?
            != original
        {
            return Err(GitInterlockError::Invalid(
                "hook provenance changed during relocation; run sd doctor fix again".to_owned(),
            ));
        }
        match fs::symlink_metadata(&previous_root) {
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&previous_root, source)),
            Ok(_) => {
                return Err(GitInterlockError::Invalid(
                    "captured repository still exists; use sd hooks rebind for a copied checkout"
                        .to_owned(),
                ));
            }
        }
        require_regular_hook_path(workspace.root(), true)?;
        require_regular_hook_path(&managed, true)?;
        if developer_disabled_state(&managed)?.disabled {
            return Err(GitInterlockError::Invalid(
                "developer-disabled hooks cannot be relocated; enable them explicitly first"
                    .to_owned(),
            ));
        }
        for (name, _, _) in REQUIRED_HOOKS {
            let path = managed.join(name);
            require_regular_hook_path(&path, false)?;
            if fs::read_to_string(&path).map_err(|source| io_error(&path, source))?
                != hook_body_for(name)
            {
                return Err(GitInterlockError::Invalid(format!(
                    "managed guard is not intact for relocation: {}",
                    path.display()
                )));
            }
        }
        let pointer_path = managed.join("prior.path");
        require_regular_hook_path(&pointer_path, false)?;
        let previous_prior = if provenance.prior_hooks_path().is_empty() {
            String::new()
        } else {
            slash_path(&provenance_prior_path_for_doctor(
                &provenance,
                &previous_root,
            ))
        };
        validate_rebind_prior_pointer(&workspace, &previous_prior)?;
        let prior = if previous_prior.is_empty() {
            String::new()
        } else {
            let path = normalize_path(Path::new(&previous_prior));
            let relative = crate::git_engine::rel_repo_path(&path, &previous_root);
            let internal = relative != ".."
                && !relative.starts_with("../")
                && paths_equal(&normalize_path(&previous_root.join(&relative)), &path);
            let relocated = if internal { root.join(relative) } else { path };
            let value = slash_path(&relocated);
            resolve_prior_hooks_policy(&root, &value, true)?;
            value
        };
        let (generation, scope) = match &provenance {
            InterlockProvenance::Native(metadata) => (metadata.generation, metadata.scope.clone()),
            InterlockProvenance::Legacy(metadata) => (metadata.generation, metadata.scope.clone()),
        };
        let generation = generation.checked_add(1).ok_or_else(|| {
            GitInterlockError::Invalid("Git interlock generation overflow".to_owned())
        })?;
        let captured_at = captured_at()?;
        let current_config = slash_path(&managed);
        let metadata = InterlockMetadata {
            version: 1,
            restoration_token: restoration_token(
                &prior,
                &managed,
                &scope,
                generation,
                &captured_at,
                &current_config,
            ),
            prior_hooks_path: prior.clone(),
            resolved_managed_path: managed,
            repository_root: root.clone(),
            scope,
            generation,
            captured_at,
            current_config: current_config.clone(),
        };
        let previous_config = effective_hooks_path(&root)?;
        let previous_pointer = if previous_prior.is_empty() {
            None
        } else {
            Some(fs::read(&pointer_path).map_err(|source| io_error(&pointer_path, source))?)
        };
        let result = (|| {
            if !prior.is_empty() {
                fs::write(&pointer_path, format!("{prior}\n"))
                    .map_err(|source| io_error(&pointer_path, source))?;
            }
            write_interlock_meta(&metadata_path, &metadata)?;
            set_effective_hooks_path(&root, &current_config)?;
            inspect_git_interlock(&root)?;
            Ok(true)
        })();
        if let Err(error) = result {
            let rollback = (|| {
                fs::write(&metadata_path, &original)
                    .map_err(|source| io_error(&metadata_path, source))?;
                if let Some(pointer) = previous_pointer {
                    fs::write(&pointer_path, pointer)
                        .map_err(|source| io_error(&pointer_path, source))?;
                }
                if effective_hooks_path(&root)? == previous_config {
                    return Ok(());
                }
                match previous_config {
                    Some(config) => set_effective_hooks_path(&root, &config),
                    None => unset_effective_hooks_path(&root),
                }
            })();
            return match rollback {
                Ok(()) => Err(error),
                Err(rollback) => Err(GitInterlockError::Invalid(format!(
                    "{error}; hook relocation rollback failed: {rollback}"
                ))),
            };
        }
        result
    })
}

pub(crate) fn hook_lease_paths(root: &Path) -> Result<Vec<PathBuf>, GitInterlockError> {
    let repository = GitRepository::discover(root)?;
    let shared = WorkspacePaths::from_common_git_dir(&repository.info().common_git_dir)
        .ok_or_else(|| {
            GitInterlockError::Invalid("common Git directory has no workspace parent".to_owned())
        })?;
    let mut paths = vec![
        shared.git_interlock_hooks_dir(),
        WorkspacePaths::from_repo_root(root).git_interlock_hooks_dir(),
    ];
    paths.sort();
    paths.dedup();
    Ok(paths)
}

pub(crate) fn with_hook_leases<T>(
    root: &Path,
    operation: impl FnOnce() -> Result<T, GitInterlockError>,
) -> Result<T, GitInterlockError> {
    let resources: Vec<crate::locks::LockResource> = hook_lease_paths(root)?
        .into_iter()
        .map(crate::locks::LockResource::hooks_dir)
        .collect();
    let mut lock_set = crate::locks::LockSet::acquire(
        &resources,
        crate::locks::LockOptions::default().with_max_retries(0),
    )
    .map_err(|error| {
        GitInterlockError::Invalid(format!("hook lease busy or unavailable: {error}"))
    })?;
    let result: Result<T, GitInterlockError> = (|| {
        let result = operation()?;
        for guard in lock_set.guards() {
            guard.refresh().map_err(|error| {
                GitInterlockError::Invalid(format!(
                    "hook update may have completed, but lease verification failed: {error}"
                ))
            })?;
        }
        Ok(result)
    })();
    if let Err(error) = lock_set.release() {
        let detail = match result {
            Ok(_) => "hook update may have completed".to_owned(),
            Err(error) => error.to_string(),
        };
        Err(GitInterlockError::Invalid(format!(
            "{detail}; hook lease release failed: {error}"
        )))
    } else {
        result
    }
}

fn require_rebind_protection(
    repository: &GitRepository,
    root: &Path,
) -> Result<(), GitInterlockError> {
    let workspace = WorkspacePaths::from_repo_root(root);
    let metadata_path = workspace.git_interlock_meta_path();
    let has_provenance = match read_interlock_provenance_for_doctor(&metadata_path) {
        Ok(_) => true,
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    if !has_provenance {
        return Err(GitInterlockError::Invalid(format!(
            "missing Git interlock provenance; restore the original provenance before repairing managed hooks ({})",
            metadata_path.display()
        )));
    }
    let local_hooks_dir = workspace.git_interlock_hooks_dir();
    let configured_value = repository.local_config_value("core.hooksPath")?;
    let is_managed = configured_value
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .is_some_and(|value| {
            paths_equal(
                &normalize_configured_path(root, value),
                &absolute_path_without_io(&local_hooks_dir),
            )
        });
    if !is_managed {
        return Err(GitInterlockError::Invalid(
            "hook rebinding requires healthy enabled current-repository managed hooks".to_owned(),
        ));
    }
    let inspection = inspect_repository_hooks(repository, root)?;
    if !inspection.healthy || !inspection.is_managed || inspection.developer_disabled {
        return Err(GitInterlockError::Invalid(
            "hook rebinding requires healthy enabled current-repository managed hooks".to_owned(),
        ));
    }
    Ok(())
}

fn rebind_git_interlock_unlocked(
    repository: &GitRepository,
    root: &Path,
    backup: &Path,
) -> Result<GitInterlockRebind, GitInterlockError> {
    require_rebind_protection(repository, root)?;
    let workspace = WorkspacePaths::from_repo_root(root);
    let metadata_path = workspace.git_interlock_meta_path();
    let original =
        fs::read_to_string(&metadata_path).map_err(|source| io_error(&metadata_path, source))?;
    let provenance = parse_interlock_provenance_for_doctor(&metadata_path, &original)?;
    let previous_root = captured_repository_root_for_doctor(&provenance)?;
    let previous_managed = WorkspacePaths::from_repo_root(&previous_root).git_interlock_hooks_dir();
    if !valid_provenance_for_doctor(&provenance, &previous_root, &previous_managed) {
        return Err(GitInterlockError::Invalid(format!(
            "invalid Git interlock provenance at {}",
            metadata_path.display()
        )));
    }
    if paths_equal(&previous_root, &normalize_path(root)) {
        return Err(GitInterlockError::Invalid(
            "Git interlock provenance is already bound to this repository".to_owned(),
        ));
    }
    let prior = if provenance.prior_hooks_path().is_empty() {
        String::new()
    } else {
        slash_path(&provenance_prior_path_for_doctor(
            &provenance,
            &previous_root,
        ))
    };
    validate_rebind_prior_pointer(&workspace, &prior)?;
    let generation = provenance.generation().checked_add(1).ok_or_else(|| {
        GitInterlockError::Invalid("Git interlock generation overflow".to_owned())
    })?;
    let backup = rebind_backup_path(
        backup,
        &[
            root,
            &previous_root,
            &repository.info().git_dir,
            &repository.info().common_git_dir,
        ],
    )?;
    let managed = absolute_path(&workspace.git_interlock_hooks_dir())?;
    let current_config = slash_path(&managed);
    let captured_at = captured_at()?;
    let scope = "install-adopt-prior-hooks";
    let metadata = InterlockMetadata {
        version: 1,
        restoration_token: restoration_token(
            &prior,
            &managed,
            scope,
            generation,
            &captured_at,
            &current_config,
        ),
        prior_hooks_path: prior,
        resolved_managed_path: managed,
        repository_root: root.to_path_buf(),
        scope: scope.to_owned(),
        generation,
        captured_at,
        current_config,
    };

    // Keep the exact authenticated record before replacing its repository binding.
    // Hook configuration, scripts, and the prior pointer remain unchanged.
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&backup)
        .map_err(|source| {
            GitInterlockError::Invalid(format!(
                "could not create new hook provenance backup {}: {source}",
                backup.display()
            ))
        })?;
    output
        .write_all(original.as_bytes())
        .map_err(|source| io_error(&backup, source))?;
    output
        .sync_all()
        .map_err(|source| io_error(&backup, source))?;
    write_interlock_meta(&metadata_path, &metadata)?;
    Ok(GitInterlockRebind {
        repo_root: root.to_path_buf(),
        previous_repository_root: previous_root,
        metadata_path,
        backup,
        generation,
    })
}

fn captured_repository_root_for_doctor(
    provenance: &InterlockProvenance,
) -> Result<PathBuf, GitInterlockError> {
    let root = match provenance {
        InterlockProvenance::Native(metadata) => metadata.repository_root.clone(),
        InterlockProvenance::Legacy(metadata) => {
            let managed = normalize_path(Path::new(&metadata.current_config));
            if !managed.is_absolute() {
                return Err(GitInterlockError::Invalid(
                    "hook rebinding requires an absolute captured managed path".to_owned(),
                ));
            }
            managed
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| {
                    GitInterlockError::Invalid("invalid captured managed hook path".to_owned())
                })?
                .to_path_buf()
        }
    };
    if !root.is_absolute() {
        return Err(GitInterlockError::Invalid(
            "hook rebinding requires an absolute captured repository root".to_owned(),
        ));
    }
    Ok(normalize_path(&root))
}

fn validate_rebind_prior_pointer(
    workspace: &WorkspacePaths,
    prior: &str,
) -> Result<(), GitInterlockError> {
    let path = workspace.git_interlock_hooks_dir().join("prior.path");
    let pointer = match fs::read_to_string(&path) {
        Ok(pointer) => Some(pointer),
        Err(source) if source.kind() == io::ErrorKind::NotFound => None,
        Err(source) => return Err(io_error(&path, source)),
    };
    let matches = match (prior.is_empty(), pointer.as_deref()) {
        (true, None) => true,
        (false, Some(pointer)) => {
            let pointer = pointer
                .strip_suffix("\r\n")
                .or_else(|| pointer.strip_suffix('\n'))
                .unwrap_or(pointer);
            paths_equal(
                &normalize_path(Path::new(pointer)),
                &normalize_path(Path::new(prior)),
            )
        }
        _ => false,
    };
    if !matches {
        return Err(GitInterlockError::Invalid(
            "managed prior-hook pointer does not match the captured provenance".to_owned(),
        ));
    }
    Ok(())
}

fn rebind_backup_path(
    backup: &Path,
    protected_roots: &[&Path],
) -> Result<PathBuf, GitInterlockError> {
    let absolute = absolute_path(backup)?;
    let parent = absolute.parent().ok_or_else(|| {
        GitInterlockError::Invalid("hook provenance backup must name a file".to_owned())
    })?;
    let parent = fs::canonicalize(parent).map_err(|source| io_error(parent, source))?;
    let name = absolute.file_name().ok_or_else(|| {
        GitInterlockError::Invalid("hook provenance backup must name a file".to_owned())
    })?;
    for root in protected_roots {
        let root = match fs::canonicalize(root) {
            Ok(root) => root,
            Err(source) if source.kind() == io::ErrorKind::NotFound => normalize_path(root),
            Err(source) => return Err(io_error(root, source)),
        };
        let relative = crate::git_engine::rel_repo_path(&parent, &root);
        if !relative.starts_with("../") && relative != ".." {
            return Err(GitInterlockError::Invalid(
                "hook provenance backup must be outside both repositories and Git metadata"
                    .to_owned(),
            ));
        }
    }
    Ok(parent.join(name))
}

pub fn uninstall_git_interlock<P: AsRef<Path>>(
    repository_root: P,
) -> Result<GitInterlockUninstall, GitInterlockError> {
    let (_, root) = open_repository(repository_root.as_ref())?;
    with_hook_leases(&root, || uninstall_git_interlock_unlocked(&root))
}

fn uninstall_git_interlock_unlocked(
    repository_root: &Path,
) -> Result<GitInterlockUninstall, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    let workspace = WorkspacePaths::from_repo_root(&root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    let managed_path = absolute_path(&hooks_dir)?;
    let configured_hooks_path = repository
        .local_config_value("core.hooksPath")?
        .filter(|value| !value.trim().is_empty());
    let configured_managed = configured_hooks_path
        .as_deref()
        .is_some_and(|value| paths_equal(&normalize_configured_path(&root, value), &managed_path));

    match fs::symlink_metadata(&hooks_dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(GitInterlockError::Invalid(format!(
                "refusing to remove symbolic-link interlock hooks directory {}",
                hooks_dir.display()
            )));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(GitInterlockError::Invalid(format!(
                "refusing to remove non-directory interlock hooks path {}",
                hooks_dir.display()
            )));
        }
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(&hooks_dir, source)),
    }

    if hooks_dir.is_dir() {
        for (name, _, _) in REQUIRED_HOOKS {
            let path = hooks_dir.join(name);
            match fs::read_to_string(&path) {
                Ok(body) if body == hook_body_for(name) => {
                    fs::remove_file(&path).map_err(|source| io_error(&path, source))?;
                }
                Ok(_) => {}
                Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                Err(source) => return Err(io_error(&path, source)),
            }
        }
    }

    let retained_configured_hooks_path = if configured_managed {
        let metadata_path = workspace.git_interlock_meta_path();
        match read_interlock_provenance(&metadata_path) {
            Ok(metadata) if valid_provenance(&metadata, &root, &managed_path) => {
                if metadata.prior_hooks_path.is_empty() {
                    unset_effective_hooks_path(&root)?;
                } else {
                    set_effective_hooks_path(&root, &metadata.prior_hooks_path)?;
                }
                None
            }
            Ok(_) | Err(SidecarError::Read { .. }) | Err(SidecarError::Parse { .. }) => {
                configured_hooks_path.map(PathBuf::from)
            }
            Err(error) => return Err(error.into()),
        }
    } else {
        configured_hooks_path.map(PathBuf::from)
    };

    Ok(GitInterlockUninstall {
        retained_configured_hooks_path,
    })
}

fn open_repository(path: &Path) -> Result<(GitRepository, PathBuf), GitInterlockError> {
    let repository = GitRepository::discover(path)?;
    let root = repository
        .info()
        .worktree
        .clone()
        .ok_or_else(|| GitInterlockError::Invalid("repository has no worktree".to_owned()))?;
    Ok((repository, absolute_path(&root)?))
}

fn effective_hooks_path(repo_root: &Path) -> Result<Option<String>, GitInterlockError> {
    Ok(GitRepository::discover(repo_root)?.local_config_value("core.hooksPath")?)
}

fn set_effective_hooks_path(repo_root: &Path, value: &str) -> Result<(), GitInterlockError> {
    Ok(GitRepository::discover(repo_root)?.set_local_config_value("core.hooksPath", value)?)
}

fn unset_effective_hooks_path(repo_root: &Path) -> Result<(), GitInterlockError> {
    Ok(GitRepository::discover(repo_root)?.unset_local_config_value("core.hooksPath")?)
}

fn inspect_repository(
    repository: &GitRepository,
    repo_root: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let inspection = inspect_repository_hooks(repository, repo_root)?;
    let workspace = WorkspacePaths::from_repo_root(repo_root);
    let metadata_path = workspace.git_interlock_meta_path();
    require_regular_hook_path(&metadata_path, false)?;
    match read_interlock_provenance(&metadata_path) {
        Ok(provenance) => {
            if !valid_provenance(&provenance, repo_root, &inspection.hooks_dir) {
                return Err(GitInterlockError::Invalid(format!(
                    "invalid Git interlock provenance at {}",
                    metadata_path.display()
                )));
            }
            let prior = if provenance.prior_hooks_path.is_empty() {
                String::new()
            } else {
                slash_path(&provenance_prior_path(&provenance, repo_root))
            };
            require_regular_hook_path(&inspection.hooks_dir.join("prior.path"), false)?;
            validate_rebind_prior_pointer(&workspace, &prior)?;
        }
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            if legacy_hooks_dir_with_repository(repository, repo_root)?.is_some() {
                return Err(GitInterlockError::Invalid(format!(
                    "legacy Git interlock without provenance at {} is unsupported; run `sd doctor fix` to migrate",
                    metadata_path.display()
                )));
            }
            let explicitly_disabled = inspection.is_managed && inspection.developer_disabled;
            if !explicitly_disabled {
                preflight_managed_installation_provenance(&workspace)?;
            }
        }
        Err(error) => return Err(error.into()),
    }
    Ok(inspection)
}

fn require_regular_hook_path(path: &Path, directory: bool) -> Result<(), GitInterlockError> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if metadata.file_type().is_symlink()
                || (directory && !metadata.is_dir())
                || (!directory && !metadata.is_file()) =>
        {
            Err(GitInterlockError::Invalid(format!(
                "Git interlock path must be a non-redirected {}: {}",
                if directory { "directory" } else { "file" },
                path.display()
            )))
        }
        Ok(_) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

fn non_redirected_directory(path: &Path, missing_ok: bool) -> Result<bool, GitInterlockError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(true),
        Ok(_) => Err(GitInterlockError::Invalid(format!(
            "Git interlock path must be a non-redirected directory: {}",
            path.display()
        ))),
        Err(source) if source.kind() == io::ErrorKind::NotFound && missing_ok => Ok(false),
        Err(source) => Err(io_error(path, source)),
    }
}

fn provenance_record_missing(path: &Path) -> Result<bool, GitInterlockError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(false),
        Ok(_) => Err(GitInterlockError::Invalid(format!(
            "Git interlock provenance must be a non-redirected regular file: {}",
            path.display()
        ))),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(source) => Err(io_error(path, source)),
    }
}

fn legacy_hook_directory_healthy(
    hooks_dir: &Path,
    owner: bool,
) -> Result<Option<bool>, GitInterlockError> {
    if !non_redirected_directory(hooks_dir, true)? {
        return Ok(None);
    }

    let mut entries = std::collections::BTreeSet::new();
    let mut eligible = true;
    let mut matching_bodies = true;
    for entry in fs::read_dir(hooks_dir).map_err(|source| io_error(hooks_dir, source))? {
        let entry = entry.map_err(|source| io_error(hooks_dir, source))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&path, source))?;
        if !file_type.is_file() {
            return Err(GitInterlockError::Invalid(format!(
                "Git interlock guard must be a non-redirected regular file: {}",
                path.display()
            )));
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            eligible = false;
            continue;
        };
        entries.insert(name.clone());
        if name == "prior.path" || name == ".developer-disabled" || name == ".disabled" {
            eligible = false;
        } else if name == ".lock" || name == ".lock.owner" {
            continue;
        } else if REQUIRED_HOOKS
            .iter()
            .any(|(required_name, _, _)| *required_name == name)
        {
            let body = fs::read_to_string(&path).map_err(|source| io_error(&path, source))?;
            if body != hook_body_for(&name) && body != legacy_hook_body_for(&name) {
                matching_bodies = false;
            }
        } else {
            eligible = false;
        }
    }

    let hook_count = REQUIRED_HOOKS
        .iter()
        .filter(|(name, _, _)| entries.contains(*name))
        .count();
    let all_hooks = hook_count == REQUIRED_HOOKS.len() && matching_bodies;
    let healthy = eligible
        && if owner {
            all_hooks
        } else {
            hook_count == 0 || all_hooks
        };
    Ok(Some(healthy))
}

fn inspect_repository_hooks(
    repository: &GitRepository,
    repo_root: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let workspace = WorkspacePaths::from_repo_root(repo_root);
    let local_hooks_dir = workspace.git_interlock_hooks_dir();
    require_regular_hook_path(&local_hooks_dir, true)?;
    let configured_value = repository.local_config_value("core.hooksPath")?;
    let configured_hooks_path = configured_value.clone().map(PathBuf::from);
    let is_managed = configured_value
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .is_some_and(|value| {
            paths_equal(
                &normalize_configured_path(repo_root, value),
                &absolute_path_without_io(&local_hooks_dir),
            )
        });
    let hooks_dir = local_hooks_dir;

    let mut hooks = Vec::with_capacity(REQUIRED_HOOKS.len());
    for (name, _, _) in REQUIRED_HOOKS {
        let path = hooks_dir.join(name);
        require_regular_hook_path(&path, false)?;
        let body = match fs::read_to_string(&path) {
            Ok(body) => Some(body),
            Err(source) if source.kind() == io::ErrorKind::NotFound => None,
            Err(source) => return Err(io_error(&path, source)),
        };
        hooks.push(GitInterlockHookInspection {
            name: name.to_owned(),
            path,
            exists: body.is_some(),
            matches: body
                .as_deref()
                .is_some_and(|body| body == hook_body_for(name)),
        });
    }

    let developer_disabled = developer_disabled_state(&hooks_dir)?;
    let missing_hooks = hooks
        .iter()
        .filter(|hook| !hook.exists)
        .map(|hook| hook.name.clone())
        .collect::<Vec<_>>();
    let stale_hooks = hooks
        .iter()
        .filter(|hook| hook.exists && !hook.matches)
        .map(|hook| hook.name.clone())
        .collect::<Vec<_>>();

    let shared_protection = if is_managed {
        false
    } else if let Some(configured) = configured_value.as_deref() {
        shared_baseline_protection(repository, repo_root, configured)?
    } else {
        false
    };
    let status = if developer_disabled.disabled {
        GitInterlockStatus::DeveloperDisabled
    } else if configured_value
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        GitInterlockStatus::MissingCoreHooksPath
    } else if !is_managed && !shared_protection {
        GitInterlockStatus::UserOwnedHooksPath
    } else if !missing_hooks.is_empty() || !stale_hooks.is_empty() {
        GitInterlockStatus::MissingStaleManagedHooks
    } else {
        GitInterlockStatus::Healthy
    };
    let healthy = status == GitInterlockStatus::Healthy;

    Ok(GitInterlockInspection {
        repo_root: repo_root.to_path_buf(),
        workspace_dir: workspace.root().to_path_buf(),
        hooks_dir,
        configured_hooks_path,
        is_managed,
        installed: healthy,
        healthy,
        status,
        developer_disabled: developer_disabled.disabled,
        developer_disabled_reason: developer_disabled.reason,
        missing_hooks,
        stale_hooks,
        hooks,
    })
}

fn shared_baseline_protection(
    repository: &GitRepository,
    root: &Path,
    configured: &str,
) -> Result<bool, GitInterlockError> {
    let workspace = WorkspacePaths::from_repo_root(root);
    let own = match read_interlock_provenance(&workspace.git_interlock_meta_path()) {
        Ok(metadata) => metadata,
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            return Ok(false)
        }
        Err(error) => return Err(error.into()),
    };
    if !valid_metadata(&own, root, &workspace.git_interlock_hooks_dir()) {
        return Err(GitInterlockError::Invalid(
            "invalid fresh-baseline provenance".to_owned(),
        ));
    }
    let configured = normalize_configured_path(root, configured);
    let worktrees = repository.list_worktrees()?;
    let Some(owner) = worktrees.iter().find(|worktree| {
        paths_equal(
            &configured,
            &WorkspacePaths::from_repo_root(&worktree.path).git_interlock_hooks_dir(),
        )
    }) else {
        return Ok(false);
    };
    let owner_workspace = WorkspacePaths::from_repo_root(&owner.path);
    let owner_metadata = read_interlock_provenance(&owner_workspace.git_interlock_meta_path())?;
    let shared_policy = valid_metadata(&owner_metadata, &owner.path, &configured)
        && paths_equal(
            &resolve_prior_hooks_policy(root, &own.prior_hooks_path, true)?.0,
            &resolve_prior_hooks_policy(&owner.path, &slash_path(&configured), true)?.0,
        );
    if !shared_policy {
        return Err(GitInterlockError::Invalid(
            "shared managed hooks do not have matching authenticated fresh baselines".to_owned(),
        ));
    }
    for metadata in [&own, &owner_metadata] {
        let pointer = metadata.resolved_managed_path.join("prior.path");
        if metadata.prior_hooks_path.is_empty() {
            match fs::symlink_metadata(&pointer) {
                Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                Err(source) => return Err(io_error(&pointer, source)),
                Ok(_) => {
                    return Err(GitInterlockError::Invalid(format!(
                        "unexpected fresh-baseline prior pointer: {}",
                        pointer.display()
                    )));
                }
            }
        } else {
            let contents =
                fs::read_to_string(&pointer).map_err(|source| io_error(&pointer, source))?;
            if !paths_equal(
                Path::new(contents.trim_end_matches(['\r', '\n'])),
                Path::new(&metadata.prior_hooks_path),
            ) {
                return Err(GitInterlockError::Invalid(format!(
                    "invalid fresh-baseline prior pointer: {}",
                    pointer.display()
                )));
            }
        }
    }
    if developer_disabled_state(&configured)?.disabled {
        return Ok(false);
    }
    for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
        let path = configured.join(name);
        if fs::read_to_string(&path).map_err(|source| io_error(&path, source))?
            != hook_body(blocked_verb, guidance)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn inspect_developer_git_interlock_at(
    repo_root: &Path,
) -> Result<GitInterlockDeveloperInspection, GitInterlockError> {
    let hooks_dir = WorkspacePaths::from_repo_root(repo_root).git_interlock_hooks_dir();
    let state = developer_disabled_state(&hooks_dir)?;
    let marker_path = state
        .disabled
        .then(|| hooks_dir.join(".developer-disabled"));
    Ok(GitInterlockDeveloperInspection {
        repo_root: repo_root.to_path_buf(),
        hooks_dir,
        disabled: state.disabled,
        reason: state.reason,
        marker_path,
    })
}

fn hook_body_for(name: &str) -> String {
    REQUIRED_HOOKS
        .iter()
        .find(|(required_name, _, _)| *required_name == name)
        .map(|(_, blocked_verb, guidance)| hook_body(blocked_verb, guidance))
        .unwrap_or_default()
}

fn legacy_hook_body_for(name: &str) -> String {
    hook_body_for(name).replace(
        "if [ -f \"$hook_dir/.developer-disabled\" ]; then",
        "if [ -f \"$hook_dir/.developer-disabled\" ] || [ -f \"$hook_dir/.disabled\" ]; then",
    )
}

fn capture_prior_hooks_path(
    workspace: &WorkspacePaths,
    repo_root: &Path,
    prior_hooks_path: Option<&str>,
    managed_path: &Path,
    managed_config_value: &str,
) -> Result<(), GitInterlockError> {
    let metadata_path = workspace.git_interlock_meta_path();
    let existing = match read_interlock_provenance(&metadata_path) {
        Ok(metadata) => Some(metadata),
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let metadata = if let Some(metadata) = existing {
        if !valid_provenance(&metadata, repo_root, managed_path) {
            return Err(GitInterlockError::Invalid(format!(
                "invalid Git interlock provenance at {}",
                metadata_path.display()
            )));
        }
        metadata
    } else {
        let captured_prior = match prior_hooks_path {
            Some(value) if !value.trim().is_empty() => {
                Some(resolve_adopted_prior_hooks_path(repo_root, value)?)
            }
            _ => None,
        };
        let captured_prior = captured_prior.as_deref();
        let captured_at = captured_at()?;
        let generation = 1;
        let restoration_token = restoration_token(
            captured_prior.unwrap_or(""),
            managed_path,
            "install-adopt-prior-hooks",
            generation,
            &captured_at,
            managed_config_value,
        );
        let metadata = InterlockMetadata {
            version: 1,
            prior_hooks_path: captured_prior.unwrap_or("").to_owned(),
            resolved_managed_path: managed_path.to_path_buf(),
            repository_root: repo_root.to_path_buf(),
            scope: "install-adopt-prior-hooks".to_owned(),
            generation,
            captured_at,
            current_config: managed_config_value.to_owned(),
            restoration_token,
        };
        write_interlock_meta(&metadata_path, &metadata)?;
        metadata
    };

    if !metadata.prior_hooks_path.is_empty()
        && !workspace
            .git_interlock_hooks_dir()
            .join("prior.path")
            .is_file()
    {
        let prior_path = provenance_prior_path(&metadata, repo_root);
        let pointer_path = workspace.git_interlock_hooks_dir().join("prior.path");
        let pointer = format!("{}\n", slash_path(&prior_path));
        fs::write(&pointer_path, pointer).map_err(|source| io_error(&pointer_path, source))?;
    }
    Ok(())
}

pub(crate) fn resolve_adopted_prior_hooks_path(
    repository_root: &Path,
    configured: &str,
) -> Result<String, GitInterlockError> {
    let (prior, fresh_baseline) = resolve_prior_hooks_policy(repository_root, configured, false)?;
    Ok(if fresh_baseline {
        slash_path(&prior)
    } else {
        configured.to_owned()
    })
}

pub(crate) fn resolve_prior_hooks_policy(
    repository_root: &Path,
    configured: &str,
    verify_dispatchers: bool,
) -> Result<(PathBuf, bool), GitInterlockError> {
    let mut prior = if configured.trim().is_empty() {
        GitRepository::discover(repository_root)?
            .info()
            .common_git_dir
            .join("hooks")
    } else {
        normalize_configured_path(repository_root, configured)
    };
    let mut visited = std::collections::BTreeSet::new();
    let mut fresh_baseline = false;
    loop {
        let is_dispatcher = prior.file_name().is_some_and(|name| name == "git-hooks")
            && prior
                .parent()
                .is_some_and(|parent| parent.file_name().is_some_and(|name| name == ".sd"));
        if !is_dispatcher {
            return Ok((prior, fresh_baseline));
        }
        let worktrees = GitRepository::discover(repository_root)?.list_worktrees()?;
        if !visited.insert(path_key(&prior)) {
            return Err(GitInterlockError::Invalid(
                "managed-hook cycle: cyclic Git interlock prior hooks path".to_owned(),
            ));
        }
        let owner_root = prior
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| {
                GitInterlockError::Invalid("invalid managed dispatcher path".to_owned())
            })?
            .to_path_buf();
        let owner_workspace = WorkspacePaths::from_repo_root(&owner_root);
        if !worktrees
            .iter()
            .any(|worktree| paths_equal(&normalize_path(&worktree.path), &owner_root))
        {
            return Err(GitInterlockError::Invalid(format!(
                    "managed prior hooks belong to another Git workspace at {}; select a user-hook baseline with `sd doctor fix -p <directory> -o <new-external-backup>`",
                    owner_root.display()
                )));
        }
        let metadata_path = owner_workspace.git_interlock_meta_path();
        for directory in [
            owner_workspace.root().to_path_buf(),
            owner_workspace.git_interlock_hooks_dir(),
        ] {
            let metadata = fs::symlink_metadata(&directory).map_err(|source| {
                if source.kind() == io::ErrorKind::NotFound {
                    GitInterlockError::Invalid(format!(
                        "missing Git interlock provenance at {}; restore the original provenance before adopting or repairing managed hooks",
                        metadata_path.display()
                    ))
                } else {
                    io_error(&directory, source)
                }
            })?;
            if !metadata.file_type().is_dir() {
                return Err(GitInterlockError::Invalid(format!(
                    "unsafe managed dispatcher directory: {}",
                    directory.display()
                )));
            }
        }
        let file = fs::symlink_metadata(&metadata_path).map_err(|source| {
            if source.kind() == io::ErrorKind::NotFound {
                GitInterlockError::Invalid(format!(
                    "missing Git interlock provenance at {}; restore the original provenance before adopting or repairing managed hooks",
                    metadata_path.display()
                ))
            } else {
                io_error(&metadata_path, source)
            }
        })?;
        if !file.file_type().is_file() {
            return Err(GitInterlockError::Invalid(format!(
                "unsafe Git interlock provenance file: {}",
                metadata_path.display()
            )));
        }
        let metadata = match read_interlock_provenance(&metadata_path) {
            Ok(metadata) => metadata,
            Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
                return Err(GitInterlockError::Invalid(format!(
                    "missing Git interlock provenance at {}; restore the original provenance before adopting or repairing managed hooks",
                    metadata_path.display()
                )))
            }
            Err(error) => {
                return Err(GitInterlockError::Invalid(format!(
                    "invalid Git interlock provenance at {}: {error}",
                    metadata_path.display()
                )))
            }
        };
        if !valid_provenance(
            &metadata,
            &owner_root,
            &owner_workspace.git_interlock_hooks_dir(),
        ) {
            return Err(GitInterlockError::Invalid(format!(
                "invalid Git interlock provenance at {}",
                metadata_path.display()
            )));
        }
        if verify_dispatchers {
            if developer_disabled_state(&prior)?.disabled {
                return Err(GitInterlockError::Invalid(format!(
                    "managed prior hooks are developer-disabled: {}",
                    prior.display()
                )));
            }
            for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
                let path = prior.join(name);
                require_regular_hook_path(&path, false)?;
                let body = fs::read_to_string(&path).map_err(|source| io_error(&path, source))?;
                if body != hook_body(blocked_verb, guidance) {
                    return Err(GitInterlockError::Invalid(format!(
                        "invalid managed prior hook: {}",
                        path.display()
                    )));
                }
            }
        }
        fresh_baseline |= metadata.scope == "doctor-fresh-baseline-recovery";
        let pointer_path = owner_workspace.git_interlock_hooks_dir().join("prior.path");
        let resolved = if metadata.prior_hooks_path.is_empty() {
            GitRepository::discover(&owner_root)?
                .info()
                .common_git_dir
                .join("hooks")
        } else {
            provenance_prior_path(&metadata, &owner_root)
        };
        match fs::symlink_metadata(&pointer_path) {
            Ok(file) if file.file_type().is_file() && !metadata.prior_hooks_path.is_empty() => {
                let pointer = fs::read_to_string(&pointer_path)
                    .map_err(|source| io_error(&pointer_path, source))?;
                let pointer = pointer
                    .strip_suffix("\r\n")
                    .or_else(|| pointer.strip_suffix('\n'))
                    .unwrap_or(&pointer);
                if !paths_equal(Path::new(pointer), &resolved) {
                    return Err(GitInterlockError::Invalid(format!(
                        "invalid Git interlock prior-hook pointer at {}",
                        pointer_path.display()
                    )));
                }
            }
            Ok(_) => {
                return Err(GitInterlockError::Invalid(format!(
                    "unsafe or inconsistent Git interlock prior pointer: {}",
                    pointer_path.display()
                )))
            }
            Err(source)
                if source.kind() == io::ErrorKind::NotFound
                    && metadata.prior_hooks_path.is_empty() => {}
            Err(source) => {
                return Err(io_error(&pointer_path, source));
            }
        }
        prior = resolved;
    }
}

fn path_key(path: &Path) -> String {
    let value = slash_path(path);
    if cfg!(windows) {
        value.to_ascii_lowercase()
    } else {
        value
    }
}

pub(crate) fn install_fresh_baseline(
    repository_root: &Path,
    baseline: &Path,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let (repository, root) = open_repository(repository_root)?;
    let baseline_metadata =
        fs::symlink_metadata(baseline).map_err(|source| io_error(baseline, source))?;
    if baseline_metadata.file_type().is_symlink() || !baseline_metadata.file_type().is_dir() {
        return Err(GitInterlockError::Invalid(format!(
            "baseline must be an accessible non-symlink user-hook directory: {}",
            baseline.display()
        )));
    }
    let workspace = WorkspacePaths::from_repo_root(&root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    match fs::symlink_metadata(&hooks_dir) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() => {
            return Err(GitInterlockError::Invalid(format!(
                "unsafe managed-hook directory {}",
                hooks_dir.display()
            )));
        }
        Ok(_) => {}
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(io_error(&hooks_dir, source)),
    }
    let disabled = developer_disabled_state(&hooks_dir)?;
    if disabled.disabled {
        return Err(GitInterlockError::Invalid(format!(
            "developer-disabled hooks cannot be recovered without changing the bypass marker at {}",
            hooks_dir.display()
        )));
    }
    fs::create_dir_all(&hooks_dir).map_err(|source| io_error(&hooks_dir, source))?;
    for (name, blocked_verb, guidance) in REQUIRED_HOOKS {
        write_managed_hook(&hooks_dir, name, &hook_body(blocked_verb, guidance))?;
    }
    let managed = absolute_path(&hooks_dir)?;
    let current_config = slash_path(&managed);
    let prior = slash_path(&absolute_path(baseline)?);
    let metadata_path = workspace.git_interlock_meta_path();
    let generation = 1;
    let captured_at = captured_at()?;
    let scope = "doctor-fresh-baseline-recovery";
    let metadata = InterlockMetadata {
        version: 1,
        prior_hooks_path: prior.clone(),
        resolved_managed_path: managed.clone(),
        repository_root: root.clone(),
        scope: scope.to_owned(),
        generation,
        captured_at: captured_at.clone(),
        current_config: current_config.clone(),
        restoration_token: restoration_token(
            &prior,
            &managed,
            scope,
            generation,
            &captured_at,
            &current_config,
        ),
    };
    write_interlock_meta(&metadata_path, &metadata)?;
    let pointer_path = hooks_dir.join("prior.path");
    fs::write(&pointer_path, format!("{prior}\n"))
        .map_err(|source| io_error(&pointer_path, source))?;
    set_effective_hooks_path(&root, &current_config)?;
    inspect_repository(&repository, &root)
}

pub(crate) fn valid_provenance(
    metadata: &InterlockMetadata,
    repo_root: &Path,
    managed_path: &Path,
) -> bool {
    valid_metadata(metadata, repo_root, managed_path)
}

fn valid_provenance_for_doctor(
    metadata: &InterlockProvenance,
    repo_root: &Path,
    managed_path: &Path,
) -> bool {
    match metadata {
        InterlockProvenance::Native(metadata) => valid_metadata(metadata, repo_root, managed_path),
        InterlockProvenance::Legacy(metadata) => {
            valid_legacy_metadata(metadata, repo_root, managed_path)
        }
    }
}

fn valid_legacy_metadata(
    metadata: &LegacyInterlockMetadata,
    repo_root: &Path,
    managed_path: &Path,
) -> bool {
    let resolved_prior = resolve_legacy_path(repo_root, &metadata.prior_hooks_path);
    let configured_managed = resolve_legacy_path(repo_root, &metadata.current_config);
    if metadata.version != 1
        || metadata.generation == 0
        || metadata.captured_at.is_empty()
        || metadata.scope != "install-adopt-prior-hooks"
        || !paths_equal(
            &resolved_prior,
            &normalize_path(Path::new(&metadata.resolved_prior_path)),
        )
        || !paths_equal(&configured_managed, managed_path)
    {
        return false;
    }
    let generation = metadata.generation.to_string();
    let values = [
        metadata.prior_hooks_path.as_str(),
        metadata.resolved_prior_path.as_str(),
        metadata.scope.as_str(),
        generation.as_str(),
        metadata.captured_at.as_str(),
        metadata.current_config.as_str(),
    ];
    let token = Sha256::digest(values.join("\0").as_bytes());
    let token: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
    token == metadata.restoration_token
}

pub(crate) fn provenance_prior_path(metadata: &InterlockMetadata, repo_root: &Path) -> PathBuf {
    resolve_legacy_path(repo_root, &metadata.prior_hooks_path)
}

fn provenance_prior_path_for_doctor(metadata: &InterlockProvenance, repo_root: &Path) -> PathBuf {
    match metadata {
        InterlockProvenance::Native(metadata) => {
            resolve_legacy_path(repo_root, &metadata.prior_hooks_path)
        }
        InterlockProvenance::Legacy(metadata) => PathBuf::from(&metadata.resolved_prior_path),
    }
}

fn resolve_legacy_path(repo_root: &Path, configured: &str) -> PathBuf {
    let configured = Path::new(configured);
    normalize_path(&if configured.is_absolute() {
        configured.to_path_buf()
    } else {
        repo_root.join(configured)
    })
}

fn valid_metadata(metadata: &InterlockMetadata, repo_root: &Path, managed_path: &Path) -> bool {
    if metadata.version != 1
        || !paths_equal(
            &normalize_path(&metadata.repository_root),
            &normalize_path(repo_root),
        )
        || !paths_equal(
            &normalize_path(&metadata.resolved_managed_path),
            &normalize_path(managed_path),
        )
        || !paths_equal(
            &normalize_path(Path::new(&metadata.current_config)),
            &normalize_path(managed_path),
        )
        || !matches!(
            metadata.scope.as_str(),
            "install-adopt-prior-hooks" | "doctor-fresh-baseline-recovery"
        )
        || metadata.generation == 0
    {
        return false;
    }

    restoration_token(
        &metadata.prior_hooks_path,
        &metadata.resolved_managed_path,
        &metadata.scope,
        metadata.generation,
        &metadata.captured_at,
        &metadata.current_config,
    ) == metadata.restoration_token
}

fn reject_legacy_disabled_marker(hooks_dir: &Path) -> Result<(), GitInterlockError> {
    let legacy_marker = hooks_dir.join(".disabled");
    match fs::symlink_metadata(&legacy_marker) {
        Ok(_) => Err(GitInterlockError::Invalid(format!(
            "legacy Git interlock marker {} is unsupported; run `sd doctor fix` to migrate",
            legacy_marker.display()
        ))),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(&legacy_marker, source)),
    }
}

fn developer_disabled_state(hooks_dir: &Path) -> Result<DeveloperDisabledState, GitInterlockError> {
    reject_legacy_disabled_marker(hooks_dir)?;
    let developer_marker = hooks_dir.join(".developer-disabled");
    match fs::metadata(&developer_marker) {
        Ok(_) => {
            let reason = fs::read_to_string(&developer_marker)
                .map_err(|source| io_error(&developer_marker, source))?;
            Ok(DeveloperDisabledState {
                disabled: true,
                reason: (!reason.trim().is_empty()).then(|| reason.trim().to_owned()),
            })
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(DeveloperDisabledState {
            disabled: false,
            reason: None,
        }),
        Err(source) => Err(io_error(&developer_marker, source)),
    }
}

fn remove_developer_marker(path: &Path) -> Result<(), GitInterlockError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error(path, source)),
    }
}

fn write_managed_hook(hooks_dir: &Path, name: &str, body: &str) -> Result<(), GitInterlockError> {
    let path = hooks_dir.join(name);
    fs::write(&path, body).map_err(|source| io_error(&path, source))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = fs::metadata(&path)
            .map_err(|source| io_error(&path, source))?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).map_err(|source| io_error(&path, source))?;
    }
    Ok(())
}

fn normalize_configured_path(repo_root: &Path, configured: &str) -> PathBuf {
    let configured = Path::new(configured.trim());
    let path = if configured.is_absolute() {
        configured.to_path_buf()
    } else {
        repo_root.join(configured)
    };
    normalize_path(&path)
}

fn absolute_path(path: &Path) -> Result<PathBuf, GitInterlockError> {
    if path.is_absolute() {
        return Ok(normalize_path(path));
    }
    let current_dir = std::env::current_dir().map_err(|source| io_error(Path::new("."), source))?;
    Ok(normalize_path(&current_dir.join(path)))
}

fn absolute_path_without_io(path: &Path) -> PathBuf {
    if path.is_absolute() {
        normalize_path(path)
    } else {
        std::env::current_dir()
            .map(|current_dir| normalize_path(&current_dir.join(path)))
            .unwrap_or_else(|_| normalize_path(path))
    }
}

pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Normal(value) => normalized.push(value),
            Component::Prefix(value) => normalized.push(value.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
        }
    }
    normalized
}

pub(crate) fn canonical_existing_path(path: &Path) -> PathBuf {
    let normalized = normalize_path(path);
    if let Ok(canonical) = fs::canonicalize(&normalized) {
        return strip_windows_verbatim(&canonical);
    }
    let mut missing = Vec::new();
    let mut current = normalized.as_path();
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            missing.push(name.to_os_string());
        }
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(canonical_ancestor) = fs::canonicalize(parent) {
            let mut resolved = strip_windows_verbatim(&canonical_ancestor);
            for component in missing.into_iter().rev() {
                resolved.push(component);
            }
            return resolved;
        }
        current = parent;
    }
    normalized
}

fn strip_windows_verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(stripped) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path.to_path_buf()
}

pub(crate) fn paths_equal(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        if slash_path(left).eq_ignore_ascii_case(&slash_path(right)) {
            return true;
        }
        // Windows runners and >8-char profiles can alias the same path via 8.3 short names
        // (for example RUNNER~1 vs runneradmin). Resolve existing prefixes only on mismatch.
        let left_canonical = canonical_existing_path(left);
        let right_canonical = canonical_existing_path(right);
        slash_path(&left_canonical).eq_ignore_ascii_case(&slash_path(&right_canonical))
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn slash_path(path: &Path) -> String {
    let slashed = path.to_string_lossy().replace('\\', "/");
    let without_verbatim = slashed.strip_prefix("//?/").unwrap_or(&slashed);
    if let Some(unc) = without_verbatim.strip_prefix("UNC/") {
        format!("//{unc}")
    } else {
        without_verbatim.to_owned()
    }
}

fn io_error(path: &Path, source: io::Error) -> GitInterlockError {
    GitInterlockError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn captured_at() -> Result<String, GitInterlockError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| GitInterlockError::Invalid("system clock is before Unix epoch".to_owned()))?;
    let days = duration.as_secs() / 86_400;
    let seconds = duration.as_secs() % 86_400;
    let (year, month, day) = civil_date(days as i64);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        seconds / 3_600,
        (seconds % 3_600) / 60,
        seconds % 60,
        duration.subsec_millis()
    ))
}

fn civil_date(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}

fn restoration_token(
    prior_hooks_path: &str,
    managed_path: &Path,
    scope: &str,
    generation: u64,
    captured_at: &str,
    current_config: &str,
) -> String {
    let mut digest = Sha256::new();
    for value in [
        prior_hooks_path,
        &slash_path(managed_path),
        scope,
        &generation.to_string(),
        captured_at,
        current_config,
    ] {
        digest.update(value.as_bytes());
        digest.update([0]);
    }
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use git2::{Repository, Signature};
    use std::ffi::OsStr;

    struct TestRepository {
        root: PathBuf,
    }

    impl TestRepository {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .required("system clock is before Unix epoch")
                .as_nanos();
            let root = std::env::temp_dir().join(format!("soda-interlock-{unique}"));
            fs::create_dir_all(&root).required("create test repository directory");
            Repository::init(&root).required("initialize test repository");
            Self { root }
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).required("remove test repository directory");
        }
    }

    fn no_prior_managed_hooks(repository: &TestRepository) -> WorkspacePaths {
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let hooks = workspace.git_interlock_hooks_dir();
        fs::create_dir_all(&hooks).required("create TypeScript no-prior hooks");
        for (name, verb, guidance) in REQUIRED_HOOKS {
            write_managed_hook(&hooks, name, &hook_body(verb, guidance))
                .required("write exact managed hook");
        }
        set_effective_hooks_path(&repository.root, &slash_path(&hooks))
            .required("configure no-prior managed hooks");
        workspace
    }

    #[test]
    fn healthy_no_prior_managed_hooks_require_doctor_migration_without_provenance() {
        let repository = TestRepository::new();
        let workspace = no_prior_managed_hooks(&repository);
        let config = fs::read(repository.root.join(".git").join("config"))
            .required("capture configured hooks");

        let err = inspect_git_interlock(&repository.root)
            .required_err("provenance-less legacy hooks must fail in normal inspect");
        assert!(
            err.to_string().contains("sd doctor fix"),
            "error should name `sd doctor fix`, got: {err}"
        );
        let ensure_err = ensure_git_interlock(&repository.root)
            .required_err("provenance-less legacy hooks must fail in normal ensure");
        assert!(
            ensure_err.to_string().contains("sd doctor fix"),
            "error should name `sd doctor fix`, got: {ensure_err}"
        );
        assert_eq!(
            fs::read(repository.root.join(".git").join("config")).required("read preserved config"),
            config
        );
        assert!(
            !workspace.git_interlock_meta_path().exists(),
            "normal inspection must not silently write provenance"
        );

        let legacy = inspect_legacy_interlock_for_doctor(&repository.root)
            .required("doctor inspects legacy provenance-less hooks");
        assert!(legacy.legacy_hooks_dir.is_some());
        let actions = migrate_legacy_interlock_for_doctor(&repository.root)
            .required("doctor migrates provenance-less legacy hooks");
        assert!(!actions.is_empty());
        assert!(workspace.git_interlock_meta_path().is_file());

        let inspection = inspect_git_interlock(&repository.root)
            .required("inspect migrated native installation");
        assert_eq!(inspection.status, GitInterlockStatus::Healthy);
        assert!(inspection.is_managed);
    }

    #[test]
    fn legacy_disabled_marker_is_rejected_outside_doctor_and_migrated_by_doctor() {
        let repository = TestRepository::new();
        install_git_interlock(&repository.root).required("install managed hooks");
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let hooks_dir = workspace.git_interlock_hooks_dir();
        let legacy_marker = hooks_dir.join(".disabled");
        fs::write(&legacy_marker, "legacy reason\n").required("write legacy .disabled marker");

        let inspect_err = inspect_git_interlock(&repository.root)
            .required_err("normal inspect must reject .disabled");
        assert!(inspect_err.to_string().contains("sd doctor fix"));
        let dev_err = inspect_developer_git_interlock(&repository.root)
            .required_err("developer inspect must reject .disabled");
        assert!(dev_err.to_string().contains("sd doctor fix"));
        let enable_err = enable_developer_git_interlock(&repository.root)
            .required_err("developer enable must not silently delete .disabled");
        assert!(enable_err.to_string().contains("sd doctor fix"));
        let disable_err = disable_developer_git_interlock(&repository.root, "new reason")
            .required_err("developer disable must not silently delete .disabled");
        assert!(disable_err.to_string().contains("sd doctor fix"));
        assert!(
            legacy_marker.is_file(),
            "normal commands must leave .disabled untouched"
        );

        let legacy = inspect_legacy_interlock_for_doctor(&repository.root)
            .required("doctor detects legacy .disabled marker");
        assert!(legacy.legacy_disabled_marker);
        let actions = migrate_legacy_interlock_for_doctor(&repository.root)
            .required("doctor migrates .disabled marker");
        assert!(!actions.is_empty());
        assert!(!legacy_marker.exists());
        assert!(hooks_dir.join(".developer-disabled").is_file());

        let dev = inspect_developer_git_interlock(&repository.root)
            .required("developer inspect succeeds after migration");
        assert!(dev.disabled);
        assert_eq!(dev.reason.as_deref(), Some("legacy reason"));
    }

    #[test]
    fn no_prior_healthy_use_does_not_authorize_provenance_loss_repair() {
        for damage in ["missing-hook", "stale-hook", "prior-pointer"] {
            let repository = TestRepository::new();
            let workspace = no_prior_managed_hooks(&repository);
            let hooks = workspace.git_interlock_hooks_dir();
            match damage {
                "missing-hook" => fs::remove_file(hooks.join("pre-push")),
                "stale-hook" => fs::write(hooks.join("pre-push"), b"stale\n"),
                _ => fs::write(hooks.join("prior.path"), b"prior-hooks\n"),
            }
            .required("prepare installation requiring ownership history");
            let config = fs::read(repository.root.join(".git").join("config"))
                .required("capture damaged installation config");
            let error = ensure_git_interlock(&repository.root)
                .expect_err("damaged no-provenance installation must refuse");
            assert!(error
                .to_string()
                .contains("missing Git interlock provenance"));
            assert_eq!(
                fs::read(repository.root.join(".git").join("config"))
                    .required("read preserved damaged config"),
                config,
                "{damage}"
            );
        }
        let repository = TestRepository::new();
        no_prior_managed_hooks(&repository);
        assert!(install_git_interlock(&repository.root)
            .expect_err("explicit repair still needs provenance")
            .to_string()
            .contains("missing Git interlock provenance"));

        let repository = TestRepository::new();
        let workspace = no_prior_managed_hooks(&repository);
        fs::write(
            workspace
                .git_interlock_hooks_dir()
                .join(".developer-disabled"),
            b"explicit bypass",
        )
        .required("record developer bypass without provenance");
        let disabled = ensure_git_interlock(&repository.root)
            .required("preserve explicit developer bypass without provenance");
        assert_eq!(disabled.status, GitInterlockStatus::DeveloperDisabled);
        assert!(disabled.developer_disabled);
        assert_eq!(
            fs::read(
                workspace
                    .git_interlock_hooks_dir()
                    .join(".developer-disabled"),
            )
            .required("read preserved developer bypass"),
            b"explicit bypass"
        );
    }

    #[test]
    fn healthy_use_validates_existing_provenance_and_dispatch_ownership() {
        for damage in ["malformed", "token", "pointer", "directory"] {
            let repository = TestRepository::new();
            install_git_interlock(&repository.root).required("install authenticated hooks");
            let workspace = WorkspacePaths::from_repo_root(&repository.root);
            let path = workspace.git_interlock_meta_path();
            let original = fs::read(&path).required("capture authentic record");
            match damage {
                "malformed" => fs::write(&path, b"{malformed").required("damage record"),
                "token" => {
                    let mut value: serde_json::Value =
                        serde_json::from_slice(&original).required("parse authentic record");
                    value["restorationToken"] = serde_json::json!("tampered");
                    fs::write(
                        &path,
                        serde_json::to_vec(&value).required("serialize tampered record"),
                    )
                    .required("write tampered record");
                }
                "pointer" => fs::write(
                    workspace.git_interlock_hooks_dir().join("prior.path"),
                    b"redirected-hooks\n",
                )
                .required("redirect dispatch pointer"),
                _ => {
                    fs::remove_file(&path).required("remove record");
                    fs::create_dir(&path).required("replace record with directory");
                }
            }
            assert!(ensure_git_interlock(&repository.root).is_err(), "{damage}");
            if damage == "directory" {
                fs::remove_dir(&path).required("remove invalid directory");
            }
            if damage == "pointer" {
                fs::remove_file(workspace.git_interlock_hooks_dir().join("prior.path"))
                    .required("restore original no-prior dispatch");
            }
            fs::write(&path, &original).required("restore authentic record");
            assert_eq!(
                ensure_git_interlock(&repository.root)
                    .required("reuse restored authenticated installation")
                    .status,
                GitInterlockStatus::Healthy
            );
            assert_eq!(
                fs::read(&path).required("read retained authentic record"),
                original
            );
        }
    }

    fn legacy_hook_metadata(root: &Path, prior: &str) -> serde_json::Value {
        let managed = WorkspacePaths::from_repo_root(root).git_interlock_hooks_dir();
        serde_json::json!({
            "version": 1,
            "priorHooksPath": prior,
            "resolvedHooksPath": slash_path(&root.join(prior)),
            "scope": "install-adopt-prior-hooks",
            "generation": 1,
            "capturedAt": "2026-10-07T00:00:00Z",
            "currentConfig": slash_path(&managed),
            "restorationToken": "",
        })
    }

    fn sign_legacy_hook_metadata(metadata: &mut serde_json::Value) {
        let generation = metadata["generation"].to_string();
        let values = [
            metadata["priorHooksPath"]
                .as_str()
                .required("legacy prior path"),
            metadata["resolvedHooksPath"]
                .as_str()
                .required("legacy resolved path"),
            metadata["scope"].as_str().required("legacy scope"),
            &generation,
            metadata["capturedAt"]
                .as_str()
                .required("legacy capture time"),
            metadata["currentConfig"]
                .as_str()
                .required("legacy current config"),
        ];
        let bytes = Sha256::digest(values.join("\0").as_bytes());
        metadata["restorationToken"] = serde_json::json!(bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>());
    }

    #[test]
    fn legacy_hooks_require_doctor_migration_and_preserve_meaningful_path_spaces() {
        let repository = TestRepository::new();
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let prior = " prior-hooks";
        let prior_dir = repository.root.join(prior);
        fs::create_dir_all(&prior_dir).required("create prior hook directory");
        let hook = prior_dir.join("post-commit");
        fs::write(&hook, "fixture hook\n").required("write prior hook");
        fs::create_dir_all(workspace.git_interlock_hooks_dir())
            .required("create managed directory");
        let mut metadata = legacy_hook_metadata(&repository.root, prior);
        sign_legacy_hook_metadata(&mut metadata);
        let bytes = serde_json::to_vec_pretty(&metadata).required("serialize legacy metadata");
        fs::write(workspace.git_interlock_meta_path(), &bytes).required("write legacy metadata");
        let native = GitRepository::discover(&repository.root).required("discover fixture");
        native
            .set_local_config_value("core.hooksPath", prior)
            .required("configure prior hooks");

        let install_err = install_git_interlock(&repository.root)
            .required_err("normal install must reject legacy provenance");
        assert!(install_err.to_string().contains("sd doctor fix"));
        let lifecycle_err =
            crate::hook_protocol::lifecycle_hook_path(&repository.root, "post-commit")
                .required_err("lifecycle hook path must reject legacy provenance");
        assert!(lifecycle_err.contains("sd doctor fix"));
        assert_eq!(
            fs::read(workspace.git_interlock_meta_path()).required("read preserved legacy bytes"),
            bytes
        );

        let legacy = inspect_legacy_interlock_for_doctor(&repository.root)
            .required("doctor detects legacy provenance");
        assert!(legacy.legacy_provenance);
        let actions = migrate_legacy_interlock_for_doctor(&repository.root)
            .required("doctor migrates legacy provenance");
        assert!(!actions.is_empty());

        install_git_interlock(&repository.root).required("adopt migrated spaced path");
        assert_eq!(
            crate::hook_protocol::lifecycle_hook_path(&repository.root, "post-commit")
                .required("resolve migrated hook"),
            Some(hook),
        );
        uninstall_git_interlock(&repository.root).required("restore spaced prior path");
        assert_eq!(
            native
                .local_config_value("core.hooksPath")
                .required("read restored hooks"),
            Some(prior.to_owned()),
        );
    }

    #[test]
    fn native_provenance_prior_paths_preserve_meaningful_spaces() {
        let repository = TestRepository::new();
        install_git_interlock(&repository.root).required("capture native provenance");
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let mut metadata =
            crate::interlock_meta::read_interlock_meta(&workspace.git_interlock_meta_path())
                .required("read native provenance");
        metadata.prior_hooks_path = " prior-hooks ".to_owned();
        metadata.restoration_token = restoration_token(
            &metadata.prior_hooks_path,
            &metadata.resolved_managed_path,
            &metadata.scope,
            metadata.generation,
            &metadata.captured_at,
            &metadata.current_config,
        );
        assert!(valid_metadata(
            &metadata,
            &repository.root,
            &workspace.git_interlock_hooks_dir(),
        ));
        assert_eq!(
            provenance_prior_path(&metadata, &repository.root),
            repository.root.join(" prior-hooks "),
        );
    }

    #[test]
    fn native_hook_resolution_reports_self_referential_prior_hooks() {
        let repository = TestRepository::new();
        install_git_interlock(&repository.root).required("install cycle fixture interlock");
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let mut metadata = read_interlock_provenance(&workspace.git_interlock_meta_path())
            .required("read cycle fixture provenance");
        metadata.prior_hooks_path = slash_path(&workspace.git_interlock_hooks_dir());
        metadata.restoration_token = restoration_token(
            &metadata.prior_hooks_path,
            &metadata.resolved_managed_path,
            &metadata.scope,
            metadata.generation,
            &metadata.captured_at,
            &metadata.current_config,
        );
        write_interlock_meta(&workspace.git_interlock_meta_path(), &metadata)
            .required("write authenticated cycle fixture");
        fs::write(
            workspace.git_interlock_hooks_dir().join("prior.path"),
            format!("{}\n", metadata.prior_hooks_path),
        )
        .required("write authenticated cycle pointer");
        let result = crate::hook_protocol::run_guard_hook_result(
            &repository.root,
            "pre-commit",
            Vec::<String>::new(),
            Vec::new(),
        )
        .required("cycle error result");
        assert_eq!(
            result.outcome,
            crate::hook_protocol::HookOutcome::SpawnError
        );
        assert!(
            result
                .error
                .as_deref()
                .is_some_and(|error| error.contains("cyclic Git interlock")),
            "expected authenticated cycle detection, got {:?}",
            result.error
        );
    }

    #[test]
    fn native_hook_provenance_accepts_repository_root_separator_variants() {
        let repository = TestRepository::new();
        let hooks = repository.root.join(".git").join("hooks");
        fs::create_dir_all(&hooks).required("create native hooks directory");
        let hook = hooks.join("post-commit");
        fs::write(&hook, "fixture hook\n").required("write native lifecycle hook");
        install_git_interlock(&repository.root).required("capture native provenance");
        let alternate_root = PathBuf::from(format!(
            "{}{sep}",
            repository.root.display(),
            sep = std::path::MAIN_SEPARATOR
        ));
        let resolved = crate::hook_protocol::lifecycle_hook_path(&alternate_root, "post-commit")
            .required("resolve native provenance with trailing root separator")
            .required("expected resolved post-commit hook path");
        assert!(
            paths_equal(&resolved, &hook),
            "resolved hook path mismatch: observed={}, expected={}",
            resolved.display(),
            hook.display()
        );
    }

    fn moved_managed_repository() -> TestRepository {
        let mut repository = TestRepository::new();
        let prior = repository.root.join("prior hooks");
        fs::create_dir(&prior).required("create prior hooks");
        set_effective_hooks_path(&repository.root, "prior hooks").required("configure prior hooks");
        install_git_interlock(&repository.root).required("install provenance before moving");
        let moved = repository.root.with_extension("moved");
        fs::rename(&repository.root, &moved).required("move adopted repository");
        repository.root = moved;
        repository
    }

    #[test]
    fn moved_hook_relocation_preserves_state_on_authentication_or_guard_failure() {
        for case in ["token", "pointer", "guard", "disabled"] {
            let repository = moved_managed_repository();
            let workspace = WorkspacePaths::from_repo_root(&repository.root);
            match case {
                "token" => {
                    let mut metadata = crate::interlock_meta::read_interlock_meta(
                        &workspace.git_interlock_meta_path(),
                    )
                    .required("read captured metadata");
                    metadata.restoration_token = "invalid token".to_owned();
                    write_interlock_meta(&workspace.git_interlock_meta_path(), &metadata)
                        .required("corrupt captured token");
                }
                "pointer" => fs::write(
                    workspace.git_interlock_hooks_dir().join("prior.path"),
                    "different prior hooks\n",
                )
                .required("change captured prior pointer"),
                "guard" => fs::write(
                    workspace.git_interlock_hooks_dir().join("pre-commit"),
                    "changed guard\n",
                )
                .required("change managed guard"),
                "disabled" => fs::write(
                    workspace
                        .git_interlock_hooks_dir()
                        .join(".developer-disabled"),
                    "developer choice\n",
                )
                .required("disable managed hooks"),
                _ => unreachable!("known fixture case"),
            }
            let paths = [
                workspace.git_interlock_meta_path(),
                workspace.git_interlock_hooks_dir().join("prior.path"),
                repository.root.join(".git").join("config"),
                workspace.git_interlock_hooks_dir().join("pre-commit"),
            ];
            let before = paths
                .each_ref()
                .map(|path| fs::read(path).required("capture hook state"));
            let result = relocate_git_interlock(&repository.root);
            if case == "token" {
                assert!(!result.required("leave unauthenticated provenance for diagnosis"));
            } else {
                let expected = match case {
                    "pointer" => "managed prior-hook pointer does not match",
                    "guard" => "managed guard is not intact for relocation",
                    "disabled" => "developer-disabled hooks cannot be relocated",
                    _ => unreachable!("known refusal case"),
                };
                let error = result.unwrap_err().to_string();
                assert!(error.contains(expected), "{case}: {error}");
            }
            assert_eq!(
                paths
                    .each_ref()
                    .map(|path| fs::read(path).required("read retained hook state")),
                before,
                "{case}",
            );
        }
    }

    #[test]
    fn moved_hook_relocation_restores_provenance_when_git_configuration_is_locked() {
        let repository = moved_managed_repository();
        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let paths = [
            workspace.git_interlock_meta_path(),
            workspace.git_interlock_hooks_dir().join("prior.path"),
            repository.root.join(".git").join("config"),
        ];
        let before = paths
            .each_ref()
            .map(|path| fs::read(path).required("capture hook state"));
        fs::write(repository.root.join(".git").join("config.lock"), b"")
            .required("hold Git config writer lock");
        let error = relocate_git_interlock(&repository.root).unwrap_err();
        assert!(error.to_string().contains("lock"), "{error}");
        assert_eq!(
            paths
                .each_ref()
                .map(|path| fs::read(path).required("read restored hook state")),
            before,
        );
    }

    #[test]
    fn invalid_hook_provenance_retains_managed_config_and_reports_hook_failure() {
        for case in [
            "token",
            "prior-binding",
            "managed-binding",
            "native-root",
            "malformed",
        ] {
            let repository = TestRepository::new();
            let workspace = WorkspacePaths::from_repo_root(&repository.root);
            let managed = workspace.git_interlock_hooks_dir();
            fs::create_dir_all(&managed).required("create managed directory");
            let mut metadata = legacy_hook_metadata(&repository.root, "prior-hooks");
            match case {
                "prior-binding" => {
                    metadata["resolvedHooksPath"] =
                        serde_json::json!(slash_path(&repository.root.join("other-hooks")))
                }
                "managed-binding" => {
                    metadata["currentConfig"] =
                        serde_json::json!(slash_path(&repository.root.join("other-managed-hooks")))
                }
                "native-root" => metadata["repositoryRoot"] = serde_json::json!(repository.root),
                _ => {}
            }
            sign_legacy_hook_metadata(&mut metadata);
            if case == "token" {
                metadata["restorationToken"] = serde_json::json!("tampered");
            }
            let bytes = if case == "malformed" {
                b"{malformed".to_vec()
            } else {
                serde_json::to_vec(&metadata).required("serialize invalid metadata")
            };
            fs::write(workspace.git_interlock_meta_path(), &bytes)
                .required("write invalid metadata");
            let native = GitRepository::discover(&repository.root).required("discover fixture");
            let configured = slash_path(&managed);
            native
                .set_local_config_value("core.hooksPath", &configured)
                .required("configure managed hooks");
            let result =
                uninstall_git_interlock(&repository.root).required("retain managed hook path");
            assert_eq!(
                result.retained_configured_hooks_path,
                Some(PathBuf::from(&configured)),
                "{case}"
            );
            assert_eq!(
                native
                    .local_config_value("core.hooksPath")
                    .required("read retained config"),
                Some(configured),
                "{case}",
            );
            for result in [
                crate::hook_protocol::run_guard_hook_result(
                    &repository.root,
                    "pre-commit",
                    Vec::<String>::new(),
                    Vec::new(),
                ),
                crate::hook_protocol::run_lifecycle_hook(
                    &repository.root,
                    "post-commit",
                    Vec::<String>::new(),
                    false,
                    false,
                ),
            ] {
                let result = result.required("report invalid hook provenance");
                assert_eq!(
                    result.outcome,
                    crate::hook_protocol::HookOutcome::SpawnError,
                    "{case}"
                );
                assert!(
                    result.error.as_ref().is_some_and(|error| !error.is_empty()),
                    "{case}"
                );
            }
            assert_eq!(
                fs::read(workspace.git_interlock_meta_path()).required("read preserved metadata"),
                bytes,
                "{case}"
            );
        }
    }

    pub(crate) fn inspect_git_interlock_reports_healthy_managed_hooks() {
        let repository = TestRepository::new();

        let installed = install_git_interlock(&repository.root).required("install git interlock");
        assert_eq!(installed.status, GitInterlockStatus::Healthy);
        assert!(installed.healthy);
        assert!(installed.is_managed);
        assert_eq!(installed.missing_hooks, Vec::<String>::new());
        assert_eq!(installed.stale_hooks, Vec::<String>::new());
        assert!(installed
            .hooks
            .iter()
            .all(|hook| hook.exists && hook.matches));

        let inspected = inspect_git_interlock(&repository.root).required("inspect git interlock");
        assert_eq!(inspected, installed);
    }

    pub(crate) fn inspect_git_interlock_reports_and_repairs_drift() {
        let repository = TestRepository::new();
        let installed =
            install_git_interlock(&repository.root).required("install initial git interlock");
        let mut config = Repository::open(&repository.root)
            .required("open drift test repository")
            .config()
            .required("open drift test config");
        config
            .set_str("core.hooksPath", "custom-hooks")
            .required("steal git hooks path");

        let stolen = inspect_git_interlock(&repository.root).required("inspect stolen hooks path");
        assert_eq!(stolen.status, GitInterlockStatus::UserOwnedHooksPath);
        assert!(!stolen.healthy);
        assert_eq!(
            stolen.configured_hooks_path,
            Some(PathBuf::from("custom-hooks"))
        );

        let repaired = install_git_interlock(&repository.root).required("repair stolen hooks path");
        assert_eq!(repaired.status, GitInterlockStatus::Healthy);
        assert!(repaired.healthy);
        assert_eq!(repaired.hooks_dir, installed.hooks_dir);

        fs::remove_file(repaired.hooks_dir.join("pre-push"))
            .required("remove managed hook for drift test");
        let missing = inspect_git_interlock(&repository.root).required("inspect missing hook");
        assert_eq!(missing.status, GitInterlockStatus::MissingStaleManagedHooks);
        assert_eq!(missing.missing_hooks, vec!["pre-push".to_owned()]);

        let restored =
            install_git_interlock(&repository.root).required("restore missing managed hook");
        assert_eq!(restored.status, GitInterlockStatus::Healthy);
        assert!(restored
            .hooks
            .iter()
            .all(|hook| hook.exists && hook.matches));
    }

    pub(crate) fn developer_git_interlock_bypass_is_explicit_and_reversible() {
        let repository = TestRepository::new();
        install_git_interlock(&repository.root).required("install bypass test interlock");

        let disabled = disable_developer_git_interlock(&repository.root, "local hook debugging")
            .required("disable developer git interlock");
        assert!(disabled.disabled);
        assert_eq!(disabled.reason.as_deref(), Some("local hook debugging"));
        let inspection =
            inspect_git_interlock(&repository.root).required("inspect disabled interlock");
        assert_eq!(inspection.status, GitInterlockStatus::DeveloperDisabled);
        assert!(inspection.developer_disabled);
        assert_eq!(
            inspection.developer_disabled_reason.as_deref(),
            Some("local hook debugging")
        );

        let enabled =
            enable_developer_git_interlock(&repository.root).required("enable developer interlock");
        assert!(!enabled.disabled);
        let restored =
            inspect_git_interlock(&repository.root).required("inspect restored interlock");
        assert_eq!(restored.status, GitInterlockStatus::Healthy);
        assert!(!restored.developer_disabled);
    }

    fn run_git(root: &Path, args: &[&str]) -> crate::owned_process::ProcessOutput {
        let mut owned_args = vec![
            "-c".to_owned(),
            "user.name=Soda Test".to_owned(),
            "-c".to_owned(),
            "user.email=soda-test@example.invalid".to_owned(),
        ];
        owned_args.extend(args.iter().map(|arg| (*arg).to_owned()));
        crate::owned_process::run_process(
            OsStr::new("git"),
            &owned_args,
            root,
            crate::owned_process::DEFAULT_TIMEOUT,
            false,
        )
    }

    #[test]
    fn managed_hooks_block_raw_git_commit_and_push_with_command_guidance() {
        let repository = TestRepository::new();
        let git_repository = Repository::open(&repository.root).required("open raw git repository");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create raw git test signature");
        let tree = git_repository
            .treebuilder(None)
            .required("create raw git test tree builder")
            .write()
            .required("write raw git test tree");
        git_repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "raw git guard base",
                &git_repository
                    .find_tree(tree)
                    .required("find raw git test tree"),
                &[],
            )
            .required("create raw git guard base commit");

        let remote_root = repository
            .root
            .parent()
            .required("find raw git test parent")
            .join("soda-interlock-raw-git-remote");
        let remote = Repository::init_bare(&remote_root).required("initialize raw git remote");
        git_repository
            .remote(
                "origin",
                remote_root.to_str().required("render raw git remote path"),
            )
            .required("configure raw git remote");
        install_git_interlock(&repository.root).required("install raw git guard interlock");

        let commit = run_git(
            &repository.root,
            &["commit", "--allow-empty", "-m", "blocked"],
        );
        let commit_output = format!(
            "{}{}",
            String::from_utf8_lossy(&commit.stdout),
            String::from_utf8_lossy(&commit.stderr)
        );
        assert_ne!(commit.status, 0);
        assert!(
            commit_output.contains("raw git commit blocked"),
            "{commit_output}"
        );
        assert_eq!(
            git_repository
                .head()
                .required("read raw git head")
                .peel_to_commit()
                .required("read raw git commit")
                .message(),
            Ok("raw git guard base")
        );

        let disabled = disable_developer_git_interlock(&repository.root, "raw git debugging")
            .required("disable raw git interlock for bypass");
        assert!(disabled.disabled);
        assert_eq!(disabled.reason.as_deref(), Some("raw git debugging"));
        let bypassed_commit = run_git(
            &repository.root,
            &["commit", "--allow-empty", "-m", "bypassed"],
        );
        assert!(
            bypassed_commit.status == 0,
            "{}{}",
            String::from_utf8_lossy(&bypassed_commit.stdout),
            String::from_utf8_lossy(&bypassed_commit.stderr)
        );
        enable_developer_git_interlock(&repository.root).required("re-enable raw git interlock");

        let push = run_git(
            &repository.root,
            &["push", "origin", "HEAD:refs/heads/main"],
        );
        let push_output = format!(
            "{}{}",
            String::from_utf8_lossy(&push.stdout),
            String::from_utf8_lossy(&push.stderr)
        );
        assert_ne!(push.status, 0);
        assert!(
            push_output.contains("raw git push blocked"),
            "{push_output}"
        );
        assert!(remote.find_reference("refs/heads/main").is_err());

        disable_developer_git_interlock(&repository.root, "raw git push debugging")
            .required("disable raw git interlock for push bypass");
        let bypassed_push = run_git(
            &repository.root,
            &["push", "origin", "HEAD:refs/heads/main"],
        );
        assert!(
            bypassed_push.status == 0,
            "{}{}",
            String::from_utf8_lossy(&bypassed_push.stdout),
            String::from_utf8_lossy(&bypassed_push.stderr)
        );
        enable_developer_git_interlock(&repository.root)
            .required("restore raw git interlock after push bypass");

        fs::remove_dir_all(remote_root).required("remove raw git remote");
    }
}

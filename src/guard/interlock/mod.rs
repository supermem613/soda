use std::fmt;
use std::fs;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};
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
        "hook_name=$(basename \"$hook_path\")",
        "prior_dir_file=\"$hook_dir/prior.path\"",
        "prior_hook_path=",
        "if [ -f \"$prior_dir_file\" ]; then",
        "  IFS= read -r prior_dir < \"$prior_dir_file\" || true",
        "  prior_hook_path=\"$prior_dir/$hook_name\"",
        "fi",
        "",
        "case \":${SODA_GIT_INTERLOCK_DISPATCHING-}:\" in",
        "  *\":$hook_name:\"*) ",
        "    echo 'soda: managed hook recursion detected' >&2",
        "    exit 1",
        "    ;;",
        "esac",
        "",
        "if [ \"${SODA_GIT_INTERLOCK_ALLOW-}\" = \"1\" ] || [ \"$(git config --bool --get soda.gitInterlock.allow 2>/dev/null)\" = \"true\" ]; then",
        "  if [ -n \"$prior_hook_path\" ] && [ -f \"$prior_hook_path\" ]; then",
        "    prev_dispatching=\"${SODA_GIT_INTERLOCK_DISPATCHING-}\"",
        "    trap 'status=$?; trap - EXIT HUP INT TERM; SODA_GIT_INTERLOCK_DISPATCHING=\"$prev_dispatching\"; export SODA_GIT_INTERLOCK_DISPATCHING; exit \"$status\"' EXIT HUP INT TERM",
        "    SODA_GIT_INTERLOCK_DISPATCHING=\"${prev_dispatching}:$hook_name\"",
        "    export SODA_GIT_INTERLOCK_DISPATCHING",
        "    \"$prior_hook_path\" \"$@\"",
        "    exit $?",
        "  fi",
        "  exit 0",
        "fi",
        "",
        "if [ -f \"$hook_dir/.developer-disabled\" ] || [ -f \"$hook_dir/../.developer-disabled\" ]; then",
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

fn legacy_flat_hook_body(blocked_verb: &str, guidance: &str) -> String {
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

fn legacy_v1_old_flat_hook_body(blocked_verb: &str, guidance: &str) -> String {
    [
        "#!/bin/sh",
        "",
        "hook_dir=$(CDPATH= cd -- \"$(dirname \"$0\")\" && pwd)",
        "hook_path=$0",
        "prior_hook_path=\"$hook_path.old\"",
        "guard_path=\"$hook_dir/.dispatching-$(basename \"$hook_path\")\"",
        "",
        "if [ -f \"$guard_path\" ]; then",
        "  echo 'soda: managed hook recursion detected' >&2",
        "  exit 1",
        "fi",
        "",
        "if [ \"$(git config --bool --get soda.gitInterlock.allow 2>/dev/null)\" = \"true\" ]; then",
        "  if [ -f \"$prior_hook_path\" ]; then",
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

pub(crate) fn is_generation_dir_name(name: &str) -> bool {
    let has_prefix = if cfg!(windows) {
        name.get(..4)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("gen-"))
    } else {
        name.starts_with("gen-")
    };
    has_prefix
        && name.len() > 4
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub(crate) fn is_managed_hooks_path_for(candidate: &Path, managed_root: &Path) -> bool {
    let managed_roots = [
        normalize_path(managed_root),
        crate::workspace_paths::canonical_existing_path(managed_root),
    ];
    let candidates = [
        normalize_path(candidate),
        crate::workspace_paths::canonical_existing_path(candidate),
    ];
    candidates.iter().any(|path| {
        managed_roots.iter().any(|root| {
            if paths_equal(path, root) {
                return true;
            }
            path.parent()
                .is_some_and(|parent| paths_equal(parent, root))
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_generation_dir_name)
        })
    })
}

pub(super) fn raw_configured_path(
    repository_root: &Path,
    configured: &Path,
) -> Result<PathBuf, GitInterlockError> {
    let text = configured.to_string_lossy();
    if text == "~" {
        return crate::config::platform_home_dir().map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not resolve home directory for core.hooksPath `{text}`: {error}"
            ))
        });
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        let home_dir = crate::config::platform_home_dir().map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not resolve home directory for core.hooksPath `{text}`: {error}"
            ))
        })?;
        return Ok(home_dir.join(rest));
    }
    if text.starts_with('~') {
        return Err(GitInterlockError::Invalid(format!(
            "cannot resolve tilde core.hooksPath `{text}`"
        )));
    }
    if configured.is_absolute() {
        Ok(configured.to_path_buf())
    } else {
        Ok(repository_root.join(configured))
    }
}

pub(crate) fn is_configured_managed_hooks_path(
    repository_root: &Path,
    configured: &Path,
    managed_root: &Path,
) -> Result<bool, GitInterlockError> {
    if is_null_hooks_path(&configured.to_string_lossy()) {
        return Ok(false);
    }
    let raw = raw_configured_path(repository_root, configured)?;
    let managed_canonical = crate::workspace_paths::try_canonical_existing_path(managed_root)
        .map_err(|source| io_error(managed_root, source))?;
    let candidate_canonical = crate::workspace_paths::try_canonical_existing_path(&raw)
        .map_err(|source| io_error(&raw, source))?;
    let managed_roots = [normalize_path(managed_root), managed_canonical];
    let candidates = [normalize_path(&raw), candidate_canonical];
    Ok(candidates.iter().any(|path| {
        managed_roots.iter().any(|root| {
            if paths_equal(path, root) {
                return true;
            }
            path.parent()
                .is_some_and(|parent| paths_equal(parent, root))
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(is_generation_dir_name)
        })
    }))
}

pub(crate) fn is_configured_path_within(
    repository_root: &Path,
    configured: &Path,
    ancestor_root: &Path,
) -> Result<bool, GitInterlockError> {
    if is_null_hooks_path(&configured.to_string_lossy()) {
        return Ok(false);
    }
    let raw = raw_configured_path(repository_root, configured)?;
    let resolved_lexical = normalize_path(&raw);
    let resolved_canonical = crate::workspace_paths::try_canonical_existing_path(&raw)
        .map_err(|source| io_error(&raw, source))?;
    let ancestor_canonical = crate::workspace_paths::try_canonical_existing_path(ancestor_root)
        .map_err(|source| io_error(ancestor_root, source))?;
    let ancestor_roots = [normalize_path(ancestor_root), ancestor_canonical];
    Ok(resolved_lexical
        .ancestors()
        .chain(resolved_canonical.ancestors())
        .any(|ancestor| {
            ancestor_roots
                .iter()
                .any(|root| paths_equal(ancestor, root))
        }))
}

fn resolve_git_include_path(
    config_path: &Path,
    raw: &str,
) -> Result<Option<PathBuf>, GitInterlockError> {
    if raw.is_empty() {
        return Ok(None);
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        let home_dir = crate::config::platform_home_dir().map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not resolve home directory for Git include {raw} in {}: {error}",
                config_path.display()
            ))
        })?;
        return Ok(Some(home_dir.join(rest)));
    }
    if raw.starts_with('~') {
        return Err(GitInterlockError::Invalid(format!(
            "cannot resolve tilde Git include path {raw} in {}",
            config_path.display()
        )));
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        Ok(Some(path.to_path_buf()))
    } else {
        Ok(config_path.parent().map(|parent| parent.join(path)))
    }
}

fn collect_config_file_hooks_paths(
    config_path: &Path,
    skip_last_direct_hooks_path: bool,
    visited: &mut std::collections::HashSet<PathBuf>,
    out: &mut Vec<String>,
) -> Result<(), GitInterlockError> {
    let canonical = crate::workspace_paths::try_canonical_existing_path(config_path)
        .map_err(|source| io_error(config_path, source))?;
    if !visited.insert(canonical) {
        return Ok(());
    }
    match fs::metadata(config_path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error(config_path, error)),
    }
    let config = git2::Config::open(config_path).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read Git config {}: {error}",
            config_path.display()
        ))
    })?;
    let mut entries = config.entries(None).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read entries from Git config {}: {error}",
            config_path.display()
        ))
    })?;
    let mut direct_values = Vec::new();
    let mut nested_includes = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not read entry from Git config {}: {error}",
                config_path.display()
            ))
        })?;
        let name = entry.name().map_err(|error| {
            GitInterlockError::Invalid(format!(
                "could not read entry name from Git config {}: {error}",
                config_path.display()
            ))
        })?;
        let lower = name.to_ascii_lowercase();
        if lower == "core.hookspath" {
            let value = entry.value().map_err(|error| {
                GitInterlockError::Invalid(format!(
                    "could not read core.hooksPath value from {}: {error}",
                    config_path.display()
                ))
            })?;
            if !value.is_empty() {
                direct_values.push(value.to_owned());
            }
        } else if lower == "include.path"
            || (lower.starts_with("includeif.") && lower.ends_with(".path"))
        {
            let value = entry.value().map_err(|error| {
                GitInterlockError::Invalid(format!(
                    "could not read include path value from {}: {error}",
                    config_path.display()
                ))
            })?;
            if let Some(target) = resolve_git_include_path(config_path, value)? {
                nested_includes.push(target);
            }
        }
    }
    if skip_last_direct_hooks_path {
        let _ = direct_values.pop();
    }
    out.extend(direct_values);
    for include_path in nested_includes {
        collect_config_file_hooks_paths(&include_path, false, visited, out)?;
    }
    Ok(())
}

fn read_worktree_config_hooks_paths(
    common_git_dir: &Path,
    git_dir: &Path,
) -> Result<Vec<String>, GitInterlockError> {
    let common_config_path = common_git_dir.join("config");
    let common_config = git2::Config::open(&common_config_path).map_err(|error| {
        GitInterlockError::Invalid(format!(
            "could not read Git config {}: {error}",
            common_config_path.display()
        ))
    })?;
    let enabled = match common_config.get_bool("extensions.worktreeConfig") {
        Ok(enabled) => enabled,
        Err(error) if error.code() == git2::ErrorCode::NotFound => false,
        Err(error) => {
            return Err(GitInterlockError::Invalid(format!(
                "could not read extensions.worktreeConfig in {}: {error}",
                common_config_path.display()
            )));
        }
    };
    if !enabled {
        return Ok(Vec::new());
    }
    let worktree_config_path = git_dir.join("config.worktree");
    let mut visited = std::collections::HashSet::new();
    let mut values = Vec::new();
    collect_config_file_hooks_paths(&worktree_config_path, false, &mut visited, &mut values)?;
    Ok(values)
}

fn configured_hooks_paths_with_local_override(
    repository: &GitRepository,
    repository_root: &Path,
    skip_last_direct_local: bool,
    replacement_local_value: Option<&str>,
) -> Result<Vec<(PathBuf, PathBuf)>, GitInterlockError> {
    let mut configured = Vec::new();
    let mut shared_values = Vec::new();
    if !skip_last_direct_local {
        if let Some(value) = repository
            .local_config_value("core.hooksPath")?
            .filter(|value| !value.is_empty())
        {
            shared_values.push(value);
        }
        if let Some(value) = repository
            .config_value("core.hooksPath")?
            .filter(|value| !value.is_empty())
        {
            shared_values.push(value);
        }
    } else if let Some(value) = replacement_local_value.filter(|value| !value.is_empty()) {
        shared_values.push(value.to_owned());
    }
    let common_git_dir = &repository.info().common_git_dir;
    // WHY: libgit2 skips some Git includeIf predicates (such as hasconfig:remote.*.url:*),
    // so scan raw config files and their include targets directly to fail closed.
    let mut visited = std::collections::HashSet::new();
    for config_file in [
        git2::Config::find_system().ok(),
        git2::Config::find_xdg().ok(),
        git2::Config::find_global().ok(),
    ]
    .into_iter()
    .flatten()
    {
        collect_config_file_hooks_paths(&config_file, false, &mut visited, &mut shared_values)?;
    }
    collect_config_file_hooks_paths(
        &common_git_dir.join("config"),
        skip_last_direct_local,
        &mut visited,
        &mut shared_values,
    )?;
    for value in &shared_values {
        configured.push((repository_root.to_path_buf(), PathBuf::from(value)));
    }
    for value in read_worktree_config_hooks_paths(common_git_dir, &repository.info().git_dir)? {
        configured.push((repository_root.to_path_buf(), PathBuf::from(value)));
    }
    for worktree in repository.list_worktrees()? {
        // WHY: Relative shared core.hooksPath values (for example `../.sd/git-hooks`)
        // resolve relative to every linked worktree root as well as the invoking root.
        for value in &shared_values {
            configured.push((worktree.path.clone(), PathBuf::from(value)));
        }
        let wt_repo = GitRepository::open(&worktree.path)?;
        if !skip_last_direct_local {
            if let Some(value) = wt_repo
                .config_value("core.hooksPath")?
                .filter(|value| !value.is_empty())
            {
                configured.push((worktree.path.clone(), PathBuf::from(value)));
            }
        }
        for value in read_worktree_config_hooks_paths(common_git_dir, &wt_repo.info().git_dir)? {
            configured.push((worktree.path.clone(), PathBuf::from(value)));
        }
    }
    Ok(configured)
}

pub(crate) fn configured_hooks_paths_for_repository(
    repository: &GitRepository,
    repository_root: &Path,
) -> Result<Vec<(PathBuf, PathBuf)>, GitInterlockError> {
    let _sample = crate::perf::sample("hook:inspect-interlock");
    configured_hooks_paths_with_local_override(repository, repository_root, false, None)
}

pub(crate) fn preflight_uninit_hooks_paths(
    repository: &GitRepository,
    repository_root: &Path,
) -> Result<Vec<(PathBuf, PathBuf)>, GitInterlockError> {
    let _sample = crate::perf::sample("hook:inspect-interlock");
    let workspace = WorkspacePaths::from_repo_root(repository_root);
    let managed_path = absolute_path(&workspace.git_interlock_hooks_dir())?;
    let local_hooks_path = repository
        .local_config_value("core.hooksPath")?
        .filter(|value| !value.is_empty());
    let configured_managed = match local_hooks_path.as_deref() {
        Some(value) => {
            is_configured_managed_hooks_path(repository_root, Path::new(value), &managed_path)?
        }
        None => false,
    };
    let (skip_last_direct_local, replacement_local) = if configured_managed {
        let metadata_path = workspace.git_interlock_meta_path();
        match read_interlock_provenance(&metadata_path) {
            Ok(metadata) if valid_provenance(&metadata, repository_root, &managed_path) => {
                let replacement =
                    (!metadata.prior_hooks_path.is_empty()).then_some(metadata.prior_hooks_path);
                (true, replacement)
            }
            Ok(_) | Err(SidecarError::Read { .. }) | Err(SidecarError::Parse { .. }) => {
                (false, None)
            }
            Err(error) => return Err(error.into()),
        }
    } else {
        (false, None)
    };
    configured_hooks_paths_with_local_override(
        repository,
        repository_root,
        skip_last_direct_local,
        replacement_local.as_deref(),
    )
}

pub(crate) fn managed_hooks_owner(path: &Path) -> Option<PathBuf> {
    let path = normalize_path(path);
    if path.file_name().is_some_and(|name| name == "git-hooks")
        && path
            .parent()
            .is_some_and(|parent| parent.file_name().is_some_and(|name| name == ".sd"))
    {
        return path.parent().and_then(Path::parent).map(Path::to_path_buf);
    }
    if path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_generation_dir_name)
        && path
            .parent()
            .is_some_and(|parent| parent.file_name().is_some_and(|name| name == "git-hooks"))
        && path
            .parent()
            .and_then(Path::parent)
            .is_some_and(|grand| grand.file_name().is_some_and(|name| name == ".sd"))
    {
        return path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .map(Path::to_path_buf);
    }
    None
}

pub(crate) fn has_managed_dispatcher(hooks_root: &Path) -> bool {
    if REQUIRED_HOOKS
        .iter()
        .any(|(name, _, _)| hooks_root.join(name).exists())
        || hooks_root.join("prior.path").exists()
    {
        return true;
    }
    let Ok(entries) = fs::read_dir(hooks_root) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !is_generation_dir_name(name) {
            continue;
        }
        let gen_dir = entry.path();
        if !gen_dir.is_dir() {
            continue;
        }
        if REQUIRED_HOOKS
            .iter()
            .any(|(hook, _, _)| gen_dir.join(hook).exists())
            || gen_dir.join("prior.path").exists()
        {
            return true;
        }
    }
    false
}

pub(crate) fn active_managed_hooks_path(repo_root: &Path) -> PathBuf {
    let workspace = WorkspacePaths::from_repo_root(repo_root);
    let managed_root = absolute_path_without_io(&workspace.git_interlock_hooks_dir());
    if let Ok(metadata) = read_interlock_provenance(&workspace.git_interlock_meta_path()) {
        if valid_metadata(&metadata, repo_root, &managed_root) {
            return normalize_path(&metadata.resolved_managed_path);
        }
    }
    managed_root
}

pub fn inspect_git_interlock<P: AsRef<Path>>(
    repository_root: P,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let (repository, root) = open_repository(repository_root.as_ref())?;
    inspect_repository(&repository, &root)
}

pub(crate) fn inspect_git_interlock_for_repository(
    repository: &GitRepository,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let root = repository
        .info()
        .worktree
        .clone()
        .ok_or_else(|| GitInterlockError::Invalid("repository has no worktree".to_owned()))?;
    inspect_repository(repository, &absolute_path(&root)?)
}

pub(crate) fn capture_managed_hooks_path_for_setup(repo_root: &Path) -> Option<String> {
    match inspect_git_interlock(repo_root) {
        Ok(status) if status.healthy && status.is_managed && !status.developer_disabled => status
            .configured_hooks_path
            .map(|hooks_path| hooks_path.to_string_lossy().into_owned()),
        Ok(_) | Err(_) => None,
    }
}

pub(crate) fn restore_managed_hooks_path_after_setup(
    repo_root: &Path,
    expected_hooks_path: &str,
) -> Result<(), GitInterlockError> {
    let repository = GitRepository::discover(repo_root)?;
    let current = repository.local_config_value("core.hooksPath")?;
    if current.as_deref() != Some(expected_hooks_path) {
        set_effective_hooks_path(repo_root, expected_hooks_path)?;
    }
    Ok(())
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
    let _sample = crate::perf::sample("hook:remove-interlock");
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
    let _sample = crate::perf::sample("hook:install-interlock");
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
    install_git_interlock_with_repository(&GitRepository::discover(repository_root)?)
}

pub(crate) fn install_git_interlock_with_repository(
    repository: &GitRepository,
) -> Result<GitInterlockInspection, GitInterlockError> {
    let root = repository_worktree(repository)?;
    preflight_managed_installation_provenance(&WorkspacePaths::from_repo_root(&root))?;
    with_hook_leases(&root, || {
        install_git_interlock_unlocked_with_repository(repository, &root)
    })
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
    repository: &GitRepository,
) -> Result<LegacyInterlockInspection, GitInterlockError> {
    let root = repository_worktree(repository)?;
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
    let legacy_hooks_dir = legacy_hooks_dir_with_repository(repository, &root)?;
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
                let configured_is_managed = repository
                    .local_config_value("core.hooksPath")?
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .is_some_and(|value| {
                        is_managed_hooks_path_for(
                            &normalize_configured_path(&root, value),
                            &managed,
                        )
                    });
                let resolved_prior = if legacy.prior_hooks_path.is_empty() {
                    None
                } else {
                    Some(resolve_legacy_path(&root, &legacy.prior_hooks_path))
                };
                publish_hook_generation(
                    &root,
                    GenerationPublishSpec {
                        prior_hooks_path: &legacy.prior_hooks_path,
                        resolved_prior_pointer: resolved_prior.as_deref(),
                        scope: &legacy.scope,
                        generation: legacy.generation,
                        captured_at: Some(legacy.captured_at),
                        update_config: configured_is_managed,
                    },
                )?;
                actions.push("migrated legacy git-hooks-meta.json to native provenance".to_owned());
            }
        }

        if let Some(owner_hooks_dir) = legacy_hooks_dir_with_repository(&repository, &root)? {
            let owner_root = managed_hooks_owner(&owner_hooks_dir).ok_or_else(|| {
                GitInterlockError::Invalid("invalid legacy managed hook path".to_owned())
            })?;
            let owner_managed = absolute_path(&owner_hooks_dir)?;
            let configured_hooks_path = repository
                .local_config_value("core.hooksPath")?
                .filter(|value| !value.trim().is_empty());
            let configured_points_to_owner =
                configured_hooks_path.as_deref().is_some_and(|value| {
                    is_managed_hooks_path_for(
                        &normalize_configured_path(&root, value),
                        &owner_managed,
                    )
                });
            let (prior_hooks_path, resolved_prior_pointer) = if configured_points_to_owner {
                (String::new(), None)
            } else {
                match configured_hooks_path.as_deref() {
                    Some(value) if !is_null_hooks_path(value) => {
                        let adopted =
                            resolve_adopted_prior_hooks_path(&repository, &owner_root, value)?;
                        let resolved = resolve_legacy_path(&owner_root, &adopted);
                        // WHY: Owner-resolved absolute path keeps shared_baseline_protection identical across worktrees.
                        (slash_path(&resolved), Some(resolved))
                    }
                    _ => (String::new(), None),
                }
            };
            let mut inheriting_worktrees = Vec::new();
            for worktree in repository.list_worktrees()? {
                let candidate_root = normalize_path(&worktree.path);
                if paths_equal(&candidate_root, &owner_root) {
                    continue;
                }
                if configured_points_to_owner {
                    if let Some(candidate_owner_hooks) =
                        legacy_hooks_dir_with_repository(&repository, &candidate_root)?
                    {
                        if paths_equal(&candidate_owner_hooks, &owner_hooks_dir) {
                            inheriting_worktrees.push(candidate_root);
                        }
                    }
                } else if non_redirected_directory(&candidate_root, false)? {
                    let candidate_workspace = WorkspacePaths::from_repo_root(&candidate_root);
                    if non_redirected_directory(candidate_workspace.root(), true)?
                        && provenance_record_missing(
                            &candidate_workspace.git_interlock_meta_path(),
                        )?
                        && legacy_hook_directory_healthy(
                            &candidate_workspace.git_interlock_hooks_dir(),
                            LegacyHookDirExpectation::Optional,
                        )?
                        .unwrap_or(true)
                    {
                        inheriting_worktrees.push(candidate_root);
                    }
                }
            }
            if !paths_equal(&owner_root, &root)
                && !inheriting_worktrees
                    .iter()
                    .any(|candidate| paths_equal(candidate, &root))
            {
                inheriting_worktrees.push(root.clone());
            }
            let scope = "install-adopt-prior-hooks";
            publish_hook_generation(
                &owner_root,
                GenerationPublishSpec {
                    prior_hooks_path: &prior_hooks_path,
                    resolved_prior_pointer: resolved_prior_pointer.as_deref(),
                    scope,
                    generation: 1,
                    captured_at: None,
                    update_config: true,
                },
            )?;
            for candidate_root in &inheriting_worktrees {
                publish_hook_generation(
                    candidate_root,
                    GenerationPublishSpec {
                        prior_hooks_path: &prior_hooks_path,
                        resolved_prior_pointer: resolved_prior_pointer.as_deref(),
                        scope,
                        generation: 1,
                        captured_at: None,
                        update_config: false,
                    },
                )?;
            }
            actions.push(
                "migrated provenance-less legacy git-hooks directory to native provenance"
                    .to_owned(),
            );
        }

        Ok(actions)
    })
}

fn is_null_hooks_path(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty()
        || trimmed == "/dev/null"
        || trimmed.eq_ignore_ascii_case("nul")
        || trimmed.eq_ignore_ascii_case(r"\\.\nul")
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
    non_redirected_directory(current_workspace.root(), true)?;
    if !provenance_record_missing(&current_workspace.git_interlock_meta_path())? {
        return Ok(None);
    }

    let worktrees = repository.list_worktrees()?;
    if !worktrees
        .iter()
        .any(|worktree| paths_equal(&normalize_path(&worktree.path), current_root))
    {
        return Ok(None);
    }

    let configured = repository
        .local_config_value("core.hooksPath")?
        .filter(|value| !value.trim().is_empty());

    if let Some(configured_value) = configured.as_deref() {
        let configured_path = normalize_configured_path(current_root, configured_value);
        let owners = worktrees
            .iter()
            .filter(|worktree| {
                is_managed_hooks_path_for(
                    &configured_path,
                    &normalize_path(
                        &WorkspacePaths::from_repo_root(&worktree.path).git_interlock_hooks_dir(),
                    ),
                )
            })
            .collect::<Vec<_>>();
        if let [owner] = owners.as_slice() {
            let owner_root = normalize_path(&owner.path);
            let owner_repository = GitRepository::discover(&owner_root)?;
            let owner_repository_root = owner_repository
                .info()
                .worktree
                .as_deref()
                .map(normalize_path)
                .ok_or_else(|| {
                    GitInterlockError::Invalid("repository has no worktree".to_owned())
                })?;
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
            let expectation = if paths_equal(&configured_path, &normalize_path(&owner_hooks_dir)) {
                LegacyHookDirExpectation::FlatOwner
            } else {
                LegacyHookDirExpectation::ActiveGeneration(configured_path.as_path())
            };
            if !legacy_hook_directory_healthy(&owner_hooks_dir, expectation)?.unwrap_or(false) {
                return Ok(None);
            }

            if !paths_equal(&owner_root, current_root) {
                let current_hooks_dir = current_workspace.git_interlock_hooks_dir();
                if !legacy_hook_directory_healthy(
                    &current_hooks_dir,
                    LegacyHookDirExpectation::Optional,
                )?
                .unwrap_or(true)
                {
                    return Ok(None);
                }
            }
            return Ok(Some(owner_hooks_dir));
        }
        if !owners.is_empty() || managed_hooks_owner(&configured_path).is_some() {
            return Ok(None);
        }
    }

    /* WHY: When core.hooksPath is unset, a null device sentinel, or a non-managed user hooks
    directory, a verified local no-prior managed hook set can still be migrated by `sd doctor fix`. */
    let current_hooks_dir = current_workspace.git_interlock_hooks_dir();
    if legacy_hook_directory_healthy(&current_hooks_dir, LegacyHookDirExpectation::DetachedOwner)?
        .unwrap_or(false)
    {
        return Ok(Some(current_hooks_dir));
    }
    Ok(None)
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
    let _sample = crate::perf::sample("hook:install-interlock");
    let workspace = WorkspacePaths::from_repo_root(root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    preflight_managed_installation_provenance(&workspace)?;
    let configured_hooks_path = repository.local_config_value("core.hooksPath")?;
    let metadata_path = workspace.git_interlock_meta_path();
    let existing = match read_interlock_provenance(&metadata_path) {
        Ok(metadata) => Some(metadata),
        Err(SidecarError::Read { source, .. }) if source.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let managed_root = absolute_path(&hooks_dir)?;

    if let Some(metadata) = existing.as_ref() {
        if !valid_provenance(metadata, root, &managed_root) {
            return Err(GitInterlockError::Invalid(format!(
                "invalid Git interlock provenance at {}",
                metadata_path.display()
            )));
        }
        let active_dir = normalize_path(&metadata.resolved_managed_path);
        let is_staged_generation = !paths_equal(&active_dir, &managed_root)
            && is_managed_hooks_path_for(&active_dir, &managed_root);
        let hooks_intact =
            is_staged_generation && generation_directory_intact(&active_dir, root, metadata)?;
        if hooks_intact {
            let already_configured = configured_hooks_path
                .as_deref()
                .filter(|value| !value.is_empty())
                .is_some_and(|value| {
                    paths_equal(&normalize_configured_path(root, value), &active_dir)
                });
            if !already_configured {
                set_effective_hooks_path(root, &metadata.current_config)?;
            }
            return inspect_repository(repository, root);
        }

        let next_generation = metadata.generation.checked_add(1).ok_or_else(|| {
            GitInterlockError::Invalid("Git interlock generation overflow".to_owned())
        })?;
        let resolved_prior = if metadata.prior_hooks_path.is_empty() {
            None
        } else {
            Some(provenance_prior_path(metadata, root))
        };
        publish_hook_generation(
            root,
            GenerationPublishSpec {
                prior_hooks_path: &metadata.prior_hooks_path,
                resolved_prior_pointer: resolved_prior.as_deref(),
                scope: &metadata.scope,
                generation: next_generation,
                captured_at: None,
                update_config: true,
            },
        )?;
        return inspect_repository(repository, root);
    }

    let captured_prior = match configured_hooks_path
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        Some(configured) => Some(resolve_adopted_prior_hooks_path(
            repository, root, configured,
        )?),
        None => None,
    };
    let prior_hooks_path = captured_prior.as_deref().unwrap_or("");
    let resolved_prior = if prior_hooks_path.is_empty() {
        None
    } else {
        Some(resolve_legacy_path(root, prior_hooks_path))
    };
    publish_hook_generation(
        root,
        GenerationPublishSpec {
            prior_hooks_path,
            resolved_prior_pointer: resolved_prior.as_deref(),
            scope: "install-adopt-prior-hooks",
            generation: 1,
            captured_at: None,
            update_config: true,
        },
    )?;

    inspect_repository(repository, root)
}

fn generation_directory_intact(
    generation_dir: &Path,
    repo_root: &Path,
    metadata: &InterlockMetadata,
) -> Result<bool, GitInterlockError> {
    if !generation_dir.is_dir() {
        return Ok(false);
    }
    for (name, _, _) in REQUIRED_HOOKS {
        let path = generation_dir.join(name);
        match fs::read_to_string(&path) {
            Ok(body) if body == hook_body_for(name) => {}
            Ok(_) => return Ok(false),
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(source) => return Err(io_error(&path, source)),
        }
    }
    let pointer_path = generation_dir.join("prior.path");
    if metadata.prior_hooks_path.is_empty() {
        match fs::symlink_metadata(&pointer_path) {
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(true),
            Ok(_) => Ok(false),
            Err(source) => Err(io_error(&pointer_path, source)),
        }
    } else {
        let expected = provenance_prior_path(metadata, repo_root);
        match fs::read_to_string(&pointer_path) {
            Ok(contents) => Ok(paths_equal(
                Path::new(contents.trim_end_matches(['\r', '\n'])),
                &expected,
            )),
            Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(io_error(&pointer_path, source)),
        }
    }
}

fn preflight_managed_installation_provenance(
    workspace: &WorkspacePaths,
) -> Result<(), GitInterlockError> {
    let hooks_dir = workspace.git_interlock_hooks_dir();
    let mut existing_installation = false;
    for (name, _, _) in REQUIRED_HOOKS {
        let path = hooks_dir.join(name);
        match fs::read_to_string(&path) {
            Ok(body) if is_any_managed_hook_body(name, &body) => existing_installation = true,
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

    if !existing_installation && hooks_dir.is_dir() {
        for entry in fs::read_dir(&hooks_dir).map_err(|source| io_error(&hooks_dir, source))? {
            let entry = entry.map_err(|source| io_error(&hooks_dir, source))?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_generation_dir_name(&name) {
                continue;
            }
            let gen_dir = entry.path();
            if !gen_dir.is_dir() {
                continue;
            }
            if has_managed_dispatcher(&gen_dir) {
                existing_installation = true;
                break;
            }
        }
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
        let source_active = relocated_source_hooks_dir(&managed, &previous_managed, &provenance);
        require_regular_hook_path(&source_active, true)?;
        if developer_disabled_state(&managed)?.disabled {
            return Err(GitInterlockError::Invalid(
                "developer-disabled hooks cannot be relocated; enable them explicitly first"
                    .to_owned(),
            ));
        }
        for (name, _, _) in REQUIRED_HOOKS {
            let path = source_active.join(name);
            require_regular_hook_path(&path, false)?;
            let body = fs::read_to_string(&path).map_err(|source| io_error(&path, source))?;
            if !is_any_managed_hook_body(name, &body) {
                return Err(GitInterlockError::Invalid(format!(
                    "managed guard is not intact for relocation: {}",
                    path.display()
                )));
            }
        }
        let pointer_path = source_active.join("prior.path");
        require_regular_hook_path(&pointer_path, false)?;
        let previous_prior = if provenance.prior_hooks_path().is_empty() {
            String::new()
        } else {
            slash_path(&provenance_prior_path_for_doctor(
                &provenance,
                &previous_root,
            ))
        };
        validate_rebind_prior_pointer(&source_active, &previous_prior)?;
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
        let resolved_prior = if prior.is_empty() {
            None
        } else {
            Some(resolve_legacy_path(&root, &prior))
        };
        publish_hook_generation(
            &root,
            GenerationPublishSpec {
                prior_hooks_path: &prior,
                resolved_prior_pointer: resolved_prior.as_deref(),
                scope: &scope,
                generation,
                captured_at: None,
                update_config: true,
            },
        )?;
        inspect_git_interlock(&root)?;
        Ok(true)
    })
}

fn relocated_source_hooks_dir(
    current_managed_root: &Path,
    previous_managed_root: &Path,
    provenance: &InterlockProvenance,
) -> PathBuf {
    let prev_resolved = match provenance {
        InterlockProvenance::Native(metadata) => normalize_path(&metadata.resolved_managed_path),
        InterlockProvenance::Legacy(metadata) => {
            normalize_path(Path::new(&metadata.current_config))
        }
    };
    let prev_root = normalize_path(previous_managed_root);
    if !paths_equal(&prev_resolved, &prev_root)
        && prev_resolved
            .parent()
            .is_some_and(|parent| paths_equal(parent, &prev_root))
    {
        if let Some(name) = prev_resolved.file_name() {
            return current_managed_root.join(name);
        }
    }
    current_managed_root.to_path_buf()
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
            is_managed_hooks_path_for(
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
    let configured_hooks_path = repository
        .local_config_value("core.hooksPath")?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            GitInterlockError::Invalid(
                "hook rebinding requires healthy enabled current-repository managed hooks"
                    .to_owned(),
            )
        })?;
    let active_managed = absolute_path(&normalize_configured_path(root, &configured_hooks_path))?;
    validate_rebind_prior_pointer(&active_managed, &prior)?;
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
    let current_config = slash_path(&active_managed);
    let captured_at = captured_at()?;
    let scope = "install-adopt-prior-hooks";
    let metadata = InterlockMetadata {
        version: 1,
        restoration_token: restoration_token(
            &prior,
            &active_managed,
            scope,
            generation,
            &captured_at,
            &current_config,
        ),
        prior_hooks_path: prior,
        resolved_managed_path: active_managed,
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
            managed_hooks_owner(&managed).ok_or_else(|| {
                GitInterlockError::Invalid("invalid captured managed hook path".to_owned())
            })?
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
    active_hooks_dir: &Path,
    prior: &str,
) -> Result<(), GitInterlockError> {
    let path = active_hooks_dir.join("prior.path");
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
    let _sample = crate::perf::sample("hook:remove-interlock");
    let (repository, root) = open_repository(repository_root)?;
    let workspace = WorkspacePaths::from_repo_root(&root);
    let hooks_dir = workspace.git_interlock_hooks_dir();
    let managed_path = absolute_path(&hooks_dir)?;
    let configured_hooks_path = repository
        .local_config_value("core.hooksPath")?
        .filter(|value| !value.is_empty());
    let configured_managed = match configured_hooks_path.as_deref() {
        Some(value) => is_configured_managed_hooks_path(&root, Path::new(value), &managed_path)?,
        None => false,
    };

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

    // WHY: Switch core.hooksPath off managed generations BEFORE removing managed scripts so concurrent Git invocations never observe a half-uninstalled dir.
    let (retained_configured_hooks_path, retained_managed_hooks_path) = if configured_managed {
        let metadata_path = workspace.git_interlock_meta_path();
        match read_interlock_provenance(&metadata_path) {
            Ok(metadata) if valid_provenance(&metadata, &root, &managed_path) => {
                if metadata.prior_hooks_path.is_empty() {
                    unset_effective_hooks_path(&root)?;
                } else {
                    set_effective_hooks_path(&root, &metadata.prior_hooks_path)?;
                }
                (None, false)
            }
            Ok(_) | Err(SidecarError::Read { .. }) | Err(SidecarError::Parse { .. }) => {
                (configured_hooks_path.map(PathBuf::from), true)
            }
            Err(error) => return Err(error.into()),
        }
    } else {
        (configured_hooks_path.map(PathBuf::from), false)
    };

    let mut any_configured_targets_managed = false;
    for (base_root, value) in configured_hooks_paths_for_repository(&repository, &root)? {
        if is_configured_managed_hooks_path(&base_root, &value, &managed_path)? {
            any_configured_targets_managed = true;
            break;
        }
    }

    // WHY: Keep managed hook scripts intact when core.hooksPath (including worktree overrides) still targets this managed hooks directory so recovery and doctor migration retain original evidence.
    if !retained_managed_hooks_path && !any_configured_targets_managed && hooks_dir.is_dir() {
        remove_managed_hook_scripts(&hooks_dir)?;
        for entry in fs::read_dir(&hooks_dir).map_err(|source| io_error(&hooks_dir, source))? {
            let entry = entry.map_err(|source| io_error(&hooks_dir, source))?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_generation_dir_name(&name) {
                continue;
            }
            let gen_dir = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|source| io_error(&gen_dir, source))?;
            if !file_type.is_dir() {
                continue;
            }
            remove_managed_hook_scripts(&gen_dir)?;
            let prior_pointer = gen_dir.join("prior.path");
            match fs::remove_file(&prior_pointer) {
                Ok(()) => {}
                Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                Err(source) => return Err(io_error(&prior_pointer, source)),
            }
            let _ = fs::remove_dir(&gen_dir);
        }
    }

    Ok(GitInterlockUninstall {
        retained_configured_hooks_path,
    })
}

fn remove_managed_hook_scripts(dir: &Path) -> Result<(), GitInterlockError> {
    for (name, _, _) in REQUIRED_HOOKS {
        let path = dir.join(name);
        match fs::read_to_string(&path) {
            Ok(body) if is_any_managed_hook_body(name, &body) => {
                fs::remove_file(&path).map_err(|source| io_error(&path, source))?;
            }
            Ok(_) => {}
            Err(source) if source.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(io_error(&path, source)),
        }
    }
    Ok(())
}

fn open_repository(path: &Path) -> Result<(GitRepository, PathBuf), GitInterlockError> {
    let repository = GitRepository::discover(path)?;
    let root = repository_worktree(&repository)?;
    Ok((repository, root))
}

fn repository_worktree(repository: &GitRepository) -> Result<PathBuf, GitInterlockError> {
    let root = repository
        .info()
        .worktree
        .as_ref()
        .ok_or_else(|| GitInterlockError::Invalid("repository has no worktree".to_owned()))?;
    absolute_path(root)
}

fn set_effective_hooks_path(repo_root: &Path, value: &str) -> Result<(), GitInterlockError> {
    let _sample = crate::perf::sample("git:write-config");
    Ok(GitRepository::discover(repo_root)?.set_local_config_value("core.hooksPath", value)?)
}

fn unset_effective_hooks_path(repo_root: &Path) -> Result<(), GitInterlockError> {
    let _sample = crate::perf::sample("git:write-config");
    Ok(GitRepository::discover(repo_root)?.unset_local_config_value("core.hooksPath")?)
}

pub(crate) use crate::workspace_paths::{normalize_path, paths_equal, slash_path};
mod inspection;
mod rebuild;
use inspection::*;
pub(crate) use inspection::{
    has_external_or_included_hooks_path, inspect_empty_managed_hooks, install_fresh_baseline,
    provenance_prior_path, recover_empty_managed_hooks, resolve_adopted_prior_hooks_path,
    resolve_prior_hooks_policy, valid_provenance, EmptyRecoveryOutcome,
};
pub(crate) use rebuild::{other_worktree_bypass, rebuild_git_interlock};

#[cfg(test)]
pub(crate) mod tests;

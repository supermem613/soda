use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use gix_config::AsBStr;
use serde::de::{Error as DeError, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::git_engine::GitRepository;
use crate::locks::{self, GuardedError};
use crate::sidecar::write_json_atomic;

pub const CONFIG_VERSION: u64 = 1;
static EXPLICIT_HOME_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConfigKey {
    UserName,
    UserEmail,
    PackClient,
    PushBlocked,
    CommitBlocked,
    GritsEnabled,
    SidequestEnabled,
    SidequestRoot,
    SidequestSetup,
    SidequestSparse,
    SidequestFinishCheck,
    JournalRingMaxBytes,
    JournalSegmentMaxBytes,
    JournalOutputPreviewCapBytes,
    JournalUndoMaxEntries,
    JournalUndoMaxBytes,
    JournalUndoMinEntries,
    LifecycleHooksEnabled,
    DoctorIndexLockStaleHours,
    RemoteTraceEnabled,
    RemoteTracePath,
    UpdateSourceRoot,
}

impl ConfigKey {
    pub const ALL: [Self; 22] = [
        Self::UserName,
        Self::UserEmail,
        Self::PackClient,
        Self::PushBlocked,
        Self::CommitBlocked,
        Self::GritsEnabled,
        Self::SidequestEnabled,
        Self::SidequestRoot,
        Self::SidequestSetup,
        Self::SidequestSparse,
        Self::SidequestFinishCheck,
        Self::JournalRingMaxBytes,
        Self::JournalSegmentMaxBytes,
        Self::JournalOutputPreviewCapBytes,
        Self::JournalUndoMaxEntries,
        Self::JournalUndoMaxBytes,
        Self::JournalUndoMinEntries,
        Self::LifecycleHooksEnabled,
        Self::DoctorIndexLockStaleHours,
        Self::RemoteTraceEnabled,
        Self::RemoteTracePath,
        Self::UpdateSourceRoot,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserName => "user.name",
            Self::UserEmail => "user.email",
            Self::PackClient => "pack.client",
            Self::PushBlocked => "push.blocked",
            Self::CommitBlocked => "commit.blocked",
            Self::GritsEnabled => "grits.enabled",
            Self::SidequestEnabled => "sidequest.enabled",
            Self::SidequestRoot => "sidequest.root",
            Self::SidequestSetup => "sidequest.setup",
            Self::SidequestSparse => "sidequest.sparse",
            Self::SidequestFinishCheck => "sidequest.finishCheck",
            Self::JournalRingMaxBytes => "journal.ringMaxBytes",
            Self::JournalSegmentMaxBytes => "journal.segmentMaxBytes",
            Self::JournalOutputPreviewCapBytes => "journal.outputPreviewCapBytes",
            Self::JournalUndoMaxEntries => "journal.undo.maxEntries",
            Self::JournalUndoMaxBytes => "journal.undo.maxBytes",
            Self::JournalUndoMinEntries => "journal.undo.minEntries",
            Self::LifecycleHooksEnabled => "lifecycleHooks.enabled",
            Self::DoctorIndexLockStaleHours => "doctor.indexLockStaleHours",
            Self::RemoteTraceEnabled => "remote.trace.enabled",
            Self::RemoteTracePath => "remote.trace.path",
            Self::UpdateSourceRoot => "update.sourceRoot",
        }
    }

    fn is_repository_policy(self) -> bool {
        matches!(
            self,
            Self::PushBlocked | Self::CommitBlocked | Self::SidequestEnabled
        )
    }

    fn is_profile_only(self) -> bool {
        matches!(self, Self::GritsEnabled | Self::UpdateSourceRoot)
    }
}

impl fmt::Display for ConfigKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigSource {
    Default,
    Profile,
    Workspace,
    Git,
    Cli,
}

#[derive(Debug)]
pub enum ConfigError {
    HomeDirectoryUnavailable,
    PushBlocked {
        path: PathBuf,
    },
    CommitBlocked {
        path: PathBuf,
    },
    Read {
        path: PathBuf,
        source: io::Error,
    },
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    MissingVersion {
        path: PathBuf,
    },
    InvalidVersion {
        path: PathBuf,
    },
    UnsupportedVersion {
        path: PathBuf,
        found: u64,
    },
    InvalidField {
        path: PathBuf,
        key: &'static str,
        message: &'static str,
    },
    Git(String),
    Lock(String),
    Write {
        path: PathBuf,
        message: String,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HomeDirectoryUnavailable => {
                formatter.write_str("could not resolve the platform home directory")
            }
            Self::PushBlocked { path } => write!(
                formatter,
                "pushes are blocked by push.blocked=true in {}. Run `sd config set push.blocked false` to allow pushes.",
                path.display()
            ),
            Self::CommitBlocked { path } => write!(
                formatter,
                "commits are blocked by commit.blocked=true in {}. Run `sd config set commit.blocked false` to allow commits.",
                path.display()
            ),
            Self::Read { path, source } => {
                write!(
                    formatter,
                    "could not read config {}: {source}",
                    path.display()
                )
            }
            Self::Parse { path, source } => {
                write!(
                    formatter,
                    "could not parse config {}: {source}",
                    path.display()
                )
            }
            Self::MissingVersion { path } => {
                write!(
                    formatter,
                    "config {} is missing version; run `sd doctor fix` to migrate",
                    path.display()
                )
            }
            Self::InvalidVersion { path } => {
                write!(
                    formatter,
                    "config {} has a non-numeric version",
                    path.display()
                )
            }
            Self::UnsupportedVersion { path, found } => {
                if *found < CONFIG_VERSION {
                    write!(
                        formatter,
                        "config {} has unsupported version {found}; run `sd doctor fix` to migrate",
                        path.display()
                    )
                } else {
                    write!(
                        formatter,
                        "config {} has unsupported version {found}",
                        path.display()
                    )
                }
            }
            Self::InvalidField { path, key, message } => {
                write!(
                    formatter,
                    "config {} field \"{key}\" {message}",
                    path.display()
                )
            }
            Self::Git(message) | Self::Lock(message) => formatter.write_str(message),
            Self::Write { path, message } => {
                write!(
                    formatter,
                    "could not write config {}: {message}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
            Self::HomeDirectoryUnavailable
            | Self::PushBlocked { .. }
            | Self::CommitBlocked { .. }
            | Self::MissingVersion { .. }
            | Self::InvalidVersion { .. }
            | Self::UnsupportedVersion { .. }
            | Self::InvalidField { .. }
            | Self::Git(_)
            | Self::Lock(_)
            | Self::Write { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile {
    pub version: u64,
    #[serde(
        default,
        rename = "profileDir",
        skip_serializing_if = "Option::is_none"
    )]
    pub profile_dir: Option<String>,
    #[serde(
        default,
        rename = "repoDefaults",
        skip_serializing_if = "Option::is_none"
    )]
    pub repo_defaults: Option<Vec<RepoDefaultConfig>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<PackConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<PushConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grits: Option<GritsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidequest: Option<SidequestConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal: Option<JournalConfig>,
    #[serde(
        default,
        rename = "lifecycleHooks",
        skip_serializing_if = "Option::is_none"
    )]
    pub lifecycle_hooks: Option<LifecycleHooksConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doctor: Option<DoctorConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateConfig>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepoDefaultConfig {
    #[serde(rename = "match")]
    pub match_pattern: String,
    pub values: RepoDefaultValues,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepoDefaultValues {
    #[serde(
        default,
        rename = "sidequest.root",
        skip_serializing_if = "Option::is_none"
    )]
    pub sidequest_root: Option<String>,
    #[serde(
        default,
        rename = "sidequest.setup",
        skip_serializing_if = "Option::is_none"
    )]
    pub sidequest_setup: Option<String>,
    #[serde(
        default,
        rename = "sidequest.sparse",
        skip_serializing_if = "Option::is_none"
    )]
    pub sidequest_sparse: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UserConfig {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackConfig {
    #[serde(default)]
    pub client: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PushConfig {
    #[serde(default)]
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommitConfig {
    #[serde(default)]
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GritsConfig {
    #[serde(default)]
    pub enabled: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SidequestConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sparse: Option<String>,
    #[serde(
        default,
        rename = "finishCheck",
        skip_serializing_if = "Option::is_none"
    )]
    pub finish_check: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JournalConfig {
    #[serde(default, rename = "ringMaxBytes")]
    pub ring_max_bytes: Option<String>,
    #[serde(default, rename = "segmentMaxBytes")]
    pub segment_max_bytes: Option<String>,
    #[serde(default, rename = "outputPreviewCapBytes")]
    pub output_preview_cap_bytes: Option<String>,
    #[serde(default)]
    pub undo: Option<UndoConfig>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UndoConfig {
    #[serde(default, rename = "maxEntries")]
    pub max_entries: Option<String>,
    #[serde(default, rename = "maxBytes")]
    pub max_bytes: Option<String>,
    #[serde(default, rename = "minEntries")]
    pub min_entries: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleHooksConfig {
    #[serde(default)]
    pub enabled: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorConfig {
    #[serde(default, rename = "indexLockStaleHours")]
    pub index_lock_stale_hours: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<RemoteTraceConfig>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteTraceConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl RemoteTraceConfig {
    fn is_empty(&self) -> bool {
        self.enabled.is_none() && self.path.is_none()
    }
}

impl RemoteConfig {
    fn is_empty(&self) -> bool {
        self.trace.as_ref().is_none_or(RemoteTraceConfig::is_empty)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateConfig {
    #[serde(
        default,
        rename = "sourceRoot",
        skip_serializing_if = "Option::is_none"
    )]
    pub source_root: Option<String>,
}

impl UpdateConfig {
    fn is_empty(&self) -> bool {
        self.source_root.is_none()
    }
}

pub(crate) fn parse_index_lock_stale_age(value: &str) -> Result<std::time::Duration, &'static str> {
    value
        .parse::<u64>()
        .ok()
        .filter(|hours| *hours > 0)
        .and_then(|hours| hours.checked_mul(60 * 60))
        .map(std::time::Duration::from_secs)
        .ok_or("must be a positive whole number of hours representable in seconds.")
}

impl ConfigFile {
    fn value(&self, key: ConfigKey) -> Option<&str> {
        match key {
            ConfigKey::UserName => self.user.as_ref()?.name.as_deref(),
            ConfigKey::UserEmail => self.user.as_ref()?.email.as_deref(),
            ConfigKey::PackClient => self.pack.as_ref()?.client.as_deref(),
            ConfigKey::PushBlocked => self.push.as_ref()?.blocked.as_deref(),
            ConfigKey::CommitBlocked => self.commit.as_ref()?.blocked.as_deref(),
            ConfigKey::GritsEnabled => self.grits.as_ref()?.enabled.as_deref(),
            ConfigKey::SidequestEnabled => self.sidequest.as_ref()?.enabled.as_deref(),
            ConfigKey::SidequestRoot => self.sidequest.as_ref()?.root.as_deref(),
            ConfigKey::SidequestSetup => self.sidequest.as_ref()?.setup.as_deref(),
            ConfigKey::SidequestSparse => self.sidequest.as_ref()?.sparse.as_deref(),
            ConfigKey::SidequestFinishCheck => self.sidequest.as_ref()?.finish_check.as_deref(),
            ConfigKey::JournalRingMaxBytes => self.journal.as_ref()?.ring_max_bytes.as_deref(),
            ConfigKey::JournalSegmentMaxBytes => {
                self.journal.as_ref()?.segment_max_bytes.as_deref()
            }
            ConfigKey::JournalOutputPreviewCapBytes => {
                self.journal.as_ref()?.output_preview_cap_bytes.as_deref()
            }
            ConfigKey::JournalUndoMaxEntries => {
                self.journal.as_ref()?.undo.as_ref()?.max_entries.as_deref()
            }
            ConfigKey::JournalUndoMaxBytes => {
                self.journal.as_ref()?.undo.as_ref()?.max_bytes.as_deref()
            }
            ConfigKey::JournalUndoMinEntries => {
                self.journal.as_ref()?.undo.as_ref()?.min_entries.as_deref()
            }
            ConfigKey::LifecycleHooksEnabled => self.lifecycle_hooks.as_ref()?.enabled.as_deref(),
            ConfigKey::DoctorIndexLockStaleHours => {
                self.doctor.as_ref()?.index_lock_stale_hours.as_deref()
            }
            ConfigKey::RemoteTraceEnabled => {
                self.remote.as_ref()?.trace.as_ref()?.enabled.as_deref()
            }
            ConfigKey::RemoteTracePath => self.remote.as_ref()?.trace.as_ref()?.path.as_deref(),
            ConfigKey::UpdateSourceRoot => self.update.as_ref()?.source_root.as_deref(),
        }
    }
}

impl UserConfig {
    fn is_empty(&self) -> bool {
        self.name.is_none() && self.email.is_none()
    }
}

impl PackConfig {
    fn is_empty(&self) -> bool {
        self.client.is_none()
    }
}

impl PushConfig {
    fn is_empty(&self) -> bool {
        self.blocked.is_none()
    }
}

impl GritsConfig {
    fn is_empty(&self) -> bool {
        self.enabled.is_none()
    }
}

impl SidequestConfig {
    fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.root.is_none()
            && self.setup.is_none()
            && self.sparse.is_none()
            && self.finish_check.is_none()
    }
}

impl JournalConfig {
    fn is_empty(&self) -> bool {
        self.ring_max_bytes.is_none()
            && self.segment_max_bytes.is_none()
            && self.output_preview_cap_bytes.is_none()
            && self.undo.as_ref().is_none_or(UndoConfig::is_empty)
    }
}

impl UndoConfig {
    fn is_empty(&self) -> bool {
        self.max_entries.is_none() && self.max_bytes.is_none() && self.min_entries.is_none()
    }
}

impl LifecycleHooksConfig {
    fn is_empty(&self) -> bool {
        self.enabled.is_none()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedConfig {
    pub key: ConfigKey,
    pub value: String,
    pub source: ConfigSource,
    pub source_path: Option<PathBuf>,
}

pub fn set_explicit_home_dir(home: Option<PathBuf>) {
    if let Ok(mut guard) = EXPLICIT_HOME_DIR.get_or_init(|| RwLock::new(None)).write() {
        *guard = home;
    }
}

pub fn explicit_home_dir() -> Option<PathBuf> {
    if let Some(home) = SCOPED_HOME_DIR.with(|slot| slot.borrow().clone()) {
        return Some(home);
    }
    EXPLICIT_HOME_DIR
        .get_or_init(|| RwLock::new(None))
        .read()
        .ok()
        .and_then(|guard| guard.clone())
}

thread_local! {
    static SCOPED_HOME_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

pub(crate) struct ScopedHomeDirGuard {
    previous: Option<PathBuf>,
}

impl ScopedHomeDirGuard {
    pub(crate) fn new(home: PathBuf) -> Self {
        let previous = SCOPED_HOME_DIR.with(|slot| slot.borrow_mut().replace(home));
        Self { previous }
    }
}

impl Drop for ScopedHomeDirGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        SCOPED_HOME_DIR.with(|slot| {
            *slot.borrow_mut() = previous;
        });
    }
}

#[cfg(test)]
pub(crate) type TestHomeDirGuard = ScopedHomeDirGuard;

pub fn platform_home_dir() -> Result<PathBuf, ConfigError> {
    if let Some(home) = SCOPED_HOME_DIR.with(|slot| slot.borrow().clone()) {
        return Ok(home);
    }
    if let Some(home) = EXPLICIT_HOME_DIR
        .get_or_init(|| RwLock::new(None))
        .read()
        .ok()
        .and_then(|guard| guard.clone())
    {
        return Ok(home);
    }
    dirs::home_dir().ok_or(ConfigError::HomeDirectoryUnavailable)
}

pub fn profile_config_path(home_dir: impl AsRef<Path>) -> PathBuf {
    home_dir.as_ref().join(".sd").join("config.json")
}

pub fn workspace_config_path(workspace_root: impl AsRef<Path>) -> PathBuf {
    workspace_root.as_ref().join(".sd").join("config.json")
}

pub const SIDEQUEST_DISABLED_MESSAGE: &str = "sidequests are disabled in this repo.";
pub const SIDEQUEST_DISABLED_HINT: &str =
    "Run 'sd config set sidequest.enabled true' to enable them.";
pub const SIDEQUEST_DISABLED_DETAIL: &str = "{\"enabled\":false}";

pub fn sidequests_enabled_for_repo(
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<bool, ConfigError> {
    let repository_root = repo_root.map(|root| {
        GitRepository::discover(root)
            .ok()
            .and_then(|repo| repo.info().common_git_dir.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| root.to_path_buf())
    });
    let resolver = ConfigResolver::new(
        home_dir.to_path_buf(),
        repo_root.map(Path::to_path_buf),
        BTreeMap::new(),
    )
    .with_repository_root(repository_root);
    Ok(!matches!(
        resolver.resolve(ConfigKey::SidequestEnabled)?,
        Some(resolved) if resolved.value == "false"
    ))
}

pub fn require_push_allowed(repository: &GitRepository) -> Result<(), ConfigError> {
    if let Some(path) = blocked_policy_path(repository, ConfigKey::PushBlocked)? {
        return Err(ConfigError::PushBlocked { path });
    }
    Ok(())
}

pub fn require_commit_allowed(repository: &GitRepository) -> Result<(), ConfigError> {
    if let Some(path) = blocked_policy_path(repository, ConfigKey::CommitBlocked)? {
        return Err(ConfigError::CommitBlocked { path });
    }
    Ok(())
}

fn blocked_policy_path(
    repository: &GitRepository,
    key: ConfigKey,
) -> Result<Option<PathBuf>, ConfigError> {
    let root = repository.info().common_git_dir.parent().ok_or_else(|| {
        ConfigError::Git("repository common Git directory has no parent".to_owned())
    })?;
    let resolver = ConfigResolver::from_platform(Some(root.to_owned()), BTreeMap::new())?;
    if let Some(policy) = resolver.resolve(key)? {
        if policy.value == "true" {
            let path = policy.source_path.ok_or_else(|| {
                ConfigError::Git(format!("blocked {key} policy has no source path"))
            })?;
            return Ok(Some(path));
        }
    }
    Ok(None)
}

pub struct ConfigResolver {
    home_dir: PathBuf,
    workspace_root: Option<PathBuf>,
    repository_root: Option<PathBuf>,
    git_root: Option<PathBuf>,
    git_system_path: Option<PathBuf>,
    git_global_path: Option<PathBuf>,
    cli_overrides: BTreeMap<ConfigKey, String>,
}

impl ConfigResolver {
    pub fn new(
        home_dir: impl Into<PathBuf>,
        workspace_root: Option<PathBuf>,
        cli_overrides: BTreeMap<ConfigKey, String>,
    ) -> Self {
        Self {
            home_dir: home_dir.into(),
            repository_root: workspace_root.clone(),
            workspace_root,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
            cli_overrides,
        }
    }

    pub fn with_git_root(mut self, git_root: Option<PathBuf>) -> Self {
        self.git_root = git_root;
        self
    }

    pub fn with_repository_root(mut self, repository_root: Option<PathBuf>) -> Self {
        if let Some(root) = repository_root {
            self.repository_root = Some(root);
        }
        self
    }

    fn with_git_config_paths(
        mut self,
        system_path: Option<PathBuf>,
        global_path: Option<PathBuf>,
    ) -> Self {
        self.git_system_path = system_path;
        self.git_global_path = global_path;
        self
    }

    pub fn from_platform(
        workspace_root: Option<PathBuf>,
        cli_overrides: BTreeMap<ConfigKey, String>,
    ) -> Result<Self, ConfigError> {
        Ok(Self::new(
            platform_home_dir()?,
            workspace_root,
            cli_overrides,
        ))
    }

    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    pub fn profile_path(&self) -> PathBuf {
        profile_config_path(&self.home_dir)
    }

    pub fn workspace_path(&self) -> Option<PathBuf> {
        self.workspace_root.as_deref().map(workspace_config_path)
    }

    pub fn repository_path(&self) -> Option<PathBuf> {
        self.repository_root.as_deref().map(workspace_config_path)
    }

    pub fn resolve(&self, key: ConfigKey) -> Result<Option<ResolvedConfig>, ConfigError> {
        let profile_path = self.profile_path();
        let profile = self.read_config(&profile_path)?;
        let workspace_path = if key.is_repository_policy() {
            self.repository_path()
        } else {
            self.workspace_path()
        };
        let workspace = match workspace_path.as_deref() {
            Some(path) => self.read_config(path)?,
            None => None,
        };

        if key.is_profile_only() {
            if let Some(profile) = profile.as_ref() {
                if let Some(value) = profile.value(key) {
                    return Ok(Some(ResolvedConfig {
                        key,
                        value: value.to_owned(),
                        source: ConfigSource::Profile,
                        source_path: Some(profile_path),
                    }));
                }
            }
            return Ok(default_value(key).map(|value| ResolvedConfig {
                key,
                value: value.to_owned(),
                source: ConfigSource::Default,
                source_path: None,
            }));
        }

        if let Some(value) = self.cli_overrides.get(&key) {
            return Ok(Some(ResolvedConfig {
                key,
                value: value.clone(),
                source: ConfigSource::Cli,
                source_path: None,
            }));
        }

        if let (Some(path), Some(workspace)) = (workspace_path.as_ref(), workspace.as_ref()) {
            if let Some(value) = workspace.value(key) {
                return Ok(Some(ResolvedConfig {
                    key,
                    value: value.to_owned(),
                    source: ConfigSource::Workspace,
                    source_path: Some(path.clone()),
                }));
            }
        }

        if let Some(profile) = profile.as_ref() {
            if let Some(value) = profile.value(key) {
                return Ok(Some(ResolvedConfig {
                    key,
                    value: value.to_owned(),
                    source: ConfigSource::Profile,
                    source_path: Some(profile_path),
                }));
            }
        }

        if let Some((value, source_path)) = self.git_value(key)? {
            return Ok(Some(ResolvedConfig {
                key,
                value,
                source: ConfigSource::Git,
                source_path: Some(source_path),
            }));
        }

        Ok(default_value(key).map(|value| ResolvedConfig {
            key,
            value: value.to_owned(),
            source: ConfigSource::Default,
            source_path: None,
        }))
    }

    pub fn resolve_all(&self) -> Result<Vec<ResolvedConfig>, ConfigError> {
        ConfigKey::ALL
            .into_iter()
            .map(|key| self.resolve(key))
            .collect::<Result<Vec<_>, _>>()
            .map(|entries| entries.into_iter().flatten().collect())
    }

    fn read_config(&self, path: &Path) -> Result<Option<ConfigFile>, ConfigError> {
        read_config_file(path)
    }

    fn git_value(&self, key: ConfigKey) -> Result<Option<(String, PathBuf)>, ConfigError> {
        let git_key = match key {
            ConfigKey::UserName => "user.name",
            ConfigKey::UserEmail => "user.email",
            ConfigKey::PackClient => "soda.client",
            _ => return Ok(None),
        };
        let Some(config) = self.git_config()? else {
            return Ok(None);
        };
        let Ok((value, section)) = config.raw_value_with_section(git_key) else {
            return Ok(None);
        };
        let Some(source_path) = section.meta().path.clone() else {
            return Err(ConfigError::Git(format!(
                "Git config value {git_key} has no source path"
            )));
        };
        let value = String::from_utf8_lossy(value.as_ref()).into_owned();
        if value.trim().is_empty() && !matches!(key, ConfigKey::UserName | ConfigKey::UserEmail) {
            return Ok(None);
        }
        Ok(Some((value, source_path)))
    }

    pub(crate) fn git_identity_defaults_forbidden(&self) -> Result<bool, ConfigError> {
        let Some(config) = self.git_config()? else {
            return Ok(false);
        };
        config
            .boolean("user.useConfigOnly")
            .map(|value| value.unwrap_or(false))
            .map_err(|error| ConfigError::Git(format!("invalid user.useConfigOnly: {error}")))
    }

    fn git_config(&self) -> Result<Option<gix_config::File>, ConfigError> {
        let Some(git_root) = self.git_root.as_deref() else {
            return Ok(None);
        };
        let repository = GitRepository::discover(git_root)
            .map_err(|error| ConfigError::Git(error.to_string()))?;
        let git_dir = repository.info().git_dir.clone();
        let mut source_paths = Vec::new();
        let system_path = self.git_system_path.clone().or_else(|| {
            // On Windows, gix_config's System storage lookup spawns `git.exe --exec-path`
            // (~75ms per process). Use libgit2's in-process PATH/install search instead.
            #[cfg(windows)]
            {
                git2::Config::find_system().ok()
            }
            #[cfg(not(windows))]
            {
                let mut no_environment = |_name: &str| None;
                gix_config::Source::System.storage_location(&mut no_environment)
            }
        });
        if let Some(path) = system_path.filter(|path| path.is_file()) {
            let metadata = gix_config::file::Metadata::from(gix_config::Source::System).at(path);
            source_paths.push(metadata);
        }
        let global_path = self
            .git_global_path
            .clone()
            .unwrap_or_else(|| self.home_dir.join(".gitconfig"));
        if global_path.is_file() {
            let metadata =
                gix_config::file::Metadata::from(gix_config::Source::User).at(global_path);
            source_paths.push(metadata);
        }
        let local_path = repository.info().common_git_dir.join("config");
        if local_path.is_file() {
            let metadata =
                gix_config::file::Metadata::from(gix_config::Source::Local).at(local_path);
            source_paths.push(metadata);
        }
        let mut seen_sources = BTreeSet::new();
        source_paths.retain(|metadata| {
            metadata
                .path
                .as_ref()
                .is_some_and(|path| seen_sources.insert(path.clone()))
        });
        if source_paths.is_empty() {
            return Ok(None);
        }
        let mut include_options =
            gix_config::file::includes::Options::follow_without_conditional(Some(&self.home_dir))
                .strict();
        let mut conditional = include_options.conditional;
        conditional.git_dir = Some(git_dir.as_path());
        include_options.conditional = conditional;
        let eligible_remote_urls =
            collect_eligible_remote_urls(&source_paths, &self.home_dir, include_options)?;
        load_git_config_with_includes(
            &source_paths,
            &self.home_dir,
            &eligible_remote_urls,
            include_options,
        )
        .map(Some)
    }
}

fn read_config_file(path: &Path) -> Result<Option<ConfigFile>, ConfigError> {
    let Some(contents) = read_config_contents(path)? else {
        return Ok(None);
    };
    let config = parse_config_file(&contents, path)?;
    validate_config_file(&config, path)?;
    Ok(Some(config))
}

fn read_config_file_with_order(
    path: &Path,
) -> Result<Option<(ConfigFile, OrderedConfigFile)>, ConfigError> {
    let Some(contents) = read_config_contents(path)? else {
        return Ok(None);
    };
    let config = parse_config_file(&contents, path)?;
    validate_config_file(&config, path)?;
    let ordered = serde_json::from_str(&contents).map_err(|source| ConfigError::Parse {
        path: path.to_owned(),
        source,
    })?;
    Ok(Some((config, ordered)))
}

fn read_config_contents(path: &Path) -> Result<Option<String>, ConfigError> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(ConfigError::Read {
            path: path.to_owned(),
            source,
        }),
    }
}

fn parse_config_file(contents: &str, path: &Path) -> Result<ConfigFile, ConfigError> {
    let raw: Value = serde_json::from_str(contents).map_err(|source| ConfigError::Parse {
        path: path.to_owned(),
        source,
    })?;
    let version = raw
        .get("version")
        .ok_or_else(|| ConfigError::MissingVersion {
            path: path.to_owned(),
        })?
        .as_u64()
        .ok_or_else(|| ConfigError::InvalidVersion {
            path: path.to_owned(),
        })?;
    if version != CONFIG_VERSION {
        return Err(ConfigError::UnsupportedVersion {
            path: path.to_owned(),
            found: version,
        });
    }
    let config = serde_json::from_value(raw).map_err(|source| ConfigError::Parse {
        path: path.to_owned(),
        source,
    })?;
    Ok(config)
}

pub(crate) fn inspect_legacy_workspace_routing_config(path: &Path) -> Result<bool, ConfigError> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            })
        }
    };
    let raw: Value = serde_json::from_str(&contents).map_err(|source| ConfigError::Parse {
        path: path.to_owned(),
        source,
    })?;
    if raw.get("version").is_none() && raw.get("profileDir").is_some() {
        let _routing: LegacyWorkspaceRouting =
            serde_json::from_value(raw).map_err(|source| ConfigError::Parse {
                path: path.to_owned(),
                source,
            })?;
        return Ok(true);
    }
    let _ = parse_config_file(&contents, path)?;
    Ok(false)
}

pub(crate) fn migrate_legacy_workspace_routing_config_for_doctor(
    path: &Path,
) -> Result<bool, ConfigError> {
    if !inspect_legacy_workspace_routing_config(path)? {
        return Ok(false);
    }
    let contents = fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_owned(),
        source,
    })?;
    let raw: Value = serde_json::from_str(&contents).map_err(|source| ConfigError::Parse {
        path: path.to_owned(),
        source,
    })?;
    let routing: LegacyWorkspaceRouting =
        serde_json::from_value(raw).map_err(|source| ConfigError::Parse {
            path: path.to_owned(),
            source,
        })?;
    let migrated = ConfigFile {
        version: CONFIG_VERSION,
        profile_dir: Some(routing.profile_dir),
        ..ConfigFile::default()
    };
    crate::sidecar::write_json_atomic(path, &migrated).map_err(|error| ConfigError::Write {
        path: path.to_owned(),
        message: error.to_string(),
    })?;
    Ok(true)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyWorkspaceRouting {
    #[serde(rename = "profileDir")]
    profile_dir: String,
}

#[derive(Debug)]
struct OrderedConfigFile {
    repo_defaults: Option<Vec<OrderedRepoDefaultConfig>>,
}

#[derive(Debug)]
enum DeferredJson {
    String(String),
    Array(Vec<Self>),
    Object(Vec<(String, Self)>),
    Other,
}

impl<'de> Deserialize<'de> for DeferredJson {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct DeferredJsonVisitor;

        impl<'de> Visitor<'de> for DeferredJsonVisitor {
            type Value = DeferredJson;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_bool<E>(self, _value: bool) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_f64<E>(self, _value: f64) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_i64<E>(self, _value: i64) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_none<E>(self) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some(value) = sequence.next_element()? {
                    values.push(value);
                }
                Ok(DeferredJson::Array(values))
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::String(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::String(value))
            }

            fn visit_u64<E>(self, _value: u64) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E>
            where
                E: DeError,
            {
                Ok(DeferredJson::Other)
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut values = Vec::new();
                while let Some((key, value)) = map.next_entry()? {
                    values.push((key, value));
                }
                Ok(DeferredJson::Object(values))
            }
        }

        deserializer.deserialize_any(DeferredJsonVisitor)
    }
}

impl<'de> Deserialize<'de> for OrderedConfigFile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct OrderedConfigFileVisitor;

        impl<'de> Visitor<'de> for OrderedConfigFileVisitor {
            type Value = OrderedConfigFile;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a config object")
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut repo_defaults = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "repoDefaults" => {
                            repo_defaults = Some(map.next_value::<DeferredJson>()?);
                        }
                        _ => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }
                let repo_defaults = repo_defaults.map(parse_ordered_repo_defaults).transpose()?;
                Ok(OrderedConfigFile { repo_defaults })
            }
        }

        deserializer.deserialize_map(OrderedConfigFileVisitor)
    }
}

#[derive(Debug)]
struct OrderedRepoDefaultConfig {
    match_pattern: String,
    values: OrderedRepoDefaultValues,
}

#[derive(Debug)]
struct OrderedRepoDefaultValues(Vec<(String, String)>);

fn parse_ordered_repo_defaults<E>(value: DeferredJson) -> Result<Vec<OrderedRepoDefaultConfig>, E>
where
    E: DeError,
{
    let DeferredJson::Array(entries) = value else {
        return Err(E::custom("expected a repo defaults array"));
    };
    entries
        .into_iter()
        .map(parse_ordered_repo_default)
        .collect()
}

fn parse_ordered_repo_default<E>(value: DeferredJson) -> Result<OrderedRepoDefaultConfig, E>
where
    E: DeError,
{
    let DeferredJson::Object(members) = value else {
        return Err(E::custom("expected a repo default object"));
    };
    let mut match_pattern = None;
    let mut values = None;
    for (key, value) in members {
        match key.as_str() {
            "match" => match_pattern = Some(value),
            "values" => values = Some(value),
            _ => {}
        }
    }
    let match_pattern = match_pattern.ok_or_else(|| E::missing_field("match"))?;
    let values = values.ok_or_else(|| E::missing_field("values"))?;
    Ok(OrderedRepoDefaultConfig {
        match_pattern: deferred_string(match_pattern)?,
        values: parse_ordered_repo_default_values(values)?,
    })
}

fn parse_ordered_repo_default_values<E>(value: DeferredJson) -> Result<OrderedRepoDefaultValues, E>
where
    E: DeError,
{
    let DeferredJson::Object(members) = value else {
        return Err(E::custom("expected an object of repo default values"));
    };
    let mut values = Vec::new();
    for (key, value) in members {
        if let Some(index) = values.iter().position(|(existing, _)| existing == &key) {
            values[index].1 = value;
        } else {
            values.push((key, value));
        }
    }
    let values = values
        .into_iter()
        .map(|(key, value)| deferred_string(value).map(|value| (key, value)))
        .collect::<Result<Vec<_>, E>>()?;
    Ok(OrderedRepoDefaultValues(values))
}

fn deferred_string<E>(value: DeferredJson) -> Result<String, E>
where
    E: DeError,
{
    match value {
        DeferredJson::String(value) => Ok(value),
        DeferredJson::Array(_) | DeferredJson::Object(_) | DeferredJson::Other => {
            Err(E::custom("expected a string"))
        }
    }
}

#[derive(Clone)]
struct GitIncludeEdge {
    condition: Option<String>,
    hasconfig_condition: Option<String>,
    source_path: Option<PathBuf>,
    metadata: gix_config::file::Metadata,
}

struct GitRemoteUrl {
    subsection: Vec<u8>,
    value: Vec<u8>,
}

fn collect_eligible_remote_urls(
    source_paths: &[gix_config::file::Metadata],
    home_dir: &Path,
    options: gix_config::file::includes::Options<'_>,
) -> Result<Vec<GitRemoteUrl>, ConfigError> {
    let mut remote_urls = Vec::new();
    for metadata in source_paths {
        collect_eligible_remote_urls_from_file(metadata, 0, home_dir, options, &mut remote_urls)?;
    }
    Ok(remote_urls)
}

fn collect_eligible_remote_urls_from_file(
    metadata: &gix_config::file::Metadata,
    depth: u8,
    home_dir: &Path,
    options: gix_config::file::includes::Options<'_>,
    remote_urls: &mut Vec<GitRemoteUrl>,
) -> Result<(), ConfigError> {
    if depth == options.max_depth {
        if options.err_on_max_depth_exceeded {
            return Err(git_include_depth_error(options.max_depth));
        }
        return Ok(());
    }
    let Some(path) = metadata.path.as_deref() else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let Some(config) = git_config_file(metadata)? else {
        return Ok(());
    };
    remote_urls.extend(git_remote_urls(&config));
    for section in config.sections() {
        for edge in git_include_paths_for_section(section, home_dir)? {
            if edge.hasconfig_condition.is_some()
                || !git_include_is_enabled(&edge, remote_urls, options)?
            {
                continue;
            }
            if edge.metadata.path.as_deref().is_some_and(Path::is_file) {
                collect_eligible_remote_urls_from_file(
                    &edge.metadata,
                    depth + 1,
                    home_dir,
                    options,
                    remote_urls,
                )?;
            }
        }
    }
    Ok(())
}

fn load_git_config_with_includes(
    source_paths: &[gix_config::file::Metadata],
    home_dir: &Path,
    eligible_remote_urls: &[GitRemoteUrl],
    options: gix_config::file::includes::Options<'_>,
) -> Result<gix_config::File, ConfigError> {
    let mut config = gix_config::File::default();
    for metadata in source_paths {
        append_git_config_file(
            &mut config,
            metadata,
            false,
            0,
            home_dir,
            eligible_remote_urls,
            options,
        )?;
    }
    Ok(config)
}

fn append_git_config_file(
    target: &mut gix_config::File,
    metadata: &gix_config::file::Metadata,
    reached_through_hasconfig: bool,
    depth: u8,
    home_dir: &Path,
    eligible_remote_urls: &[GitRemoteUrl],
    options: gix_config::file::includes::Options<'_>,
) -> Result<(), ConfigError> {
    if depth == options.max_depth {
        if options.err_on_max_depth_exceeded {
            return Err(git_include_depth_error(options.max_depth));
        }
        return Ok(());
    }
    let Some(path) = metadata.path.as_deref() else {
        return Ok(());
    };
    if !path.is_file() {
        return Ok(());
    }
    let Some(config) = git_config_file(metadata)? else {
        return Ok(());
    };
    if reached_through_hasconfig && git_file_has_remote_url(&config) {
        return Err(ConfigError::Git(format!(
            "remote URL entries in hasconfig-included Git config are not supported: {}",
            path.display()
        )));
    }
    for section in config.sections() {
        let include_edges = git_include_paths_for_section(section, home_dir)?;
        target.push_section(section.to_owned()).map_err(|error| {
            ConfigError::Git(format!("could not append Git config section: {error}"))
        })?;
        for edge in include_edges {
            if !git_include_is_enabled(&edge, eligible_remote_urls, options)? {
                continue;
            }
            if edge.metadata.path.as_deref().is_some_and(Path::is_file) {
                append_git_config_file(
                    target,
                    &edge.metadata,
                    reached_through_hasconfig || edge.hasconfig_condition.is_some(),
                    depth + 1,
                    home_dir,
                    eligible_remote_urls,
                    options,
                )?;
            }
        }
    }
    Ok(())
}

fn git_include_depth_error(max_depth: u8) -> ConfigError {
    ConfigError::Git(format!(
        "could not read Git config: The maximum allowed length {max_depth} of the file include chain built by following nested resolve_includes is exceeded"
    ))
}

fn git_include_paths_for_section(
    section: gix_config::file::SectionRef<'_>,
    home_dir: &Path,
) -> Result<Vec<GitIncludeEdge>, ConfigError> {
    let section_name = String::from_utf8_lossy(section.header().name().as_ref());
    let source_path = section.meta().path.clone();
    let (condition, hasconfig_condition) = if section_name.eq_ignore_ascii_case("include")
        && section.header().subsection_name().is_none()
    {
        (None, None)
    } else if section_name.eq_ignore_ascii_case("includeIf") {
        let Some(condition) = section.header().subsection_name() else {
            return Ok(Vec::new());
        };
        let condition = String::from_utf8_lossy(condition.as_ref()).into_owned();
        let hasconfig_condition =
            hasconfig_condition(&condition, source_path.as_deref())?.map(str::to_owned);
        (Some(condition), hasconfig_condition)
    } else {
        return Ok(Vec::new());
    };
    let mut includes = Vec::new();
    for include_path in section.body().values("path") {
        let include_path = gix_config::Path::from(include_path)
            .interpolate(gix_config::path::interpolate::Context {
                git_install_dir: None,
                home_dir: Some(home_dir),
                home_for_user: Some(gix_config::path::interpolate::home_for_user),
            })
            .map_err(|error| {
                let source = source_path
                    .as_deref()
                    .map_or_else(|| "<unknown>".to_owned(), |path| path.display().to_string());
                ConfigError::Git(format!(
                    "could not interpolate Git include path in {source}: {error}"
                ))
            })?;
        let include_path = if include_path.is_absolute() {
            include_path
        } else {
            source_path
                .as_deref()
                .and_then(Path::parent)
                .unwrap_or_else(|| Path::new("."))
                .join(include_path)
        };
        let mut metadata = section.meta().clone();
        metadata.path = Some(include_path);
        metadata.level += 1;
        includes.push(GitIncludeEdge {
            condition: condition.clone(),
            hasconfig_condition: hasconfig_condition.clone(),
            source_path: source_path.clone(),
            metadata,
        });
    }
    Ok(includes)
}

fn hasconfig_condition<'a>(
    condition: &'a str,
    source_path: Option<&Path>,
) -> Result<Option<&'a str>, ConfigError> {
    let Some(rest) = condition.strip_prefix("hasconfig:") else {
        return Ok(None);
    };
    let malformed = rest
        .split_once(':')
        .is_none_or(|(key_pattern, value_pattern)| {
            key_pattern.trim().is_empty() || value_pattern.trim().is_empty()
        });
    if malformed {
        let source =
            source_path.map_or_else(|| "<unknown>".to_owned(), |path| path.display().to_string());
        return Err(ConfigError::Git(format!(
            "malformed hasconfig include condition in {source}: {condition}"
        )));
    }
    Ok(Some(condition))
}

fn git_include_is_enabled(
    edge: &GitIncludeEdge,
    eligible_remote_urls: &[GitRemoteUrl],
    options: gix_config::file::includes::Options<'_>,
) -> Result<bool, ConfigError> {
    if let Some(condition) = edge.hasconfig_condition.as_deref() {
        return Ok(git_hasconfig_condition_matches(
            eligible_remote_urls,
            condition,
        ));
    }
    let Some(condition) = edge.condition.as_deref() else {
        return Ok(true);
    };
    let Some((kind, pattern)) = condition.split_once(':') else {
        return Ok(false);
    };
    match kind {
        "gitdir" => gitdir_condition_matches(pattern, edge.source_path.as_deref(), options, false),
        "gitdir/i" => gitdir_condition_matches(pattern, edge.source_path.as_deref(), options, true),
        _ => Ok(false),
    }
}

fn gitdir_condition_matches(
    condition_path: &str,
    source_path: Option<&Path>,
    options: gix_config::file::includes::Options<'_>,
    ignore_case: bool,
) -> Result<bool, ConfigError> {
    let git_dir = options.conditional.git_dir.ok_or_else(|| {
        ConfigError::Git(
            "could not read Git config: git directory is required for gitdir includes".to_owned(),
        )
    })?;
    let mut pattern = gix_config::Path::from(condition_path)
        .interpolate(options.interpolate)
        .map_err(|error| {
            ConfigError::Git(format!(
                "could not interpolate Git include condition {condition_path}: {error}"
            ))
        })?
        .to_string_lossy()
        .replace('\\', "/");
    if let Some(relative) = pattern.strip_prefix("./") {
        let Some(parent) = source_path.and_then(Path::parent) else {
            if options.err_on_missing_config_path {
                return Err(ConfigError::Git(
                    "could not resolve relative gitdir include without a config path".to_owned(),
                ));
            }
            return Ok(false);
        };
        pattern = parent.join(relative).to_string_lossy().replace('\\', "/");
    } else if !Path::new(&pattern).is_absolute() && !pattern.starts_with('/') {
        pattern.insert_str(0, "**/");
    }
    if pattern.ends_with('/') {
        pattern.push_str("**");
    }
    let mut mode = gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL;
    if ignore_case {
        mode |= gix_glob::wildmatch::Mode::IGNORE_CASE;
    }
    let git_dir_text = git_dir.to_string_lossy().replace('\\', "/");
    if git_glob_matches(pattern.as_bytes(), git_dir_text.as_bytes(), mode) {
        return Ok(true);
    }
    let real_git_dir = gix_path::realpath(git_dir)
        .map_err(|error| ConfigError::Git(format!("could not resolve Git directory: {error}")))?;
    let real_git_dir_text = real_git_dir.to_string_lossy().replace('\\', "/");
    if git_glob_matches(pattern.as_bytes(), real_git_dir_text.as_bytes(), mode) {
        return Ok(true);
    }
    #[cfg(windows)]
    {
        let canonical_git_dir = crate::interlock::canonical_existing_path(git_dir)
            .to_string_lossy()
            .replace('\\', "/");
        let canonical_git_dir_slash = if canonical_git_dir.ends_with('/') {
            canonical_git_dir.clone()
        } else {
            format!("{canonical_git_dir}/")
        };
        let canonical_pattern =
            canonicalize_windows_gitdir_pattern(&pattern).unwrap_or_else(|| pattern.clone());
        for candidate_pattern in [&pattern, &canonical_pattern] {
            for candidate_dir in [&git_dir_text, &canonical_git_dir, &canonical_git_dir_slash] {
                if git_glob_matches(candidate_pattern.as_bytes(), candidate_dir.as_bytes(), mode) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

#[cfg(windows)]
fn canonicalize_windows_gitdir_pattern(pattern: &str) -> Option<String> {
    let prefix_end = pattern
        .find(['*', '?', '['])
        .and_then(|glob_index| pattern[..glob_index].rfind('/'))
        .unwrap_or(pattern.len());
    let literal_prefix = &pattern[..prefix_end];
    if literal_prefix.is_empty() {
        return None;
    }
    let resolved = crate::interlock::canonical_existing_path(Path::new(literal_prefix))
        .to_string_lossy()
        .replace('\\', "/");
    if resolved.eq_ignore_ascii_case(literal_prefix) {
        return None;
    }
    Some(format!("{resolved}{}", &pattern[prefix_end..]))
}

fn git_hasconfig_condition_matches(remote_urls: &[GitRemoteUrl], condition: &str) -> bool {
    let Some(rest) = condition.strip_prefix("hasconfig:") else {
        return false;
    };
    let Some((key_pattern, value_pattern)) = rest.split_once(':') else {
        return false;
    };
    let mut key_parts = key_pattern.split('.');
    let (Some(section_pattern), Some(subsection_pattern), Some(key_name), None) = (
        key_parts.next(),
        key_parts.next(),
        key_parts.next(),
        key_parts.next(),
    ) else {
        return false;
    };
    if !key_name.eq_ignore_ascii_case("url")
        || !git_glob_matches(
            section_pattern.as_bytes(),
            b"remote",
            gix_glob::wildmatch::Mode::IGNORE_CASE,
        )
    {
        return false;
    }
    remote_urls.iter().any(|remote| {
        git_glob_matches(
            subsection_pattern.as_bytes(),
            &remote.subsection,
            gix_glob::wildmatch::Mode::empty(),
        ) && git_glob_matches(
            value_pattern.as_bytes(),
            &remote.value,
            gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
        )
    })
}

fn git_glob_matches(pattern: &[u8], value: &[u8], mode: gix_glob::wildmatch::Mode) -> bool {
    gix_glob::wildmatch(pattern.as_bstr(), value.as_bstr(), mode)
}

fn git_remote_subsection(section: &gix_config::file::SectionRef<'_>) -> Option<Vec<u8>> {
    let section_name = String::from_utf8_lossy(section.header().name().as_ref());
    if section_name.eq_ignore_ascii_case("remote") {
        return section.header().subsection_name().map(|name| name.to_vec());
    }
    section_name
        .split_once('.')
        .filter(|(prefix, suffix)| prefix.eq_ignore_ascii_case("remote") && !suffix.is_empty())
        .map(|(_, suffix)| suffix.as_bytes().to_vec())
}

fn git_remote_urls(config: &gix_config::File) -> Vec<GitRemoteUrl> {
    let mut urls = Vec::new();
    for section in config.sections() {
        let Some(subsection) = git_remote_subsection(&section) else {
            continue;
        };
        urls.extend(
            section
                .body()
                .values("url")
                .into_iter()
                .map(|value| GitRemoteUrl {
                    subsection: subsection.clone(),
                    value: value.to_vec(),
                }),
        );
    }
    urls
}

fn git_file_has_remote_url(config: &gix_config::File) -> bool {
    config.sections().any(|section| {
        git_remote_subsection(&section).is_some() && !section.body().values("url").is_empty()
    })
}

fn git_config_file(
    metadata: &gix_config::file::Metadata,
) -> Result<Option<gix_config::File>, ConfigError> {
    gix_config::File::from_paths_metadata(
        std::iter::once(metadata.clone()),
        gix_config::file::init::Options::default(),
    )
    .map_err(|error| ConfigError::Git(format!("could not read Git config: {error}")))
}

fn default_value(key: ConfigKey) -> Option<&'static str> {
    match key {
        ConfigKey::UserName => Some("soda"),
        ConfigKey::PackClient => Some("SODA-CLIENT"),
        ConfigKey::PushBlocked => Some("false"),
        ConfigKey::CommitBlocked => Some("false"),
        ConfigKey::GritsEnabled => Some("false"),
        ConfigKey::SidequestEnabled => Some("true"),
        ConfigKey::SidequestSetup => Some("auto"),
        ConfigKey::LifecycleHooksEnabled => Some("true"),
        // Operator recovery policy, not proof that the lock owner has stopped.
        ConfigKey::DoctorIndexLockStaleHours => Some("24"),
        ConfigKey::RemoteTraceEnabled => Some("false"),
        ConfigKey::UserEmail
        | ConfigKey::SidequestRoot
        | ConfigKey::SidequestSparse
        | ConfigKey::SidequestFinishCheck
        | ConfigKey::JournalRingMaxBytes
        | ConfigKey::JournalSegmentMaxBytes
        | ConfigKey::JournalOutputPreviewCapBytes
        | ConfigKey::JournalUndoMaxEntries
        | ConfigKey::JournalUndoMaxBytes
        | ConfigKey::JournalUndoMinEntries
        | ConfigKey::RemoteTracePath
        | ConfigKey::UpdateSourceRoot => None,
    }
}

fn validate_config_file(config: &ConfigFile, path: &Path) -> Result<(), ConfigError> {
    if config
        .profile_dir
        .as_deref()
        .is_some_and(|value| value.trim().is_empty() || value.contains('\0'))
    {
        return Err(ConfigError::InvalidField {
            path: path.to_owned(),
            key: "profileDir",
            message: "must be a non-empty path without NUL bytes",
        });
    }
    let fields = [
        (
            ConfigKey::UserName,
            config.user.as_ref().and_then(|value| value.name.as_deref()),
        ),
        (
            ConfigKey::UserEmail,
            config
                .user
                .as_ref()
                .and_then(|value| value.email.as_deref()),
        ),
        (
            ConfigKey::PackClient,
            config
                .pack
                .as_ref()
                .and_then(|value| value.client.as_deref()),
        ),
        (
            ConfigKey::PushBlocked,
            config
                .push
                .as_ref()
                .and_then(|value| value.blocked.as_deref()),
        ),
        (
            ConfigKey::CommitBlocked,
            config
                .commit
                .as_ref()
                .and_then(|value| value.blocked.as_deref()),
        ),
        (
            ConfigKey::GritsEnabled,
            config
                .grits
                .as_ref()
                .and_then(|value| value.enabled.as_deref()),
        ),
        (
            ConfigKey::SidequestEnabled,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.enabled.as_deref()),
        ),
        (
            ConfigKey::SidequestRoot,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.root.as_deref()),
        ),
        (
            ConfigKey::SidequestSetup,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.setup.as_deref()),
        ),
        (
            ConfigKey::SidequestSparse,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.sparse.as_deref()),
        ),
        (
            ConfigKey::SidequestFinishCheck,
            config
                .sidequest
                .as_ref()
                .and_then(|value| value.finish_check.as_deref()),
        ),
        (
            ConfigKey::JournalRingMaxBytes,
            config
                .journal
                .as_ref()
                .and_then(|value| value.ring_max_bytes.as_deref()),
        ),
        (
            ConfigKey::JournalSegmentMaxBytes,
            config
                .journal
                .as_ref()
                .and_then(|value| value.segment_max_bytes.as_deref()),
        ),
        (
            ConfigKey::JournalOutputPreviewCapBytes,
            config
                .journal
                .as_ref()
                .and_then(|value| value.output_preview_cap_bytes.as_deref()),
        ),
        (
            ConfigKey::JournalUndoMaxEntries,
            config
                .journal
                .as_ref()
                .and_then(|value| value.undo.as_ref())
                .and_then(|value| value.max_entries.as_deref()),
        ),
        (
            ConfigKey::JournalUndoMaxBytes,
            config
                .journal
                .as_ref()
                .and_then(|value| value.undo.as_ref())
                .and_then(|value| value.max_bytes.as_deref()),
        ),
        (
            ConfigKey::JournalUndoMinEntries,
            config
                .journal
                .as_ref()
                .and_then(|value| value.undo.as_ref())
                .and_then(|value| value.min_entries.as_deref()),
        ),
        (
            ConfigKey::LifecycleHooksEnabled,
            config
                .lifecycle_hooks
                .as_ref()
                .and_then(|value| value.enabled.as_deref()),
        ),
        (
            ConfigKey::DoctorIndexLockStaleHours,
            config
                .doctor
                .as_ref()
                .and_then(|value| value.index_lock_stale_hours.as_deref()),
        ),
        (
            ConfigKey::RemoteTraceEnabled,
            config
                .remote
                .as_ref()
                .and_then(|value| value.trace.as_ref())
                .and_then(|value| value.enabled.as_deref()),
        ),
        (
            ConfigKey::RemoteTracePath,
            config
                .remote
                .as_ref()
                .and_then(|value| value.trace.as_ref())
                .and_then(|value| value.path.as_deref()),
        ),
        (
            ConfigKey::UpdateSourceRoot,
            config
                .update
                .as_ref()
                .and_then(|value| value.source_root.as_deref()),
        ),
    ];
    for (key, value) in fields {
        if let Some(value) = value {
            if key == ConfigKey::DoctorIndexLockStaleHours {
                parse_index_lock_stale_age(value).map_err(|message| ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message,
                })?;
            }
            if value.trim().is_empty() {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message: "must not be empty.",
                });
            }
            if matches!(
                key,
                ConfigKey::RemoteTracePath | ConfigKey::UpdateSourceRoot
            ) && value.contains('\0')
            {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message: "must not contain NUL bytes.",
                });
            }
            if matches!(
                key,
                ConfigKey::GritsEnabled
                    | ConfigKey::SidequestEnabled
                    | ConfigKey::PushBlocked
                    | ConfigKey::CommitBlocked
                    | ConfigKey::RemoteTraceEnabled
            ) && value != "true"
                && value != "false"
            {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: key.as_str(),
                    message: "must be true or false.",
                });
            }
        }
    }
    if let Some(repo_defaults) = config.repo_defaults.as_ref() {
        for entry in repo_defaults {
            if entry.match_pattern.trim().is_empty() {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: "repoDefaults.match",
                    message: "must not be empty.",
                });
            }
            if entry.values.sidequest_root.is_none()
                && entry.values.sidequest_setup.is_none()
                && entry.values.sidequest_sparse.is_none()
            {
                return Err(ConfigError::InvalidField {
                    path: path.to_owned(),
                    key: "repoDefaults.values",
                    message: "must contain at least one value.",
                });
            }
            for value in [
                entry.values.sidequest_root.as_deref(),
                entry.values.sidequest_setup.as_deref(),
                entry.values.sidequest_sparse.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                if value.trim().is_empty() {
                    return Err(ConfigError::InvalidField {
                        path: path.to_owned(),
                        key: "repoDefaults.values",
                        message: "must not contain empty values.",
                    });
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug)]
pub enum ConfigCommandError {
    Invalid { message: String, hint: String },
    Failed(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ConfigScopeArg {
    Profile,
    Workspace,
}

struct ParsedConfigArgs {
    operation: String,
    operands: Vec<String>,
    scope: Option<ConfigScopeArg>,
    show_origin: bool,
}

struct ConfigPaths {
    home_dir: PathBuf,
    workspace_root: Option<PathBuf>,
    git_root: Option<PathBuf>,
    git_system_path: Option<PathBuf>,
    git_global_path: Option<PathBuf>,
}

pub fn run_cli(repo_root: &Path, args: &[String]) -> Result<Value, ConfigCommandError> {
    let parsed = parse_args(args)?;
    let needs_workspace = parsed.operation == "migrate"
        || parsed.scope == Some(ConfigScopeArg::Workspace)
        || (parsed.scope.is_none() && parsed.operation != "path");
    let (workspace_root, repository_root) = if needs_workspace {
        let repository = GitRepository::discover(repo_root)
            .map_err(|error| ConfigCommandError::Failed(error.to_string()))?;
        let workspace_root = repository.info().worktree.clone().ok_or_else(|| {
            ConfigCommandError::Failed("workspace config requires a repository worktree".to_owned())
        })?;
        let repository_root = repository.info().common_git_dir.parent().ok_or_else(|| {
            ConfigCommandError::Failed("repository common Git directory has no parent".to_owned())
        })?;
        (Some(workspace_root), Some(repository_root.to_owned()))
    } else {
        (None, None)
    };
    run_parsed(
        parsed,
        ConfigPaths {
            home_dir: platform_home_dir()
                .map_err(|error| ConfigCommandError::Failed(error.to_string()))?,
            git_root: workspace_root.clone(),
            workspace_root,
            git_system_path: None,
            git_global_path: None,
        },
        repository_root,
    )
}

#[cfg(test)]
fn run_with_paths(paths: ConfigPaths, args: &[String]) -> Result<Value, ConfigCommandError> {
    run_parsed(parse_args(args)?, paths, None)
}

fn run_parsed(
    parsed: ParsedConfigArgs,
    paths: ConfigPaths,
    repository_root: Option<PathBuf>,
) -> Result<Value, ConfigCommandError> {
    let resolver = ConfigResolver::new(paths.home_dir, paths.workspace_root, BTreeMap::new())
        .with_repository_root(repository_root)
        .with_git_root(paths.git_root)
        .with_git_config_paths(paths.git_system_path, paths.git_global_path);
    let scope = parsed.scope;
    match parsed.operation.as_str() {
        "list" => {
            if !parsed.operands.is_empty() {
                return Err(invalid_usage("Usage: config list [-p|-e] [-g]"));
            }
            let entries = match scope {
                Some(scope) => list_scope(&resolver, scope, parsed.show_origin)?,
                None => resolver
                    .resolve_all()
                    .map_err(config_failure)?
                    .into_iter()
                    .map(|entry| entry_json(entry, parsed.show_origin))
                    .collect(),
            };
            Ok(Value::Array(entries))
        }
        "get" => {
            if parsed.operands.len() != 1 {
                return Err(invalid_usage("Usage: config get <key> [-p|-e] [-g]"));
            }
            let key = parse_key(&parsed.operands[0])?;
            let entry = match scope {
                Some(scope) => get_scope(&resolver, scope, key)?,
                None => resolver.resolve(key).map_err(config_failure)?,
            }
            .ok_or_else(|| ConfigCommandError::Failed(format!("config key {key} is not set.")))?;
            Ok(Value::Array(vec![entry_json(entry, parsed.show_origin)]))
        }
        "set" => {
            if parsed.operands.len() != 2 {
                return Err(invalid_usage("Usage: config set <key> <value> [-p|-e]"));
            }
            let scope = scope.unwrap_or(ConfigScopeArg::Workspace);
            let key = parse_key(&parsed.operands[0])?;
            validate_set(scope, key, &parsed.operands[1])?;
            let path = key_scope_path(&resolver, scope, key)?;
            mutate_config(&path, |config| {
                set_config_value(config, key, &parsed.operands[1]);
                Ok(())
            })?;
            Ok(Value::Array(vec![entry_json(
                ResolvedConfig {
                    key,
                    value: parsed.operands[1].clone(),
                    source: scope.source(),
                    source_path: Some(path),
                },
                true,
            )]))
        }
        "unset" => {
            if parsed.operands.len() != 1 {
                return Err(invalid_usage("Usage: config unset <key> [-p|-e]"));
            }
            let scope = scope.unwrap_or(ConfigScopeArg::Workspace);
            let key = parse_key(&parsed.operands[0])?;
            if key.is_profile_only() && scope != ConfigScopeArg::Profile {
                return Err(invalid(
                    &format!("config key {key} is profile-only."),
                    "Pass -p to update ~/.sd/config.json.",
                ));
            }
            let path = key_scope_path(&resolver, scope, key)?;
            mutate_config(&path, |config| {
                unset_config_value(config, key);
                Ok(())
            })?;
            Ok(Value::Array(vec![json!({
                "key": key.as_str(),
                "scope": scope.as_str(),
                "sourcePath": path.to_string_lossy(),
                "action": "unset",
            })]))
        }
        "path" => {
            if !parsed.operands.is_empty() {
                return Err(invalid_usage("Usage: config path [-p|-e]"));
            }
            let scopes = match scope {
                Some(scope) => vec![scope],
                None => vec![ConfigScopeArg::Profile],
            };
            let entries = scopes
                .into_iter()
                .map(|scope| {
                    let path = scope_path(&resolver, scope)?;
                    Ok(json!({
                        "scope": scope.as_str(),
                        "path": path.to_string_lossy(),
                        "exists": path.exists(),
                    }))
                })
                .collect::<Result<Vec<_>, ConfigCommandError>>()?;
            Ok(Value::Array(entries))
        }
        "migrate" => {
            if !parsed.operands.is_empty() {
                return Err(invalid_usage("Usage: config migrate [-p|-e]"));
            }
            let scope = scope.unwrap_or(ConfigScopeArg::Workspace);
            let imports = [
                ConfigKey::UserName,
                ConfigKey::UserEmail,
                ConfigKey::PackClient,
            ]
            .into_iter()
            .filter_map(|key| match resolver.git_value(key) {
                Ok(Some((value, _))) => Some(Ok((key, value))),
                Ok(None) => None,
                Err(error) => Some(Err(config_failure(error))),
            })
            .collect::<Result<Vec<_>, ConfigCommandError>>()?;
            let path = scope_path(&resolver, scope)?;
            mutate_config(&path, |config| {
                for (key, value) in &imports {
                    set_config_value(config, *key, value);
                }
                Ok(())
            })?;
            if imports.is_empty() {
                return Ok(Value::Array(vec![json!({
                    "scope": scope.as_str(),
                    "action": "migrate",
                    "migrated": 0,
                })]));
            }
            Ok(Value::Array(
                imports
                    .into_iter()
                    .map(|(key, value)| {
                        json!({
                            "key": key.as_str(),
                            "value": value,
                            "scope": scope.as_str(),
                            "sourceType": scope.as_str(),
                            "sourcePath": path.to_string_lossy(),
                        })
                    })
                    .collect(),
            ))
        }
        "repo-defaults" => {
            let subcommand = parsed
                .operands
                .first()
                .map(String::as_str)
                .unwrap_or("list");
            if subcommand != "apply" && scope != Some(ConfigScopeArg::Profile) {
                return Err(invalid(
                    "soda: repo defaults are stored in profile config.",
                    "Use -p with `sd config repo-defaults`.",
                ));
            }
            match subcommand {
                "list" => {
                    if parsed.operands.len() != 1 {
                        return Err(invalid_usage("Usage: config repo-defaults list -p"));
                    }
                    Ok(Value::Array(list_repo_defaults(&resolver)?))
                }
                "set" => {
                    if parsed.operands.len() != 4 {
                        return Err(invalid_usage(
                            "Usage: config repo-defaults set -p <match> <key> <value>",
                        ));
                    }
                    let match_pattern = &parsed.operands[1];
                    let key = parse_repo_default_key(&parsed.operands[2])?;
                    let value = &parsed.operands[3];
                    if match_pattern.trim().is_empty() {
                        return Err(invalid("soda: repo default match cannot be empty.", ""));
                    }
                    if value.trim().is_empty() {
                        return Err(invalid(
                            &format!("soda: repo default {} cannot be empty.", key.as_str()),
                            "",
                        ));
                    }
                    let path = scope_path(&resolver, ConfigScopeArg::Profile)?;
                    mutate_config(&path, |config| {
                        let entries = config.repo_defaults.get_or_insert_with(Vec::new);
                        let entry = entries
                            .iter_mut()
                            .find(|entry| entry.match_pattern == *match_pattern);
                        if let Some(entry) = entry {
                            set_repo_default_value(&mut entry.values, key, value);
                        } else {
                            let mut values = RepoDefaultValues::default();
                            set_repo_default_value(&mut values, key, value);
                            entries.push(RepoDefaultConfig {
                                match_pattern: match_pattern.to_owned(),
                                values,
                            });
                        }
                        Ok(())
                    })?;
                    Ok(Value::Array(vec![json!({
                        "match": match_pattern,
                        "key": key.as_str(),
                        "value": value,
                        "scope": "profile",
                        "sourcePath": path.to_string_lossy(),
                    })]))
                }
                "unset" => {
                    if parsed.operands.len() != 3 {
                        return Err(invalid_usage(
                            "Usage: config repo-defaults unset -p <match> <key>",
                        ));
                    }
                    let match_pattern = &parsed.operands[1];
                    let key = parse_repo_default_key(&parsed.operands[2])?;
                    let path = scope_path(&resolver, ConfigScopeArg::Profile)?;
                    mutate_config(&path, |config| {
                        let remove_repo_defaults = if let Some(entries) =
                            config.repo_defaults.as_mut()
                        {
                            if let Some(entry) = entries
                                .iter_mut()
                                .find(|entry| entry.match_pattern == *match_pattern)
                            {
                                unset_repo_default_value(&mut entry.values, key);
                            }
                            entries.retain(|entry| !repo_default_values_are_empty(&entry.values));
                            entries.is_empty()
                        } else {
                            false
                        };
                        if remove_repo_defaults {
                            config.repo_defaults = None;
                        }
                        Ok(())
                    })?;
                    Ok(Value::Array(vec![json!({
                        "match": match_pattern,
                        "key": key.as_str(),
                        "value": "",
                        "scope": "profile",
                        "sourcePath": path.to_string_lossy(),
                    })]))
                }
                "remove" => {
                    if parsed.operands.len() != 2 {
                        return Err(invalid_usage(
                            "Usage: config repo-defaults remove -p <match>",
                        ));
                    }
                    let match_pattern = &parsed.operands[1];
                    let path = scope_path(&resolver, ConfigScopeArg::Profile)?;
                    mutate_config(&path, |config| {
                        let remove_repo_defaults = if let Some(entries) =
                            config.repo_defaults.as_mut()
                        {
                            entries.retain(|entry| entry.match_pattern != *match_pattern);
                            entries.retain(|entry| !repo_default_values_are_empty(&entry.values));
                            entries.is_empty()
                        } else {
                            false
                        };
                        if remove_repo_defaults {
                            config.repo_defaults = None;
                        }
                        Ok(())
                    })?;
                    Ok(Value::Array(vec![json!({
                        "match": match_pattern,
                        "action": "removed",
                        "scope": "profile",
                        "sourcePath": path.to_string_lossy(),
                    })]))
                }
                operation => Err(invalid(
                    &format!("soda: unknown repo-defaults operation \"{operation}\"."),
                    "Use one of: list, set, unset, remove, apply.",
                )),
            }
        }
        operation => Err(invalid(
            &format!("unknown config operation \"{operation}\"."),
            "Use one of: get, set, unset, list, path, migrate.",
        )),
    }
}

fn parse_args(args: &[String]) -> Result<ParsedConfigArgs, ConfigCommandError> {
    let mut operation = None;
    let mut operands = Vec::new();
    let mut scope = None;
    let mut show_origin = false;

    for argument in args {
        match argument.as_str() {
            "-p" => {
                if scope == Some(ConfigScopeArg::Workspace) {
                    return Err(invalid("choose only one config scope.", ""));
                }
                scope = Some(ConfigScopeArg::Profile);
            }
            "-e" => {
                if scope == Some(ConfigScopeArg::Profile) {
                    return Err(invalid("choose only one config scope.", ""));
                }
                scope = Some(ConfigScopeArg::Workspace);
            }
            "-g" => show_origin = true,
            argument if argument.starts_with('-') => {
                return Err(invalid(
                    &format!("unknown config option \"{argument}\"."),
                    "Run 'sd --help' for usage.",
                ));
            }
            argument if operation.is_none() => operation = Some(argument.to_owned()),
            argument => operands.push(argument.to_owned()),
        }
    }

    Ok(ParsedConfigArgs {
        operation: operation.unwrap_or_else(|| "list".to_owned()),
        operands,
        scope,
        show_origin,
    })
}

fn parse_key(raw: &str) -> Result<ConfigKey, ConfigCommandError> {
    ConfigKey::ALL
        .into_iter()
        .find(|key| key.as_str() == raw)
        .ok_or_else(|| {
            invalid(
                &format!("unknown config key \"{raw}\"."),
                &format!(
                    "Known keys: {}.",
                    ConfigKey::ALL
                        .into_iter()
                        .map(|key| key.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })
}

fn validate_set(
    scope: ConfigScopeArg,
    key: ConfigKey,
    value: &str,
) -> Result<(), ConfigCommandError> {
    if key == ConfigKey::DoctorIndexLockStaleHours {
        parse_index_lock_stale_age(value)
            .map_err(|message| invalid(&format!("config key {key} {message}"), ""))?;
    }
    if value.trim().is_empty() {
        return Err(invalid(&format!("config key {key} cannot be empty."), ""));
    }
    if matches!(
        key,
        ConfigKey::RemoteTracePath | ConfigKey::UpdateSourceRoot
    ) && value.contains('\0')
    {
        return Err(invalid(
            &format!("config key {key} must not contain NUL bytes."),
            "",
        ));
    }
    if key.is_profile_only() && scope != ConfigScopeArg::Profile {
        return Err(invalid(
            &format!("config key {key} is profile-only."),
            "Pass -p to update ~/.sd/config.json.",
        ));
    }
    if matches!(
        key,
        ConfigKey::GritsEnabled
            | ConfigKey::SidequestEnabled
            | ConfigKey::PushBlocked
            | ConfigKey::CommitBlocked
            | ConfigKey::RemoteTraceEnabled
    ) && value != "true"
        && value != "false"
    {
        return Err(invalid(
            &format!("config key {key} must be true or false."),
            "",
        ));
    }
    Ok(())
}

fn list_scope(
    resolver: &ConfigResolver,
    scope: ConfigScopeArg,
    show_origin: bool,
) -> Result<Vec<Value>, ConfigCommandError> {
    let path = scope_path(resolver, scope)?;
    let config = resolver
        .read_config(&path)
        .map_err(config_failure)?
        .unwrap_or(ConfigFile {
            version: CONFIG_VERSION,
            profile_dir: None,
            repo_defaults: None,
            user: None,
            pack: None,
            push: None,
            commit: None,
            grits: None,
            sidequest: None,
            journal: None,
            lifecycle_hooks: None,
            doctor: None,
            remote: None,
            update: None,
        });
    let push = get_scope(resolver, scope, ConfigKey::PushBlocked)?;
    let commit = get_scope(resolver, scope, ConfigKey::CommitBlocked)?;
    Ok(ConfigKey::ALL
        .into_iter()
        .filter(|key| !(scope == ConfigScopeArg::Workspace && key.is_profile_only()))
        .filter_map(|key| {
            if key == ConfigKey::PushBlocked {
                return push.clone().map(|entry| entry_json(entry, show_origin));
            }
            if key == ConfigKey::CommitBlocked {
                return commit.clone().map(|entry| entry_json(entry, show_origin));
            }
            config.value(key).map(|value| {
                entry_json(
                    ResolvedConfig {
                        key,
                        value: value.to_owned(),
                        source: scope.source(),
                        source_path: Some(path.clone()),
                    },
                    show_origin,
                )
            })
        })
        .collect())
}

fn get_scope(
    resolver: &ConfigResolver,
    scope: ConfigScopeArg,
    key: ConfigKey,
) -> Result<Option<ResolvedConfig>, ConfigCommandError> {
    if scope == ConfigScopeArg::Workspace && key.is_profile_only() {
        return Ok(None);
    }
    let path = key_scope_path(resolver, scope, key)?;
    Ok(resolver
        .read_config(&path)
        .map_err(config_failure)?
        .and_then(|config| {
            config.value(key).map(|value| ResolvedConfig {
                key,
                value: value.to_owned(),
                source: scope.source(),
                source_path: Some(path),
            })
        }))
}

fn list_repo_defaults(resolver: &ConfigResolver) -> Result<Vec<Value>, ConfigCommandError> {
    let path = scope_path(resolver, ConfigScopeArg::Profile)?;
    let Some((config, ordered)) = read_config_file_with_order(&path).map_err(config_failure)?
    else {
        return Ok(Vec::new());
    };
    if config.repo_defaults.is_none() {
        return Ok(Vec::new());
    }
    Ok(ordered
        .repo_defaults
        .unwrap_or_default()
        .into_iter()
        .flat_map(|entry| {
            let match_pattern = entry.match_pattern;
            entry.values.0.into_iter().map({
                let source_path = path.to_string_lossy().to_string();
                move |(key, value)| {
                    json!({
                        "match": match_pattern,
                        "key": key,
                        "value": value,
                        "scope": "profile",
                        "sourcePath": source_path,
                    })
                }
            })
        })
        .collect())
}

fn parse_repo_default_key(raw: &str) -> Result<ConfigKey, ConfigCommandError> {
    match raw {
        "sidequest.root" => Ok(ConfigKey::SidequestRoot),
        "sidequest.setup" => Ok(ConfigKey::SidequestSetup),
        "sidequest.sparse" => Ok(ConfigKey::SidequestSparse),
        _ => Err(invalid(
            &format!("soda: repo defaults cannot set \"{raw}\"."),
            "Allowed repo default keys: sidequest.root, sidequest.setup, sidequest.sparse.",
        )),
    }
}

fn set_repo_default_value(values: &mut RepoDefaultValues, key: ConfigKey, value: &str) {
    match key {
        ConfigKey::SidequestRoot => values.sidequest_root = Some(value.to_owned()),
        ConfigKey::SidequestSetup => values.sidequest_setup = Some(value.to_owned()),
        ConfigKey::SidequestSparse => values.sidequest_sparse = Some(value.to_owned()),
        _ => unreachable!("repo-default key parser only returns supported keys"),
    }
}

fn unset_repo_default_value(values: &mut RepoDefaultValues, key: ConfigKey) {
    match key {
        ConfigKey::SidequestRoot => values.sidequest_root = None,
        ConfigKey::SidequestSetup => values.sidequest_setup = None,
        ConfigKey::SidequestSparse => values.sidequest_sparse = None,
        _ => unreachable!("repo-default key parser only returns supported keys"),
    }
}

fn repo_default_values_are_empty(values: &RepoDefaultValues) -> bool {
    values.sidequest_root.is_none()
        && values.sidequest_setup.is_none()
        && values.sidequest_sparse.is_none()
}

fn entry_json(entry: ResolvedConfig, show_origin: bool) -> Value {
    let mut result = serde_json::Map::new();
    result.insert("key".to_owned(), json!(entry.key.as_str()));
    result.insert("value".to_owned(), json!(entry.value));
    if show_origin {
        result.insert("scope".to_owned(), json!(entry.source.as_str()));
        result.insert("sourceType".to_owned(), json!(entry.source.as_str()));
        result.insert(
            "sourcePath".to_owned(),
            json!(entry.source_path.unwrap_or_default().to_string_lossy()),
        );
    }
    Value::Object(result)
}

impl ConfigScopeArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Workspace => "workspace",
        }
    }

    fn source(self) -> ConfigSource {
        match self {
            Self::Profile => ConfigSource::Profile,
            Self::Workspace => ConfigSource::Workspace,
        }
    }
}

impl ConfigSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Profile => "profile",
            Self::Workspace => "workspace",
            Self::Git => "git",
            Self::Cli => "cli",
        }
    }
}

fn scope_path(
    resolver: &ConfigResolver,
    scope: ConfigScopeArg,
) -> Result<PathBuf, ConfigCommandError> {
    match scope {
        ConfigScopeArg::Profile => Ok(resolver.profile_path()),
        ConfigScopeArg::Workspace => resolver.workspace_path().ok_or_else(|| {
            ConfigCommandError::Failed(
                "workspace config requires a git repository. Run from inside a repo, or pass -p for user-level config."
                    .to_owned(),
            )
        }),
    }
}

fn key_scope_path(
    resolver: &ConfigResolver,
    scope: ConfigScopeArg,
    key: ConfigKey,
) -> Result<PathBuf, ConfigCommandError> {
    if scope == ConfigScopeArg::Workspace && key.is_repository_policy() {
        resolver.repository_path().ok_or_else(|| {
            ConfigCommandError::Failed("repository config requires a git repository.".to_owned())
        })
    } else {
        scope_path(resolver, scope)
    }
}

fn mutate_config<F>(path: &Path, mutation: F) -> Result<(), ConfigCommandError>
where
    F: FnOnce(&mut ConfigFile) -> Result<(), ConfigError>,
{
    mutate_config_with_options(path, locks::LockOptions::default(), mutation)
}

fn mutate_config_with_options<F>(
    path: &Path,
    options: locks::LockOptions,
    mutation: F,
) -> Result<(), ConfigCommandError>
where
    F: FnOnce(&mut ConfigFile) -> Result<(), ConfigError>,
{
    let resource = locks::LockResource::config_file(path);
    let result = locks::run_guarded_resource(&resource, options, || {
        let mut config = read_config_file(path)?.unwrap_or_else(|| ConfigFile {
            version: CONFIG_VERSION,
            ..ConfigFile::default()
        });
        mutation(&mut config)?;
        write_json_atomic(path, &config).map_err(|error| ConfigError::Write {
            path: path.to_owned(),
            message: error.to_string(),
        })
    });
    match result {
        Ok(()) => Ok(()),
        Err(GuardedError::Acquire(error)) => Err(ConfigCommandError::Failed(error.to_string())),
        Err(GuardedError::Release(error)) => Err(ConfigCommandError::Failed(error.to_string())),
        Err(GuardedError::Operation(error)) => Err(config_failure(error)),
        Err(GuardedError::Compromised(error)) => Err(ConfigCommandError::Failed(error.to_string())),
    }
}

fn set_config_value(config: &mut ConfigFile, key: ConfigKey, value: &str) {
    match key {
        ConfigKey::UserName => {
            config.user.get_or_insert_with(UserConfig::default).name = Some(value.to_owned())
        }
        ConfigKey::UserEmail => {
            config.user.get_or_insert_with(UserConfig::default).email = Some(value.to_owned())
        }
        ConfigKey::PackClient => {
            config.pack.get_or_insert_with(PackConfig::default).client = Some(value.to_owned())
        }
        ConfigKey::PushBlocked => {
            config.push.get_or_insert_with(PushConfig::default).blocked = Some(value.to_owned())
        }
        ConfigKey::CommitBlocked => {
            config
                .commit
                .get_or_insert_with(CommitConfig::default)
                .blocked = Some(value.to_owned())
        }
        ConfigKey::GritsEnabled => {
            config
                .grits
                .get_or_insert_with(GritsConfig::default)
                .enabled = Some(value.to_owned())
        }
        ConfigKey::SidequestEnabled => {
            config
                .sidequest
                .get_or_insert_with(SidequestConfig::default)
                .enabled = Some(value.to_owned())
        }
        ConfigKey::SidequestRoot => {
            config
                .sidequest
                .get_or_insert_with(SidequestConfig::default)
                .root = Some(value.to_owned())
        }
        ConfigKey::SidequestSetup => {
            config
                .sidequest
                .get_or_insert_with(SidequestConfig::default)
                .setup = Some(value.to_owned())
        }
        ConfigKey::SidequestSparse => {
            config
                .sidequest
                .get_or_insert_with(SidequestConfig::default)
                .sparse = Some(value.to_owned())
        }
        ConfigKey::SidequestFinishCheck => {
            config
                .sidequest
                .get_or_insert_with(SidequestConfig::default)
                .finish_check = Some(value.to_owned())
        }
        ConfigKey::JournalRingMaxBytes => {
            config
                .journal
                .get_or_insert_with(JournalConfig::default)
                .ring_max_bytes = Some(value.to_owned())
        }
        ConfigKey::JournalSegmentMaxBytes => {
            config
                .journal
                .get_or_insert_with(JournalConfig::default)
                .segment_max_bytes = Some(value.to_owned())
        }
        ConfigKey::JournalOutputPreviewCapBytes => {
            config
                .journal
                .get_or_insert_with(JournalConfig::default)
                .output_preview_cap_bytes = Some(value.to_owned())
        }
        ConfigKey::JournalUndoMaxEntries => {
            config
                .journal
                .get_or_insert_with(JournalConfig::default)
                .undo
                .get_or_insert_with(UndoConfig::default)
                .max_entries = Some(value.to_owned())
        }
        ConfigKey::JournalUndoMaxBytes => {
            config
                .journal
                .get_or_insert_with(JournalConfig::default)
                .undo
                .get_or_insert_with(UndoConfig::default)
                .max_bytes = Some(value.to_owned())
        }
        ConfigKey::JournalUndoMinEntries => {
            config
                .journal
                .get_or_insert_with(JournalConfig::default)
                .undo
                .get_or_insert_with(UndoConfig::default)
                .min_entries = Some(value.to_owned())
        }
        ConfigKey::LifecycleHooksEnabled => {
            config
                .lifecycle_hooks
                .get_or_insert_with(LifecycleHooksConfig::default)
                .enabled = Some(value.to_owned())
        }
        ConfigKey::DoctorIndexLockStaleHours => {
            config
                .doctor
                .get_or_insert_with(DoctorConfig::default)
                .index_lock_stale_hours = Some(value.to_owned())
        }
        ConfigKey::RemoteTraceEnabled => {
            config
                .remote
                .get_or_insert_with(RemoteConfig::default)
                .trace
                .get_or_insert_with(RemoteTraceConfig::default)
                .enabled = Some(value.to_owned())
        }
        ConfigKey::RemoteTracePath => {
            config
                .remote
                .get_or_insert_with(RemoteConfig::default)
                .trace
                .get_or_insert_with(RemoteTraceConfig::default)
                .path = Some(value.to_owned())
        }
        ConfigKey::UpdateSourceRoot => {
            config
                .update
                .get_or_insert_with(UpdateConfig::default)
                .source_root = Some(value.to_owned())
        }
    }
}

fn unset_config_value(config: &mut ConfigFile, key: ConfigKey) {
    match key {
        ConfigKey::UserName => config.user.as_mut().map(|value| value.name = None),
        ConfigKey::UserEmail => config.user.as_mut().map(|value| value.email = None),
        ConfigKey::PackClient => config.pack.as_mut().map(|value| value.client = None),
        ConfigKey::PushBlocked => config.push.as_mut().map(|value| value.blocked = None),
        ConfigKey::CommitBlocked => config.commit.as_mut().map(|value| value.blocked = None),
        ConfigKey::GritsEnabled => config.grits.as_mut().map(|value| value.enabled = None),
        ConfigKey::SidequestEnabled => config.sidequest.as_mut().map(|value| value.enabled = None),
        ConfigKey::SidequestRoot => config.sidequest.as_mut().map(|value| value.root = None),
        ConfigKey::SidequestSetup => config.sidequest.as_mut().map(|value| value.setup = None),
        ConfigKey::SidequestSparse => config.sidequest.as_mut().map(|value| value.sparse = None),
        ConfigKey::SidequestFinishCheck => config
            .sidequest
            .as_mut()
            .map(|value| value.finish_check = None),
        ConfigKey::JournalRingMaxBytes => config
            .journal
            .as_mut()
            .map(|value| value.ring_max_bytes = None),
        ConfigKey::JournalSegmentMaxBytes => config
            .journal
            .as_mut()
            .map(|value| value.segment_max_bytes = None),
        ConfigKey::JournalOutputPreviewCapBytes => config
            .journal
            .as_mut()
            .map(|value| value.output_preview_cap_bytes = None),
        ConfigKey::JournalUndoMaxEntries => config
            .journal
            .as_mut()
            .and_then(|value| value.undo.as_mut())
            .map(|value| value.max_entries = None),
        ConfigKey::JournalUndoMaxBytes => config
            .journal
            .as_mut()
            .and_then(|value| value.undo.as_mut())
            .map(|value| value.max_bytes = None),
        ConfigKey::JournalUndoMinEntries => config
            .journal
            .as_mut()
            .and_then(|value| value.undo.as_mut())
            .map(|value| value.min_entries = None),
        ConfigKey::LifecycleHooksEnabled => config
            .lifecycle_hooks
            .as_mut()
            .map(|value| value.enabled = None),
        ConfigKey::DoctorIndexLockStaleHours => config
            .doctor
            .as_mut()
            .map(|value| value.index_lock_stale_hours = None),
        ConfigKey::RemoteTraceEnabled => config
            .remote
            .as_mut()
            .and_then(|value| value.trace.as_mut())
            .map(|value| value.enabled = None),
        ConfigKey::RemoteTracePath => config
            .remote
            .as_mut()
            .and_then(|value| value.trace.as_mut())
            .map(|value| value.path = None),
        ConfigKey::UpdateSourceRoot => config.update.as_mut().map(|value| value.source_root = None),
    };
    if config.user.as_ref().is_some_and(UserConfig::is_empty) {
        config.user = None;
    }
    if config.pack.as_ref().is_some_and(PackConfig::is_empty) {
        config.pack = None;
    }
    if config.push.as_ref().is_some_and(PushConfig::is_empty) {
        config.push = None;
    }
    if config
        .commit
        .as_ref()
        .is_some_and(|value| value.blocked.is_none())
    {
        config.commit = None;
    }
    if config.grits.as_ref().is_some_and(GritsConfig::is_empty) {
        config.grits = None;
    }
    if config
        .sidequest
        .as_ref()
        .is_some_and(SidequestConfig::is_empty)
    {
        config.sidequest = None;
    }
    if config.journal.as_ref().is_some_and(JournalConfig::is_empty) {
        config.journal = None;
    }
    if config
        .lifecycle_hooks
        .as_ref()
        .is_some_and(LifecycleHooksConfig::is_empty)
    {
        config.lifecycle_hooks = None;
    }
    if config
        .doctor
        .as_ref()
        .is_some_and(|value| value.index_lock_stale_hours.is_none())
    {
        config.doctor = None;
    }
    if let Some(remote) = config.remote.as_mut() {
        if remote
            .trace
            .as_ref()
            .is_some_and(RemoteTraceConfig::is_empty)
        {
            remote.trace = None;
        }
    }
    if config.remote.as_ref().is_some_and(RemoteConfig::is_empty) {
        config.remote = None;
    }
    if config.update.as_ref().is_some_and(UpdateConfig::is_empty) {
        config.update = None;
    }
}

fn invalid(message: &str, hint: &str) -> ConfigCommandError {
    ConfigCommandError::Invalid {
        message: message.to_owned(),
        hint: hint.to_owned(),
    }
}

fn invalid_usage(message: &str) -> ConfigCommandError {
    invalid(message, "Run 'sd --help' for usage.")
}

fn config_failure(error: ConfigError) -> ConfigCommandError {
    ConfigCommandError::Failed(error.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    #[path = "../../repo_defaults_contract_tests.rs"]
    pub(crate) mod repo_defaults_contract_tests;
    #[path = "../../repo_defaults_crud_contract_tests.rs"]
    pub(crate) mod repo_defaults_crud_contract_tests;
    #[path = "../../repo_defaults_json_parse_contract_tests.rs"]
    pub(crate) mod repo_defaults_json_parse_contract_tests;
    #[path = "../../repo_defaults_json_parse_overwritten_member_contract_tests.rs"]
    pub(crate) mod repo_defaults_json_parse_overwritten_member_contract_tests;

    use super::{
        profile_config_path, run_with_paths, workspace_config_path, ConfigCommandError,
        ConfigError, ConfigKey, ConfigPaths, ConfigResolver, ConfigSource,
    };
    use crate::test_support::{Required, RequiredErr};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    #[test]
    fn index_lock_age_config_parser_checks_hours_and_overflow() {
        for hours in [1, 24, 48, u64::MAX / 3_600] {
            assert_eq!(
                super::parse_index_lock_stale_age(&hours.to_string()).required("valid hours"),
                std::time::Duration::from_secs(hours * 3_600)
            );
        }
        for value in ["0", "-1", "1.5", "abc", "18446744073709551615"] {
            assert_eq!(
                super::parse_index_lock_stale_age(value).required_err("invalid hours"),
                "must be a positive whole number of hours representable in seconds."
            );
        }
    }

    #[test]
    fn legacy_workspace_routing_is_rejected_until_doctor_migrates() {
        let root = fixture_root();
        let path = root.join("config.json");
        write_config(&path, r#"{"profileDir":"fixture-profile"}"#);

        let err = super::parse_config_file(r#"{"profileDir":"fixture-profile"}"#, &path)
            .required_err("normal read must reject versionless routing config");
        assert!(matches!(err, ConfigError::MissingVersion { .. }));
        assert!(err.to_string().contains("sd doctor fix"));
        assert!(
            super::inspect_legacy_workspace_routing_config(&path).required("detect legacy routing")
        );
        assert!(
            super::migrate_legacy_workspace_routing_config_for_doctor(&path)
                .required("doctor migrates legacy routing")
        );

        let migrated_text = fs::read_to_string(&path).required("read migrated config");
        let mut config =
            super::parse_config_file(&migrated_text, &path).required("read migrated routing");
        super::validate_config_file(&config, &path).required("validate migrated routing");
        super::set_config_value(&mut config, ConfigKey::PushBlocked, "true");
        super::set_config_value(&mut config, ConfigKey::CommitBlocked, "true");
        let serialized = serde_json::to_string(&config).required("serialize native settings");
        let value: Value = serde_json::from_str(&serialized).required("inspect native settings");
        assert_eq!(value["version"], super::CONFIG_VERSION);
        assert_eq!(value["profileDir"], "fixture-profile");
        let restored =
            super::parse_config_file(&serialized, &path).required("read updated settings");
        assert_eq!(restored.value(ConfigKey::PushBlocked), Some("true"));
        assert_eq!(restored.value(ConfigKey::CommitBlocked), Some("true"));
        assert_eq!(restored.profile_dir.as_deref(), Some("fixture-profile"));
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn legacy_workspace_routing_refuses_mixed_settings_and_invalid_versions() {
        let path = Path::new("config.json");
        let mixed = super::parse_config_file(
            r#"{"profileDir":"fixture-profile","push":{"blocked":true}}"#,
            path,
        )
        .required_err("unversioned settings must retain strict validation");
        assert!(matches!(mixed, ConfigError::MissingVersion { .. }));
        let native =
            super::parse_config_file(r#"{"version":null,"profileDir":"fixture-profile"}"#, path)
                .required_err("native version must not fall back to routing");
        assert!(matches!(native, ConfigError::InvalidVersion { .. }));
        let invalid = super::parse_config_file(r#"{"version":1,"profileDir":""}"#, path)
            .required("parse invalid routing shape");
        let error =
            super::validate_config_file(&invalid, path).required_err("reject empty routing path");
        assert!(matches!(
            error,
            ConfigError::InvalidField {
                key: "profileDir",
                ..
            }
        ));
    }

    fn write_config(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().required("config parent")).required("config directory");
        fs::write(path, contents).required("config file");
    }

    fn fixture_root() -> PathBuf {
        std::env::temp_dir().join(format!(
            "soda-config-service-contract-{}",
            uuid::Uuid::new_v4()
        ))
    }

    fn assert_unsupported_version(error: ConfigError, path: &Path, version: u64) {
        match error {
            ConfigError::UnsupportedVersion {
                path: error_path,
                found,
            } => {
                assert_eq!(error_path, path);
                assert_eq!(found, version);
            }
            other => panic!("expected unsupported version, got {other:?}"),
        }
    }

    #[test]
    fn repository_block_config_round_trip_and_profile_defaults() {
        for key in ["push.blocked", "commit.blocked"] {
            let temporary = fixture_root();
            let home = temporary.join("home");
            let workspace = temporary.join("repo");
            let run = |args: &[&str]| {
                run_with_paths(
                    ConfigPaths {
                        home_dir: home.clone(),
                        workspace_root: Some(workspace.clone()),
                        git_root: None,
                        git_system_path: None,
                        git_global_path: None,
                    },
                    &args
                        .iter()
                        .map(|argument| (*argument).to_owned())
                        .collect::<Vec<_>>(),
                )
            };
            assert_eq!(
                run(&["get", key]).required("default policy")[0]["value"],
                "false"
            );
            run(&["set", key, "true", "-p"]).required("profile policy");
            assert_eq!(
                run(&["get", key, "-g"]).required("inherited policy")[0]["scope"],
                "profile"
            );
            run(&["set", key, "false"]).required("repo override");
            let listed = run(&["list", "-e", "-g"]).required("list repo policy");
            assert_eq!(listed[0]["key"], key);
            assert_eq!(listed[0]["value"], "false");
            assert_eq!(listed[0]["scope"], "workspace");
            run(&["unset", key]).required("unset repo override");
            assert_eq!(
                run(&["get", key]).required("restored profile policy")[0]["value"],
                "true"
            );
            run(&["unset", key, "-p"]).required("unset profile policy");
            assert_eq!(
                run(&["get", key]).required("restored default")[0]["value"],
                "false"
            );
            assert_eq!(
                serde_json::from_str::<Value>(
                    &fs::read_to_string(workspace_config_path(&workspace))
                        .required("read cleared repo policy")
                )
                .required("parse cleared repo policy"),
                json!({"version": 1})
            );
            fs::remove_dir_all(&temporary).required("remove push config fixture");
        }
    }

    #[test]
    fn repository_block_config_rejects_invalid_cli_and_file_values() {
        for (policy_key, group) in [
            (ConfigKey::PushBlocked, "push"),
            (ConfigKey::CommitBlocked, "commit"),
        ] {
            let temporary = fixture_root();
            let home = temporary.join("home");
            let workspace = temporary.join("repo");
            let invalid = run_with_paths(
                ConfigPaths {
                    home_dir: home.clone(),
                    workspace_root: Some(workspace.clone()),
                    git_root: None,
                    git_system_path: None,
                    git_global_path: None,
                },
                &[
                    "set".to_owned(),
                    policy_key.as_str().to_owned(),
                    "yes".to_owned(),
                ],
            )
            .required_err("reject invalid push value");
            assert!(matches!(invalid, ConfigCommandError::Invalid { .. }));
            let path = workspace_config_path(&workspace);
            let mut document = json!({"version": 1});
            document[group] = json!({"blocked": "yes"});
            write_config(&path, &document.to_string());
            let invalid = ConfigResolver::new(home, Some(workspace), BTreeMap::new())
                .resolve(policy_key)
                .required_err("reject invalid stored push value");
            assert!(matches!(
                invalid,
                ConfigError::InvalidField { key, .. } if key == policy_key.as_str()
            ));
            fs::remove_dir_all(&temporary).required("remove invalid push config fixture");
        }
    }

    #[test]
    fn git_identity_defaults_policy_uses_git_boolean_semantics() {
        let temporary = fixture_root();
        let root = temporary.join("repo");
        let repository = git2::Repository::init(&root).required("initialize policy repository");
        let config_path = repository.path().join("config");
        let original = fs::read_to_string(&config_path).required("policy fixture config");
        let resolver =
            ConfigResolver::new(temporary.join("home"), Some(root.clone()), BTreeMap::new())
                .with_git_root(Some(root))
                .with_git_config_paths(
                    Some(temporary.join("system")),
                    Some(temporary.join("global")),
                );
        let mut observed = Vec::new();
        for (setting, expected) in [
            ("", false),
            ("[user]\nuseConfigOnly\n", true),
            ("[user]\nuseConfigOnly =\n", false),
            ("[user]\nuseConfigOnly = yes\n", true),
            ("[user]\nuseConfigOnly = off\n", false),
        ] {
            fs::write(&config_path, format!("{original}{setting}"))
                .required("write owned policy form");
            observed.push((
                setting,
                expected,
                resolver.git_identity_defaults_forbidden(),
            ));
        }
        fs::write(
            &config_path,
            format!("{original}[user]\nuseConfigOnly = invalid\n"),
        )
        .required("write malformed owned policy");
        let malformed = resolver.git_identity_defaults_forbidden();
        drop(repository);
        fs::remove_dir_all(&temporary).required("remove owned policy fixture");
        for (setting, expected, value) in observed {
            assert_eq!(
                value.required("read Git Boolean policy"),
                expected,
                "G9_GIT_BOOLEAN_POLICY: {setting:?}"
            );
        }
        assert!(
            matches!(malformed, Err(ConfigError::Git(_))),
            "G9_GIT_BOOLEAN_ERROR"
        );
    }

    #[test]
    fn linked_worktree_identity_uses_common_git_config() {
        let temporary = fixture_root();
        let root = temporary.join("repo");
        let linked = temporary.join("linked");
        let repository = git2::Repository::init(&root).required("initialize identity repository");
        let mut config = repository.config().required("identity Git config");
        config
            .set_str("user.name", "Marcus Markiewicz")
            .required("Git identity name");
        config
            .set_str("user.email", "audit@example.invalid")
            .required("Git identity email");
        drop(config);
        let tree_id = repository
            .index()
            .required("identity index")
            .write_tree()
            .required("identity tree");
        let tree = repository
            .find_tree(tree_id)
            .required("identity tree object");
        let signature = git2::Signature::now("Marcus Markiewicz", "audit@example.invalid")
            .required("identity seed signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
            .required("identity seed");
        repository
            .worktree("linked", &linked, None)
            .required("linked identity worktree");
        let source = repository.path().join("config");
        let resolver = ConfigResolver::new(temporary.join("home"), Some(root), BTreeMap::new())
            .with_git_root(Some(linked));
        let observed = [ConfigKey::UserName, ConfigKey::UserEmail].map(|key| {
            resolver
                .resolve(key)
                .required("resolve linked identity")
                .map(|value| {
                    (
                        value.value,
                        value.source == ConfigSource::Git,
                        value.source_path.as_ref() == Some(&source),
                    )
                })
        });
        drop(tree);
        drop(repository);
        fs::remove_dir_all(&temporary).required("remove linked identity fixture");
        assert_eq!(
            observed,
            [
                Some(("Marcus Markiewicz".to_owned(), true, true)),
                Some(("audit@example.invalid".to_owned(), true, true)),
            ],
            "G9_LINKED_GIT_IDENTITY"
        );
    }

    #[test]
    fn repository_block_config_is_shared_across_linked_worktrees() {
        for key in ["push.blocked", "commit.blocked"] {
            let temporary = fixture_root();
            let root = temporary.join("repo");
            let linked = temporary.join("linked");
            let repository =
                git2::Repository::init(&root).required("initialize shared policy repository");
            let tree_id = repository
                .index()
                .required("open initial index")
                .write_tree()
                .required("initial tree");
            let tree = repository.find_tree(tree_id).required("read initial tree");
            let signature = git2::Signature::now("Marcus Markiewicz", "supermem613@example.test")
                .required("fixture signature");
            repository
                .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
                .required("initial commit");
            repository
                .worktree("linked", &linked, None)
                .required("create linked worktree");
            let run = |root: &Path, args: &[&str]| {
                super::run_cli(
                    root,
                    &args
                        .iter()
                        .map(|argument| (*argument).to_owned())
                        .collect::<Vec<_>>(),
                )
                .required("shared policy command")
            };
            run(&root, &["set", key, "true"]);
            let source = fs::canonicalize(workspace_config_path(&root))
                .required("canonical shared config path");
            let source_path = |row: &Value| {
                fs::canonicalize(Path::new(
                    row["sourcePath"].as_str().required("config source path"),
                ))
                .required("canonical config source")
            };
            let value = run(&linked, &["get", key, "-g"]);
            assert_eq!(value[0]["value"], "true");
            assert_eq!(source_path(&value[0]), source);
            let value = run(&linked, &["set", key, "false"]);
            assert_eq!(source_path(&value[0]), source);
            assert_eq!(run(&root, &["get", key])[0]["value"], "false");
            run(&linked, &["set", "pack.client", "LINKED"]);
            let listed = run(&linked, &["list", "-e", "-g"]);
            let policy = listed
                .as_array()
                .required("shared config list")
                .iter()
                .find(|row| row["key"] == key)
                .required("shared push row");
            assert_eq!(source_path(policy), source);
            let local = listed
                .as_array()
                .required("local config list")
                .iter()
                .find(|row| row["key"] == "pack.client")
                .required("local pack row");
            assert_eq!(
                source_path(local),
                fs::canonicalize(workspace_config_path(&linked))
                    .required("canonical local config path")
            );
            run(&linked, &["unset", key]);
            assert_eq!(
                serde_json::from_str::<Value>(
                    &fs::read_to_string(workspace_config_path(&root))
                        .required("read cleared shared policy")
                )
                .required("parse cleared shared policy"),
                json!({"version": 1})
            );
            drop(tree);
            drop(repository);
            fs::remove_dir_all(&temporary).required("remove shared push config fixture");
        }
    }

    #[test]
    fn commit_block_config_reports_parse_and_read_errors_on_fresh_reads() {
        let temporary = fixture_root();
        let workspace = temporary.join("repo");
        let path = workspace_config_path(&workspace);
        let resolver =
            ConfigResolver::new(temporary.join("home"), Some(workspace), BTreeMap::new());
        write_config(&path, r#"{"version":1,"commit":{"blocked":"false"}}"#);
        assert_eq!(
            resolver
                .resolve(ConfigKey::CommitBlocked)
                .required("read false policy")
                .required("resolved false policy")
                .value,
            "false"
        );
        write_config(&path, "{ malformed");
        assert!(matches!(
            resolver
                .resolve(ConfigKey::CommitBlocked)
                .required_err("report malformed config"),
            ConfigError::Parse { .. }
        ));
        fs::remove_file(&path).required("replace config with unreadable entry");
        fs::create_dir(&path).required("create directory at config path");
        assert!(matches!(
            resolver
                .resolve(ConfigKey::CommitBlocked)
                .required_err("report unreadable config"),
            ConfigError::Read { .. }
        ));
        fs::remove_dir_all(&temporary).required("remove read-error fixture");
    }

    #[test]
    fn repo_defaults_list_preserves_source_order() {
        let root = fixture_root();
        let home_dir = root.join("home");
        let profile_path = home_dir.join(".sd").join("config.json");
        write_config(
            &profile_path,
            r#"{
                "version": 1,
                "repoDefaults": [
                    {
                        "match": "example/*",
                        "values": {
                            "sidequest.sparse": "profile-sparse",
                            "sidequest.root": "profile-root",
                            "sidequest.setup": "profile-setup"
                        }
                    },
                    {
                        "match": "other/*",
                        "values": {
                            "sidequest.setup": "other-setup",
                            "sidequest.root": "other-root"
                        }
                    }
                ]
            }"#,
        );

        let records = run_with_paths(
            ConfigPaths {
                home_dir,
                workspace_root: None,
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &[
                "repo-defaults".to_owned(),
                "list".to_owned(),
                "-p".to_owned(),
            ],
        )
        .required("repo defaults list");

        assert_eq!(
            records,
            json!([
                {
                    "match": "example/*",
                    "key": "sidequest.sparse",
                    "value": "profile-sparse",
                    "scope": "profile",
                    "sourcePath": profile_path.to_string_lossy().to_string(),
                },
                {
                    "match": "example/*",
                    "key": "sidequest.root",
                    "value": "profile-root",
                    "scope": "profile",
                    "sourcePath": profile_path.to_string_lossy().to_string(),
                },
                {
                    "match": "example/*",
                    "key": "sidequest.setup",
                    "value": "profile-setup",
                    "scope": "profile",
                    "sourcePath": profile_path.to_string_lossy().to_string(),
                },
                {
                    "match": "other/*",
                    "key": "sidequest.setup",
                    "value": "other-setup",
                    "scope": "profile",
                    "sourcePath": profile_path.to_string_lossy().to_string(),
                },
                {
                    "match": "other/*",
                    "key": "sidequest.root",
                    "value": "other-root",
                    "scope": "profile",
                    "sourcePath": profile_path.to_string_lossy().to_string(),
                },
            ])
        );

        fs::remove_dir_all(root).required("remove repo defaults source order directory");
    }

    #[test]
    fn repo_defaults_list_requires_explicit_subcommand() {
        let root = fixture_root();
        let home_dir = root.join("home");
        write_config(
            &home_dir.join(".sd").join("config.json"),
            r#"{"version": 1}"#,
        );

        let error = run_with_paths(
            ConfigPaths {
                home_dir,
                workspace_root: None,
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &["repo-defaults".to_owned(), "-p".to_owned()],
        )
        .required_err("repo defaults explicit list subcommand");

        match error {
            ConfigCommandError::Invalid { message, .. } => {
                assert_eq!(message, "Usage: config repo-defaults list -p");
            }
            other => panic!("expected explicit list usage error, got {other:?}"),
        }

        fs::remove_dir_all(root).required("remove repo defaults explicit list directory");
    }

    #[test]
    fn repo_defaults_list_requires_profile_scope() {
        let root = fixture_root();
        let home_dir = root.join("home");
        write_config(
            &home_dir.join(".sd").join("config.json"),
            r#"{"version": 1}"#,
        );

        let error = run_with_paths(
            ConfigPaths {
                home_dir,
                workspace_root: None,
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &["repo-defaults".to_owned(), "list".to_owned()],
        )
        .required_err("repo defaults profile scope");

        match error {
            ConfigCommandError::Invalid { message, hint } => {
                assert_eq!(message, "soda: repo defaults are stored in profile config.");
                assert_eq!(hint, "Use -p with `sd config repo-defaults`.");
            }
            other => panic!("expected profile-only error, got {other:?}"),
        }

        fs::remove_dir_all(root).required("remove repo defaults profile scope directory");
    }

    pub(crate) fn config_service_contract() {
        let root = fixture_root();
        let home_dir = root.join("home");
        let workspace_root = root.join("repo");
        write_config(
            &home_dir.join(".sd").join("config.json"),
            r#"{
                "version": 1,
                "user": {"name": "profile-name"},
                "sidequest": {
                    "root": "profile-root",
                    "setup": "profile-setup",
                    "sparse": "profile-sparse"
                },
                "grits": {"enabled": "true"}
            }"#,
        );
        write_config(
            &workspace_root.join(".sd").join("config.json"),
            r#"{
                "version": 1,
                "user": {"name": "workspace-name"},
                "sidequest": {"root": "workspace-root"},
                "grits": {"enabled": "false"}
            }"#,
        );

        let mut cli_overrides = BTreeMap::new();
        cli_overrides.insert(ConfigKey::UserName, "cli-name".to_owned());
        cli_overrides.insert(ConfigKey::SidequestSetup, "cli-setup".to_owned());
        cli_overrides.insert(ConfigKey::GritsEnabled, "false".to_owned());
        let resolver = ConfigResolver::new(
            home_dir.clone(),
            Some(workspace_root.clone()),
            cli_overrides,
        );

        let user_name = resolver
            .resolve(ConfigKey::UserName)
            .required("user.name")
            .required("user.name value");
        assert_eq!(user_name.value, "cli-name");
        assert_eq!(user_name.source, ConfigSource::Cli);

        let sidequest_root = resolver
            .resolve(ConfigKey::SidequestRoot)
            .required("sidequest.root")
            .required("sidequest.root value");
        assert_eq!(sidequest_root.value, "workspace-root");
        assert_eq!(sidequest_root.source, ConfigSource::Workspace);

        let sidequest_setup = resolver
            .resolve(ConfigKey::SidequestSetup)
            .required("sidequest.setup")
            .required("sidequest.setup value");
        assert_eq!(sidequest_setup.value, "cli-setup");
        assert_eq!(sidequest_setup.source, ConfigSource::Cli);

        let sidequest_sparse = resolver
            .resolve(ConfigKey::SidequestSparse)
            .required("sidequest.sparse")
            .required("sidequest.sparse value");
        assert_eq!(sidequest_sparse.value, "profile-sparse");
        assert_eq!(sidequest_sparse.source, ConfigSource::Profile);

        let pack_client = resolver
            .resolve(ConfigKey::PackClient)
            .required("pack.client")
            .required("pack.client default");
        assert_eq!(pack_client.value, "SODA-CLIENT");
        assert_eq!(pack_client.source, ConfigSource::Default);

        let grits = resolver
            .resolve(ConfigKey::GritsEnabled)
            .required("grits.enabled")
            .required("grits.enabled value");
        assert_eq!(grits.value, "true");
        assert_eq!(grits.source, ConfigSource::Profile);

        let invalid_profile = root.join("invalid-profile");
        let invalid_profile_path = invalid_profile.join(".sd").join("config.json");
        write_config(&invalid_profile_path, r#"{"version": 2}"#);
        let profile_shadowed_resolver = ConfigResolver::new(
            invalid_profile,
            Some(workspace_root.clone()),
            BTreeMap::new(),
        );
        let error = profile_shadowed_resolver
            .resolve(ConfigKey::UserName)
            .required_err("unsupported profile version must fail");
        assert_unsupported_version(error, &invalid_profile_path, 2);

        let invalid_workspace = root.join("invalid-workspace");
        let invalid_workspace_path = invalid_workspace.join(".sd").join("config.json");
        write_config(&invalid_workspace_path, r#"{"version": 3}"#);
        let mut cli_override = BTreeMap::new();
        cli_override.insert(ConfigKey::UserName, "cli-name".to_owned());
        let workspace_shadowed_resolver = ConfigResolver::new(
            home_dir.clone(),
            Some(invalid_workspace.clone()),
            cli_override,
        );
        let error = workspace_shadowed_resolver
            .resolve(ConfigKey::UserName)
            .required_err("unsupported workspace version must fail");
        assert_unsupported_version(error, &invalid_workspace_path, 3);

        let profile_only_resolver =
            ConfigResolver::new(home_dir, Some(invalid_workspace), BTreeMap::new());
        let error = profile_only_resolver
            .resolve(ConfigKey::GritsEnabled)
            .required_err("unsupported workspace version must fail for grits");
        assert_unsupported_version(error, &invalid_workspace_path, 3);

        fs::remove_dir_all(root).required("remove config test directory");
    }

    pub(crate) fn config_cli_contract() {
        let root = fixture_root();
        let home_dir = root.join("home");
        let workspace_root = root.join("repo");
        fs::create_dir_all(&workspace_root).required("create config CLI workspace");
        let repository =
            git2::Repository::init(&workspace_root).required("initialize config CLI repository");
        let git_dir = workspace_root.join(".git");
        let git_dir_for_include = git_dir.to_string_lossy().replace('\\', "/");
        let system_git_path = root.join("system.gitconfig");
        let system_parent_path = root.join("system-parent.gitconfig");
        let system_conditional_path = root.join("system-conditional.gitconfig");
        let global_git_path = home_dir.join(".gitconfig");
        let global_parent_path = root.join("global-parent.gitconfig");
        let global_hasconfig_path = root.join("global-hasconfig.gitconfig");
        let global_hasconfig_nested_path = root.join("global-hasconfig-nested.gitconfig");
        let global_ordinary_remote_path = root.join("global-ordinary-remote.gitconfig");
        let local_git_path = git_dir.join("config");
        let local_parent_path = root.join("local-parent.gitconfig");
        let local_nested_path = root.join("local-nested.gitconfig");
        let local_conditional_path = root.join("local-conditional.gitconfig");
        write_config(
            &system_git_path,
            &format!(
                "[soda]\n    client = SYSTEM-CLIENT\n[include]\n    path = {}\n[includeIf \"gitdir/i:{git_dir_for_include}/\"]\n    path = {}\n",
                system_parent_path.to_string_lossy().replace('\\', "/"),
                system_conditional_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(
            &system_parent_path,
            "[soda]\n    client = SYSTEM-INCLUDED\n",
        );
        write_config(
            &system_conditional_path,
            "[soda]\n    client = SYSTEM-CONDITIONAL\n",
        );
        write_config(
            &global_git_path,
            &format!(
                "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[include]\n    path = {}\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
                global_parent_path.to_string_lossy().replace('\\', "/"),
                global_hasconfig_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(
            &global_parent_path,
            "[soda]\n    client = GLOBAL-INCLUDED\n",
        );
        write_config(
            &global_hasconfig_path,
            "[soda]\n    client = GLOBAL-HASCONFIG\n",
        );
        let local_config = format!(
            "[soda]\n    client = LOCAL-DIRECT\n[user]\n    email = local-direct@example.com\n[include]\n    path = {}\n[includeIf \"gitdir/i:{git_dir_for_include}/\"]\n    path = {}\n",
            local_parent_path.to_string_lossy().replace('\\', "/"),
            local_conditional_path.to_string_lossy().replace('\\', "/")
        );
        write_config(&local_git_path, &local_config);
        write_config(
            &local_parent_path,
            &format!(
                "[soda]\n    client = LOCAL-INCLUDED-1\n[soda]\n    client = LOCAL-INCLUDED-2\n[include]\n    path = {}\n",
                local_nested_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(&local_nested_path, "[soda]\n    client = LOCAL-NESTED\n");
        write_config(
            &local_conditional_path,
            "[user]\n    email = conditional@example.com\n",
        );
        write_config(
            &home_dir.join(".sd").join("config.json"),
            r#"{
                "version": 1,
                "repoDefaults": [{
                    "match": "example/*",
                    "values": {"sidequest.root": "profile-root"}
                }],
                "lifecycleHooks": {"enabled": "true"}
            }"#,
        );

        let paths = || ConfigPaths {
            home_dir: home_dir.clone(),
            workspace_root: Some(workspace_root.clone()),
            git_root: Some(workspace_root.clone()),
            git_system_path: Some(system_git_path.clone()),
            git_global_path: Some(global_git_path.clone()),
        };
        let run = |args: &[&str]| {
            run_with_paths(
                paths(),
                &args
                    .iter()
                    .map(|argument| (*argument).to_owned())
                    .collect::<Vec<_>>(),
            )
        };

        let initial = run(&["list"]).required("effective config list");
        assert!(initial
            .as_array()
            .required("effective config records")
            .iter()
            .any(|entry| entry["key"] == "lifecycleHooks.enabled"));

        let local_origin = run(&["get", "pack.client", "-g"]).required("get local Git origin");
        assert_eq!(local_origin[0]["value"], "LOCAL-NESTED");
        assert_eq!(local_origin[0]["sourceType"], "git");
        assert_eq!(
            local_origin[0]["sourcePath"],
            local_nested_path
                .to_string_lossy()
                .replace('\\', "/")
                .as_str()
        );
        let included_origin = run(&["get", "user.email", "-g"]).required("get included Git origin");
        assert_eq!(included_origin[0]["value"], "conditional@example.com");
        assert_eq!(
            included_origin[0]["sourcePath"],
            local_conditional_path
                .to_string_lossy()
                .replace('\\', "/")
                .as_str()
        );
        let without_origin = run(&["get", "pack.client"]).required("get Git value without origin");
        assert!(without_origin[0]["sourcePath"].is_null());

        write_config(
            &local_git_path,
            "[user]\n    email = local-direct@example.com\n",
        );
        let global_origin = run(&["get", "pack.client", "-g"]).required("get global Git origin");
        assert_eq!(global_origin[0]["value"], "GLOBAL-HASCONFIG");
        assert_eq!(
            global_origin[0]["sourcePath"],
            global_hasconfig_path
                .to_string_lossy()
                .replace('\\', "/")
                .as_str()
        );
        write_config(
            &global_git_path,
            "[remote \"origin\"]\n    url = https://example.test/repo\n",
        );
        let system_origin = run(&["get", "pack.client", "-g"]).required("get system Git origin");
        assert_eq!(system_origin[0]["value"], "SYSTEM-CONDITIONAL");
        assert_eq!(
            system_origin[0]["sourcePath"],
            system_conditional_path
                .to_string_lossy()
                .replace('\\', "/")
                .as_str()
        );
        write_config(&global_git_path, &format!(
            "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[include]\n    path = {}\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
            global_parent_path.to_string_lossy().replace('\\', "/"),
            global_hasconfig_path.to_string_lossy().replace('\\', "/")
        ));
        write_config(&local_git_path, &local_config);
        write_config(
            &global_git_path,
            "[includeIf \"hasconfig:remote.*.url\"]\n    path = malformed.gitconfig\n",
        );
        let malformed =
            run(&["get", "pack.client", "-g"]).required_err("reject malformed hasconfig include");
        assert!(matches!(
            malformed,
            ConfigCommandError::Failed(message) if message.contains("malformed hasconfig include")
        ));
        write_config(
            &global_git_path,
            &format!(
                "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[include]\n    path = {}\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
                global_parent_path.to_string_lossy().replace('\\', "/"),
                global_hasconfig_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(
            &global_hasconfig_path,
            "[REMOTE.included]\n    URL = https://included.example/repo\n",
        );
        let forbidden_remote = run(&["get", "pack.client", "-g"])
            .required_err("reject remote URL in hasconfig-included file");
        assert!(matches!(
            forbidden_remote,
            ConfigCommandError::Failed(message)
                if message.contains("remote URL") && message.contains("hasconfig")
        ));
        write_config(
            &global_hasconfig_path,
            &format!(
                "[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = \"{}\"\n",
                global_hasconfig_nested_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(
            &global_hasconfig_nested_path,
            "[rEmOtE.nested]\n    uRl = https://nested.example/repo\n",
        );
        let nested_forbidden_remote = run(&["get", "pack.client", "-g"])
            .required_err("reject nested remote URL in hasconfig-included file");
        assert!(matches!(
            nested_forbidden_remote,
            ConfigCommandError::Failed(message)
                if message.contains("remote URL") && message.contains("hasconfig")
        ));
        write_config(
            &global_git_path,
            &format!(
                "[remote \"origin\"]\n    url = https://example.test/repo\n[includeif \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = \"{}\"\n",
                global_hasconfig_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(
            &global_hasconfig_path,
            "[REMOTE.included]\n    URL = https://included.example/repo\n",
        );
        let case_variant_forbidden = run(&["get", "pack.client", "-g"])
            .required_err("reject remote URL in case-variant hasconfig include");
        assert!(matches!(
            case_variant_forbidden,
            ConfigCommandError::Failed(message)
                if message.contains("remote URL") && message.contains("hasconfig")
        ));
        write_config(
            &local_git_path,
            "[user]\n    email = local-direct@example.com\n",
        );
        write_config(&system_git_path, "");
        write_config(
            &global_git_path,
            &format!(
                "[remote \"origin\"]\n    url = https://example.test/repo\n[includeIf \"HasConfig:remote.*.url:https://example.test/*\"]\n    path = \"{}\"\n",
                global_hasconfig_path.to_string_lossy().replace('\\', "/")
            ),
        );
        let differently_cased_condition = run(&["get", "pack.client", "-g"])
            .required("ignore differently cased hasconfig condition");
        assert_eq!(differently_cased_condition[0]["value"], "SODA-CLIENT");
        assert_eq!(differently_cased_condition[0]["sourcePath"], "");
        write_config(
            &global_git_path,
            &format!(
                "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
                global_hasconfig_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(
            &global_hasconfig_path,
            "[soda]\n    client = GLOBAL-HASCONFIG\n",
        );
        write_config(
            &global_git_path,
            &format!(
                "[soda]\n    client = GLOBAL-ORDINARY\n[include]\n    path = \"{}\"\n",
                global_ordinary_remote_path
                    .to_string_lossy()
                    .replace('\\', "/")
            ),
        );
        write_config(
            &global_ordinary_remote_path,
            "[soda]\n    client = GLOBAL-ORDINARY\n[remote \"ordinary\"]\n    url = https://ordinary.example/repo\n",
        );
        let ordinary_remote =
            run(&["get", "pack.client", "-g"]).required("accept remote URL in ordinary include");
        assert_eq!(ordinary_remote[0]["value"], "GLOBAL-ORDINARY");
        assert_eq!(
            ordinary_remote[0]["sourcePath"],
            global_ordinary_remote_path
                .to_string_lossy()
                .replace('\\', "/")
                .as_str()
        );
        write_config(
            &global_hasconfig_path,
            "[soda]\n    client = LOOKAHEAD-HASCONFIG\n",
        );
        write_config(
            &global_ordinary_remote_path,
            "[remote \"later\"]\n    url = https://later.example/repo\n",
        );
        write_config(
            &global_git_path,
            &format!(
                "[includeIf \"hasconfig:remote.*.url:https://later.example/*\"]\n    path = {}\n[include]\n    path = {}\n",
                global_hasconfig_path.to_string_lossy().replace('\\', "/"),
                global_ordinary_remote_path.to_string_lossy().replace('\\', "/")
            ),
        );
        let hasconfig_lookahead = run(&["get", "pack.client", "-g"])
            .required("resolve hasconfig using a later ordinary include");
        assert_eq!(hasconfig_lookahead[0]["value"], "LOOKAHEAD-HASCONFIG");
        assert_eq!(
            hasconfig_lookahead[0]["sourcePath"],
            global_hasconfig_path
                .to_string_lossy()
                .replace('\\', "/")
                .as_str()
        );
        write_config(
            &global_hasconfig_path,
            "[soda]\n    client = LATER-SOURCE-HASCONFIG\n",
        );
        write_config(
            &global_git_path,
            &format!(
                "[includeIf \"hasconfig:remote.*.url:https://source-later.example/*\"]\n    path = {}\n",
                global_hasconfig_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(
            &local_git_path,
            "[remote \"later-source\"]\n    url = https://source-later.example/repo\n",
        );
        let hasconfig_later_source = run(&["get", "pack.client", "-g"])
            .required("resolve hasconfig using a later Git config source");
        assert_eq!(hasconfig_later_source[0]["value"], "LATER-SOURCE-HASCONFIG");
        assert_eq!(
            hasconfig_later_source[0]["sourcePath"],
            global_hasconfig_path
                .to_string_lossy()
                .replace('\\', "/")
                .as_str()
        );
        write_config(
            &local_git_path,
            "[user]\n    email = local-direct@example.com\n",
        );
        write_config(
            &global_git_path,
            &format!(
                "[soda]\n    client = GLOBAL-CLIENT\n[remote \"origin\"]\n    url = https://example.test/repo\n[include]\n    path = {}\n[includeIf \"hasconfig:remote.*.url:https://example.test/*\"]\n    path = {}\n",
                global_parent_path.to_string_lossy().replace('\\', "/"),
                global_hasconfig_path.to_string_lossy().replace('\\', "/")
            ),
        );
        write_config(
            &global_hasconfig_path,
            "[soda]\n    client = GLOBAL-HASCONFIG\n",
        );

        let set_workspace =
            run(&["set", "pack.client", "WORKSPACE-CLIENT"]).required("set workspace config");
        assert_eq!(set_workspace[0]["scope"], "workspace");
        let origin = run(&["get", "pack.client", "-g"]).required("get config origin");
        assert_eq!(origin[0]["value"], "WORKSPACE-CLIENT");
        assert_eq!(origin[0]["sourceType"], "workspace");
        assert_eq!(
            origin[0]["sourcePath"],
            workspace_config_path(&workspace_root)
                .to_string_lossy()
                .as_ref()
        );

        run(&["set", "user.name", "Profile User", "-p"]).required("set profile user");
        run(&["set", "user.name", "Workspace User"]).required("set workspace user");
        let effective = run(&["get", "user.name", "-g"]).required("get effective user");
        assert_eq!(effective[0]["value"], "Workspace User");
        assert_eq!(effective[0]["scope"], "workspace");
        let profile = run(&["get", "user.name", "-p", "-g"]).required("get profile user");
        assert_eq!(profile[0]["value"], "Profile User");

        let grits = run(&["get", "grits.enabled"]).required("get default grits");
        assert_eq!(grits[0]["value"], "false");
        let grits_error =
            run(&["set", "grits.enabled", "true"]).required_err("reject workspace grits");
        match grits_error {
            ConfigCommandError::Invalid { message, .. } => {
                assert!(message.contains("grits.enabled is profile-only"));
            }
            other => panic!("expected profile-only error, got {other:?}"),
        }
        let invalid_bool =
            run(&["set", "sidequest.enabled", "off"]).required_err("reject invalid boolean");
        match invalid_bool {
            ConfigCommandError::Invalid { message, .. } => {
                assert!(message.contains("must be true or false"));
            }
            other => panic!("expected boolean error, got {other:?}"),
        }
        let empty = run(&["set", "user.email", ""]).required_err("reject empty value");
        match empty {
            ConfigCommandError::Invalid { message, .. } => {
                assert!(message.contains("cannot be empty"));
            }
            other => panic!("expected empty-value error, got {other:?}"),
        }

        let unknown_key = run(&["get", "unknown.key"]).required_err("reject unknown key");
        assert!(matches!(unknown_key, ConfigCommandError::Invalid { .. }));
        let unknown_operation = run(&["unknown"]).required_err("reject unknown operation");
        assert!(matches!(
            unknown_operation,
            ConfigCommandError::Invalid { .. }
        ));
        let arity = run(&["get"]).required_err("reject incorrect arity");
        assert!(matches!(arity, ConfigCommandError::Invalid { .. }));

        let paths_output = run(&["path"]).required("read config path");
        assert_eq!(paths_output.as_array().required("path records").len(), 1);
        assert!(paths_output[0]["exists"].as_bool().unwrap_or(false));
        let workspace_path = run(&["path", "-e"]).required("read workspace config path");
        assert_eq!(workspace_path[0]["scope"], "workspace");

        write_config(
            &local_git_path,
            "[user]\n    name = Git User\n    email = git@example.com\n[soda]\n    client = GIT-CLIENT\n",
        );

        let migrated = run(&["migrate", "-p"]).required("migrate git config");
        assert_eq!(migrated.as_array().required("migration records").len(), 3);
        let profile_json: Value = serde_json::from_str(
            &fs::read_to_string(profile_config_path(&home_dir)).required("read migrated profile"),
        )
        .required("parse migrated profile");
        assert_eq!(profile_json["user"]["name"], "Git User");
        assert_eq!(profile_json["user"]["email"], "git@example.com");
        assert_eq!(profile_json["pack"]["client"], "GIT-CLIENT");
        assert_eq!(
            profile_json["repoDefaults"][0]["values"]["sidequest.root"],
            "profile-root"
        );
        assert_eq!(profile_json["lifecycleHooks"]["enabled"], "true");

        run(&["unset", "pack.client", "-p"]).required("unset profile client");
        let after_unset: Value = serde_json::from_str(
            &fs::read_to_string(profile_config_path(&home_dir)).required("read unset profile"),
        )
        .required("parse unset profile");
        assert!(after_unset["pack"].is_null());
        assert_eq!(after_unset["user"]["name"], "Git User");

        let rendered = crate::render_at(&workspace_root, ["config", "get", "pack.client", "-g"]);
        assert_eq!(rendered.exit_code, 0);
        let rendered_json: Value =
            serde_json::from_str(&rendered.stdout).required("parse config render envelope");
        assert_eq!(rendered_json["ok"], true);
        assert_eq!(rendered_json["command"], "config");
        assert_eq!(rendered_json["data"][0]["value"], "WORKSPACE-CLIENT");
        assert_eq!(rendered_json["data"][0]["sourceType"], "workspace");

        let empty_values_root = root.join("empty-values");
        let empty_values_path = empty_values_root
            .join("home")
            .join(".sd")
            .join("config.json");
        write_config(
            &empty_values_path,
            r#"{"version": 1, "repoDefaults": [{"match": "example/*", "values": {}}]}"#,
        );
        let empty_values = run_with_paths(
            ConfigPaths {
                home_dir: empty_values_root.join("home"),
                workspace_root: None,
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &["get".to_owned(), "user.name".to_owned()],
        )
        .required_err("reject empty repo defaults values");
        assert!(matches!(
            empty_values,
            ConfigCommandError::Failed(message) if message.contains("repoDefaults.values")
        ));

        let invalid_root = root.join("invalid");
        write_config(
            &invalid_root.join("home").join(".sd").join("config.json"),
            r#"{"version": 2}"#,
        );
        write_config(
            &invalid_root.join("repo").join(".sd").join("config.json"),
            r#"{"version": 1, "user": {"name": "shadowed"}}"#,
        );
        let invalid = run_with_paths(
            ConfigPaths {
                home_dir: invalid_root.join("home"),
                workspace_root: Some(invalid_root.join("repo")),
                git_root: None,
                git_system_path: None,
                git_global_path: None,
            },
            &["get".to_owned(), "user.name".to_owned()],
        )
        .required_err("reject shadowed invalid profile");
        assert!(matches!(
            invalid,
            ConfigCommandError::Failed(message) if message.contains("unsupported version 2")
        ));

        drop(repository);
        fs::remove_dir_all(root).required("remove config CLI test directory");
    }

    #[test]
    fn config_mutation_locks_only_the_target_config_file() {
        let root = std::env::temp_dir().join(format!(
            "soda-config-file-lock-scope-{}",
            uuid::Uuid::new_v4()
        ));
        let dir = root.join(".sd");
        fs::create_dir_all(&dir).required("create config dir");
        let config_a = dir.join("config.json");
        let config_b = dir.join("other.json");
        let fast = crate::locks::LockOptions::default()
            .with_max_retries(0)
            .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);

        // Holding a directory lock on the parent or a sibling config file must not block config_a.
        let mut parent_guard = crate::locks::acquire_resource(
            &crate::locks::LockResource::directory(&dir),
            fast.clone(),
        )
        .required("hold parent dir lock");
        let mut sibling_guard = crate::locks::acquire_resource(
            &crate::locks::LockResource::config_file(&config_b),
            fast.clone(),
        )
        .required("hold sibling config lock");
        super::mutate_config_with_options(&config_a, fast.clone(), |config| {
            super::set_config_value(config, ConfigKey::UserName, "Marcus");
            Ok(())
        })
        .required("unrelated locks must not block config_a");
        sibling_guard.release().required("release sibling lock");
        parent_guard.release().required("release parent lock");

        // Holding the exact target config file lock must contend.
        let mut target_guard = crate::locks::acquire_resource(
            &crate::locks::LockResource::config_file(&config_a),
            fast.clone(),
        )
        .required("hold target config lock");
        let error = super::mutate_config_with_options(&config_a, fast, |config| {
            super::set_config_value(config, ConfigKey::UserName, "Blocked");
            Ok(())
        })
        .required_err("same config file lock must contend");
        assert!(matches!(error, ConfigCommandError::Failed(_)));
        target_guard.release().required("release target lock");
        fs::remove_dir_all(root).required("remove config lock test dir");
    }

    #[test]
    fn remote_trace_config_round_trips_and_validates_values() {
        let root =
            std::env::temp_dir().join(format!("soda-remote-trace-config-{}", uuid::Uuid::new_v4()));
        let home_dir = root.join("home");
        let workspace_root = root.join("workspace");
        fs::create_dir_all(&home_dir).required("create home dir");
        fs::create_dir_all(&workspace_root).required("create workspace dir");
        let run = |args: &[&str]| {
            run_with_paths(
                ConfigPaths {
                    home_dir: home_dir.clone(),
                    workspace_root: Some(workspace_root.clone()),
                    git_root: None,
                    git_system_path: None,
                    git_global_path: None,
                },
                &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
            )
        };

        let default_enabled = run(&["get", "remote.trace.enabled"]).required("default trace flag");
        assert_eq!(default_enabled[0]["value"], "false");

        let invalid_bool = run(&["set", "-p", "remote.trace.enabled", "yes"])
            .required_err("reject non-boolean remote.trace.enabled");
        assert!(matches!(invalid_bool, ConfigCommandError::Invalid { .. }));

        let trace_path = root.join("custom").join("transport.ndjson");
        let trace_path_str = trace_path.to_string_lossy().into_owned();
        run(&["set", "-p", "remote.trace.enabled", "true"]).required("enable profile trace");
        run(&["set", "-p", "remote.trace.path", &trace_path_str])
            .required("set profile trace path");

        let enabled = run(&["get", "remote.trace.enabled"]).required("read enabled trace");
        assert_eq!(enabled[0]["value"], "true");
        let resolved_path = run(&["get", "remote.trace.path"]).required("read trace path");
        assert_eq!(resolved_path[0]["value"], trace_path_str);

        run(&["unset", "-p", "remote.trace.enabled"]).required("unset trace enabled");
        run(&["unset", "-p", "remote.trace.path"]).required("unset trace path");
        let profile_json: Value = serde_json::from_str(
            &fs::read_to_string(profile_config_path(&home_dir)).required("read cleaned profile"),
        )
        .required("parse cleaned profile");
        assert!(profile_json["remote"].is_null());
        fs::remove_dir_all(root).required("remove remote trace config test dir");
    }

    #[test]
    fn update_source_root_is_profile_only_and_round_trips() {
        let root = std::env::temp_dir().join(format!(
            "soda-update-source-root-config-{}",
            uuid::Uuid::new_v4()
        ));
        let home_dir = root.join("home");
        let workspace_root = root.join("workspace");
        fs::create_dir_all(&home_dir).required("create home dir");
        fs::create_dir_all(&workspace_root).required("create workspace dir");
        let run = |args: &[&str]| {
            run_with_paths(
                ConfigPaths {
                    home_dir: home_dir.clone(),
                    workspace_root: Some(workspace_root.clone()),
                    git_root: None,
                    git_system_path: None,
                    git_global_path: None,
                },
                &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
            )
        };

        let source_path = root.join("repos").join("soda");
        let source_path_str = source_path.to_string_lossy().into_owned();

        let workspace_set = run(&["set", "update.sourceRoot", &source_path_str])
            .required_err("reject workspace update.sourceRoot set");
        match workspace_set {
            ConfigCommandError::Invalid { message, hint } => {
                assert!(message.contains("update.sourceRoot is profile-only"));
                assert_eq!(hint, "Pass -p to update ~/.sd/config.json.");
            }
            other => panic!("expected profile-only invalid error, got {other:?}"),
        }

        let workspace_unset = run(&["unset", "update.sourceRoot"])
            .required_err("reject workspace update.sourceRoot unset");
        match workspace_unset {
            ConfigCommandError::Invalid { message, hint } => {
                assert!(message.contains("update.sourceRoot is profile-only"));
                assert_eq!(hint, "Pass -p to update ~/.sd/config.json.");
            }
            other => panic!("expected profile-only invalid error, got {other:?}"),
        }

        let nul_err = run(&["set", "-p", "update.sourceRoot", "bad\0path"])
            .required_err("reject NUL in update.sourceRoot");
        match nul_err {
            ConfigCommandError::Invalid { message, .. } => {
                assert!(message.contains("must not contain NUL bytes"));
            }
            other => panic!("expected NUL invalid error, got {other:?}"),
        }

        run(&["set", "-p", "update.sourceRoot", &source_path_str])
            .required("set profile update.sourceRoot");

        let resolved = run(&["get", "update.sourceRoot"]).required("get update.sourceRoot");
        assert_eq!(resolved[0]["value"], source_path_str);

        let workspace_get = run(&["get", "-e", "update.sourceRoot"])
            .required_err("workspace get treats profile-only key as unset");
        match workspace_get {
            ConfigCommandError::Failed(message) => {
                assert_eq!(message, "config key update.sourceRoot is not set.");
            }
            other => panic!("expected unset workspace get error, got {other:?}"),
        }

        run(&["unset", "-p", "update.sourceRoot"]).required("unset profile update.sourceRoot");
        let profile_json: Value = serde_json::from_str(
            &fs::read_to_string(profile_config_path(&home_dir)).required("read cleaned profile"),
        )
        .required("parse cleaned profile");
        assert!(profile_json["update"].is_null());
        fs::remove_dir_all(root).required("remove update source root config test dir");
    }
}

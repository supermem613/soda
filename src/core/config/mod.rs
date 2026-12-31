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

use crate::locks::{self, GuardedError};
use crate::sidecar::write_json_atomic;

pub const CONFIG_VERSION: u64 = 1;
pub const PROFILE_HOME_KEY: &str = "profile.home";
static EXPLICIT_HOME_DIR: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();
static EXPLICIT_CLI_OVERRIDES: OnceLock<RwLock<BTreeMap<ConfigKey, String>>> = OnceLock::new();

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CliConfigOverrides {
    pub explicit_home: Option<PathBuf>,
    pub values: BTreeMap<ConfigKey, String>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConfigKey {
    UserName,
    UserEmail,
    PackClient,
    PushBlocked,
    CommitBlocked,
    PullIntegrationMode,
    SidequestEnabled,
    SidequestRoot,
    SidequestSetup,
    SidequestIntegrationMode,
    SidequestFinishMode,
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
    pub const ALL: [Self; 24] = [
        Self::UserName,
        Self::UserEmail,
        Self::PackClient,
        Self::PushBlocked,
        Self::CommitBlocked,
        Self::PullIntegrationMode,
        Self::SidequestEnabled,
        Self::SidequestRoot,
        Self::SidequestSetup,
        Self::SidequestIntegrationMode,
        Self::SidequestFinishMode,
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
            Self::PullIntegrationMode => "pull.integrationMode",
            Self::SidequestEnabled => "sidequest.enabled",
            Self::SidequestRoot => "sidequest.root",
            Self::SidequestSetup => "sidequest.setup",
            Self::SidequestIntegrationMode => "sidequest.integrationMode",
            Self::SidequestFinishMode => "sidequest.finishMode",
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
        matches!(self, Self::UpdateSourceRoot | Self::RemoteTracePath)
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
    pub pull: Option<PullConfig>,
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
pub struct PullConfig {
    #[serde(
        default,
        rename = "integrationMode",
        skip_serializing_if = "Option::is_none"
    )]
    pub integration_mode: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IntegrationMode {
    Rebase,
    // A registry entry written before mode selection always used merge.
    #[default]
    Merge,
}

impl IntegrationMode {
    pub(crate) fn parse(value: &str) -> Result<Self, &'static str> {
        match value {
            "rebase" => Ok(Self::Rebase),
            "merge" => Ok(Self::Merge),
            _ => Err("must be rebase or merge."),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FinishMode {
    Squash,
    // Old rebase entries and receipts predate the configurable start default.
    #[default]
    Preserve,
}

impl FinishMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Squash => "squash",
            Self::Preserve => "preserve",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, &'static str> {
        match value {
            "squash" => Ok(Self::Squash),
            "preserve" => Ok(Self::Preserve),
            _ => Err("must be squash or preserve."),
        }
    }
}

impl ConfigKey {
    fn validate_mode(self, value: &str) -> Result<(), &'static str> {
        match self {
            Self::PullIntegrationMode | Self::SidequestIntegrationMode => {
                IntegrationMode::parse(value).map(|_| ())
            }
            Self::SidequestFinishMode => FinishMode::parse(value).map(|_| ()),
            _ => Ok(()),
        }
    }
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
    #[serde(
        default,
        rename = "integrationMode",
        skip_serializing_if = "Option::is_none"
    )]
    pub integration_mode: Option<String>,
    #[serde(
        default,
        rename = "finishMode",
        skip_serializing_if = "Option::is_none"
    )]
    pub finish_mode: Option<String>,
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
            ConfigKey::PullIntegrationMode => self.pull.as_ref()?.integration_mode.as_deref(),
            ConfigKey::SidequestEnabled => self.sidequest.as_ref()?.enabled.as_deref(),
            ConfigKey::SidequestRoot => self.sidequest.as_ref()?.root.as_deref(),
            ConfigKey::SidequestSetup => self.sidequest.as_ref()?.setup.as_deref(),
            ConfigKey::SidequestIntegrationMode => {
                self.sidequest.as_ref()?.integration_mode.as_deref()
            }
            ConfigKey::SidequestFinishMode => self.sidequest.as_ref()?.finish_mode.as_deref(),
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

impl SidequestConfig {
    fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.root.is_none()
            && self.setup.is_none()
            && self.integration_mode.is_none()
            && self.finish_mode.is_none()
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

pub fn set_explicit_cli_config(overrides: CliConfigOverrides) {
    set_explicit_home_dir(overrides.explicit_home);
    if let Ok(mut guard) = EXPLICIT_CLI_OVERRIDES
        .get_or_init(|| RwLock::new(BTreeMap::new()))
        .write()
    {
        *guard = overrides.values;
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

pub fn active_cli_overrides() -> BTreeMap<ConfigKey, String> {
    let mut merged = EXPLICIT_CLI_OVERRIDES
        .get_or_init(|| RwLock::new(BTreeMap::new()))
        .read()
        .ok()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    SCOPED_CLI_OVERRIDES.with(|slot| {
        if let Some(scoped) = slot.borrow().as_ref() {
            merged.extend(scoped.iter().map(|(key, value)| (*key, value.clone())));
        }
    });
    merged
}

pub fn parse_cli_override(pair: &str, target: &mut CliConfigOverrides) -> Result<(), String> {
    let Some((raw_key, value)) = pair.split_once('=') else {
        return Err(format!(
            "invalid -g override \"{pair}\": expected <key>=<value>."
        ));
    };
    let key = raw_key.trim();
    if key.is_empty() {
        return Err(format!(
            "invalid -g override \"{pair}\": config key cannot be empty."
        ));
    }
    if key == PROFILE_HOME_KEY {
        if value.trim().is_empty() {
            return Err(format!("config key {PROFILE_HOME_KEY} cannot be empty."));
        }
        if value.contains('\0') {
            return Err(format!(
                "config key {PROFILE_HOME_KEY} must not contain NUL bytes."
            ));
        }
        target.explicit_home = Some(PathBuf::from(value));
        return Ok(());
    }
    let parsed_key = ConfigKey::ALL
        .into_iter()
        .find(|candidate| candidate.as_str() == key)
        .ok_or_else(|| {
            let mut known = vec![PROFILE_HOME_KEY];
            known.extend(ConfigKey::ALL.into_iter().map(ConfigKey::as_str));
            format!(
                "unknown config key \"{key}\". Known keys: {}.",
                known.join(", ")
            )
        })?;
    if matches!(
        parsed_key,
        ConfigKey::PushBlocked | ConfigKey::CommitBlocked
    ) {
        return Err(format!(
            "cannot override repository policy lock {parsed_key} with -g."
        ));
    }
    if parsed_key.is_profile_only() {
        return Err(format!(
            "config key {parsed_key} is profile-only and cannot be overridden with -g."
        ));
    }
    validate_cli_override_value(parsed_key, value)?;
    target.values.insert(parsed_key, value.to_owned());
    Ok(())
}

fn validate_cli_override_value(key: ConfigKey, value: &str) -> Result<(), String> {
    key.validate_mode(value)
        .map_err(|message| format!("config key {key} {message}"))?;
    if key == ConfigKey::DoctorIndexLockStaleHours {
        parse_index_lock_stale_age(value)
            .map_err(|message| format!("config key {key} {message}"))?;
    }
    if value.trim().is_empty() {
        return Err(format!("config key {key} cannot be empty."));
    }
    if matches!(
        key,
        ConfigKey::RemoteTracePath | ConfigKey::UpdateSourceRoot
    ) && value.contains('\0')
    {
        return Err(format!("config key {key} must not contain NUL bytes."));
    }
    if matches!(
        key,
        ConfigKey::SidequestEnabled
            | ConfigKey::PushBlocked
            | ConfigKey::CommitBlocked
            | ConfigKey::RemoteTraceEnabled
            | ConfigKey::LifecycleHooksEnabled
    ) && value != "true"
        && value != "false"
    {
        return Err(format!("config key {key} must be true or false."));
    }
    Ok(())
}

thread_local! {
    static SCOPED_HOME_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    static SCOPED_CLI_OVERRIDES: std::cell::RefCell<Option<BTreeMap<ConfigKey, String>>> = const { std::cell::RefCell::new(None) };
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

pub(crate) struct ScopedCliConfigGuard {
    _home_guard: Option<ScopedHomeDirGuard>,
    previous_overrides: Option<Option<BTreeMap<ConfigKey, String>>>,
}

impl ScopedCliConfigGuard {
    pub(crate) fn new(overrides: CliConfigOverrides) -> Self {
        let home_guard = overrides.explicit_home.map(ScopedHomeDirGuard::new);
        let previous_overrides = if overrides.values.is_empty() {
            None
        } else {
            Some(SCOPED_CLI_OVERRIDES.with(|slot| slot.borrow_mut().replace(overrides.values)))
        };
        Self {
            _home_guard: home_guard,
            previous_overrides,
        }
    }
}

impl Drop for ScopedCliConfigGuard {
    fn drop(&mut self) {
        if let Some(previous) = self.previous_overrides.take() {
            SCOPED_CLI_OVERRIDES.with(|slot| {
                *slot.borrow_mut() = previous;
            });
        }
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

struct DiscoveredGitDirs {
    git_dir: PathBuf,
    common_git_dir: PathBuf,
    worktree: Option<PathBuf>,
}

fn discover_git_dirs(path: &Path) -> Result<DiscoveredGitDirs, String> {
    let repository = git2::Repository::discover(path).map_err(|error| error.to_string())?;
    Ok(DiscoveredGitDirs {
        git_dir: repository.path().to_path_buf(),
        common_git_dir: repository.commondir().to_path_buf(),
        worktree: repository.workdir().map(Path::to_path_buf),
    })
}

fn discover_optional_git_dirs(path: &Path) -> Result<Option<DiscoveredGitDirs>, String> {
    match git2::Repository::discover(path) {
        Ok(repository) => Ok(Some(DiscoveredGitDirs {
            git_dir: repository.path().to_path_buf(),
            common_git_dir: repository.commondir().to_path_buf(),
            worktree: repository.workdir().map(Path::to_path_buf),
        })),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub fn sidequests_enabled_for_repo(
    repo_root: Option<&Path>,
    home_dir: &Path,
) -> Result<bool, ConfigError> {
    let repository_root = repo_root.map(|root| {
        discover_git_dirs(root)
            .ok()
            .and_then(|dirs| dirs.common_git_dir.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| root.to_path_buf())
    });
    sidequests_enabled_with_repository_root(repo_root, repository_root, home_dir)
}

pub(crate) fn sidequests_enabled_for_common_git_dir(
    repo_root: Option<&Path>,
    common_git_dir: Option<&Path>,
    home_dir: &Path,
) -> Result<bool, ConfigError> {
    match common_git_dir {
        Some(dir) => {
            let repository_root = dir
                .parent()
                .map(Path::to_path_buf)
                .or_else(|| repo_root.map(Path::to_path_buf));
            sidequests_enabled_with_repository_root(repo_root, repository_root, home_dir)
        }
        None => sidequests_enabled_for_repo(repo_root, home_dir),
    }
}

fn sidequests_enabled_with_repository_root(
    repo_root: Option<&Path>,
    repository_root: Option<PathBuf>,
    home_dir: &Path,
) -> Result<bool, ConfigError> {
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

pub fn require_push_allowed(common_git_dir: &Path) -> Result<(), ConfigError> {
    if let Some(path) = blocked_policy_path(common_git_dir, ConfigKey::PushBlocked)? {
        return Err(ConfigError::PushBlocked { path });
    }
    Ok(())
}

pub fn require_commit_allowed(common_git_dir: &Path) -> Result<(), ConfigError> {
    if let Some(path) = blocked_policy_path(common_git_dir, ConfigKey::CommitBlocked)? {
        return Err(ConfigError::CommitBlocked { path });
    }
    Ok(())
}

fn blocked_policy_path(
    common_git_dir: &Path,
    key: ConfigKey,
) -> Result<Option<PathBuf>, ConfigError> {
    let root = common_git_dir.parent().ok_or_else(|| {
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
    read_git_config: bool,
    cli_overrides: BTreeMap<ConfigKey, String>,
    tracked_workspace_configs: std::cell::RefCell<BTreeMap<PathBuf, bool>>,
}

impl ConfigResolver {
    pub fn new(
        home_dir: impl Into<PathBuf>,
        workspace_root: Option<PathBuf>,
        cli_overrides: BTreeMap<ConfigKey, String>,
    ) -> Self {
        let mut merged_cli_overrides = active_cli_overrides();
        merged_cli_overrides.extend(cli_overrides);
        Self {
            home_dir: home_dir.into(),
            repository_root: workspace_root.clone(),
            workspace_root,
            git_root: None,
            git_system_path: None,
            git_global_path: None,
            read_git_config: false,
            cli_overrides: merged_cli_overrides,
            tracked_workspace_configs: std::cell::RefCell::new(BTreeMap::new()),
        }
    }

    pub fn with_git_root(mut self, git_root: Option<PathBuf>) -> Self {
        if git_root.is_some() {
            self.read_git_config = true;
        }
        self.git_root = git_root;
        self
    }

    pub fn with_git_config(mut self, enabled: bool) -> Self {
        self.read_git_config = enabled;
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
        if system_path.is_some() || global_path.is_some() {
            self.read_git_config = true;
        }
        self.git_system_path = system_path;
        self.git_global_path = global_path;
        self
    }

    pub(super) fn for_profile(&self) -> Self {
        Self {
            home_dir: self.home_dir.clone(),
            workspace_root: None,
            repository_root: None,
            git_root: None,
            git_system_path: self.git_system_path.clone(),
            git_global_path: self.git_global_path.clone(),
            read_git_config: self.read_git_config,
            cli_overrides: self.cli_overrides.clone(),
            tracked_workspace_configs: std::cell::RefCell::new(BTreeMap::new()),
        }
    }

    fn default_value(&self, key: ConfigKey) -> Option<String> {
        match key {
            ConfigKey::SidequestRoot => Some(
                self.home_dir
                    .join(".sd")
                    .join("sidequests")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ConfigKey::RemoteTracePath => Some(
                self.home_dir
                    .join(".sd")
                    .join("traces")
                    .to_string_lossy()
                    .into_owned(),
            ),
            _ => default_value(key).map(str::to_owned),
        }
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
            Some(path) => self.read_untracked_or_deferred_workspace_config(path)?,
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
            return Ok(self.default_value(key).map(|value| ResolvedConfig {
                key,
                value,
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
                if !self.is_workspace_config_tracked(path) {
                    return Ok(Some(ResolvedConfig {
                        key,
                        value: value.to_owned(),
                        source: ConfigSource::Workspace,
                        source_path: Some(path.clone()),
                    }));
                }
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

        Ok(self.default_value(key).map(|value| ResolvedConfig {
            key,
            value,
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

    /// Reads workspace config after cheap symlink guards and defers the Git
    /// index/HEAD tracked check unless the file fails to parse or supplies the
    /// requested key.
    fn read_untracked_or_deferred_workspace_config(
        &self,
        config_path: &Path,
    ) -> Result<Option<ConfigFile>, ConfigError> {
        if let Some(&tracked) = self.tracked_workspace_configs.borrow().get(config_path) {
            return if tracked {
                Ok(None)
            } else {
                self.read_config(config_path)
            };
        }
        let Ok(meta) = fs::symlink_metadata(config_path) else {
            return Ok(None);
        };
        if meta.file_type().is_symlink() {
            self.tracked_workspace_configs
                .borrow_mut()
                .insert(config_path.to_path_buf(), true);
            return Ok(None);
        }
        if config_path.parent().is_some_and(|sd_dir| {
            fs::symlink_metadata(sd_dir).is_ok_and(|dir_meta| dir_meta.file_type().is_symlink())
        }) {
            self.tracked_workspace_configs
                .borrow_mut()
                .insert(config_path.to_path_buf(), true);
            return Ok(None);
        }
        match self.read_config(config_path) {
            Ok(config) => Ok(config),
            Err(error) => {
                if self.is_workspace_config_tracked(config_path) {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
        }
    }

    fn is_workspace_config_tracked(&self, config_path: &Path) -> bool {
        if let Some(cached) = self.tracked_workspace_configs.borrow().get(config_path) {
            return *cached;
        }
        let tracked = is_workspace_config_tracked_in_git(config_path);
        self.tracked_workspace_configs
            .borrow_mut()
            .insert(config_path.to_path_buf(), tracked);
        tracked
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
        if !self.read_git_config
            && self.git_root.is_none()
            && self.git_system_path.is_none()
            && self.git_global_path.is_none()
        {
            return Ok(None);
        }
        let discovered = match self.git_root.as_deref() {
            Some(git_root) => Some(discover_git_dirs(git_root).map_err(ConfigError::Git)?),
            None => None,
        };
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
        if let Some(dirs) = discovered.as_ref() {
            let local_path = dirs.common_git_dir.join("config");
            if local_path.is_file() {
                let metadata =
                    gix_config::file::Metadata::from(gix_config::Source::Local).at(local_path);
                source_paths.push(metadata);
            }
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
        conditional.git_dir = discovered.as_ref().map(|dirs| dirs.git_dir.as_path());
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
    write_config_file(path, &migrated)?;
    Ok(true)
}

pub(crate) fn write_config_file(path: &Path, config: &ConfigFile) -> Result<(), ConfigError> {
    write_json_atomic(path, config).map_err(|error| ConfigError::Write {
        path: path.to_owned(),
        message: error.to_string(),
    })
}

/// Returns true if `<repo>/.sd/config.json` is tracked in Git's index or HEAD
/// tree (or is a symlink). Tracked workspace configs may originate from an
/// untrusted remote repository and must not supply active Soda settings.
fn is_workspace_config_tracked_in_git(config_path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(config_path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    let Some(sd_dir) = config_path.parent() else {
        return false;
    };
    if fs::symlink_metadata(sd_dir).is_ok_and(|dir_meta| dir_meta.file_type().is_symlink()) {
        return true;
    }
    let Some(repo_root) = sd_dir.parent() else {
        return false;
    };
    let Ok(repo) = git2::Repository::open(repo_root) else {
        return false;
    };
    if let Ok(index) = repo.index() {
        if index.get_path(Path::new(".sd/config.json"), 0).is_some() {
            return true;
        }
    }
    if let Ok(head_tree) = repo.head().and_then(|head| head.peel_to_tree()) {
        for entry in head_tree.iter() {
            let Ok(name) = entry.name() else {
                continue;
            };
            if crate::workspace_paths::is_reserved_soda_component(name) {
                if let Ok(subtree) = entry.to_object(&repo).and_then(|obj| obj.peel_to_tree()) {
                    if subtree.iter().any(|child| {
                        child
                            .name()
                            .is_ok_and(|child_name| child_name.eq_ignore_ascii_case("config.json"))
                    }) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

mod cli;
mod git_includes;
mod recover;
pub(crate) use recover::{inspect_config_file, recover_config_file};
mod repo_defaults;
#[cfg(test)]
use cli::{mutate_config_with_options, run_with_paths, ConfigPaths};
pub(crate) use cli::{resolve_commit_identity, CommitIdentityError};
pub use cli::{run_cli, ConfigCommandError};
use git_includes::*;

#[cfg(test)]
pub(crate) mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

pub const CONFIG_VERSION: u64 = 1;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConfigKey {
    UserName,
    UserEmail,
    PackClient,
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
}

impl ConfigKey {
    pub const ALL: [Self; 16] = [
        Self::UserName,
        Self::UserEmail,
        Self::PackClient,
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
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserName => "user.name",
            Self::UserEmail => "user.email",
            Self::PackClient => "pack.client",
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
        }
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
    Cli,
}

#[derive(Debug)]
pub enum ConfigError {
    HomeDirectoryUnavailable,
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
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HomeDirectoryUnavailable => {
                formatter.write_str("could not resolve the platform home directory")
            }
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
                write!(formatter, "config {} is missing version", path.display())
            }
            Self::InvalidVersion { path } => {
                write!(
                    formatter,
                    "config {} has a non-numeric version",
                    path.display()
                )
            }
            Self::UnsupportedVersion { path, found } => write!(
                formatter,
                "config {} has unsupported version {found}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
            Self::HomeDirectoryUnavailable
            | Self::MissingVersion { .. }
            | Self::InvalidVersion { .. }
            | Self::UnsupportedVersion { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile {
    pub version: u64,
    #[serde(default, rename = "repoDefaults")]
    pub repo_defaults: Option<Vec<RepoDefaultConfig>>,
    #[serde(default)]
    pub user: Option<UserConfig>,
    #[serde(default)]
    pub pack: Option<PackConfig>,
    #[serde(default)]
    pub grits: Option<GritsConfig>,
    #[serde(default)]
    pub sidequest: Option<SidequestConfig>,
    #[serde(default)]
    pub journal: Option<JournalConfig>,
    #[serde(default, rename = "lifecycleHooks")]
    pub lifecycle_hooks: Option<LifecycleHooksConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoDefaultConfig {
    #[serde(rename = "match")]
    pub match_pattern: String,
    pub values: RepoDefaultValues,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoDefaultValues {
    #[serde(default, rename = "sidequest.root")]
    pub sidequest_root: Option<String>,
    #[serde(default, rename = "sidequest.setup")]
    pub sidequest_setup: Option<String>,
    #[serde(default, rename = "sidequest.sparse")]
    pub sidequest_sparse: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserConfig {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackConfig {
    #[serde(default)]
    pub client: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GritsConfig {
    #[serde(default)]
    pub enabled: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SidequestConfig {
    #[serde(default)]
    pub enabled: Option<String>,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub setup: Option<String>,
    #[serde(default)]
    pub sparse: Option<String>,
    #[serde(default, rename = "finishCheck")]
    pub finish_check: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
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

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UndoConfig {
    #[serde(default, rename = "maxEntries")]
    pub max_entries: Option<String>,
    #[serde(default, rename = "maxBytes")]
    pub max_bytes: Option<String>,
    #[serde(default, rename = "minEntries")]
    pub min_entries: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleHooksConfig {
    #[serde(default)]
    pub enabled: Option<String>,
}

impl ConfigFile {
    fn value(&self, key: ConfigKey) -> Option<&str> {
        match key {
            ConfigKey::UserName => self.user.as_ref()?.name.as_deref(),
            ConfigKey::UserEmail => self.user.as_ref()?.email.as_deref(),
            ConfigKey::PackClient => self.pack.as_ref()?.client.as_deref(),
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
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedConfig {
    pub key: ConfigKey,
    pub value: String,
    pub source: ConfigSource,
    pub source_path: Option<PathBuf>,
}

pub fn platform_home_dir() -> Result<PathBuf, ConfigError> {
    dirs::home_dir().ok_or(ConfigError::HomeDirectoryUnavailable)
}

pub fn profile_config_path(home_dir: impl AsRef<Path>) -> PathBuf {
    home_dir.as_ref().join(".sd").join("config.json")
}

pub fn workspace_config_path(workspace_root: impl AsRef<Path>) -> PathBuf {
    workspace_root.as_ref().join(".sd").join("config.json")
}

pub struct ConfigResolver {
    home_dir: PathBuf,
    workspace_root: Option<PathBuf>,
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
            workspace_root,
            cli_overrides,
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

    pub fn resolve(&self, key: ConfigKey) -> Result<Option<ResolvedConfig>, ConfigError> {
        let profile_path = self.profile_path();
        let profile = self.read_config(&profile_path)?;
        let workspace_path = self.workspace_path();
        let workspace = match workspace_path.as_deref() {
            Some(path) => self.read_config(path)?,
            None => None,
        };

        if key == ConfigKey::GritsEnabled {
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
        let contents = match fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => {
                return Err(ConfigError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        };

        let raw: Value = serde_json::from_str(&contents).map_err(|source| ConfigError::Parse {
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
        serde_json::from_value(raw)
            .map(Some)
            .map_err(|source| ConfigError::Parse {
                path: path.to_owned(),
                source,
            })
    }
}

fn default_value(key: ConfigKey) -> Option<&'static str> {
    match key {
        ConfigKey::UserName => Some("soda"),
        ConfigKey::PackClient => Some("SODA-CLIENT"),
        ConfigKey::GritsEnabled => Some("false"),
        ConfigKey::SidequestEnabled => Some("true"),
        ConfigKey::SidequestSetup => Some("auto"),
        ConfigKey::LifecycleHooksEnabled => Some("true"),
        ConfigKey::UserEmail
        | ConfigKey::SidequestRoot
        | ConfigKey::SidequestSparse
        | ConfigKey::SidequestFinishCheck
        | ConfigKey::JournalRingMaxBytes
        | ConfigKey::JournalSegmentMaxBytes
        | ConfigKey::JournalOutputPreviewCapBytes
        | ConfigKey::JournalUndoMaxEntries
        | ConfigKey::JournalUndoMaxBytes
        | ConfigKey::JournalUndoMinEntries => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{ConfigError, ConfigKey, ConfigResolver, ConfigSource};
    use crate::test_support::{Required, RequiredErr};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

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
}

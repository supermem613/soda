use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::locks::{self, LockOptions};
use crate::sidecar;
use crate::workspace_init;
use crate::worktree_cow::WorktreeCowReport;

const REGISTRY_VERSION: u32 = 2;
const LEGACY_VERSION: u32 = 1;

#[derive(Debug)]
pub enum SidequestStoreError {
    Corrupt { path: PathBuf, detail: String },
    UnsupportedVersion { path: PathBuf, version: u64 },
    Lock(String),
    Io { path: PathBuf, detail: String },
    Identity(String),
}

impl std::fmt::Display for SidequestStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Corrupt { path, detail } => write!(
                formatter,
                "sidequest registry {} is corrupt ({detail}). Restore from backup or delete it manually to reset; soda will not silently overwrite it.",
                path.display()
            ),
            Self::UnsupportedVersion { path, version } => write!(
                formatter,
                "sidequest registry {} is version {version}, but this soda speaks version {REGISTRY_VERSION}. Upgrade soda; it will not silently drop sidequest bindings it cannot read.",
                path.display()
            ),
            Self::Lock(detail) => formatter.write_str(detail),
            Self::Io { path, detail } => write!(formatter, "{detail}: {}", path.display()),
            Self::Identity(detail) => formatter.write_str(detail),
        }
    }
}

impl std::error::Error for SidequestStoreError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LandingPhase {
    Prepared,
    Landed,
    Pruned,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LandingReceipt {
    pub entry_id: String,
    pub before: String,
    pub after: String,
    #[serde(default)]
    pub finish_mode: crate::config::FinishMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_tip: Option<String>,
    pub phase: LandingPhase,
    pub bypassed: bool,
}

impl LandingReceipt {
    pub(crate) fn mark_landed(&mut self) {
        self.phase = LandingPhase::Landed;
    }

    pub(crate) fn mark_pruned(&mut self) {
        self.phase = LandingPhase::Pruned;
    }

    pub(crate) fn source_tip(&self) -> &str {
        self.child_tip.as_deref().unwrap_or(&self.after)
    }

    pub(crate) fn review(&self) -> serde_json::Value {
        let range = format!("sd diff -r {} -t {}", self.before, self.after);
        serde_json::json!({
            "entryId":self.entry_id,"integrationMode":"rebase","before":self.before,
            "after":self.after,"phase":self.phase,"finishMode":self.finish_mode,"childTip":self.source_tip(),
            "reviewCommands":[range,format!("{range} | sd tdiff -i"),format!("{range} | sd vdiff -i")]
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidequestEntry {
    #[serde(rename = "entryId", default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
    #[serde(
        rename = "integrationMode",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub integration_mode: Option<crate::config::IntegrationMode>,
    #[serde(
        rename = "finishMode",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub finish_mode: Option<crate::config::FinishMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landing: Option<LandingReceipt>,
    pub name: String,
    pub path: String,
    #[serde(rename = "wtName")]
    pub wt_name: String,
    #[serde(rename = "originWtName")]
    pub origin_wt_name: String,
    #[serde(rename = "repoRoot")]
    pub repo_root: String,
    #[serde(rename = "repoIdentity", skip_serializing_if = "Option::is_none")]
    pub repo_identity: Option<String>,
    pub stream: String,
    #[serde(rename = "originStream")]
    pub origin_stream: String,
    #[serde(rename = "originRef")]
    pub origin_ref: String,
    #[serde(rename = "baseSha")]
    pub base_sha: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub state: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "mergedCommit", skip_serializing_if = "Option::is_none")]
    pub merged_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cow: Option<WorktreeCowReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<BTreeMap<String, String>>,
}

impl SidequestEntry {
    pub(crate) fn mode(&self) -> crate::config::IntegrationMode {
        self.integration_mode.unwrap_or_default()
    }

    /// Returns true when two registry rows represent the same sidequest instance.
    /// Immutable `entry_id` prevents a stale `abandon`/`finish`/`reclaim` from
    /// modifying or deleting a newly created sidequest that reused the same name.
    pub fn same_instance(&self, other: &Self) -> bool {
        match (self.entry_id.as_deref(), other.entry_id.as_deref()) {
            (Some(left), Some(right)) => left == right,
            (None, None) => {
                self.created_at == other.created_at
                    && self.path == other.path
                    && self.repo_root == other.repo_root
                    && self.base_sha == other.base_sha
            }
            _ => false,
        }
    }

    pub(crate) fn record_setup_outcome(&mut self, status: &str, reason: &str) {
        self.setup = Some(status.to_owned());
        self.metadata
            .get_or_insert_with(BTreeMap::new)
            .insert("setup.reason".to_owned(), reason.to_owned());
    }
}

#[derive(Debug)]
pub enum SidequestMutateError<E> {
    Store(SidequestStoreError),
    Rejected(E),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidequestRegistry {
    pub version: u32,
    pub sidequests: BTreeMap<String, SidequestEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyRegistry {
    version: u32,
    sidequests: BTreeMap<String, LegacyEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LegacyEntry {
    name: String,
    path: String,
    #[serde(rename = "wtName")]
    wt_name: String,
    #[serde(rename = "originWtName")]
    origin_wt_name: String,
    stream: String,
    #[serde(rename = "originStream")]
    origin_stream: String,
    #[serde(rename = "originRef")]
    origin_ref: String,
    #[serde(rename = "baseSha")]
    base_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<String>,
    state: String,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merged_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    setup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metadata: Option<BTreeMap<String, String>>,
}

pub fn profile_dir(home_dir: &Path) -> PathBuf {
    home_dir.join(".sd")
}

pub fn registry_path(home_dir: &Path) -> PathBuf {
    profile_dir(home_dir).join("sidequests.json")
}

pub fn sidequests_root(home_dir: &Path) -> PathBuf {
    profile_dir(home_dir).join("sidequests")
}

pub fn legacy_registry_path(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join("sidequests.json")
}

pub fn empty_registry() -> SidequestRegistry {
    SidequestRegistry {
        version: REGISTRY_VERSION,
        sidequests: BTreeMap::new(),
    }
}

pub fn read_global_sidequests(home_dir: &Path) -> Result<SidequestRegistry, SidequestStoreError> {
    read_profile_sidequests(&profile_dir(home_dir))
}

pub fn active_sidequest_for_worktree(
    repository: &crate::git_engine::GitRepository,
    wt_name: &str,
    home_dir: &Path,
) -> Result<Option<SidequestEntry>, SidequestStoreError> {
    let registry = read_global_sidequests(home_dir)?;
    let info = repository.info();
    let current_worktree = info
        .worktree
        .as_deref()
        .map(crate::interlock::normalize_path);
    let main_repo_root = info
        .common_git_dir
        .parent()
        .map(crate::interlock::normalize_path);
    for state in ["active", "published"] {
        if let Some(entry) = registry.sidequests.values().find(|entry| {
            if entry.state != state {
                return false;
            }
            let by_path = current_worktree.as_deref().is_some_and(|worktree| {
                crate::interlock::paths_equal(
                    &crate::interlock::normalize_path(Path::new(&entry.path)),
                    worktree,
                )
            });
            let by_worktree = entry.wt_name == wt_name
                && main_repo_root.as_deref().is_some_and(|root| {
                    crate::interlock::paths_equal(
                        &crate::interlock::normalize_path(Path::new(&entry.repo_root)),
                        root,
                    )
                });
            by_path || by_worktree
        }) {
            return Ok(Some(entry.clone()));
        }
    }
    Ok(None)
}

pub(crate) fn read_profile_sidequests(
    profile: &Path,
) -> Result<SidequestRegistry, SidequestStoreError> {
    read_profile_sidequests_with_options(profile, LockOptions::default())
}

fn read_profile_sidequests_with_options(
    profile: &Path,
    options: LockOptions,
) -> Result<SidequestRegistry, SidequestStoreError> {
    match fs::symlink_metadata(profile) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(empty_registry()),
        Err(error) => {
            return Err(SidequestStoreError::Io {
                path: profile.join("sidequests.json"),
                detail: error.to_string(),
            })
        }
    }
    let resource = locks::LockResource::global_sidequest_registry(profile);
    locks::run_guarded_resource(&resource, options, || {
        read_profile_sidequests_unlocked(profile)
    })
    .map_err(|error| match error {
        locks::GuardedError::Operation(inner) => inner,
        other => SidequestStoreError::Lock(other.to_string()),
    })
}

fn read_profile_sidequests_unlocked(
    profile: &Path,
) -> Result<SidequestRegistry, SidequestStoreError> {
    let path = profile.join("sidequests.json");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(empty_registry()),
        Err(error) => {
            return Err(SidequestStoreError::Io {
                path,
                detail: error.to_string(),
            })
        }
    };
    parse_registry(&path, &text)
}

pub fn mutate_global_sidequests<F>(
    home_dir: &Path,
    mutate: F,
) -> Result<SidequestRegistry, SidequestStoreError>
where
    F: FnOnce(&mut SidequestRegistry),
{
    let _sample = crate::perf::sample("sidequest:save-registry");
    mutate_profile_sidequests(&profile_dir(home_dir), |registry| {
        mutate(registry);
        Ok(())
    })
}

pub fn try_mutate_global_sidequests<T, E, F>(
    home_dir: &Path,
    mutate: F,
) -> Result<T, SidequestMutateError<E>>
where
    F: FnOnce(&mut SidequestRegistry) -> Result<T, E>,
{
    let profile = profile_dir(home_dir);
    fs::create_dir_all(&profile).map_err(|error| {
        SidequestMutateError::Store(SidequestStoreError::Io {
            path: profile.clone(),
            detail: error.to_string(),
        })
    })?;
    let resource = locks::LockResource::global_sidequest_registry(&profile);
    locks::run_guarded_resource(
        &resource,
        LockOptions::default(),
        || -> Result<T, SidequestMutateError<E>> {
            let mut registry =
                read_profile_sidequests_unlocked(&profile).map_err(SidequestMutateError::Store)?;
            let value = mutate(&mut registry).map_err(SidequestMutateError::Rejected)?;
            registry.version = REGISTRY_VERSION;
            for entry in registry.sidequests.values_mut() {
                if entry.metadata.as_ref().is_some_and(BTreeMap::is_empty) {
                    entry.metadata = None;
                }
            }
            sidecar::write_json_atomic(&profile.join("sidequests.json"), &registry).map_err(
                |error| {
                    SidequestMutateError::Store(SidequestStoreError::Io {
                        path: profile.join("sidequests.json"),
                        detail: error.to_string(),
                    })
                },
            )?;
            Ok(value)
        },
    )
    .map_err(|error| match error {
        locks::GuardedError::Operation(inner) => inner,
        locks::GuardedError::Acquire(error) | locks::GuardedError::Compromised(error) => {
            SidequestMutateError::Store(SidequestStoreError::Lock(error.to_string()))
        }
        locks::GuardedError::Release(error) => {
            SidequestMutateError::Store(SidequestStoreError::Lock(error.to_string()))
        }
    })
}

pub(crate) fn mutate_profile_sidequests<F>(
    profile: &Path,
    mutate: F,
) -> Result<SidequestRegistry, SidequestStoreError>
where
    F: FnOnce(&mut SidequestRegistry) -> Result<(), SidequestStoreError>,
{
    mutate_profile_sidequests_with_options(profile, LockOptions::default(), mutate)
}

fn mutate_profile_sidequests_with_options<F>(
    profile: &Path,
    options: LockOptions,
    mutate: F,
) -> Result<SidequestRegistry, SidequestStoreError>
where
    F: FnOnce(&mut SidequestRegistry) -> Result<(), SidequestStoreError>,
{
    fs::create_dir_all(profile).map_err(|error| SidequestStoreError::Io {
        path: profile.to_path_buf(),
        detail: error.to_string(),
    })?;
    let resource = locks::LockResource::global_sidequest_registry(profile);
    let written = locks::run_guarded_resource(
        &resource,
        options,
        || -> Result<SidequestRegistry, SidequestStoreError> {
            let mut registry = read_profile_sidequests_unlocked(profile)?;
            mutate(&mut registry)?;
            registry.version = REGISTRY_VERSION;
            for entry in registry.sidequests.values_mut() {
                if entry.metadata.as_ref().is_some_and(BTreeMap::is_empty) {
                    entry.metadata = None;
                }
            }
            sidecar::write_json_atomic(&profile.join("sidequests.json"), &registry).map_err(
                |error| SidequestStoreError::Io {
                    path: profile.join("sidequests.json"),
                    detail: error.to_string(),
                },
            )?;
            Ok(registry)
        },
    )
    .map_err(|error| SidequestStoreError::Lock(error.to_string()))?;
    Ok(written)
}

/// Fold a v1 per-repo registry into the global registry.
///
/// Physical worktree relocation is not available. A missing old path whose
/// global target already exists is adopted. Every other entry keeps its path.
pub fn migrate_repo_sidequests(
    repo_root: &Path,
    workspace_dir: &Path,
    home_dir: &Path,
) -> Result<(), SidequestStoreError> {
    let legacy_path = legacy_registry_path(workspace_dir);
    let Some(legacy) = read_legacy(&legacy_path)? else {
        return Ok(());
    };
    let identity = workspace_init::ensure_repo_identity(repo_root)
        .map_err(|error| SidequestStoreError::Identity(error.to_string()))?
        .as_str()
        .to_owned();
    let repo_root_text = repo_root.to_string_lossy().into_owned();
    let existing = read_global_sidequests(home_dir)?;
    let mut folded = BTreeMap::new();
    let mut remaining = BTreeMap::new();
    for (name, entry) in legacy.sidequests {
        if existing.sidequests.contains_key(&name) {
            remaining.insert(name, entry);
            continue;
        }
        let path = adopt_relocated_path(home_dir, &name, &entry.path);
        folded.insert(
            name.clone(),
            SidequestEntry {
                entry_id: None,
                integration_mode: None,
                finish_mode: None,
                landing: None,
                name: entry.name,
                path,
                wt_name: entry.wt_name,
                origin_wt_name: entry.origin_wt_name,
                repo_root: repo_root_text.clone(),
                repo_identity: Some(identity.clone()),
                stream: entry.stream,
                origin_stream: entry.origin_stream,
                origin_ref: entry.origin_ref,
                base_sha: entry.base_sha,
                owner: entry.owner,
                state: entry.state,
                created_at: entry.created_at,
                merged_commit: entry.merged_commit,
                setup: entry.setup,
                cow: None,
                metadata: entry.metadata,
            },
        );
    }
    if !folded.is_empty() {
        mutate_global_sidequests(home_dir, |registry| {
            for (name, entry) in folded {
                match registry.sidequests.entry(name) {
                    std::collections::btree_map::Entry::Occupied(existing) => {
                        remaining.insert(existing.key().clone(), legacy_from_entry(&entry));
                    }
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(entry);
                    }
                }
            }
        })?;
    }
    if remaining.is_empty() {
        match fs::remove_file(&legacy_path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(SidequestStoreError::Io {
                    path: legacy_path,
                    detail: error.to_string(),
                })
            }
        }
    } else {
        let kept = LegacyRegistry {
            version: LEGACY_VERSION,
            sidequests: remaining,
        };
        sidecar::write_json_atomic(&legacy_path, &kept).map_err(|error| {
            SidequestStoreError::Io {
                path: legacy_path,
                detail: error.to_string(),
            }
        })?;
    }
    Ok(())
}

fn adopt_relocated_path(home_dir: &Path, name: &str, current: &str) -> String {
    let target = sidequests_root(home_dir).join(name);
    let current_path = Path::new(current);
    if current_path == target {
        return current.to_owned();
    }
    if !current_path.exists() && target.exists() {
        return target.to_string_lossy().into_owned();
    }
    current.to_owned()
}

fn legacy_from_entry(entry: &SidequestEntry) -> LegacyEntry {
    LegacyEntry {
        name: entry.name.clone(),
        path: entry.path.clone(),
        wt_name: entry.wt_name.clone(),
        origin_wt_name: entry.origin_wt_name.clone(),
        stream: entry.stream.clone(),
        origin_stream: entry.origin_stream.clone(),
        origin_ref: entry.origin_ref.clone(),
        base_sha: entry.base_sha.clone(),
        owner: entry.owner.clone(),
        state: entry.state.clone(),
        created_at: entry.created_at.clone(),
        merged_commit: entry.merged_commit.clone(),
        setup: entry.setup.clone(),
        metadata: entry.metadata.clone(),
    }
}

#[derive(Deserialize)]
struct RegistryVersionHeader {
    version: Option<u64>,
}

pub(crate) fn parse_registry(
    path: &Path,
    text: &str,
) -> Result<SidequestRegistry, SidequestStoreError> {
    sidecar::reject_duplicate_json_keys(text).map_err(|detail| SidequestStoreError::Corrupt {
        path: path.to_path_buf(),
        detail,
    })?;
    let header: RegistryVersionHeader =
        serde_json::from_str(text).map_err(|error| SidequestStoreError::Corrupt {
            path: path.to_path_buf(),
            detail: error.to_string(),
        })?;
    match header.version {
        Some(version) if version == u64::from(REGISTRY_VERSION) => {}
        Some(version) => {
            return Err(SidequestStoreError::UnsupportedVersion {
                path: path.to_path_buf(),
                version,
            })
        }
        None => {
            return Err(SidequestStoreError::Corrupt {
                path: path.to_path_buf(),
                detail: "missing version".to_owned(),
            })
        }
    }
    serde_json::from_str(text).map_err(|error| SidequestStoreError::Corrupt {
        path: path.to_path_buf(),
        detail: error.to_string(),
    })
}

fn read_legacy(path: &Path) -> Result<Option<LegacyRegistry>, SidequestStoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(SidequestStoreError::Io {
                path: path.to_path_buf(),
                detail: error.to_string(),
            })
        }
    };
    if sidecar::reject_duplicate_json_keys(&text).is_err() {
        return Ok(None);
    }
    let Ok(header) = serde_json::from_str::<RegistryVersionHeader>(&text) else {
        return Ok(None);
    };
    if header.version != Some(u64::from(LEGACY_VERSION)) {
        return Ok(None);
    }
    match serde_json::from_str(&text) {
        Ok(registry) => Ok(Some(registry)),
        Err(error) => match error.classify() {
            serde_json::error::Category::Io => Ok(None),
            serde_json::error::Category::Syntax => Ok(None),
            serde_json::error::Category::Data => Ok(None),
            serde_json::error::Category::Eof => Ok(None),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_home(label: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("soda-sq-registry-{label}-{stamp}-{id}"));
        fs::create_dir_all(&path)?;
        Ok(path)
    }

    fn sample(name: &str) -> SidequestEntry {
        SidequestEntry {
            entry_id: None,
            integration_mode: None,
            finish_mode: None,
            landing: None,
            name: name.to_owned(),
            path: format!("C:/sq/{name}"),
            wt_name: name.to_owned(),
            origin_wt_name: "origin".to_owned(),
            repo_root: "C:/repo".to_owned(),
            repo_identity: Some("identity".to_owned()),
            stream: name.to_owned(),
            origin_stream: "default".to_owned(),
            origin_ref: "refs/heads/main".to_owned(),
            base_sha: "abc".to_owned(),
            owner: None,
            state: "active".to_owned(),
            created_at: "2026-09-27T00:00:00Z".to_owned(),
            merged_commit: None,
            setup: None,
            cow: None,
            metadata: None,
        }
    }

    #[test]
    fn absent_registry_reads_as_empty_version_two() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("absent")?;
        let registry = read_global_sidequests(&home)?;
        assert_eq!(registry.version, 2);
        assert!(registry.sidequests.is_empty());
        Ok(())
    }

    #[test]
    fn mutate_round_trips_and_omits_empty_metadata() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("round")?;
        let mut entry = sample("alpha");
        entry.metadata = Some(BTreeMap::new());
        mutate_global_sidequests(&home, |registry| {
            registry
                .sidequests
                .insert(entry.name.clone(), entry.clone());
        })?;
        let restored = read_global_sidequests(&home)?;
        assert!(restored.sidequests["alpha"].metadata.is_none());
        let text = fs::read_to_string(registry_path(&home))?;
        assert!(text.contains("\"version\": 2"));
        assert!(!text.contains("\"metadata\""));
        Ok(())
    }

    #[test]
    fn corrupt_and_future_versions_fail_loud() -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("bad")?;
        fs::create_dir_all(profile_dir(&home))?;
        fs::write(registry_path(&home), "{")?;
        let error = read_global_sidequests(&home)
            .err()
            .ok_or_else(|| std::io::Error::other("expected corrupt registry to return an error"))?;
        assert!(error.to_string().contains("will not silently overwrite"));
        fs::write(registry_path(&home), "{\"version\":9,\"sidequests\":{}}")?;
        let error = read_global_sidequests(&home).err().ok_or_else(|| {
            std::io::Error::other("expected future registry version to return an error")
        })?;
        assert!(error.to_string().contains("version 9"));
        Ok(())
    }

    #[test]
    fn mutate_profile_sidequests_uses_canonical_global_registry_lock(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let home = temp_home("canonical-lock")?;
        let profile = profile_dir(&home);
        fs::create_dir_all(&profile)?;
        let fast = LockOptions::default()
            .with_max_retries(0)
            .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);
        let mut held = locks::acquire_resource(
            &locks::LockResource::global_sidequest_registry(&profile),
            fast.clone(),
        )?;
        let error =
            super::mutate_profile_sidequests_with_options(&profile, fast.clone(), |_| Ok(()))
                .err()
                .ok_or_else(|| std::io::Error::other("expected registry lock contention"))?;
        assert!(matches!(error, SidequestStoreError::Lock(_)));
        let read_error = super::read_profile_sidequests_with_options(&profile, fast)
            .err()
            .ok_or_else(|| std::io::Error::other("expected registry read lock contention"))?;
        assert!(matches!(read_error, SidequestStoreError::Lock(_)));
        held.release()?;
        Ok(())
    }

    #[test]
    fn parse_registry_rejects_duplicate_json_keys() {
        let path = Path::new("sidequests.json");
        let dup_top = r#"{"version":1,"version":2,"sidequests":{}}"#;
        assert!(
            parse_registry(path, dup_top).is_err(),
            "duplicate top-level version key must be rejected"
        );
        let dup_sidequest = r#"{
            "version": 2,
            "sidequests": {
                "sq": {
                    "name": "sq",
                    "wtName": "sq",
                    "originWtName": "main",
                    "repoRoot": "C:/repo",
                    "stream": "sq",
                    "originStream": "main",
                    "originRef": "refs/heads/main",
                    "baseSha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "owner": "user",
                    "state": "active",
                    "createdAt": "2026-01-01T00:00:00Z"
                },
                "sq": {
                    "name": "sq",
                    "wtName": "sq",
                    "originWtName": "main",
                    "repoRoot": "C:/repo",
                    "stream": "sq",
                    "originStream": "main",
                    "originRef": "refs/heads/main",
                    "baseSha": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                    "owner": "user",
                    "state": "active",
                    "createdAt": "2026-01-01T00:00:00Z"
                }
            }
        }"#;
        assert!(
            parse_registry(path, dup_sidequest).is_err(),
            "duplicate sidequest entry key must be rejected"
        );
    }
}

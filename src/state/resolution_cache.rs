use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::locks::{self, LockError, LockOptions, LockResource};
use crate::sidecar::{self, SidecarError};
use crate::workspace_paths::WorkspacePaths;

pub const RESOLUTION_CACHE_VERSION: u32 = 2;
/// Measured on active repo: 193 entries (median 7.5 KiB, avg 27.4 KiB) grew to 5.18 MiB over 5 months.
/// Capping at 256 entries and 2 MiB keeps recent conflict resolutions while preventing unbounded growth.
pub const DEFAULT_RESOLUTION_CACHE_MAX_ENTRIES: usize = 256;
pub const DEFAULT_RESOLUTION_CACHE_MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ResolutionCache {
    pub version: u32,
    pub entries: BTreeMap<String, ResolutionCacheValue>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ResolutionCacheEntry {
    pub resolution: Option<String>,
    pub mode: Option<String>,
    pub provenance: String,
    #[serde(rename = "recordedAt")]
    pub recorded_at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ChunkResolutionEntry {
    #[serde(rename = "ref")]
    pub r#ref: String,
    pub provenance: String,
    #[serde(rename = "recordedAt")]
    pub recorded_at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ResolutionCacheValue {
    Chunk(ChunkResolutionEntry),
    Whole(ResolutionCacheEntry),
}

#[derive(Debug)]
pub enum ResolutionCacheError {
    Sidecar(SidecarError),
    Lock(LockError),
    LockRelease(locks::LockReleaseError),
    InvalidEntry { key: String, reason: String },
    InvalidBase64 { key: String, reason: String },
    InvalidChunkReference(String),
    ClockBeforeEpoch,
}

impl fmt::Display for ResolutionCacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sidecar(error) => error.fmt(formatter),
            Self::Lock(error) => error.fmt(formatter),
            Self::LockRelease(error) => error.fmt(formatter),
            Self::InvalidEntry { key, reason } => {
                write!(
                    formatter,
                    "invalid resolution-cache entry {key:?}: {reason}"
                )
            }
            Self::InvalidBase64 { key, reason } => {
                write!(
                    formatter,
                    "invalid resolution-cache bytes for {key:?}: {reason}"
                )
            }
            Self::InvalidChunkReference(reference) => {
                write!(
                    formatter,
                    "invalid resolution-cache chunk ref {reference:?}"
                )
            }
            Self::ClockBeforeEpoch => formatter.write_str("system clock is before Unix epoch"),
        }
    }
}

impl std::error::Error for ResolutionCacheError {}

impl From<SidecarError> for ResolutionCacheError {
    fn from(error: SidecarError) -> Self {
        Self::Sidecar(error)
    }
}

impl From<LockError> for ResolutionCacheError {
    fn from(error: LockError) -> Self {
        Self::Lock(error)
    }
}

impl From<locks::LockReleaseError> for ResolutionCacheError {
    fn from(error: locks::LockReleaseError) -> Self {
        Self::LockRelease(error)
    }
}

impl ResolutionCache {
    pub fn empty() -> Self {
        Self {
            version: RESOLUTION_CACHE_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

pub fn read_resolution_cache(path: &Path) -> Result<ResolutionCache, ResolutionCacheError> {
    let (cache, _) = sidecar::read_json_strict(path, ResolutionCache::empty())?;
    if cache.version != RESOLUTION_CACHE_VERSION {
        return Err(ResolutionCacheError::Sidecar(
            SidecarError::UnsupportedVersion {
                path: path.to_path_buf(),
                expected: RESOLUTION_CACHE_VERSION,
                found: cache.version,
            },
        ));
    }
    validate_cache(&cache)?;
    Ok(cache)
}

pub fn read_workspace_resolution_cache(
    paths: &WorkspacePaths,
) -> Result<ResolutionCache, ResolutionCacheError> {
    read_resolution_cache(&paths.resolution_cache_path())
}

pub fn lookup_in_cache<'a>(
    cache: &'a ResolutionCache,
    triple_hash: Option<&str>,
) -> Option<&'a ResolutionCacheEntry> {
    let key = nonempty_key(triple_hash)?;
    match cache.entries.get(&format!("file:{key}")) {
        Some(ResolutionCacheValue::Whole(entry)) => Some(entry),
        Some(ResolutionCacheValue::Chunk(_)) | None => None,
    }
}

pub fn lookup_resolution(
    paths: &WorkspacePaths,
    triple_hash: Option<&str>,
) -> Result<Option<ResolutionCacheEntry>, ResolutionCacheError> {
    let cache = read_workspace_resolution_cache(paths)?;
    Ok(lookup_in_cache(&cache, triple_hash).cloned())
}

pub fn lookup_chunk_in_cache<'a>(
    cache: &'a ResolutionCache,
    chunk_id: Option<&str>,
) -> Option<&'a ChunkResolutionEntry> {
    let key = nonempty_key(chunk_id)?;
    match cache.entries.get(&format!("chunk:{key}")) {
        Some(ResolutionCacheValue::Chunk(entry)) => Some(entry),
        Some(ResolutionCacheValue::Whole(_)) | None => None,
    }
}

pub fn lookup_chunk(
    paths: &WorkspacePaths,
    chunk_id: Option<&str>,
) -> Result<Option<ChunkResolutionEntry>, ResolutionCacheError> {
    let cache = read_workspace_resolution_cache(paths)?;
    Ok(lookup_chunk_in_cache(&cache, chunk_id).cloned())
}

#[derive(Clone, Copy, Debug)]
pub struct ChunkResolutionUpdate<'a> {
    pub chunk_id: &'a str,
    pub r#ref: &'a str,
    pub provenance: &'a str,
}

/// Atomically applies whole-file and/or chunk resolution updates under the repo-wide
/// `LockScopeKind::RepoResolutionCache` lock. Callers holding a worktree lock satisfy
/// the canonical lock order `Worktree -> RepoResolutionCache`.
pub fn record_resolutions_batch(
    paths: &WorkspacePaths,
    whole: Option<(Option<&str>, ResolutionCacheEntry)>,
    chunks: &[ChunkResolutionUpdate<'_>],
) -> Result<(), ResolutionCacheError> {
    let whole_keyed = match whole {
        Some((triple_hash, entry)) => match nonempty_key(triple_hash) {
            Some(key) => {
                let full_key = format!("file:{key}");
                validate_whole_entry(&full_key, &entry)?;
                Some((full_key, entry))
            }
            None => None,
        },
        None => None,
    };

    let mut chunk_entries = Vec::with_capacity(chunks.len());
    let recorded_at = if chunks.is_empty() {
        String::new()
    } else {
        timestamp_now()?
    };
    for update in chunks {
        let Some(chunk_id) = nonempty_key(Some(update.chunk_id)) else {
            continue;
        };
        if !matches!(update.r#ref, "base" | "ours" | "theirs") {
            return Err(ResolutionCacheError::InvalidChunkReference(
                update.r#ref.to_owned(),
            ));
        }
        chunk_entries.push((
            format!("chunk:{chunk_id}"),
            ChunkResolutionEntry {
                r#ref: update.r#ref.to_owned(),
                provenance: update.provenance.to_owned(),
                recorded_at: recorded_at.clone(),
            },
        ));
    }

    if whole_keyed.is_none() && chunk_entries.is_empty() {
        return Ok(());
    }

    let resource = LockResource::repo_resolution_cache(paths.root());
    debug_assert!(locks::LockScopeKind::Worktree < resource.scope());
    let mut guard = locks::acquire_resource(&resource, LockOptions::default())?;
    let write_result = (|| -> Result<(), ResolutionCacheError> {
        let mut cache = read_workspace_resolution_cache(paths)?;
        let mut pinned = BTreeSet::new();
        if let Some((key, entry)) = whole_keyed {
            pinned.insert(key.clone());
            cache
                .entries
                .insert(key, ResolutionCacheValue::Whole(entry));
        }
        for (key, entry) in chunk_entries {
            pinned.insert(key.clone());
            cache
                .entries
                .insert(key, ResolutionCacheValue::Chunk(entry));
        }
        prune_resolution_cache_entries(
            &mut cache,
            DEFAULT_RESOLUTION_CACHE_MAX_ENTRIES,
            DEFAULT_RESOLUTION_CACHE_MAX_BYTES,
            &pinned,
        );
        sidecar::write_json_atomic(&paths.resolution_cache_path(), &cache)?;
        Ok(())
    })();
    let release_result = guard.release();
    write_result?;
    release_result?;
    Ok(())
}

pub fn record_resolution(
    paths: &WorkspacePaths,
    triple_hash: Option<&str>,
    entry: ResolutionCacheEntry,
) -> Result<(), ResolutionCacheError> {
    record_resolutions_batch(paths, Some((triple_hash, entry)), &[])
}

pub fn record_whole_file_resolution(
    paths: &WorkspacePaths,
    triple_hash: Option<&str>,
    resolution: Option<&[u8]>,
    mode: Option<i32>,
    provenance: &str,
) -> Result<(), ResolutionCacheError> {
    record_whole_and_chunk_resolutions(paths, triple_hash, resolution, mode, provenance, &[])
}

pub fn record_whole_and_chunk_resolutions(
    paths: &WorkspacePaths,
    triple_hash: Option<&str>,
    resolution: Option<&[u8]>,
    mode: Option<i32>,
    provenance: &str,
    chunks: &[ChunkResolutionUpdate<'_>],
) -> Result<(), ResolutionCacheError> {
    let mode = crate::conflicts::mode_from_git(mode).map_err(|reason| {
        ResolutionCacheError::InvalidEntry {
            key: triple_hash.unwrap_or("unkeyed resolution").to_owned(),
            reason,
        }
    })?;
    let resolution = resolution.map(encode_base64);
    let whole = Some((
        triple_hash,
        ResolutionCacheEntry {
            resolution,
            mode,
            provenance: provenance.to_owned(),
            recorded_at: timestamp_now()?,
        },
    ));
    record_resolutions_batch(paths, whole, chunks)
}

pub fn record_chunk_resolution(
    paths: &WorkspacePaths,
    chunk_id: Option<&str>,
    r#ref: &str,
    provenance: &str,
) -> Result<(), ResolutionCacheError> {
    let Some(chunk_id) = nonempty_key(chunk_id) else {
        return Ok(());
    };
    record_resolutions_batch(
        paths,
        None,
        &[ChunkResolutionUpdate {
            chunk_id,
            r#ref,
            provenance,
        }],
    )
}

impl ResolutionCacheEntry {
    pub fn decoded_resolution(&self, key: &str) -> Result<Option<Vec<u8>>, ResolutionCacheError> {
        self.resolution
            .as_deref()
            .map(|encoded| {
                decode_base64(encoded).map_err(|reason| ResolutionCacheError::InvalidBase64 {
                    key: key.to_owned(),
                    reason,
                })
            })
            .transpose()
    }
}

pub fn triple_hash(
    base: Option<&[u8]>,
    ours: Option<&[u8]>,
    theirs: Option<&[u8]>,
    base_mode: Option<i32>,
    ours_mode: Option<i32>,
    theirs_mode: Option<i32>,
) -> String {
    let mut hash = Sha256::new();
    for (bytes, mode) in [(base, base_mode), (ours, ours_mode), (theirs, theirs_mode)] {
        match bytes {
            Some(bytes) => {
                hash.update(bytes.len().to_string().as_bytes());
                hash.update(*b":");
                hash.update(bytes);
            }
            None => hash.update(b"\0null\0"),
        }
        hash.update(b"m:");
        match mode {
            Some(mode) => hash.update(format!("{mode:o}").as_bytes()),
            None => hash.update(b"none"),
        }
        hash.update([0]);
    }
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn validate_cache(cache: &ResolutionCache) -> Result<(), ResolutionCacheError> {
    for (key, value) in &cache.entries {
        if key.trim().is_empty() {
            return Err(ResolutionCacheError::InvalidEntry {
                key: key.clone(),
                reason: "key must not be blank".to_owned(),
            });
        }
        if let Some(id) = key.strip_prefix("file:") {
            if id.is_empty() {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "file key must include an id".to_owned(),
                });
            }
            let ResolutionCacheValue::Whole(entry) = value else {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "file key must contain a whole-file entry".to_owned(),
                });
            };
            validate_whole_entry(key, entry)?;
        } else if let Some(id) = key.strip_prefix("chunk:") {
            if id.is_empty() {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "chunk key must include an id".to_owned(),
                });
            }
            let ResolutionCacheValue::Chunk(entry) = value else {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "chunk key must contain a chunk entry".to_owned(),
                });
            };
            validate_chunk_entry(key, entry)?;
        } else if key.contains(':') {
            return Err(ResolutionCacheError::InvalidEntry {
                key: key.clone(),
                reason: "key must use the file: or chunk: namespace".to_owned(),
            });
        } else {
            return Err(ResolutionCacheError::InvalidEntry {
                key: key.clone(),
                reason: "legacy bare resolution-cache key is unsupported; run `sd doctor fix` to migrate".to_owned(),
            });
        }
    }
    Ok(())
}

pub(crate) fn inspect_legacy_resolution_cache(path: &Path) -> Result<bool, ResolutionCacheError> {
    let (cache, existed) = sidecar::read_json_strict(path, ResolutionCache::empty())?;
    if !existed {
        return Ok(false);
    }
    if cache.version == 1 {
        validate_legacy_entries(&cache)?;
        return Ok(true);
    }
    if cache.version != RESOLUTION_CACHE_VERSION {
        return Err(ResolutionCacheError::Sidecar(
            SidecarError::UnsupportedVersion {
                path: path.to_path_buf(),
                expected: RESOLUTION_CACHE_VERSION,
                found: cache.version,
            },
        ));
    }
    let has_bare = cache
        .entries
        .keys()
        .any(|key| !key.starts_with("file:") && !key.starts_with("chunk:") && !key.contains(':'));
    if has_bare {
        validate_legacy_entries(&cache)?;
        return Ok(true);
    }
    validate_cache(&cache)?;
    Ok(false)
}

pub(crate) fn migrate_legacy_resolution_cache_for_doctor(
    path: &Path,
) -> Result<bool, ResolutionCacheError> {
    if !inspect_legacy_resolution_cache(path)? {
        return Ok(false);
    }
    let (cache, existed) = sidecar::read_json_strict(path, ResolutionCache::empty())?;
    if !existed {
        return Ok(false);
    }
    let mut migrated = BTreeMap::new();
    for (key, value) in &cache.entries {
        if key.starts_with("file:") || key.starts_with("chunk:") {
            migrated.insert(key.clone(), value.clone());
        }
    }
    for (key, value) in cache.entries {
        if !key.starts_with("file:") && !key.starts_with("chunk:") {
            migrated.entry(format!("file:{key}")).or_insert(value);
        }
    }
    let updated = ResolutionCache {
        version: RESOLUTION_CACHE_VERSION,
        entries: migrated,
    };
    validate_cache(&updated)?;
    sidecar::write_json_atomic(path, &updated)?;
    Ok(true)
}

fn entry_recorded_at(value: &ResolutionCacheValue) -> &str {
    match value {
        ResolutionCacheValue::Whole(entry) => &entry.recorded_at,
        ResolutionCacheValue::Chunk(entry) => &entry.recorded_at,
    }
}

fn serialized_cache_bytes(cache: &ResolutionCache) -> usize {
    serde_json::to_vec_pretty(cache)
        .map(|bytes| bytes.len().saturating_add(1))
        .unwrap_or(0)
}

fn serialized_entry_bytes(key: &str, value: &ResolutionCacheValue) -> usize {
    serde_json::to_vec_pretty(value)
        .map(|bytes| bytes.len().saturating_add(key.len()).saturating_add(10))
        .unwrap_or(key.len())
}

/// Evicts oldest entries by `recordedAt` (tie-breaking by key) until entry count and pretty-JSON
/// byte size fit within `max_entries` and `max_bytes`, preserving `pinned_keys`.
pub fn prune_resolution_cache_entries(
    cache: &mut ResolutionCache,
    max_entries: usize,
    max_bytes: usize,
    pinned_keys: &BTreeSet<String>,
) -> usize {
    let mut current_bytes = serialized_cache_bytes(cache);
    if cache.entries.len() <= max_entries && current_bytes <= max_bytes {
        return 0;
    }

    let mut candidates = cache
        .entries
        .iter()
        .filter(|(key, _)| !pinned_keys.contains(key.as_str()))
        .map(|(key, value)| {
            (
                entry_recorded_at(value).to_owned(),
                key.clone(),
                serialized_entry_bytes(key, value),
            )
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));

    let mut removed = 0usize;
    let mut index = 0usize;
    while index < candidates.len()
        && (cache.entries.len() > max_entries || current_bytes > max_bytes)
    {
        if cache.entries.len() <= 1 && max_entries >= 1 {
            break;
        }
        let (_, key, est_bytes) = &candidates[index];
        if cache.entries.remove(key).is_some() {
            removed += 1;
            current_bytes = current_bytes.saturating_sub(*est_bytes);
        }
        index += 1;
    }

    // WHY: Per-entry indentation overhead estimates can slightly over-subtract; verify exact pretty
    // JSON size and trim any remaining oldest unpinned entries so on-disk size stays within budget.
    if cache.entries.len() > 1 && serialized_cache_bytes(cache) > max_bytes {
        while index < candidates.len() && cache.entries.len() > 1 {
            let (_, key, _) = &candidates[index];
            index += 1;
            if cache.entries.remove(key).is_some() {
                removed += 1;
                if serialized_cache_bytes(cache) <= max_bytes {
                    break;
                }
            }
        }
    }

    removed
}

pub(crate) fn inspect_resolution_cache_prunable(
    path: &Path,
) -> Result<(usize, usize), ResolutionCacheError> {
    if !path.is_file() {
        return Ok((0, 0));
    }
    let mut cache = read_resolution_cache(path)?;
    let bytes_before = serialized_cache_bytes(&cache);
    let removed = prune_resolution_cache_entries(
        &mut cache,
        DEFAULT_RESOLUTION_CACHE_MAX_ENTRIES,
        DEFAULT_RESOLUTION_CACHE_MAX_BYTES,
        &BTreeSet::new(),
    );
    Ok((removed, bytes_before))
}

pub(crate) fn prune_workspace_resolution_cache_for_doctor(
    paths: &WorkspacePaths,
) -> Result<(usize, usize, usize), ResolutionCacheError> {
    let path = paths.resolution_cache_path();
    if !path.is_file() {
        return Ok((0, 0, 0));
    }
    let resource = LockResource::repo_resolution_cache(paths.root());
    let mut guard = locks::acquire_resource(&resource, LockOptions::default())?;
    let result = (|| -> Result<(usize, usize, usize), ResolutionCacheError> {
        let mut cache = read_workspace_resolution_cache(paths)?;
        let bytes_before = serialized_cache_bytes(&cache);
        let removed = prune_resolution_cache_entries(
            &mut cache,
            DEFAULT_RESOLUTION_CACHE_MAX_ENTRIES,
            DEFAULT_RESOLUTION_CACHE_MAX_BYTES,
            &BTreeSet::new(),
        );
        if removed == 0 {
            return Ok((0, bytes_before, bytes_before));
        }
        let bytes_after = serialized_cache_bytes(&cache);
        sidecar::write_json_atomic(&path, &cache)?;
        Ok((removed, bytes_before, bytes_after))
    })();
    let release_result = guard.release();
    let outcome = result?;
    release_result?;
    Ok(outcome)
}

fn validate_legacy_entries(cache: &ResolutionCache) -> Result<(), ResolutionCacheError> {
    for (key, value) in &cache.entries {
        if key.trim().is_empty() {
            return Err(ResolutionCacheError::InvalidEntry {
                key: key.clone(),
                reason: "key must not be blank".to_owned(),
            });
        }
        if let Some(id) = key.strip_prefix("file:") {
            if id.is_empty() {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "file key must include an id".to_owned(),
                });
            }
            let ResolutionCacheValue::Whole(entry) = value else {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "file key must contain a whole-file entry".to_owned(),
                });
            };
            validate_whole_entry(key, entry)?;
        } else if let Some(id) = key.strip_prefix("chunk:") {
            if id.is_empty() {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "chunk key must include an id".to_owned(),
                });
            }
            let ResolutionCacheValue::Chunk(entry) = value else {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "chunk key must contain a chunk entry".to_owned(),
                });
            };
            validate_chunk_entry(key, entry)?;
        } else if key.contains(':') {
            return Err(ResolutionCacheError::InvalidEntry {
                key: key.clone(),
                reason: "key must use the file: or chunk: namespace".to_owned(),
            });
        } else {
            let ResolutionCacheValue::Whole(entry) = value else {
                return Err(ResolutionCacheError::InvalidEntry {
                    key: key.clone(),
                    reason: "legacy bare keys must contain whole-file entries".to_owned(),
                });
            };
            validate_whole_entry(key, entry)?;
        }
    }
    Ok(())
}

fn validate_whole_entry(
    key: &str,
    entry: &ResolutionCacheEntry,
) -> Result<(), ResolutionCacheError> {
    if entry.provenance.is_empty() || entry.recorded_at.is_empty() {
        return Err(ResolutionCacheError::InvalidEntry {
            key: key.to_owned(),
            reason: "provenance and recordedAt must be strings with content".to_owned(),
        });
    }
    match (&entry.resolution, &entry.mode) {
        (Some(encoded), Some(_)) => {
            decode_base64(encoded).map_err(|reason| ResolutionCacheError::InvalidBase64 {
                key: key.to_owned(),
                reason,
            })?;
        }
        (Some(_), None) => {
            return Err(ResolutionCacheError::InvalidEntry {
                key: key.to_owned(),
                reason: "a present resolution requires a file mode".to_owned(),
            });
        }
        (None, None) => {}
        (None, Some(_)) => {
            return Err(ResolutionCacheError::InvalidEntry {
                key: key.to_owned(),
                reason: "a deleted resolution must not have a file mode".to_owned(),
            });
        }
    }
    Ok(())
}

fn validate_chunk_entry(
    key: &str,
    entry: &ChunkResolutionEntry,
) -> Result<(), ResolutionCacheError> {
    if !matches!(entry.r#ref.as_str(), "base" | "ours" | "theirs") {
        return Err(ResolutionCacheError::InvalidEntry {
            key: key.to_owned(),
            reason: "ref must be base, ours, or theirs".to_owned(),
        });
    }
    if entry.provenance.is_empty() || entry.recorded_at.is_empty() {
        return Err(ResolutionCacheError::InvalidEntry {
            key: key.to_owned(),
            reason: "provenance and recordedAt must be strings with content".to_owned(),
        });
    }
    Ok(())
}

fn nonempty_key(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

fn timestamp_now() -> Result<String, ResolutionCacheError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ResolutionCacheError::ClockBeforeEpoch)?;
    let total_seconds = duration.as_secs();
    let days = total_seconds / 86_400;
    let seconds = total_seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    let hour = seconds / 3_600;
    let minute = (seconds % 3_600) / 60;
    let second = seconds % 60;
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:03}Z",
        duration.subsec_millis()
    ))
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted / 146_097
    } else {
        (shifted - 146_096) / 146_097
    };
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    (year + if month <= 2 { 1 } else { 0 }, month, day)
}

fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(*chunk.get(1).unwrap_or(&0));
        let third = u32::from(*chunk.get(2).unwrap_or(&0));
        let value = (first << 16) | (second << 8) | third;
        encoded.push(ALPHABET[((value >> 18) & 0x3f) as usize] as char);
        encoded.push(ALPHABET[((value >> 12) & 0x3f) as usize] as char);
        encoded.push(if chunk.len() > 1 {
            ALPHABET[((value >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        encoded.push(if chunk.len() > 2 {
            ALPHABET[(value & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    encoded
}

pub(crate) use crate::sidecar::decode_base64;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;
    use serde_json::json;
    use std::fs;
    fn test_paths() -> (WorkspacePaths, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("soda-resolution-cache-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).required("create resolution cache test directory");
        (WorkspacePaths::new(&root), root)
    }

    fn whole_entry(value: &[u8]) -> ResolutionCacheEntry {
        ResolutionCacheEntry {
            resolution: Some(encode_base64(value)),
            mode: Some("100644".to_owned()),
            provenance: "test".to_owned(),
            recorded_at: "2026-01-01T00:00:00.000Z".to_owned(),
        }
    }

    #[test]
    fn absent_cache_reads_as_empty() {
        let (paths, root) = test_paths();
        let cache = read_workspace_resolution_cache(&paths).required("read absent cache");
        assert_eq!(cache.version, RESOLUTION_CACHE_VERSION);
        assert!(cache.entries.is_empty());
        fs::remove_dir_all(root).required("remove resolution cache test directory");
    }

    #[test]
    fn versions_and_entries_are_strict() {
        let (paths, root) = test_paths();
        let path = paths.resolution_cache_path();
        fs::write(
            &path,
            serde_json::to_vec(&json!({"version": 1, "entries": {}}))
                .required("serialize old cache"),
        )
        .required("write old cache");
        assert!(matches!(
            read_workspace_resolution_cache(&paths),
            Err(ResolutionCacheError::Sidecar(
                SidecarError::UnsupportedVersion { .. }
            ))
        ));

        fs::write(&path, b"{").required("write malformed cache");
        assert!(matches!(
            read_workspace_resolution_cache(&paths),
            Err(ResolutionCacheError::Sidecar(SidecarError::Parse { .. }))
        ));

        fs::write(
            &path,
            serde_json::to_vec(&json!({
                "version": 2,
                "entries": {"file:hash": {"resolution": 7, "mode": "100644", "provenance": "x", "recordedAt": "x"}}
            }))
            .required("serialize malformed entry"),
        )
        .required("write malformed entry");
        assert!(read_workspace_resolution_cache(&paths).is_err());
        fs::remove_dir_all(root).required("remove resolution cache test directory");
    }

    #[test]
    fn whole_file_namespace_rejects_bare_keys_until_doctor_migrates() {
        let (paths, root) = test_paths();
        let path = paths.resolution_cache_path();
        let legacy = whole_entry(b"legacy");
        let mut entries = BTreeMap::new();
        entries.insert("hash".to_owned(), ResolutionCacheValue::Whole(legacy));
        sidecar::write_json_atomic(
            &path,
            &ResolutionCache {
                version: RESOLUTION_CACHE_VERSION,
                entries,
            },
        )
        .required("write legacy cache");
        let error = lookup_resolution(&paths, Some("hash"))
            .expect_err("normal read must reject bare resolution-cache keys");
        assert!(error.to_string().contains("sd doctor fix"));
        assert!(inspect_legacy_resolution_cache(&path).required("detect bare key"));
        assert!(migrate_legacy_resolution_cache_for_doctor(&path)
            .required("doctor migrates bare resolution-cache key"));

        let cache = read_workspace_resolution_cache(&paths).required("read migrated cache");
        assert!(!cache.entries.contains_key("hash"));
        assert!(cache.entries.contains_key("file:hash"));

        record_resolution(&paths, Some("hash"), whole_entry(b"new"))
            .required("record namespaced cache");
        let cache = read_workspace_resolution_cache(&paths).required("read recorded cache");
        assert!(!cache.entries.contains_key("hash"));
        assert!(matches!(
            cache.entries.get("file:hash"),
            Some(ResolutionCacheValue::Whole(entry)) if entry == &whole_entry(b"new")
        ));
        record_resolution(&paths, Some(" "), whole_entry(b"ignored"))
            .required("ignore blank cache key");
        fs::remove_dir_all(root).required("remove resolution cache test directory");
    }

    #[test]
    fn chunk_namespace_lookup_and_recording_are_distinct() {
        let (paths, root) = test_paths();
        record_chunk_resolution(&paths, Some("chunk-id"), "ours", "take-chunk-ref")
            .required("record chunk cache");
        assert_eq!(
            lookup_chunk(&paths, Some("chunk-id"))
                .required("lookup chunk cache")
                .expect("chunk cache hit")
                .r#ref,
            "ours"
        );
        assert!(lookup_resolution(&paths, Some("chunk-id"))
            .required("whole-file namespace lookup")
            .is_none());
        fs::remove_dir_all(root).required("remove resolution cache test directory");
    }

    #[test]
    fn whole_file_resolution_writes_typescript_file_mode() {
        let (paths, root) = test_paths();
        record_whole_file_resolution(
            &paths,
            Some("mode-parity"),
            Some(b"resolved\n"),
            Some(0o100755),
            "take-ref:topic",
        )
        .required("record whole-file resolution");
        let cache = read_workspace_resolution_cache(&paths).required("read resolution cache");
        let entry = cache
            .entries
            .get("file:mode-parity")
            .required("find stored whole-file resolution");
        assert!(matches!(
            entry,
            ResolutionCacheValue::Whole(value) if value.mode.as_deref() == Some("100755")
        ));
        fs::remove_dir_all(root).required("remove resolution cache test directory");
    }

    #[test]
    fn triple_hash_matches_typescript_string_mode_contract() {
        assert_eq!(
            triple_hash(
                Some(b"base\n"),
                Some(b"ours\n"),
                Some(b"theirs\n"),
                Some(0o100644),
                Some(0o100755),
                Some(0o100644),
            ),
            "df1d233139327bd0caac5d28f1b55744ccf8aea5a17a67ce827a44d182929804"
        );
    }

    #[test]
    fn triple_hash_is_deterministic_and_separates_null_and_mode() {
        let first = triple_hash(
            Some(b"base"),
            Some(b"ours"),
            Some(b"theirs"),
            Some(0o100644),
            Some(0o100644),
            Some(0o100644),
        );
        assert_eq!(
            first,
            triple_hash(
                Some(b"base"),
                Some(b"ours"),
                Some(b"theirs"),
                Some(0o100644),
                Some(0o100644),
                Some(0o100644),
            )
        );
        assert_ne!(
            first,
            triple_hash(
                None,
                Some(b"ours"),
                Some(b"theirs"),
                None,
                Some(0o100644),
                Some(0o100644),
            )
        );
        assert_ne!(
            first,
            triple_hash(
                Some(b"base"),
                Some(b"ours"),
                Some(b"theirs"),
                Some(0o100755),
                Some(0o100644),
                Some(0o100644),
            )
        );
    }

    #[test]
    fn resolution_cache_concurrent_writers_preserve_all_entries() {
        let (paths, root) = test_paths();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for worker in 0..2usize {
            let paths = paths.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                for idx in 0..25usize {
                    let key = format!("worker-{worker}-entry-{idx:02}");
                    let payload = format!("payload-{worker}-{idx}");
                    record_whole_file_resolution(
                        &paths,
                        Some(&key),
                        Some(payload.as_bytes()),
                        Some(0o100644),
                        "concurrent-test",
                    )
                    .map_err(|error| error.to_string())?;
                }
                Ok::<(), String>(())
            }));
        }
        for handle in handles {
            let result = handle
                .join()
                .map_err(|_| "worker thread panicked".to_owned())
                .required("join resolution cache worker");
            result.required("concurrent resolution cache write must not fail");
        }
        let cache = read_workspace_resolution_cache(&paths).required("read final cache");
        assert_eq!(
            cache.entries.len(),
            50,
            "every concurrent write must be preserved without lost updates"
        );
        fs::remove_dir_all(root).required("remove concurrent resolution cache test directory");
    }

    #[test]
    fn prune_resolution_cache_evicts_oldest_by_entry_and_byte_caps_while_keeping_pinned() {
        let mut cache = ResolutionCache::empty();
        for idx in 0..5usize {
            let key = format!("file:entry-{idx}");
            let payload = vec![b'a' + (idx as u8); 1024];
            cache.entries.insert(
                key,
                ResolutionCacheValue::Whole(ResolutionCacheEntry {
                    resolution: Some(encode_base64(&payload)),
                    mode: Some("100644".to_owned()),
                    provenance: "test".to_owned(),
                    recorded_at: format!("2026-12-0{}T00:00:00.000Z", idx + 1),
                }),
            );
        }
        let mut pinned = BTreeSet::new();
        pinned.insert("file:entry-0".to_owned());

        let removed = prune_resolution_cache_entries(&mut cache, 3, 100 * 1024, &pinned);
        assert_eq!(removed, 2);
        assert!(cache.entries.contains_key("file:entry-0"));
        assert!(!cache.entries.contains_key("file:entry-1"));
        assert!(!cache.entries.contains_key("file:entry-2"));
        assert!(cache.entries.contains_key("file:entry-3"));
        assert!(cache.entries.contains_key("file:entry-4"));

        let removed_by_bytes =
            prune_resolution_cache_entries(&mut cache, 10, 2000, &BTreeSet::new());
        assert_eq!(removed_by_bytes, 2);
        assert_eq!(cache.entries.len(), 1);
        assert!(cache.entries.contains_key("file:entry-4"));
    }

    #[test]
    fn doctor_prune_shrinks_oversized_resolution_cache_on_disk() {
        let (paths, root) = test_paths();
        let mut cache = ResolutionCache::empty();
        let big_payload = encode_base64(&vec![b'x'; 256 * 1024]);
        for idx in 0..10usize {
            cache.entries.insert(
                format!("file:big-{idx:02}"),
                ResolutionCacheValue::Whole(ResolutionCacheEntry {
                    resolution: Some(big_payload.clone()),
                    mode: Some("100644".to_owned()),
                    provenance: "test".to_owned(),
                    recorded_at: format!("2026-12-{:02}T00:00:00.000Z", idx + 1),
                }),
            );
        }
        sidecar::write_json_atomic(&paths.resolution_cache_path(), &cache)
            .required("write oversized resolution cache");

        let (prunable, bytes_before) =
            inspect_resolution_cache_prunable(&paths.resolution_cache_path())
                .required("inspect prunable cache");
        assert!(prunable > 0, "expected prunable entries in oversized cache");
        assert!(bytes_before > DEFAULT_RESOLUTION_CACHE_MAX_BYTES);

        let (removed, _, bytes_after) =
            prune_workspace_resolution_cache_for_doctor(&paths).required("prune cache for doctor");
        assert_eq!(removed, prunable);
        assert!(
            bytes_after <= DEFAULT_RESOLUTION_CACHE_MAX_BYTES,
            "bytes_after={bytes_after} must fit within cap"
        );
        let after = read_workspace_resolution_cache(&paths).required("read pruned cache");
        assert!(after.entries.contains_key("file:big-09"));
        assert!(!after.entries.contains_key("file:big-00"));
        fs::remove_dir_all(root).required("cleanup oversized resolution cache test");
    }
}

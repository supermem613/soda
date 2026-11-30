use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::sidecar::{self, SidecarError};
use crate::workspace_paths::WorkspacePaths;

pub const CURRENT_FORMAT_VERSION: u32 = 1;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ShelfManifestEntry {
    pub id: String,
    #[serde(rename = "sourceCl")]
    pub source_cl: String,
    pub name: String,
    pub timestamp: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ShelfManifest {
    #[serde(rename = "formatVersion")]
    pub format_version: u32,
    pub shelves: BTreeMap<String, ShelfManifestEntry>,
}

impl Default for ShelfManifest {
    fn default() -> Self {
        Self {
            format_version: CURRENT_FORMAT_VERSION,
            shelves: BTreeMap::new(),
        }
    }
}

#[derive(Debug)]
pub enum ShelfManifestError {
    Read {
        path: PathBuf,
        source: io::Error,
    },
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    InvalidOwnership {
        path: PathBuf,
        detail: String,
    },
    MissingFormatVersion {
        path: PathBuf,
    },
    UnsupportedFormatVersion {
        path: PathBuf,
        found: u32,
    },
    Write {
        path: PathBuf,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    Rename {
        path: PathBuf,
        temp_path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for ShelfManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    formatter,
                    "could not read shelf manifest {}: {source}",
                    path.display()
                )
            }
            Self::Parse { path, source } => {
                write!(
                    formatter,
                    "could not parse shelf manifest {}: {source}",
                    path.display()
                )
            }
            Self::InvalidOwnership { path, detail } => {
                write!(
                    formatter,
                    "invalid ownership state at {}: {detail}",
                    path.display()
                )
            }
            Self::MissingFormatVersion { path } => {
                write!(
                    formatter,
                    "shelf manifest {} has no formatVersion",
                    path.display()
                )
            }
            Self::UnsupportedFormatVersion { path, found } => {
                if *found < CURRENT_FORMAT_VERSION {
                    write!(
                        formatter,
                        "unsupported shelf manifest formatVersion at {}: expected {CURRENT_FORMAT_VERSION}, found {found}; run `sd doctor fix` to migrate",
                        path.display()
                    )
                } else {
                    write!(
                        formatter,
                        "unsupported shelf manifest formatVersion at {}: expected {CURRENT_FORMAT_VERSION}, found {found}",
                        path.display()
                    )
                }
            }
            Self::Write { path, source } => {
                write!(
                    formatter,
                    "could not write shelf manifest {}: {source}",
                    path.display()
                )
            }
            Self::Rename {
                path,
                temp_path,
                source,
            } => write!(
                formatter,
                "could not replace shelf manifest {} with {}: {source}",
                path.display(),
                temp_path.display()
            ),
        }
    }
}

impl std::error::Error for ShelfManifestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } => Some(source),
            Self::InvalidOwnership { .. } => None,
            Self::Write { source, .. } => Some(source.as_ref()),
            Self::Rename { source, .. } => Some(source),
            Self::MissingFormatVersion { .. } | Self::UnsupportedFormatVersion { .. } => None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct StoredShelfManifest {
    #[serde(rename = "formatVersion")]
    format_version: Option<u32>,
    #[serde(default)]
    shelves: Option<BTreeMap<String, ShelfManifestEntry>>,
}

pub fn read_manifest(paths: &WorkspacePaths) -> Result<ShelfManifest, ShelfManifestError> {
    let path = paths.shelf_manifest_path();
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(source) if source.kind() == io::ErrorKind::NotFound => {
            return Ok(ShelfManifest::default());
        }
        Err(source) => return Err(ShelfManifestError::Read { path, source }),
    };

    let stored: StoredShelfManifest =
        serde_json::from_str(&contents).map_err(|source| ShelfManifestError::Parse {
            path: path.clone(),
            source,
        })?;
    let format_version = stored
        .format_version
        .ok_or_else(|| ShelfManifestError::MissingFormatVersion { path: path.clone() })?;
    if format_version != CURRENT_FORMAT_VERSION {
        return Err(ShelfManifestError::UnsupportedFormatVersion {
            path,
            found: format_version,
        });
    }

    Ok(ShelfManifest {
        format_version,
        shelves: stored.shelves.unwrap_or_default(),
    })
}

pub(crate) fn inspect_legacy_shelf_manifest(
    paths: &WorkspacePaths,
) -> Result<bool, ShelfManifestError> {
    let path = paths.shelf_manifest_path();
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(source) => return Err(ShelfManifestError::Read { path, source }),
    };
    let stored: StoredShelfManifest =
        serde_json::from_str(&contents).map_err(|source| ShelfManifestError::Parse {
            path: path.clone(),
            source,
        })?;
    let format_version = stored
        .format_version
        .ok_or_else(|| ShelfManifestError::MissingFormatVersion { path: path.clone() })?;
    if format_version < CURRENT_FORMAT_VERSION {
        return Ok(true);
    }
    if format_version > CURRENT_FORMAT_VERSION {
        return Err(ShelfManifestError::UnsupportedFormatVersion {
            path,
            found: format_version,
        });
    }
    Ok(false)
}

pub(crate) fn migrate_legacy_shelf_manifest_for_doctor(
    paths: &WorkspacePaths,
) -> Result<bool, ShelfManifestError> {
    if !inspect_legacy_shelf_manifest(paths)? {
        return Ok(false);
    }
    let path = paths.shelf_manifest_path();
    let contents = fs::read_to_string(&path).map_err(|source| ShelfManifestError::Read {
        path: path.clone(),
        source,
    })?;
    let stored: StoredShelfManifest =
        serde_json::from_str(&contents).map_err(|source| ShelfManifestError::Parse {
            path: path.clone(),
            source,
        })?;
    let migrated = ShelfManifest {
        format_version: CURRENT_FORMAT_VERSION,
        shelves: stored.shelves.unwrap_or_default(),
    };
    write_manifest(paths, &migrated)?;
    Ok(true)
}

pub fn write_manifest(
    paths: &WorkspacePaths,
    manifest: &ShelfManifest,
) -> Result<(), ShelfManifestError> {
    let path = paths.shelf_manifest_path();
    let stored = ShelfManifest {
        format_version: CURRENT_FORMAT_VERSION,
        shelves: manifest.shelves.clone(),
    };
    sidecar::write_json_atomic(&path, &stored).map_err(map_write_error)
}

pub fn manifest_entry(
    paths: &WorkspacePaths,
    id: &str,
) -> Result<Option<ShelfManifestEntry>, ShelfManifestError> {
    Ok(read_manifest(paths)?.shelves.get(id).cloned())
}

pub fn upsert_manifest_entry(
    paths: &WorkspacePaths,
    entry: ShelfManifestEntry,
) -> Result<(), ShelfManifestError> {
    let mut manifest = read_manifest(paths)?;
    manifest.shelves.insert(entry.id.clone(), entry);
    write_manifest(paths, &manifest)
}

pub fn remove_manifest_entry(paths: &WorkspacePaths, id: &str) -> Result<(), ShelfManifestError> {
    let mut manifest = read_manifest(paths)?;
    if manifest.shelves.remove(id).is_some() {
        write_manifest(paths, &manifest)?;
    }
    Ok(())
}

fn map_write_error(error: SidecarError) -> ShelfManifestError {
    match error {
        SidecarError::Write { path, source } => ShelfManifestError::Write { path, source },
        SidecarError::Rename {
            path,
            temp_path,
            source,
        } => ShelfManifestError::Rename {
            path,
            temp_path,
            source,
        },
        SidecarError::Read { path, source } => ShelfManifestError::Read { path, source },
        SidecarError::Parse { path, source } => ShelfManifestError::Parse { path, source },
        SidecarError::InvalidOwnership { path, detail } => {
            ShelfManifestError::InvalidOwnership { path, detail }
        }
        SidecarError::UnsupportedVersion {
            path,
            expected: _,
            found,
        } => ShelfManifestError::UnsupportedFormatVersion { path, found },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use serde_json::Value;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn paths(name: &str) -> WorkspacePaths {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        WorkspacePaths::new(
            std::env::temp_dir().join(format!("soda-rs-shelf-manifest-{name}-{id}")),
        )
    }

    fn entry(id: &str, source_cl: &str, name: &str) -> ShelfManifestEntry {
        ShelfManifestEntry {
            id: id.to_owned(),
            source_cl: source_cl.to_owned(),
            name: name.to_owned(),
            timestamp: "2026-01-02T03:04:05.000Z".to_owned(),
            extra: BTreeMap::new(),
        }
    }

    fn remove_root(paths: &WorkspacePaths) {
        fs::remove_dir_all(paths.root())
            .or_else(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(error)
                }
            })
            .required("cleanup");
    }

    #[test]
    fn missing_manifest_defaults_to_current_empty_manifest() {
        let paths = paths("defaults");

        let manifest = read_manifest(&paths).required("missing manifest should default");

        assert_eq!(manifest, ShelfManifest::default());
        remove_root(&paths);
    }

    #[test]
    fn round_trip_uses_atomic_json_persistence() {
        let paths = paths("round-trip");
        let first = entry("shelf-1", "123", "feature work");
        let manifest = ShelfManifest {
            format_version: CURRENT_FORMAT_VERSION,
            shelves: BTreeMap::from([(first.id.clone(), first.clone())]),
        };

        write_manifest(&paths, &manifest).required("manifest should write");
        let contents =
            fs::read_to_string(paths.shelf_manifest_path()).required("manifest should persist");
        let restored = read_manifest(&paths).required("manifest should read");

        assert_eq!(restored, manifest);
        assert!(contents.ends_with('\n'));
        remove_root(&paths);
    }

    #[test]
    fn future_format_versions_are_rejected() {
        let paths = paths("future-version");
        fs::create_dir_all(paths.shelves_root()).required("shelves root should be created");
        fs::write(
            paths.shelf_manifest_path(),
            br#"{"formatVersion":2,"shelves":{}}"#,
        )
        .required("future manifest should be written");

        let error = read_manifest(&paths).required_err("future version must be rejected");

        assert!(matches!(
            error,
            ShelfManifestError::UnsupportedFormatVersion { found: 2, .. }
        ));
        remove_root(&paths);
    }

    #[test]
    fn crud_preserves_unrelated_entries() {
        let paths = paths("crud");
        let first = entry("shelf-1", "123", "first");
        let second = entry("shelf-2", "456", "second");

        upsert_manifest_entry(&paths, first.clone()).required("first entry should be inserted");
        upsert_manifest_entry(&paths, second.clone()).required("second entry should be inserted");
        let replacement = entry("shelf-1", "789", "updated");
        upsert_manifest_entry(&paths, replacement.clone()).required("entry should be updated");
        assert_eq!(
            manifest_entry(&paths, "shelf-1").required("entry lookup should succeed"),
            Some(replacement.clone())
        );
        remove_manifest_entry(&paths, "shelf-2").required("entry should be removed");

        let manifest = read_manifest(&paths).required("manifest should remain readable");
        assert_eq!(
            manifest.shelves,
            BTreeMap::from([(replacement.id.clone(), replacement)])
        );
        assert_eq!(
            manifest_entry(&paths, "shelf-2").required("removed lookup should succeed"),
            None
        );
        remove_root(&paths);
    }

    #[test]
    fn serialized_fields_match_shelf_manifest_contract() {
        let paths = paths("field-names");
        let shelf = entry("shelf-1", "123", "feature work");
        let manifest = ShelfManifest {
            format_version: CURRENT_FORMAT_VERSION,
            shelves: BTreeMap::from([(shelf.id.clone(), shelf)]),
        };

        write_manifest(&paths, &manifest).required("manifest should write");
        let json: Value = serde_json::from_str(
            &fs::read_to_string(paths.shelf_manifest_path()).required("manifest should persist"),
        )
        .required("manifest should be valid JSON");

        assert_eq!(json.get("formatVersion"), Some(&Value::from(1)));
        assert_eq!(
            json["shelves"]["shelf-1"].get("sourceCl"),
            Some(&Value::from("123"))
        );
        remove_root(&paths);
    }

    #[test]
    fn write_failures_report_the_manifest_path() {
        let paths = paths("write-failure");
        fs::create_dir_all(paths.root()).required("test root should be created");
        fs::write(paths.shelves_root(), b"not a directory")
            .required("shelves blocker should be written");

        let error = write_manifest(&paths, &ShelfManifest::default())
            .required_err("a file cannot be used as shelves root");

        assert!(matches!(error, ShelfManifestError::Write { .. }));
        assert!(error
            .to_string()
            .contains(&paths.shelf_manifest_path().display().to_string()));
        remove_root(&paths);
    }

    #[test]
    fn older_format_versions_are_rejected_until_doctor_migrates() {
        let paths = paths("legacy-v0");
        let manifest_path = paths.shelf_manifest_path();
        fs::create_dir_all(manifest_path.parent().required("parent")).required("create dir");
        fs::write(&manifest_path, r#"{"formatVersion":0,"shelves":{}}"#)
            .required("write legacy v0 manifest");

        let error = read_manifest(&paths).required_err("normal read must reject v0 manifest");
        assert!(matches!(
            error,
            ShelfManifestError::UnsupportedFormatVersion { found: 0, .. }
        ));
        assert!(error.to_string().contains("sd doctor fix"));
        assert!(inspect_legacy_shelf_manifest(&paths).required("detect v0 manifest"));
        assert!(migrate_legacy_shelf_manifest_for_doctor(&paths)
            .required("doctor migrates v0 manifest"));

        let migrated = read_manifest(&paths).required("read migrated v1 manifest");
        assert_eq!(migrated.format_version, CURRENT_FORMAT_VERSION);
        remove_root(&paths);
    }
}

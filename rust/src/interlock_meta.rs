use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::sidecar::{self, SidecarError};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InterlockMetadata {
    #[serde(rename = "priorHooksPath")]
    pub prior_hooks_path: Option<PathBuf>,
    #[serde(rename = "resolvedManagedPath")]
    pub resolved_managed_path: PathBuf,
    #[serde(rename = "repositoryRoot")]
    pub repository_root: PathBuf,
    pub scope: String,
    pub generation: u64,
    #[serde(rename = "capturedAt")]
    pub captured_at: String,
    #[serde(rename = "currentConfiguredPath")]
    pub current_configured_path: Option<PathBuf>,
    #[serde(rename = "restorationToken")]
    pub restoration_token: String,
}

pub type InterlockMeta = InterlockMetadata;

pub fn read_interlock_meta(path: &Path) -> Result<InterlockMetadata, SidecarError> {
    let text = fs::read_to_string(path).map_err(|source| SidecarError::Read {
        path: path.to_path_buf(),
        source,
    })?;

    serde_json::from_str(&text).map_err(|source| SidecarError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

pub fn write_interlock_meta(
    path: &Path,
    metadata: &InterlockMetadata,
) -> Result<(), SidecarError> {
    sidecar::write_json_atomic(path, metadata)
}

pub fn read_interlock_metadata(path: &Path) -> Result<InterlockMetadata, SidecarError> {
    read_interlock_meta(path)
}

pub fn write_interlock_metadata(
    path: &Path,
    metadata: &InterlockMetadata,
) -> Result<(), SidecarError> {
    write_interlock_meta(path, metadata)
}

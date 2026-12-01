use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::sidecar::{self, SidecarError};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InterlockMetadata {
    pub version: u8,
    #[serde(rename = "priorHooksPath")]
    pub prior_hooks_path: String,
    #[serde(rename = "resolvedHooksPath")]
    pub resolved_managed_path: PathBuf,
    #[serde(rename = "repositoryRoot")]
    pub repository_root: PathBuf,
    pub scope: String,
    pub generation: u64,
    #[serde(rename = "capturedAt")]
    pub captured_at: String,
    #[serde(rename = "currentConfig")]
    pub current_config: String,
    #[serde(rename = "restorationToken")]
    pub restoration_token: String,
}

pub type InterlockMeta = InterlockMetadata;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct LegacyInterlockMetadata {
    pub version: u8,
    #[serde(rename = "priorHooksPath")]
    pub prior_hooks_path: String,
    #[serde(rename = "resolvedHooksPath")]
    pub resolved_prior_path: String,
    pub scope: String,
    pub generation: u64,
    #[serde(rename = "capturedAt")]
    pub captured_at: String,
    #[serde(rename = "currentConfig")]
    pub current_config: String,
    #[serde(rename = "restorationToken")]
    pub restoration_token: String,
}

#[derive(Clone, Debug)]
pub(crate) enum InterlockProvenance {
    Native(InterlockMetadata),
    Legacy(LegacyInterlockMetadata),
}

impl InterlockProvenance {
    pub(crate) fn prior_hooks_path(&self) -> &str {
        match self {
            Self::Native(metadata) => &metadata.prior_hooks_path,
            Self::Legacy(metadata) => &metadata.prior_hooks_path,
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        match self {
            Self::Native(metadata) => metadata.generation,
            Self::Legacy(metadata) => metadata.generation,
        }
    }
}

pub(crate) fn read_interlock_provenance(path: &Path) -> Result<InterlockMetadata, SidecarError> {
    let text = fs::read_to_string(path).map_err(|source| SidecarError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    parse_interlock_provenance(path, &text)
}

pub(crate) fn parse_interlock_provenance(
    path: &Path,
    text: &str,
) -> Result<InterlockMetadata, SidecarError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|source| SidecarError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    if value.get("repositoryRoot").is_none()
        && serde_json::from_value::<LegacyInterlockMetadata>(value.clone()).is_ok()
    {
        return Err(SidecarError::Parse {
            path: path.to_path_buf(),
            source: serde::de::Error::custom(
                "legacy Git interlock provenance format is unsupported; run `sd doctor fix` to migrate",
            ),
        });
    }
    serde_json::from_value(value).map_err(|source| SidecarError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

pub(crate) fn read_interlock_provenance_for_doctor(
    path: &Path,
) -> Result<InterlockProvenance, SidecarError> {
    let text = fs::read_to_string(path).map_err(|source| SidecarError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    parse_interlock_provenance_for_doctor(path, &text)
}

pub(crate) fn parse_interlock_provenance_for_doctor(
    path: &Path,
    text: &str,
) -> Result<InterlockProvenance, SidecarError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|source| SidecarError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    // Presence selects the native wire format. An invalid native record must not
    // be reinterpreted as legacy provenance with different token semantics.
    let metadata = if value.get("repositoryRoot").is_some() {
        serde_json::from_value(value).map(InterlockProvenance::Native)
    } else {
        serde_json::from_value(value).map(InterlockProvenance::Legacy)
    };
    metadata.map_err(|source| SidecarError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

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

pub fn write_interlock_meta(path: &Path, metadata: &InterlockMetadata) -> Result<(), SidecarError> {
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

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::review_sessions::{acquire_review_writer_guard, ReviewSessionError};
use crate::sidecar::{write_json_atomic, SidecarError};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewNavigationAckStatus {
    Applied,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewNavigationTarget {
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewNavigationFileAcknowledgement {
    pub command_id: String,
    pub status: ReviewNavigationAckStatus,
    pub timestamp: String,
    pub target: ReviewNavigationTarget,
    pub error: Option<String>,
}

#[derive(Debug)]
pub enum ReviewNavigationFileError {
    Session(ReviewSessionError),
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    AtomicWrite {
        path: PathBuf,
        source: SidecarError,
    },
    InvalidData {
        path: PathBuf,
        reason: String,
    },
}

impl fmt::Display for ReviewNavigationFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session(source) => source.fmt(formatter),
            Self::Io {
                operation,
                path,
                source,
            } => write!(formatter, "{operation} at {}: {source}", path.display()),
            Self::Json { path, source } => {
                write!(
                    formatter,
                    "parse navigation file at {}: {source}",
                    path.display()
                )
            }
            Self::AtomicWrite { path, source } => {
                write!(
                    formatter,
                    "write navigation file at {}: {source}",
                    path.display()
                )
            }
            Self::InvalidData { path, reason } => {
                write!(
                    formatter,
                    "invalid navigation data at {}: {reason}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for ReviewNavigationFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Session(source) => Some(source),
            Self::Io { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            Self::AtomicWrite { source, .. } => Some(source),
            Self::InvalidData { .. } => None,
        }
    }
}

impl From<ReviewSessionError> for ReviewNavigationFileError {
    fn from(source: ReviewSessionError) -> Self {
        Self::Session(source)
    }
}

pub fn acknowledge_review_navigation(
    session_dir: impl AsRef<Path>,
    command_id: &str,
    status: ReviewNavigationAckStatus,
    timestamp: impl Into<String>,
    error: Option<String>,
) -> Result<Option<ReviewNavigationFileAcknowledgement>, ReviewNavigationFileError> {
    let session_dir = session_dir.as_ref();
    let session_id = session_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| ReviewNavigationFileError::InvalidData {
            path: session_dir.to_path_buf(),
            reason: "review navigation session directory must have a valid name".to_owned(),
        })?;
    let _writer = acquire_review_writer_guard(session_dir, session_id)
        .map_err(ReviewNavigationFileError::Session)?;
    acknowledge_review_navigation_locked(session_dir, command_id, status, timestamp, error)
}

pub fn acknowledge_review_navigation_locked(
    session_dir: impl AsRef<Path>,
    command_id: &str,
    status: ReviewNavigationAckStatus,
    timestamp: impl Into<String>,
    error: Option<String>,
) -> Result<Option<ReviewNavigationFileAcknowledgement>, ReviewNavigationFileError> {
    let session_dir = session_dir.as_ref();
    let command_path = session_dir.join("runtime").join("command.json");
    let journal_path = session_dir.join("journal.ndjson");
    if !command_path.exists() {
        return Ok(None);
    }
    let mut command = read_json(&command_path)?;
    let object = command
        .as_object_mut()
        .ok_or_else(|| ReviewNavigationFileError::InvalidData {
            path: command_path.clone(),
            reason: "command must be an object".to_owned(),
        })?;
    if object.get("schemaVersion").and_then(Value::as_u64) != Some(1) {
        return Err(ReviewNavigationFileError::InvalidData {
            path: command_path.clone(),
            reason: "navigation command schemaVersion must be 1".to_owned(),
        });
    }
    if object.get("type").and_then(Value::as_str) != Some("navigate") {
        return Err(ReviewNavigationFileError::InvalidData {
            path: command_path.clone(),
            reason: "navigation command type must be navigate".to_owned(),
        });
    }
    let current_id = object
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| ReviewNavigationFileError::InvalidData {
            path: command_path.clone(),
            reason: "command id is required".to_owned(),
        })?
        .to_owned();
    if current_id != command_id {
        return Ok(None);
    }
    let current_status_rank = match object.get("status").and_then(Value::as_str) {
        Some("applied") => 2,
        Some("failed") => 1,
        Some("accepted") | Some("pending") | None => 0,
        Some(_) => 0,
    };
    let next_status_rank = match status {
        ReviewNavigationAckStatus::Applied => 2,
        ReviewNavigationAckStatus::Failed => 1,
    };
    if current_status_rank > 0 && next_status_rank <= current_status_rank {
        return Ok(None);
    }
    let target_value =
        object
            .get("target")
            .cloned()
            .ok_or_else(|| ReviewNavigationFileError::InvalidData {
                path: command_path.clone(),
                reason: "command target is required".to_owned(),
            })?;
    let target =
        serde_json::from_value::<ReviewNavigationTarget>(target_value).map_err(|source| {
            ReviewNavigationFileError::Json {
                path: command_path.clone(),
                source,
            }
        })?;
    let timestamp = timestamp.into();
    let serialized_status =
        serde_json::to_value(status).map_err(|source| ReviewNavigationFileError::Json {
            path: command_path.clone(),
            source,
        })?;
    object.insert("status".to_owned(), serialized_status);
    object.insert("ts".to_owned(), Value::String(timestamp.clone()));
    match &error {
        Some(message) => {
            object.insert("error".to_owned(), Value::String(message.clone()));
        }
        None => {
            object.remove("error");
        }
    }
    write_json_atomic(&command_path, &command).map_err(|source| {
        ReviewNavigationFileError::AtomicWrite {
            path: command_path.clone(),
            source,
        }
    })?;

    let mut journal_event = serde_json::json!({
        "schemaVersion": 1,
        "type": match status {
            ReviewNavigationAckStatus::Applied => "nav.applied",
            ReviewNavigationAckStatus::Failed => "nav.failed",
        },
        "ts": timestamp,
        "commandId": current_id,
        "target": target,
    });
    if let Some(message) = &error {
        journal_event["error"] = Value::String(message.clone());
    }
    append_json_line(&journal_path, &journal_event)?;

    Ok(Some(ReviewNavigationFileAcknowledgement {
        command_id: current_id,
        status,
        timestamp,
        target,
        error,
    }))
}

fn read_json(path: &Path) -> Result<Value, ReviewNavigationFileError> {
    let contents = fs::read_to_string(path).map_err(|source| ReviewNavigationFileError::Io {
        operation: "read review navigation command",
        path: path.to_path_buf(),
        source,
    })?;
    serde_json::from_str(&contents).map_err(|source| ReviewNavigationFileError::Json {
        path: path.to_path_buf(),
        source,
    })
}

fn append_json_line(path: &Path, value: &Value) -> Result<(), ReviewNavigationFileError> {
    let contents = serde_json::to_vec(value).map_err(|source| ReviewNavigationFileError::Json {
        path: path.to_path_buf(),
        source,
    })?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|source| ReviewNavigationFileError::Io {
            operation: "open review navigation journal",
            path: path.to_path_buf(),
            source,
        })?;
    file.write_all(&contents)
        .and_then(|_| file.write_all(b"\n"))
        .map_err(|source| ReviewNavigationFileError::Io {
            operation: "append review navigation journal",
            path: path.to_path_buf(),
            source,
        })
}

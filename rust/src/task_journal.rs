pub mod events;
pub mod threads;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::review_sessions::{is_ecmascript_whitespace, review_session_dir, ReviewSessionError};

pub fn task_journal_path(workspace_dir: impl AsRef<Path>, session_id: &str) -> PathBuf {
    review_session_dir(workspace_dir, session_id).join("journal.ndjson")
}

pub fn review_thread_revision(
    workspace_dir: impl AsRef<Path>,
    session_id: &str,
) -> Result<u64, ReviewSessionError> {
    let path = task_journal_path(workspace_dir, session_id);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(source) => {
            return Err(ReviewSessionError::Io {
                operation: "read review task journal revision",
                path,
                source,
            })
        }
    };
    let contents = String::from_utf8_lossy(&bytes);
    Ok(contents
        .lines()
        .filter(|line| {
            line.chars()
                .any(|character| !is_ecmascript_whitespace(character))
        })
        .count() as u64)
}

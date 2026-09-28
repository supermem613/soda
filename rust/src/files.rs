use std::fmt;
use std::path::Path;

use git2::ObjectType;
use serde_json::{json, Value};

use crate::git_engine::GitRepository;

#[derive(Debug)]
pub enum FilesError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for FilesError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for FilesError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, FilesError> {
    if !args.is_empty() {
        return Err(FilesError::Invalid("usage: files".to_owned()));
    }

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| FilesError::Failed(error.to_string()))?;
    let head = repository
        .head_commit()
        .map_err(|error| FilesError::Failed(error.to_string()))?;
    let records = repository
        .list_tree(head)
        .map_err(|error| FilesError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| entry.kind == Some(ObjectType::Blob))
        .map(|entry| json!({ "path": entry.path }))
        .collect();

    Ok(Value::Array(records))
}

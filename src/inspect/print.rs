use std::fmt;
use std::path::Path;

use serde_json::{json, Value};

use crate::files::{
    expand_tracked_blobs_at, repo_relative_literal, resolve_revision, split_path_revision,
};
use crate::git_engine::GitRepository;

#[derive(Debug)]
pub enum PrintError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for PrintError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for PrintError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, PrintError> {
    let arguments: Vec<_> = args
        .iter()
        .filter(|argument| argument.as_str() != "-q")
        .collect();
    if arguments.is_empty() {
        return Err(PrintError::Invalid(
            "usage: print [-q] <path>...".to_owned(),
        ));
    }
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| PrintError::Failed(error.to_string()))?;
    let mut records = Vec::new();
    for argument in arguments {
        let (raw_path, revision) = split_path_revision(argument);
        let commit = resolve_revision(&repository, revision)
            .map_err(|error| PrintError::Invalid(error.to_string()))?;
        let blobs = expand_tracked_blobs_at(raw_path, commit, &repository, requested_root)
            .map_err(|error| PrintError::Invalid(error.to_string()))?;
        if blobs.is_empty() {
            let path = repo_relative_literal(raw_path, &repository, requested_root)
                .map_err(|error| PrintError::Invalid(error.to_string()))?;
            let Some(blob) = repository
                .lookup_blob_at(commit, Path::new(&path))
                .map_err(|error| PrintError::Failed(error.to_string()))?
            else {
                let at = revision
                    .map(|revision| format!("@{revision}"))
                    .unwrap_or_default();
                records.push(json!({
                    "error": format!("//depot/{path}{at} - no such file in depot")
                }));
                continue;
            };
            let content = repository
                .read_blob(blob)
                .map_err(|error| PrintError::Failed(error.to_string()))?;
            let content = String::from_utf8(content)
                .map_err(|_| PrintError::Invalid(format!("file is not valid UTF-8: {path}")))?;
            records.push(json!({ "path": path, "content": content }));
            continue;
        }
        for (path, blob) in blobs {
            let content = repository
                .read_blob(blob)
                .map_err(|error| PrintError::Failed(error.to_string()))?;
            let content = String::from_utf8(content)
                .map_err(|_| PrintError::Invalid(format!("file is not valid UTF-8: {path}")))?;
            records.push(json!({ "path": path, "content": content }));
        }
    }
    Ok(Value::Array(records))
}

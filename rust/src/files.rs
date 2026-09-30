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
    if args.is_empty() {
        return Err(FilesError::Invalid("usage: files <pattern>...".to_owned()));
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
        .filter(|entry| args.iter().any(|pattern| glob_match(pattern, &entry.path)))
        .map(|entry| json!({ "path": entry.path }))
        .collect();

    Ok(Value::Array(records))
}

fn glob_match(pattern: &str, value: &str) -> bool {
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let mut table = vec![vec![false; value.len() + 1]; pattern.len() + 1];
    table[0][0] = true;
    for index in 1..=pattern.len() {
        if pattern[index - 1] == b'*' {
            table[index][0] = table[index - 1][0];
        }
    }
    for row in 1..=pattern.len() {
        for column in 1..=value.len() {
            table[row][column] = match pattern[row - 1] {
                b'*' => table[row - 1][column] || table[row][column - 1],
                b'?' => table[row - 1][column - 1],
                character => table[row - 1][column - 1] && character == value[column - 1],
            };
        }
    }
    table[pattern.len()][value.len()]
}

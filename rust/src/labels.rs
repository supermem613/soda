use std::fmt;
use std::path::Path;

use serde_json::{json, Value};

use crate::git_engine::GitRepository;

#[derive(Debug)]
pub enum LabelsError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for LabelsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for LabelsError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, LabelsError> {
    if !args.is_empty() {
        return Err(LabelsError::Invalid("usage: labels".to_owned()));
    }

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| LabelsError::Failed(error.to_string()))?;
    let records = repository
        .list_tags(None)
        .map_err(|error| LabelsError::Failed(error.to_string()))?
        .into_iter()
        .map(|name| json!({ "label": name }))
        .collect();

    Ok(Value::Array(records))
}

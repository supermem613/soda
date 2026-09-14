use std::fmt;
use std::path::{Component, Path};

use serde_json::{json, Value};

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
    let [argument] = args else {
        return Err(PrintError::Invalid("usage: print <path>".to_owned()));
    };
    let path = validate_path(argument)?;

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| PrintError::Failed(error.to_string()))?;
    let head = repository
        .head_commit()
        .map_err(|error| PrintError::Failed(error.to_string()))?;
    let Some(blob) = repository
        .lookup_blob_at(head, Path::new(&path))
        .map_err(|error| PrintError::Failed(error.to_string()))?
    else {
        return Err(PrintError::Invalid(format!(
            "file not found at HEAD: {path}"
        )));
    };
    let content = repository
        .read_blob(blob)
        .map_err(|error| PrintError::Failed(error.to_string()))?;
    let content = String::from_utf8(content)
        .map_err(|_| PrintError::Invalid(format!("file is not valid UTF-8: {path}")))?;

    Ok(json!([{ "path": path, "content": content }]))
}

fn validate_path(argument: &str) -> Result<String, PrintError> {
    if argument.trim().is_empty() {
        return Err(PrintError::Invalid(
            "file path must not be empty".to_owned(),
        ));
    }

    let normalized = argument.replace('\\', "/");
    let path = Path::new(argument);
    if path.is_absolute()
        || normalized.starts_with('/')
        || normalized
            .as_bytes()
            .get(1)
            .is_some_and(|character| *character == b':')
        || path
            .components()
            .any(|component| matches!(component, Component::Prefix(_) | Component::RootDir))
    {
        return Err(PrintError::Invalid(format!(
            "path '{argument}' must be repository-relative"
        )));
    }
    if normalized.split('/').any(|component| component == "..")
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(PrintError::Invalid(format!(
            "path '{argument}' must stay inside the repository"
        )));
    }

    Ok(normalized)
}

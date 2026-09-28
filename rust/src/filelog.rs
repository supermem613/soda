use std::fmt;
use std::path::{Component, Path};

use git2::Oid;
use serde_json::{json, Value};

use crate::git_engine::{GitRepository, GitTreeEntry};

#[derive(Debug)]
pub enum FilelogError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for FilelogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for FilelogError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, FilelogError> {
    let [argument] = args else {
        return Err(FilelogError::Invalid("usage: filelog <path>".to_owned()));
    };
    let requested_path = validate_path(argument)?;
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| FilelogError::Failed(error.to_string()))?;
    let commit_count = repository
        .count_commits(None)
        .map_err(|error| FilelogError::Failed(error.to_string()))?;
    let commits = repository
        .list_commits(None, commit_count)
        .map_err(|error| FilelogError::Failed(error.to_string()))?;

    let mut revisions = Vec::new();
    for commit in commits {
        let current_tree = repository
            .list_tree(commit.oid)
            .map_err(|error| FilelogError::Failed(error.to_string()))?;
        let current_blob = blob_for_path(&current_tree, &requested_path);
        let parent_blob = match commit.parent_oids.first() {
            Some(parent) => {
                let parent_tree = repository
                    .list_tree(*parent)
                    .map_err(|error| FilelogError::Failed(error.to_string()))?;
                blob_for_path(&parent_tree, &requested_path)
            }
            None => None,
        };
        if current_blob == parent_blob {
            continue;
        }

        let date = commit
            .author
            .timestamp_seconds
            .checked_mul(1_000)
            .and_then(chrono_like_iso)
            .unwrap_or_default();
        revisions.push(json!({
            "cl": commit.oid.to_string(),
            "date": date,
            "description": commit.summary,
        }));
    }

    Ok(json!({
        "files": [{
            "path": requested_path,
            "revisions": revisions,
        }],
    }))
}

fn blob_for_path(entries: &[GitTreeEntry], requested_path: &str) -> Option<Oid> {
    entries
        .iter()
        .find(|entry| entry.path == requested_path)
        .and_then(|entry| (entry.kind == Some(git2::ObjectType::Blob)).then_some(entry.oid))
}

fn validate_path(argument: &str) -> Result<String, FilelogError> {
    if argument.trim().is_empty() {
        return Err(FilelogError::Invalid(
            "file path must not be empty".to_owned(),
        ));
    }
    if argument.starts_with('-') {
        return Err(FilelogError::Invalid(format!(
            "path '{argument}' must be a literal repository-relative path"
        )));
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
        return Err(FilelogError::Invalid(format!(
            "path '{argument}' must be repository-relative"
        )));
    }
    if normalized.split('/').any(|component| component == "..")
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(FilelogError::Invalid(format!(
            "path '{argument}' must stay inside the repository"
        )));
    }

    Ok(normalized)
}

fn chrono_like_iso(millis: i64) -> Option<String> {
    let seconds = millis.div_euclid(1_000);
    let milliseconds = millis.rem_euclid(1_000);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days)?;
    let hour = day_seconds / 3_600;
    let minute = day_seconds % 3_600 / 60;
    let second = day_seconds % 60;
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milliseconds:03}Z"
    ))
}

fn civil_from_days(days: i64) -> Option<(i64, i64, i64)> {
    let days = days.checked_add(719_468)?;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    let year = year + if month <= 2 { 1 } else { 0 };
    Some((year, month, day))
}

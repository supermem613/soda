use std::fmt;
use std::path::{Component, Path};

use serde_json::{json, Value};

use crate::git_engine::GitRepository;

#[derive(Debug)]
pub enum AnnotateError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for AnnotateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for AnnotateError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, AnnotateError> {
    let [argument] = args else {
        return Err(AnnotateError::Invalid("usage: annotate <path>".to_owned()));
    };
    let path = validate_path(argument)?;
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| AnnotateError::Failed(error.to_string()))?;
    let entries = repository
        .blame(Path::new(&path), None)
        .map_err(|error| AnnotateError::Failed(error.to_string()))?;

    Ok(Value::Array(
        entries
            .into_iter()
            .map(|entry| {
                let date = entry
                    .author
                    .timestamp_seconds
                    .checked_mul(1000)
                    .and_then(chrono_like_iso);
                json!({
                    "line": entry.line,
                    "sha": entry.commit.to_string(),
                    "author": entry.author.name,
                    "email": entry.author.email,
                    "date": date.unwrap_or_default(),
                    "summary": entry.summary,
                })
            })
            .collect(),
    ))
}

fn validate_path(argument: &str) -> Result<String, AnnotateError> {
    if argument.trim().is_empty() {
        return Err(AnnotateError::Invalid(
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
        return Err(AnnotateError::Invalid(format!(
            "path '{argument}' must be repository-relative"
        )));
    }
    if normalized.split('/').any(|component| component == "..")
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(AnnotateError::Invalid(format!(
            "path '{argument}' must stay inside the repository"
        )));
    }

    Ok(normalized)
}

pub(crate) fn chrono_like_iso(millis: i64) -> Option<String> {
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

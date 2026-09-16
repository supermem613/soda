use std::fmt;
use std::path::Path;

use serde_json::{json, Value};

use crate::git_engine::GitRepository;

#[derive(Debug)]
pub enum HistoryError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for HistoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for HistoryError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, HistoryError> {
    let limit = parse_args(args)?;

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| HistoryError::Failed(error.to_string()))?;
    let commit_count = repository
        .count_commits(None)
        .map_err(|error| HistoryError::Failed(error.to_string()))?;
    let limit = limit.unwrap_or(commit_count).min(commit_count);
    let commits = repository
        .list_commits(None, limit)
        .map_err(|error| HistoryError::Failed(error.to_string()))?;

    let submitted = commits
        .into_iter()
        .map(|commit| {
            let date = commit
                .author
                .timestamp_seconds
                .checked_mul(1_000)
                .and_then(chrono_like_iso)
                .unwrap_or_default();
            json!({
                "cl": commit.oid.to_string(),
                "date": date,
                "user": commit.author.name,
                "description": commit.summary,
            })
        })
        .collect::<Vec<_>>();

    Ok(json!({
        "streams": [],
        "submitted": submitted,
    }))
}

fn parse_args(args: &[String]) -> Result<Option<usize>, HistoryError> {
    match args {
        [] => Ok(None),
        [flag, value] if flag == "-m" => value.parse::<usize>().map(Some).map_err(|_| {
            HistoryError::Invalid(format!(
                "history count '{value}' must be a non-negative integer"
            ))
        }),
        _ => Err(HistoryError::Invalid(
            "usage: history [-m <count>]".to_owned(),
        )),
    }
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

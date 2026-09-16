use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use git2::Oid;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::git_engine::{GitRepository, GitRepositoryError};

const DEFAULT_STREAM: &str = "default";

#[derive(Debug, Default, Deserialize)]
struct StreamsState {
    #[serde(default)]
    streams: BTreeMap<String, StreamState>,
    #[serde(default)]
    current: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
struct StreamState {
    tip: Option<String>,
    #[serde(rename = "baseSha")]
    base_sha: Option<String>,
}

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

    let default_tip = repository
        .head_commit()
        .map_err(|error| HistoryError::Failed(error.to_string()))?;
    let streams = stream_history(&repository, &read_streams_state(&repository)?, default_tip)?;

    Ok(json!({
        "streams": streams,
        "submitted": submitted,
    }))
}

fn read_streams_state(repository: &GitRepository) -> Result<StreamsState, HistoryError> {
    let path = streams_path(repository)?;
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StreamsState {
                streams: BTreeMap::from([(DEFAULT_STREAM.to_owned(), StreamState::default())]),
                current: BTreeMap::new(),
            });
        }
        Err(error) => {
            return Err(HistoryError::Failed(format!(
                "could not read stream state {}: {error}",
                path.display()
            )));
        }
    };

    serde_json::from_str(&contents).map_err(|error| {
        HistoryError::Failed(format!(
            "could not parse stream state {}: {error}",
            path.display()
        ))
    })
}

fn streams_path(repository: &GitRepository) -> Result<PathBuf, HistoryError> {
    let root = repository.info().common_git_dir.parent().ok_or_else(|| {
        HistoryError::Failed("repository common Git directory has no parent".to_owned())
    })?;
    Ok(root.join(".sd").join("streams.json"))
}

fn stream_history(
    repository: &GitRepository,
    state: &StreamsState,
    default_tip: Oid,
) -> Result<Vec<Value>, HistoryError> {
    let worktree = current_worktree_name(repository);
    let current = state
        .current
        .get(&worktree)
        .map(String::as_str)
        .unwrap_or(DEFAULT_STREAM);
    let mut names = state.streams.keys().cloned().collect::<Vec<_>>();
    if !names.iter().any(|name| name == DEFAULT_STREAM) {
        names.push(DEFAULT_STREAM.to_owned());
    }
    names.sort_by(|left, right| {
        if left == current {
            std::cmp::Ordering::Less
        } else if right == current {
            std::cmp::Ordering::Greater
        } else {
            left.cmp(right)
        }
    });

    names
        .into_iter()
        .map(|name| {
            let tip = if name == DEFAULT_STREAM {
                Some(default_tip)
            } else {
                stream_tip(repository, state, &name)?
            };
            let base = if name == DEFAULT_STREAM {
                None
            } else {
                let stream = state.streams.get(&name);
                match stream.and_then(|stream| stream.base_sha.as_deref()) {
                    Some(base) => Some(parse_oid(&name, "baseSha", base)?),
                    None => match tip {
                        Some(tip) => Some(
                            repository
                                .merge_base(default_tip, tip)
                                .map_err(|error| HistoryError::Failed(error.to_string()))?,
                        ),
                        None => None,
                    },
                }
            };
            let commits = match (base, tip) {
                (Some(base), Some(tip)) => repository
                    .list_commits_between(base, tip)
                    .map_err(|error| HistoryError::Failed(error.to_string()))?
                    .into_iter()
                    .map(|commit| json!({ "sha": commit.oid.to_string(), "subject": commit.summary }))
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            };

            Ok(json!({
                "name": name,
                "current": name == current,
                "ahead": commits.len(),
                "commits": commits,
            }))
        })
        .collect()
}

fn stream_tip(
    repository: &GitRepository,
    state: &StreamsState,
    name: &str,
) -> Result<Option<Oid>, HistoryError> {
    if let Some(tip) = state
        .streams
        .get(name)
        .and_then(|stream| stream.tip.as_deref())
    {
        return parse_oid(name, "tip", tip).map(Some);
    }

    match repository.resolve_reference(&format!("refs/sd/streams/{name}")) {
        Ok(reference) => Ok(reference.target),
        Err(GitRepositoryError::Reference(details)) if details.code == "NotFound" => Ok(None),
        Err(error) => Err(HistoryError::Failed(error.to_string())),
    }
}

fn parse_oid(name: &str, field: &str, value: &str) -> Result<Oid, HistoryError> {
    Oid::from_str(value).map_err(|error| {
        HistoryError::Failed(format!(
            "stream '{name}' has invalid {field}: {}",
            error.message()
        ))
    })
}

fn current_worktree_name(repository: &GitRepository) -> String {
    if repository.info().git_dir == repository.info().common_git_dir {
        return "main".to_owned();
    }
    repository
        .info()
        .git_dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("main")
        .to_owned()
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

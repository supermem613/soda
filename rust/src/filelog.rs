use serde_json::{json, Value};
use std::fmt;
use std::path::Path;

use crate::files::{expand_tracked_paths_at, repo_relative_literal};
use crate::git_engine::{GitFileHistoryRevision, GitRepository, GitSignature};

// The numeric line API uses JavaScript safe integers in the reference protocol.
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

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
    let mut files = Vec::new();
    let mut maximum = None;
    let mut search = None;
    let mut lines = None;
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "-m" | "-s" | "-l" => {
                let value = arguments.next().ok_or_else(|| {
                    FilelogError::Invalid(format!("{argument} requires a value."))
                })?;
                match argument.as_str() {
                    "-m" => maximum = Some(value.as_str()),
                    "-s" => search = Some(value.as_str()),
                    _ => lines = Some(value.as_str()),
                }
            }
            "--" => {
                files.extend(arguments.map(String::as_str));
                break;
            }
            value if value.starts_with('-') => {
                return Err(FilelogError::Invalid(format!(
                    "unknown filelog option: {value}"
                )));
            }
            _ => files.push(argument.as_str()),
        }
    }
    if search.is_some() && lines.is_some() {
        return Err(FilelogError::Invalid(
            "-s and -l cannot be used together.".to_owned(),
        ));
    }
    if search == Some("") {
        return Err(FilelogError::Invalid(
            "-s requires non-empty search text.".to_owned(),
        ));
    }
    let range = if let Some(lines) = lines {
        if files.len() != 1 {
            return Err(FilelogError::Invalid(
                "-l requires exactly one file.".to_owned(),
            ));
        }
        if maximum.is_some_and(|value| positive_integer(value).is_none()) {
            return Err(FilelogError::Invalid(
                "-m requires a positive integer with -l.".to_owned(),
            ));
        }
        Some(parse_line_range(lines)?)
    } else {
        None
    };
    if files.is_empty() {
        return Err(FilelogError::Invalid("usage: filelog <path>...".to_owned()));
    }
    // The public default is 25, qualified by a 38-commit reference fixture.
    let limit = match maximum {
        Some(value) if !value.is_empty() => parse_maximum(value)?,
        _ => 25,
    };
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| FilelogError::Failed(error.to_string()))?;
    let head = repository
        .head_commit()
        .map_err(|error| FilelogError::Failed(error.to_string()))?;
    if let Some((start, end)) = range {
        let path = repo_relative_literal(files[0], &repository, requested_root)
            .map_err(|error| FilelogError::Invalid(error.to_string()))?;
        let oid = repository
            .lookup_blob_at(head, &path)
            .map_err(|error| FilelogError::Failed(error.to_string()))?
            .ok_or_else(|| {
                FilelogError::Invalid(format!(
                    "-l requires one literal file tracked at HEAD: {}.",
                    files[0]
                ))
            })?;
        let bytes = repository
            .read_blob(oid)
            .map_err(|error| FilelogError::Failed(error.to_string()))?;
        let line_count = bytes.split_inclusive(|byte| *byte == b'\n').count();
        if end > line_count {
            return Err(FilelogError::Failed(format!(
                "cannot trace line history for {path}: fatal: file {path} has only {line_count} lines"
            )));
        }
        let revisions = repository
            .file_history(&path, limit, None, Some(start - 1..end))
            .map_err(|error| {
                FilelogError::Failed(format!("cannot trace line history for {path}: {error}"))
            })?
            .into_iter()
            .map(|revision| revision_value(revision, true))
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(json!({
            "file": {
                "path": path, "startCl": head.to_string(),
                "range": {"start": start, "end": end}, "revisions": revisions,
            }
        }));
    }
    let mut result = Vec::new();
    for file in files {
        let mut paths = expand_tracked_paths_at(file, head, &repository, requested_root)
            .map_err(|error| FilelogError::Invalid(error.to_string()))?;
        if paths.is_empty() {
            paths.push(
                repo_relative_literal(file, &repository, requested_root)
                    .map_err(|error| FilelogError::Invalid(error.to_string()))?,
            );
        }
        for path in paths {
            let revisions = repository
                .file_history(&path, limit, search, None)
                .map_err(|error| FilelogError::Failed(error.to_string()))?
                .into_iter()
                .map(|revision| revision_value(revision, false))
                .collect::<Result<Vec<_>, _>>()?;
            result.push(json!({"path": path, "revisions": revisions}));
        }
    }
    Ok(json!({"files": result}))
}

fn positive_integer(value: &str) -> Option<usize> {
    if !value
        .as_bytes()
        .first()
        .is_some_and(|byte| matches!(byte, b'1'..=b'9'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let value = value.parse::<u64>().ok()?;
    (value <= MAX_SAFE_INTEGER)
        .then_some(value)
        .and_then(|value| usize::try_from(value).ok())
}

fn parse_line_range(value: &str) -> Result<(usize, usize), FilelogError> {
    let parsed = value
        .split_once(',')
        .and_then(|(start, end)| Some((positive_integer(start)?, positive_integer(end)?)));
    let (start, end) = parsed.ok_or_else(|| {
        FilelogError::Invalid(
            "-l requires a one-based inclusive range in start,end form.".to_owned(),
        )
    })?;
    if start > end {
        return Err(FilelogError::Invalid(
            "-l range start must not exceed range end.".to_owned(),
        ));
    }
    Ok((start, end))
}

pub(crate) fn parse_maximum(value: &str) -> Result<usize, FilelogError> {
    let value = value.trim_start_matches(crate::review_sessions::is_ecmascript_whitespace);
    let value = value.strip_prefix('+').unwrap_or(value);
    let digits: String = value.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().map_err(|_| {
        FilelogError::Invalid("-m requires a non-negative decimal history limit.".to_owned())
    })
}

fn revision_value(
    revision: GitFileHistoryRevision,
    line_mode: bool,
) -> Result<Value, FilelogError> {
    let commit = revision.commit;
    let date = author_date(&commit.author).ok_or_else(|| {
        FilelogError::Failed(format!("cannot format author date for {}", commit.oid))
    })?;
    let mut value = json!({
        "cl": commit.oid.to_string(), "date": date, "description": commit.summary,
    });
    if line_mode {
        value["parents"] = json!(commit
            .parent_oids
            .iter()
            .map(|oid| oid.to_string())
            .collect::<Vec<_>>());
        value["diff"] = json!(revision.diff);
    }
    Ok(value)
}

pub(crate) fn author_date(author: &GitSignature) -> Option<String> {
    let seconds = author
        .timestamp_seconds
        .checked_add(i64::from(author.offset_minutes) * 60)?;
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days)?;
    let hour = day_seconds / 3_600;
    let minute = day_seconds % 3_600 / 60;
    let second = day_seconds % 60;
    let offset = i64::from(author.offset_minutes);
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.abs();
    if offset == 0 {
        return Some(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.000Z"
        ));
    }
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{:02}:{:02}",
        offset / 60,
        offset % 60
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

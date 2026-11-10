use std::fmt;
use std::path::Path;

use serde_json::{json, Value};

use crate::git_engine::{GitCommit, GitRepository, GitRepositoryError, GitSignature};

#[derive(Debug)]
pub enum DescribeError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for DescribeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for DescribeError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, DescribeError> {
    // Later terminators remain literal CL arguments, as in the reference CLI.
    let separator = args.iter().position(|arg| arg == "--");
    let mut changelists = args
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != separator)
        .map(|(_, arg)| arg)
        .peekable();
    if changelists.peek().is_none() {
        return Err(DescribeError::Invalid("usage: describe <cl>...".to_owned()));
    }

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| DescribeError::Failed(error.to_string()))?;
    let mut records = Vec::new();
    for changelist in changelists {
        let commit = if changelist == "HEAD" {
            repository
                .head_commit()
                .map_err(|error| DescribeError::Failed(error.to_string()))?
        } else {
            match repository.resolve_commitish(changelist) {
                Ok(commit) => commit,
                Err(GitRepositoryError::Reference(details))
                    if matches!(details.code.as_str(), "NotFound" | "InvalidSpec") =>
                {
                    records.push(json!({
                        "error": format!("unknown changelist {changelist}")
                    }));
                    continue;
                }
                Err(error) => return Err(DescribeError::Failed(error.to_string())),
            }
        };

        let commit_record = repository
            .list_commits(Some(commit), 1)
            .map_err(|error| DescribeError::Failed(error.to_string()))?
            .into_iter()
            .next();
        let Some(commit_record) = commit_record else {
            return Err(DescribeError::Failed(format!(
                "unknown changelist {changelist}"
            )));
        };
        let body = commit_body(&repository, &commit_record)?;

        records.push(json!({
            "cl": commit.to_string(),
            "commit": commit.to_string(),
            "body": body,
        }));
    }
    Ok(Value::Array(records))
}

fn commit_body(repository: &GitRepository, commit: &GitCommit) -> Result<String, DescribeError> {
    let date = git_show_date(&commit.author)?;
    let mut body = format!(
        "commit {}\nAuthor: {} <{}>\nDate:   {}\n\n",
        commit.oid, commit.author.name, commit.author.email, date
    );
    let message = commit.message.trim_end_matches('\n');
    if !message.is_empty() {
        for line in message.split('\n') {
            body.push_str("    ");
            body.push_str(line);
            body.push('\n');
        }
    }
    body.push('\n');

    let name_status = repository
        .commit_name_status(commit.oid)
        .map_err(|error| DescribeError::Failed(error.to_string()))?;
    let name_status = String::from_utf8(name_status).map_err(|_| {
        DescribeError::Failed("commit name-status output is not valid UTF-8".to_owned())
    })?;
    body.push_str(&name_status);
    Ok(body)
}

fn git_show_date(signature: &GitSignature) -> Result<String, DescribeError> {
    let offset_minutes = i64::from(signature.offset_minutes);
    let local_seconds = signature
        .timestamp_seconds
        .checked_add(offset_minutes * 60)
        .ok_or_else(|| DescribeError::Failed("commit timestamp is out of range".to_owned()))?;
    let days = local_seconds.div_euclid(86_400);
    let seconds_of_day = local_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_date(days);
    let weekday =
        ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][(days + 4).rem_euclid(7) as usize];
    let month_name = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(month - 1) as usize];
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    let offset_sign = if offset_minutes < 0 { '-' } else { '+' };
    let absolute_offset = offset_minutes.abs();

    Ok(format!(
        "{weekday} {month_name} {day:2} {hour:02}:{minute:02}:{second:02} {year:04} {offset_sign}{:02}{:02}",
        absolute_offset / 60,
        absolute_offset % 60
    ))
}

fn civil_date(days_since_epoch: i64) -> (i64, i64, i64) {
    let shifted_days = days_since_epoch + 719_468;
    let era = (if shifted_days >= 0 {
        shifted_days
    } else {
        shifted_days - 146_096
    }) / 146_097;
    let day_of_era = shifted_days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::git_show_date;
    use crate::git_engine::GitSignature;

    fn signature(timestamp_seconds: i64, offset_minutes: i32) -> GitSignature {
        GitSignature {
            name: "tester".to_owned(),
            email: "t@t".to_owned(),
            timestamp_seconds,
            offset_minutes,
        }
    }

    #[test]
    fn git_show_date_uses_the_signature_offset() {
        assert_eq!(
            git_show_date(&signature(1_700_000_000, 0)).expect("UTC date"),
            "Tue Nov 14 22:13:20 2023 +0000"
        );
        assert_eq!(
            git_show_date(&signature(1_700_000_000, 330)).expect("offset date"),
            "Wed Nov 15 03:43:20 2023 +0530"
        );
        assert_eq!(
            git_show_date(&signature(0, -420)).expect("negative timestamp date"),
            "Wed Dec 31 17:00:00 1969 -0700"
        );
    }
}

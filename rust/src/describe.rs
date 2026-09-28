use std::fmt;
use std::path::Path;

use git2::{ObjectType, Oid};
use serde_json::{json, Value};

use crate::git_engine::GitRepository;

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
    if args.len() != 1 {
        return Err(DescribeError::Invalid("usage: describe <cl>".to_owned()));
    }

    let changelist = &args[0];
    let repository = GitRepository::discover(requested_root)
        .map_err(|error| DescribeError::Failed(error.to_string()))?;
    let commit = if changelist == "HEAD" {
        repository
            .head_commit()
            .map_err(|error| DescribeError::Failed(error.to_string()))?
    } else if changelist.len() == 40 {
        match Oid::from_str(changelist) {
            Ok(oid) => oid,
            Err(_) => return Ok(json!([{ "error": format!("unknown changelist {changelist}") }])),
        }
    } else {
        return Ok(json!([{ "error": format!("unknown changelist {changelist}") }]));
    };

    let commit_record = repository
        .list_commits(Some(commit), 1)
        .map_err(|error| DescribeError::Failed(error.to_string()))?
        .into_iter()
        .next();
    let Some(commit_record) = commit_record else {
        return Ok(json!([{ "error": format!("unknown changelist {changelist}") }]));
    };
    let paths = repository
        .list_tree(commit)
        .map_err(|error| DescribeError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| entry.kind == Some(ObjectType::Blob))
        .map(|entry| entry.path)
        .collect::<Vec<_>>();
    let body = if paths.is_empty() {
        format!("{}\n", commit_record.summary)
    } else {
        format!("{}\n{}\n", commit_record.summary, paths.join("\n"))
    };

    Ok(json!([{
        "cl": commit.to_string(),
        "commit": commit.to_string(),
        "body": body,
    }]))
}

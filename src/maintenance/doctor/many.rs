use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::{run_one, DoctorError, DoctorResult};

/// Runs doctor in each repository below `folder`. A failure in one does not stop the others.
pub(super) fn run_many(folder: &Path, fix: bool) -> Result<DoctorResult, DoctorError> {
    let folder = std::path::absolute(folder)
        .map_err(|error| DoctorError::Failed(format!("{}: {error}", folder.display())))?;
    if !folder.is_dir() {
        return Err(DoctorError::Failed(format!(
            "{} is not a directory",
            folder.display()
        )));
    }
    let mut data = Vec::new();
    let repositories = find_repositories(&folder, &mut data);
    if repositories.is_empty() && data.is_empty() {
        return Err(DoctorError::Failed(format!(
            "found no sd repository in {}",
            folder.display()
        )));
    }
    for repository in repositories {
        crate::progress::phase("Checking repositories");
        data.push(check_repository(&repository, fix));
    }
    let failed = data.iter().any(|entry| entry["ok"] == Value::Bool(false));
    Ok(DoctorResult {
        data: Value::Array(data),
        failed,
    })
}

fn check_repository(repository: &Path, fix: bool) -> Value {
    let (ok, findings, error) = match run_one(fix, repository) {
        Ok(result) => (!result.failed, result.data, None),
        Err(DoctorError::Invalid(message) | DoctorError::Failed(message)) => {
            (false, json!([]), Some(message))
        }
    };
    let count = findings.as_array().map_or(0, Vec::len);
    let detail = match (error, ok, count) {
        (Some(message), _, _) => message,
        (None, true, 0) => "healthy".to_owned(),
        (None, true, _) if fix => format!("repaired: {count} finding(s)"),
        (None, true, _) => format!("healthy: {count} note(s)"),
        (None, false, _) if fix => format!("not fully repaired: {count} finding(s)"),
        (None, false, _) => format!("needs repair: {count} finding(s)"),
    };
    let action = match (ok, fix) {
        (true, _) => "none",
        (false, false) => "run `sd doctor fix` in this repository",
        (false, true) => "inspect the findings and repair manually",
    };
    json!({
        "recordType": "repository",
        "name": "repository",
        "ok": ok,
        "detail": detail,
        "action": action,
        "path": repository,
        "findings": findings,
    })
}

/// WHY: Hidden folders hold tool data, such as installed editor extensions that shipped with a `.sd`
/// folder, and sidequest worktrees that their own repository checks. Links could leave `folder`.
/// The search does not enter a repository that it found.
fn find_repositories(folder: &Path, unreadable: &mut Vec<Value>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(directory) = waiting.pop() {
        if directory.join(".sd/meta.json").is_file() && directory.join(".git").exists() {
            found.push(directory);
            continue;
        }
        let children = fs::read_dir(&directory).and_then(|entries| {
            let mut children = Vec::new();
            for entry in entries {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if entry.file_type()?.is_dir() && !name.starts_with('.') && name != "node_modules" {
                    children.push(entry.path());
                }
            }
            Ok(children)
        });
        match children {
            Ok(children) => waiting.extend(children),
            Err(error) => unreadable.push(json!({
                "recordType": "issue",
                "name": "folder-search",
                "ok": false,
                "detail": format!("could not read this folder: {error}"),
                "action": "check the permissions, or name a folder that you can read",
                "path": directory,
            })),
        }
    }
    found.sort();
    found
}

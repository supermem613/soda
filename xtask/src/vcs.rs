use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

use crate::Result;

const OPERATIONS: [(&str, &str, &str); 12] = [
    ("status", "sd status", "git status --short"),
    ("diff", "sd diff", "git --no-pager diff"),
    ("diffStat", "sd status", "git --no-pager diff --stat"),
    ("log", "sd history", "git --no-pager log --oneline"),
    (
        "show",
        "sd print <file>@<rev>",
        "git --no-pager show <rev>:<file>",
    ),
    ("blame", "sd annotate <file>", "git --no-pager blame <file>"),
    ("stage", "sd chunk <file>:<start>-<end>", "git add"),
    (
        "commit",
        "sd submit -d \"<description>\"",
        "git commit -F <message-file>",
    ),
    ("push", "sd push", "git push"),
    (
        "branchCreate",
        "sd stream create <name>",
        "git checkout -b <name>",
    ),
    (
        "branchSwitch",
        "sd stream switch <name>",
        "git checkout <name>",
    ),
    (
        "revert",
        "sd revert <files...>",
        "git checkout -- <files...>",
    ),
];

pub(crate) fn run(root: &Path, args: &[String]) -> Result<(Value, u8)> {
    let mut cwd = std::env::current_dir()?;
    let mut supplied = None;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let Some(value) = args.next() else {
            return Ok((
                json!({ "ok": false, "error": format!("{flag} requires a value") }),
                2,
            ));
        };
        match flag.as_str() {
            "--cwd" => cwd = PathBuf::from(value),
            "--sd" => supplied = Some(PathBuf::from(value)),
            _ => {
                return Ok((
                    json!({ "ok": false, "error": format!("unknown option: {flag}") }),
                    2,
                ))
            }
        }
    }
    let binary = match supplied {
        Some(binary) => binary,
        None => {
            let name = if cfg!(windows) { "sd.exe" } else { "sd" };
            ["release", "debug"]
                .into_iter()
                .map(|profile| root.join("rust").join("target").join(profile).join(name))
                .find(|path| path.is_file())
                .ok_or("native sd binary not found; run cargo build --release")?
        }
    };
    let output = Command::new(&binary)
        .arg("status")
        .current_dir(cwd)
        .output()?;
    let status: Value = serde_json::from_slice(&output.stdout)?;
    if !output.status.success() || status.get("ok") != Some(&Value::Bool(true)) {
        return Ok((
            json!({
                "ok": false,
                "error": status.get("error"),
                "hint": "Run this inside a git repo. sd status works in any git repo, initialized or not.",
            }),
            1,
        ));
    }
    Ok((project(&status)?, 0))
}

fn project(status: &Value) -> Result<Value> {
    let summary = status
        .pointer("/data/summary")
        .and_then(Value::as_object)
        .ok_or("sd status did not return a repository summary")?;
    let initialized = summary
        .get("initialized")
        .and_then(Value::as_bool)
        .ok_or("sd status did not report workspace initialization")?;
    let commands = OPERATIONS
        .iter()
        .map(|(name, soda, git)| {
            (
                (*name).to_owned(),
                Value::String(if initialized { soda } else { git }.to_string()),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let mut result = json!({
        "ok": true,
        "mode": if initialized { "soda" } else { "git" },
        "initialized": initialized,
        "commands": commands,
    });
    for name in [
        "repoRoot",
        "branch",
        "head",
        "upstream",
        "remoteUrl",
        "repository",
    ] {
        result[name] = summary.get(name).cloned().unwrap_or(Value::Null);
    }
    for name in [
        "ahead",
        "behind",
        "added",
        "changed",
        "deleted",
        "opened",
        "conflicts",
    ] {
        result[name] = summary.get(name).cloned().unwrap_or(json!(0));
    }
    result["clean"] = Value::Bool(summary.get("clean").and_then(Value::as_bool) == Some(true));
    Ok(result)
}

#[cfg(test)]
#[path = "vcs_process_tests.rs"]
mod process_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn projects_same_operations_for_native_and_plain_repositories() {
        for (initialized, mode, commit) in [
            (true, "soda", "sd submit -d \"<description>\""),
            (false, "git", "git commit -F <message-file>"),
        ] {
            let projected = super::project(&serde_json::json!({
                "data": { "summary": {
                    "initialized": initialized,
                    "repoRoot": "fixture",
                    "clean": true,
                    "added": 0,
                }}
            }))
            .expect("repository projection");
            assert_eq!(projected["mode"], mode);
            assert_eq!(projected["commands"]["commit"], commit);
            assert_eq!(
                projected["commands"].as_object().expect("operations").len(),
                12
            );
            assert_eq!(projected["repoRoot"], "fixture");
        }
    }
}

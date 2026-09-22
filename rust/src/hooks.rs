use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::interlock::{
    disable_developer_git_interlock, enable_developer_git_interlock,
    inspect_developer_git_interlock, inspect_git_interlock, GitInterlockError,
    GitInterlockInspection, GitInterlockStatus,
};

#[derive(Debug)]
pub enum HooksCommandError {
    Invalid(String),
    Failed(String),
}

impl From<GitInterlockError> for HooksCommandError {
    fn from(error: GitInterlockError) -> Self {
        Self::Failed(error.to_string())
    }
}

pub fn run_hooks(args: &[String], repo_root: &Path) -> Result<Value, HooksCommandError> {
    match args {
        [command] if command == "status" => {
            let inspection = inspect_git_interlock(repo_root)?;
            Ok(hooks_status_data(&inspection))
        }
        _ => Err(HooksCommandError::Invalid(
            "usage: sd hooks status".to_owned(),
        )),
    }
}

pub fn run_dev(args: &[String], repo_root: &Path) -> Result<Value, HooksCommandError> {
    let [kind, action, rest @ ..] = args else {
        return Err(HooksCommandError::Invalid(
            "usage: sd dev git-interlock <disable|enable|status>".to_owned(),
        ));
    };
    if kind != "git-interlock" {
        return Err(HooksCommandError::Invalid(
            "usage: sd dev git-interlock <disable|enable|status>".to_owned(),
        ));
    }

    match action.as_str() {
        "disable" => {
            let reason = parse_disable_reason(rest)?;
            let state = disable_developer_git_interlock(repo_root, reason)?;
            Ok(developer_status_data("disable", state))
        }
        "enable" if rest.is_empty() => {
            let state = enable_developer_git_interlock(repo_root)?;
            Ok(developer_status_data("enable", state))
        }
        "status" if rest.is_empty() => {
            let state = inspect_developer_git_interlock(repo_root)?;
            Ok(developer_status_data("status", state))
        }
        _ => Err(HooksCommandError::Invalid(
            "usage: sd dev git-interlock <disable|enable|status>".to_owned(),
        )),
    }
}

fn parse_disable_reason(args: &[String]) -> Result<&str, HooksCommandError> {
    match args {
        [] => Ok("developer bypass"),
        [flag, reason] if flag == "-d" => Ok(reason),
        _ => Err(HooksCommandError::Invalid(
            "usage: sd dev git-interlock disable [-d <reason>]".to_owned(),
        )),
    }
}

fn hooks_status_data(inspection: &GitInterlockInspection) -> Value {
    let integrated =
        inspection.healthy && inspection.is_managed && inspection.status != GitInterlockStatus::DeveloperDisabled;
    let contention = inspection.status == GitInterlockStatus::UserOwnedHooksPath;
    json!({
        "action": "status",
        "repoRoot": inspection.repo_root,
        "hooksDir": inspection.hooks_dir,
        "configuredHooksPath": inspection.configured_hooks_path.as_ref().map(normalized_path),
        "isManaged": inspection.is_managed,
        "installed": inspection.installed,
        "healthy": inspection.healthy,
        "status": inspection.status,
        "integrated": integrated,
        "protected": integrated,
        "contention": contention,
        "summary": if integrated {
            "integrated/protected"
        } else if contention {
            "hooks-path-contention"
        } else {
            "needs-attention"
        },
        "missingHooks": inspection.missing_hooks,
        "staleHooks": inspection.stale_hooks,
        "developerDisabled": inspection.developer_disabled,
        "developerDisabledReason": inspection.developer_disabled_reason,
    })
}

fn developer_status_data(
    action: &str,
    inspection: crate::interlock::GitInterlockDeveloperInspection,
) -> Value {
    json!({
        "action": action,
        "repoRoot": inspection.repo_root,
        "hooksDir": inspection.hooks_dir,
        "disabled": inspection.disabled,
        "enabled": !inspection.disabled,
        "reason": inspection.reason,
        "markerPath": inspection.marker_path,
    })
}

fn normalized_path(path: &PathBuf) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::test_support::Required;
    use git2::Repository;
    use serde_json::Value;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    pub(crate) fn hooks_status_reports_managed_state() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("system clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-hooks-status-{unique}"));
        fs::create_dir_all(&root).required("create hooks status test directory");
        Repository::init(&root).required("initialize hooks status test repository");
        let init = crate::render_at(&root, ["init"]);
        assert_eq!(init.exit_code, crate::SUCCESS_EXIT_CODE);

        let output = crate::render_at(&root, ["hooks", "status"]);
        assert_eq!(output.exit_code, crate::SUCCESS_EXIT_CODE);
        let value: Value =
            serde_json::from_str(&output.stdout).required("parse hooks status response");
        assert_eq!(value["ok"], true);
        assert_eq!(value["data"]["action"], "status");
        assert_eq!(value["data"]["isManaged"], true);
        assert_eq!(value["data"]["healthy"], true);
        assert_eq!(value["data"]["integrated"], true);
        assert_eq!(value["data"]["protected"], true);
        assert_eq!(value["data"]["summary"], "integrated/protected");
        assert_eq!(value["data"]["missingHooks"], serde_json::json!([]));
        assert_eq!(value["data"]["staleHooks"], serde_json::json!([]));

        fs::remove_dir_all(root).required("remove hooks status test directory");
    }
}

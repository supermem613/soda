use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::workspace_paths::WorkspacePaths;

use crate::interlock::{
    disable_developer_git_interlock, enable_developer_git_interlock,
    inspect_developer_git_interlock, inspect_git_interlock, rebind_git_interlock,
    GitInterlockError, GitInterlockInspection, GitInterlockStatus,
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
        [command, flag, backup] if command == "rebind" && flag == "-o" && !backup.is_empty() => {
            let rebound = rebind_git_interlock(repo_root, Path::new(backup))?;
            let mut data = serde_json::to_value(rebound)
                .map_err(|error| HooksCommandError::Failed(error.to_string()))?;
            data["action"] = json!("rebind");
            data["protected"] = json!(true);
            Ok(data)
        }
        _ => Err(HooksCommandError::Invalid(
            "usage: sd hooks status | sd hooks rebind -o <backup>".to_owned(),
        )),
    }
}

pub fn run_dev(args: &[String], repo_root: &Path) -> Result<Value, HooksCommandError> {
    let [kind, rest @ ..] = args else {
        return Err(HooksCommandError::Invalid(
            "usage: sd dev <git-interlock|perf> ...".to_owned(),
        ));
    };
    match kind.as_str() {
        "git-interlock" => run_git_interlock(rest, repo_root),
        "perf" => run_perf(rest, repo_root),
        _ => Err(HooksCommandError::Invalid(
            "usage: sd dev <git-interlock|perf> ...".to_owned(),
        )),
    }
}

fn run_git_interlock(args: &[String], repo_root: &Path) -> Result<Value, HooksCommandError> {
    let [action, rest @ ..] = args else {
        return Err(HooksCommandError::Invalid(
            "usage: sd dev git-interlock <disable|enable|status>".to_owned(),
        ));
    };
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

fn perf_marker_path(repo_root: &Path) -> PathBuf {
    WorkspacePaths::from_repo_root(repo_root)
        .root()
        .join("dev")
        .join("perf.json")
}

fn read_perf_enabled(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| value.get("enabled")?.as_bool())
        == Some(true)
}

fn run_perf(args: &[String], repo_root: &Path) -> Result<Value, HooksCommandError> {
    let [action] = args else {
        return Err(HooksCommandError::Invalid(
            "usage: sd dev perf <on|off|status>".to_owned(),
        ));
    };
    let path = perf_marker_path(repo_root);
    match action.as_str() {
        "on" => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    HooksCommandError::Failed(format!(
                        "could not create perf marker directory: {error}"
                    ))
                })?;
            }
            let body = serde_json::to_string_pretty(&json!({ "version": 1, "enabled": true }))
                .map_err(|error| HooksCommandError::Failed(error.to_string()))?;
            fs::write(&path, body).map_err(|error| {
                HooksCommandError::Failed(format!("could not write perf marker: {error}"))
            })?;
            Ok(json!({ "action": "on", "enabled": true }))
        }
        "off" => {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(HooksCommandError::Failed(format!(
                        "could not remove perf marker: {error}"
                    )));
                }
            }
            Ok(json!({ "action": "off", "enabled": false }))
        }
        "status" => Ok(json!({
            "action": "status",
            "enabled": read_perf_enabled(&path),
        })),
        _ => Err(HooksCommandError::Invalid(
            "usage: sd dev perf <on|off|status>".to_owned(),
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
    let integrated = inspection.healthy
        && inspection.is_managed
        && inspection.status != GitInterlockStatus::DeveloperDisabled;
    let contention = inspection.status == GitInterlockStatus::UserOwnedHooksPath;
    json!({
        "action": "status",
        "repoRoot": inspection.repo_root,
        "hooksDir": inspection.hooks_dir,
        "configuredHooksPath": inspection.configured_hooks_path.as_deref().map(normalized_path),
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

fn normalized_path(path: &Path) -> String {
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

    pub(crate) fn hooks_status_reports_contention_until_next_workspace_command() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("system clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-hooks-contention-{unique}"));
        fs::create_dir_all(&root).required("create hooks contention test directory");
        Repository::init(&root).required("initialize hooks contention test repository");
        let init = crate::render_at(&root, ["init"]);
        assert_eq!(init.exit_code, crate::SUCCESS_EXIT_CODE);

        Repository::open(&root)
            .required("open hooks contention repository")
            .config()
            .required("open hooks contention config")
            .set_str("core.hooksPath", "custom-hooks")
            .required("steal hooks path");

        let output = crate::render_at(&root, ["hooks", "status"]);
        assert_eq!(output.exit_code, crate::SUCCESS_EXIT_CODE);
        let value: Value =
            serde_json::from_str(&output.stdout).required("parse hooks contention response");
        assert_eq!(value["data"]["healthy"], false);
        assert_eq!(value["data"]["integrated"], false);
        assert_eq!(value["data"]["protected"], false);
        assert_eq!(value["data"]["contention"], true);
        assert_eq!(value["data"]["summary"], "hooks-path-contention");
        assert_eq!(value["data"]["status"], "user-owned-hooks-path");

        let repaired = crate::render_at(&root, ["change", "feature"]);
        assert_eq!(repaired.exit_code, crate::SUCCESS_EXIT_CODE);
        let restored = crate::render_at(&root, ["hooks", "status"]);
        assert_eq!(restored.exit_code, crate::SUCCESS_EXIT_CODE);
        let restored_value: Value =
            serde_json::from_str(&restored.stdout).required("parse restored hooks response");
        assert_eq!(restored_value["data"]["healthy"], true);
        assert_eq!(restored_value["data"]["integrated"], true);
        assert_eq!(restored_value["data"]["summary"], "integrated/protected");

        fs::remove_dir_all(root).required("remove hooks contention test directory");
    }

    pub(crate) fn dev_perf_toggle_uses_json_marker() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("system clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-dev-perf-{unique}"));
        fs::create_dir_all(&root).required("create perf toggle test directory");

        let on = crate::render_at(&root, ["dev", "perf", "on"]);
        assert_eq!(on.exit_code, crate::SUCCESS_EXIT_CODE);
        let on_value: Value = serde_json::from_str(&on.stdout).required("parse perf on");
        assert_eq!(on_value["data"]["action"], "on");
        assert_eq!(on_value["data"]["enabled"], true);

        let marker = root.join(".sd").join("dev").join("perf.json");
        let marker_value: Value =
            serde_json::from_str(&fs::read_to_string(&marker).required("read perf marker"))
                .required("parse perf marker");
        assert_eq!(marker_value["version"], 1);
        assert_eq!(marker_value["enabled"], true);

        let status = crate::render_at(&root, ["dev", "perf", "status"]);
        assert_eq!(status.exit_code, crate::SUCCESS_EXIT_CODE);
        let status_value: Value =
            serde_json::from_str(&status.stdout).required("parse perf status");
        assert_eq!(status_value["data"]["enabled"], true);

        fs::write(&marker, "{").required("corrupt perf marker");
        let corrupt = crate::render_at(&root, ["dev", "perf", "status"]);
        assert_eq!(corrupt.exit_code, crate::SUCCESS_EXIT_CODE);
        let corrupt_value: Value =
            serde_json::from_str(&corrupt.stdout).required("parse corrupt perf status");
        assert_eq!(corrupt_value["data"]["enabled"], false);

        let off = crate::render_at(&root, ["dev", "perf", "off"]);
        assert_eq!(off.exit_code, crate::SUCCESS_EXIT_CODE);
        let off_value: Value = serde_json::from_str(&off.stdout).required("parse perf off");
        assert_eq!(off_value["data"]["action"], "off");
        assert_eq!(off_value["data"]["enabled"], false);
        assert!(!marker.exists());

        fs::remove_dir_all(root).required("remove perf toggle test directory");
    }
}

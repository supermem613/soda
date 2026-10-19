//! Sidequest bootstrap and finish-check planning.
//!
//! The command limits mirror the TypeScript 0.50.4 sidequest runner:
//! 600,000 ms for setup and ordinary checks, 1,800,000 ms for `npm run ci` and
//! `npm run perf-gate`, and a 256 MiB stdout/stderr capture budget.

use crate::owned_process::{run_process, DEFAULT_TIMEOUT};

use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde::Serialize;
use serde_json::{json, value::RawValue, Map};

const LONG_NPM_TIMEOUT: Duration = Duration::from_millis(1_800_000);
const CHECK_OUTPUT_TAIL_UNITS: usize = 4_000;
const NPM_NO_TEST_STUB: &str = "echo \"Error: no test specified\" && exit 1";
const RUSH_HINT: &str =
    "Rush monorepo detected; run 'rush install' or 'rush update' manually (too heavy to auto-run).";
const RUSH_HINT_COMMAND: &str = "rush install";
const MISSING_YARN_WORKSPACE_TOOLS: &str =
    "sparse Yarn Berry workspace requires @yarnpkg/plugin-workspace-tools for yarn workspaces focus";
pub(crate) const FORCE_BYPASS_NOTE: &str = "Sidequest-Finish-Check: bypassed via -f";

#[derive(Debug)]
struct SetupPlan {
    manager: &'static str,
    install_args: Vec<String>,
    hint_only: bool,
    via_corepack: bool,
    reason: &'static str,
}

#[derive(Debug)]
struct CommandPlan {
    tool: String,
    args: Vec<String>,
    display: String,
    manager: Option<String>,
}

#[derive(Debug)]
pub(crate) struct SetupOutcome {
    status: String,
    reason: String,
    manager: Option<String>,
    command: Option<String>,
    hint: Option<String>,
    node_warning: Option<String>,
}

impl SetupOutcome {
    pub(crate) fn status(&self) -> &str {
        &self.status
    }

    pub(crate) fn reason(&self) -> &str {
        &self.reason
    }

    pub(crate) fn response_fields(&self) -> Map<String, serde_json::Value> {
        let mut fields = Map::new();
        fields.insert("bootstrapStatus".to_owned(), json!(self.status));
        fields.insert("bootstrapReason".to_owned(), json!(self.reason));
        if let Some(manager) = &self.manager {
            fields.insert("bootstrapManager".to_owned(), json!(manager));
        }
        if let Some(command) = &self.command {
            fields.insert("bootstrapCommand".to_owned(), json!(command));
        }
        if let Some(hint) = &self.hint {
            fields.insert("bootstrapHint".to_owned(), json!(hint));
        }
        if let Some(warning) = &self.node_warning {
            fields.insert("bootstrapNodeWarning".to_owned(), json!(warning));
        }
        fields
    }
}

#[derive(Debug)]
pub struct CheckFailed {
    name: String,
    path: String,
    stream: String,
    command: String,
    exit_code: i32,
    timed_out: bool,
    duration_ms: u64,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl CheckFailed {
    pub(crate) fn message(&self) -> String {
        let reason = if self.timed_out {
            "finish check timed out".to_owned()
        } else {
            format!("finish check exited with code {}", self.exit_code)
        };
        format!(
            "finish check for sidequest {} failed ({}).",
            self.name, reason
        )
    }

    pub(crate) fn hint(&self) -> String {
        format!(
            "Fix the failing check in the sidequest worktree, then run 'sd sidequest finish {}' again. The sidequest remains active.",
            self.name
        )
    }

    pub(crate) fn detail_json(&self) -> Result<String, serde_json::Error> {
        #[derive(Serialize)]
        struct SidequestDetail<'a> {
            name: &'a str,
            state: &'static str,
            path: &'a str,
            stream: &'a str,
        }

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct FinishCheckDetail {
            status: &'static str,
            cwd: String,
            command: String,
            exit_code: i32,
            timed_out: bool,
            duration_ms: u64,
            #[serde(skip_serializing_if = "Option::is_none")]
            stdout: Option<Box<RawValue>>,
            #[serde(skip_serializing_if = "Option::is_none")]
            stderr: Option<Box<RawValue>>,
        }

        #[derive(Serialize)]
        struct Detail<'a> {
            sidequest: SidequestDetail<'a>,
            #[serde(rename = "finishCheck")]
            finish_check: FinishCheckDetail,
            next: [String; 2],
        }

        let stdout = raw_tail_json(&self.stdout)?;
        let stderr = raw_tail_json(&self.stderr)?;
        let detail = Detail {
            sidequest: SidequestDetail {
                name: &self.name,
                state: "active",
                path: &self.path,
                stream: &self.stream,
            },
            finish_check: FinishCheckDetail {
                status: "failed",
                cwd: self.path.clone(),
                command: self.command.clone(),
                exit_code: self.exit_code,
                timed_out: self.timed_out,
                duration_ms: self.duration_ms,
                stdout,
                stderr,
            },
            next: [
                "fix the failing check in the sidequest worktree".to_owned(),
                format!("sd sidequest finish {}", self.name),
            ],
        };
        serde_json::to_string(&detail)
    }
}

#[derive(Debug)]
pub(crate) enum CheckOutcome {
    Skipped,
    Passed,
    Failed(CheckFailed),
}

#[derive(Debug)]
pub(crate) struct PreviewCheck {
    pub(crate) configured: bool,
    pub(crate) mode: &'static str,
    pub(crate) command: Option<String>,
}

#[derive(Deserialize)]
struct PackageJson {
    #[serde(rename = "packageManager")]
    package_manager: Option<serde_json::Value>,
    scripts: Option<serde_json::Value>,
}

pub(crate) fn run_setup(
    worktree_path: &Path,
    mode: Option<&str>,
    sparse_paths: &[String],
) -> SetupOutcome {
    if mode == Some("off") {
        return setup_outcome("skipped", "sidequest.setup is off", None, None, None, None);
    }

    let plan = match detect_setup_plan(worktree_path) {
        Ok(plan) => plan,
        Err(error) => return setup_outcome("failed", &error, None, None, None, None),
    };
    let Some(plan) = plan else {
        if mode == Some("install") {
            return setup_outcome(
                "failed",
                "sidequest.setup=install but no supported Node project was detected",
                None,
                None,
                None,
                None,
            );
        }
        return setup_outcome(
            "skipped",
            "no supported Node project detected",
            None,
            None,
            None,
            None,
        );
    };

    let warning = match node_version_warning(worktree_path) {
        Ok(warning) => warning,
        Err(error) => {
            let command = default_setup_command(&plan);
            return setup_outcome(
                "failed",
                &error,
                Some(plan.manager),
                Some(&command.display),
                None,
                None,
            );
        }
    };

    if plan.hint_only {
        return setup_outcome(
            "skipped",
            plan.reason,
            Some(plan.manager),
            None,
            Some(RUSH_HINT_COMMAND),
            warning.as_deref(),
        );
    }

    let command = match scoped_setup_command(worktree_path, &plan, sparse_paths) {
        Ok(Some(command)) => command,
        Ok(None) => default_setup_command(&plan),
        Err(error) => {
            let display = format!("yarn workspaces focus {}", sparse_paths.join(" "));
            return setup_outcome(
                "failed",
                &error,
                Some("yarn"),
                Some(display.trim()),
                None,
                warning.as_deref(),
            );
        }
    };

    let output = run_process(
        OsStr::new(&command.tool),
        &command.args,
        worktree_path,
        setup_timeout(),
        true,
    );
    if output.status == 0 {
        setup_outcome(
            "installed",
            plan.reason,
            Some(command.manager.as_deref().unwrap_or(plan.manager)),
            Some(&command.display),
            None,
            warning.as_deref(),
        )
    } else {
        let reason = if output.timed_out {
            "dependency install timed out".to_owned()
        } else {
            let stderr = utf8_output(&output.stderr);
            let trimmed = ecmascript_trim(&stderr);
            if trimmed.is_empty() {
                format!("install exited {}", output.status)
            } else {
                trimmed.to_owned()
            }
        };
        setup_outcome(
            "failed",
            &reason,
            Some(command.manager.as_deref().unwrap_or(plan.manager)),
            Some(&command.display),
            None,
            warning.as_deref(),
        )
    }
}

fn setup_outcome(
    status: &str,
    reason: &str,
    manager: Option<&str>,
    command: Option<&str>,
    hint: Option<&str>,
    node_warning: Option<&str>,
) -> SetupOutcome {
    SetupOutcome {
        status: status.to_owned(),
        reason: reason.to_owned(),
        manager: manager.map(str::to_owned),
        command: command.map(str::to_owned),
        hint: hint.map(str::to_owned),
        node_warning: node_warning.map(str::to_owned),
    }
}

fn setup_timeout() -> Duration {
    DEFAULT_TIMEOUT
}

fn default_setup_command(plan: &SetupPlan) -> CommandPlan {
    let tool = if plan.via_corepack {
        "corepack"
    } else {
        plan.manager
    };
    let mut args = Vec::new();
    if plan.via_corepack {
        args.push(plan.manager.to_owned());
    }
    args.extend(plan.install_args.iter().cloned());
    CommandPlan {
        tool: tool.to_owned(),
        display: std::iter::once(tool)
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        args,
        manager: Some(plan.manager.to_owned()),
    }
}

fn scoped_setup_command(
    worktree_path: &Path,
    plan: &SetupPlan,
    sparse_paths: &[String],
) -> Result<Option<CommandPlan>, String> {
    if sparse_paths.is_empty() || plan.manager != "yarn" || !is_yarn_berry_workspace(worktree_path)?
    {
        return Ok(None);
    }
    if !has_yarn_workspace_tools(worktree_path)? {
        return Err(MISSING_YARN_WORKSPACE_TOOLS.to_owned());
    }
    let mut args = Vec::new();
    if plan.via_corepack {
        args.push(plan.manager.to_owned());
    }
    args.push("workspaces".to_owned());
    args.push("focus".to_owned());
    args.extend(sparse_paths.iter().cloned());
    let tool = if plan.via_corepack {
        "corepack"
    } else {
        plan.manager
    };
    Ok(Some(CommandPlan {
        tool: tool.to_owned(),
        display: std::iter::once(tool)
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        args,
        manager: Some(plan.manager.to_owned()),
    }))
}

fn detect_setup_plan(worktree_path: &Path) -> Result<Option<SetupPlan>, String> {
    if path_exists(&worktree_path.join("rush.json"))? {
        return Ok(Some(SetupPlan {
            manager: "rush",
            install_args: vec!["install".to_owned()],
            hint_only: true,
            via_corepack: false,
            reason: RUSH_HINT,
        }));
    }
    let package_path = worktree_path.join("package.json");
    if !path_exists(&package_path)? {
        return Ok(None);
    }
    let package = read_package(&package_path)?;
    if let Some(package_manager) = package.package_manager.as_ref() {
        let Some(package_manager) = package_manager.as_str() else {
            return Err(format!(
                "could not parse package manager in {}: packageManager must be a string",
                package_path.display()
            ));
        };
        if package_manager.starts_with("yarn@") {
            return Ok(Some(SetupPlan {
                manager: "yarn",
                install_args: words(&["install", "--immutable"]),
                hint_only: false,
                via_corepack: true,
                reason: "packageManager field: yarn",
            }));
        }
        if package_manager.starts_with("pnpm@") {
            return Ok(Some(SetupPlan {
                manager: "pnpm",
                install_args: words(&["install", "--frozen-lockfile"]),
                hint_only: false,
                via_corepack: true,
                reason: "packageManager field: pnpm",
            }));
        }
        if package_manager.starts_with("npm@") {
            let has_lock = path_exists(&worktree_path.join("package-lock.json"))?
                || path_exists(&worktree_path.join("npm-shrinkwrap.json"))?;
            return Ok(Some(SetupPlan {
                manager: "npm",
                install_args: if has_lock {
                    words(&["ci", "--no-audit", "--no-fund"])
                } else {
                    words(&["install", "--no-audit", "--no-fund"])
                },
                hint_only: false,
                via_corepack: true,
                reason: "packageManager field: npm",
            }));
        }
    }
    if path_exists(&worktree_path.join("pnpm-lock.yaml"))? {
        return Ok(Some(SetupPlan {
            manager: "pnpm",
            install_args: words(&["install", "--frozen-lockfile"]),
            hint_only: false,
            via_corepack: false,
            reason: "pnpm-lock.yaml",
        }));
    }
    if path_exists(&worktree_path.join("yarn.lock"))? {
        return Ok(Some(SetupPlan {
            manager: "yarn",
            install_args: words(&["install", "--immutable"]),
            hint_only: false,
            via_corepack: false,
            reason: "yarn.lock",
        }));
    }
    if path_exists(&worktree_path.join("package-lock.json"))?
        || path_exists(&worktree_path.join("npm-shrinkwrap.json"))?
    {
        return Ok(Some(SetupPlan {
            manager: "npm",
            install_args: words(&["ci", "--no-audit", "--no-fund"]),
            hint_only: false,
            via_corepack: false,
            reason: "package-lock.json",
        }));
    }
    Ok(Some(SetupPlan {
        manager: "npm",
        install_args: words(&["install", "--no-audit", "--no-fund"]),
        hint_only: false,
        via_corepack: false,
        reason: "package.json only",
    }))
}

fn read_package(path: &Path) -> Result<PackageJson, String> {
    let bytes = fs::read(path).map_err(|error| {
        format!(
            "could not read project manifest {}: {error}",
            path.display()
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        format!(
            "could not parse project manifest {}: {error}",
            path.display()
        )
    })
}

fn path_exists(path: &Path) -> Result<bool, String> {
    match fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("could not inspect {}: {error}", path.display())),
    }
}

fn words(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn is_yarn_berry_workspace(worktree_path: &Path) -> Result<bool, String> {
    let manifest_path = worktree_path.join("package.json");
    if path_exists(&manifest_path)? {
        let package = read_package(&manifest_path)?;
        if let Some(package_manager) = package.package_manager {
            let Some(package_manager) = package_manager.as_str() else {
                return Err(format!(
                    "could not parse package manager in {}: packageManager must be a string",
                    manifest_path.display()
                ));
            };
            if let Some(version) = package_manager.strip_prefix("yarn@") {
                let major = version
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .parse::<u32>()
                    .ok();
                if major.is_some_and(|major| major >= 2) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(path_exists(&worktree_path.join(".yarnrc.yml"))?
        || path_exists(&worktree_path.join(".yarn"))?)
}

fn has_yarn_workspace_tools(worktree_path: &Path) -> Result<bool, String> {
    let yarnrc_path = worktree_path.join(".yarnrc.yml");
    if path_exists(&yarnrc_path)? {
        let content = fs::read_to_string(&yarnrc_path).map_err(|error| {
            format!(
                "could not read Yarn configuration {}: {error}",
                yarnrc_path.display()
            )
        })?;
        if content.contains("plugin-workspace-tools") {
            return Ok(true);
        }
    }
    path_exists(
        &worktree_path
            .join(".yarn")
            .join("plugins")
            .join("@yarnpkg")
            .join("plugin-workspace-tools.cjs"),
    )
}

fn node_version_warning(worktree_path: &Path) -> Result<Option<String>, String> {
    let mut requested = None;
    for file in [".nvmrc", ".node-version"] {
        let path = worktree_path.join(file);
        if path_exists(&path)? {
            let text = fs::read_to_string(&path).map_err(|error| {
                format!(
                    "could not read Node version request {}: {error}",
                    path.display()
                )
            })?;
            requested = Some((file, ecmascript_trim(&text).to_owned()));
            break;
        }
    }
    let Some((file, requested)) = requested else {
        return Ok(None);
    };
    let node = run_process(
        OsStr::new("node"),
        &words(&["--version"]),
        worktree_path,
        DEFAULT_TIMEOUT,
        false,
    );
    if node.status != 0 {
        return Err(format!(
            "could not query selected Node version: {}",
            ecmascript_trim(&utf8_output(&node.stderr))
        ));
    }
    let have = ecmascript_trim(&utf8_output(&node.stdout)).to_owned();
    let want_major = requested
        .strip_prefix('v')
        .unwrap_or(&requested)
        .split('.')
        .next()
        .unwrap_or_default();
    let have_major = have
        .strip_prefix('v')
        .unwrap_or(&have)
        .split('.')
        .next()
        .unwrap_or_default();
    if !want_major.is_empty() && want_major != have_major {
        return Ok(Some(format!(
            "{file} requests node {requested} but the running node is {have}; install may misbehave."
        )));
    }
    Ok(None)
}

fn check_plan(worktree_path: &Path) -> Result<Option<CommandPlan>, String> {
    if path_exists(&worktree_path.join("rush.json"))? {
        return Ok(None);
    }
    let package_path = worktree_path.join("package.json");
    if !path_exists(&package_path)? {
        return Ok(None);
    }
    let package = read_package(&package_path)?;
    let Some(scripts) = package.scripts else {
        return Ok(None);
    };
    let Some(scripts) = scripts.as_object() else {
        return Err(format!(
            "could not parse project scripts in {}: scripts must be an object",
            package_path.display()
        ));
    };
    let Some(script) = scripts.get("test") else {
        return Ok(None);
    };
    let Some(script) = script.as_str() else {
        return Err(format!(
            "could not parse test script in {}: scripts.test must be a string",
            package_path.display()
        ));
    };
    let script = ecmascript_trim(script);
    if script.is_empty() || script == NPM_NO_TEST_STUB {
        return Ok(None);
    }
    let Some(setup) = detect_setup_plan(worktree_path)? else {
        return Ok(None);
    };
    if setup.manager == "rush" {
        return Ok(None);
    }
    let args = words(&["run", "test"]);
    Ok(Some(CommandPlan {
        tool: setup.manager.to_owned(),
        display: format!("{} run test", setup.manager),
        args,
        manager: Some(setup.manager.to_owned()),
    }))
}

pub(crate) fn preview_check_plan(
    worktree_path: &Path,
    configured: Option<&str>,
) -> Result<PreviewCheck, String> {
    if !check_is_configured(configured) {
        return Ok(PreviewCheck {
            configured: false,
            mode: "off",
            command: None,
        });
    }
    if configured == Some("auto") {
        return Ok(PreviewCheck {
            configured: true,
            mode: "auto",
            command: check_plan(worktree_path)?.map(|plan| plan.display),
        });
    }
    let command = tokenize_explicit(configured.unwrap_or_default()).map(|(tool, args)| {
        std::iter::once(tool.as_str())
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    });
    Ok(PreviewCheck {
        configured: true,
        mode: "explicit",
        command,
    })
}

pub(crate) fn check_is_configured(configured: Option<&str>) -> bool {
    configured.is_some_and(|value| {
        let trimmed = ecmascript_trim(value);
        !trimmed.is_empty() && trimmed != "off"
    })
}

fn tokenize_explicit(configured: &str) -> Option<(String, Vec<String>)> {
    let tokens = configured
        .split(is_ecmascript_whitespace)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut tokens = tokens.into_iter();
    let tool = tokens.next()?;
    Some((tool, tokens.collect()))
}

pub(crate) fn run_finish_check(
    name: &str,
    path: &Path,
    stream: &str,
    configured: Option<&str>,
) -> Result<CheckOutcome, String> {
    if !check_is_configured(configured) {
        return Ok(CheckOutcome::Skipped);
    }
    let (tool, args) = if configured == Some("auto") {
        let Some(plan) = check_plan(path)? else {
            return Ok(CheckOutcome::Skipped);
        };
        (plan.tool, plan.args)
    } else {
        let Some((tool, args)) = tokenize_explicit(configured.unwrap_or_default()) else {
            return Ok(CheckOutcome::Skipped);
        };
        (tool, args)
    };
    let command = std::iter::once(tool.as_str())
        .chain(args.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    let result = run_process(
        OsStr::new(&tool),
        &args,
        path,
        finish_check_timeout(&tool, &args),
        true,
    );
    let duration_ms = result.duration_ms;
    if result.status == 0 {
        return Ok(CheckOutcome::Passed);
    }
    Ok(CheckOutcome::Failed(CheckFailed {
        name: name.to_owned(),
        path: path.to_string_lossy().into_owned(),
        stream: stream.to_owned(),
        command,
        exit_code: result.status,
        timed_out: result.timed_out,
        duration_ms,
        stdout: result.stdout,
        stderr: result.stderr,
    }))
}

fn finish_check_timeout(tool: &str, args: &[String]) -> Duration {
    let long_npm_script = tool == "npm"
        && args.first().is_some_and(|arg| arg == "run")
        && args
            .get(1)
            .is_some_and(|arg| arg == "perf-gate" || arg == "ci");
    if long_npm_script {
        LONG_NPM_TIMEOUT
    } else {
        DEFAULT_TIMEOUT
    }
}

fn ecmascript_trim(text: &str) -> &str {
    text.trim_matches(is_ecmascript_whitespace)
}

fn is_ecmascript_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'
            | '\u{000a}'
            | '\u{000b}'
            | '\u{000c}'
            | '\u{000d}'
            | '\u{0020}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn ecmascript_trim_utf16(text: &str) -> Vec<u16> {
    ecmascript_trim(text).encode_utf16().collect()
}

fn tail_utf16(text: &str) -> Vec<u16> {
    let units = ecmascript_trim_utf16(text);
    if units.len() <= CHECK_OUTPUT_TAIL_UNITS {
        units
    } else {
        units[units.len() - CHECK_OUTPUT_TAIL_UNITS..].to_vec()
    }
}

fn raw_tail_json(bytes: &[u8]) -> Result<Option<Box<RawValue>>, serde_json::Error> {
    let text = String::from_utf8_lossy(bytes);
    let units = tail_utf16(&text);
    if units.is_empty() {
        return Ok(None);
    }
    RawValue::from_string(encode_json_utf16(&units)).map(Some)
}

fn encode_json_utf16(units: &[u16]) -> String {
    let mut json = String::with_capacity(units.len().saturating_mul(6).saturating_add(2));
    json.push('"');
    for unit in units {
        match *unit {
            0x08 => json.push_str("\\b"),
            0x09 => json.push_str("\\t"),
            0x0a => json.push_str("\\n"),
            0x0c => json.push_str("\\f"),
            0x0d => json.push_str("\\r"),
            0x22 => json.push_str("\\\""),
            0x5c => json.push_str("\\\\"),
            0x20..=0x7e => json.push(char::from(*unit as u8)),
            _ => json.push_str(&format!("\\u{unit:04x}")),
        }
    }
    json.push('"');
    json
}

fn utf8_output(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owned_process::ProcessOutput;
    use std::path::PathBuf;

    fn probe() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("support")
            .join("sidequest_runtime_probe.cjs")
    }

    fn run_probe(
        arguments: &[&str],
        timeout: Duration,
    ) -> Result<ProcessOutput, Box<dyn std::error::Error>> {
        let args = std::iter::once(
            probe()
                .to_str()
                .ok_or("runtime probe path is not UTF-8")?
                .to_owned(),
        )
        .chain(arguments.iter().map(|argument| (*argument).to_owned()))
        .collect::<Vec<_>>();
        Ok(run_process(
            OsStr::new("node"),
            &args,
            Path::new(env!("CARGO_MANIFEST_DIR")),
            timeout,
            false,
        ))
    }

    #[test]
    fn owned_runtime_captures_success_nonzero_and_stderr() -> Result<(), Box<dyn std::error::Error>>
    {
        let success = run_probe(&["success"], DEFAULT_TIMEOUT)?;
        assert_eq!(success.status, 0);
        assert!(utf8_output(&success.stdout).contains("probe stdout"));
        assert!(utf8_output(&success.stderr).contains("probe stderr"));

        let nonzero = run_probe(&["nonzero"], DEFAULT_TIMEOUT)?;
        assert_eq!(nonzero.status, 23);
        assert!(utf8_output(&nonzero.stderr).contains("probe nonzero"));
        Ok(())
    }

    #[test]
    fn owned_runtime_terminates_descendant_that_retains_output_pipes(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let result = run_probe(&["descendant"], DEFAULT_TIMEOUT)?;
        assert_eq!(result.status, 0);
        assert!(utf8_output(&result.stdout).contains("descendant ready"));
        Ok(())
    }

    #[test]
    fn owned_runtime_deadline_is_injectable_and_reaps_the_tree(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let result = run_probe(&["hold"], Duration::ZERO)?;
        assert_eq!(result.status, 124);
        assert!(result.timed_out);
        Ok(())
    }

    #[test]
    fn output_tail_preserves_utf16_cut_surrogates() {
        let text = format!("😀{}", "x".repeat(CHECK_OUTPUT_TAIL_UNITS - 1));
        let tail = tail_utf16(&text);
        assert_eq!(tail.len(), CHECK_OUTPUT_TAIL_UNITS);
        assert_eq!(tail[0], 0xde00);
        let json = encode_json_utf16(&tail);
        assert!(json.starts_with("\"\\ude00"));
    }

    #[test]
    fn setup_detection_respects_lock_precedence_and_manager_fields(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!(
            "soda-sidequest-process-plan-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root)?;
        fs::write(root.join("package.json"), "{\"name\":\"owned\"}\n")?;
        fs::write(root.join("yarn.lock"), "")?;
        fs::write(root.join("pnpm-lock.yaml"), "")?;
        let plan = detect_setup_plan(&root)?.ok_or("project plan is missing")?;
        assert_eq!(plan.manager, "pnpm");
        assert_eq!(plan.reason, "pnpm-lock.yaml");
        fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[test]
    fn explicit_check_preview_normalizes_ecmascript_whitespace(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let plan = preview_check_plan(
            Path::new(env!("CARGO_MANIFEST_DIR")),
            Some("\u{feff}  npm\t  --owned-check \u{00a0}"),
        )?;
        assert!(plan.configured);
        assert_eq!(plan.mode, "explicit");
        assert_eq!(plan.command.as_deref(), Some("npm --owned-check"));
        Ok(())
    }
}

use crate::disposable_fixture::{json_contains_canonical_path, CommandRecord, DisposableFixture};
use git2::{Repository, Signature, Time};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use uuid::Uuid;

const SIDEQUEST_NAME: &str = "proc";
const MANAGERS: [&str; 4] = ["npm", "pnpm", "yarn", "rush"];

// Small fake package-manager helper written per fixture so tests stay self-contained
// and never invoke real network package managers.
const FAKE_HELPER: &str = r#"const fs = require('node:fs');
const args = process.argv.slice(2);
let manager = '';
let logPath = '';
let configPath = '';
let forwarded = [];
for (let i = 0; i < args.length; i += 1) {
  if (args[i] === '--') {
    forwarded = args.slice(i + 1);
    break;
  }
  if (args[i] === '--manager') manager = args[++i] || '';
  else if (args[i] === '--log') logPath = args[++i] || '';
  else if (args[i] === '--config') configPath = args[++i] || '';
}
const cfg = JSON.parse(fs.readFileSync(configPath, 'utf8'));
const record = {
  manager,
  argv: forwarded,
  cwd: process.cwd(),
  exitCode: Number(cfg.exitCode || 0),
  stdout: String(cfg.stdout || ''),
  stderr: String(cfg.stderr || ''),
};
fs.appendFileSync(logPath, JSON.stringify(record) + '\n');
if (record.stdout) process.stdout.write(record.stdout);
if (record.stderr) process.stderr.write(record.stderr);
process.exit(record.exitCode);
"#;

#[derive(Clone, Copy)]
struct BootstrapSpec {
    name: &'static str,
    mode: &'static str,
    expected_status: &'static str,
    expected_reason: Option<&'static str>,
    expected_manager: Option<&'static str>,
    expected_command: Option<&'static str>,
    expected_hint: Option<&'static str>,
    fake_exit: i32,
    fake_stdout: &'static str,
    fake_stderr: &'static str,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum FinishKind {
    ExplicitSuccess,
    ExplicitFailure,
    Automatic,
    Force,
    Preview,
}

#[derive(Clone, Copy)]
struct FinishSpec {
    name: &'static str,
    kind: FinishKind,
    check: &'static str,
    fake_exit: i32,
    fake_stdout: &'static str,
    fake_stderr: &'static str,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct FakeInvocation {
    manager: String,
    argv: Vec<String>,
    cwd: String,
    exit_code: i32,
    stdout: String,
    stderr: String,
}

struct FixtureTools {
    config: PathBuf,
    log: PathBuf,
    path_value: String,
}

fn resolve_node() -> &'static Path {
    static NODE: OnceLock<PathBuf> = OnceLock::new();
    NODE.get_or_init(|| {
        let output = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()
            .expect("resolve Node executable");
        assert!(output.status.success(), "Node executable is required");
        let raw = String::from_utf8(output.stdout).expect("UTF-8 node path");
        let candidate = PathBuf::from(raw.trim());
        let canonical = fs::canonicalize(&candidate).unwrap_or(candidate);
        #[cfg(windows)]
        let canonical = {
            let text = canonical.to_str().expect("UTF-8 node path");
            if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
                PathBuf::from(format!(r"\\{unc}"))
            } else if let Some(local) = text.strip_prefix(r"\\?\") {
                PathBuf::from(local)
            } else {
                canonical
            }
        };
        canonical
    })
    .as_path()
}

fn resolve_git_directory() -> PathBuf {
    static GIT_DIR: OnceLock<PathBuf> = OnceLock::new();
    GIT_DIR
        .get_or_init(|| {
            #[cfg(windows)]
            let output = Command::new("where.exe")
                .arg("git.exe")
                .output()
                .expect("resolve git.exe");
            #[cfg(not(windows))]
            let output = Command::new("which")
                .arg("git")
                .output()
                .expect("resolve git");
            assert!(output.status.success(), "Git executable is required");
            let executable = String::from_utf8(output.stdout)
                .expect("UTF-8 git path")
                .lines()
                .next()
                .expect("git path line")
                .trim()
                .to_owned();
            PathBuf::from(executable)
                .parent()
                .expect("git parent dir")
                .to_path_buf()
        })
        .clone()
}

#[cfg(windows)]
fn resolve_cmd_directory() -> PathBuf {
    static CMD_DIR: OnceLock<PathBuf> = OnceLock::new();
    CMD_DIR
        .get_or_init(|| {
            let cmd = Command::new("where.exe")
                .arg("cmd.exe")
                .output()
                .expect("resolve cmd.exe");
            assert!(cmd.status.success(), "cmd.exe is required");
            let cmd_path = String::from_utf8(cmd.stdout).expect("UTF-8 cmd path");
            PathBuf::from(cmd_path.lines().next().expect("cmd.exe path").trim())
                .parent()
                .expect("cmd.exe parent dir")
                .to_path_buf()
        })
        .clone()
}

#[cfg(not(windows))]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn write_fake_config(path: &Path, exit_code: i32, stdout: &str, stderr: &str) {
    fs::write(
        path,
        serde_json::to_vec(&json!({
            "exitCode": exit_code,
            "stdout": stdout,
            "stderr": stderr,
        }))
        .expect("serialize fake config"),
    )
    .expect("write fake config");
}

impl FixtureTools {
    fn new(fixture: &DisposableFixture, exit_code: i32, stdout: &str, stderr: &str) -> Self {
        let root = fixture.cwd.parent().expect("fixture parent");
        let bin = root.join(format!("fake-pm-{}", Uuid::new_v4()));
        fs::create_dir(&bin).expect("create fake bin");
        let helper = root.join("sidequest-process-fake.cjs");
        let config = root.join("sidequest-process-config.json");
        let log = root.join("sidequest-process-log.jsonl");
        fs::write(&helper, FAKE_HELPER).expect("write fake helper");
        fs::write(&log, "").expect("create fake log");
        write_fake_config(&config, exit_code, stdout, stderr);
        let node = resolve_node();
        let node_text = node.to_str().expect("UTF-8 node");
        let helper_text = helper.to_str().expect("UTF-8 helper");
        let config_text = config.to_str().expect("UTF-8 config");
        let log_text = log.to_str().expect("UTF-8 log");
        for manager in MANAGERS {
            #[cfg(windows)]
            {
                let wrapper = bin.join(format!("{manager}.cmd"));
                let contents = format!(
                    "@echo off\r\n\"{node_text}\" \"{helper_text}\" --manager {manager} --log \"{log_text}\" --config \"{config_text}\" -- %*\r\nexit /b %ERRORLEVEL%\r\n"
                );
                fs::write(&wrapper, contents).expect("write fake cmd wrapper");
            }
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                let wrapper = bin.join(manager);
                let contents = format!(
                    "#!/bin/sh\nexec {} {} --manager {} --log {} --config {} -- \"$@\"\n",
                    shell_quote(node_text),
                    shell_quote(helper_text),
                    manager,
                    shell_quote(log_text),
                    shell_quote(config_text),
                );
                fs::write(&wrapper, contents).expect("write fake sh wrapper");
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700))
                    .expect("chmod fake wrapper");
            }
        }
        let git_dir = resolve_git_directory();
        let mut entries = vec![bin, git_dir];
        #[cfg(windows)]
        {
            entries.push(resolve_cmd_directory());
        }
        #[cfg(not(windows))]
        {
            entries.push(PathBuf::from("/usr/bin"));
            entries.push(PathBuf::from("/bin"));
        }
        let path_value = std::env::join_paths(entries)
            .expect("join PATH")
            .to_string_lossy()
            .into_owned();
        Self {
            config,
            log,
            path_value,
        }
    }

    fn set_result(&self, exit_code: i32, stdout: &str, stderr: &str) {
        write_fake_config(&self.config, exit_code, stdout, stderr);
    }

    fn reset_log(&self) {
        fs::write(&self.log, "").expect("reset fake log");
    }

    fn read_invocations(&self) -> Vec<FakeInvocation> {
        fs::read_to_string(&self.log)
            .expect("read fake log")
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("parse fake invocation"))
            .collect()
    }

    fn run_native(
        &self,
        fixture: &DisposableFixture,
        label: &'static str,
        public_args: &[&str],
    ) -> CommandRecord {
        let args: Vec<String> = std::iter::once("--home".to_owned())
            .chain(std::iter::once(fixture.home.to_string_lossy().into_owned()))
            .chain(public_args.iter().map(|arg| (*arg).to_owned()))
            .collect();
        let mut command = Command::new(env!("CARGO_BIN_EXE_sd"));
        command
            .args(&args)
            .current_dir(&fixture.cwd)
            .env("HOME", &fixture.home)
            .env("USERPROFILE", &fixture.home)
            .env("LOCALAPPDATA", &fixture.home)
            .env("GIT_CONFIG_GLOBAL", fixture.home.join("empty.gitconfig"))
            .env("GIT_CONFIG_SYSTEM", fixture.home.join("empty.gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("PATH", &self.path_value)
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH");
        let output = command.output().expect("invoke native sd");
        CommandRecord {
            command: label,
            executable: env!("CARGO_BIN_EXE_sd").to_owned(),
            args,
            cwd: fixture.cwd.to_string_lossy().into_owned(),
            environment_overrides: BTreeMap::new(),
            exit_code: output.status.code(),
            success: output.status.success(),
            stdout: String::from_utf8(output.stdout).expect("UTF-8 stdout"),
            stderr: String::from_utf8(output.stderr).expect("UTF-8 stderr"),
        }
    }
}

fn seed_project_files(fixture: &DisposableFixture, files: &[(&str, &str)]) {
    if files.is_empty() {
        return;
    }
    for (name, content) in files {
        let target = fixture.cwd.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create seed parent");
        }
        fs::write(&target, content).expect("write seed file");
    }
    let repository = Repository::open(&fixture.cwd).expect("open seed repo");
    let mut index = repository.index().expect("open seed index");
    for (name, _) in files {
        index.add_path(Path::new(name)).expect("stage seed file");
    }
    index.write().expect("write seed index");
    let tree_id = index.write_tree().expect("write seed tree");
    let tree = repository.find_tree(tree_id).expect("find seed tree");
    let parent = repository
        .head()
        .expect("seed HEAD")
        .peel_to_commit()
        .expect("seed parent");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_002, 0),
    )
    .expect("seed signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "tracked process fixture files",
            &tree,
            &[&parent],
        )
        .expect("commit seed project files");
}

fn bootstrap_files(name: &str) -> Vec<(&'static str, &'static str)> {
    match name {
        "bootstrap-package-json-auto" | "bootstrap-install-nonzero" => vec![(
            "package.json",
            "{\"name\":\"owned-process-project\",\"version\":\"1.0.0\"}\n",
        )],
        "bootstrap-lockfile-install" => vec![
            (
                "package.json",
                "{\"name\":\"owned-process-project\",\"version\":\"1.0.0\"}\n",
            ),
            (
                "package-lock.json",
                "{\"name\":\"owned-process-project\",\"lockfileVersion\":3,\"requires\":true,\"packages\":{}}\n",
            ),
        ],
        "bootstrap-rush-manual" => vec![("rush.json", "{\"rushVersion\":\"5.0.0\"}\n")],
        _ => Vec::new(),
    }
}

fn bootstrap_specs() -> Vec<BootstrapSpec> {
    vec![
        BootstrapSpec {
            name: "bootstrap-package-json-auto",
            mode: "auto",
            expected_status: "installed",
            expected_reason: Some("package.json only"),
            expected_manager: Some("npm"),
            expected_command: Some("npm install --no-audit --no-fund"),
            expected_hint: None,
            fake_exit: 0,
            fake_stdout: "owned install success\n",
            fake_stderr: "",
        },
        BootstrapSpec {
            name: "bootstrap-lockfile-install",
            mode: "install",
            expected_status: "installed",
            expected_reason: Some("package-lock.json"),
            expected_manager: Some("npm"),
            expected_command: Some("npm ci --no-audit --no-fund"),
            expected_hint: None,
            fake_exit: 0,
            fake_stdout: "owned ci success\n",
            fake_stderr: "",
        },
        BootstrapSpec {
            name: "bootstrap-explicit-off",
            mode: "off",
            expected_status: "skipped",
            expected_reason: Some("sidequest.setup is off"),
            expected_manager: None,
            expected_command: None,
            expected_hint: None,
            fake_exit: 0,
            fake_stdout: "",
            fake_stderr: "",
        },
        BootstrapSpec {
            name: "bootstrap-install-no-project",
            mode: "install",
            expected_status: "failed",
            expected_reason: Some(
                "sidequest.setup=install but no supported Node project was detected",
            ),
            expected_manager: None,
            expected_command: None,
            expected_hint: None,
            fake_exit: 0,
            fake_stdout: "",
            fake_stderr: "",
        },
        BootstrapSpec {
            name: "bootstrap-install-nonzero",
            mode: "install",
            expected_status: "failed",
            expected_reason: Some("owned install refused"),
            expected_manager: Some("npm"),
            expected_command: Some("npm install --no-audit --no-fund"),
            expected_hint: None,
            fake_exit: 23,
            fake_stdout: "",
            fake_stderr: "owned install refused\n",
        },
        BootstrapSpec {
            name: "bootstrap-rush-manual",
            mode: "auto",
            expected_status: "skipped",
            expected_reason: Some(
                "Rush monorepo detected; run 'rush install' or 'rush update' manually (too heavy to auto-run).",
            ),
            expected_manager: Some("rush"),
            expected_command: None,
            expected_hint: Some("rush install"),
            fake_exit: 0,
            fake_stdout: "",
            fake_stderr: "",
        },
    ]
}

fn finish_specs() -> Vec<FinishSpec> {
    vec![
        FinishSpec {
            name: "finish-explicit-success",
            kind: FinishKind::ExplicitSuccess,
            check: "npm --owned-check",
            fake_exit: 0,
            fake_stdout: "owned check passed\n",
            fake_stderr: "",
        },
        FinishSpec {
            name: "finish-explicit-nonzero",
            kind: FinishKind::ExplicitFailure,
            check: "npm --owned-check",
            fake_exit: 29,
            fake_stdout: "",
            fake_stderr: "owned finish check failed\n",
        },
        FinishSpec {
            name: "finish-auto-test-script",
            kind: FinishKind::Automatic,
            check: "auto",
            fake_exit: 0,
            fake_stdout: "owned test passed\n",
            fake_stderr: "",
        },
        FinishSpec {
            name: "finish-force-bypass",
            kind: FinishKind::Force,
            check: "npm --owned-check",
            fake_exit: 0,
            fake_stdout: "",
            fake_stderr: "",
        },
        FinishSpec {
            name: "finish-preview",
            kind: FinishKind::Preview,
            check: "npm --owned-check",
            fake_exit: 0,
            fake_stdout: "",
            fake_stderr: "",
        },
    ]
}

fn normalize_path_text(value: &str) -> String {
    let stripped = value
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| value.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| value.to_owned());
    #[cfg(windows)]
    {
        stripped.replace('/', "\\").to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        stripped
    }
}

fn same_canonical_path(actual: &str, expected: &Path) -> bool {
    let actual_norm = fs::canonicalize(actual)
        .map(|p| normalize_path_text(&p.to_string_lossy()))
        .unwrap_or_else(|_| normalize_path_text(actual));
    let expected_norm = fs::canonicalize(expected)
        .map(|p| normalize_path_text(&p.to_string_lossy()))
        .unwrap_or_else(|_| normalize_path_text(&expected.to_string_lossy()));
    actual_norm == expected_norm
}

fn run_bootstrap_spec(name: &str) {
    let spec = bootstrap_specs()
        .into_iter()
        .find(|spec| spec.name == name)
        .unwrap_or_else(|| panic!("unknown bootstrap spec: {name}"));
    {
        let mut fixture = DisposableFixture::new(true);
        let project_files = bootstrap_files(spec.name);
        seed_project_files(&fixture, &project_files);
        let tools = FixtureTools::new(&fixture, spec.fake_exit, spec.fake_stdout, spec.fake_stderr);
        assert!(tools.run_native(&fixture, "init", &["init"]).success);
        let start = tools.run_native(
            &fixture,
            "sidequest start",
            &["sidequest", "start", SIDEQUEST_NAME, "-s", spec.mode],
        );
        assert!(start.success, "{}: start failed: {start:?}", spec.name);
        let envelope: Value = serde_json::from_str(&start.stdout).expect("start JSON");
        let data = &envelope["data"][0];
        assert_eq!(
            data["bootstrapStatus"].as_str(),
            Some(spec.expected_status),
            "{}: bootstrapStatus in {data}",
            spec.name
        );
        for (field, expected) in [
            ("bootstrapReason", spec.expected_reason),
            ("bootstrapManager", spec.expected_manager),
            ("bootstrapCommand", spec.expected_command),
            ("bootstrapHint", spec.expected_hint),
        ] {
            if let Some(expected) = expected {
                assert_eq!(
                    data[field].as_str(),
                    Some(expected),
                    "{}: {field} in {data}",
                    spec.name
                );
            }
        }
        let child = PathBuf::from(data["path"].as_str().expect("child path"));
        assert!(child.is_dir(), "{}: child dir retained", spec.name);
        let registry: Value =
            serde_json::from_slice(&fs::read(fixture.registry_path()).expect("read registry"))
                .expect("parse registry");
        assert!(json_contains_canonical_path(&registry, &fixture.cwd));
        assert!(json_contains_canonical_path(&registry, &child));
        let logs = tools.read_invocations();
        match spec.name {
            "bootstrap-package-json-auto" => {
                assert_eq!(logs.len(), 1);
                assert_eq!(logs[0].manager, "npm");
                assert_eq!(logs[0].argv, vec!["install", "--no-audit", "--no-fund"]);
                assert!(same_canonical_path(&logs[0].cwd, &child));
                assert_eq!(logs[0].exit_code, 0);
            }
            "bootstrap-lockfile-install" => {
                assert_eq!(logs.len(), 1);
                assert_eq!(logs[0].manager, "npm");
                assert_eq!(logs[0].argv, vec!["ci", "--no-audit", "--no-fund"]);
                assert!(same_canonical_path(&logs[0].cwd, &child));
                assert_eq!(logs[0].exit_code, 0);
            }
            "bootstrap-install-nonzero" => {
                assert_eq!(logs.len(), 1);
                assert_eq!(logs[0].manager, "npm");
                assert_eq!(logs[0].argv, vec!["install", "--no-audit", "--no-fund"]);
                assert!(same_canonical_path(&logs[0].cwd, &child));
                assert_eq!(logs[0].exit_code, 23);
            }
            _ => assert!(
                logs.is_empty(),
                "{}: unexpected invocation {logs:?}",
                spec.name
            ),
        }
        fixture.cleanup().expect("cleanup bootstrap fixture");
    }
}

macro_rules! sidequest_bootstrap_tests {
    ($(($fn_name:ident, $spec:literal)),+ $(,)?) => {
        const REGISTERED_BOOTSTRAP_SPECS: &[&str] = &[$($spec),+];

        $(
            #[test]
            fn $fn_name() {
                run_bootstrap_spec($spec);
            }
        )+
    };
}

sidequest_bootstrap_tests! {
    (sidequest_bootstrap_package_json_auto, "bootstrap-package-json-auto"),
    (sidequest_bootstrap_lockfile_install, "bootstrap-lockfile-install"),
    (sidequest_bootstrap_explicit_off, "bootstrap-explicit-off"),
    (sidequest_bootstrap_install_no_project, "bootstrap-install-no-project"),
    (sidequest_bootstrap_install_nonzero, "bootstrap-install-nonzero"),
    (sidequest_bootstrap_rush_manual, "bootstrap-rush-manual"),
}

fn run_finish_spec(name: &str) {
    let spec = finish_specs()
        .into_iter()
        .find(|spec| spec.name == name)
        .unwrap_or_else(|| panic!("unknown finish spec: {name}"));
    {
        let mut fixture = DisposableFixture::new(true);
        if spec.kind == FinishKind::Automatic {
            seed_project_files(
                &fixture,
                &[(
                    "package.json",
                    "{\"name\":\"owned-finish-project\",\"version\":\"1.0.0\",\"scripts\":{\"test\":\"owned-test-script\"}}\n",
                )],
            );
        }
        let tools = FixtureTools::new(&fixture, 0, "", "");
        assert!(tools.run_native(&fixture, "init", &["init"]).success);
        let start = tools.run_native(
            &fixture,
            "start",
            &["sidequest", "start", SIDEQUEST_NAME, "-s", "off"],
        );
        assert!(start.success, "{}: start failed: {start:?}", spec.name);
        let start_envelope: Value = serde_json::from_str(&start.stdout).expect("start JSON");
        let child = PathBuf::from(
            start_envelope["data"][0]["path"]
                .as_str()
                .expect("child path"),
        );
        let canonical_child = fs::canonicalize(&child).expect("canonicalize child before finish");
        assert!(tools.read_invocations().is_empty());

        fs::write(
            fixture.profile_path(),
            serde_json::to_vec_pretty(&json!({
                "version": 1,
                "grits": {"enabled": "false"},
                "sidequest": {"finishCheck": spec.check},
            }))
            .expect("serialize finish profile"),
        )
        .expect("write finish profile");
        tools.set_result(spec.fake_exit, spec.fake_stdout, spec.fake_stderr);
        tools.reset_log();

        let before = fixture.snapshot_origin();
        let registry_before = fs::read(fixture.registry_path()).expect("registry before");
        let mut args = vec!["sidequest", "finish", SIDEQUEST_NAME];
        match spec.kind {
            FinishKind::Force => args.push("-f"),
            FinishKind::Preview => args.push("-n"),
            _ => {}
        }
        let finish = tools.run_native(&fixture, "finish", &args);
        let logs = tools.read_invocations();
        let envelope: Value = serde_json::from_str(&finish.stdout).expect("finish JSON");
        match spec.kind {
            FinishKind::ExplicitSuccess => {
                assert!(finish.success, "{}: {finish:?}", spec.name);
                assert_eq!(envelope["data"][0]["status"], "finished");
                assert_eq!(logs.len(), 1);
                assert_eq!(logs[0].manager, "npm");
                assert_eq!(logs[0].argv, vec!["--owned-check"]);
                assert!(same_canonical_path(&logs[0].cwd, &canonical_child));
            }
            FinishKind::Automatic => {
                assert!(finish.success, "{}: {finish:?}", spec.name);
                assert_eq!(envelope["data"][0]["status"], "finished");
                assert_eq!(logs.len(), 1);
                assert_eq!(logs[0].manager, "npm");
                assert_eq!(logs[0].argv, vec!["run", "test"]);
                assert!(same_canonical_path(&logs[0].cwd, &canonical_child));
            }
            FinishKind::ExplicitFailure => {
                assert!(!finish.success, "{}: nonzero check must refuse", spec.name);
                let combined = format!("{} {}", finish.stdout, finish.stderr);
                assert!(
                    combined.contains("owned finish check failed"),
                    "{}: missing diagnostic in {combined}",
                    spec.name
                );
                assert_eq!(logs.len(), 1);
                assert_eq!(logs[0].exit_code, 29);
                let after = fixture.snapshot_origin();
                assert_eq!(after.head, before.head);
                assert_eq!(after.refs, before.refs);
                assert_eq!(after.index, before.index);
                assert_eq!(
                    fs::read(fixture.registry_path()).expect("registry after"),
                    registry_before
                );
                let registry: Value = serde_json::from_slice(&registry_before).unwrap();
                assert_eq!(registry["sidequests"][SIDEQUEST_NAME]["state"], "active");
            }
            FinishKind::Force => {
                assert!(
                    finish.success,
                    "{}: force bypass must succeed: {finish:?}",
                    spec.name
                );
                assert!(
                    logs.is_empty(),
                    "{}: force must not run finish check",
                    spec.name
                );
                assert_eq!(envelope["data"][0]["finishCheck"]["bypassed"], true);
            }
            FinishKind::Preview => {
                assert!(
                    finish.success,
                    "{}: preview must succeed: {finish:?}",
                    spec.name
                );
                assert!(
                    logs.is_empty(),
                    "{}: preview must not run finish check",
                    spec.name
                );
                assert_eq!(
                    fs::read(fixture.registry_path()).expect("registry after preview"),
                    registry_before
                );
            }
        }
        fixture.cleanup().expect("cleanup finish fixture");
    }
}

macro_rules! sidequest_finish_tests {
    ($(($fn_name:ident, $spec:literal)),+ $(,)?) => {
        const REGISTERED_FINISH_SPECS: &[&str] = &[$($spec),+];

        $(
            #[test]
            fn $fn_name() {
                run_finish_spec($spec);
            }
        )+
    };
}

sidequest_finish_tests! {
    (sidequest_finish_explicit_success, "finish-explicit-success"),
    (sidequest_finish_explicit_nonzero, "finish-explicit-nonzero"),
    (sidequest_finish_auto_test_script, "finish-auto-test-script"),
    (sidequest_finish_force_bypass, "finish-force-bypass"),
    (sidequest_finish_preview, "finish-preview"),
}

#[test]
fn sidequest_process_specs_remain_registered() {
    let bootstrap_names: Vec<&str> = bootstrap_specs().into_iter().map(|s| s.name).collect();
    let finish_names: Vec<&str> = finish_specs().into_iter().map(|s| s.name).collect();
    assert_eq!(REGISTERED_BOOTSTRAP_SPECS, bootstrap_names.as_slice());
    assert_eq!(REGISTERED_FINISH_SPECS, finish_names.as_slice());
}

#[path = "support/behavior_parity.rs"]
pub mod behavior_parity;

use behavior_parity::{
    json_contains_canonical_path, pinned_oracle_evidence, sha256, verify_frozen_oracle,
    CommandRecord, ControlRuntime, DisposableFixture, FileState, OriginSnapshot, VerifiedOracle,
};
use git2::{Repository, Signature, Time};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use uuid::Uuid;

const SIDEQUEST_NAME: &str = "process-control";
const FAKE_HELPER: &str = include_str!("support/sidequest_process_fixture.cjs");
const MANAGERS: [&str; 4] = ["npm", "yarn", "pnpm", "corepack"];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct FakeInvocation {
    manager: String,
    argv: Vec<String>,
    cwd: String,
    #[serde(rename = "exitCode")]
    exit_code: i32,
    stdout: String,
    stderr: String,
}

#[derive(Clone, Debug, Serialize)]
struct ToolProcessRecord {
    executable: String,
    args: Vec<String>,
    cwd: String,
    environment_overrides: BTreeMap<String, String>,
    exit_code: Option<i32>,
    success: bool,
    stdout: String,
    stderr: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct TreeFile {
    byte_count: usize,
    sha256: String,
    content: Option<String>,
    symlink_target: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct TreeSnapshot {
    present: bool,
    files: BTreeMap<String, TreeFile>,
}

#[derive(Clone, Debug, Serialize)]
struct ProbeEvidence {
    owned_root: String,
    bin: String,
    helper: String,
    config: String,
    log: String,
    wrappers: BTreeMap<String, String>,
    ownership_preflight: bool,
    processes: Vec<ToolProcessRecord>,
    invocations: Vec<FakeInvocation>,
    qualified: bool,
}

#[derive(Clone, Debug)]
struct CaseResult {
    scenario: String,
    runtime: &'static str,
    contract: Value,
    qualified: bool,
    problems: Vec<String>,
}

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

#[derive(Clone, Copy)]
struct FinishSpec {
    name: &'static str,
    kind: FinishKind,
    check: &'static str,
    fake_exit: i32,
    fake_stdout: &'static str,
    fake_stderr: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FinishKind {
    ExplicitSuccess,
    ExplicitFailure,
    Automatic,
    Force,
    Preview,
}

struct FixtureTools {
    owned_root: PathBuf,
    bin: PathBuf,
    helper: PathBuf,
    config: PathBuf,
    log: PathBuf,
    node: PathBuf,
    path_value: String,
    wrappers: BTreeMap<String, PathBuf>,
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

fn runtime_name(runtime: ControlRuntime) -> &'static str {
    match runtime {
        ControlRuntime::Oracle => "oracle",
        ControlRuntime::Native => "native",
    }
}

fn resolve_node() -> PathBuf {
    let output = std::process::Command::new("node")
        .arg("-p")
        .arg("process.execPath")
        .output()
        .expect("resolve Node executable for the parity verifier");
    assert!(
        output.status.success(),
        "Node executable is required for the parity verifier"
    );
    let executable = String::from_utf8(output.stdout)
        .expect("Node executable path is UTF-8")
        .trim()
        .to_owned();
    let candidate = PathBuf::from(executable);
    assert!(candidate.is_file(), "resolved Node executable exists");
    let canonical = fs::canonicalize(&candidate).unwrap_or(candidate);
    #[cfg(windows)]
    let canonical = {
        let text = canonical
            .to_str()
            .expect("resolved Node executable path is UTF-8");
        if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else if let Some(local) = text.strip_prefix(r"\\?\") {
            PathBuf::from(local)
        } else {
            canonical
        }
    };
    canonical
}

fn resolve_git_directory() -> PathBuf {
    #[cfg(windows)]
    let output = std::process::Command::new("where.exe")
        .arg("git.exe")
        .output()
        .expect("resolve Git executable for the parity verifier");
    #[cfg(not(windows))]
    let output = std::process::Command::new("which")
        .arg("git")
        .output()
        .expect("resolve Git executable for the parity verifier");
    assert!(
        output.status.success(),
        "Git executable is required for the parity verifier"
    );
    let executable = String::from_utf8(output.stdout)
        .expect("Git executable path is UTF-8")
        .lines()
        .next()
        .expect("Git executable lookup returned a path")
        .trim()
        .to_owned();
    let candidate = PathBuf::from(executable);
    assert!(candidate.is_file(), "resolved Git executable exists");
    candidate
        .parent()
        .expect("resolved Git executable has a parent")
        .to_path_buf()
}

fn write_fake_config(path: &Path, exit_code: i32, stdout: &str, stderr: &str) {
    fs::write(
        path,
        serde_json::to_vec(&json!({
            "exitCode": exit_code,
            "stdout": stdout,
            "stderr": stderr,
        }))
        .expect("serialize owned fake-tool config"),
    )
    .unwrap_or_else(|error| panic!("write owned fake-tool config {}: {error}", path.display()));
}

impl FixtureTools {
    fn new(fixture: &DisposableFixture, exit_code: i32, stdout: &str, stderr: &str) -> Self {
        let owned_root = fs::canonicalize(
            fixture
                .cwd
                .parent()
                .expect("disposable origin has owned fixture parent"),
        )
        .expect("canonicalize owned fixture root");
        let invocation_root = fixture.cwd.parent().expect("ordinary owned fixture parent");
        let bin = invocation_root.join(format!("fake-package-managers-{}", Uuid::new_v4()));
        fs::create_dir(&bin).expect("create owned fake package-manager bin");
        let helper = invocation_root.join("sidequest-process-fake.cjs");
        let config = invocation_root.join("sidequest-process-config.json");
        let log = invocation_root.join("sidequest-process-log.jsonl");
        fs::write(&helper, FAKE_HELPER).expect("write owned fake package-manager helper");
        fs::write(&log, "").expect("create owned fake package-manager log");
        write_fake_config(&config, exit_code, stdout, stderr);
        let node = resolve_node();
        let mut wrappers = BTreeMap::new();

        for manager in MANAGERS {
            #[cfg(windows)]
            let wrapper = bin.join(format!("{manager}.cmd"));
            #[cfg(not(windows))]
            let wrapper = bin.join(manager);

            let node_text = node.to_str().expect("Node path is UTF-8");
            let helper_text = helper.to_str().expect("helper path is UTF-8");
            let config_text = config.to_str().expect("config path is UTF-8");
            let log_text = log.to_str().expect("log path is UTF-8");
            #[cfg(windows)]
            {
                assert!(
                    [node_text, helper_text, config_text, log_text]
                        .iter()
                        .all(|value| !value.contains('"'))
                        && [node_text, helper_text, config_text, log_text]
                            .iter()
                            .all(|value| !value.contains('%')),
                    "owned batch wrapper paths cannot contain quote or percent characters"
                );
                let contents = format!(
                    "@echo off\r\n\"{node_text}\" \"{helper_text}\" --manager {manager} --log \"{log_text}\" --config \"{config_text}\" -- %*\r\nexit /b %ERRORLEVEL%\r\n"
                );
                fs::write(&wrapper, contents).expect("write owned Windows fake wrapper");
            }
            #[cfg(not(windows))]
            {
                let contents = format!(
                    "#!/bin/sh\nexec {} {} --manager {} --log {} --config {} -- \"$@\"\n",
                    shell_quote(node_text),
                    shell_quote(helper_text),
                    manager,
                    shell_quote(log_text),
                    shell_quote(config_text),
                );
                fs::write(&wrapper, contents).expect("write owned fake wrapper");
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700))
                    .expect("make owned fake wrapper executable");
            }
            wrappers.insert(manager.to_owned(), wrapper);
        }

        let git_directory = resolve_git_directory();
        let path_value = {
            #[cfg(windows)]
            {
                format!(
                    "{};{}",
                    bin.to_string_lossy(),
                    git_directory.to_string_lossy()
                )
            }
            #[cfg(not(windows))]
            {
                format!(
                    "{}:{}",
                    bin.to_string_lossy(),
                    git_directory.to_string_lossy()
                )
            }
        };
        Self {
            owned_root,
            bin,
            helper,
            config,
            log,
            node,
            path_value,
            wrappers,
        }
    }

    fn set_result(&self, exit_code: i32, stdout: &str, stderr: &str) {
        write_fake_config(&self.config, exit_code, stdout, stderr);
    }

    fn reset_log(&self) {
        fs::write(&self.log, "").expect("reset owned fake-tool log after probes");
    }

    fn environment_overrides(&self, fixture: &DisposableFixture) -> BTreeMap<String, String> {
        BTreeMap::from([
            (
                "HOME".to_owned(),
                fixture.home.to_string_lossy().into_owned(),
            ),
            (
                "USERPROFILE".to_owned(),
                fixture.home.to_string_lossy().into_owned(),
            ),
            (
                "LOCALAPPDATA".to_owned(),
                fixture.home.to_string_lossy().into_owned(),
            ),
            (
                "GIT_CONFIG_GLOBAL".to_owned(),
                fixture
                    .home
                    .join("empty.gitconfig")
                    .to_string_lossy()
                    .into_owned(),
            ),
            (
                "GIT_CONFIG_SYSTEM".to_owned(),
                fixture
                    .home
                    .join("empty.gitconfig")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
            ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
            ("NODE_OPTIONS".to_owned(), "<removed>".to_owned()),
            ("NODE_PATH".to_owned(), "<removed>".to_owned()),
            ("PATH".to_owned(), self.path_value.clone()),
        ])
    }

    fn preflight(&self, fixture: &DisposableFixture, cwd: &Path) -> bool {
        let root = fs::canonicalize(&self.owned_root).expect("canonicalize fixture ownership root");
        let cwd = fs::canonicalize(cwd).expect("canonicalize command cwd");
        let bin = fs::canonicalize(&self.bin).expect("canonicalize owned fake bin");
        let helper = fs::canonicalize(&self.helper).expect("canonicalize owned fake helper");
        let config = fs::canonicalize(&self.config).expect("canonicalize owned fake config");
        let log = fs::canonicalize(&self.log).expect("canonicalize owned fake log");
        let fixture_root =
            fs::canonicalize(fixture.cwd.parent().expect("fixture origin has parent"))
                .expect("canonicalize fixture root");
        let wrappers_owned = self.wrappers.iter().all(|(manager, wrapper)| {
            let canonical = fs::canonicalize(wrapper).expect("canonicalize owned wrapper");
            canonical.starts_with(&bin)
                && canonical.starts_with(&root)
                && wrapper.is_file()
                && self.wrappers.contains_key(manager)
        });
        cwd.starts_with(&root)
            && fixture_root == root
            && bin.starts_with(&root)
            && helper.starts_with(&root)
            && config.starts_with(&root)
            && log.starts_with(&root)
            && wrappers_owned
    }

    fn probe(&self, fixture: &DisposableFixture) -> (ProbeEvidence, Vec<FakeInvocation>) {
        let ownership_preflight = self.preflight(fixture, &fixture.cwd);
        assert!(
            ownership_preflight,
            "owned cwd/wrapper/file preflight failed before fake-tool probes"
        );
        let environment_overrides = self.environment_overrides(fixture);
        let mut processes = Vec::new();
        for manager in MANAGERS {
            let wrapper = self
                .wrappers
                .get(manager)
                .expect("all named fake wrappers exist");
            let args = vec!["__owned_probe__".to_owned()];
            let output = invoke_wrapper(wrapper, &args, &fixture.cwd, self, fixture);
            processes.push(ToolProcessRecord {
                executable: wrapper.to_string_lossy().into_owned(),
                args,
                cwd: fixture.cwd.to_string_lossy().into_owned(),
                environment_overrides: environment_overrides.clone(),
                exit_code: output.status.code(),
                success: output.status.success(),
                stdout: String::from_utf8(output.stdout).expect("fake probe stdout is UTF-8"),
                stderr: String::from_utf8(output.stderr).expect("fake probe stderr is UTF-8"),
            });
        }
        let invocations = self.read_invocations();
        let expected = MANAGERS
            .iter()
            .map(|manager| FakeInvocation {
                manager: (*manager).to_owned(),
                argv: vec!["__owned_probe__".to_owned()],
                cwd: fixture.cwd.to_string_lossy().into_owned(),
                exit_code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
            .collect::<Vec<_>>();
        let qualified = ownership_preflight
            && processes.iter().all(|process| process.success)
            && invocations == expected;
        let wrapper_paths = self
            .wrappers
            .iter()
            .map(|(manager, path)| (manager.clone(), path.to_string_lossy().into_owned()))
            .collect();
        let evidence = ProbeEvidence {
            owned_root: self.owned_root.to_string_lossy().into_owned(),
            bin: self.bin.to_string_lossy().into_owned(),
            helper: self.helper.to_string_lossy().into_owned(),
            config: self.config.to_string_lossy().into_owned(),
            log: self.log.to_string_lossy().into_owned(),
            wrappers: wrapper_paths,
            ownership_preflight,
            processes,
            invocations: invocations.clone(),
            qualified,
        };
        self.reset_log();
        (evidence, invocations)
    }

    fn read_invocations(&self) -> Vec<FakeInvocation> {
        let content = fs::read_to_string(&self.log).expect("read owned fake-tool log");
        content
            .lines()
            .map(|line| serde_json::from_str(line).expect("parse owned fake-tool invocation"))
            .collect()
    }
}

#[cfg(not(windows))]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(windows)]
fn invoke_wrapper(
    wrapper: &Path,
    args: &[String],
    cwd: &Path,
    tools: &FixtureTools,
    fixture: &DisposableFixture,
) -> Output {
    use std::os::windows::process::CommandExt;

    assert!(args.iter().all(|argument| !argument.contains('"')));
    let command_line = format!(
        "\"{}\" {}",
        wrapper.to_str().expect("wrapper path is UTF-8"),
        args.join(" ")
    );
    let mut command = Command::new("cmd.exe");
    command_with_isolation(&mut command, cwd, tools, fixture)
        .args(["/d", "/s", "/c"])
        .raw_arg(format!("\"{command_line}\""))
        .output()
        .expect("invoke owned Windows fake package-manager wrapper")
}

#[cfg(not(windows))]
fn invoke_wrapper(
    wrapper: &Path,
    args: &[String],
    cwd: &Path,
    tools: &FixtureTools,
    fixture: &DisposableFixture,
) -> Output {
    command_with_isolation(Command::new(wrapper), cwd, tools, fixture)
        .args(args)
        .output()
        .expect("invoke owned fake package-manager wrapper")
}

fn command_with_isolation<'a>(
    command: &'a mut Command,
    cwd: &Path,
    tools: &FixtureTools,
    fixture: &DisposableFixture,
) -> &'a mut Command {
    command
        .current_dir(cwd)
        .env("HOME", &fixture.home)
        .env("USERPROFILE", &fixture.home)
        .env("LOCALAPPDATA", &fixture.home)
        .env("GIT_CONFIG_GLOBAL", fixture.home.join("empty.gitconfig"))
        .env("GIT_CONFIG_SYSTEM", fixture.home.join("empty.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PATH", &tools.path_value)
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
}

fn public_command(
    fixture: &DisposableFixture,
    tools: &FixtureTools,
    runtime: ControlRuntime,
    label: &'static str,
    public_args: &[&str],
    cwd: &Path,
    oracle: &VerifiedOracle,
) -> CommandRecord {
    assert!(
        tools.preflight(fixture, cwd),
        "owned cwd/wrapper/file preflight failed before public invocation"
    );
    let canonical_cwd = fs::canonicalize(cwd).expect("canonicalize public command cwd");
    let owned_root = fs::canonicalize(&tools.owned_root).expect("canonicalize owned root");
    assert!(
        canonical_cwd.starts_with(owned_root),
        "public cwd is not owned"
    );
    let args = match runtime {
        ControlRuntime::Native => std::iter::once("--home".to_owned())
            .chain(std::iter::once(fixture.home.to_string_lossy().into_owned()))
            .chain(public_args.iter().map(|arg| (*arg).to_owned()))
            .collect(),
        ControlRuntime::Oracle => std::iter::once(
            oracle
                .entrypoint
                .to_str()
                .expect("oracle entrypoint is UTF-8")
                .to_owned(),
        )
        .chain(public_args.iter().map(|arg| (*arg).to_owned()))
        .collect(),
    };
    let executable = match runtime {
        ControlRuntime::Native => PathBuf::from(env!("CARGO_BIN_EXE_sd")),
        ControlRuntime::Oracle => tools.node.clone(),
    };
    let environment_overrides = tools.environment_overrides(fixture);
    let mut process = Command::new(&executable);
    process
        .current_dir(cwd)
        .env("HOME", &fixture.home)
        .env("USERPROFILE", &fixture.home)
        .env("LOCALAPPDATA", &fixture.home)
        .env("GIT_CONFIG_GLOBAL", fixture.home.join("empty.gitconfig"))
        .env("GIT_CONFIG_SYSTEM", fixture.home.join("empty.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PATH", &tools.path_value)
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .args(&args);
    let output = process.output().unwrap_or_else(|error| {
        panic!(
            "invoke {} public command {label}: {error}",
            runtime_name(runtime)
        )
    });
    CommandRecord {
        runtime: runtime_name(runtime),
        command: label,
        executable: executable.to_string_lossy().into_owned(),
        args,
        cwd: cwd.to_str().expect("public cwd is UTF-8").to_owned(),
        environment_overrides,
        exit_code: output.status.code(),
        success: output.status.success(),
        stdout: String::from_utf8(output.stdout).expect("public CLI stdout is UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("public CLI stderr is UTF-8"),
    }
}

fn environment_isolated(
    record: &CommandRecord,
    fixture: &DisposableFixture,
    tools: &FixtureTools,
    expected_cwd: &Path,
) -> bool {
    let overrides = &record.environment_overrides;
    let home = fixture.home.to_string_lossy().into_owned();
    let empty_config = fixture
        .home
        .join("empty.gitconfig")
        .to_string_lossy()
        .into_owned();
    let expected_cwd = expected_cwd.to_string_lossy();
    let expected_path = tools.path_value.clone();
    record.cwd == expected_cwd.as_ref()
        && overrides.get("HOME").map(String::as_str) == Some(home.as_str())
        && overrides.get("USERPROFILE").map(String::as_str) == Some(home.as_str())
        && overrides.get("LOCALAPPDATA").map(String::as_str) == Some(home.as_str())
        && overrides.get("GIT_CONFIG_GLOBAL").map(String::as_str) == Some(empty_config.as_str())
        && overrides.get("GIT_CONFIG_SYSTEM").map(String::as_str) == Some(empty_config.as_str())
        && overrides.get("GIT_CONFIG_NOSYSTEM").map(String::as_str) == Some("1")
        && overrides.get("GIT_TERMINAL_PROMPT").map(String::as_str) == Some("0")
        && overrides.get("NODE_OPTIONS").map(String::as_str) == Some("<removed>")
        && overrides.get("NODE_PATH").map(String::as_str) == Some("<removed>")
        && overrides.get("PATH").map(String::as_str) == Some(expected_path.as_str())
}

fn seed_project_files(fixture: &DisposableFixture, files: &[(&str, &str)]) {
    if files.is_empty() {
        return;
    }
    let root = fs::canonicalize(&fixture.cwd).expect("canonicalize project seed cwd");
    let owned_root = fs::canonicalize(
        fixture
            .cwd
            .parent()
            .expect("project seed cwd has owned parent"),
    )
    .expect("canonicalize project seed owner");
    assert!(
        root.starts_with(owned_root),
        "project seed cwd is not owned"
    );
    for (name, contents) in files {
        let relative = Path::new(name);
        assert!(
            !relative.is_absolute()
                && relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))),
            "project seed path is confined to the fixture root"
        );
        fs::write(root.join(relative), contents).expect("write owned tracked project input");
    }

    let repository = Repository::open(&fixture.cwd).expect("open owned Git2 project seed");
    let mut index = repository.index().expect("open owned project index");
    for (name, _) in files {
        index
            .add_path(Path::new(name))
            .expect("track owned project input natively");
    }
    index.write().expect("write owned project index");
    let tree_id = index.write_tree().expect("write owned project tree");
    let tree = repository
        .find_tree(tree_id)
        .expect("load owned project seed tree");
    let parent = repository
        .head()
        .expect("read owned project seed HEAD")
        .peel_to_commit()
        .expect("read owned project seed parent");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(1_700_000_002, 0),
    )
    .expect("construct deterministic owned project signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "tracked process fixture files",
            &tree,
            &[&parent],
        )
        .expect("commit owned process fixture files natively");
}

fn bootstrap_files(name: &str) -> Vec<(&'static str, &'static str)> {
    match name {
        "bootstrap-package-json-auto" => vec![(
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
        "bootstrap-install-nonzero" => vec![(
            "package.json",
            "{\"name\":\"owned-process-project\",\"version\":\"1.0.0\"}\n",
        )],
        "bootstrap-rush-manual" => vec![("rush.json", "{\"rushVersion\":\"5.0.0\"}\n")],
        _ => Vec::new(),
    }
}

fn finish_files(kind: FinishKind) -> Vec<(&'static str, &'static str)> {
    if kind == FinishKind::Automatic {
        vec![(
            "package.json",
            "{\"name\":\"owned-finish-project\",\"version\":\"1.0.0\",\"scripts\":{\"test\":\"owned-test-script\"}}\n",
        )]
    } else {
        Vec::new()
    }
}

fn parse_envelope(stdout: &str) -> Result<Value, String> {
    serde_json::from_str(stdout).map_err(|error| format!("invalid JSON envelope: {error}"))
}

fn data_record(envelope: &Value) -> Result<Value, String> {
    let data = envelope
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "public JSON envelope has no data array".to_owned())?;
    if data.len() != 1 {
        return Err(format!(
            "expected exactly one public data record, got {}",
            data.len()
        ));
    }
    data.first()
        .cloned()
        .ok_or_else(|| "public data array was empty".to_owned())
}

fn child_path_from_data(data: &Value, cwd: &Path, sidequests_root: &Path) -> Option<PathBuf> {
    let raw = data.get("path")?.as_str()?;
    let candidate = PathBuf::from(raw);
    let candidate = if candidate.is_absolute() {
        candidate
    } else {
        cwd.join(candidate)
    };
    let canonical = fs::canonicalize(&candidate).ok()?;
    let canonical_root = fs::canonicalize(sidequests_root).ok()?;
    let text = candidate.to_str()?;
    let operand = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(drive) = text.strip_prefix(r"\\?\") {
        PathBuf::from(drive)
    } else {
        candidate
    };
    (canonical != canonical_root && canonical.starts_with(canonical_root)).then_some(operand)
}

fn read_registry(fixture: &DisposableFixture) -> Result<Option<Value>, String> {
    let path = fixture.registry_path();
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("invalid disposable registry JSON: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("read disposable registry: {error}")),
    }
}

fn read_registry_bytes(fixture: &DisposableFixture) -> Option<Vec<u8>> {
    fs::read(fixture.registry_path()).ok()
}

fn capture_tree(path: &Path) -> TreeSnapshot {
    if !path.exists() {
        return TreeSnapshot {
            present: false,
            files: BTreeMap::new(),
        };
    }
    let root = fs::canonicalize(path).expect("canonicalize owned tree snapshot root");
    let mut files = BTreeMap::new();
    fn visit(root: &Path, directory: &Path, files: &mut BTreeMap<String, TreeFile>) {
        for entry in fs::read_dir(directory).expect("enumerate owned tree snapshot") {
            let entry = entry.expect("read owned tree snapshot entry");
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("tree snapshot entry is inside root")
                .to_string_lossy()
                .replace('\\', "/");
            let metadata = fs::symlink_metadata(&path).expect("inspect owned tree entry");
            if metadata.file_type().is_symlink() {
                let target = fs::read_link(&path)
                    .expect("read owned tree symlink")
                    .to_string_lossy()
                    .into_owned();
                let bytes = target.as_bytes();
                files.insert(
                    relative,
                    TreeFile {
                        byte_count: bytes.len(),
                        sha256: sha256(bytes),
                        content: None,
                        symlink_target: Some(target),
                    },
                );
            } else if metadata.is_dir() {
                visit(root, &path, files);
            } else {
                let bytes = fs::read(&path).expect("read owned tree file");
                files.insert(
                    relative,
                    TreeFile {
                        byte_count: bytes.len(),
                        sha256: sha256(&bytes),
                        content: String::from_utf8(bytes).ok(),
                        symlink_target: None,
                    },
                );
            }
        }
    }
    visit(&root, &root, &mut files);
    TreeSnapshot {
        present: true,
        files,
    }
}

fn tree_contract(
    snapshot: &TreeSnapshot,
    owned_root: &Path,
    oid_roles: &[(String, String)],
) -> Value {
    let files = snapshot
        .files
        .iter()
        .map(|(path, file)| {
            let mut value = if let Some(content) = &file.content {
                json!({"content": normalize_text(content, owned_root, oid_roles)})
            } else {
                json!({"byteCount": file.byte_count, "sha256": file.sha256})
            };
            if let Some(target) = &file.symlink_target {
                value["symlinkTarget"] =
                    Value::String(normalize_text(target, owned_root, oid_roles));
            }
            (path.clone(), value)
        })
        .collect::<Map<String, Value>>();
    json!({"present": snapshot.present, "files": files})
}

fn normalize_text(text: &str, owned_root: &Path, oid_roles: &[(String, String)]) -> String {
    let mut output = text.to_owned();
    if let Some(root) = owned_root.to_str() {
        let ordinary = if let Some(unc) = root.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{unc}")
        } else {
            root.strip_prefix(r"\\?\").unwrap_or(root).to_owned()
        };
        for alias in [root, ordinary.as_str()] {
            output = output.replace(alias, "<owned-root>");
            output = output.replace(&alias.replace('\\', "/"), "<owned-root>");
        }
    }
    for (oid, role) in oid_roles {
        if !oid.is_empty() {
            output = output.replace(oid, role);
        }
    }
    output
}

fn normalize_value(value: &mut Value, owned_root: &Path, oid_roles: &[(String, String)]) {
    match value {
        Value::String(text) => {
            *text = normalize_text(text, owned_root, oid_roles);
        }
        Value::Array(values) => {
            for value in values {
                normalize_value(value, owned_root, oid_roles);
            }
        }
        Value::Object(values) => {
            for value in values.values_mut() {
                normalize_value(value, owned_root, oid_roles);
            }
        }
        _ => {}
    }
}

fn oid_roles(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    child_before: Option<&str>,
    child_after: Option<&str>,
) -> Vec<(String, String)> {
    let mut roles = BTreeMap::new();
    if let Some(oid) = before.refs.get("refs/heads/main").and_then(Option::as_ref) {
        roles.insert(oid.clone(), "<origin-main-before>".to_owned());
    }
    if let Some(oid) = child_before {
        roles
            .entry(oid.to_owned())
            .or_insert_with(|| "<child-head-before>".to_owned());
    }
    if let Some(oid) = after.refs.get("refs/heads/main").and_then(Option::as_ref) {
        roles
            .entry(oid.clone())
            .or_insert_with(|| "<origin-main-after>".to_owned());
    }
    if let Some(oid) = child_after {
        roles
            .entry(oid.to_owned())
            .or_insert_with(|| "<child-head-after>".to_owned());
    }
    roles.into_iter().collect()
}

fn normalize_registry(
    registry: &Result<Option<Value>, String>,
    owned_root: &Path,
    oid_roles: &[(String, String)],
) -> Value {
    match registry {
        Ok(Some(value)) => {
            let mut value = value.clone();
            normalize_value(&mut value, owned_root, oid_roles);
            value
        }
        Ok(None) => Value::Null,
        Err(error) => json!({"projectionError": error}),
    }
}

fn origin_contract(
    snapshot: &OriginSnapshot,
    registry: &Result<Option<Value>, String>,
    owned_root: &Path,
    oid_roles: &[(String, String)],
) -> Value {
    let mut value = serde_json::to_value(snapshot).expect("serialize owned origin snapshot");
    normalize_value(&mut value, owned_root, oid_roles);
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "registry".to_owned(),
            normalize_registry(registry, owned_root, oid_roles),
        );
    }
    value
}

fn expected_fake_invocations(
    manager: &str,
    args: &[&str],
    cwd: &Path,
    exit_code: i32,
    stdout: &str,
    stderr: &str,
) -> Vec<FakeInvocation> {
    vec![FakeInvocation {
        manager: manager.to_owned(),
        argv: args.iter().map(|arg| (*arg).to_owned()).collect(),
        cwd: cwd.to_string_lossy().into_owned(),
        exit_code,
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
    }]
}

fn source_files(snapshot: &OriginSnapshot) -> BTreeMap<String, FileState> {
    snapshot
        .worktree
        .iter()
        .filter(|(path, _)| !path.starts_with(".sd/") && path.as_str() != ".sd")
        .map(|(path, state)| (path.clone(), state.clone()))
        .collect()
}

fn origin_core_preserved(before: &OriginSnapshot, after: &OriginSnapshot) -> bool {
    before.head == after.head
        && before.refs == after.refs
        && before.index == after.index
        && source_files(before) == source_files(after)
}

fn origin_start_preserved(
    before: &OriginSnapshot,
    after: &OriginSnapshot,
    runtime: ControlRuntime,
) -> bool {
    let mut expected_refs = before.refs.clone();
    expected_refs.insert(
        format!("refs/sd/streams/{SIDEQUEST_NAME}"),
        before
            .refs
            .get("refs/heads/main")
            .expect("owned main tip")
            .clone(),
    );
    if matches!(runtime, ControlRuntime::Native) {
        expected_refs.insert(
            format!("refs/heads/{SIDEQUEST_NAME}"),
            before
                .refs
                .get("refs/heads/main")
                .expect("owned main tip")
                .clone(),
        );
    }
    before.head == after.head
        && expected_refs == after.refs
        && before.index == after.index
        && source_files(before) == source_files(after)
}

fn command_isolation_problems(
    records: &[CommandRecord],
    fixture: &DisposableFixture,
    tools: &FixtureTools,
) -> Vec<String> {
    records
        .iter()
        .filter(|record| !environment_isolated(record, fixture, tools, Path::new(&record.cwd)))
        .map(|record| format!("environment isolation failed for {}", record.command))
        .collect()
}

fn bootstrap_fields(data: &Value) -> Value {
    let Some(object) = data.as_object() else {
        return Value::Null;
    };
    let fields = object
        .iter()
        .filter(|(key, _)| key.starts_with("bootstrap"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Map<String, Value>>();
    Value::Object(fields)
}

fn assert_bootstrap_reference(
    spec: BootstrapSpec,
    data: Option<&Value>,
    expected_child: Option<&Path>,
    fixture: &DisposableFixture,
    registry: &Result<Option<Value>, String>,
    logs: &[FakeInvocation],
    child_files: Option<&TreeSnapshot>,
) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(data) = data else {
        return vec!["frozen public start data did not project".to_owned()];
    };
    if data.get("bootstrapStatus").and_then(Value::as_str) != Some(spec.expected_status) {
        problems.push(format!(
            "frozen bootstrapStatus was {:?}, expected {:?}",
            data.get("bootstrapStatus"),
            spec.expected_status
        ));
    }
    for (field, expected) in [
        ("bootstrapReason", spec.expected_reason),
        ("bootstrapManager", spec.expected_manager),
        ("bootstrapCommand", spec.expected_command),
        ("bootstrapHint", spec.expected_hint),
    ] {
        if let Some(expected) = expected {
            if data.get(field).and_then(Value::as_str) != Some(expected) {
                problems.push(format!(
                    "frozen {field} was {:?}, expected {:?}",
                    data.get(field),
                    expected
                ));
            }
        }
    }
    if let Some(child) = expected_child {
        match registry {
            Ok(Some(registry)) => {
                if !json_contains_canonical_path(registry, &fixture.cwd)
                    || !json_contains_canonical_path(registry, child)
                {
                    problems
                        .push("frozen registry did not retain owned origin and child".to_owned());
                }
            }
            Ok(None) => problems.push("frozen sidequest registry was not created".to_owned()),
            Err(error) => problems.push(format!("frozen registry projection failed: {error}")),
        }
    } else {
        problems.push("frozen public start did not report an owned child".to_owned());
    }
    if let Some(child_files) = child_files {
        if !child_files.present {
            problems.push("frozen child directory was not retained".to_owned());
        }
        for file in bootstrap_files(spec.name) {
            if !child_files.files.contains_key(file.0) {
                problems.push(format!(
                    "frozen child omitted tracked project file {}",
                    file.0
                ));
            }
        }
    }
    let expected_logs = match spec.name {
        "bootstrap-package-json-auto" => expected_fake_invocations(
            "npm",
            &["install", "--no-audit", "--no-fund"],
            expected_child.unwrap_or(&fixture.cwd),
            0,
            spec.fake_stdout,
            spec.fake_stderr,
        ),
        "bootstrap-lockfile-install" => expected_fake_invocations(
            "npm",
            &["ci", "--no-audit", "--no-fund"],
            expected_child.unwrap_or(&fixture.cwd),
            0,
            spec.fake_stdout,
            spec.fake_stderr,
        ),
        "bootstrap-install-nonzero" => expected_fake_invocations(
            "npm",
            &["install", "--no-audit", "--no-fund"],
            expected_child.unwrap_or(&fixture.cwd),
            23,
            spec.fake_stdout,
            spec.fake_stderr,
        ),
        _ => Vec::new(),
    };
    if logs != expected_logs {
        problems.push(format!(
            "frozen fake process log was {logs:?}, expected {expected_logs:?}"
        ));
    }
    problems
}

fn tree_delta(before: &TreeSnapshot, after: &TreeSnapshot) -> Value {
    let before_paths = before.files.keys().cloned().collect::<BTreeSet<_>>();
    let after_paths = after.files.keys().cloned().collect::<BTreeSet<_>>();
    let added = after_paths
        .difference(&before_paths)
        .cloned()
        .collect::<Vec<_>>();
    let removed = before_paths
        .difference(&after_paths)
        .cloned()
        .collect::<Vec<_>>();
    let changed = before_paths
        .intersection(&after_paths)
        .filter(|path| before.files.get(*path) != after.files.get(*path))
        .cloned()
        .collect::<Vec<_>>();
    json!({"added": added, "removed": removed, "changed": changed})
}

fn print_evidence(evidence: &Value) {
    println!(
        "SIDEQUEST_PROCESS_EVIDENCE={}",
        serde_json::to_string(evidence).expect("serialize process evidence")
    );
}

fn run_bootstrap_case(
    runtime: ControlRuntime,
    spec: BootstrapSpec,
    oracle: &VerifiedOracle,
) -> CaseResult {
    let mut fixture = DisposableFixture::new(true);
    let project_files = bootstrap_files(spec.name);
    seed_project_files(&fixture, &project_files);
    let tools = FixtureTools::new(&fixture, 0, "", "");
    let (probe, _probe_log) = tools.probe(&fixture);
    if !probe.qualified {
        let cleanup = fixture.cleanup();
        print_evidence(&json!({"scenario": spec.name, "probe": probe, "cleanup": cleanup}));
        assert!(cleanup.is_ok(), "owned fixture cleanup after failed probe");
        panic!("owned fake-tool probe must qualify before public bootstrap");
    }
    tools.set_result(spec.fake_exit, spec.fake_stdout, spec.fake_stderr);
    tools.reset_log();

    let version = public_command(
        &fixture,
        &tools,
        runtime,
        "version",
        &["-V"],
        &fixture.cwd,
        oracle,
    );
    let init = public_command(
        &fixture,
        &tools,
        runtime,
        "init",
        &["init"],
        &fixture.cwd,
        oracle,
    );
    let before = fixture.snapshot_origin();
    let home_before = capture_tree(&fixture.home);
    let start = public_command(
        &fixture,
        &tools,
        runtime,
        "sidequest start process bootstrap",
        &["sidequest", "start", SIDEQUEST_NAME, "-s", spec.mode],
        &fixture.cwd,
        oracle,
    );
    let after = fixture.snapshot_origin();
    let home_after = capture_tree(&fixture.home);
    let start_envelope = parse_envelope(&start.stdout);
    if let Err(error) = &start_envelope {
        panic!(
            "{} {} start envelope failed: {error}; start={:?}",
            runtime_name(runtime),
            spec.name,
            start
        );
    }
    let start_data = start_envelope
        .as_ref()
        .ok()
        .and_then(|envelope| data_record(envelope).ok());
    let sidequests_root = fixture.home.join(".sd").join("sidequests");
    let child = start_data
        .as_ref()
        .and_then(|data| child_path_from_data(data, &fixture.cwd, &sidequests_root));
    let child_snapshot = child.as_ref().map(|path| capture_tree(path));
    let registry = read_registry(&fixture);
    let fake_log = tools.read_invocations();
    let mut problems = Vec::new();
    if !probe.qualified {
        problems.push("owned fake-tool probe did not qualify".to_owned());
    }
    if !version.success
        || !version.stdout.contains(match runtime {
            ControlRuntime::Oracle => "0.50.4",
            ControlRuntime::Native => env!("CARGO_PKG_VERSION"),
        })
    {
        problems.push(format!(
            "{} version control failed: {version:?}",
            runtime_name(runtime)
        ));
    }
    if !init.success {
        problems.push(format!(
            "{} init control failed: {init:?}",
            runtime_name(runtime)
        ));
    }
    problems.extend(command_isolation_problems(
        &[version.clone(), init.clone(), start.clone()],
        &fixture,
        &tools,
    ));
    if matches!(runtime, ControlRuntime::Oracle) {
        if !start.success {
            problems.push(format!("frozen public start failed: {start:?}"));
        }
        if let Ok(envelope) = &start_envelope {
            if let Err(error) = data_record(envelope) {
                problems.push(format!("frozen start data projection failed: {error}"));
            }
        } else if let Err(error) = &start_envelope {
            problems.push(format!("frozen start envelope failed: {error}"));
        }
        problems.extend(assert_bootstrap_reference(
            spec,
            start_data.as_ref(),
            child.as_deref(),
            &fixture,
            &registry,
            &fake_log,
            child_snapshot.as_ref(),
        ));
    }
    if !origin_start_preserved(&before, &after, runtime) {
        problems.push("start changed protected origin HEAD/refs/index/source files".to_owned());
    }
    let owns_child = child.as_ref().is_some_and(|path| {
        fs::canonicalize(path).is_ok_and(|canonical| canonical.starts_with(&tools.owned_root))
    });
    if child.is_some() && !owns_child {
        problems.push("reported child path was not owned".to_owned());
    }
    let roles = oid_roles(&before, &after, None, None);
    let mut normalized_envelope = start_envelope
        .clone()
        .unwrap_or_else(|error| json!({"parseError": error}));
    normalize_value(&mut normalized_envelope, &tools.owned_root, &roles);
    let contract = json!({
        "startSuccess": start.success,
        "startExitCode": start.exit_code,
        "startData": start_data.as_ref().map(|data| {
            let mut value = data.clone();
            normalize_value(&mut value, &tools.owned_root, &roles);
            value
        }),
        "bootstrapFields": start_data.as_ref().map(bootstrap_fields),
        "publicEnvelope": stable_finish_envelope(&normalized_envelope, &tools.owned_root, &roles),
        "fakeInvocations": fake_log.iter().map(|invocation| {
            let mut value = serde_json::to_value(invocation).expect("serialize fake invocation");
            normalize_value(&mut value, &tools.owned_root, &roles);
            value
        }).collect::<Vec<_>>(),
        "before": origin_contract(&before, &read_registry(&fixture), &tools.owned_root, &roles),
        "after": origin_contract(&after, &registry, &tools.owned_root, &roles),
        "homeBefore": tree_contract(&home_before, &tools.owned_root, &roles),
        "homeAfter": tree_contract(&home_after, &tools.owned_root, &roles),
        "child": child_snapshot.as_ref().map(|snapshot| tree_contract(snapshot, &tools.owned_root, &roles)),
        "childPresent": child_snapshot.as_ref().is_some_and(|snapshot| snapshot.present),
        "childSource": child_snapshot.as_ref().map(child_source_contract),
    });
    let cleanup = fixture.cleanup();
    if cleanup.is_err() {
        problems.push(format!("owned fixture cleanup failed: {cleanup:?}"));
    }
    let evidence = json!({
        "runtime": runtime_name(runtime),
        "scenario": spec.name,
        "version": version,
        "init": init,
        "start": start,
        "startEnvelope": start_envelope,
        "startData": start_data,
        "bootstrapFields": start_data.as_ref().map(bootstrap_fields),
        "originBefore": before,
        "originAfter": after,
        "homeBefore": home_before,
        "homeAfter": home_after,
        "homeDelta": tree_delta(&home_before, &home_after),
        "registry": registry,
        "child": child,
        "childSnapshot": child_snapshot,
        "fakeInvocations": fake_log,
        "probe": probe,
        "fixtureCleanup": cleanup,
        "problems": problems,
        "contract": contract,
    });
    print_evidence(&evidence);
    CaseResult {
        scenario: spec.name.to_owned(),
        runtime: runtime_name(runtime),
        contract,
        qualified: problems.is_empty(),
        problems,
    }
}

fn finish_check_object(value: &Value) -> Option<&Value> {
    match value {
        Value::Object(object) => {
            if let Some(check) = object.get("finishCheck") {
                if check.is_object() {
                    return Some(check);
                }
            }
            object.values().find_map(finish_check_object)
        }
        Value::Array(values) => values.iter().find_map(finish_check_object),
        _ => None,
    }
}

fn has_key_value(value: &Value, key: &str, expected: &str) -> bool {
    match value {
        Value::Object(object) => {
            object.get(key).and_then(Value::as_str) == Some(expected)
                || object
                    .values()
                    .any(|value| has_key_value(value, key, expected))
        }
        Value::Array(values) => values
            .iter()
            .any(|value| has_key_value(value, key, expected)),
        _ => false,
    }
}

fn has_bypassed_finish_check(value: &Value) -> bool {
    match value {
        Value::Object(object) => {
            object
                .get("finishCheck")
                .is_some_and(|check| check.get("bypassed").and_then(Value::as_bool) == Some(true))
                || object.values().any(has_bypassed_finish_check)
        }
        Value::Array(values) => values.iter().any(has_bypassed_finish_check),
        _ => false,
    }
}

fn pending_state(child: &Path) -> Result<Value, String> {
    let repository = Repository::open(child)
        .map_err(|error| format!("open owned child for pending-state projection: {error}"))?;
    let statuses = repository
        .statuses(None)
        .map_err(|error| format!("read owned child pending state: {error}"))?;
    let mut entries = statuses
        .iter()
        .map(|entry| {
            (
                entry.path().unwrap_or("<unknown>").to_owned(),
                entry.status().bits(),
            )
        })
        .collect::<Vec<_>>();
    entries.sort();
    Ok(json!({"entries": entries}))
}

fn child_head(child: &Path) -> Option<String> {
    Repository::open(child)
        .ok()?
        .head()
        .ok()?
        .target()
        .map(|oid| oid.to_string())
}

fn profile_for_finish(check: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "version": 1,
        "grits": {"enabled": "false"},
        "sidequest": {"finishCheck": check},
    }))
    .expect("serialize owned finish profile")
}

fn stable_finish_envelope(
    envelope: &Value,
    owned_root: &Path,
    roles: &[(String, String)],
) -> Value {
    let mut value = envelope.clone();
    normalize_value(&mut value, owned_root, roles);
    assert!(
        value["timingMs"]
            .as_f64()
            .is_some_and(|duration| duration >= 0.0),
        "public process timing must be a nonnegative measurement: timingMs={}, envelope={}",
        value["timingMs"],
        value
    );
    value["timingMs"] = json!("<measured-timing>");
    fn remove_duration(value: &mut Value) {
        match value {
            Value::Object(object) => {
                if let Some(duration) = object.get_mut("durationMs") {
                    assert!(
                        duration.as_f64().is_some_and(|value| value >= 0.0),
                        "process duration must be a nonnegative measurement"
                    );
                    *duration = json!("<measured-duration>");
                }
                for value in object.values_mut() {
                    remove_duration(value);
                }
            }
            Value::Array(values) => {
                for value in values {
                    remove_duration(value);
                }
            }
            _ => {}
        }
    }
    remove_duration(&mut value);
    value
}

fn run_finish_case(
    runtime: ControlRuntime,
    spec: FinishSpec,
    oracle: &VerifiedOracle,
) -> CaseResult {
    let mut fixture = DisposableFixture::new(true);
    seed_project_files(&fixture, &finish_files(spec.kind));
    let tools = FixtureTools::new(&fixture, 0, "", "");
    let (probe, _probe_log) = tools.probe(&fixture);
    if !probe.qualified {
        let cleanup = fixture.cleanup();
        print_evidence(&json!({"scenario": spec.name, "probe": probe, "cleanup": cleanup}));
        assert!(cleanup.is_ok(), "owned fixture cleanup after failed probe");
        panic!("owned fake-tool probe must qualify before public finish");
    }
    tools.set_result(0, "", "");
    tools.reset_log();
    let version = public_command(
        &fixture,
        &tools,
        runtime,
        "version",
        &["-V"],
        &fixture.cwd,
        oracle,
    );
    let init = public_command(
        &fixture,
        &tools,
        runtime,
        "init",
        &["init"],
        &fixture.cwd,
        oracle,
    );
    let start = public_command(
        &fixture,
        &tools,
        runtime,
        "sidequest start off",
        &["sidequest", "start", SIDEQUEST_NAME, "-s", "off"],
        &fixture.cwd,
        oracle,
    );
    let start_envelope = parse_envelope(&start.stdout);
    let start_data = start_envelope
        .as_ref()
        .ok()
        .and_then(|envelope| data_record(envelope).ok());
    let sidequests_root = fixture.home.join(".sd").join("sidequests");
    let child = start_data
        .as_ref()
        .and_then(|data| child_path_from_data(data, &fixture.cwd, &sidequests_root));
    let start_registry = read_registry(&fixture);
    let mut problems = Vec::new();
    if !probe.qualified {
        problems.push("owned fake-tool probe did not qualify".to_owned());
    }
    if !version.success
        || !version.stdout.contains(match runtime {
            ControlRuntime::Oracle => "0.50.4",
            ControlRuntime::Native => env!("CARGO_PKG_VERSION"),
        })
    {
        problems.push(format!(
            "{} version control failed: {version:?}",
            runtime_name(runtime)
        ));
    }
    if !init.success {
        problems.push(format!(
            "{} init control failed: {init:?}",
            runtime_name(runtime)
        ));
    }
    if !start.success {
        problems.push(format!(
            "{} sidequest start setup failed: {start:?}",
            runtime_name(runtime)
        ));
    }
    if let Some(child) = &child {
        if !fs::canonicalize(child).is_ok_and(|path| path.starts_with(&tools.owned_root)) {
            problems.push("start reported a child outside the owned fixture".to_owned());
        }
    } else {
        problems.push("start did not project an owned child path".to_owned());
    }
    if matches!(runtime, ControlRuntime::Oracle) {
        if start_data
            .as_ref()
            .and_then(|data| data.get("bootstrapStatus"))
            .and_then(Value::as_str)
            != Some("skipped")
        {
            problems.push("frozen setup-off start did not report skipped bootstrap".to_owned());
        }
        if start_data
            .as_ref()
            .and_then(|data| data.get("bootstrapReason"))
            .and_then(Value::as_str)
            != Some("sidequest.setup is off")
        {
            problems.push("frozen setup-off reason did not qualify".to_owned());
        }
        if !tools.read_invocations().is_empty() {
            problems.push("frozen setup-off start invoked a package manager".to_owned());
        }
        if let (Some(child), Ok(Some(registry))) = (&child, &start_registry) {
            if !json_contains_canonical_path(registry, &fixture.cwd)
                || !json_contains_canonical_path(registry, child)
            {
                problems
                    .push("frozen start registry did not prove owned origin and child".to_owned());
            }
        } else {
            problems.push("frozen start registry was unavailable".to_owned());
        }
    }
    let Some(child) = child else {
        let cleanup = fixture.cleanup();
        problems.push("finish case could not continue without an owned child".to_owned());
        let contract = json!({"setupFailed": true});
        let evidence = json!({
            "runtime": runtime_name(runtime), "scenario": spec.name, "version": version,
            "init": init, "start": start, "startEnvelope": start_envelope,
            "startData": start_data, "startRegistry": start_registry, "probe": probe,
            "fixtureCleanup": cleanup, "problems": problems, "contract": contract,
        });
        print_evidence(&evidence);
        return CaseResult {
            scenario: spec.name.to_owned(),
            runtime: runtime_name(runtime),
            contract,
            qualified: false,
            problems,
        };
    };

    let profile = profile_for_finish(spec.check);
    fs::write(fixture.profile_path(), &profile).expect("write owned finish-check profile");
    tools.set_result(spec.fake_exit, spec.fake_stdout, spec.fake_stderr);
    tools.reset_log();
    let before = fixture.snapshot_origin();
    let home_before = capture_tree(&fixture.home);
    let child_before = capture_tree(&child);
    let pending_before = pending_state(&child);
    let child_head_before = child_head(&child);
    let registry_before = read_registry(&fixture);
    let registry_bytes_before = read_registry_bytes(&fixture);
    let mut finish_args = vec!["sidequest", "finish", SIDEQUEST_NAME];
    match spec.kind {
        FinishKind::Force => finish_args.push("-f"),
        FinishKind::Preview => finish_args.push("-n"),
        _ => {}
    }
    let finish = public_command(
        &fixture,
        &tools,
        runtime,
        "sidequest finish process",
        &finish_args,
        &fixture.cwd,
        oracle,
    );
    let after = fixture.snapshot_origin();
    let home_after = capture_tree(&fixture.home);
    let child_after = capture_tree(&child);
    let pending_after = if child.exists() {
        pending_state(&child)
    } else {
        Err("child directory was pruned".to_owned())
    };
    let child_head_after = child_head(&child);
    let registry_after = read_registry(&fixture);
    let registry_bytes_after = read_registry_bytes(&fixture);
    let fake_log = tools.read_invocations();
    let finish_envelope = parse_envelope(&finish.stdout);
    let expected_log = match spec.kind {
        FinishKind::ExplicitSuccess | FinishKind::ExplicitFailure => expected_fake_invocations(
            "npm",
            &["--owned-check"],
            &child,
            spec.fake_exit,
            spec.fake_stdout,
            spec.fake_stderr,
        ),
        FinishKind::Automatic => expected_fake_invocations(
            "npm",
            &["run", "test"],
            &child,
            spec.fake_exit,
            spec.fake_stdout,
            spec.fake_stderr,
        ),
        FinishKind::Force | FinishKind::Preview => Vec::new(),
    };
    if matches!(runtime, ControlRuntime::Oracle) {
        if fake_log != expected_log {
            problems.push(format!(
                "frozen finish process log was {fake_log:?}, expected {expected_log:?}"
            ));
        }
        match spec.kind {
            FinishKind::ExplicitSuccess | FinishKind::Automatic => {
                if !finish.success {
                    problems.push(format!("frozen passing finish check refused: {finish:?}"));
                }
                if !has_key_value(
                    finish_envelope.as_ref().unwrap_or(&Value::Null),
                    "status",
                    "finished",
                ) {
                    problems
                        .push("frozen passing finish omitted finished receipt status".to_owned());
                }
            }
            FinishKind::ExplicitFailure => {
                if finish.success {
                    problems.push("frozen nonzero finish check did not refuse".to_owned());
                }
                let combined = format!("{} {}", finish.stdout, finish.stderr);
                if !combined.contains("owned finish check failed") {
                    problems.push("frozen refusal omitted owned fake-check diagnostic".to_owned());
                }
                if !origin_core_preserved(&before, &after) {
                    problems.push(
                        "frozen failed finish changed origin HEAD/refs/index/source".to_owned(),
                    );
                }
                if child_before != child_after
                    || pending_before.as_ref().ok() != pending_after.as_ref().ok()
                    || registry_bytes_before != registry_bytes_after
                {
                    problems.push(
                        "frozen failed finish did not retain child/pending/registry state"
                            .to_owned(),
                    );
                }
                if !matches!(
                    registry_after.as_ref(),
                    Ok(Some(registry))
                        if registry["sidequests"][SIDEQUEST_NAME]["state"] == "active"
                ) {
                    problems.push("frozen failed finish registry is not active".to_owned());
                }
            }
            FinishKind::Force => {
                if !finish.success
                    || !has_bypassed_finish_check(finish_envelope.as_ref().unwrap_or(&Value::Null))
                {
                    problems.push("frozen force did not bypass configured finish check".to_owned());
                }
            }
            FinishKind::Preview => {
                if !finish.success
                    || !origin_core_preserved(&before, &after)
                    || child_before != child_after
                    || registry_bytes_before != registry_bytes_after
                {
                    problems.push(
                        "frozen preview was not plan-only with full state preserved".to_owned(),
                    );
                }
            }
        }
    }
    let records = vec![version.clone(), init.clone(), start.clone(), finish.clone()];
    problems.extend(command_isolation_problems(&records, &fixture, &tools));
    let roles = oid_roles(
        &before,
        &after,
        child_head_before.as_deref(),
        child_head_after.as_deref(),
    );
    let mut normalized_envelope = finish_envelope
        .clone()
        .unwrap_or_else(|error| json!({"parseError": error}));
    normalize_value(&mut normalized_envelope, &tools.owned_root, &roles);
    let contract = json!({
        "finishSuccess": finish.success,
        "finishExitCode": finish.exit_code,
        "finishEnvelope": stable_finish_envelope(&normalized_envelope, &tools.owned_root, &roles),
        "fakeInvocations": fake_log.iter().map(|invocation| {
            let mut value = serde_json::to_value(invocation).expect("serialize fake invocation");
            normalize_value(&mut value, &tools.owned_root, &roles);
            value
        }).collect::<Vec<_>>(),
        "before": origin_contract(&before, &registry_before, &tools.owned_root, &roles),
        "after": origin_contract(&after, &registry_after, &tools.owned_root, &roles),
        "homeBefore": tree_contract(&home_before, &tools.owned_root, &roles),
        "homeAfter": tree_contract(&home_after, &tools.owned_root, &roles),
        "childBefore": tree_contract(&child_before, &tools.owned_root, &roles),
        "childAfter": tree_contract(&child_after, &tools.owned_root, &roles),
        "pendingBefore": pending_before,
        "pendingAfter": pending_after,
        "registryBytesPreserved": registry_bytes_before == registry_bytes_after,
        "childPresentBefore": child_before.present,
        "childPresentAfter": child_after.present,
        "childSourceBefore": child_source_contract(&child_before),
        "childSourceAfter": child_source_contract(&child_after),
    });
    let cleanup = fixture.cleanup();
    if cleanup.is_err() {
        problems.push(format!("owned fixture cleanup failed: {cleanup:?}"));
    }
    let evidence = json!({
        "runtime": runtime_name(runtime),
        "scenario": spec.name,
        "version": version,
        "init": init,
        "start": start,
        "startEnvelope": start_envelope,
        "startData": start_data,
        "startRegistry": start_registry,
        "finish": finish,
        "finishEnvelope": finish_envelope,
        "finishCheck": finish_envelope.as_ref().ok().and_then(finish_check_object).cloned(),
        "originBefore": before,
        "originAfter": after,
        "homeBefore": home_before,
        "homeAfter": home_after,
        "homeDelta": tree_delta(&home_before, &home_after),
        "child": child,
        "childBefore": child_before,
        "childAfter": child_after,
        "pendingBefore": pending_before,
        "pendingAfter": pending_after,
        "childHeadBefore": child_head_before,
        "childHeadAfter": child_head_after,
        "registryBefore": registry_before,
        "registryAfter": registry_after,
        "registryBytesPreserved": registry_bytes_before == registry_bytes_after,
        "fakeInvocations": fake_log,
        "expectedFakeInvocations": expected_log,
        "probe": probe,
        "fixtureCleanup": cleanup,
        "problems": problems,
        "contract": contract,
    });
    print_evidence(&evidence);
    CaseResult {
        scenario: spec.name.to_owned(),
        runtime: runtime_name(runtime),
        contract,
        qualified: problems.is_empty(),
        problems,
    }
}

fn assert_rows_qualified(rows: &[CaseResult], phase: &str) {
    let failures = rows
        .iter()
        .filter(|row| !row.qualified)
        .map(|row| {
            json!({
                "scenario": row.scenario,
                "runtime": row.runtime,
                "problems": row.problems,
            })
        })
        .collect::<Vec<_>>();
    assert!(
        failures.is_empty(),
        "{phase} fixture/oracle/setup/state/cleanup qualification failed: {}",
        serde_json::to_string(&failures).expect("serialize qualification failures")
    );
}

fn process_boundary_mismatches(reference: &[CaseResult], candidate: &[CaseResult]) -> Vec<Value> {
    let mut mismatches = Vec::new();
    for reference_row in reference {
        let Some(candidate_row) = candidate
            .iter()
            .find(|row| row.scenario == reference_row.scenario)
        else {
            mismatches.push(
                json!({"scenario": reference_row.scenario, "problem": "candidate row missing"}),
            );
            continue;
        };
        let reference_contract = process_contract(&reference_row.contract);
        let candidate_contract = process_contract(&candidate_row.contract);
        if reference_contract != candidate_contract {
            mismatches.push(json!({
                "scenario": reference_row.scenario,
                "reference": reference_contract,
                "native": candidate_contract,
            }));
        }
    }
    mismatches
}

fn child_source_contract(snapshot: &TreeSnapshot) -> Value {
    json!(snapshot
        .files
        .iter()
        .filter(|(path, _)| {
            path.as_str() != ".git" && path.as_str() != ".sd" && !path.starts_with(".sd/")
        })
        .collect::<BTreeMap<_, _>>())
}

fn process_contract(contract: &Value) -> Value {
    let mut value = contract.clone();
    let object = value
        .as_object_mut()
        .expect("complete measured process contract");
    for field in [
        "before",
        "after",
        "homeBefore",
        "homeAfter",
        "child",
        "childBefore",
        "childAfter",
    ] {
        object.remove(field);
    }
    value
}

#[test]
fn sidequest_processes_match_owned_public_contracts() {
    let oracle = verify_frozen_oracle().expect("process oracle seal before");
    let seal_before = pinned_oracle_evidence(&oracle);
    let mut reference = Vec::new();
    for spec in bootstrap_specs() {
        reference.push(run_bootstrap_case(ControlRuntime::Oracle, spec, &oracle));
    }
    for spec in finish_specs() {
        reference.push(run_finish_case(ControlRuntime::Oracle, spec, &oracle));
    }
    assert_rows_qualified(&reference, "frozen reference");

    let mut candidate = Vec::new();
    for spec in bootstrap_specs() {
        candidate.push(run_bootstrap_case(ControlRuntime::Native, spec, &oracle));
    }
    for spec in finish_specs() {
        candidate.push(run_finish_case(ControlRuntime::Native, spec, &oracle));
    }
    let seal_after = verify_frozen_oracle().expect("process oracle seal after");
    assert_eq!(
        pinned_oracle_evidence(&seal_after),
        seal_before,
        "frozen process oracle evidence changed during test"
    );
    assert_rows_qualified(&candidate, "native process fixture");

    let mismatches = process_boundary_mismatches(&reference, &candidate);
    println!(
        "G8_PROCESS_BOUNDARY_EVIDENCE={}",
        serde_json::to_string(&json!({
            "oracleSealBefore": seal_before,
            "oracleSealAfter": pinned_oracle_evidence(&seal_after),
            "frozenRows": reference.len(),
            "nativeRows": candidate.len(),
            "mismatches": mismatches,
        }))
        .expect("serialize final process boundary evidence")
    );
    assert!(
        mismatches.is_empty(),
        "G8_PROCESS_BOUNDARY: native public lifecycle process contracts differ from qualified frozen rows: {}",
        serde_json::to_string(&mismatches).expect("serialize native process mismatches")
    );
}

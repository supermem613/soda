use git2::{Repository, Signature, StatusOptions, Time};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

pub struct Invocation {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

pub struct DifferentialFixture {
    root: PathBuf,
    home: PathBuf,
    local_app_data: PathBuf,
    global_config: PathBuf,
    system_config: PathBuf,
}

pub fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("rust crate must be inside the repository")
        .to_path_buf()
}

fn invocation(output: Output) -> Invocation {
    Invocation {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8(output.stdout).expect("stdout must be UTF-8"),
        stderr: String::from_utf8(output.stderr).expect("stderr must be UTF-8"),
    }
}

impl DifferentialFixture {
    pub fn new() -> Self {
        static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

        let fixture_id = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "soda-runtime-state-differential-{}-{fixture_id}",
            std::process::id()
        ));
        let root = base.join("repo");
        let home = base.join("home");
        let local_app_data = base.join("local-app-data");
        let global_config = home.join("empty-global.gitconfig");
        let system_config = base.join("empty-system.gitconfig");

        fs::create_dir_all(&root).expect("create differential repository");
        fs::create_dir_all(&home).expect("create differential HOME");
        fs::create_dir_all(&local_app_data).expect("create differential LOCALAPPDATA");
        fs::write(&global_config, b"# intentionally empty\n")
            .expect("write empty global Git config");
        fs::write(&system_config, b"# intentionally empty\n")
            .expect("write empty system Git config");

        let repository = Repository::init(&root).expect("initialize differential repository");
        {
            let mut config = repository.config().expect("open differential Git config");
            config
                .set_str("core.autocrlf", "false")
                .expect("disable autocrlf in differential repository");
            config
                .set_str("user.name", "Soda Differential")
                .expect("set differential Git user name");
            config
                .set_str("user.email", "soda-differential@example.invalid")
                .expect("set differential Git user email");
        }
        fs::write(root.join("tracked.txt"), b"base\n").expect("write differential tracked file");
        let mut index = repository.index().expect("open differential Git index");
        index
            .add_path(Path::new("tracked.txt"))
            .expect("stage differential tracked file");
        let tree_id = index.write_tree().expect("write differential Git tree");
        index.write().expect("persist differential Git index");
        let tree = repository
            .find_tree(tree_id)
            .expect("read differential Git tree");
        let signature_time = Time::new(1_700_000_000, 0);
        let signature = Signature::new(
            "Soda Differential",
            "soda-differential@example.invalid",
            &signature_time,
        )
        .expect("create deterministic differential signature");
        let commit = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "differential base",
                &tree,
                &[],
            )
            .expect("commit differential base");
        repository
            .reference(
                "refs/heads/main",
                commit,
                true,
                "create deterministic main branch",
            )
            .expect("create differential main branch");
        repository
            .set_head("refs/heads/main")
            .expect("set differential main branch");

        Self {
            root,
            home,
            local_app_data,
            global_config,
            system_config,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn write_worktree_file(&self, relative: &str, contents: &[u8]) {
        fs::write(self.root.join(relative), contents).expect("write differential worktree file");
    }

    fn command_env(&self, command: &mut Command) {
        command
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LOCALAPPDATA", &self.local_app_data)
            .env("GIT_CONFIG_GLOBAL", &self.global_config)
            .env("GIT_CONFIG_SYSTEM", &self.system_config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
    }

    fn invoke<I, S>(&self, program: &str, args: I) -> Invocation
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = Command::new(program);
        command.args(args).current_dir(&self.root);
        self.command_env(&mut command);
        invocation(command.output().expect("run differential child process"))
    }

    pub fn invoke_typescript(&self, args: &[&str]) -> Invocation {
        let cli = repository_root().join("dist").join("bundle").join("cli.js");
        let mut command_args = vec![cli.as_os_str()];
        command_args.extend(args.iter().map(OsStr::new));
        self.invoke("node", command_args)
    }

    pub fn invoke_rust(&self, args: &[&str]) -> Invocation {
        self.invoke(env!("CARGO_BIN_EXE_sd"), args)
    }

    pub fn normalized_fixture_stream(&self, text: &str) -> Value {
        let mut value = normalized_stream(text);
        normalize_fixture_value(
            &mut value,
            None,
            &[
                &self.root,
                &self.home,
                &self.local_app_data,
                &self.global_config,
                &self.system_config,
            ],
            self.worktree_name(),
        );
        value
    }

    pub fn logical_snapshot(
        &self,
        typescript_status: &Invocation,
        rust_status: &Invocation,
        typescript_opened: &Invocation,
        rust_opened: &Invocation,
    ) -> Value {
        let mut snapshot = Map::new();
        snapshot.insert("head".to_owned(), Value::String(self.head()));
        snapshot.insert("gitStatus".to_owned(), self.git_status_entries());
        snapshot.insert(
            "trackedWorktreeFiles".to_owned(),
            self.tracked_worktree_files(),
        );

        let mut envelopes = Map::new();
        envelopes.insert(
            "typescriptStatus".to_owned(),
            self.normalized_fixture_stream(&typescript_status.stdout),
        );
        envelopes.insert(
            "rustStatus".to_owned(),
            self.normalized_fixture_stream(&rust_status.stdout),
        );
        envelopes.insert(
            "typescriptOpened".to_owned(),
            self.normalized_fixture_stream(&typescript_opened.stdout),
        );
        envelopes.insert(
            "rustOpened".to_owned(),
            self.normalized_fixture_stream(&rust_opened.stdout),
        );
        snapshot.insert("envelopes".to_owned(), Value::Object(envelopes));

        let mut workspace = self.workspace_json();
        normalize_fixture_value(
            &mut workspace,
            None,
            &[
                &self.root,
                &self.home,
                &self.local_app_data,
                &self.global_config,
                &self.system_config,
            ],
            self.worktree_name(),
        );
        snapshot.insert("workspace".to_owned(), workspace);
        let mut value = Value::Object(snapshot);
        normalize_fixture_value(
            &mut value,
            None,
            &[
                &self.root,
                &self.home,
                &self.local_app_data,
                &self.global_config,
                &self.system_config,
            ],
            self.worktree_name(),
        );
        value
    }

    pub fn durable_state_snapshot(&self) -> Value {
        json_object([
            ("head", Value::String(self.head())),
            ("gitStatus", self.git_status_entries()),
            ("trackedWorktreeFiles", self.tracked_worktree_files()),
            (
                "workspaceFiles",
                directory_file_bytes(&self.root.join(".sd")),
            ),
        ])
    }

    fn head(&self) -> String {
        Repository::open(&self.root)
            .expect("open differential repository for HEAD")
            .head()
            .expect("read differential HEAD")
            .target()
            .expect("differential HEAD must have a target")
            .to_string()
    }

    fn git_status_entries(&self) -> Value {
        let repository =
            Repository::open(&self.root).expect("open differential repository for status");
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .renames_head_to_index(true)
            .renames_index_to_workdir(true);
        let statuses = repository
            .statuses(Some(&mut options))
            .expect("read differential Git status");
        let mut entries = statuses
            .iter()
            .map(|entry| {
                json_object([
                    (
                        "path",
                        Value::String(entry.path().unwrap_or_default().to_owned()),
                    ),
                    (
                        "status",
                        Value::Number((entry.status().bits() as u64).into()),
                    ),
                ])
            })
            .collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry["path"].as_str().unwrap_or_default().to_owned());
        Value::Array(entries)
    }

    fn tracked_worktree_files(&self) -> Value {
        let repository =
            Repository::open(&self.root).expect("open differential repository for files");
        let index = repository
            .index()
            .expect("open differential Git index for files");
        let mut files = BTreeMap::new();
        for entry in index.iter() {
            let relative = String::from_utf8_lossy(&entry.path).into_owned();
            let bytes = fs::read(self.root.join(&relative)).expect("read tracked worktree file");
            files.insert(
                relative,
                Value::Array(
                    bytes
                        .into_iter()
                        .map(|byte| Value::Number((byte as u64).into()))
                        .collect(),
                ),
            );
        }
        Value::Object(files.into_iter().collect())
    }

    fn worktree_name(&self) -> String {
        let worktrees = self.root.join(".sd").join("worktrees");
        let mut names = fs::read_dir(worktrees)
            .expect("read differential workspace worktrees")
            .filter_map(|entry| {
                let entry = entry.ok()?;
                entry.file_type().ok()?.is_dir().then(|| entry.file_name())
            })
            .map(|name| name.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        names.sort();
        names
            .into_iter()
            .next()
            .expect("differential workspace must have one worktree")
    }

    fn workspace_json(&self) -> Value {
        let workspace = self.root.join(".sd");
        let worktree = self.worktree_name();
        json_object([
            ("repoMeta", read_json(&workspace.join("meta.json"))),
            (
                "repoIdentity",
                Value::String(
                    fs::read_to_string(workspace.join("repo-id"))
                        .expect("read differential repository identity")
                        .trim()
                        .to_owned(),
                ),
            ),
            (
                "pending",
                read_json(
                    &workspace
                        .join("worktrees")
                        .join(&worktree)
                        .join("pending.json"),
                ),
            ),
            (
                "state",
                read_json(
                    &workspace
                        .join("worktrees")
                        .join(&worktree)
                        .join("state.json"),
                ),
            ),
        ])
    }
}

impl Default for DifferentialFixture {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DifferentialFixture {
    fn drop(&mut self) {
        let base = self
            .root
            .parent()
            .expect("differential repository must have a parent");
        let _ = fs::remove_dir_all(base);
    }
}

fn invoke_typescript_args<I, S>(args: I) -> Invocation
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let root = repository_root();
    invocation(
        Command::new("node")
            .arg(root.join("dist").join("bundle").join("cli.js"))
            .args(args)
            .current_dir(&root)
            .output()
            .expect("run TypeScript sd"),
    )
}

fn invoke_rust_args<I, S>(args: I) -> Invocation
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let root = repository_root();
    invocation(
        Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(args)
            .current_dir(root)
            .output()
            .expect("run Rust sd"),
    )
}

pub fn invoke_typescript(args: &[&str]) -> Invocation {
    invoke_typescript_args(args)
}

pub fn invoke_typescript_owned(args: &[String]) -> Invocation {
    invoke_typescript_args(args)
}

pub fn invoke_rust(args: &[&str]) -> Invocation {
    invoke_rust_args(args)
}

pub fn invoke_rust_owned(args: &[String]) -> Invocation {
    invoke_rust_args(args)
}

fn normalize_cli_version_text(text: &str) -> String {
    text.replace("sd v0.50.4", "sd v<version>")
        .replace("sd v0.1.0", "sd v<version>")
}

fn normalize_json_strings(value: &mut Value) {
    match value {
        Value::String(text) => *text = normalize_cli_version_text(text),
        Value::Array(values) => {
            for value in values {
                normalize_json_strings(value);
            }
        }
        Value::Object(object) => {
            for value in object.values_mut() {
                normalize_json_strings(value);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

pub fn normalized_stream(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            if let Some(object) = value.as_object_mut() {
                object.remove("timingMs");
            }
            normalize_json_strings(&mut value);
            value
        }
        Err(_) => Value::String(normalize_cli_version_text(text)),
    }
}

pub fn normalized_schema(text: &str) -> Value {
    let mut value = serde_json::from_str::<Value>(text).expect("schema output must be JSON");
    let object = value
        .as_object_mut()
        .expect("schema output must be an object");
    object.remove("cliVersion");
    object.remove("timingMs");
    value
}

fn json_object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("read JSON fixture file {}: {error}", path.display())),
    )
    .unwrap_or_else(|error| panic!("parse JSON fixture file {}: {error}", path.display()))
}

fn directory_file_bytes(root: &Path) -> Value {
    fn collect(root: &Path, directory: &Path, files: &mut BTreeMap<String, Value>) {
        let mut entries = fs::read_dir(directory)
            .unwrap_or_else(|error| {
                panic!("read fixture directory {}: {error}", directory.display())
            })
            .map(|entry| entry.expect("read fixture directory entry"))
            .collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            if entry.file_type().expect("read fixture entry type").is_dir() {
                collect(root, &path, files);
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .expect("fixture file must be under snapshot root")
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = fs::read(&path)
                .unwrap_or_else(|error| panic!("read fixture file {}: {error}", path.display()));
            files.insert(
                relative,
                Value::Array(
                    bytes
                        .into_iter()
                        .map(|byte| Value::Number((byte as u64).into()))
                        .collect(),
                ),
            );
        }
    }

    let mut files = BTreeMap::new();
    collect(root, root, &mut files);
    Value::Object(files.into_iter().collect())
}

fn normalize_fixture_value(
    value: &mut Value,
    key: Option<&str>,
    machine_paths: &[&Path],
    worktree_name: String,
) {
    match value {
        Value::String(text) => {
            if key == Some("repoIdentity") {
                *text = "<repo-identity>".to_owned();
                return;
            }
            if key.is_some_and(is_timestamp_key) {
                *text = "<timestamp>".to_owned();
                return;
            }
            let mut normalized = normalize_cli_version_text(text);
            for machine_path in machine_paths {
                let raw = machine_path.to_string_lossy();
                normalized = normalized.replace(raw.as_ref(), "<machine-path>");
                normalized = normalized.replace(&raw.replace('\\', "/"), "<machine-path>");
            }
            normalized = normalized.replace(
                &format!(".sd/worktrees/{worktree_name}"),
                ".sd/worktrees/<worktree>",
            );
            normalized = normalized.replace(
                &format!(".sd\\worktrees\\{worktree_name}"),
                ".sd\\worktrees\\<worktree>",
            );
            *text = normalized;
        }
        Value::Array(values) => {
            for value in values {
                normalize_fixture_value(value, None, machine_paths, worktree_name.clone());
            }
        }
        Value::Object(object) => {
            for (key, value) in object {
                if key == "timingMs" {
                    *value = Value::Number(0.into());
                } else {
                    normalize_fixture_value(value, Some(key), machine_paths, worktree_name.clone());
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn is_timestamp_key(key: &str) -> bool {
    key.ends_with("At")
        || matches!(
            key,
            "createdAt" | "updatedAt" | "lastUsed" | "lastReconcileAt" | "openedAt"
        )
}

fn assert_normalized_contract(expected: Invocation, actual: Invocation, args: &str) {
    assert_eq!(actual.status, expected.status, "exit code for {args}");
    assert_eq!(
        normalized_stream(&actual.stdout),
        normalized_stream(&expected.stdout),
        "stdout for {args}"
    );
    assert_eq!(
        normalized_stream(&actual.stderr),
        normalized_stream(&expected.stderr),
        "stderr for {args}"
    );
}

pub fn assert_contract(args: &[&str]) {
    let expected = invoke_typescript(args);
    let actual = invoke_rust(args);
    assert_normalized_contract(expected, actual, &format!("{args:?}"));
}

pub fn assert_contract_owned(args: &[String]) {
    let expected = invoke_typescript_owned(args);
    let actual = invoke_rust_owned(args);
    assert_normalized_contract(expected, actual, &format!("{args:?}"));
}

pub fn assert_exact_contract(args: &[String]) {
    let expected = invoke_typescript_owned(args);
    let actual = invoke_rust_owned(args);

    assert_eq!(actual.status, expected.status, "exit code for {args:?}");
    assert_eq!(actual.stdout, expected.stdout, "stdout for {args:?}");
    assert_eq!(actual.stderr, expected.stderr, "stderr for {args:?}");
}

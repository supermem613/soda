use git2::{Repository, RepositoryInitOptions, Signature, Time};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

pub const FROZEN_REFERENCE_COMMIT: &str = "ab5b5bff3dd7531804f720e3f0cbf579a425d67d";
pub const FROZEN_REFERENCE_VERSION: &str = "0.50.4";
pub const FROZEN_MANIFEST_SHA256: &str =
    "ac25aea1dadc3cfb4c35c0009f1cda1c74839dc765b5da5600eecaf3b4ff8a83";
const FROZEN_ENTRYPOINT: &str = "dist/bundle/cli.js";
const FROZEN_PAYLOAD_FILES: usize = 134;
const FROZEN_BUNDLE_FILES: usize = 123;

const ORACLE_RELATIVE_ROOT: &str = concat!(
    "tests/fixtures/typescript-oracle/",
    "ab5b5bff3dd7531804f720e3f0cbf579a425d67d"
);

#[derive(Clone, Debug)]
pub struct OracleExpectations {
    pub reference_commit: String,
    pub reference_version: String,
    pub entrypoint: String,
    pub payload_files: usize,
    pub bundle_files: usize,
}

impl OracleExpectations {
    pub fn frozen() -> Self {
        Self {
            reference_commit: FROZEN_REFERENCE_COMMIT.to_owned(),
            reference_version: FROZEN_REFERENCE_VERSION.to_owned(),
            entrypoint: FROZEN_ENTRYPOINT.to_owned(),
            payload_files: FROZEN_PAYLOAD_FILES,
            bundle_files: FROZEN_BUNDLE_FILES,
        }
    }
}

#[derive(Clone, Debug)]
pub struct OracleError {
    pub code: &'static str,
    pub detail: String,
}

impl std::fmt::Display for OracleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for OracleError {}

#[derive(Debug)]
pub struct VerifiedOracle {
    pub root: PathBuf,
    pub entrypoint: PathBuf,
    pub manifest_sha256: String,
    pub payload_files: usize,
    pub bundle_files: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OracleManifest {
    format: u32,
    reference_commit: String,
    reference_version: String,
    entrypoint: String,
    bundle_files: usize,
    files: Vec<OraclePayload>,
}

#[derive(Clone, Deserialize)]
struct OraclePayload {
    path: String,
    bytes: usize,
    sha256: String,
}

pub fn frozen_oracle_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(ORACLE_RELATIVE_ROOT)
}

pub fn verify_frozen_oracle() -> Result<VerifiedOracle, OracleError> {
    verify_oracle_at(
        &frozen_oracle_root(),
        FROZEN_MANIFEST_SHA256,
        &OracleExpectations::frozen(),
    )
}

pub fn verify_oracle_at(
    root: &Path,
    expected_manifest_sha256: &str,
    expectations: &OracleExpectations,
) -> Result<VerifiedOracle, OracleError> {
    let root_metadata = fs::symlink_metadata(root).map_err(|error| {
        oracle_error(
            "BASELINE_SETUP_ORACLE_MANIFEST",
            format!("cannot inspect oracle root {}: {error}", root.display()),
        )
    })?;
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return Err(oracle_error(
            "BASELINE_SETUP_ORACLE_MANIFEST",
            format!("oracle root is not a real directory: {}", root.display()),
        ));
    }

    let manifest_path = root.join("manifest.json");
    let manifest_metadata = fs::symlink_metadata(&manifest_path).map_err(|error| {
        oracle_error(
            "BASELINE_SETUP_ORACLE_MANIFEST",
            format!("cannot inspect {}: {error}", manifest_path.display()),
        )
    })?;
    if manifest_metadata.file_type().is_symlink() || !manifest_metadata.is_file() {
        return Err(oracle_error(
            "BASELINE_SETUP_ORACLE_MANIFEST",
            format!(
                "manifest.json is not a regular file: {}",
                manifest_path.display()
            ),
        ));
    }

    // The seal is checked before parsing the manifest or inspecting any payload.
    let manifest_bytes = fs::read(&manifest_path).map_err(|error| {
        oracle_error(
            "BASELINE_SETUP_ORACLE_MANIFEST",
            format!("cannot read {}: {error}", manifest_path.display()),
        )
    })?;
    let manifest_sha256 = sha256(&manifest_bytes);
    if manifest_sha256 != expected_manifest_sha256 {
        return Err(oracle_error(
            "BASELINE_SETUP_ORACLE_MANIFEST",
            format!(
                "manifest digest mismatch: expected {expected_manifest_sha256}, got {manifest_sha256}"
            ),
        ));
    }

    let manifest: OracleManifest = serde_json::from_slice(&manifest_bytes).map_err(|error| {
        oracle_error(
            "BASELINE_SETUP_ORACLE_MANIFEST",
            format!("manifest.json is invalid: {error}"),
        )
    })?;
    if manifest.format != 1
        || manifest.reference_commit != expectations.reference_commit
        || manifest.reference_version != expectations.reference_version
        || manifest.entrypoint != expectations.entrypoint
        || manifest.files.len() != expectations.payload_files
        || manifest.bundle_files != expectations.bundle_files
    {
        return Err(oracle_error(
            "BASELINE_SETUP_ORACLE_MANIFEST",
            format!(
                "manifest metadata mismatch: format={}, commit={}, version={}, entrypoint={}, payloadFiles={}, bundleFiles={}",
                manifest.format,
                manifest.reference_commit,
                manifest.reference_version,
                manifest.entrypoint,
                manifest.files.len(),
                manifest.bundle_files
            ),
        ));
    }

    let mut expected_files = BTreeMap::new();
    let mut actual_bundle_files = 0usize;
    for payload in &manifest.files {
        if !is_safe_relative_path(&payload.path)
            || payload.path == "manifest.json"
            || payload.sha256.len() != 64
            || !payload.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(oracle_error(
                "BASELINE_SETUP_ORACLE_INVENTORY",
                format!("unsafe or invalid payload entry: {}", payload.path),
            ));
        }
        if payload.path.starts_with("dist/bundle/") {
            actual_bundle_files += 1;
        }
        if expected_files
            .insert(payload.path.as_str(), payload)
            .is_some()
        {
            return Err(oracle_error(
                "BASELINE_SETUP_ORACLE_INVENTORY",
                format!("duplicate payload path: {}", payload.path),
            ));
        }
    }
    if actual_bundle_files != manifest.bundle_files {
        return Err(oracle_error(
            "BASELINE_SETUP_ORACLE_INVENTORY",
            format!(
                "manifest declares {} bundle files but inventories {actual_bundle_files}",
                manifest.bundle_files
            ),
        ));
    }

    let actual_files = collect_payload_paths(root)?;
    let expected_paths = expected_files.keys().copied().collect::<BTreeSet<_>>();
    let actual_paths = actual_files
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();

    if let Some(missing) = expected_paths.difference(&actual_paths).next() {
        return Err(oracle_error(
            "BASELINE_SETUP_ORACLE_MISSING",
            format!("missing oracle payload: {missing}"),
        ));
    }
    if let Some(extra) = actual_paths.difference(&expected_paths).next() {
        return Err(oracle_error(
            "BASELINE_SETUP_ORACLE_INVENTORY",
            format!("unexpected oracle payload: {extra}"),
        ));
    }

    for (relative_path, payload) in expected_files {
        let path = root.join(relative_path);
        let bytes = fs::read(&path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                oracle_error(
                    "BASELINE_SETUP_ORACLE_MISSING",
                    format!("missing oracle payload: {relative_path}"),
                )
            } else {
                oracle_error(
                    "BASELINE_SETUP_ORACLE_DRIFT",
                    format!("cannot read oracle payload {relative_path}: {error}"),
                )
            }
        })?;
        let actual_sha256 = sha256(&bytes);
        if bytes.len() != payload.bytes || actual_sha256 != payload.sha256 {
            return Err(oracle_error(
                "BASELINE_SETUP_ORACLE_DRIFT",
                format!(
                    "oracle payload drift at {relative_path}: expected {} bytes / {}, got {} bytes / {}",
                    payload.bytes,
                    payload.sha256,
                    bytes.len(),
                    actual_sha256
                ),
            ));
        }
    }

    Ok(VerifiedOracle {
        root: root.to_path_buf(),
        entrypoint: root.join(&manifest.entrypoint),
        manifest_sha256,
        payload_files: manifest.files.len(),
        bundle_files: manifest.bundle_files,
    })
}

fn collect_payload_paths(root: &Path) -> Result<BTreeSet<String>, OracleError> {
    fn visit(
        root: &Path,
        directory: &Path,
        files: &mut BTreeSet<String>,
    ) -> Result<(), OracleError> {
        let entries = fs::read_dir(directory).map_err(|error| {
            oracle_error(
                "BASELINE_SETUP_ORACLE_INVENTORY",
                format!("cannot enumerate {}: {error}", directory.display()),
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                oracle_error(
                    "BASELINE_SETUP_ORACLE_INVENTORY",
                    format!("cannot enumerate {}: {error}", directory.display()),
                )
            })?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|error| {
                oracle_error(
                    "BASELINE_SETUP_ORACLE_INVENTORY",
                    format!("cannot inspect {}: {error}", path.display()),
                )
            })?;
            if metadata.file_type().is_symlink() {
                return Err(oracle_error(
                    "BASELINE_SETUP_ORACLE_INVENTORY",
                    format!("symlink is not permitted in oracle: {}", path.display()),
                ));
            }
            if metadata.is_dir() {
                visit(root, &path, files)?;
            } else if metadata.is_file() {
                let relative = path.strip_prefix(root).map_err(|error| {
                    oracle_error(
                        "BASELINE_SETUP_ORACLE_INVENTORY",
                        format!("payload escaped oracle root: {error}"),
                    )
                })?;
                let relative = relative.to_string_lossy().replace('\\', "/");
                if relative == "manifest.json" {
                    continue;
                }
                if !is_safe_relative_path(&relative) {
                    return Err(oracle_error(
                        "BASELINE_SETUP_ORACLE_INVENTORY",
                        format!("unsafe oracle payload path: {relative}"),
                    ));
                }
                files.insert(relative);
            } else {
                return Err(oracle_error(
                    "BASELINE_SETUP_ORACLE_INVENTORY",
                    format!("non-file oracle entry: {}", path.display()),
                ));
            }
        }
        Ok(())
    }

    let mut files = BTreeSet::new();
    visit(root, root, &mut files)?;
    Ok(files)
}

fn is_safe_relative_path(value: &str) -> bool {
    if value.is_empty()
        || value.starts_with('/')
        || value.contains('\\')
        || value.contains(':')
        || value.contains('\0')
        || value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    let path = Path::new(value);
    !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn oracle_error(code: &'static str, detail: String) -> OracleError {
    OracleError { code, detail }
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Clone, Copy, Debug)]
pub enum ControlRuntime {
    Native,
    Oracle,
}

#[derive(Clone, Copy, Debug)]
pub enum ControlCommand {
    Version,
    Init,
    SidequestStart,
}

impl ControlCommand {
    pub fn label(self) -> &'static str {
        match self {
            Self::Version => "-V",
            Self::Init => "init",
            Self::SidequestStart => "sidequest start baseline-control -s off",
        }
    }

    fn args(self) -> Vec<String> {
        let mut args = Vec::new();
        match self {
            Self::Version => args.push("-V".to_owned()),
            Self::Init => args.push("init".to_owned()),
            Self::SidequestStart => args.extend(
                ["sidequest", "start", "baseline-control", "-s", "off"]
                    .into_iter()
                    .map(str::to_owned),
            ),
        }
        args
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CommandRecord {
    pub runtime: &'static str,
    pub command: &'static str,
    pub executable: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub environment_overrides: BTreeMap<String, String>,
    pub exit_code: Option<i32>,
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FileState {
    pub present: bool,
    pub byte_count: usize,
    pub sha256: Option<String>,
    #[serde(skip)]
    bytes: Option<Vec<u8>>,
}

impl FileState {
    fn absent() -> Self {
        Self {
            present: false,
            byte_count: 0,
            sha256: None,
            bytes: None,
        }
    }

    fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            present: true,
            byte_count: bytes.len(),
            sha256: Some(sha256(&bytes)),
            bytes: Some(bytes),
        }
    }

    pub fn bytes(&self) -> Option<&[u8]> {
        self.bytes.as_deref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ReferenceState {
    pub symbolic_target: Option<String>,
    pub target: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct OriginSnapshot {
    pub head: ReferenceState,
    pub refs: BTreeMap<String, Option<String>>,
    pub index: FileState,
    pub worktree: BTreeMap<String, FileState>,
    pub profile: FileState,
    pub registry: FileState,
}

pub struct OwnedDir {
    path: PathBuf,
    cleaned: bool,
}

impl OwnedDir {
    pub fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&path)
            .unwrap_or_else(|error| panic!("create owned fixture {}: {error}", path.display()));
        let path = fs::canonicalize(&path)
            .unwrap_or_else(|error| panic!("canonicalize owned fixture: {error}"));
        // Git for Windows does not accept verbatim paths in its config environment.
        #[cfg(windows)]
        let path = {
            let text = path.to_str().expect("owned fixture path must be UTF-8");
            let portable = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
                PathBuf::from(format!(r"\\{unc}"))
            } else if let Some(local) = text.strip_prefix(r"\\?\") {
                PathBuf::from(local)
            } else {
                path.clone()
            };
            assert_eq!(
                fs::canonicalize(&portable).expect("verify portable fixture path"),
                path
            );
            portable
        };
        Self {
            path,
            cleaned: false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn cleanup(&mut self) -> Result<(), String> {
        fs::remove_dir_all(&self.path)
            .map_err(|error| format!("remove owned fixture {}: {error}", self.path.display()))?;
        self.cleaned = true;
        Ok(())
    }
}

impl Drop for OwnedDir {
    fn drop(&mut self) {
        if !self.cleaned {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

pub struct DisposableFixture {
    owned: OwnedDir,
    pub cwd: PathBuf,
    pub home: PathBuf,
    pub sidequest_root: Option<PathBuf>,
    empty_git_config: PathBuf,
}

impl DisposableFixture {
    pub fn new(seed_repo: bool) -> Self {
        let owned = OwnedDir::new("soda-baseline-control");
        let cwd = owned.path().join("repo");
        let home = owned.path().join("home");
        fs::create_dir_all(&cwd).expect("create owned baseline cwd");
        fs::create_dir_all(&home).expect("create owned baseline home");
        let empty_git_config = home.join("empty.gitconfig");
        fs::write(&empty_git_config, "").expect("write owned empty Git config");
        fs::write(home.join(".gitconfig"), "").expect("write owned libgit2 global config");
        let fixture = Self {
            owned,
            cwd,
            home,
            sidequest_root: None,
            empty_git_config,
        };
        fixture.write_disabled_grits_profile();
        if seed_repo {
            fixture.seed_main_repo();
        }
        fixture
    }

    pub fn profile_path(&self) -> PathBuf {
        self.home.join(".sd").join("config.json")
    }

    pub fn registry_path(&self) -> PathBuf {
        self.home.join(".sd").join("sidequests.json")
    }

    fn write_disabled_grits_profile(&self) {
        let profile = self.profile_path();
        fs::create_dir_all(profile.parent().expect("profile has parent"))
            .expect("create owned Soda profile directory");
        fs::write(
            profile,
            b"{\"version\":1,\"grits\":{\"enabled\":\"false\"}}\n",
        )
        .expect("write explicit grits-disabled profile");
    }

    fn seed_main_repo(&self) {
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main");
        let repository = Repository::init_opts(&self.cwd, &options)
            .expect("initialize disposable origin repository with git2");
        {
            let mut config = repository.config().expect("open disposable origin config");
            config
                .set_str("user.name", "Marcus Markiewicz")
                .expect("set disposable author name");
            config
                .set_str("user.email", "audit@example.invalid")
                .expect("set disposable author email");
            config
                .set_bool("core.autocrlf", false)
                .expect("disable autocrlf in disposable origin");
        }
        commit_file(
            &repository,
            &self.cwd,
            b"base\n",
            1_700_000_000,
            "commit one",
        );
        commit_file(
            &repository,
            &self.cwd,
            b"second\n",
            1_700_000_001,
            "commit two",
        );
    }

    fn apply_environment(command: &mut Command, environment: &BTreeMap<String, String>) {
        for (name, value) in environment {
            if value == "<removed>" {
                command.env_remove(name);
            } else {
                command.env(name, value);
            }
        }
    }

    pub fn run(
        &self,
        runtime: ControlRuntime,
        command: ControlCommand,
        oracle: &VerifiedOracle,
    ) -> CommandRecord {
        let mut args = command.args();
        if matches!(command, ControlCommand::SidequestStart) {
            if let Some(root) = &self.sidequest_root {
                args.push("-r".to_owned());
                args.push(root.to_string_lossy().into_owned());
            }
        }
        self.run_public_at(runtime, command.label(), &args, &self.cwd, oracle)
    }

    pub fn run_public_at(
        &self,
        runtime: ControlRuntime,
        label: &'static str,
        public_args: &[String],
        cwd: &Path,
        oracle: &VerifiedOracle,
    ) -> CommandRecord {
        let canonical_cwd = fs::canonicalize(cwd).expect("canonicalize owned command cwd");
        let owned_root = fs::canonicalize(self.owned.path()).expect("canonicalize fixture root");
        assert!(
            canonical_cwd.starts_with(owned_root),
            "command cwd must be owned"
        );
        let (executable, args) = match runtime {
            ControlRuntime::Native => (
                PathBuf::from(env!("CARGO_BIN_EXE_sd")),
                std::iter::once("--home".to_owned())
                    .chain(std::iter::once(self.home.to_string_lossy().into_owned()))
                    .chain(public_args.iter().cloned())
                    .collect(),
            ),
            ControlRuntime::Oracle => (
                PathBuf::from("node"),
                std::iter::once(
                    oracle
                        .entrypoint
                        .to_str()
                        .expect("UTF-8 oracle entrypoint")
                        .to_owned(),
                )
                .chain(public_args.iter().cloned())
                .collect(),
            ),
        };
        let mut environment_overrides = BTreeMap::new();
        for (name, value) in [
            ("HOME", self.home.to_string_lossy().into_owned()),
            ("USERPROFILE", self.home.to_string_lossy().into_owned()),
            ("LOCALAPPDATA", self.home.to_string_lossy().into_owned()),
            (
                "GIT_CONFIG_GLOBAL",
                self.empty_git_config.to_string_lossy().into_owned(),
            ),
            (
                "GIT_CONFIG_SYSTEM",
                self.empty_git_config.to_string_lossy().into_owned(),
            ),
            ("GIT_CONFIG_NOSYSTEM", "1".to_owned()),
            ("GIT_TERMINAL_PROMPT", "0".to_owned()),
            ("NODE_OPTIONS", "<removed>".to_owned()),
            ("NODE_PATH", "<removed>".to_owned()),
            ("GIT_DIR", "<removed>".to_owned()),
            ("GIT_WORK_TREE", "<removed>".to_owned()),
            ("GIT_INDEX_FILE", "<removed>".to_owned()),
            ("GIT_COMMON_DIR", "<removed>".to_owned()),
        ] {
            environment_overrides.insert(name.to_owned(), value);
        }

        let mut process = Command::new(&executable);
        process.current_dir(cwd).args(&args);
        Self::apply_environment(&mut process, &environment_overrides);
        let output = process.output().unwrap_or_else(|error| {
            panic!(
                "invoke {} command {}: {error}",
                match runtime {
                    ControlRuntime::Native => "native",
                    ControlRuntime::Oracle => "oracle",
                },
                label
            )
        });
        let stdout = String::from_utf8(output.stdout).expect("CLI stdout must be valid UTF-8");
        let stderr = String::from_utf8(output.stderr).expect("CLI stderr must be valid UTF-8");
        CommandRecord {
            runtime: match runtime {
                ControlRuntime::Native => "native",
                ControlRuntime::Oracle => "oracle",
            },
            command: label,
            executable: executable.to_string_lossy().into_owned(),
            args,
            cwd: cwd.to_str().expect("UTF-8 command cwd").to_owned(),
            environment_overrides,
            exit_code: output.status.code(),
            success: output.status.success(),
            stdout,
            stderr,
        }
    }

    pub fn snapshot_origin(&self) -> OriginSnapshot {
        let repository = Repository::open(&self.cwd).expect("open disposable origin for snapshot");
        let head = repository
            .find_reference("HEAD")
            .expect("read disposable origin HEAD");
        let head = ReferenceState {
            symbolic_target: head.symbolic_target().ok().flatten().map(str::to_owned),
            target: head.target().map(|oid| oid.to_string()),
        };
        let mut refs = BTreeMap::new();
        for reference in repository
            .references()
            .expect("enumerate disposable origin refs")
        {
            let reference = reference.expect("read disposable origin ref");
            if let Ok(name) = reference.name() {
                refs.insert(
                    name.to_owned(),
                    reference.target().map(|oid| oid.to_string()),
                );
            }
        }
        let index = capture_file_state(&repository.path().join("index"));
        let worktree = capture_worktree(&self.cwd);
        OriginSnapshot {
            head,
            refs,
            index,
            worktree,
            profile: capture_file_state(&self.profile_path()),
            registry: capture_file_state(&self.registry_path()),
        }
    }

    pub fn cleanup(&mut self) -> Result<(), String> {
        self.owned.cleanup()
    }
}

fn commit_file(repository: &Repository, root: &Path, bytes: &[u8], seconds: i32, message: &str) {
    fs::write(root.join("tracked.txt"), bytes).expect("write disposable tracked file");
    let tree_id = {
        let mut index = repository.index().expect("open disposable origin index");
        index
            .add_path(Path::new("tracked.txt"))
            .expect("stage disposable tracked file");
        index.write().expect("write disposable origin index");
        index.write_tree().expect("write disposable origin tree")
    };
    let tree = repository
        .find_tree(tree_id)
        .expect("load disposable origin tree");
    let signature = Signature::new(
        "Marcus Markiewicz",
        "audit@example.invalid",
        &Time::new(i64::from(seconds), 0),
    )
    .expect("construct deterministic disposable signature");
    let parent = repository
        .head()
        .ok()
        .and_then(|head| head.peel_to_commit().ok());
    let parents = parent.iter().collect::<Vec<_>>();
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &parents,
        )
        .expect("commit deterministic disposable origin state");
}

fn capture_file_state(path: &Path) -> FileState {
    match fs::read(path) {
        Ok(bytes) => FileState::from_bytes(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => FileState::absent(),
        Err(error) => panic!("snapshot {}: {error}", path.display()),
    }
}

fn capture_worktree(root: &Path) -> BTreeMap<String, FileState> {
    fn visit(root: &Path, directory: &Path, files: &mut BTreeMap<String, FileState>) {
        for entry in fs::read_dir(directory).expect("enumerate disposable worktree") {
            let entry = entry.expect("read disposable worktree entry");
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("worktree file is inside origin")
                .to_string_lossy()
                .replace('\\', "/");
            if relative == ".git" {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).expect("inspect disposable worktree entry");
            if metadata.is_dir() && !metadata.file_type().is_symlink() {
                visit(root, &path, files);
            } else {
                let bytes = if metadata.file_type().is_symlink() {
                    format!(
                        "symlink:{}",
                        fs::read_link(&path)
                            .expect("read worktree symlink")
                            .display()
                    )
                    .into_bytes()
                } else {
                    fs::read(&path).expect("read disposable worktree file")
                };
                files.insert(relative, FileState::from_bytes(bytes));
            }
        }
    }

    let mut files = BTreeMap::new();
    visit(root, root, &mut files);
    files
}

pub fn reported_child_path(record: &CommandRecord, cwd: &Path, sidequests_root: &Path) -> PathBuf {
    fn collect(value: &Value, cwd: &Path, sidequests_root: &Path, found: &mut BTreeSet<PathBuf>) {
        match value {
            Value::String(raw) => {
                let raw_path = PathBuf::from(raw);
                let candidate = if raw_path.is_absolute() {
                    raw_path
                } else {
                    cwd.join(raw_path)
                };
                if let Ok(canonical) = fs::canonicalize(candidate) {
                    if canonical != sidequests_root && canonical.starts_with(sidequests_root) {
                        found.insert(canonical);
                    }
                }
            }
            Value::Array(values) => {
                for value in values {
                    collect(value, cwd, sidequests_root, found);
                }
            }
            Value::Object(values) => {
                for value in values.values() {
                    collect(value, cwd, sidequests_root, found);
                }
            }
            _ => {}
        }
    }

    let envelope: Value = serde_json::from_str(&record.stdout).unwrap_or_else(|error| {
        panic!(
            "sidequest start stdout is not a JSON envelope: {error}; stdout={}",
            record.stdout
        )
    });
    let sidequests_root =
        fs::canonicalize(sidequests_root).expect("canonicalize owned sidequests root");
    let mut found = BTreeSet::new();
    collect(&envelope, cwd, &sidequests_root, &mut found);
    assert_eq!(
        found.len(),
        1,
        "expected one reported child below {}, got {found:?}; stdout={}",
        sidequests_root.display(),
        record.stdout
    );
    found.into_iter().next().expect("one reported child path")
}

pub fn json_contains_canonical_path(value: &Value, path: &Path) -> bool {
    fn collect(value: &Value, found: &mut Vec<PathBuf>) {
        match value {
            Value::String(raw) => found.push(PathBuf::from(raw)),
            Value::Array(values) => {
                for value in values {
                    collect(value, found);
                }
            }
            Value::Object(values) => {
                for value in values.values() {
                    collect(value, found);
                }
            }
            _ => {}
        }
    }

    let expected = fs::canonicalize(path).expect("canonicalize expected registry path");
    let mut candidates = Vec::new();
    collect(value, &mut candidates);
    candidates
        .into_iter()
        .any(|candidate| fs::canonicalize(candidate).is_ok_and(|candidate| candidate == expected))
}

pub fn pinned_oracle_evidence(oracle: &VerifiedOracle) -> Value {
    serde_json::json!({
        "root": oracle.root,
        "entrypoint": oracle.entrypoint,
        "manifestSha256": oracle.manifest_sha256,
        "payloadFiles": oracle.payload_files,
        "bundleFiles": oracle.bundle_files,
    })
}

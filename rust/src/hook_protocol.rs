use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const HOOK_PROTOCOL_VERSION: u8 = 1;
pub const HOOK_EXECUTOR_VERSION: &str = "1";
pub const DEFAULT_HOOK_CAPTURE_LIMIT: usize = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookPhase {
    Guard,
    Lifecycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookExecutorKind {
    Native,
    ApprovedHost,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookOutcome {
    Success,
    Failed,
    SpawnError,
    CaptureLimit,
    Timeout,
    Skipped,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookPlanV1 {
    pub protocol_version: u8,
    pub phase: HookPhase,
    pub hook_name: String,
    pub hook_path: PathBuf,
    pub argv: Vec<OsString>,
    pub stdin: Vec<u8>,
    pub cwd: PathBuf,
    pub env: BTreeMap<OsString, OsString>,
    pub capture_limit: usize,
    pub timeout: Option<Duration>,
}

impl HookPlanV1 {
    pub fn new(
        phase: HookPhase,
        hook_name: impl Into<String>,
        hook_path: impl Into<PathBuf>,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            protocol_version: HOOK_PROTOCOL_VERSION,
            phase,
            hook_name: hook_name.into(),
            hook_path: hook_path.into(),
            argv: Vec::new(),
            stdin: Vec::new(),
            cwd: cwd.into(),
            env: BTreeMap::new(),
            capture_limit: DEFAULT_HOOK_CAPTURE_LIMIT,
            timeout: None,
        }
    }

    pub fn with_argv(mut self, argv: impl IntoIterator<Item = impl Into<OsString>>) -> Self {
        self.argv = argv.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_stdin(mut self, stdin: impl Into<Vec<u8>>) -> Self {
        self.stdin = stdin.into();
        self
    }

    pub fn with_env(
        mut self,
        env: impl IntoIterator<Item = (impl Into<OsString>, impl Into<OsString>)>,
    ) -> Self {
        self.env = env
            .into_iter()
            .map(|(key, value)| (key.into(), value.into()))
            .collect();
        self
    }

    pub fn with_capture_limit(mut self, capture_limit: usize) -> Self {
        self.capture_limit = capture_limit;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRequestV1 {
    pub protocol_version: u8,
    pub invocation_id: String,
    pub executor: HookExecutorKind,
    pub plan: HookPlanV1,
}

impl HookRequestV1 {
    pub fn new(plan: HookPlanV1, executor: HookExecutorKind) -> Self {
        Self {
            protocol_version: HOOK_PROTOCOL_VERSION,
            invocation_id: Uuid::new_v4().to_string(),
            executor,
            plan,
        }
    }

    pub fn with_invocation_id(mut self, invocation_id: impl Into<String>) -> Self {
        self.invocation_id = invocation_id.into();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookResultV1 {
    pub protocol_version: u8,
    pub invocation_id: String,
    pub executor: HookExecutorKind,
    pub phase: HookPhase,
    pub hook: String,
    #[serde(rename = "hookDigest", skip_serializing_if = "Option::is_none")]
    pub hook_digest: Option<String>,
    pub ran: bool,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub output_preview: String,
    pub outcome: HookOutcome,
    pub error: Option<String>,
    pub skipped: Option<String>,
}

impl HookResultV1 {
    fn hook_digest(request: &HookRequestV1) -> Option<String> {
        digest_hook(&request.plan.hook_path).ok()
    }

    fn skipped(request: &HookRequestV1, reason: &str) -> Self {
        Self {
            protocol_version: HOOK_PROTOCOL_VERSION,
            invocation_id: request.invocation_id.clone(),
            executor: request.executor,
            phase: request.plan.phase,
            hook: request.plan.hook_name.clone(),
            hook_digest: Self::hook_digest(request),
            ran: false,
            exit_code: 0,
            duration_ms: 0,
            output_preview: String::new(),
            outcome: HookOutcome::Skipped,
            error: None,
            skipped: Some(reason.to_owned()),
        }
    }

    fn unsupported(request: &HookRequestV1, reason: impl Into<String>) -> Self {
        Self {
            protocol_version: HOOK_PROTOCOL_VERSION,
            invocation_id: request.invocation_id.clone(),
            executor: request.executor,
            phase: request.plan.phase,
            hook: request.plan.hook_name.clone(),
            hook_digest: Self::hook_digest(request),
            ran: false,
            exit_code: 0,
            duration_ms: 0,
            output_preview: String::new(),
            outcome: HookOutcome::Unsupported,
            error: Some(reason.into()),
            skipped: None,
        }
    }

    fn failed_to_start(request: &HookRequestV1, error: impl Into<String>) -> Self {
        Self {
            protocol_version: HOOK_PROTOCOL_VERSION,
            invocation_id: request.invocation_id.clone(),
            executor: request.executor,
            phase: request.plan.phase,
            hook: request.plan.hook_name.clone(),
            hook_digest: Self::hook_digest(request),
            ran: true,
            exit_code: 1,
            duration_ms: 0,
            output_preview: String::new(),
            outcome: HookOutcome::SpawnError,
            error: Some(error.into()),
            skipped: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum CaptureStream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
enum CaptureMessage {
    Chunk(CaptureStream, Vec<u8>),
    Closed,
    Error(String),
}

pub fn execute_hook(request: &HookRequestV1) -> HookResultV1 {
    match request.executor {
        HookExecutorKind::ApprovedHost => execute_approved_host(request),
        HookExecutorKind::Native => HookResultV1::unsupported(
            request,
            "native hook executor has no registered implementation",
        ),
        HookExecutorKind::Unsupported => {
            HookResultV1::unsupported(request, "hook executor is unsupported")
        }
    }
}

pub fn run_guard_hook(
    repo_root: &Path,
    hook_name: &str,
    argv: impl IntoIterator<Item = impl Into<OsString>>,
    stdin: impl Into<Vec<u8>>,
) -> Result<Option<HookResultV1>, String> {
    let result = run_guard_hook_result(repo_root, hook_name, argv, stdin);
    match result {
        None => Ok(None),
        Some(result) if result.outcome == HookOutcome::Success => Ok(Some(result)),
        Some(result) => Err(format_hook_failure(&result)),
    }
}

pub fn run_guard_hook_result(
    repo_root: &Path,
    hook_name: &str,
    argv: impl IntoIterator<Item = impl Into<OsString>>,
    stdin: impl Into<Vec<u8>>,
) -> Option<HookResultV1> {
    let (hook_path, provenance_error) = match lifecycle_hook_candidate_path(repo_root, hook_name) {
        Ok(path) => (path, None),
        Err(error) => (
            repo_root.join(".git").join("hooks").join(hook_name),
            Some(error),
        ),
    };
    if provenance_error.is_none() && !hook_path.is_file() {
        return None;
    }

    let plan = HookPlanV1::new(HookPhase::Guard, hook_name, hook_path, repo_root)
        .with_argv(argv)
        .with_stdin(stdin);
    let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);
    if let Some(error) = provenance_error {
        return Some(HookResultV1::failed_to_start(&request, error));
    }
    Some(execute_hook(&request))
}

pub fn run_reference_transaction_hook(
    repo_root: &Path,
    phase: &str,
    stdin: impl Into<Vec<u8>>,
) -> Result<Option<HookResultV1>, String> {
    run_guard_hook(
        repo_root,
        "reference-transaction",
        [phase.to_owned()],
        stdin,
    )
}

pub(crate) fn format_hook_failure(result: &HookResultV1) -> String {
    let outcome = match result.outcome {
        HookOutcome::Failed => format!("exited with status {}", result.exit_code),
        HookOutcome::SpawnError => "could not start".to_owned(),
        HookOutcome::CaptureLimit => "exceeded the output capture limit".to_owned(),
        HookOutcome::Timeout => "timed out".to_owned(),
        HookOutcome::Skipped => "was skipped".to_owned(),
        HookOutcome::Unsupported => "is unsupported".to_owned(),
        HookOutcome::Success => "succeeded".to_owned(),
    };
    let detail = result
        .error
        .as_deref()
        .map(|error| format!(": {error}"))
        .unwrap_or_default();
    let output = if result.output_preview.is_empty() {
        String::new()
    } else {
        format!("; output: {}", result.output_preview)
    };
    format!("{} hook {}{}{}", result.hook, outcome, detail, output)
}

fn execute_approved_host(request: &HookRequestV1) -> HookResultV1 {
    let started = Instant::now();
    let plan = &request.plan;
    if plan.protocol_version != HOOK_PROTOCOL_VERSION
        || request.protocol_version != HOOK_PROTOCOL_VERSION
    {
        return HookResultV1::failed_to_start(
            request,
            format!(
                "unsupported hook protocol version: plan={}, request={}",
                plan.protocol_version, request.protocol_version
            ),
        );
    }
    if !plan.hook_path.is_file() {
        return HookResultV1::unsupported(
            request,
            format!("hook file does not exist: {}", plan.hook_path.display()),
        );
    }
    if !plan.cwd.is_dir() {
        return HookResultV1::failed_to_start(
            request,
            format!(
                "hook working directory does not exist: {}",
                plan.cwd.display()
            ),
        );
    }

    let hook_digest = match digest_hook(&plan.hook_path) {
        Ok(digest) => digest,
        Err(error) => return HookResultV1::failed_to_start(request, error),
    };
    let mut command = match build_host_command(plan) {
        Ok(command) => command,
        Err(error) => return HookResultV1::failed_to_start(request, error),
    };

    command
        .current_dir(&plan.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .envs(plan.env.iter());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return HookResultV1::failed_to_start(request, error.to_string()),
    };

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(error) = stdin.write_all(&plan.stdin) {
            let _ = child.kill();
            return HookResultV1::failed_to_start(request, error.to_string());
        }
    }

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (sender, receiver) = mpsc::channel();
    let mut reader_count = 0;
    if let Some(stdout) = stdout {
        spawn_reader(stdout, CaptureStream::Stdout, sender.clone());
        reader_count += 1;
    }
    if let Some(stderr) = stderr {
        spawn_reader(stderr, CaptureStream::Stderr, sender);
        reader_count += 1;
    }

    let mut captured_stdout = Vec::new();
    let mut captured_stderr = Vec::new();
    let mut capture_error = None;
    let mut capture_limit_hit = false;
    let mut timed_out = false;
    let mut closed_readers = 0;
    let mut kill_sent = false;

    while closed_readers < reader_count {
        let message = if let Some(timeout) = plan.timeout {
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                timed_out = true;
                kill_child(&mut child, &mut kill_sent);
                receiver.recv().ok()
            } else {
                match receiver.recv_timeout(remaining) {
                    Ok(message) => Some(message),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        timed_out = true;
                        kill_child(&mut child, &mut kill_sent);
                        receiver.recv().ok()
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => None,
                }
            }
        } else {
            receiver.recv().ok()
        };

        let Some(message) = message else {
            break;
        };
        match message {
            CaptureMessage::Chunk(stream, bytes) => {
                if capture_limit_hit {
                    continue;
                }
                let output = match stream {
                    CaptureStream::Stdout => &mut captured_stdout,
                    CaptureStream::Stderr => &mut captured_stderr,
                };
                let remaining = plan.capture_limit.saturating_sub(output.len());
                if bytes.len() > remaining {
                    output.extend_from_slice(&bytes[..remaining]);
                    capture_limit_hit = true;
                    kill_child(&mut child, &mut kill_sent);
                } else {
                    output.extend_from_slice(&bytes);
                }
            }
            CaptureMessage::Closed => {
                closed_readers += 1;
            }
            CaptureMessage::Error(error) => {
                capture_error = Some(error);
                kill_child(&mut child, &mut kill_sent);
            }
        }
    }

    let status = child.wait();
    let duration_ms = started.elapsed().as_millis() as u64;
    let output_preview = combine_output(&captured_stdout, &captured_stderr);
    let exit_code = match status {
        Ok(status) => status.code().unwrap_or(1),
        Err(_) => 1,
    };
    let (outcome, error) = if timed_out {
        (
            HookOutcome::Timeout,
            Some("hook execution timed out".to_owned()),
        )
    } else if capture_limit_hit {
        (
            HookOutcome::CaptureLimit,
            Some(format!(
                "hook output exceeded the {} byte capture limit",
                plan.capture_limit
            )),
        )
    } else if let Some(error) = capture_error {
        (HookOutcome::Failed, Some(error))
    } else if exit_code == 0 {
        (HookOutcome::Success, None)
    } else {
        (HookOutcome::Failed, None)
    };

    HookResultV1 {
        protocol_version: HOOK_PROTOCOL_VERSION,
        invocation_id: request.invocation_id.clone(),
        executor: request.executor,
        phase: plan.phase,
        hook: plan.hook_name.clone(),
        hook_digest: Some(hook_digest),
        ran: true,
        exit_code,
        duration_ms,
        output_preview,
        outcome,
        error,
        skipped: None,
    }
}

impl HookResultV1 {
    pub fn journal_entry(&self) -> crate::journal::JournalLifecycleHook {
        crate::journal::JournalLifecycleHook {
            hook: self.hook.clone(),
            ran: self.ran,
            exit_code: self.exit_code,
            duration_ms: self.duration_ms,
            skipped: self.skipped.clone(),
            protocol_version: Some(self.protocol_version),
            executor: Some(
                match self.executor {
                    HookExecutorKind::Native => "native",
                    HookExecutorKind::ApprovedHost => "approvedHost",
                    HookExecutorKind::Unsupported => "unsupported",
                }
                .to_owned(),
            ),
            executor_version: Some(HOOK_EXECUTOR_VERSION.to_owned()),
            hook_digest: self.hook_digest.clone(),
            invocation_id: Some(self.invocation_id.clone()),
            phase: Some(
                match self.phase {
                    HookPhase::Guard => "guard",
                    HookPhase::Lifecycle => "lifecycle",
                }
                .to_owned(),
            ),
            completion: Some(
                match self.outcome {
                    HookOutcome::Success => "success",
                    HookOutcome::Failed => "failed",
                    HookOutcome::SpawnError => "spawnError",
                    HookOutcome::CaptureLimit => "captureLimit",
                    HookOutcome::Timeout => "timeout",
                    HookOutcome::Skipped => "skipped",
                    HookOutcome::Unsupported => "unsupported",
                }
                .to_owned(),
            ),
            output_preview: (!self.output_preview.is_empty()).then(|| self.output_preview.clone()),
            warning: (self.ran && self.exit_code != 0)
                .then(|| format!("{} hook exited {}", self.hook, self.exit_code)),
            error: self.error.clone(),
            extra: BTreeMap::new(),
        }
    }
}

pub fn lifecycle_hooks_enabled(repo_root: &Path) -> Result<bool, String> {
    let config_path =
        crate::workspace_paths::WorkspacePaths::from_repo_root(repo_root).config_path();
    let contents = match fs::read_to_string(&config_path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => {
            return Err(format!(
                "could not read lifecycle hook configuration {}: {error}",
                config_path.display()
            ))
        }
    };
    let value: Value = serde_json::from_str(&contents).map_err(|error| {
        format!(
            "could not parse lifecycle hook configuration {}: {error}",
            config_path.display()
        )
    })?;
    let Some(entry) = value.get("lifecycleHooks") else {
        return Ok(true);
    };
    let Some(enabled) = entry.get("enabled") else {
        return Ok(true);
    };
    match enabled {
        Value::Bool(enabled) => Ok(*enabled),
        Value::String(enabled) => Ok(!enabled.trim().eq_ignore_ascii_case("false")),
        _ => Err(format!(
            "lifecycleHooks.enabled must be a boolean or string in {}",
            config_path.display()
        )),
    }
}

fn lifecycle_hooks_dir(repo_root: &Path) -> Result<PathBuf, String> {
    let workspace = crate::workspace_paths::WorkspacePaths::from_repo_root(repo_root);
    let metadata_path = workspace.git_interlock_meta_path();
    match fs::symlink_metadata(workspace.root()) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(format!(
                "Git workspace must be a non-redirected directory: {}",
                workspace.root().display()
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "could not inspect Git workspace {}: {error}",
                workspace.root().display()
            ))
        }
    }
    match fs::symlink_metadata(&metadata_path) {
        Ok(metadata) if metadata.file_type().is_file() => {}
        Ok(_) => {
            return Err(format!(
                "Git interlock provenance must be a non-redirected regular file: {}",
                metadata_path.display()
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let repository = crate::git_engine::GitRepository::discover(repo_root)
                .map_err(|error| error.to_string())?;
            let common_hooks = repository.info().common_git_dir.join("hooks");
            if crate::interlock::legacy_hooks_dir(repo_root)
                .map_err(|error| error.to_string())?
                .is_some()
            {
                return Ok(common_hooks);
            }
            let configured = repository
                .local_config_value("core.hooksPath")
                .map_err(|error| error.to_string())?;
            if configured
                .as_deref()
                .is_some_and(|value| is_managed_hooks_path(repo_root, value))
            {
                return Err(format!(
                    "missing Git interlock provenance at {}; restore the original provenance before dispatching managed hooks",
                    metadata_path.display()
                ));
            }
            return Ok(common_hooks);
        }
        Err(error) => {
            return Err(format!(
                "could not inspect Git interlock provenance {}: {error}",
                metadata_path.display()
            ))
        }
    };
    let metadata = crate::interlock_meta::read_interlock_provenance(&metadata_path)
        .map_err(|error| error.to_string())?;
    let hooks_dir = prior_hooks_dir(repo_root, &metadata)?;
    let repository =
        crate::git_engine::GitRepository::discover(repo_root).map_err(|error| error.to_string())?;
    let origin = repository
        .info()
        .common_git_dir
        .parent()
        .ok_or("common Git directory has no parent")?;
    let origin_workspace = crate::workspace_paths::WorkspacePaths::from_repo_root(origin);
    if !crate::interlock::paths_equal(&hooks_dir, &origin_workspace.git_interlock_hooks_dir()) {
        return Ok(hooks_dir);
    }
    if crate::interlock::paths_equal(repo_root, origin) {
        return Err("cyclic Git interlock prior hooks path".to_owned());
    }

    // Linked worktrees can inherit the main repository's managed dispatcher.
    // Authenticate its provenance before selecting the original hooks.
    let origin_metadata = crate::interlock_meta::read_interlock_provenance(
        &origin_workspace.git_interlock_meta_path(),
    )
    .map_err(|error| error.to_string())?;
    let original_hooks = prior_hooks_dir(origin, &origin_metadata)?;
    if crate::interlock::paths_equal(&original_hooks, &origin_workspace.git_interlock_hooks_dir())
        || crate::interlock::paths_equal(&original_hooks, &workspace.git_interlock_hooks_dir())
    {
        return Err("cyclic Git interlock prior hooks path".to_owned());
    }
    Ok(original_hooks)
}

fn is_managed_hooks_path(repo_root: &Path, configured: &str) -> bool {
    let configured = Path::new(configured.trim());
    let path = crate::interlock::normalize_path(&if configured.is_absolute() {
        configured.to_path_buf()
    } else {
        repo_root.join(configured)
    });
    path.file_name().is_some_and(|name| name == "git-hooks")
        && path
            .parent()
            .is_some_and(|parent| parent.file_name().is_some_and(|name| name == ".sd"))
}

fn prior_hooks_dir(
    repo_root: &Path,
    metadata: &crate::interlock_meta::InterlockProvenance,
) -> Result<PathBuf, String> {
    let workspace = crate::workspace_paths::WorkspacePaths::from_repo_root(repo_root);
    if !crate::interlock::valid_provenance(
        metadata,
        repo_root,
        &workspace.git_interlock_hooks_dir(),
    ) {
        return Err(format!(
            "invalid Git interlock provenance at {}",
            workspace.git_interlock_meta_path().display()
        ));
    }
    if metadata.prior_hooks_path().is_empty() {
        let repository = crate::git_engine::GitRepository::discover(repo_root)
            .map_err(|error| error.to_string())?;
        Ok(repository.info().common_git_dir.join("hooks"))
    } else {
        Ok(crate::interlock::provenance_prior_path(metadata, repo_root))
    }
}

fn lifecycle_hook_candidate_path(repo_root: &Path, hook_name: &str) -> Result<PathBuf, String> {
    Ok(lifecycle_hooks_dir(repo_root)?.join(hook_name))
}

pub fn lifecycle_hook_path(repo_root: &Path, hook_name: &str) -> Result<Option<PathBuf>, String> {
    let path = lifecycle_hook_candidate_path(repo_root, hook_name)?;
    Ok(path.is_file().then_some(path))
}

pub fn run_lifecycle_hook(
    repo_root: &Path,
    hook_name: &str,
    argv: impl IntoIterator<Item = impl Into<OsString>>,
    no_hooks: bool,
    preview: bool,
) -> Option<HookResultV1> {
    let (hook_path, provenance_error) = match lifecycle_hook_candidate_path(repo_root, hook_name) {
        Ok(path) => (path, None),
        Err(error) => (
            repo_root.join(".git").join("hooks").join(hook_name),
            Some(error),
        ),
    };
    let plan =
        HookPlanV1::new(HookPhase::Lifecycle, hook_name, hook_path, repo_root).with_argv(argv);
    let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);
    if no_hooks {
        return Some(HookResultV1::skipped(&request, "flag"));
    }
    let config_enabled = match lifecycle_hooks_enabled(repo_root) {
        Ok(enabled) => enabled,
        Err(error) => {
            return Some(HookResultV1::failed_to_start(&request, error));
        }
    };
    if !config_enabled {
        return Some(HookResultV1::skipped(&request, "config"));
    }
    if preview {
        return Some(HookResultV1::skipped(&request, "preview"));
    }
    if let Some(error) = provenance_error {
        return Some(HookResultV1::failed_to_start(&request, error));
    }
    if !request.plan.hook_path.is_file() {
        return Some(HookResultV1::skipped(&request, "missing"));
    }
    Some(execute_hook(&request))
}

fn build_host_command(plan: &HookPlanV1) -> Result<Command, String> {
    if cfg!(windows) {
        let shell = resolve_git_shell()?;
        let mut command = Command::new(shell);
        command.arg(&plan.hook_path);
        command.args(&plan.argv);
        Ok(command)
    } else {
        let mut command = Command::new(&plan.hook_path);
        command.args(&plan.argv);
        Ok(command)
    }
}

fn resolve_git_shell() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for entry in std::env::split_paths(&path) {
            add_shell_candidates(&mut candidates, &entry);
        }
    }
    for variable in [
        "GIT_EXEC_PATH",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
    ] {
        if let Some(value) = std::env::var_os(variable) {
            let entry = PathBuf::from(value);
            if variable == "GIT_EXEC_PATH" {
                add_shell_candidates(&mut candidates, &entry);
            } else {
                add_shell_candidates(&mut candidates, &entry.join("Git"));
            }
        }
    }
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err("Git's sh.exe was not found on PATH".to_owned())
}

fn add_shell_candidates(candidates: &mut Vec<PathBuf>, start: &Path) {
    let mut current = Some(start);
    for _ in 0..5 {
        let Some(directory) = current else {
            break;
        };
        candidates.push(directory.join("sh.exe"));
        candidates.push(directory.join("bin").join("sh.exe"));
        candidates.push(directory.join("usr").join("bin").join("sh.exe"));
        current = directory.parent();
    }
}

fn spawn_reader<R>(mut reader: R, stream: CaptureStream, sender: Sender<CaptureMessage>)
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut buffer = [0_u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => {
                    let _ = sender.send(CaptureMessage::Closed);
                    return;
                }
                Ok(count) => {
                    if sender
                        .send(CaptureMessage::Chunk(stream, buffer[..count].to_vec()))
                        .is_err()
                    {
                        return;
                    }
                }
                Err(error) => {
                    let _ = sender.send(CaptureMessage::Error(error.to_string()));
                    return;
                }
            }
        }
    });
}

fn kill_child(child: &mut std::process::Child, kill_sent: &mut bool) {
    if !*kill_sent {
        let _ = child.kill();
        *kill_sent = true;
    }
}

fn combine_output(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    [stdout.trim(), stderr.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn digest_hook(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path)
        .map_err(|error| format!("could not read hook for digest {}: {error}", path.display()))?;
    let digest = Sha256::digest(bytes);
    Ok(format!(
        "sha256:{}",
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-hook-protocol-{label}-{unique}"));
        fs::create_dir_all(&root).expect("create hook protocol test directory");
        root
    }

    fn write_hook(root: &Path, body: &str) -> PathBuf {
        let hook = root.join("post-checkout");
        fs::write(&hook, body).expect("write hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook)
                .expect("read hook metadata")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions).expect("make hook executable");
        }
        hook
    }

    #[test]
    fn approved_host_executor_preserves_argv_stdin_and_output() {
        let root = temp_root("contract");
        let hook = write_hook(
            &root,
            "#!/bin/sh\nprintf '%s|%s|%s|%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"\ncat\n",
        );
        let plan = HookPlanV1::new(HookPhase::Lifecycle, "post-checkout", hook, &root)
            .with_argv(["old", "new", "1"])
            .with_stdin(b"stdin payload\n".to_vec());
        let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost)
            .with_invocation_id("invocation-contract");

        let result = execute_hook(&request);

        assert_eq!(result.protocol_version, HOOK_PROTOCOL_VERSION);
        assert_eq!(result.invocation_id, "invocation-contract");
        assert_eq!(result.executor, HookExecutorKind::ApprovedHost);
        assert_eq!(result.phase, HookPhase::Lifecycle);
        assert_eq!(result.hook, "post-checkout");
        assert!(result
            .hook_digest
            .as_deref()
            .is_some_and(|digest| digest.starts_with("sha256:")));
        assert!(result.ran);
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.outcome, HookOutcome::Success);
        assert!(result.output_preview.contains("3|old|new|1\nstdin payload"));
        let journal = result.journal_entry();
        assert_eq!(journal.executor.as_deref(), Some("approvedHost"));
        assert_eq!(journal.phase.as_deref(), Some("lifecycle"));
        assert_eq!(journal.completion.as_deref(), Some("success"));
        assert_eq!(
            journal.invocation_id.as_deref(),
            Some("invocation-contract")
        );
        assert_eq!(journal.hook_digest, result.hook_digest);

        fs::remove_dir_all(root).expect("remove hook protocol test directory");
    }

    #[test]
    fn unsupported_executor_refuses_before_process_launch() {
        let root = temp_root("unsupported");
        let hook = root.join("missing-hook");
        let plan = HookPlanV1::new(HookPhase::Guard, "pre-commit", hook, &root);
        let request = HookRequestV1::new(plan, HookExecutorKind::Unsupported);

        let result = execute_hook(&request);

        assert!(!result.ran);
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.outcome, HookOutcome::Unsupported);
        assert!(result
            .error
            .as_deref()
            .is_some_and(|error| error.contains("unsupported")));

        fs::remove_dir_all(root).expect("remove hook protocol test directory");
    }

    #[test]
    fn guard_hook_requires_success_and_reports_failure_details() -> Result<(), git2::Error> {
        let root = temp_root("guard-failure");
        git2::Repository::init(&root)?;
        let hooks_dir = root.join(".git").join("hooks");
        fs::create_dir_all(&hooks_dir).expect("create guard hook directory");
        let hook = hooks_dir.join("pre-commit");
        fs::write(&hook, "#!/bin/sh\nprintf 'guard output\\n' >&2\nexit 9\n")
            .expect("write guard hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook)
                .expect("read guard hook metadata")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions).expect("make guard hook executable");
        }

        let error = run_guard_hook(
            &root,
            "pre-commit",
            std::iter::empty::<String>(),
            Vec::new(),
        )
        .expect_err("a failing guard hook must be rejected");

        assert!(error.contains("pre-commit hook exited with status 9"));
        assert!(error.contains("guard output"));
        fs::remove_dir_all(root).expect("remove guard hook test directory");
        Ok(())
    }

    #[test]
    fn missing_lifecycle_hook_is_reported_as_skipped() -> Result<(), git2::Error> {
        let root = temp_root("missing-lifecycle");
        git2::Repository::init(&root)?;

        let result = run_lifecycle_hook(&root, "post-merge", ["0"], false, false)
            .expect("missing lifecycle hooks still produce a result");

        assert!(!result.ran);
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.outcome, HookOutcome::Skipped);
        assert_eq!(result.skipped.as_deref(), Some("missing"));

        fs::remove_dir_all(root).expect("remove hook protocol test directory");
        Ok(())
    }

    #[test]
    fn lifecycle_hook_skip_reasons_cover_flag_preview_and_config() {
        let root = temp_root("lifecycle-skips");
        let hooks_dir = root.join(".git").join("hooks");
        fs::create_dir_all(&hooks_dir).expect("create lifecycle skip hooks directory");
        let hook = hooks_dir.join("post-merge");
        fs::write(&hook, "#!/bin/sh\nexit 0\n").expect("write lifecycle skip hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook)
                .expect("read lifecycle skip hook metadata")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions).expect("make lifecycle skip hook executable");
        }

        let flag =
            run_lifecycle_hook(&root, "post-merge", ["0"], true, false).expect("flag skip result");
        assert_eq!(flag.outcome, HookOutcome::Skipped);
        assert_eq!(flag.skipped.as_deref(), Some("flag"));

        let preview = run_lifecycle_hook(&root, "post-merge", ["0"], false, true)
            .expect("preview skip result");
        assert_eq!(preview.outcome, HookOutcome::Skipped);
        assert_eq!(preview.skipped.as_deref(), Some("preview"));

        let config_dir = root.join(".sd");
        fs::create_dir_all(&config_dir).expect("create lifecycle skip config directory");
        fs::write(
            config_dir.join("config.json"),
            br#"{"lifecycleHooks":{"enabled":false}}"#,
        )
        .expect("disable lifecycle hooks in config");
        let config = run_lifecycle_hook(&root, "post-merge", ["0"], false, false)
            .expect("config skip result");
        assert_eq!(config.outcome, HookOutcome::Skipped);
        assert_eq!(config.skipped.as_deref(), Some("config"));

        fs::remove_dir_all(root).expect("remove lifecycle skip test directory");
    }

    #[test]
    fn capture_limit_kills_a_hook_that_exceeds_the_declared_bound() {
        let root = temp_root("capture-limit");
        let hook = write_hook(
            &root,
            "#!/bin/sh\nprintf '0123456789abcdef0123456789abcdef\\n'\n",
        );
        let plan =
            HookPlanV1::new(HookPhase::Lifecycle, "post-merge", hook, &root).with_capture_limit(8);
        let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);

        let result = execute_hook(&request);

        assert!(result.ran);
        assert_eq!(result.exit_code, 1);
        assert_eq!(result.outcome, HookOutcome::CaptureLimit);
        assert!(result.output_preview.len() <= 8);

        fs::remove_dir_all(root).expect("remove hook protocol test directory");
    }
}

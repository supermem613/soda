use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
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

pub fn execute_hook(request: &HookRequestV1) -> HookResultV1 {
    let _sample = crate::perf::sample("hook:run");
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
        Some(result) if result.guard_succeeded() => Ok(Some(result)),
        Some(result) => Err(format_hook_failure(&result)),
    }
}

pub fn run_guard_hook_result(
    repo_root: &Path,
    hook_name: &str,
    argv: impl IntoIterator<Item = impl Into<OsString>>,
    stdin: impl Into<Vec<u8>>,
) -> Option<HookResultV1> {
    run_guard_hook_result_internal(repo_root, None, hook_name, || {
        Ok::<_, std::convert::Infallible>((
            argv.into_iter().map(Into::into).collect(),
            stdin.into(),
        ))
    })
    .unwrap_or_else(|never| match never {})
}

/// Runs a guard hook without opening the repository again.
pub(crate) fn run_guard_hook_result_with_repository(
    repository: &crate::git_engine::GitRepository,
    repo_root: &Path,
    hook_name: &str,
    argv: impl IntoIterator<Item = impl Into<OsString>>,
    stdin: impl Into<Vec<u8>>,
) -> Option<HookResultV1> {
    run_guard_hook_result_internal(repo_root, Some(repository), hook_name, || {
        Ok::<_, std::convert::Infallible>((
            argv.into_iter().map(Into::into).collect(),
            stdin.into(),
        ))
    })
    .unwrap_or_else(|never| match never {})
}

/// Runs a guard hook using an already-open `GitRepository` and lazily builds
/// argv/stdin only when the hook candidate exists or needs provenance reporting.
pub fn run_guard_hook_result_for_repository<E>(
    repository: &crate::git_engine::GitRepository,
    repo_root: &Path,
    hook_name: &str,
    build_payload: impl FnOnce() -> Result<(Vec<OsString>, Vec<u8>), E>,
) -> Result<Option<HookResultV1>, E> {
    run_guard_hook_result_internal(repo_root, Some(repository), hook_name, build_payload)
}

fn run_guard_hook_result_internal<E>(
    repo_root: &Path,
    repository: Option<&crate::git_engine::GitRepository>,
    hook_name: &str,
    build_payload: impl FnOnce() -> Result<(Vec<OsString>, Vec<u8>), E>,
) -> Result<Option<HookResultV1>, E> {
    let (hook_path, provenance_error, developer_disabled) =
        match lifecycle_hook_candidate_path_with_repository(repo_root, repository, hook_name) {
            Ok(LifecycleHookCandidate::Path(path)) => (path, None, false),
            Ok(LifecycleHookCandidate::DeveloperDisabled) => (
                repo_root.join(".sd").join("git-hooks").join(hook_name),
                None,
                true,
            ),
            Err(error) => (
                repo_root.join(".git").join("hooks").join(hook_name),
                Some(error),
                false,
            ),
        };
    if provenance_error.is_none() && !developer_disabled && !hook_path.is_file() {
        return Ok(None);
    }

    let (argv, stdin) = build_payload()?;
    let plan = HookPlanV1::new(HookPhase::Guard, hook_name, hook_path, repo_root)
        .with_argv(argv)
        .with_stdin(stdin);
    let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);
    if developer_disabled {
        return Ok(Some(HookResultV1::skipped(&request, "developer-disabled")));
    }
    if let Some(error) = provenance_error {
        return Ok(Some(HookResultV1::failed_to_start(&request, error)));
    }
    Ok(Some(execute_hook(&request)))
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

    command.current_dir(&plan.cwd).envs(plan.env.iter());

    let timeout = plan
        .timeout
        .unwrap_or(crate::owned_process::DEFAULT_TIMEOUT);
    let input = (!plan.stdin.is_empty()).then(|| plan.stdin.clone());
    let output = crate::owned_process::run_prepared_optional_input(command, input, timeout);
    let captured_stdout = output.stdout;
    let captured_stderr = output.stderr;
    let duration_ms = output.duration_ms;
    let capture_limit_hit = output.capture_limit_hit
        || captured_stdout.len().saturating_add(captured_stderr.len()) > plan.capture_limit;
    let exit_code = if capture_limit_hit {
        1
    } else if output.timed_out {
        124
    } else if output.status == -1 {
        1
    } else {
        output.status
    };
    let mut output_preview = combine_output(&captured_stdout, &captured_stderr);
    if capture_limit_hit {
        output_preview = truncate_preview(output_preview, plan.capture_limit);
    }
    let (outcome, error) = if capture_limit_hit {
        (
            HookOutcome::CaptureLimit,
            Some(format!(
                "hook output exceeded the {} byte capture limit",
                plan.capture_limit
            )),
        )
    } else if output.timed_out {
        (
            HookOutcome::Timeout,
            Some("hook execution timed out".to_owned()),
        )
    } else if output.status == -1 {
        (
            HookOutcome::SpawnError,
            Some(if captured_stderr.is_empty() {
                "hook process could not start".to_owned()
            } else {
                String::from_utf8_lossy(&captured_stderr).trim().to_owned()
            }),
        )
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
    pub(crate) fn guard_succeeded(&self) -> bool {
        self.outcome == HookOutcome::Success
            || (self.outcome == HookOutcome::Skipped
                && self.skipped.as_deref() == Some("developer-disabled"))
    }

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

enum LifecycleHooksResolution {
    Directory(PathBuf),
    DeveloperDisabled,
}

fn lifecycle_hooks_dir_with_repository(
    repo_root: &Path,
    open_repository: Option<&crate::git_engine::GitRepository>,
) -> Result<LifecycleHooksResolution, String> {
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
            let discovered;
            let repository = match open_repository {
                Some(repository) => repository,
                None => {
                    discovered = crate::git_engine::GitRepository::discover(repo_root)
                        .map_err(|error| error.to_string())?;
                    &discovered
                }
            };
            let common_hooks = repository.info().common_git_dir.join("hooks");
            if crate::interlock::legacy_hooks_dir_for_doctor(repo_root)
                .map_err(|error| error.to_string())?
                .is_some()
            {
                return Err(format!(
                    "legacy Git interlock without provenance at {} is unsupported; run `sd doctor fix` to migrate",
                    metadata_path.display()
                ));
            }
            let configured = repository
                .local_config_value("core.hooksPath")
                .map_err(|error| error.to_string())?;
            if configured
                .as_deref()
                .is_some_and(|value| is_managed_hooks_path(repo_root, value))
            {
                let disabled = crate::interlock::inspect_developer_git_interlock(repo_root)
                    .map_err(|error| error.to_string())?;
                if disabled.disabled {
                    return Ok(LifecycleHooksResolution::DeveloperDisabled);
                }
                return Err(format!(
                    "missing Git interlock provenance at {}; restore the original provenance before dispatching managed hooks",
                    metadata_path.display()
                ));
            }
            return Ok(LifecycleHooksResolution::Directory(common_hooks));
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
    let hooks_dir = prior_hooks_dir_with_repository(repo_root, open_repository, &metadata)?;
    crate::interlock::resolve_prior_hooks_policy(repo_root, &hooks_dir.to_string_lossy(), false)
        .map(|(path, _)| LifecycleHooksResolution::Directory(path))
        .map_err(|error| error.to_string())
}

fn is_managed_hooks_path(repo_root: &Path, configured: &str) -> bool {
    let configured = Path::new(configured.trim());
    let path = crate::interlock::normalize_path(&if configured.is_absolute() {
        configured.to_path_buf()
    } else {
        repo_root.join(configured)
    });
    crate::interlock::managed_hooks_owner(&path).is_some()
}

fn prior_hooks_dir_with_repository(
    repo_root: &Path,
    open_repository: Option<&crate::git_engine::GitRepository>,
    metadata: &crate::interlock_meta::InterlockMetadata,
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
    if metadata.prior_hooks_path.is_empty() {
        let discovered;
        let repository = match open_repository {
            Some(repository) => repository,
            None => {
                discovered = crate::git_engine::GitRepository::discover(repo_root)
                    .map_err(|error| error.to_string())?;
                &discovered
            }
        };
        Ok(repository.info().common_git_dir.join("hooks"))
    } else {
        Ok(crate::interlock::provenance_prior_path(metadata, repo_root))
    }
}

enum LifecycleHookCandidate {
    Path(PathBuf),
    DeveloperDisabled,
}

fn lifecycle_hook_candidate_path(
    repo_root: &Path,
    hook_name: &str,
) -> Result<LifecycleHookCandidate, String> {
    lifecycle_hook_candidate_path_with_repository(repo_root, None, hook_name)
}

fn lifecycle_hook_candidate_path_with_repository(
    repo_root: &Path,
    open_repository: Option<&crate::git_engine::GitRepository>,
    hook_name: &str,
) -> Result<LifecycleHookCandidate, String> {
    let _sample = crate::perf::sample("hook:lookup");
    match lifecycle_hooks_dir_with_repository(repo_root, open_repository)? {
        LifecycleHooksResolution::Directory(path) => {
            Ok(LifecycleHookCandidate::Path(path.join(hook_name)))
        }
        LifecycleHooksResolution::DeveloperDisabled => {
            Ok(LifecycleHookCandidate::DeveloperDisabled)
        }
    }
}

pub fn lifecycle_hook_path(repo_root: &Path, hook_name: &str) -> Result<Option<PathBuf>, String> {
    lifecycle_hook_path_with_repository(repo_root, hook_name, None)
}

pub(crate) fn lifecycle_hook_path_with_repository(
    repo_root: &Path,
    hook_name: &str,
    open_repository: Option<&crate::git_engine::GitRepository>,
) -> Result<Option<PathBuf>, String> {
    match lifecycle_hook_candidate_path_with_repository(repo_root, open_repository, hook_name)? {
        LifecycleHookCandidate::Path(path) => Ok(path.is_file().then_some(path)),
        LifecycleHookCandidate::DeveloperDisabled => Ok(None),
    }
}

pub fn run_lifecycle_hook(
    repo_root: &Path,
    hook_name: &str,
    argv: impl IntoIterator<Item = impl Into<OsString>>,
    no_hooks: bool,
    preview: bool,
) -> Option<HookResultV1> {
    let (hook_path, provenance_error, developer_disabled) =
        match lifecycle_hook_candidate_path(repo_root, hook_name) {
            Ok(LifecycleHookCandidate::Path(path)) => (path, None, false),
            Ok(LifecycleHookCandidate::DeveloperDisabled) => (
                repo_root.join(".sd").join("git-hooks").join(hook_name),
                None,
                true,
            ),
            Err(error) => (
                repo_root.join(".git").join("hooks").join(hook_name),
                Some(error),
                false,
            ),
        };
    let plan =
        HookPlanV1::new(HookPhase::Lifecycle, hook_name, hook_path, repo_root).with_argv(argv);
    let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);
    if no_hooks {
        return Some(HookResultV1::skipped(&request, "flag"));
    }
    if developer_disabled {
        return Some(HookResultV1::skipped(&request, "developer-disabled"));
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
    #[cfg(windows)]
    {
        for candidate in [
            r"C:\Program Files\Git\bin\sh.exe",
            r"C:\Program Files\Git\usr\bin\sh.exe",
            r"C:\Program Files (x86)\Git\bin\sh.exe",
            r"C:\Program Files (x86)\Git\usr\bin\sh.exe",
        ] {
            candidates.push(PathBuf::from(candidate));
        }
    }
    #[cfg(unix)]
    {
        for candidate in ["/bin/sh", "/usr/bin/sh", "/bin/bash", "/usr/bin/bash"] {
            candidates.push(PathBuf::from(candidate));
        }
    }
    resolve_posix_shell_from(std::env::var_os("PATH").as_deref(), &candidates)
}

fn is_valid_posix_shell_interpreter(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    #[cfg(windows)]
    {
        /* WHY: On Windows, `System32\bash.exe` and `WindowsApps\bash.exe` are WSL launchers that
        cannot execute native Windows hook paths. Accept only native `sh.exe` (Git/MSYS/Cygwin). */
        name.eq_ignore_ascii_case("sh.exe")
    }
    #[cfg(not(windows))]
    {
        matches!(name, "sh" | "bash")
    }
}

fn resolve_posix_shell_from(
    path_env: Option<&std::ffi::OsStr>,
    fallback_candidates: &[PathBuf],
) -> Result<PathBuf, String> {
    if let Some(path_env) = path_env {
        #[cfg(windows)]
        let shell_names = ["sh.exe"];
        #[cfg(not(windows))]
        let shell_names = ["sh", "bash"];

        #[cfg(windows)]
        let mut git_sibling_candidates = Vec::new();
        for dir in std::env::split_paths(path_env) {
            if !dir.is_absolute() {
                continue;
            }
            for shell_name in shell_names {
                let candidate = dir.join(shell_name);
                if is_valid_posix_shell_interpreter(&candidate) {
                    return Ok(candidate);
                }
            }
            #[cfg(windows)]
            if dir.join("git.exe").is_file() {
                if let Some(git_root) = dir.parent() {
                    git_sibling_candidates.push(git_root.join("bin").join("sh.exe"));
                    git_sibling_candidates.push(git_root.join("usr").join("bin").join("sh.exe"));
                }
            }
        }
        #[cfg(windows)]
        for candidate in git_sibling_candidates {
            if is_valid_posix_shell_interpreter(&candidate) {
                return Ok(candidate);
            }
        }
    }

    for candidate in fallback_candidates {
        if is_valid_posix_shell_interpreter(candidate) {
            return Ok(candidate.clone());
        }
    }

    Err(
        "no valid POSIX sh interpreter was found on PATH or standard install locations; refusing to fall back to a non-POSIX shell"
            .to_owned(),
    )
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

fn truncate_preview(preview: String, capture_limit: usize) -> String {
    let mut end = 0;
    for (index, character) in preview.char_indices() {
        let next = index + character.len_utf8();
        if next > capture_limit {
            break;
        }
        end = next;
    }
    preview[..end].to_owned()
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
    use crate::test_support::{Required, RequiredErr};
    use std::fs;
    use std::path::Path;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "soda-hook-protocol-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&root).required("create hook protocol test directory");
        root
    }

    fn write_hook(root: &Path, body: &str) -> PathBuf {
        let hook = root.join("post-checkout");
        fs::write(&hook, body).required("write hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook)
                .required("read hook metadata")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions).required("make hook executable");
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

        fs::remove_dir_all(root).required("remove hook protocol test directory");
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

        fs::remove_dir_all(root).required("remove hook protocol test directory");
    }

    #[test]
    fn guard_hook_requires_success_and_reports_failure_details() -> Result<(), git2::Error> {
        let root = temp_root("guard-failure");
        git2::Repository::init(&root)?;
        let hooks_dir = root.join(".git").join("hooks");
        fs::create_dir_all(&hooks_dir).required("create guard hook directory");
        let hook = hooks_dir.join("pre-commit");
        fs::write(&hook, "#!/bin/sh\nprintf 'guard output\\n' >&2\nexit 9\n")
            .required("write guard hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook)
                .required("read guard hook metadata")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions).required("make guard hook executable");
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
        fs::remove_dir_all(root).required("remove guard hook test directory");
        Ok(())
    }

    #[test]
    fn missing_lifecycle_hook_is_reported_as_skipped() -> Result<(), git2::Error> {
        let root = temp_root("missing-lifecycle");
        git2::Repository::init(&root)?;

        let result = run_lifecycle_hook(&root, "post-merge", ["0"], false, false)
            .required("missing lifecycle hooks still produce a result");

        assert!(!result.ran);
        assert_eq!(result.exit_code, 0);
        assert_eq!(result.outcome, HookOutcome::Skipped);
        assert_eq!(result.skipped.as_deref(), Some("missing"));

        fs::remove_dir_all(root).required("remove hook protocol test directory");
        Ok(())
    }

    #[test]
    fn developer_disabled_managed_interlock_skips_hooks_without_provenance(
    ) -> Result<(), git2::Error> {
        let root = temp_root("developer-disabled-managed-hooks");
        let repository = git2::Repository::init(&root)?;
        let managed = root.join(".sd").join("git-hooks");
        fs::create_dir_all(&managed).required("create managed hooks directory");
        fs::write(
            managed.join(".developer-disabled"),
            b"raw Git history rewrite",
        )
        .required("record developer disable marker");
        repository
            .config()?
            .set_str("core.hooksPath", ".sd/git-hooks")?;

        let guard = run_guard_hook_result(
            &root,
            "pre-commit",
            std::iter::empty::<String>(),
            Vec::new(),
        )
        .required("developer-disabled guard result");
        assert_eq!(guard.outcome, HookOutcome::Skipped);
        assert_eq!(guard.skipped.as_deref(), Some("developer-disabled"));
        assert!(!guard.ran);
        assert!(
            run_guard_hook(
                &root,
                "pre-commit",
                std::iter::empty::<String>(),
                Vec::new(),
            )
            .is_ok(),
            "developer-disabled skip must satisfy guard callers"
        );

        let lifecycle = run_lifecycle_hook(&root, "post-merge", ["0"], false, false)
            .required("developer-disabled lifecycle result");
        assert_eq!(lifecycle.outcome, HookOutcome::Skipped);
        assert_eq!(lifecycle.skipped.as_deref(), Some("developer-disabled"));
        assert!(!lifecycle.ran);

        fs::remove_dir_all(root).required("remove hook protocol test directory");
        Ok(())
    }

    #[test]
    fn active_managed_interlock_without_provenance_still_fails_to_start() -> Result<(), git2::Error>
    {
        let root = temp_root("active-managed-hooks-without-provenance");
        let repository = git2::Repository::init(&root)?;
        fs::create_dir_all(root.join(".sd").join("git-hooks"))
            .required("create active managed hooks directory");
        repository
            .config()?
            .set_str("core.hooksPath", ".sd/git-hooks")?;

        let guard = run_guard_hook_result(
            &root,
            "pre-commit",
            std::iter::empty::<String>(),
            Vec::new(),
        )
        .required("active managed guard result");
        assert_eq!(guard.outcome, HookOutcome::SpawnError);
        assert!(guard
            .error
            .as_deref()
            .is_some_and(|error| error.contains("missing Git interlock provenance")));

        let lifecycle = run_lifecycle_hook(&root, "post-merge", ["0"], false, false)
            .required("active managed lifecycle result");
        assert_eq!(lifecycle.outcome, HookOutcome::SpawnError);
        assert!(lifecycle
            .error
            .as_deref()
            .is_some_and(|error| error.contains("missing Git interlock provenance")));

        fs::remove_dir_all(root).required("remove hook protocol test directory");
        Ok(())
    }

    #[test]
    fn lifecycle_hook_skip_reasons_cover_flag_preview_and_config() {
        let root = temp_root("lifecycle-skips");
        let hooks_dir = root.join(".git").join("hooks");
        fs::create_dir_all(&hooks_dir).required("create lifecycle skip hooks directory");
        let hook = hooks_dir.join("post-merge");
        fs::write(&hook, "#!/bin/sh\nexit 0\n").required("write lifecycle skip hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook)
                .required("read lifecycle skip hook metadata")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions).required("make lifecycle skip hook executable");
        }

        let flag = run_lifecycle_hook(&root, "post-merge", ["0"], true, false)
            .required("flag skip result");
        assert_eq!(flag.outcome, HookOutcome::Skipped);
        assert_eq!(flag.skipped.as_deref(), Some("flag"));

        let preview = run_lifecycle_hook(&root, "post-merge", ["0"], false, true)
            .required("preview skip result");
        assert_eq!(preview.outcome, HookOutcome::Skipped);
        assert_eq!(preview.skipped.as_deref(), Some("preview"));

        let config_dir = root.join(".sd");
        fs::create_dir_all(&config_dir).required("create lifecycle skip config directory");
        fs::write(
            config_dir.join("config.json"),
            br#"{"lifecycleHooks":{"enabled":false}}"#,
        )
        .required("disable lifecycle hooks in config");
        let config = run_lifecycle_hook(&root, "post-merge", ["0"], false, false)
            .required("config skip result");
        assert_eq!(config.outcome, HookOutcome::Skipped);
        assert_eq!(config.skipped.as_deref(), Some("config"));

        fs::remove_dir_all(root).required("remove lifecycle skip test directory");
    }

    #[test]
    fn configured_timeout_wakes_before_descendant_keeps_stdout_open() {
        let root = temp_root("pipe-descendant-timeout");
        // The outer wait includes process startup (4.52 s total at 23-way contention).
        // Test against the child's natural EOF, not a separate startup budget.
        let pipe_hold = Duration::from_secs(5);
        let script = format!(
            "#!/bin/sh\n(sleep {}; printf 'released') &\nwait\n",
            pipe_hold.as_secs()
        );
        let hook = write_hook(&root, &script);
        let plan = HookPlanV1::new(HookPhase::Lifecycle, "post-merge", hook, &root)
            .with_timeout(Duration::from_millis(100));
        let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);
        let (sender, receiver) = mpsc::channel();

        thread::spawn(move || {
            sender
                .send(execute_hook(&request))
                .required("send hook timeout result");
        });

        let result = receiver
            .recv_timeout(pipe_hold)
            .required("hook timeout must close before descendant-held stdout");
        assert_eq!(
            result.outcome,
            HookOutcome::Timeout,
            "pipe timeout result: {result:?}"
        );
        assert_eq!(result.exit_code, 124);
        assert_eq!(result.output_preview, "owned process timed out");

        fs::remove_dir_all(root).required("remove pipe descendant timeout test directory");
    }

    #[test]
    fn timeout_kills_hook_descendants() {
        let root = temp_root("descendant-timeout");
        let marker = root.join("descendant-survived");
        let script = format!(
            "#!/bin/sh\n(sleep 0.4; printf 'survived' > '{}') &\nwait\n",
            marker.to_string_lossy().replace('\\', "/")
        );
        let hook = write_hook(&root, &script);
        let plan = HookPlanV1::new(HookPhase::Lifecycle, "post-merge", hook, &root)
            .with_timeout(Duration::from_millis(100));
        let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);

        let result = execute_hook(&request);

        assert_eq!(
            result.outcome,
            HookOutcome::Timeout,
            "descendant timeout result: {result:?}"
        );
        assert_eq!(result.exit_code, 124);
        // Descendant writes after 400ms; 800ms gives 2x margin to prove it was terminated.
        let deadline = Instant::now() + Duration::from_millis(800);
        while Instant::now() < deadline {
            if marker.exists() {
                fs::remove_dir_all(root).required("remove descendant timeout test directory");
                panic!("timeout left a hook descendant alive");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        fs::remove_dir_all(root).required("remove descendant timeout test directory");
    }

    #[test]
    fn capture_limit_precedes_timeout_for_small_overflow() {
        let root = temp_root("capture-before-timeout");
        let hook = write_hook(
            &root,
            "#!/bin/sh\nprintf '0123456789abcdef0123456789abcdef'\nsleep 5\n",
        );
        let plan = HookPlanV1::new(HookPhase::Lifecycle, "post-merge", hook, &root)
            .with_capture_limit(8)
            .with_timeout(Duration::from_millis(100));
        let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);

        let result = execute_hook(&request);

        assert_eq!(result.outcome, HookOutcome::CaptureLimit);
        fs::remove_dir_all(root).required("remove capture-before-timeout fixture");
    }

    #[test]
    fn literal_overflow_text_does_not_fake_capture_limit() {
        let root = temp_root("literal-overflow-text");
        let hook = write_hook(&root, "#!/bin/sh\nprintf 'owned process output exceeded'\n");
        let plan = HookPlanV1::new(HookPhase::Lifecycle, "post-merge", hook, &root)
            .with_capture_limit(256);
        let request = HookRequestV1::new(plan, HookExecutorKind::ApprovedHost);

        let result = execute_hook(&request);

        assert_eq!(result.outcome, HookOutcome::Success);
        fs::remove_dir_all(root).required("remove literal overflow text fixture");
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

        fs::remove_dir_all(root).required("remove hook protocol test directory");
    }

    #[test]
    fn resolve_posix_shell_searches_path_and_refuses_cmd_exe_fallback() {
        let root = temp_root("posix-shell-resolution");
        let fake_bin = root.join("bin");
        fs::create_dir_all(&fake_bin).required("create fake bin dir");
        #[cfg(windows)]
        let fake_sh_name = "sh.exe";
        #[cfg(unix)]
        let fake_sh_name = "sh";
        let fake_sh = fake_bin.join(fake_sh_name);
        fs::write(&fake_sh, b"#!/bin/sh\n").required("write fake sh");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&fake_sh)
                .required("read fake sh metadata")
                .permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&fake_sh, perms).required("chmod fake sh");
        }

        let path_env = std::env::join_paths([&fake_bin]).required("join fake PATH");
        let resolved = resolve_posix_shell_from(Some(&path_env), &[])
            .required("PATH lookup must find POSIX sh");
        assert_eq!(resolved, fake_sh);

        let fake_cmd = root.join("cmd.exe");
        fs::write(&fake_cmd, b"not a posix shell").required("write fake cmd.exe");
        let missing_err = resolve_posix_shell_from(None, &[fake_cmd])
            .required_err("non-POSIX cmd.exe fallback must be rejected");
        assert!(
            missing_err.contains("POSIX") && missing_err.contains("sh"),
            "unexpected missing-shell error: {missing_err}"
        );

        #[cfg(windows)]
        {
            let git_root = root.join("portable-git");
            let git_cmd = git_root.join("cmd");
            let git_usr_bin = git_root.join("usr").join("bin");
            fs::create_dir_all(&git_cmd).required("create portable git cmd dir");
            fs::create_dir_all(&git_usr_bin).required("create portable git usr/bin dir");
            fs::write(git_cmd.join("git.exe"), b"git").required("write fake git.exe");
            let sibling_sh = git_usr_bin.join("sh.exe");
            fs::write(&sibling_sh, b"sh").required("write sibling sh.exe");
            let git_path = std::env::join_paths([&git_cmd]).required("join git PATH");
            let from_git = resolve_posix_shell_from(Some(&git_path), &[])
                .required("PATH git.exe sibling lookup must find usr/bin/sh.exe");
            assert_eq!(from_git, sibling_sh);
        }

        let rel_path_env = std::env::join_paths([
            Path::new("."),
            Path::new("relative-bin"),
            fake_bin.as_path(),
        ])
        .required("join relative + absolute PATH");
        let resolved_skipping_relative = resolve_posix_shell_from(Some(&rel_path_env), &[])
            .required("PATH lookup must skip relative entries and use absolute entry");
        assert_eq!(resolved_skipping_relative, fake_sh);

        let only_relative_path = std::env::join_paths([Path::new("."), Path::new("relative-bin")])
            .required("join relative-only PATH");
        let only_relative_err = resolve_posix_shell_from(Some(&only_relative_path), &[])
            .required_err("relative-only PATH must not resolve a shell");
        assert!(
            only_relative_err.contains("POSIX"),
            "unexpected relative-only PATH error: {only_relative_err}"
        );

        fs::remove_dir_all(root).required("remove posix shell resolution test directory");
    }

    #[test]
    fn execute_hook_ignores_broken_pipe_when_hook_exits_without_reading_stdin() {
        let root = temp_root("hook-optional-stdin");
        let payload = vec![b'a'; 256 * 1024];

        let ok_hook = write_hook(&root, "#!/bin/sh\nexit 0\n");
        let ok_plan = HookPlanV1::new(
            HookPhase::Lifecycle,
            "reference-transaction",
            ok_hook,
            &root,
        )
        .with_stdin(payload.clone());
        let ok_result = execute_hook(&HookRequestV1::new(ok_plan, HookExecutorKind::ApprovedHost));
        assert_eq!(
            ok_result.outcome,
            HookOutcome::Success,
            "error={:?} preview={}",
            ok_result.error,
            ok_result.output_preview
        );
        assert_eq!(ok_result.exit_code, 0);

        let fail_hook = write_hook(
            &root,
            "#!/bin/sh\nprintf 'committed guard output\\n' >&2\nexit 13\n",
        );
        let fail_plan = HookPlanV1::new(
            HookPhase::Lifecycle,
            "reference-transaction",
            fail_hook,
            &root,
        )
        .with_stdin(payload);
        let fail_result = execute_hook(&HookRequestV1::new(
            fail_plan,
            HookExecutorKind::ApprovedHost,
        ));
        assert_eq!(
            fail_result.outcome,
            HookOutcome::Failed,
            "error={:?} preview={}",
            fail_result.error,
            fail_result.output_preview
        );
        assert_eq!(fail_result.exit_code, 13);
        assert!(fail_result
            .output_preview
            .contains("committed guard output"));

        fs::remove_dir_all(root).required("remove hook optional stdin test directory");
    }
}

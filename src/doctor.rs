use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde_json::{Map, Value};

use crate::config::{parse_index_lock_stale_age, ConfigKey, ConfigResolver};
use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::interlock;
use crate::reconcile;
use crate::sidecar::{self, PendingState};
use crate::undo;
use crate::workspace::normalize_workspace_path;
use crate::workspace_init;
use crate::workspace_paths::WorkspacePaths;
use crate::workspace_repair;
use crate::workspace_store::WorkspaceStore;

const PERF_REPORT_RETENTION: usize = 20;
const UNDO_HYGIENE_GRACE_MS: u128 = 5 * 60 * 1_000;
const STREAMS_SCHEMA_VERSION: u64 = 4;

#[derive(Debug)]
pub struct DoctorResult {
    pub data: Value,
    pub failed: bool,
}

#[derive(Debug)]
pub enum DoctorError {
    Invalid(String),
    Failed(String),
}

#[derive(Debug)]
struct Check {
    name: &'static str,
    ok: bool,
    detail: String,
    hint: Option<String>,
    records: Vec<Value>,
}

struct CheckRecord {
    record_type: String,
    name: String,
    ok: bool,
    issue_kind: Option<String>,
    detail: String,
    action: String,
    path: Option<PathBuf>,
}

impl CheckRecord {
    fn new(
        record_type: &str,
        name: &str,
        ok: bool,
        issue_kind: Option<&str>,
        detail: &str,
        action: &str,
        path: Option<&Path>,
    ) -> Self {
        Self {
            record_type: record_type.to_owned(),
            name: name.to_owned(),
            ok,
            issue_kind: issue_kind.map(str::to_owned),
            detail: detail.to_owned(),
            action: action.to_owned(),
            path: path.map(Path::to_path_buf),
        }
    }

    fn into_value(self) -> Value {
        record(
            &self.record_type,
            &self.name,
            self.ok,
            self.issue_kind.as_deref(),
            &self.detail,
            &self.action,
            self.path.as_deref(),
        )
    }
}

struct RepoContext {
    repository: GitRepository,
    workspace: WorkspacePaths,
    worktree: String,
}

impl Check {
    fn ok(name: &'static str, detail: impl Into<String>) -> Self {
        Self {
            name,
            ok: true,
            detail: detail.into(),
            hint: None,
            records: Vec::new(),
        }
    }

    fn issue(
        name: &'static str,
        detail: impl Into<String>,
        hint: impl Into<String>,
        record: CheckRecord,
    ) -> Self {
        let record = record.into_value();
        Self {
            name,
            ok: false,
            detail: detail.into(),
            hint: Some(hint.into()),
            records: vec![record],
        }
    }
}

pub fn run(args: &[String], repo_root: &Path) -> Result<DoctorResult, DoctorError> {
    let (fix, hook_baseline, hook_backup) = parse_args(args)?;
    if let (Some(baseline), Some(backup)) = (&hook_baseline, &hook_backup) {
        let check = recover_git_interlock_with_fresh_baseline(
            repo_root,
            &WorkspacePaths::from_repo_root(repo_root),
            baseline,
            backup,
        );
        return Ok(DoctorResult {
            failed: !check.ok,
            data: Value::Array(check.records),
        });
    }

    let git_index = git_index_check(repo_root, fix);
    let stat_cache = if git_index.ok {
        index_stat_cache_check(repo_root, fix)
    } else {
        Check::ok("index-stat-cache", "deferred until the index is repaired")
    };
    let inspect_contents = git_index.ok && stat_cache.ok;
    let mut checks = vec![git_index, stat_cache];
    crate::progress::phase("Checking repository health");
    checks.extend(stream_diagnostics(repo_root, fix));

    checks.push(node_check());
    checks.push(profile_sd_structure_check(repo_root, fix));
    checks.push(repo_sd_structure_check(repo_root, fix));
    checks.push(registered_temp_residue_check(repo_root, fix));
    checks.push(undo_hygiene_check(repo_root, fix));
    checks.push(persistent_state_schema_check(repo_root, fix));
    checks.push(repo_meta_check(repo_root, fix));
    checks.push(repo_identity_check(repo_root, fix));
    checks.push(workspace_fs_parity_check(repo_root, fix));
    checks.push(sidequest_identity_check(repo_root, fix));
    checks.push(sidequest_metadata_check(repo_root, fix));
    checks.push(sidequest_integrity_check(repo_root, fix));
    checks.push(sidequest_root_check(repo_root, fix));
    checks.push(worktree_ledger_check(repo_root, fix));
    checks.push(git_worktrees_check(repo_root, fix));
    checks.push(perf_reports_check(repo_root, fix));
    checks.push(stale_opened_check(repo_root, fix));
    checks.push(sidecar_opened_check(repo_root, fix));
    checks.push(missing_workspace_opened_check(repo_root, fix));
    checks.push(ownership_transition_check(repo_root, fix));
    if inspect_contents {
        checks.push(phantom_dirty_check(repo_root, fix));
    }
    checks.push(case_collision_check(repo_root, fix));
    checks.push(ignored_opened_check(repo_root, fix));
    checks.push(git_interlock_check(
        repo_root,
        fix,
        hook_baseline.as_deref(),
        hook_backup.as_deref(),
    ));
    checks.push(semantic_recovery_check(repo_root, fix));

    let mut data = Vec::new();
    for check in checks {
        let mut records = check.records;
        if records.is_empty() && !check.ok {
            records.push(record(
                "issue",
                check.name,
                false,
                None,
                &check.detail,
                check
                    .hint
                    .as_deref()
                    .unwrap_or("inspect and repair manually"),
                None,
            ));
        }
        data.extend(records);
    }

    let failed = data.iter().any(|entry| entry["ok"] == Value::Bool(false));
    Ok(DoctorResult {
        data: Value::Array(data),
        failed,
    })
}

fn parse_args(args: &[String]) -> Result<(bool, Option<PathBuf>, Option<PathBuf>), DoctorError> {
    const USAGE: &str = "usage: sd doctor [fix [-p <user-hook-directory> -o <external-backup>]]";

    if args.is_empty() {
        return Ok((false, None, None));
    }
    if args.first().map(String::as_str) != Some("fix") {
        return Err(DoctorError::Invalid(USAGE.to_owned()));
    }

    let mut baseline = None;
    let mut backup = None;
    let mut args = args[1..].iter();
    while let Some(option) = args.next() {
        let value = args
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| DoctorError::Invalid(USAGE.to_owned()))?;
        match option.as_str() {
            "-p" if baseline.is_none() => baseline = Some(PathBuf::from(value)),
            "-o" if backup.is_none() => backup = Some(PathBuf::from(value)),
            _ => return Err(DoctorError::Invalid(USAGE.to_owned())),
        }
    }
    if baseline.is_some() != backup.is_some() {
        return Err(DoctorError::Invalid(USAGE.to_owned()));
    }

    Ok((true, baseline, backup))
}

fn record(
    record_type: &str,
    name: &str,
    ok: bool,
    issue_kind: Option<&str>,
    detail: &str,
    action: &str,
    path: Option<&Path>,
) -> Value {
    let mut value = Map::new();
    value.insert(
        "recordType".to_owned(),
        Value::String(record_type.to_owned()),
    );
    value.insert("name".to_owned(), Value::String(name.to_owned()));
    value.insert("ok".to_owned(), Value::Bool(ok));
    if let Some(issue_kind) = issue_kind {
        value.insert("issueKind".to_owned(), Value::String(issue_kind.to_owned()));
    }
    if let Some(path) = path {
        value.insert(
            "path".to_owned(),
            Value::String(path.to_string_lossy().into_owned()),
        );
    }
    value.insert("detail".to_owned(), Value::String(detail.to_owned()));
    value.insert("action".to_owned(), Value::String(action.to_owned()));
    Value::Object(value)
}

fn fixed_record(
    name: &str,
    issue_kind: Option<&str>,
    detail: &str,
    action: &str,
    path: Option<&Path>,
    fix_status: &str,
) -> Value {
    let mut value = record("fix", name, true, issue_kind, detail, action, path);
    if let Some(object) = value.as_object_mut() {
        object.insert("fixStatus".to_owned(), Value::String(fix_status.to_owned()));
    }
    value
}

fn ownership_transition_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("ownership-transition", "not a soda workspace; skipped"),
        Err(_) => return Check::ok("ownership-transition", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("ownership-transition", error),
    };
    let Some(transition) = state.transition.as_ref() else {
        return Check::ok("ownership-transition", "no ownership transition is pending");
    };
    let operation_id = transition.operation_id.clone();
    match completed_ownership_transition(&context.repository, transition) {
        Ok(()) => {}
        Err(error) => {
            return Check::issue(
                "ownership-transition",
                "ownership transition is active or unproven",
                "preserve the transition and recover it with the current owner",
                CheckRecord::new(
                    "issue",
                    "ownership-transition",
                    false,
                    Some("ownership-transition-unproven"),
                    &format!("ownership transition {operation_id} is not proven complete: {error}"),
                    "preserve the transition and use the TypeScript ownership recovery path",
                    Some(&store.pending_path()),
                ),
            );
        }
    }
    if !fix {
        return Check::issue(
            "ownership-transition",
            "completed ownership transition is retained",
            "run `sd doctor fix` to reclaim the completed transition marker",
            CheckRecord::new(
                "issue",
                "ownership-transition",
                false,
                Some("completed-ownership-transition"),
                &format!(
                    "ownership transition {operation_id} completed at the recorded after-state but remains in pending.json"
                ),
                "run `sd doctor fix`",
                Some(&store.pending_path()),
            ),
        );
    }
    let pending_path = store.pending_path();
    let reclaimed = crate::locks::run_guarded(
        store.lock_path(),
        crate::locks::LockOptions::default(),
        || -> Result<String, String> {
            let mut raw = read_json(&pending_path)?
                .ok_or_else(|| format!("missing pending state at {}", pending_path.display()))?;
            let current: PendingState = sidecar::parse_json_value(&pending_path, &raw)
                .map_err(|error| error.to_string())?;
            let transition = current
                .transition
                .as_ref()
                .ok_or_else(|| "ownership transition changed before recovery".to_owned())?;
            completed_ownership_transition(&context.repository, transition)?;
            let operation_id = transition.operation_id.clone();
            raw.as_object_mut()
                .ok_or_else(|| "pending state must contain a JSON object".to_owned())?
                .remove("transition")
                .ok_or_else(|| "pending transition disappeared before recovery".to_owned())?;
            write_json(&pending_path, &raw)?;
            Ok(operation_id)
        },
    );
    let reclaimed = match reclaimed {
        Ok(operation_id) => operation_id,
        Err(error) => return error_check("ownership-transition", error),
    };
    Check {
        name: "ownership-transition",
        ok: true,
        detail: format!("reclaimed completed ownership transition {reclaimed}"),
        hint: None,
        records: vec![fixed_record(
            "ownership-transition",
            Some("completed-ownership-transition"),
            &format!("reclaimed completed ownership transition {reclaimed}"),
            "reclaimed",
            Some(&store.pending_path()),
            "reclaimed",
        )],
    }
}

fn completed_ownership_transition(
    repository: &GitRepository,
    transition: &sidecar::OwnershipTransition,
) -> Result<(), String> {
    if transition.refs.is_empty() {
        return Err("the transition recorded no references".to_owned());
    }
    let mut proved = BTreeSet::new();
    for reference in &transition.refs {
        let after = reference
            .after
            .as_deref()
            .ok_or_else(|| format!("reference {} has no after-state", reference.name))?;
        let actual = repository
            .resolve_reference_oid(&reference.name)
            .map_err(|error| {
                format!(
                    "could not resolve transition reference {}: {error}",
                    reference.name
                )
            })?;
        if actual.to_string() != after {
            return Err(format!(
                "reference {} is at {actual}, expected recorded after-state {after}",
                reference.name
            ));
        }
        let commit = repository
            .resolve_commitish(after)
            .map_err(|error| format!("could not resolve after commit {after}: {error}"))?;
        if commit.to_string() != after {
            return Err(format!(
                "recorded after-state {after} did not name that commit"
            ));
        }
        proved.insert(reference.name.clone());
    }
    if let Some(reference) = transition.head.reference.as_deref() {
        if !proved.contains(reference) {
            return Err(format!(
                "HEAD reference {reference} is not part of the transition proof"
            ));
        }
        let after_head = repository
            .resolve_reference_oid(reference)
            .map_err(|error| format!("could not re-resolve HEAD reference {reference}: {error}"))?;
        let actual_head = repository
            .resolve_reference_oid("HEAD")
            .map_err(|error| format!("could not resolve current HEAD: {error}"))?;
        if actual_head != after_head {
            return Err(format!(
                "current HEAD is {actual_head}, not transition reference {reference}"
            ));
        }
    }
    Ok(())
}

fn error_check(name: &'static str, error: impl ToString) -> Check {
    let detail = error.to_string();
    Check::issue(
        name,
        detail.clone(),
        "inspect the reported state and repair it manually",
        CheckRecord::new(
            "issue",
            name,
            false,
            Some("inspection-error"),
            &detail,
            "manual action required",
            None,
        ),
    )
}

fn repository_error_check(name: &'static str, error: GitRepositoryError) -> Check {
    let Some(action) = error.recovery_hint() else {
        return error_check(name, error);
    };
    let detail = error.to_string();
    Check::issue(
        name,
        detail.clone(),
        action.clone(),
        CheckRecord::new(
            "issue",
            name,
            false,
            Some("inspection-error"),
            &detail,
            &action,
            None,
        ),
    )
}

fn node_check() -> Check {
    Check::ok("node", "not applicable; standalone Rust binary")
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

fn timestamp() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}.{:03}Z", duration.as_secs(), duration.subsec_millis())
}

fn repo_context(repo_root: &Path) -> Result<RepoContext, String> {
    let repository = GitRepository::discover(repo_root).map_err(|error| error.to_string())?;
    let worktree = if repository.info().git_dir == repository.info().common_git_dir {
        "main".to_owned()
    } else {
        repository
            .info()
            .git_dir
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| "could not derive the linked worktree name".to_owned())?
            .to_owned()
    };
    Ok(RepoContext {
        repository,
        workspace: WorkspacePaths::from_repo_root(repo_root),
        worktree,
    })
}

fn read_json(path: &Path) -> Result<Option<Value>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("could not read {}: {error}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|error| format!("could not parse {}: {error}", path.display()))
}

fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    sidecar::write_json_atomic(path, value).map_err(|error| error.to_string())
}

fn workspace_present(context: &RepoContext) -> bool {
    context.workspace.root().is_dir()
}

fn repo_rel(repo_root: &Path, workspace_path: &str) -> Option<String> {
    let path = Path::new(workspace_path);
    let relative = if path.is_absolute() {
        path.strip_prefix(repo_root).ok()?.to_path_buf()
    } else {
        path.to_path_buf()
    };
    if relative.as_os_str().is_empty() || relative.starts_with("..") {
        return None;
    }
    Some(
        normalize_workspace_path(&relative.to_string_lossy())
            .trim_start_matches('/')
            .to_owned(),
    )
}

fn pending_state(context: &RepoContext) -> Result<(WorkspaceStore, PendingState), String> {
    let store = WorkspaceStore::new(context.workspace.clone(), &context.worktree);
    let state = store.read(timestamp()).map_err(|error| error.to_string())?;
    Ok((store, state))
}

fn stream_diagnostics(repo_root: &Path, fix: bool) -> Vec<Check> {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Vec::new(),
        Err(_) => return Vec::new(),
    };
    let path = context.workspace.streams_path();
    let Some(mut state) = (match read_json(&path) {
        Ok(state) => state,
        Err(error) => return vec![error_check("streams-schema", error)],
    }) else {
        return Vec::new();
    };

    let Some(object) = state.as_object() else {
        return vec![Check::issue(
            "streams-schema",
            "workspace streams.json must contain an object",
            "restore the stream store from backup; automatic repair would discard unknown state",
            CheckRecord::new(
                "issue",
                "streams-schema",
                false,
                Some("invalid-streams-store"),
                "workspace streams.json must contain an object",
                "restore the stream store from backup",
                Some(&path),
            ),
        )];
    };

    let mut checks = Vec::new();
    let schema_version = object.get("schemaVersion").and_then(Value::as_u64);
    if schema_version != Some(STREAMS_SCHEMA_VERSION) {
        checks.push(Check::issue(
            "streams-schema",
            format!(
                "workspace streams.json uses unsupported schema version {}",
                schema_version.map_or_else(|| "missing".to_owned(), |version| version.to_string())
            ),
            "restore a supported stream store or use a compatible sd version",
            CheckRecord::new(
                "issue",
                "streams-schema",
                false,
                Some("legacy-streams-schema"),
                "workspace streams.json is not at the current schema version",
                "restore a supported stream store or use a compatible sd version",
                Some(&path),
            ),
        ));
    }

    let fix = fix && schema_version == Some(STREAMS_SCHEMA_VERSION);
    if object
        .get("current")
        .is_some_and(|value| !value.is_object())
    {
        checks.push(error_check(
            "streams-current-pointer",
            "the current stream map is not an object; restore it from backup",
        ));
        return checks;
    }
    let mut streams = object.get("streams").and_then(Value::as_object).cloned();
    let current = object
        .get("current")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut current_name = current
        .get(&context.worktree)
        .and_then(Value::as_str)
        .map(str::to_owned);
    if fix
        && streams
            .as_ref()
            .is_some_and(|streams| !streams.contains_key("default"))
    {
        let entry = serde_json::json!({"name":"default","createdAt":timestamp()});
        state["streams"]["default"] = entry.clone();
        if let Some(streams) = streams.as_mut() {
            streams.insert("default".to_owned(), entry);
        }
        match write_json(&path, &state) {
            Ok(()) => checks.push(Check {
                name: "streams-default-binding",
                ok: true,
                detail: "restored the default stream entry".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "streams-default-binding",
                    Some("missing-default-binding"),
                    "restored the default stream entry",
                    "repaired",
                    Some(&path),
                    "fixed",
                )],
            }),
            Err(error) => {
                checks.push(error_check("streams-default-binding", error));
                return checks;
            }
        }
    }
    if current_name.is_none() {
        if fix
            && streams
                .as_ref()
                .is_some_and(|streams| streams.contains_key("default"))
        {
            if let Some(object) = state.as_object_mut() {
                let current_object = object
                    .entry("current")
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(current_object) = current_object.as_object_mut() {
                    current_object.insert(
                        context.worktree.clone(),
                        Value::String("default".to_owned()),
                    );
                }
            }
            current_name = Some("default".to_owned());
            if let Err(error) = write_json(&path, &state) {
                checks.push(error_check("streams-current-pointer", error));
            } else {
                checks.push(Check {
                    name: "streams-current-pointer",
                    ok: true,
                    detail: "repaired the missing current stream pointer".to_owned(),
                    hint: None,
                    records: vec![fixed_record(
                        "streams-current-pointer",
                        Some("missing-current-pointer"),
                        "repaired the missing current stream pointer",
                        "repaired",
                        Some(&path),
                        "fixed",
                    )],
                });
            }
        } else {
            checks.push(Check::issue(
                "streams-current-pointer",
                format!("stream state has no current worktree {}", context.worktree),
                "restore the missing stream entry or select an existing stream with sd stream switch",
                CheckRecord::new(
                    "issue",
                    "streams-current-pointer",
                    false,
                    Some("missing-current-pointer"),
                    "stream state has no current worktree pointer",
                    "restore the missing stream entry or select an existing stream with sd stream switch",
                    Some(&path),
                ),
            ));
        }
    }

    if let Some(current_name) = current_name.as_deref() {
        if streams
            .as_ref()
            .is_none_or(|streams| !streams.contains_key(current_name))
        {
            checks.push(Check::issue(
                "streams-stream-entry",
                format!("current stream {current_name} has no stream entry"),
                "inspect the stream binding and use sd stream switch to select the intended stream",
                CheckRecord::new(
                    "issue",
                    "streams-stream-entry",
                    false,
                    Some("missing-stream-entry"),
                    &format!("current stream {current_name} has no stream entry"),
                    "inspect the stream binding and use sd stream switch to select the intended stream",
                    Some(&path),
                ),
            ));
        }
    }
    if streams
        .as_ref()
        .is_none_or(|streams| !streams.contains_key("default"))
    {
        checks.push(Check::issue(
            "streams-default-binding",
            "stream state has no default stream entry",
            "run `sd doctor fix` to repair the stream binding",
            CheckRecord::new(
                "issue",
                "streams-default-binding",
                false,
                Some("missing-default-binding"),
                "stream state has no default stream entry",
                "run `sd doctor fix`",
                Some(&path),
            ),
        ));
    }
    if context.repository.info().detached && current_name.as_deref() == Some("default") {
        checks.push(detached_default_head_check(&context, &state, &path, fix));
    } else if !context.repository.info().detached
        && current_name
            .as_deref()
            .is_some_and(|name| name != "default")
    {
        checks.push(Check::issue(
            "streams-named-attached-head",
            "a named stream is attached to a branch",
            "run `sd doctor fix` to repair the stream binding",
            CheckRecord::new(
                "issue",
                "streams-named-attached-head",
                false,
                Some("named-stream-attached-head"),
                "a named stream is attached to a branch",
                "run `sd doctor fix`",
                Some(&path),
            ),
        ));
    }
    checks
}

fn detached_default_head_check(
    context: &RepoContext,
    state: &Value,
    path: &Path,
    fix: bool,
) -> Check {
    let branch = state.get("defaultBranch").and_then(Value::as_str);
    let detail = if fix {
        let repair = branch
            .ok_or_else(|| "no recorded default local branch; attachment is unchanged".to_owned())
            .and_then(|branch| {
                let head = context
                    .repository
                    .head_commit()
                    .map_err(|error| error.to_string())?;
                context
                    .repository
                    .attach_branch(branch, head)
                    .map_err(|error| error.to_string())?;
                Ok(format!("reattached default HEAD to local branch {branch}"))
            });
        match repair {
            Ok(detail) => {
                return Check {
                    name: "streams-detached-head",
                    ok: true,
                    detail: detail.clone(),
                    hint: None,
                    records: vec![fixed_record(
                        "streams-detached-head",
                        Some("detached-head"),
                        &detail,
                        "repaired",
                        Some(path),
                        "fixed",
                    )],
                };
            }
            Err(error) => format!("cannot repair detached default HEAD: {error}"),
        }
    } else {
        "default stream HEAD is detached from its local branch".to_owned()
    };
    Check::issue(
        "streams-detached-head",
        &detail,
        "run `sd doctor fix` to reattach the recorded local branch when its tip matches HEAD",
        CheckRecord::new(
            "issue",
            "streams-detached-head",
            false,
            Some("detached-head"),
            &detail,
            "run `sd doctor fix`",
            Some(path),
        ),
    )
}

fn profile_sd_structure_check(repo_root: &Path, _fix: bool) -> Check {
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("profile-sd-structure", error),
    };
    let metadata = match fs::symlink_metadata(&profile) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::ok("profile-sd-structure", "profile store is not present");
        }
        Err(error) => return error_check("profile-sd-structure", error),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return error_check(
            "profile-sd-structure",
            format!(
                "profile root {} must be a regular directory",
                profile.display()
            ),
        );
    }
    for (name, directory) in [
        ("config.json", false),
        ("sidequests.json", false),
        ("sidequests", true),
    ] {
        let path = profile.join(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata)
                if metadata.file_type().is_symlink()
                    || (directory && !metadata.is_dir())
                    || (!directory && !metadata.is_file()) =>
            {
                return error_check(
                    "profile-sd-structure",
                    format!("unexpected file type at {}", path.display()),
                );
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return error_check("profile-sd-structure", error),
        }
    }
    Check::ok("profile-sd-structure", "native profile layout is healthy")
}

fn known_workspace_entries() -> BTreeSet<&'static str> {
    [
        "config.json",
        "meta.json",
        "repo-id",
        "cl-counter",
        "streams.json",
        "worktrees",
        "shelves",
        "locks",
        "journal",
        "perf",
        "dev",
        "review",
        "recovery",
        "vdiff",
        "git-hooks",
        "git-hooks-trusted",
        "git-hooks-meta.json",
        "resolution-cache.json",
    ]
    .into_iter()
    .collect()
}

fn repo_sd_structure_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("repo-sd-structure", "not in a repo; skipped"),
    };
    let root = context.workspace.root();
    if !root.exists() {
        return Check::ok(
            "repo-sd-structure",
            "repo sd workspace not present; skipped",
        );
    }
    let known = known_workspace_entries();
    let mut entries = match fs::read_dir(root) {
        Ok(entries) => entries.filter_map(Result::ok).collect::<Vec<_>>(),
        Err(error) => return error_check("repo-sd-structure", error),
    };
    entries.sort_by_key(|entry| entry.file_name());
    let issues = entries
        .iter()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".lock" || name.ends_with(".lock") {
                return !entry.file_type().is_ok_and(|kind| kind.is_file())
                    || match entry.metadata() {
                        Ok(metadata) => metadata.len() != 0,
                        Err(_) => true,
                    };
            }
            if name.ends_with(".lock.owner") {
                return !entry.file_type().is_ok_and(|kind| kind.is_file());
            }
            name != "journal" && !known.contains(name.as_ref()) && !name.contains(".tmp.")
        })
        .collect::<Vec<_>>();
    if issues.is_empty() {
        return Check::ok("repo-sd-structure", "repo sd layout is healthy");
    }
    let mut records = Vec::new();
    let mut retained = 0;
    for entry in issues {
        let path = entry.path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown");
        let removal = fix.then(|| {
            if name == ".lock" || name.ends_with(".lock") || name.ends_with(".lock.owner") {
                return fs::remove_dir(&path);
            }
            entry.file_type().and_then(|kind| {
                let is_directory = kind.is_dir();
                #[cfg(windows)]
                let is_directory = {
                    use std::os::windows::fs::FileTypeExt;
                    is_directory || kind.is_symlink_dir()
                };
                if is_directory {
                    fs::remove_dir_all(&path)
                } else {
                    fs::remove_file(&path)
                }
            })
        });
        match removal {
            Some(Ok(())) => {
                records.push(fixed_record(
                    "repo-sd-structure",
                    Some("unexpected-entry"),
                    &format!("removed unexpected entry {name}"),
                    "removed",
                    Some(&path),
                    "removed",
                ));
            }
            removal => {
                let detail = match removal {
                    Some(Err(error)) => {
                        format!("could not remove unexpected entry {name}: {error}")
                    }
                    _ => format!("unexpected entry {name} in the repo sd workspace"),
                };
                retained += 1;
                records.push(record(
                    "issue",
                    "repo-sd-structure",
                    false,
                    Some("unexpected-entry"),
                    &detail,
                    if fix {
                        "manual action required"
                    } else {
                        "run sd doctor fix"
                    },
                    Some(&path),
                ));
            }
        }
    }
    Check {
        name: "repo-sd-structure",
        ok: retained == 0,
        detail: if fix {
            format!(
                "repo sd structure: removed {}, retained {retained}",
                records.len() - retained
            )
        } else {
            format!("{} repo sd structure issue(s)", records.len())
        },
        hint: Some("resolve removal errors and rerun sd doctor fix".to_owned()),
        records,
    }
}

fn registered_temp_residue_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => {
            return Check::ok(
                "registered-temp-residue",
                "no registered atomic temp residue",
            )
        }
        Err(_) => {
            return Check::ok(
                "registered-temp-residue",
                "no registered atomic temp residue",
            )
        }
    };
    let mut residue = Vec::new();
    collect_temp_files(context.workspace.root(), &mut residue);
    if residue.is_empty() {
        return Check::ok(
            "registered-temp-residue",
            "no registered atomic temp residue",
        );
    }
    residue.sort();
    let mut records = Vec::new();
    let mut retained = 0;
    for path in residue {
        let Some((canonical, pid)) = legacy_atomic_temp_owner(&path) else {
            retained += 1;
            records.push(unverified_temp_record(&path));
            continue;
        };
        let canonical_valid = canonical_atomic_target_is_valid(&canonical);
        if is_process_alive(pid) || !canonical_valid {
            retained += 1;
            records.push(unverified_temp_record(&path));
            continue;
        }
        let resource = crate::locks::LockResource::for_target_file(&canonical);
        let cleanup = if fix {
            Some(crate::locks::run_guarded_resource(
                &resource,
                crate::locks::LockOptions::default().with_max_retries(0),
                || -> Result<(), String> {
                    if is_process_alive(pid) {
                        return Err("temporary-file owner is now alive".to_owned());
                    }
                    if !canonical_atomic_target_is_valid(&canonical) {
                        return Err("canonical target changed before cleanup".to_owned());
                    }
                    let metadata =
                        fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
                    if !metadata.is_file() || metadata.file_type().is_symlink() {
                        return Err("temporary file changed type before cleanup".to_owned());
                    }
                    fs::remove_file(&path).map_err(|error| error.to_string())
                },
            ))
        } else {
            None
        };
        if matches!(cleanup, Some(Ok(()))) {
            records.push(fixed_record(
                "registered-temp-residue",
                Some("registered-temp-residue"),
                &format!("removed orphaned atomic temp file {}", path.display()),
                "removed",
                Some(&path),
                "removed",
            ));
        } else {
            retained += 1;
            let detail = match cleanup {
                Some(Err(error)) => format!(
                    "orphaned atomic temp file at {} was retained after cleanup failed: {error}",
                    path.display()
                ),
                Some(Ok(())) | None => format!(
                    "orphaned atomic temp file at {} was retained; run fix to remove it",
                    path.display()
                ),
            };
            records.push(record(
                "issue",
                "registered-temp-residue",
                false,
                Some("registered-temp-residue"),
                &detail,
                if fix {
                    "writer lease changed or cleanup failed; inspect before retrying"
                } else {
                    "run `sd doctor fix` to remove this dead-writer temporary file"
                },
                Some(&path),
            ));
        }
    }
    Check {
        name: "registered-temp-residue",
        ok: retained == 0,
        detail: if fix {
            format!(
                "registered atomic temp residue: removed {}, retained {retained}",
                records.len() - retained
            )
        } else {
            format!(
                "{} atomic temp file(s) require repair or inspection",
                retained
            )
        },
        hint: (!fix || retained > 0).then(|| {
            "inspect retained temp files and retry safe cleanup after the writer stops".to_owned()
        }),
        records,
    }
}

fn legacy_atomic_temp_owner(path: &Path) -> Option<(PathBuf, u32)> {
    let name = path.file_name()?.to_str()?;
    let (canonical_name, suffix) = name.rsplit_once(".tmp.")?;
    if canonical_name.is_empty() {
        return None;
    }
    let (pid, timestamp) = suffix.split_once('.')?;
    if timestamp.len() != 13 || !timestamp.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let pid = pid.parse::<u32>().ok()?;
    Some((path.parent()?.join(canonical_name), pid))
}

fn canonical_atomic_target_is_valid(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
        && fs::read_to_string(path)
            .ok()
            .and_then(|contents| serde_json::from_str::<Value>(&contents).ok())
            .is_some()
}

fn unverified_temp_record(path: &Path) -> Value {
    record(
        "issue",
        "registered-temp-residue",
        false,
        Some("registered-temp-residue"),
        &format!("retained unverified atomic temp file at {}", path.display()),
        "inspect the writer before removing this file; ownership is not proven",
        Some(path),
    )
}

fn collect_temp_files(root: &Path, output: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(".tmp.") {
            output.push(path);
        } else if file_type.is_dir() && name != "journal" {
            collect_temp_files(&path, output);
        }
    }
}

fn is_process_alive(pid: u32) -> bool {
    crate::locks::is_process_alive(pid)
}

fn undo_hygiene_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("undo-hygiene", "not in a repo; skipped"),
        Err(_) => return Check::ok("undo-hygiene", "not in a repo; skipped"),
    };
    let undo_root = context.workspace.journal_undo_dir();
    if !undo_root.exists() {
        return Check::ok("undo-hygiene", "undo hygiene: no residue");
    }
    let now = now_ms();
    if fix {
        match undo::reclaim_undo_hygiene(
            context.workspace.root(),
            &undo_root,
            now,
            UNDO_HYGIENE_GRACE_MS,
        ) {
            Ok(result) if result.errors.is_empty() => {
                let detail = format!(
                    "undo hygiene: removed {} object(s), reclaimed {} byte(s)",
                    result.removed_objects, result.reclaimed_bytes
                );
                let records = if result.removed_objects == 0 {
                    Vec::new()
                } else {
                    let mut receipt = fixed_record(
                        "undo-hygiene",
                        Some("undo-hygiene"),
                        &detail,
                        "removed",
                        Some(&undo_root),
                        "removed",
                    );
                    receipt["removedObjects"] = Value::from(result.removed_objects);
                    receipt["reclaimedBytes"] = Value::from(result.reclaimed_bytes);
                    vec![receipt]
                };
                Check {
                    name: "undo-hygiene",
                    ok: true,
                    detail,
                    hint: None,
                    records,
                }
            }
            Ok(result) => Check::issue(
                "undo-hygiene",
                "undo hygiene could not reclaim all residue",
                "retry `sd doctor fix` after resolving the reported filesystem errors",
                CheckRecord::new(
                    "fix",
                    "undo-hygiene",
                    false,
                    Some("undo-hygiene"),
                    &result.errors.join("; "),
                    "retry `sd doctor fix`",
                    Some(&undo_root),
                ),
            ),
            Err(error) => error_check("undo-hygiene", error),
        }
    } else {
        match undo::scan_undo_hygiene(context.workspace.root(), now, UNDO_HYGIENE_GRACE_MS) {
            Ok(scan) if scan.orphan_snapshot_dirs == 0 && scan.stale_temp_files == 0 => {
                Check::ok("undo-hygiene", "undo hygiene: no residue to reclaim")
            }
            Ok(scan) => Check::issue(
                "undo-hygiene",
                format!(
                    "undo hygiene: {} orphan snapshot dir(s), {} stale temp file(s) to reclaim",
                    scan.orphan_snapshot_dirs, scan.stale_temp_files
                ),
                "run `sd doctor fix`",
                CheckRecord::new(
                    "issue",
                    "undo-hygiene",
                    false,
                    Some("undo-hygiene"),
                    "undo hygiene residue is eligible for reclaim",
                    "run `sd doctor fix`",
                    Some(&undo_root),
                ),
            ),
            Err(error) => error_check("undo-hygiene", error),
        }
    }
}

fn persistent_state_schema_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => {
            return Check::ok(
                "persistent-state-schema",
                "registered persistent state schemas are current",
            )
        }
        Err(_) => {
            return Check::ok(
                "persistent-state-schema",
                "registered persistent state schemas are current",
            )
        }
    };
    let mut problems = Vec::new();
    let mut records = Vec::new();
    inspect_version_file(
        &context.workspace.meta_path(),
        1,
        "repo-meta",
        &mut problems,
    );
    let worktrees = context.workspace.worktrees_root();
    if let Ok(entries) = fs::read_dir(worktrees) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let worktree = entry.file_name().to_string_lossy().into_owned();
            match pending_schema_record(&context.workspace, &worktree, fix) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(error) => {
                    problems.push(("pending-state".to_owned(), path.join("pending.json"), error))
                }
            }
            match conflicts_schema_record(&context.workspace, &worktree, fix) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(error) => problems.push((
                    "conflict-store".to_owned(),
                    path.join("conflicts.json"),
                    error,
                )),
            }
            inspect_version_file(
                &path.join("state.json"),
                u64::from(sidecar::STATE_VERSION),
                "workspace-state",
                &mut problems,
            );
        }
    }
    match resolution_cache_schema_record(&context.workspace, fix) {
        Ok(Some(record)) => records.push(record),
        Ok(None) => {}
        Err(error) => problems.push((
            "resolution-cache".to_owned(),
            context.workspace.resolution_cache_path(),
            error,
        )),
    }
    match workspace_config_schema_record(&context.workspace, fix) {
        Ok(Some(record)) => records.push(record),
        Ok(None) => {}
        Err(error) => problems.push((
            "workspace-config".to_owned(),
            context.workspace.config_path(),
            error,
        )),
    }
    match shelf_manifest_schema_record(&context.workspace, fix) {
        Ok(Some(record)) => records.push(record),
        Ok(None) => {}
        Err(error) => problems.push((
            "shelf-manifest".to_owned(),
            context.workspace.shelf_manifest_path(),
            error,
        )),
    }
    match undo_snapshot_schema_records(&context.workspace, fix) {
        Ok(undo_records) => records.extend(undo_records),
        Err(error) => problems.push((
            "undo-snapshot-manifest".to_owned(),
            context.workspace.journal_undo_snapshots_root(),
            error,
        )),
    }
    if problems.is_empty() && records.is_empty() {
        return Check::ok(
            "persistent-state-schema",
            "registered persistent state schemas are current",
        );
    }
    records.extend(
        problems
            .into_iter()
            .map(|(kind, path, detail)| {
                record(
                    "issue",
                    "persistent-state-schema",
                    false,
                    Some(&kind),
                    &detail,
                    "inspect and repair manually",
                    Some(&path),
                )
            })
            .collect::<Vec<_>>(),
    );
    Check {
        name: "persistent-state-schema",
        ok: records.iter().all(|record| record["ok"] == true),
        detail: format!(
            "{} registered persistent store(s) need schema attention",
            records.len()
        ),
        hint: Some("inspect the reported persistent state before repair".to_owned()),
        records,
    }
}

fn pending_schema_record(
    workspace: &WorkspacePaths,
    worktree: &str,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.pending_path(worktree);
    let legacy_version =
        sidecar::inspect_legacy_pending_version(&path).map_err(|error| error.to_string())?;
    let Some(_legacy_version) = legacy_version else {
        return Ok(None);
    };
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("pending-state"),
            &format!("{} has a supported legacy pending schema", path.display()),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    let lock_path = WorkspaceStore::new(workspace.clone(), worktree).lock_path();
    crate::locks::run_guarded(&lock_path, crate::locks::LockOptions::default(), || {
        sidecar::migrate_legacy_pending_for_doctor(&path).map_err(|error| error.to_string())
    })
    .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("pending-state"),
        "migrated supported pending state to the current native schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

fn conflicts_schema_record(
    workspace: &WorkspacePaths,
    worktree: &str,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.conflicts_path(worktree);
    let has_legacy =
        crate::conflicts::has_legacy_conflict_records(&path).map_err(|error| error.to_string())?;
    if !has_legacy {
        return Ok(None);
    }
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("conflict-store"),
            &format!("{} has a supported legacy conflict schema", path.display()),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    let now = timestamp();
    let lock_path = WorkspaceStore::new(workspace.clone(), worktree).lock_path();
    crate::locks::run_guarded(&lock_path, crate::locks::LockOptions::default(), || {
        crate::conflicts::migrate_legacy_conflict_store_for_doctor(&path, &now)
            .map_err(|error| error.to_string())
    })
    .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("conflict-store"),
        "migrated legacy conflict records to the canonical schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

fn resolution_cache_schema_record(
    workspace: &WorkspacePaths,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.resolution_cache_path();
    let has_legacy = crate::resolution_cache::inspect_legacy_resolution_cache(&path)
        .map_err(|error| error.to_string())?;
    if !has_legacy {
        return Ok(None);
    }
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("resolution-cache"),
            &format!(
                "{} has a supported legacy resolution-cache schema",
                path.display()
            ),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    crate::resolution_cache::migrate_legacy_resolution_cache_for_doctor(&path)
        .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("resolution-cache"),
        "migrated legacy resolution cache to the current schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

fn workspace_config_schema_record(
    workspace: &WorkspacePaths,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.config_path();
    let has_legacy = crate::config::inspect_legacy_workspace_routing_config(&path)
        .map_err(|error| error.to_string())?;
    if !has_legacy {
        return Ok(None);
    }
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("workspace-config"),
            &format!(
                "{} uses a legacy versionless routing config",
                path.display()
            ),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    crate::config::migrate_legacy_workspace_routing_config_for_doctor(&path)
        .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("workspace-config"),
        "migrated legacy versionless workspace config to the current schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

fn shelf_manifest_schema_record(
    workspace: &WorkspacePaths,
    fix: bool,
) -> Result<Option<Value>, String> {
    let path = workspace.shelf_manifest_path();
    let has_legacy = crate::shelf_manifest::inspect_legacy_shelf_manifest(workspace)
        .map_err(|error| error.to_string())?;
    if !has_legacy {
        return Ok(None);
    }
    if !fix {
        return Ok(Some(record(
            "issue",
            "persistent-state-schema",
            false,
            Some("shelf-manifest"),
            &format!(
                "{} has a supported legacy shelf manifest schema",
                path.display()
            ),
            "run sd doctor fix",
            Some(&path),
        )));
    }
    crate::shelf_manifest::migrate_legacy_shelf_manifest_for_doctor(workspace)
        .map_err(|error| error.to_string())?;
    Ok(Some(fixed_record(
        "persistent-state-schema",
        Some("shelf-manifest"),
        "migrated legacy shelf manifest to the current schema",
        "migrated",
        Some(&path),
        "migrated",
    )))
}

fn undo_snapshot_schema_records(
    workspace: &WorkspacePaths,
    fix: bool,
) -> Result<Vec<Value>, String> {
    let legacy = crate::undo::inspect_legacy_undo_snapshot_manifests(workspace)
        .map_err(|error| error.to_string())?;
    if legacy.is_empty() {
        return Ok(Vec::new());
    }
    if !fix {
        return Ok(legacy
            .into_iter()
            .map(|path| {
                record(
                    "issue",
                    "persistent-state-schema",
                    false,
                    Some("undo-snapshot-manifest"),
                    &format!(
                        "{} uses the retired array-format undo snapshot manifest",
                        path.display()
                    ),
                    "run sd doctor fix",
                    Some(&path),
                )
            })
            .collect());
    }
    let migrated = crate::undo::migrate_legacy_undo_snapshot_manifests_for_doctor(workspace)
        .map_err(|error| error.to_string())?;
    Ok(migrated
        .into_iter()
        .map(|path| {
            fixed_record(
                "persistent-state-schema",
                Some("undo-snapshot-manifest"),
                "migrated legacy undo snapshot manifest to the current count schema",
                "migrated",
                Some(&path),
                "migrated",
            )
        })
        .collect())
}

fn inspect_version_file(
    path: &Path,
    expected: u64,
    kind: &str,
    problems: &mut Vec<(String, PathBuf, String)>,
) {
    let value = match read_json(path) {
        Ok(Some(value)) => value,
        Ok(None) => return,
        Err(error) => {
            problems.push((kind.to_owned(), path.to_path_buf(), error));
            return;
        }
    };
    if value.get("version").and_then(Value::as_u64) != Some(expected) {
        problems.push((
            kind.to_owned(),
            path.to_path_buf(),
            format!("{} has an unsupported or missing version", path.display()),
        ));
    }
}

fn repo_meta_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("repo-meta", "not in a repo; skipped"),
        Err(_) => return Check::ok("repo-meta", "not in a repo; skipped"),
    };
    let meta = match workspace_init::read_repo_meta(repo_root) {
        Ok(meta) => meta,
        Err(error) => return error_check("repo-meta", error),
    };
    let first_commit = context
        .repository
        .first_commit()
        .ok()
        .flatten()
        .map(|commit| commit.to_string());
    let origin = context.repository.origin_url().ok().flatten();
    let mut issues = Vec::new();
    match meta.as_ref() {
        None => issues.push("repo metadata file is missing".to_owned()),
        Some(meta) => {
            if !interlock::paths_equal(
                &interlock::normalize_path(Path::new(&meta.repo_path)),
                &interlock::normalize_path(repo_root),
            ) {
                issues.push(format!(
                    "repo meta repoPath {} does not match current repo root {}",
                    meta.repo_path,
                    repo_root.display()
                ));
            }
            if meta.origin_url != origin {
                issues.push("repo meta originUrl does not match the live originUrl".to_owned());
            }
            if meta.first_commit_sha != first_commit {
                issues.push(
                    "repo meta firstCommitSha does not match the live first commit".to_owned(),
                );
            }
        }
    }
    if issues.is_empty() {
        return Check::ok("repo-meta", "repo metadata is healthy");
    }
    if fix {
        match workspace_init::initialize_or_adopt(repo_root, timestamp()) {
            Ok(_) => Check {
                name: "repo-meta",
                ok: true,
                detail: format!("repaired {} repo metadata issue(s)", issues.len()),
                hint: None,
                records: issues
                    .iter()
                    .map(|issue| {
                        fixed_record(
                            "repo-meta",
                            Some("repo-meta"),
                            &format!("repaired {issue}"),
                            "repaired",
                            Some(&context.workspace.meta_path()),
                            "repaired",
                        )
                    })
                    .collect(),
            },
            Err(error) => error_check("repo-meta", error),
        }
    } else {
        Check {
            name: "repo-meta",
            ok: false,
            detail: format!("{} repo metadata issue(s)", issues.len()),
            hint: Some("run `sd doctor fix` to repair stale repo metadata".to_owned()),
            records: issues
                .iter()
                .map(|issue| {
                    record(
                        "issue",
                        "repo-meta",
                        false,
                        Some("repo-meta"),
                        issue,
                        "run sd doctor fix",
                        Some(&context.workspace.meta_path()),
                    )
                })
                .collect(),
        }
    }
}

fn repo_identity_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("repo-identity", "not in a repo; skipped"),
        Err(_) => return Check::ok("repo-identity", "not in a repo; skipped"),
    };
    match workspace_init::read_repo_identity(repo_root) {
        Ok(Some(_)) => Check::ok("repo-identity", "repo identity is initialized"),
        Ok(None) if fix => match workspace_init::initialize_or_adopt(repo_root, timestamp()) {
            Ok(_) => Check {
                name: "repo-identity",
                ok: true,
                detail: "initialized the missing repo identity".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "repo-identity",
                    Some("missing-repo-identity"),
                    "initialized the missing repo identity",
                    "initialized",
                    Some(&context.workspace.repo_id_path()),
                    "fixed",
                )],
            },
            Err(error) => error_check("repo-identity", error),
        },
        Ok(None) => Check::issue(
            "repo-identity",
            "repo identity file .sd/repo-id is missing",
            "run `sd doctor fix` to initialize it",
            CheckRecord::new(
                "issue",
                "repo-identity",
                false,
                Some("missing-repo-identity"),
                "repo identity file .sd/repo-id is missing",
                "run `sd doctor fix`",
                Some(&context.workspace.repo_id_path()),
            ),
        ),
        Err(error) => error_check("repo-identity", error),
    }
}

fn workspace_fs_parity_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("workspace-fs-parity", "no soda workspace yet; skipped"),
        Err(_) => return Check::ok("workspace-fs-parity", "not in a repo; skipped"),
    };
    let exclude = context
        .repository
        .info()
        .common_git_dir
        .join("info")
        .join("exclude");
    let contents = match fs::read(&exclude) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return error_check("workspace-fs-parity", error),
    };
    if bytes_contain_exclude_rule(&contents, b"/.sd/") {
        return Check::ok(
            "workspace-fs-parity",
            "workspace exclude and visibility are healthy",
        );
    }
    if fix {
        let mut next = contents;
        if !next.is_empty() && !next.ends_with(b"\n") {
            next.push(b'\n');
        }
        next.extend_from_slice(b"/.sd/\n");
        match write_bytes_atomic(&exclude, &next) {
            Ok(()) => Check {
                name: "workspace-fs-parity",
                ok: true,
                detail: "restored the workspace exclude setting".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "workspace-fs-parity",
                    Some("workspace-exclude"),
                    "restored the /.sd/ workspace exclude",
                    "repaired",
                    Some(&exclude),
                    "fixed",
                )],
            },
            Err(error) => error_check("workspace-fs-parity", error),
        }
    } else {
        Check::issue(
            "workspace-fs-parity",
            "workspace filesystem parity degraded: /.sd/ is missing from .git/info/exclude",
            "run `sd doctor fix` to restore the workspace exclude",
            CheckRecord::new(
                "issue",
                "workspace-fs-parity",
                false,
                Some("workspace-exclude"),
                "workspace filesystem parity degraded: /.sd/ is missing from .git/info/exclude",
                "run `sd doctor fix`",
                Some(&exclude),
            ),
        )
    }
}

fn bytes_contain_exclude_rule(bytes: &[u8], rule: &[u8]) -> bool {
    bytes.split(|&byte| byte == b'\n').any(|line| {
        let start = line
            .iter()
            .position(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\x0c' | b'\x0b'))
            .unwrap_or(line.len());
        let end = line
            .iter()
            .rposition(|byte| !matches!(byte, b' ' | b'\t' | b'\r' | b'\x0c' | b'\x0b'))
            .map_or(start, |index| index + 1);
        &line[start..end] == rule
    })
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let mut temp_path = parent.join(format!(".{file_name}.tmp-{}", uuid::Uuid::new_v4()));
    let mut file = loop {
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp_path)
        {
            Ok(file) => break file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                temp_path = parent.join(format!(".{file_name}.tmp-{}", uuid::Uuid::new_v4()));
            }
            Err(error) => return Err(error),
        }
    };
    if let Err(error) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    drop(file);
    if let Err(error) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    Ok(())
}

fn profile_store_path(repo_root: &Path) -> Result<PathBuf, String> {
    let workspace = WorkspacePaths::from_repo_root(repo_root);
    if let Some(config) = read_json(&workspace.config_path())? {
        if let Some(path) = config.get("profileDir") {
            return path
                .as_str()
                .filter(|path| !path.trim().is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| "profileDir must be a nonempty path".to_owned());
        }
    }
    crate::config::platform_home_dir()
        .map(|home| crate::sidequest_registry::profile_dir(&home))
        .map_err(|error| error.to_string())
}

fn sidequest_identity_check(repo_root: &Path, fix: bool) -> Check {
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("sidequest-identity", error),
    };
    let path = profile.join("sidequests.json");
    let registry = match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => return error_check("sidequest-identity", error),
    };
    let missing = |entry: &crate::sidequest_registry::SidequestEntry| {
        matches!(entry.state.as_str(), "active" | "finishing")
            && entry
                .repo_identity
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            && interlock::paths_equal(
                &interlock::normalize_path(Path::new(&entry.repo_root)),
                &interlock::normalize_path(repo_root),
            )
    };
    if !registry.sidequests.values().any(missing) {
        return Check::ok(
            "sidequest-identity",
            "local active sidequests carry a repo identity",
        );
    }
    let identity = match workspace_init::read_repo_identity(repo_root) {
        Ok(identity) => identity.map(|identity| identity.to_string()),
        Err(error) => return error_check("sidequest-identity", error),
    };
    let mut records = Vec::new();
    if let Some(identity) = identity.filter(|_| fix) {
        let result = crate::sidequest_registry::mutate_profile_sidequests(&profile, |registry| {
            for entry in registry
                .sidequests
                .values_mut()
                .filter(|entry| missing(entry))
            {
                entry.repo_identity = Some(identity.clone());
                records.push(fixed_record(
                    "sidequest-identity",
                    Some("missing-repo-identity"),
                    &format!("restored repo identity for sidequest {}", entry.name),
                    "repaired",
                    Some(&path),
                    "fixed",
                ));
            }
            Ok(())
        });
        if let Err(error) = result {
            return error_check("sidequest-identity", error);
        }
    } else {
        for entry in registry.sidequests.values().filter(|entry| missing(entry)) {
            records.push(record(
                "issue",
                "sidequest-identity",
                false,
                Some("missing-repo-identity"),
                &format!("sidequest {} is missing repoIdentity", entry.name),
                "initialize the repository identity, then run sd doctor fix",
                Some(&path),
            ));
        }
    }
    Check {
        name: "sidequest-identity",
        ok: records.iter().all(|record| record["ok"] == true),
        detail: format!("{} local sidequest identity finding(s)", records.len()),
        hint: None,
        records,
    }
}

fn sidequest_metadata_check(repo_root: &Path, _fix: bool) -> Check {
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("sidequest-metadata", error),
    };
    match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(_) => Check::ok(
            "sidequest-metadata",
            "native sidequest registry and metadata are valid",
        ),
        Err(error) => error_check("sidequest-metadata", error),
    }
}

fn sidequest_belongs_to_repo(
    entry: &crate::sidequest_registry::SidequestEntry,
    repo_root: &Path,
    identity: Option<&str>,
) -> bool {
    interlock::paths_equal(
        &interlock::normalize_path(Path::new(&entry.repo_root)),
        &interlock::normalize_path(repo_root),
    ) && entry
        .repo_identity
        .as_deref()
        .is_none_or(|entry_id| Some(entry_id) == identity)
}

fn sidequest_integrity_check(repo_root: &Path, _fix: bool) -> Check {
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("sidequest-integrity", error),
    };
    let registry = match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => return error_check("sidequest-integrity", error),
    };
    let identity = match workspace_init::read_repo_identity(repo_root) {
        Ok(identity) => identity.map(|identity| identity.to_string()),
        Err(workspace_init::WorkspaceInitError::Discovery(error)) => {
            return repository_error_check("sidequest-integrity", error);
        }
        Err(error) => return error_check("sidequest-integrity", error),
    };
    let origin = match GitRepository::discover(repo_root) {
        Ok(repository) => repository,
        Err(error) => return repository_error_check("sidequest-integrity", error),
    };
    let records: Vec<_> = registry
        .sidequests
        .values()
        .filter(|entry| {
            matches!(entry.state.as_str(), "active" | "finishing")
                && sidequest_belongs_to_repo(entry, repo_root, identity.as_deref())
        })
        .filter_map(|entry| {
            let path = Path::new(&entry.path);
            let valid = crate::git_engine::open_native_repository(path).is_ok_and(|repository| {
                repository.is_worktree()
                    && interlock::paths_equal(repository.commondir(), &origin.info().common_git_dir)
            });
            if valid {
                None
            } else {
                Some(record(
                    "issue",
                    "sidequest-integrity",
                    false,
                    Some("broken-worktree"),
                    &format!(
                        "sidequest {} has invalid native worktree bookkeeping",
                        entry.name
                    ),
                    "inspect the sidequest path and Git worktree registration before recovery",
                    Some(path),
                ))
            }
        })
        .collect();
    Check {
        name: "sidequest-integrity",
        ok: records.is_empty(),
        detail: format!("{} local sidequest worktree issue(s)", records.len()),
        hint: None,
        records,
    }
}

fn git_worktrees_check(repo_root: &Path, fix: bool) -> Check {
    let repository = match GitRepository::discover(repo_root) {
        Ok(repository) => repository,
        Err(_) => return Check::ok("git-worktrees", "not in a repo; skipped"),
    };
    let prunable = match repository.prunable_worktrees() {
        Ok(prunable) => prunable,
        Err(error) => return error_check("git-worktrees", error),
    };
    if prunable.is_empty() {
        return Check::ok("git-worktrees", "no prunable git worktree registrations");
    }

    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("git-worktrees", error),
    };
    let registry = match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => return error_check("git-worktrees", error),
    };
    let identity = match workspace_init::read_repo_identity(repo_root) {
        Ok(identity) => identity.map(|identity| identity.to_string()),
        Err(error) => return error_check("git-worktrees", error),
    };

    let normalize_sidequest_path = |path: &Path| {
        let normalized = interlock::normalize_path(path);
        let text = normalized.to_string_lossy();
        if let Some(stripped) = text.strip_prefix("\\\\?\\") {
            PathBuf::from(stripped)
        } else {
            normalized
        }
    };
    let active_sidequest_paths: Vec<_> = registry
        .sidequests
        .values()
        .filter(|entry| matches!(entry.state.as_str(), "active" | "finishing"))
        .filter(|entry| sidequest_belongs_to_repo(entry, repo_root, identity.as_deref()))
        .map(|entry| normalize_sidequest_path(Path::new(&entry.path)))
        .collect();

    let mut records = Vec::new();
    for entry in prunable {
        let worktree_path = normalize_sidequest_path(&entry.worktree_path);
        if active_sidequest_paths
            .iter()
            .any(|sidequest_path| interlock::paths_equal(sidequest_path, &worktree_path))
        {
            continue;
        }

        let detail = format!(
            "prunable git worktree {} at {}",
            entry.name,
            entry.worktree_path.display()
        );
        if !fix {
            records.push(record(
                "issue",
                "git-worktrees",
                false,
                Some("prunable-git-worktree"),
                &detail,
                "run `sd doctor fix`",
                Some(&entry.admin_dir),
            ));
        } else {
            match repository.prune_worktree_by_name(&entry.name) {
                Ok(true) => records.push(fixed_record(
                    "git-worktrees",
                    Some("prunable-git-worktree"),
                    &detail,
                    "pruned stale git worktree registration",
                    Some(&entry.admin_dir),
                    "removed",
                )),
                Ok(false) => {}
                Err(error) => {
                    let mut failed = record(
                        "fix",
                        "git-worktrees",
                        false,
                        Some("prunable-git-worktree"),
                        &format!(
                            "failed to prune git worktree {} at {}: {}",
                            entry.name,
                            entry.worktree_path.display(),
                            error
                        ),
                        "manual action required",
                        Some(&entry.admin_dir),
                    );
                    if let Some(object) = failed.as_object_mut() {
                        object.insert("fixStatus".to_owned(), Value::String("failed".to_owned()));
                    }
                    records.push(failed);
                }
            }
        }
    }

    Check {
        name: "git-worktrees",
        ok: records
            .iter()
            .all(|record| record["ok"] == Value::Bool(true)),
        detail: format!("{} prunable git worktree registration(s)", records.len()),
        hint: None,
        records,
    }
}

fn worktree_ledger_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("worktree-ledger", "no soda workspace in scope"),
        Err(_) => return Check::ok("worktree-ledger", "no soda workspace in scope"),
    };
    let root = context.workspace.worktrees_root();
    let entries = match fs::read_dir(&root) {
        Ok(entries) => match entries.collect::<Result<Vec<_>, _>>() {
            Ok(entries) => entries,
            Err(error) => return error_check("worktree-ledger", error),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::ok("worktree-ledger", "no orphan worktree ledgers");
        }
        Err(error) => return error_check("worktree-ledger", error),
    };
    let mut live_names = match context.repository.existing_worktree_names() {
        Ok(names) => names,
        Err(error) => return error_check("worktree-ledger", error),
    };
    live_names.insert("main".to_owned());
    live_names.insert(context.worktree.clone());
    match read_json(&context.workspace.streams_path()) {
        Ok(Some(streams)) => {
            if streams["schemaVersion"].as_u64() != Some(STREAMS_SCHEMA_VERSION) {
                return Check::ok(
                    "worktree-ledger",
                    "ledger audit waits for stream schema repair",
                );
            }
            let current = match serde_json::from_value::<BTreeMap<String, String>>(
                streams["current"].clone(),
            ) {
                Ok(current) => current,
                Err(error) => return error_check("worktree-ledger", error),
            };
            live_names.extend(current.into_keys());
        }
        Ok(None) => {}
        Err(error) => return error_check("worktree-ledger", error),
    }
    let mut reclaimable = Vec::new();
    let mut retained = Vec::new();
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(error) => return error_check("worktree-ledger", error),
        };
        if live_names.contains(&name) || !kind.is_dir() {
            continue;
        }
        let path = entry.path();
        match ledger_cleanup_issue(&path) {
            Ok(Some(reason)) => {
                retained.push((path, reason));
                continue;
            }
            Err(error) => {
                retained.push((path, error));
                continue;
            }
            Ok(None) => {}
        }
        match sidecar::read_pending(
            &path.join("pending.json"),
            crate::workspace::default_pending_state(String::new()),
        ) {
            Ok((pending, _)) => {
                if pending_has_work(&pending) {
                    retained.push((
                        path,
                        "Pending changelist files remain in this ledger.".to_owned(),
                    ));
                } else {
                    reclaimable.push(path);
                }
            }
            Err(error) => retained.push((
                path,
                format!("Unreadable or corrupt pending state: {error}"),
            )),
        }
    }
    reclaimable.sort();
    retained.sort_by(|left, right| left.0.cmp(&right.0));
    let mut records = Vec::new();
    let mut unresolved = retained.len();
    for path in reclaimable {
        if fix {
            match fs::remove_dir_all(&path) {
                Ok(()) => records.push(fixed_record(
                    "worktree-ledger",
                    Some("orphaned-worktree-ledger"),
                    &format!("removed orphan worktree ledger at {}", path.display()),
                    "removed",
                    Some(&path),
                    "removed",
                )),
                Err(error) => {
                    unresolved += 1;
                    let mut failed = record(
                        "fix",
                        "worktree-ledger",
                        false,
                        Some("orphaned-worktree-ledger"),
                        &format!(
                            "failed to remove orphan worktree ledger at {}: {error}",
                            path.display()
                        ),
                        "manual action required",
                        Some(&path),
                    );
                    failed["fixStatus"] = Value::String("failed".to_owned());
                    failed["error"] = Value::String(error.to_string());
                    records.push(failed);
                }
            }
        } else {
            unresolved += 1;
            records.push(record(
                "issue",
                "worktree-ledger",
                false,
                Some("orphaned-worktree-ledger"),
                &format!(
                    "reclaimable orphan worktree ledger at {}; remove it with sd doctor fix",
                    path.display()
                ),
                "run sd doctor fix to remove this reclaimable ledger",
                Some(&path),
            ));
        }
    }
    for (path, reason) in retained {
        let mut retained_record = record(
            if fix { "fix" } else { "issue" },
            "worktree-ledger",
            false,
            Some("orphaned-worktree-ledger"),
            &format!(
                "retained orphan worktree ledger at {}; pending work requires manual inspection",
                path.display()
            ),
            "manual inspection required; retain pending work",
            Some(&path),
        );
        retained_record["hint"] = Value::String(reason);
        if fix {
            retained_record["fixStatus"] = Value::String("retained".to_owned());
        }
        records.push(retained_record);
    }
    if records.is_empty() {
        Check::ok("worktree-ledger", "no orphan worktree ledgers")
    } else {
        Check {
            name: "worktree-ledger",
            ok: unresolved == 0,
            detail: format!("{} orphan worktree ledger(s)", records.len()),
            hint: Some("run `sd doctor fix` to remove reclaimable orphan ledgers".to_owned()),
            records,
        }
    }
}

fn pending_has_work(pending: &PendingState) -> bool {
    pending
        .chunk_ownership
        .as_ref()
        .is_some_and(|ownership| !ownership.is_empty())
        || pending.changelists.iter().any(|(name, cl)| {
            !cl.files.is_empty()
                || cl.blocks.as_ref().is_some_and(|blocks| !blocks.is_empty())
                || name != crate::workspace::DEFAULT_CHANGELIST
                || cl.description != crate::workspace::DEFAULT_CHANGELIST_DESCRIPTION
        })
}

fn ledger_cleanup_issue(path: &Path) -> Result<Option<String>, String> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
    };
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if !matches!(
            name.to_str(),
            Some("pending.json" | "state.json" | "conflicts.json" | ".lock")
        ) || !entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_file()
        {
            return Ok(Some(format!(
                "unverified ledger data at {}",
                entry.path().display()
            )));
        }
    }
    let (conflicts, _) = crate::conflicts::read_conflict_store(&path.join("conflicts.json"))
        .map_err(|error| error.to_string())?;
    if !conflicts.conflicts.is_empty() || !conflicts.extra.is_empty() {
        return Ok(Some(
            "worktree conflict data needs recovery before cleanup".to_owned(),
        ));
    }
    if read_json(&path.join("state.json"))?.is_some_and(|state| {
        !state.is_object()
            || state
                .get("staleCheckout")
                .is_some_and(|value| !value.is_null())
    }) {
        return Ok(Some(
            "worktree state needs recovery before cleanup".to_owned(),
        ));
    }
    Ok(None)
}

fn sidequest_root_check(repo_root: &Path, fix: bool) -> Check {
    let profile = match profile_store_path(repo_root) {
        Ok(profile) => profile,
        Err(error) => return error_check("sidequest-root", error),
    };
    let registry = match crate::sidequest_registry::read_profile_sidequests(&profile) {
        Ok(registry) => registry,
        Err(error) => return error_check("sidequest-root", error),
    };
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("sidequest-root", "not in a repo; skipped"),
    };
    let identity = match workspace_init::read_repo_identity(repo_root) {
        Ok(identity) => identity.map(|identity| identity.to_string()),
        Err(error) => return error_check("sidequest-root", error),
    };
    let mut records = Vec::new();
    for (name, entry) in &registry.sidequests {
        if entry.state != "orphaned"
            || !sidequest_belongs_to_repo(entry, repo_root, identity.as_deref())
        {
            continue;
        }
        let result = if fix {
            interlock::with_hook_leases(repo_root, || {
                crate::sidequest_registry::mutate_profile_sidequests(&profile, |registry| {
                    if registry.sidequests.get(name) != Some(entry) {
                        return Err(crate::sidequest_registry::SidequestStoreError::Io {
                            path: PathBuf::from(&entry.path),
                            detail: "sidequest changed during cleanup; retry the audit".to_owned(),
                        });
                    }
                    repair_orphan(&context, &profile, entry, true).map_err(|detail| {
                        crate::sidequest_registry::SidequestStoreError::Io {
                            path: PathBuf::from(&entry.path),
                            detail,
                        }
                    })?;
                    registry.sidequests.remove(name);
                    Ok(())
                })
                .map_err(|error| interlock::GitInterlockError::Invalid(error.to_string()))?;
                Ok(())
            })
            .map_err(|error| error.to_string())
        } else {
            repair_orphan(&context, &profile, entry, false)
        };
        let path = Path::new(&entry.path);
        records.push(match result {
            Ok(()) if fix => fixed_record(
                "sidequest-root",
                Some("orphaned-sidequest"),
                &format!("removed merged sidequest residue for {name}"),
                "removed",
                Some(path),
                "removed",
            ),
            Ok(()) => record(
                "issue",
                "sidequest-root",
                false,
                Some("orphaned-sidequest"),
                &format!("merged sidequest {name} has reclaimable residue"),
                "run sd doctor fix",
                Some(path),
            ),
            Err(error) => {
                let mut retained = record(
                    if fix { "fix" } else { "issue" },
                    "sidequest-root",
                    false,
                    Some("orphaned-sidequest"),
                    &format!("retained sidequest {name}: {error}"),
                    "inspect retained sidequest data and ownership before cleanup",
                    Some(path),
                );
                if fix {
                    retained["fixStatus"] = Value::String("retained".to_owned());
                }
                retained
            }
        });
    }
    Check {
        name: "sidequest-root",
        ok: records.iter().all(|record| record["ok"] == true),
        detail: format!("{} local orphaned sidequest finding(s)", records.len()),
        hint: None,
        records,
    }
}

fn repair_orphan(
    context: &RepoContext,
    profile: &Path,
    entry: &crate::sidequest_registry::SidequestEntry,
    fix: bool,
) -> Result<(), String> {
    let root = context
        .repository
        .info()
        .worktree
        .as_deref()
        .ok_or("missing repository worktree")?;
    let identity = workspace_init::read_repo_identity(root)
        .map_err(|error| error.to_string())?
        .map(|identity| identity.to_string());
    if identity.is_none() || entry.repo_identity != identity {
        return Err("a verified repository identity is required".to_owned());
    }
    for name in [&entry.name, &entry.wt_name, &entry.stream] {
        crate::workspace::validate_changelist_name(name).map_err(|error| error.to_string())?;
    }
    if entry.wt_name == "main" || entry.wt_name == context.worktree || entry.stream == "default" {
        return Err("the current worktree or default stream cannot be reclaimed".to_owned());
    }
    let path = Path::new(&entry.path);
    let expected = profile.join("sidequests").join(&entry.name);
    if !interlock::paths_equal(
        &interlock::normalize_path(path),
        &interlock::normalize_path(&expected),
    ) {
        return Err("sidequest path is outside its registered profile location".to_owned());
    }
    for directory in [
        profile.to_path_buf(),
        profile.join("sidequests"),
        path.to_path_buf(),
    ] {
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if !metadata.file_type().is_dir() => {
                return Err(format!("unsafe directory at {}", directory.display()));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot inspect {}: {error}", directory.display())),
        }
    }
    let head = context
        .repository
        .info()
        .head
        .as_deref()
        .ok_or("missing repository HEAD")?;
    let merged = Oid::from_str(
        entry
            .merged_commit
            .as_deref()
            .ok_or("no verified merge receipt")?,
    )
    .map_err(|error| error.to_string())?;
    if !context
        .repository
        .is_ancestor(
            merged,
            Oid::from_str(head).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?
    {
        return Err("the merge receipt is not reachable from repository HEAD".to_owned());
    }
    let ledger = context.workspace.worktree_dir(&entry.wt_name);
    if let Some(reason) = ledger_cleanup_issue(&ledger)? {
        return Err(reason);
    }
    let (pending, _) = sidecar::read_pending(
        &ledger.join("pending.json"),
        crate::workspace::default_pending_state(String::new()),
    )
    .map_err(|error| error.to_string())?;
    if pending_has_work(&pending) {
        return Err("pending sidequest work requires recovery".to_owned());
    }
    let repository =
        crate::git_engine::open_native_repository(root).map_err(|error| error.to_string())?;
    let mut registered = false;
    for name in &repository.worktrees().map_err(|error| error.to_string())? {
        let name = name
            .map_err(|error| error.to_string())?
            .ok_or("invalid worktree name")?;
        let worktree = repository
            .find_worktree(name)
            .map_err(|error| error.to_string())?;
        if interlock::paths_equal(
            &interlock::normalize_path(worktree.path()),
            &interlock::normalize_path(path),
        ) {
            if !matches!(
                worktree.is_locked().map_err(|error| error.to_string())?,
                git2::WorktreeLockStatus::Unlocked
            ) {
                return Err("the sidequest Git worktree is locked".to_owned());
            }
            let admin = repository.commondir().join("worktrees").join(name);
            let child = crate::git_engine::open_native_repository(admin)
                .map_err(|error| error.to_string())?;
            let head = child.head().map_err(|error| error.to_string())?;
            let tip = head.peel_to_commit().map_err(|error| error.to_string())?;
            if head.is_branch()
                || !context
                    .repository
                    .is_ancestor(tip.id(), merged)
                    .map_err(|error| error.to_string())?
            {
                return Err("the sidequest has an attached branch or unmerged commits".to_owned());
            }
            let tree = tip.tree().map_err(|error| error.to_string())?;
            let index = child.index().map_err(|error| error.to_string())?;
            if child
                .diff_tree_to_index(Some(&tree), Some(&index), None)
                .map_err(|error| error.to_string())?
                .deltas()
                .next()
                .is_some()
            {
                return Err("the sidequest has staged Git index changes".to_owned());
            }
            registered = true;
        }
    }
    protect_selected_sidequest_hooks(&repository, root, path)?;
    validate_orphan_contents(path, registered)?;
    let stream_ref = crate::stream::named_ref(&entry.stream);
    let stream_tip = match repository.find_reference(&stream_ref) {
        Ok(reference) => {
            let tip = reference
                .target()
                .ok_or("sidequest stream ref is symbolic")?;
            if !context
                .repository
                .is_ancestor(tip, merged)
                .map_err(|error| error.to_string())?
            {
                return Err("the sidequest stream ref contains unmerged work".to_owned());
            }
            Some(tip)
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    let streams_path = context.workspace.streams_path();
    let mut streams = read_json(&streams_path)?;
    let mut changed_streams = false;
    if let Some(state) = streams.as_mut() {
        let current = state["current"]
            .as_object()
            .ok_or("invalid current stream map")?;
        if state["schemaVersion"].as_u64() != Some(STREAMS_SCHEMA_VERSION)
            || !state["streams"].is_object()
            || current.iter().any(|(name, stream)| {
                stream.as_str().is_none()
                    || (stream.as_str() == Some(&entry.stream) && name != &entry.wt_name)
            })
            || current
                .get(&entry.wt_name)
                .is_some_and(|stream| stream.as_str() != Some(&entry.stream))
        {
            return Err("sidequest stream metadata has an ambiguous or active binding".to_owned());
        }
        if let Some(tip) = state["streams"][&entry.stream]
            .get("tip")
            .filter(|tip| !tip.is_null())
        {
            let tip = Oid::from_str(tip.as_str().ok_or("invalid stream tip")?)
                .map_err(|error| error.to_string())?;
            if !context
                .repository
                .is_ancestor(tip, merged)
                .map_err(|error| error.to_string())?
            {
                return Err("sidequest stream metadata contains unmerged work".to_owned());
            }
        }
        changed_streams |= state["current"]
            .as_object_mut()
            .ok_or("invalid current stream map")?
            .remove(&entry.wt_name)
            .is_some();
        changed_streams |= state["streams"]
            .as_object_mut()
            .ok_or("invalid streams map")?
            .remove(&entry.stream)
            .is_some();
    }
    if !fix {
        return Ok(());
    }
    if registered {
        context
            .repository
            .worktree_remove_force(path)
            .map_err(|error| error.to_string())?;
    }
    match fs::symlink_metadata(path) {
        Ok(_) => fs::remove_dir_all(path)
            .map_err(|error| format!("cannot remove {}: {error}", path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    if let Some(tip) = stream_tip {
        context
            .repository
            .delete_reference(&stream_ref, Some(tip))
            .map_err(|error| error.to_string())?;
    }
    if changed_streams {
        write_json(
            &streams_path,
            streams.as_ref().ok_or("missing stream store")?,
        )?;
    }
    Ok(())
}

fn protect_selected_sidequest_hooks(
    repository: &git2::Repository,
    root: &Path,
    candidate: &Path,
) -> Result<(), String> {
    let mut roots = vec![root.to_path_buf()];
    for name in &repository.worktrees().map_err(|error| error.to_string())? {
        let name = name
            .map_err(|error| error.to_string())?
            .ok_or("invalid worktree name")?;
        roots.push(
            repository
                .find_worktree(name)
                .map_err(|error| error.to_string())?
                .path()
                .to_path_buf(),
        );
    }
    for root in roots {
        let child = match crate::git_engine::open_native_repository(&root) {
            Ok(child) => child,
            Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let configured = match child
            .config()
            .map_err(|error| error.to_string())?
            .get_path("core.hooksPath")
        {
            Ok(path) => path,
            Err(error) if error.code() == git2::ErrorCode::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        let mut path = if configured.is_absolute() {
            configured
        } else {
            root.join(configured)
        };
        let mut visited = BTreeSet::new();
        loop {
            let normalized = interlock::normalize_path(&path);
            let actual = fs::canonicalize(&path).unwrap_or_else(|_| normalized.clone());
            let candidate_actual = fs::canonicalize(candidate)
                .unwrap_or_else(|_| interlock::normalize_path(candidate));
            if normalized
                .ancestors()
                .any(|parent| interlock::paths_equal(parent, candidate))
                || actual
                    .ancestors()
                    .any(|parent| interlock::paths_equal(parent, &candidate_actual))
            {
                return Err("a selected Git hook dispatcher still uses the sidequest".to_owned());
            }
            let Some(owner) = interlock::managed_hooks_owner(&path) else {
                break;
            };
            if !visited.insert(crate::workspace::normalize_workspace_path(
                &normalized.to_string_lossy(),
            )) {
                return Err("a selected hook chain contains a cycle".to_owned());
            }
            let provenance = crate::interlock_meta::read_interlock_provenance(
                &owner.join(".sd").join("git-hooks-meta.json"),
            )
            .map_err(|error| error.to_string())?;
            if !interlock::valid_provenance(
                &provenance,
                &owner,
                &owner.join(".sd").join("git-hooks"),
            ) {
                return Err("a selected hook chain has unverified provenance".to_owned());
            }
            path = interlock::provenance_prior_path(&provenance, &owner);
        }
    }
    Ok(())
}

fn validate_orphan_contents(root: &Path, registered: bool) -> Result<(), String> {
    let mut directories = vec![root.to_path_buf()];
    let mut has_hooks = false;
    while let Some(directory) = directories.pop() {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && directory == root => {
                continue
            }
            Err(error) => return Err(format!("cannot inspect {}: {error}", directory.display())),
        };
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            if kind.is_dir()
                && (matches!(relative.as_str(), ".sd" | ".sd/git-hooks")
                    || relative.strip_prefix(".sd/git-hooks/").is_some_and(|name| {
                        !name.contains('/') && interlock::is_generation_dir_name(name)
                    }))
            {
                directories.push(path);
                continue;
            }
            if !kind.is_file() {
                return Err(format!("unverified sidequest data at {}", path.display()));
            }
            let hook_file_name =
                relative.strip_prefix(".sd/git-hooks/").and_then(|rest| {
                    match rest.split_once('/') {
                        Some((gen_dir, file))
                            if interlock::is_generation_dir_name(gen_dir)
                                && !file.contains('/') =>
                        {
                            Some(file)
                        }
                        None => Some(rest),
                        _ => None,
                    }
                });
            match relative.as_str() {
                ".git" if registered => {}
                ".sd/git-hooks-meta.json" => has_hooks = true,
                ".sd/git-hooks/.lock"
                    if entry.metadata().map_err(|error| error.to_string())?.len() == 0 => {}
                _ if hook_file_name == Some("prior.path") => has_hooks = true,
                _ if matches!(
                    hook_file_name,
                    Some("pre-commit" | "reference-transaction" | "pre-push")
                ) =>
                {
                    let (verb, guidance) = if hook_file_name == Some("pre-push") {
                        ("push", "sd push")
                    } else {
                        ("commit", "sd submit")
                    };
                    if fs::read_to_string(&path).map_err(|error| error.to_string())?
                        != interlock::hook_body(verb, guidance)
                    {
                        return Err(format!("unverified hook content at {}", path.display()));
                    }
                    has_hooks = true;
                }
                _ => return Err(format!("unverified sidequest data at {}", path.display())),
            }
        }
    }
    if has_hooks {
        let hooks = root.join(".sd").join("git-hooks");
        let provenance = crate::interlock_meta::read_interlock_provenance(
            &root.join(".sd").join("git-hooks-meta.json"),
        )
        .map_err(|error| error.to_string())?;
        if !interlock::valid_provenance(&provenance, root, &hooks) {
            return Err("sidequest hook provenance is not authentic".to_owned());
        }
        let pointer = provenance.resolved_managed_path.join("prior.path");
        match fs::read_to_string(&pointer) {
            Ok(pointer)
                if interlock::paths_equal(
                    Path::new(pointer.trim_end()),
                    &interlock::provenance_prior_path(&provenance, root),
                ) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("sidequest prior hook pointer is not authentic".to_owned()),
        }
    }
    Ok(())
}

fn perf_reports_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("perf-reports", "not in a repo; skipped"),
        Err(_) => return Check::ok("perf-reports", "not in a repo; skipped"),
    };
    let directory = context.workspace.root().join("perf");
    if !directory.exists() {
        return Check::ok("perf-reports", "no perf reports; skipped");
    }
    let mut reports = fs::read_dir(&directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
        })
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    reports.sort();
    if reports.len() <= PERF_REPORT_RETENTION {
        return Check::ok(
            "perf-reports",
            format!(
                "{} perf report(s) within retention of {}",
                reports.len(),
                PERF_REPORT_RETENTION
            ),
        );
    }
    let stale_count = reports.len() - PERF_REPORT_RETENTION;
    let stale = reports.drain(..stale_count).collect::<Vec<_>>();
    if !fix {
        return Check {
            name: "perf-reports",
            ok: false,
            detail: format!(
                "{} perf reports exceed retention of {}; {} prunable",
                reports.len() + stale_count,
                PERF_REPORT_RETENTION,
                stale_count
            ),
            hint: Some("run `sd doctor fix` to prune old perf reports".to_owned()),
            records: vec![record(
                "issue",
                "perf-reports",
                false,
                Some("perf-reports"),
                &format!("{stale_count} perf report(s) beyond the newest {PERF_REPORT_RETENTION}"),
                "run `sd doctor fix`",
                Some(&directory),
            )],
        };
    }
    let mut records = Vec::new();
    let mut unresolved = 0;
    for path in stale {
        if fs::remove_file(&path).is_ok() {
            records.push(fixed_record(
                "perf-reports",
                Some("perf-reports"),
                &format!("removed old perf report {}", path.display()),
                "removed",
                Some(&path),
                "removed",
            ));
        } else {
            unresolved += 1;
            records.push(record(
                "issue",
                "perf-reports",
                false,
                Some("perf-reports"),
                &format!("could not remove old perf report {}", path.display()),
                "manual action required",
                Some(&path),
            ));
        }
    }
    Check {
        name: "perf-reports",
        ok: unresolved == 0,
        detail: format!(
            "pruned {} old perf report(s), kept newest {}",
            stale_count - unresolved,
            PERF_REPORT_RETENTION
        ),
        hint: Some("some perf reports could not be removed".to_owned()),
        records,
    }
}

fn stale_opened_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("stale-opened", "not in a repo; skipped"),
        Err(_) => return Check::ok("stale-opened", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("stale-opened", error),
    };
    let mut duplicates = Vec::new();
    let mut seen = BTreeSet::new();
    for (cl_name, changelist) in &state.changelists {
        for file in &changelist.files {
            let key = format!(
                "{cl_name}:{}",
                normalize_workspace_path(&file.workspace_path)
            );
            if !seen.insert(key) {
                duplicates.push((cl_name.clone(), file.workspace_path.clone()));
            }
        }
    }
    if duplicates.is_empty() {
        return Check::ok("stale-opened", "no safe stale opened metadata found");
    }
    if fix {
        let result = store.with_pending_lock(&timestamp(), |state| {
            for changelist in state.changelists.values_mut() {
                let mut seen = BTreeSet::new();
                changelist
                    .files
                    .retain(|file| seen.insert(normalize_workspace_path(&file.workspace_path)));
            }
            Ok(())
        });
        if let Err(error) = result {
            return error_check("stale-opened", error);
        }
        return Check {
            name: "stale-opened",
            ok: true,
            detail: format!(
                "removed {} duplicate stale opened record(s)",
                duplicates.len()
            ),
            hint: None,
            records: duplicates
                .iter()
                .map(|(_, path)| {
                    fixed_record(
                        "stale-opened",
                        Some("stale-opened"),
                        "removed duplicate stale opened metadata",
                        "removed",
                        Some(Path::new(path)),
                        "removed",
                    )
                })
                .collect(),
        };
    }
    Check {
        name: "stale-opened",
        ok: false,
        detail: format!("{} safe stale opened record(s)", duplicates.len()),
        hint: Some("run `sd doctor fix` to remove safe stale pending metadata".to_owned()),
        records: duplicates
            .iter()
            .map(|(_, path)| {
                record(
                    "issue",
                    "stale-opened",
                    false,
                    Some("stale-opened"),
                    "duplicate opened metadata is stale",
                    "run sd doctor fix",
                    Some(Path::new(path)),
                )
            })
            .collect(),
    }
}

fn sidecar_opened_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("sidecar-opened", "not a soda workspace; skipped"),
        Err(_) => return Check::ok("sidecar-opened", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("sidecar-opened", error),
    };
    let count = state
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .filter(|file| {
            repo_rel(repo_root, &file.workspace_path)
                .is_some_and(|path| path == ".sd" || path.starts_with(".sd/"))
        })
        .count();
    if count == 0 {
        return Check::ok("sidecar-opened", "no soda-owned pending records");
    }
    if fix {
        if let Err(error) = store.with_pending_lock(&timestamp(), |state| {
            for changelist in state.changelists.values_mut() {
                changelist.files.retain(|file| {
                    !repo_rel(repo_root, &file.workspace_path)
                        .is_some_and(|path| path == ".sd" || path.starts_with(".sd/"))
                });
            }
            Ok(())
        }) {
            return error_check("sidecar-opened", error);
        }
        return Check {
            name: "sidecar-opened",
            ok: true,
            detail: format!("dropped {count} soda-owned pending record(s)"),
            hint: None,
            records: vec![fixed_record(
                "sidecar-opened",
                Some("sidecar-opened"),
                &format!("dropped {count} soda-owned pending record(s) under .sd/"),
                "removed",
                Some(context.workspace.root()),
                "removed",
            )],
        };
    }
    Check::issue(
        "sidecar-opened",
        format!("{count} soda-owned pending record(s)"),
        "run `sd doctor fix` to drop soda-owned pending records",
        CheckRecord::new(
            "issue",
            "sidecar-opened",
            false,
            Some("sidecar-opened"),
            &format!("{count} soda-owned pending record(s) under .sd/"),
            "run `sd doctor fix`",
            Some(context.workspace.root()),
        ),
    )
}

fn missing_workspace_opened_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("missing-workspace-opened", "not a soda workspace; skipped"),
        Err(_) => return Check::ok("missing-workspace-opened", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("missing-workspace-opened", error),
    };
    let audit = match workspace_repair::audit_missing_workspace_opened(&state, &context.repository)
    {
        Ok(audit) => audit,
        Err(error) => return error_check("missing-workspace-opened", error),
    };
    if audit.records.is_empty() {
        return Check::ok(
            "missing-workspace-opened",
            "no missing workspace opened files",
        );
    }
    if fix {
        match store.repair_missing_workspace_opened(&context.repository, &timestamp()) {
            Ok(repair) => {
                let mut records = Vec::new();
                for item in repair.dropped.iter().chain(repair.restored.iter()) {
                    records.push(fixed_record(
                        "missing-workspace-opened",
                        Some("missing-workspace-opened"),
                        &format!(
                            "{} in change {} was repaired",
                            item.depot_path, item.cl_name
                        ),
                        if item.heal == workspace_repair::MissingWorkspaceHeal::RestoreHead {
                            "restored-from-head"
                        } else {
                            "removed"
                        },
                        Some(Path::new(&item.repo_rel)),
                        if item.heal == workspace_repair::MissingWorkspaceHeal::RestoreHead {
                            "restored"
                        } else {
                            "removed"
                        },
                    ));
                }
                for item in &repair.retained {
                    records.push(record(
                        "issue",
                        "missing-workspace-opened",
                        false,
                        Some("missing-workspace-opened"),
                        &format!("{} could not be repaired", item.depot_path),
                        "manual action required",
                        Some(Path::new(&item.repo_rel)),
                    ));
                }
                Check {
                    name: "missing-workspace-opened",
                    ok: repair.retained.is_empty(),
                    detail: format!(
                        "dropped {}, restored {}, retained {} missing workspace opened file(s)",
                        repair.dropped.len(),
                        repair.restored.len(),
                        repair.retained.len()
                    ),
                    hint: Some("restore or revert retained missing edits manually".to_owned()),
                    records,
                }
            }
            Err(error) => error_check("missing-workspace-opened", error),
        }
    } else {
        let records = audit
            .records
            .iter()
            .map(|item| {
                record(
                    "issue",
                    "missing-workspace-opened",
                    false,
                    Some("missing-workspace-opened"),
                    &format!(
                        "{} in change {} is opened for {} but missing from the workspace",
                        item.depot_path, item.cl_name, item.action
                    ),
                    "run sd doctor fix",
                    Some(Path::new(&item.repo_rel)),
                )
            })
            .collect::<Vec<_>>();
        Check {
            name: "missing-workspace-opened",
            ok: false,
            detail: format!(
                "{} opened file(s) missing from workspace",
                audit.records.len()
            ),
            hint: Some("run `sd doctor fix` to repair missing workspace opened files".to_owned()),
            records,
        }
    }
}

fn index_stat_cache_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("index-stat-cache", "not in a repo; skipped"),
    };
    let paths = match context.repository.missing_index_stat_paths() {
        Ok(paths) => paths,
        Err(error) => return error_check("index-stat-cache", error),
    };
    if paths.is_empty() {
        return Check::ok("index-stat-cache", "index stat metadata is present");
    }
    let dirty = match context.repository.raw_worktree_status() {
        Ok(entries) => entries
            .into_iter()
            .filter(|entry| !entry.worktree.is_empty() || entry.conflicted)
            .map(|entry| entry.path)
            .collect::<BTreeSet<_>>(),
        Err(_) => BTreeSet::new(),
    };
    let actionable = paths
        .iter()
        .filter(|path| !dirty.contains(*path))
        .cloned()
        .collect::<Vec<_>>();
    if actionable.is_empty() {
        return Check::ok(
            "index-stat-cache",
            format!(
                "{} missing stat cache entries retained for verified dirty worktree paths",
                paths.len()
            ),
        );
    }
    if !fix {
        return Check::issue(
            "index-stat-cache",
            format!(
                "{} index entries have no stat cache; status must verify their contents",
                actionable.len()
            ),
            "run sd doctor fix",
            CheckRecord::new(
                "issue",
                "index-stat-cache",
                false,
                Some("missing-stat-cache"),
                &format!(
                    "{} index entries have no stat cache; content checks deferred until repair",
                    actionable.len()
                ),
                "run sd doctor fix",
                None,
            ),
        );
    }
    crate::progress::phase("Verifying file contents to rebuild Git index metadata");
    match context.repository.refresh_index_stat_cache() {
        Ok((refreshed, dirty)) => Check {
            name: "index-stat-cache",
            ok: true,
            detail: "verified index stat metadata".to_owned(),
            hint: None,
            records: vec![fixed_record(
                "index-stat-cache",
                Some("missing-stat-cache"),
                &format!("refreshed {refreshed} index stat entries; preserved {dirty} paths with worktree changes"),
                "refreshed",
                None,
                "refreshed",
            )],
        },
        Err(error) => error_check("index-stat-cache", error),
    }
}

fn phantom_dirty_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("phantom-dirty", "not in a repo; skipped"),
    };
    let paths = match reconcile::phantom_dirty_paths(&context.repository) {
        Ok(paths) => paths,
        Err(error) => return error_check("phantom-dirty", error),
    };
    if paths.is_empty() {
        return Check::ok("phantom-dirty", "no phantom-dirty working-tree paths found");
    }
    if !fix {
        return Check {
            name: "phantom-dirty",
            ok: false,
            detail: format!("{} phantom-dirty working-tree path(s)", paths.len()),
            hint: Some("run `sd doctor fix` to refresh their index stat data".to_owned()),
            records: paths
                .iter()
                .map(|path| {
                    record(
                        "issue",
                        "phantom-dirty",
                        false,
                        Some("phantom-dirty"),
                        "git reports this path modified but it is byte-identical to HEAD after filters",
                        "run sd doctor fix",
                        Some(Path::new(path)),
                    )
                })
                .collect(),
        };
    }
    let Some(head) = context.repository.info().head.as_deref() else {
        return error_check("phantom-dirty", "cannot repair phantom paths without HEAD");
    };
    let Ok(head) = Oid::from_str(head) else {
        return error_check("phantom-dirty", "repository HEAD is not a valid commit id");
    };
    let mut records = Vec::new();
    let mut unresolved = 0;
    for path in paths {
        match context
            .repository
            .refresh_phantom_path(head, Path::new(&path))
        {
            Ok(()) => records.push(fixed_record(
                "phantom-dirty",
                Some("phantom-dirty"),
                "refreshed phantom index stat data and verified clean working-tree status",
                "restored",
                Some(Path::new(&path)),
                "restored",
            )),
            Err(error) => {
                unresolved += 1;
                records.push(record(
                    "issue",
                    "phantom-dirty",
                    false,
                    Some("phantom-dirty"),
                    &error.to_string(),
                    "manual action required",
                    Some(Path::new(&path)),
                ));
            }
        }
    }
    Check {
        name: "phantom-dirty",
        ok: unresolved == 0,
        detail: format!(
            "restored {} phantom-dirty path(s)",
            records.len() - unresolved
        ),
        hint: Some("manual action is required for paths that could not be restored".to_owned()),
        records,
    }
}

fn case_collision_check(repo_root: &Path, _fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("case-collision", "not in a repo; skipped"),
    };
    let entries = match context.repository.list_index_entries() {
        Ok(entries) => entries,
        Err(_) => return Check::ok("case-collision", "no readable git index; skipped"),
    };
    let mut variants: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in entries {
        variants
            .entry(entry.path.to_lowercase())
            .or_default()
            .push(entry.path);
    }
    let collisions = variants
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .collect::<Vec<_>>();
    if collisions.is_empty() {
        return Check::ok(
            "case-collision",
            "no case-only path collisions in the index",
        );
    }
    let records = collisions
        .iter()
        .map(|(_, paths)| {
            record(
                "issue",
                "case-collision",
                false,
                Some("case-collision"),
                &format!(
                    "the index tracks case-only siblings {}",
                    paths.join(" and ")
                ),
                "resolve with `sd revert <path> -f`",
                Some(Path::new(&paths[0])),
            )
        })
        .collect::<Vec<_>>();
    Check {
        name: "case-collision",
        ok: false,
        detail: format!(
            "{} case-only path collision(s) in the index",
            collisions.len()
        ),
        hint: Some("resolve each collision with `sd revert <path> -f`".to_owned()),
        records,
    }
}

fn git_index_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("git-index", "not in a repo; skipped"),
    };
    let index_path = context.repository.info().git_dir.join("index");
    let lock_path = context.repository.info().git_dir.join("index.lock");
    let mut preceding = None;
    if let Some(check) = git_index_lock_check(repo_root, &lock_path, fix) {
        if !check.ok {
            return check;
        }
        preceding = Some(check);
    }
    if !index_path.exists() {
        return merge_git_index_check(preceding, Check::ok("git-index", "no git index; skipped"));
    }

    fn git_index_lock_check(repo_root: &Path, lock_path: &Path, fix: bool) -> Option<Check> {
        let metadata = match fs::symlink_metadata(lock_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => return Some(error_check("git-index", error)),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Some(Check::issue(
                "git-index",
                "git index lock is not a regular file",
                "inspect the unsupported index lock entry manually",
                CheckRecord::new(
                    "issue",
                    "git-index-lock",
                    false,
                    Some("unsupported-index-lock"),
                    "the Git index lock is not a non-redirected regular file",
                    "inspect and remove only after proving no Git writer owns it",
                    Some(lock_path),
                ),
            ));
        }
        let now_ms = crate::locks::current_unix_millis();
        match crate::locks::classify_git_lock_owner(lock_path) {
            crate::locks::GitLockOwnership::SodaLive(owner) => {
                let summary = owner.format_summary(now_ms);
                return Some(Check::issue(
                    "git-index",
                    "git index is locked by a live Soda process",
                    "wait for or stop the live Soda process; do not remove an active index lock",
                    CheckRecord::new(
                        "issue",
                        "git-index-lock",
                        false,
                        Some("live-soda-index-lock"),
                        &format!("the git index is locked by a live Soda process ({summary})"),
                        "wait for or stop the live Soda process; do not remove an active index lock",
                        Some(lock_path),
                    ),
                ));
            }
            crate::locks::GitLockOwnership::HostMismatch(owner) => {
                let summary = owner.format_summary(now_ms);
                return Some(Check::issue(
                    "git-index",
                    "git index lock belongs to another host",
                    "inspect the lock on the owning host before removing it",
                    CheckRecord::new(
                        "issue",
                        "git-index-lock",
                        false,
                        Some("host-mismatch-index-lock"),
                        &format!(
                            "the git index lock belongs to another host ({summary}); refusing automatic removal"
                        ),
                        "inspect the lock on the owning host before removing it",
                        Some(lock_path),
                    ),
                ));
            }
            crate::locks::GitLockOwnership::SodaDead(owner) => {
                let summary = owner.format_summary(now_ms);
                if !fix {
                    return Some(Check::issue(
                        "git-index",
                        "git index lock belongs to a dead Soda process",
                        "run `sd doctor fix` to reclaim the dead Soda index lock",
                        CheckRecord::new(
                            "issue",
                            "git-index-lock",
                            false,
                            Some("dead-soda-index-lock"),
                            &format!(
                                "the git index lock belongs to a dead Soda process ({summary})"
                            ),
                            "run `sd doctor fix`",
                            Some(lock_path),
                        ),
                    ));
                }
                return match crate::locks::reclaim_dead_soda_git_lock(lock_path) {
                    Ok(Some(_)) => Some(Check {
                        name: "git-index",
                        ok: true,
                        detail: format!("removed dead Soda git index lock ({summary})"),
                        hint: None,
                        records: vec![fixed_record(
                            "git-index-lock",
                            Some("dead-soda-index-lock"),
                            &format!("removed dead Soda git index lock ({summary})"),
                            "removed",
                            Some(lock_path),
                            "removed",
                        )],
                    }),
                    Ok(None) if !lock_path.exists() => Some(Check::ok(
                        "git-index",
                        "dead Soda git index lock disappeared during repair; preserved replacement state",
                    )),
                    Ok(None) => Some(Check::issue(
                        "git-index",
                        "git index lock changed during inspection",
                        "leave the replacement lock intact and rerun doctor",
                        CheckRecord::new(
                            "issue",
                            "git-index-lock",
                            false,
                            Some("changed-index-lock"),
                            "the git index lock changed after dead-owner inspection",
                            "leave the replacement lock intact and rerun `sd doctor`",
                            Some(lock_path),
                        ),
                    )),
                    Err(error) => Some(error_check("git-index", error)),
                };
            }
            crate::locks::GitLockOwnership::Foreign => {}
        }
        let resolver =
            match ConfigResolver::from_platform(Some(repo_root.to_path_buf()), BTreeMap::new()) {
                Ok(resolver) => resolver,
                Err(error) => return Some(error_check("git-index", error)),
            };
        let resolved = match resolver.resolve(ConfigKey::DoctorIndexLockStaleHours) {
            Ok(Some(resolved)) => resolved,
            Ok(None) => {
                return Some(error_check(
                    "git-index",
                    "doctor.indexLockStaleHours has no effective value",
                ))
            }
            Err(error) => return Some(error_check("git-index", error)),
        };
        let stale_after = match parse_index_lock_stale_age(&resolved.value) {
            Ok(value) => value,
            Err(error) => return Some(error_check("git-index", error)),
        };
        let modified = match metadata.modified() {
            Ok(modified) => modified,
            Err(error) => return Some(error_check("git-index", error)),
        };
        let stale = lock_is_stale(modified, stale_after);
        if !stale {
            return Some(Check::issue(
                "git-index",
                "git index is locked by a recent writer",
                "wait for or stop the other Git writer; do not remove valid index state",
                CheckRecord::new(
                    "issue",
                    "git-index",
                    false,
                    Some("inspection-error"),
                    &format!(
                        "the git index is locked by a writer newer than doctor.indexLockStaleHours={}",
                        resolved.value
                    ),
                    "wait for or stop the other Git writer; do not remove valid index state",
                    Some(lock_path),
                ),
            ));
        }
        if !fix {
            return Some(Check::issue(
                "git-index",
                "git index lock is stale by configured age",
                "run `sd doctor fix` to recheck and remove the stale index lock",
                CheckRecord::new(
                    "issue",
                    "git-index-lock",
                    false,
                    Some("stale-index-lock"),
                    &format!(
                        "the git index lock is at least doctor.indexLockStaleHours={} old",
                        resolved.value
                    ),
                    "run `sd doctor fix`",
                    Some(lock_path),
                ),
            ));
        }
        let unchanged = match fs::symlink_metadata(lock_path) {
            Ok(current) => {
                current.is_file()
                    && !current.file_type().is_symlink()
                    && current.len() == metadata.len()
                    && current.modified().is_ok_and(|value| value == modified)
                    && lock_is_stale(modified, stale_after)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Some(error_check("git-index", error)),
        };
        if !unchanged {
            return Some(Check::issue(
                "git-index",
                "git index lock changed during inspection",
                "leave the replacement lock intact and rerun doctor",
                CheckRecord::new(
                    "issue",
                    "git-index-lock",
                    false,
                    Some("changed-index-lock"),
                    "the git index lock changed after stale-age inspection",
                    "leave the replacement lock intact and rerun `sd doctor`",
                    Some(lock_path),
                ),
            ));
        }
        match fs::remove_file(lock_path) {
            Ok(()) => {
                crate::locks::remove_git_lock_owner(lock_path);
                Some(Check {
                    name: "git-index",
                    ok: true,
                    detail: format!(
                        "removed stale git index lock at doctor.indexLockStaleHours={}",
                        resolved.value
                    ),
                    hint: None,
                    records: vec![fixed_record(
                        "git-index-lock",
                        Some("stale-index-lock"),
                        &format!(
                            "removed stale git index lock after doctor.indexLockStaleHours={}",
                            resolved.value
                        ),
                        "removed",
                        Some(lock_path),
                        "removed",
                    )],
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Check::ok(
                "git-index",
                "stale git index lock disappeared during repair; preserved replacement state",
            )),
            Err(error) => Some(error_check("git-index", error)),
        }
    }

    fn lock_is_stale(modified: SystemTime, stale_after: Duration) -> bool {
        SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age >= stale_after)
    }
    let unreadable = match context.repository.list_index_entries() {
        Ok(_) => {
            let staged_paths = match context.repository.staged_index_paths() {
                Ok(paths) if paths.is_empty() => {
                    return merge_git_index_check(
                        preceding,
                        Check::ok("git-index", "git index is readable"),
                    );
                }
                Ok(paths) => paths,
                Err(error) => return error_check("git-index-staged", error),
            };
            let issues = match context.repository.staged_index_issues() {
                Ok(issues) => issues,
                Err(error) => return error_check("git-index-staged", error),
            };
            if issues.is_empty() {
                return Check::ok("git-index", "git index is readable");
            }
            if fix {
                let backup_path = match context.repository.unstage_index_paths(&staged_paths) {
                    Ok(path) => path,
                    Err(error) => return error_check("git-index-staged", error),
                };
                let remaining = match context.repository.staged_index_paths() {
                    Ok(paths) => paths,
                    Err(error) => {
                        return error_check(
                            "git-index-staged",
                            format!("{error}; original index backup: {}", backup_path.display()),
                        )
                    }
                };
                if !remaining.is_empty() {
                    return error_check(
                        "git-index-staged",
                        format!(
                            "index unstaging left staged paths: {}; original index backup: {}",
                            remaining.join(", "),
                            backup_path.display()
                        ),
                    );
                }
                return merge_git_index_check(
                    preceding,
                    Check {
                    name: "git-index-staged",
                    ok: true,
                    detail: format!(
                        "unstaged {} path(s); original index saved at {}",
                        issues.len(),
                        backup_path.display()
                    ),
                    hint: None,
                    records: issues
                        .into_iter()
                        .map(|(path, issue)| {
                            let mut repair = fixed_record(
                                "git-index-staged",
                                Some(issue),
                                &format!(
                                    "unstaged index content without changing worktree files; original index saved at {}",
                                    backup_path.display()
                                ),
                                "unstaged",
                                Some(&repo_root.join(&path)),
                                "unstaged",
                            );
                            if let Some(object) = repair.as_object_mut() {
                                object.insert(
                                    "backupPath".to_owned(),
                                    Value::String(backup_path.to_string_lossy().into_owned()),
                                );
                            }
                            repair
                        })
                        .collect(),
                    },
                );
            }
            return Check {
                name: "git-index-staged",
                ok: false,
                detail: format!(
                    "{} path(s) have staged or conflicted index content",
                    issues.len()
                ),
                hint: None,
                records: issues
                    .into_iter()
                    .map(|(path, issue)| {
                        record(
                            "issue",
                            "git-index-staged",
                            false,
                            Some(issue),
                            &crate::git_engine::staged_index_detail(&path, issue),
                            "run `sd doctor fix` to back up and unstage this index path without changing worktree files",
                            Some(&repo_root.join(&path)),
                        )
                    })
                    .collect(),
            };
        }
        Err(crate::git_engine::GitRepositoryError::NonUtf8Path) => {
            return Check::issue(
                "git-index",
                "git index contains a valid non-UTF-8 path",
                "inspect staged content and repair it explicitly; sd doctor fix does not rebuild this index",
                CheckRecord::new(
                    "issue",
                    "git-index",
                    false,
                    Some("git-index-non-utf8"),
                    "the git index is readable but contains a non-UTF-8 path",
                    "sd doctor fix preserves valid non-UTF-8 index content",
                    Some(&index_path),
                ),
            );
        }
        Err(_) => true,
    };
    if !unreadable {
        return Check::ok("git-index", "git index is readable");
    }
    if !fix {
        return Check::issue(
            "git-index",
            "git index is unreadable",
            "run `sd doctor fix` to rebuild the git index from HEAD",
            CheckRecord::new(
                "issue",
                "git-index",
                false,
                Some("git-index-unreadable"),
                "the git index is unreadable",
                "run `sd doctor fix`",
                Some(&index_path),
            ),
        );
    }
    let Some(head) = context.repository.info().head.as_deref() else {
        return error_check("git-index", "cannot rebuild the index without HEAD");
    };
    let Ok(head) = Oid::from_str(head) else {
        return error_check("git-index", "repository HEAD is not a valid commit id");
    };
    let tree = match context.repository.commit_tree_id(head) {
        Ok(tree) => tree,
        Err(error) => return error_check("git-index", error),
    };
    if let Err(error) = fs::remove_file(&index_path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            return error_check(
                "git-index",
                format!("could not remove corrupt git index: {error}"),
            );
        }
    }
    match context.repository.read_tree(tree) {
        Ok(()) if context.repository.list_index_entries().is_ok() => merge_git_index_check(
            preceding,
            Check {
                name: "git-index",
                ok: true,
                detail: "rebuilt the git index from HEAD".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "git-index",
                    Some("git-index-unreadable"),
                    "rebuilt the git index from HEAD without changing the worktree",
                    "rebuilt",
                    Some(&index_path),
                    "rebuilt",
                )],
            },
        ),
        Ok(()) => error_check("git-index", "git index rebuild left the index unreadable"),
        Err(error) => error_check("git-index", error),
    }
}

fn merge_git_index_check(prefix: Option<Check>, mut current: Check) -> Check {
    let Some(mut prefix) = prefix else {
        return current;
    };
    current.detail = format!("{}; {}", prefix.detail, current.detail);
    prefix.records.append(&mut current.records);
    current.records = prefix.records;
    current
}

fn ignored_opened_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("ignored-opened", "not a soda workspace; skipped"),
        Err(_) => return Check::ok("ignored-opened", "not in a repo; skipped"),
    };
    let (store, state) = match pending_state(&context) {
        Ok(value) => value,
        Err(error) => return error_check("ignored-opened", error),
    };
    let mut found = BTreeSet::new();
    for file in state
        .changelists
        .values()
        .flat_map(|changelist| &changelist.files)
    {
        if file.auto != Some(true) {
            continue;
        }
        let Some(relative) = repo_rel(repo_root, &file.workspace_path) else {
            continue;
        };
        match is_ignored_path(repo_root, &relative) {
            Ok(true) => {
                found.insert(relative);
            }
            Ok(false) => {}
            Err(error) => return error_check("ignored-opened", error),
        }
    }
    if found.is_empty() {
        return Check::ok("ignored-opened", "no auto-opened ignored paths");
    }
    if fix {
        if let Err(error) = store.with_pending_lock(&timestamp(), |state| {
            for changelist in state.changelists.values_mut() {
                changelist.files.retain(|file| {
                    repo_rel(repo_root, &file.workspace_path).is_none_or(|relative| {
                        !found.contains(&relative) || file.auto != Some(true)
                    })
                });
            }
            Ok(())
        }) {
            return error_check("ignored-opened", error);
        }
        return Check {
            name: "ignored-opened",
            ok: true,
            detail: format!("dropped {} auto-opened ignored path(s)", found.len()),
            hint: None,
            records: vec![fixed_record(
                "ignored-opened",
                Some("ignored-opened"),
                &format!("dropped {} auto-opened ignored path(s)", found.len()),
                "removed",
                Some(context.workspace.root()),
                "removed",
            )],
        };
    }
    Check {
        name: "ignored-opened",
        ok: false,
        detail: format!("{} auto-opened ignored path(s)", found.len()),
        hint: Some("run `sd doctor fix` to drop auto-opened ignored paths".to_owned()),
        records: found
            .iter()
            .map(|path| {
                record(
                    "issue",
                    "ignored-opened",
                    false,
                    Some("ignored-opened"),
                    &format!("auto-opened ignored path {path}"),
                    "run `sd doctor fix`",
                    Some(Path::new(path)),
                )
            })
            .collect(),
    }
}

fn is_ignored_path(repo_root: &Path, relative: &str) -> Result<bool, String> {
    let repository = crate::git_engine::discover_native_repository(repo_root)
        .map_err(|error| error.to_string())?;
    let index = repository.index().map_err(|error| error.to_string())?;
    if index.get_path(Path::new(relative), 0).is_some() {
        return Ok(false);
    }
    repository
        .status_should_ignore(Path::new(relative))
        .map_err(|error| error.to_string())
}

fn git_interlock_check(
    repo_root: &Path,
    fix: bool,
    baseline: Option<&Path>,
    backup: Option<&Path>,
) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("git-interlock", "not in a repo; skipped"),
        Err(_) => return Check::ok("git-interlock", "not in a repo; skipped"),
    };
    let legacy = match interlock::inspect_legacy_interlock_for_doctor(repo_root) {
        Ok(legacy) => legacy,
        Err(error) => return error_check("git-interlock", error),
    };
    let mut legacy_actions = Vec::new();
    if legacy.has_legacy() {
        if !fix {
            let mut details = Vec::new();
            if legacy.legacy_disabled_marker {
                details.push("legacy .disabled marker");
            }
            if legacy.legacy_provenance {
                details.push("legacy git-hooks-meta.json provenance");
            }
            if legacy.legacy_hooks_dir.is_some() {
                details.push("provenance-less legacy git-hooks directory");
            }
            let detail = format!(
                "legacy Git interlock state detected ({})",
                details.join(", ")
            );
            return Check {
                name: "git-interlock",
                ok: false,
                detail: detail.clone(),
                hint: Some("run `sd doctor fix` to migrate legacy Git interlock state".to_owned()),
                records: vec![record(
                    "issue",
                    "git-interlock",
                    false,
                    Some("legacy-git-interlock"),
                    &detail,
                    "run `sd doctor fix` to migrate legacy Git interlock state",
                    Some(&context.workspace.git_interlock_hooks_dir()),
                )],
            };
        }
        match interlock::migrate_legacy_interlock_for_doctor(repo_root) {
            Ok(actions) => legacy_actions = actions,
            Err(error) => return error_check("git-interlock", error),
        }
    }
    let relocated = if fix {
        match interlock::relocate_git_interlock(repo_root) {
            Ok(relocated) => relocated,
            Err(error) => return error_check("git-interlock", error),
        }
    } else {
        false
    };
    let diagnosis = match crate::hook_recovery::diagnose(repo_root) {
        Ok(diagnosis) => diagnosis,
        Err(error) => return error_check("git-interlock", error),
    };
    if let Some(issue) = diagnosis.issue.as_ref() {
        if fix {
            if let (Some(baseline), Some(backup)) = (baseline, backup) {
                return recover_git_interlock_with_fresh_baseline(
                    repo_root,
                    &context.workspace,
                    baseline,
                    backup,
                );
            }
        }
        let mut issue_record = record(
            "issue",
            "git-interlock",
            false,
            Some("git-interlock"),
            issue,
            "restore the original provenance, or run `sd doctor fix -p <baseline> -o <external-backup>` to capture an explicit new baseline",
            Some(&context.workspace.git_interlock_hooks_dir()),
        );
        let worktrees = match serde_json::to_value(&diagnosis.worktrees) {
            Ok(worktrees) => worktrees,
            Err(error) => return error_check("git-interlock", error),
        };
        let Some(object) = issue_record.as_object_mut() else {
            return error_check("git-interlock", "doctor issue record is not an object");
        };
        object.insert("worktrees".to_owned(), worktrees);
        return Check {
            name: "git-interlock",
            ok: false,
            detail: issue.to_owned(),
            hint: Some(
                "restore the original provenance, or provide an explicit baseline and external backup"
                    .to_owned(),
            ),
            records: vec![issue_record],
        };
    }
    let inspection = match interlock::inspect_git_interlock(repo_root) {
        Ok(inspection) => inspection,
        Err(error) => return error_check("git-interlock", error),
    };
    if inspection.is_managed && inspection.developer_disabled {
        let detail = inspection.developer_disabled_reason.map_or_else(
            || "managed git interlock is explicitly developer-disabled".to_owned(),
            |reason| format!("managed git interlock is explicitly developer-disabled: {reason}"),
        );
        if !legacy_actions.is_empty() {
            let summary = legacy_actions.join("; ");
            return Check {
                name: "git-interlock",
                ok: true,
                detail: format!("{summary}; {detail}"),
                hint: None,
                records: vec![fixed_record(
                    "git-interlock",
                    Some("legacy-git-interlock"),
                    &summary,
                    "migrated",
                    Some(&context.workspace.git_interlock_hooks_dir()),
                    "migrated",
                )],
            };
        }
        return Check::ok("git-interlock", detail);
    }
    if inspection.healthy {
        if relocated || !legacy_actions.is_empty() {
            let mut summary_parts = legacy_actions;
            if relocated {
                summary_parts.push("relocated managed git interlock hooks".to_owned());
            }
            let summary = summary_parts.join("; ");
            return Check {
                name: "git-interlock",
                ok: true,
                detail: summary.clone(),
                hint: None,
                records: vec![fixed_record(
                    "git-interlock",
                    Some("git-interlock"),
                    &summary,
                    "repaired",
                    Some(&context.workspace.git_interlock_hooks_dir()),
                    "repaired",
                )],
            };
        }
        return Check::ok("git-interlock", "git interlock hooks are healthy");
    }
    if fix {
        if let (Some(baseline), Some(backup)) = (baseline, backup) {
            return recover_git_interlock_with_fresh_baseline(
                repo_root,
                &context.workspace,
                baseline,
                backup,
            );
        }
    }
    if fix && !inspection.developer_disabled {
        return match interlock::install_git_interlock(repo_root) {
            Ok(repaired) if repaired.healthy => Check {
                name: "git-interlock",
                ok: true,
                detail: "git interlock hooks restored".to_owned(),
                hint: None,
                records: vec![fixed_record(
                    "git-interlock",
                    Some("git-interlock"),
                    "restored managed git interlock hooks",
                    "repaired",
                    Some(&context.workspace.git_interlock_hooks_dir()),
                    "repaired",
                )],
            },
            Ok(repaired) => error_check(
                "git-interlock",
                format!(
                    "git interlock repair could not be applied: {:?}",
                    repaired.status
                ),
            ),
            Err(error) => error_check("git-interlock", error),
        };
    }
    Check::issue(
        "git-interlock",
        "managed git interlock hooks are missing or stale",
        "run `sd doctor fix` to recreate the managed git interlock hooks",
        CheckRecord::new(
            "issue",
            "git-interlock",
            false,
            Some("git-interlock"),
            "managed git interlock hooks are missing or stale",
            if inspection.developer_disabled {
                "re-enable the developer-disabled hooks manually"
            } else {
                "run `sd doctor fix`"
            },
            Some(&inspection.hooks_dir),
        ),
    )
}

fn recover_git_interlock_with_fresh_baseline(
    repo_root: &Path,
    workspace: &WorkspacePaths,
    baseline: &Path,
    backup: &Path,
) -> Check {
    let receipt = match crate::hook_recovery::recover(repo_root, baseline, backup) {
        Ok(receipt) => receipt,
        Err(error) => return error_check("git-interlock", error),
    };
    let worktrees = match serde_json::to_value(&receipt.worktrees) {
        Ok(worktrees) => worktrees,
        Err(error) => return error_check("git-interlock", error),
    };
    let mut repaired = fixed_record(
        "git-interlock",
        Some("git-interlock"),
        "recovered managed git interlock hooks with a verified fresh baseline",
        "repaired",
        Some(&workspace.git_interlock_hooks_dir()),
        "repaired",
    );
    let Some(object) = repaired.as_object_mut() else {
        return error_check("git-interlock", "doctor fix record is not an object");
    };
    object.insert(
        "baseline".to_owned(),
        Value::String(receipt.baseline.to_string_lossy().into_owned()),
    );
    object.insert(
        "backup".to_owned(),
        Value::String(receipt.backup.to_string_lossy().into_owned()),
    );
    object.insert("protected".to_owned(), Value::Bool(true));
    object.insert("verified".to_owned(), Value::Bool(true));
    object.insert("worktrees".to_owned(), worktrees);
    Check {
        name: "git-interlock",
        ok: true,
        detail: "git interlock hooks recovered from the explicit fresh baseline".to_owned(),
        hint: None,
        records: vec![repaired],
    }
}

fn semantic_recovery_check(repo_root: &Path, _fix: bool) -> Check {
    if GitRepository::discover(repo_root).is_err() {
        return Check::ok("semantic-recovery", "not in a repo; skipped");
    }
    let scan = match crate::recovery::run(&["scan".to_owned()], repo_root) {
        Ok(scan) => scan,
        Err(
            crate::recovery::RecoveryError::Invalid(message)
            | crate::recovery::RecoveryError::Failed(message),
        ) => {
            return error_check("semantic-recovery", message);
        }
    };
    let stale = scan
        .get("staleCheckouts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if stale.is_empty() {
        return Check::ok(
            "semantic-recovery",
            "no broken sidequests or stale checkout markers",
        );
    }
    let records = stale
        .iter()
        .map(|marker| {
            let worktree = marker
                .get("worktree")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let from = marker.get("from").and_then(Value::as_str).unwrap_or("");
            let to = marker.get("to").and_then(Value::as_str).unwrap_or("");
            let detail =
                format!("stale checkout marker from {from} to {to} in worktree {worktree}");
            record(
                "issue",
                "semantic-recovery",
                false,
                Some("stale-checkout-marker"),
                &detail,
                "sd recovery fix",
                None,
            )
        })
        .collect();
    Check {
        name: "semantic-recovery",
        ok: false,
        detail: format!("{} stale checkout marker(s)", stale.len()),
        hint: Some("sd recovery fix".to_owned()),
        records,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;
    use git2::{Repository, Signature};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[test]
    fn repository_owner_rejection_reports_scoped_trust_recovery_action() {
        // Recorded native error: POR root-cause-soda-repository-owner-discovery.
        let error =
            crate::git_engine::GitRepositoryError::Discover(crate::git_engine::GitErrorDetails {
                code: "Owner".to_owned(),
                message:
                    "repository path 'C:/Users/marcusm/repos/eidos' is not owned by current user"
                        .to_owned(),
            });
        let check = repository_error_check("sidequest-integrity", error);
        let action = check.records[0]["action"]
            .as_str()
            .required("doctor recovery action");
        let recovery = "If you trust this repository, add 'C:/Users/marcusm/repos/eidos' to safe.directory in your global Git configuration";

        assert!(
            action.contains(recovery),
            "doctor action must explain explicit, repository-scoped trust recovery: {action}"
        );
    }

    static NEXT_TEST_REPO: AtomicU64 = AtomicU64::new(0);

    fn test_repo(label: &str) -> PathBuf {
        let id = NEXT_TEST_REPO.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("soda-doctor-{label}-{}-{id}", std::process::id()));
        if root.exists() {
            fs::remove_dir_all(&root).required("remove prior doctor test repository");
        }
        fs::create_dir_all(&root).required("create doctor test repository");
        let repository = Repository::init(&root).required("initialize doctor test repository");
        fs::write(root.join("file.txt"), b"base\n").required("write doctor test file");
        let mut index = repository.index().required("read doctor test index");
        index
            .add_path(Path::new("file.txt"))
            .required("stage doctor test file");
        let tree_id = index.write_tree().required("write doctor test tree");
        index.write().required("persist doctor test index");
        let tree = repository
            .find_tree(tree_id)
            .required("find doctor test tree");
        let signature = Signature::now("Soda Doctor Test", "doctor@example.invalid")
            .required("doctor signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "doctor test root",
                &tree,
                &[],
            )
            .required("create doctor test commit");
        root
    }

    fn initialize_test_workspace(root: &Path) {
        workspace_init::initialize(root, timestamp()).required("initialize doctor workspace");
        interlock::install_git_interlock(root).required("install doctor test interlock");
        let exclude = root.join(".git").join("info").join("exclude");
        let mut contents = fs::read_to_string(&exclude).required("read doctor test exclude");
        if !contents.lines().any(|line| line.trim() == "/.sd/") {
            if !contents.is_empty() && !contents.ends_with('\n') {
                contents.push('\n');
            }
            contents.push_str("/.sd/\n");
            fs::write(exclude, contents).required("write doctor test exclude");
        }
    }

    fn initialized_worktree_ledger_test(label: &str) -> (PathBuf, PathBuf) {
        let root = test_repo(label);
        initialize_test_workspace(&root);
        let workspace = WorkspacePaths::from_repo_root(&root);
        (root, workspace.worktrees_root().to_path_buf())
    }

    fn ledger_record_for_path<'a>(check: &'a Check, path: &Path) -> &'a Value {
        let path = path.to_string_lossy();
        check
            .records
            .iter()
            .find(|record| record["path"].as_str() == Some(path.as_ref()))
            .required("doctor record for orphan worktree ledger")
    }

    fn pending_work_ledger_bytes() -> &'static [u8] {
        br#"{"version":3,"changelists":{"default":{"description":"wip","createdAt":"2026-10-06T00:00:00.000Z","updatedAt":"2026-10-06T00:00:00.000Z","files":[{"workspacePath":"tracked.txt","depotPath":"//depot/tracked.txt","action":"edit","type":"text","haveRev":"0","openedAt":"2026-10-06T00:00:00.000Z"}]}}}"#
    }

    fn directory_entry_names(path: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(path)
            .required("read ledger directory")
            .map(|entry| {
                entry
                    .required("read ledger directory entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn audit_current_pending_schema_is_healthy() {
        let root = test_repo("current-schema");
        initialize_test_workspace(&root);
        let path = WorkspacePaths::from_repo_root(&root).pending_path("main");
        sidecar::write_pending(&path, &crate::workspace::default_pending_state(timestamp()))
            .required("write native pending state");
        let check = persistent_state_schema_check(&root, false);
        assert!(check.ok, "{:?}", check.records);
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_fix_migrates_supported_pending_schema() {
        let root = test_repo("legacy-schema");
        initialize_test_workspace(&root);
        let path = WorkspacePaths::from_repo_root(&root).pending_path("main");
        let mut pending =
            serde_json::to_value(crate::workspace::default_pending_state(timestamp()))
                .required("pending JSON");
        pending["version"] = Value::from(2);
        write_json(&path, &pending).required("write legacy pending");
        persistent_state_schema_check(&root, true);
        assert_eq!(
            read_json(&path)
                .required("read pending")
                .required("pending")["version"],
            sidecar::PENDING_VERSION
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_profile_resolution_uses_the_native_profile() {
        let root = test_repo("native-profile");
        initialize_test_workspace(&root);
        assert_eq!(
            profile_store_path(&root).required("resolve native profile"),
            crate::config::platform_home_dir()
                .required("native home")
                .join(".sd")
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_profile_structure_reports_an_invalid_root() {
        let root = test_repo("profile-layout");
        initialize_test_workspace(&root);
        let profile = root.join("profile-file");
        fs::write(&profile, b"preserve profile data").required("profile file");
        write_json(
            &root.join(".sd").join("config.json"),
            &serde_json::json!({"version":1,"profileDir":profile}),
        )
        .required("configure profile");
        let check = profile_sd_structure_check(&root, true);
        assert!(
            check
                .records
                .iter()
                .any(|record| record["name"] == "profile-sd-structure" && record["ok"] == false),
            "{:?}",
            check.records
        );
        assert_eq!(
            fs::read(profile).required("profile data"),
            b"preserve profile data"
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_fix_removes_unknown_workspace_entries() {
        let root = test_repo("unknown-data");
        initialize_test_workspace(&root);
        let paths = [
            root.join(".sd").join("unknown.backup"),
            root.join(".sd").join("unknown-directory"),
        ];
        fs::write(&paths[0], b"unexpected file").required("unknown file");
        fs::create_dir_all(paths[1].join("nested")).required("unknown directory");
        fs::write(paths[1].join("nested").join("data"), b"unexpected data")
            .required("unknown nested file");
        let check = repo_sd_structure_check(&root, true);
        assert_eq!(
            (
                paths.iter().all(|path| check.records.iter().any(|record| {
                    record["recordType"] == "fix"
                        && record["ok"] == true
                        && record["path"] == serde_json::json!(path)
                })),
                repo_sd_structure_check(&root, false).ok,
            ),
            (true, true),
            "{:?}",
            check.records
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_layout_accepts_supported_recovery_and_viewer_directories() {
        let root = test_repo("supported-workspace-directories");
        initialize_test_workspace(&root);
        for name in ["recovery", "vdiff"] {
            let directory = root.join(".sd").join(name);
            fs::create_dir_all(&directory).required("supported directory");
            fs::write(directory.join("state.txt"), name).required("retained native state");
        }
        let check = repo_sd_structure_check(&root, true);
        assert_eq!(
            (
                check.ok,
                fs::read(root.join(".sd").join("recovery").join("state.txt"))
                    .required("retained recovery state"),
                fs::read(root.join(".sd").join("vdiff").join("state.txt"))
                    .required("retained viewer state"),
            ),
            (true, b"recovery".to_vec(), b"vdiff".to_vec()),
            "{:?}",
            check.records
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_fix_preserves_unverified_temp_files() {
        let root = test_repo("temp-owner");
        initialize_test_workspace(&root);
        let path = root.join(".sd").join("config.json.tmp.1.1");
        fs::write(&path, b"an active writer may own this").required("temp data");
        registered_temp_residue_check(&root, true);
        assert_eq!(
            fs::read(path).required("retained writer data"),
            b"an active writer may own this"
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_ignore_rules_use_git_globs_and_negations() {
        let root = test_repo("ignore-rules");
        fs::create_dir(root.join("build")).required("build");
        fs::write(root.join(".gitignore"), "*.log\nbuild/*\n!build/keep.txt\n")
            .required("ignore rules");
        fs::write(root.join("debug.log"), b"log").required("ignored log");
        fs::write(root.join("build").join("keep.txt"), b"keep").required("unignored file");
        assert_eq!(
            (
                is_ignored_path(&root, "debug.log").required("ignored glob"),
                is_ignored_path(&root, "build/keep.txt").required("negated glob")
            ),
            (true, false)
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_duplicate_repair_preserves_shared_changelist_ownership() {
        let root = test_repo("shared-ownership");
        initialize_test_workspace(&root);
        let path = WorkspacePaths::from_repo_root(&root).pending_path("main");
        let mut pending: PendingState =
            serde_json::from_slice(pending_work_ledger_bytes()).required("pending fixture");
        let second = pending.changelists["default"].clone();
        pending.changelists["default"]
            .files
            .push(second.files[0].clone());
        pending.changelists.insert("second".to_owned(), second);
        sidecar::write_pending(&path, &pending).required("write shared owners");
        stale_opened_check(&root, true);
        let (stored, _) =
            sidecar::read_pending(&path, crate::workspace::default_pending_state(timestamp()))
                .required("read repaired owners");
        assert_eq!(
            (
                stored.changelists["default"].files.len(),
                stored.changelists["second"].files.len()
            ),
            (1, 1)
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_stream_fix_restores_the_safe_default_entry() {
        let root = test_repo("stream-default");
        initialize_test_workspace(&root);
        let path = WorkspacePaths::from_repo_root(&root).streams_path();
        let mut state = serde_json::json!({
            "schemaVersion":4,
            "streams":{"default":{"name":"default","createdAt":"fixture"}},
            "current":{"main":"default"}
        });
        state["streams"]
            .as_object_mut()
            .required("streams map")
            .remove("default");
        write_json(&path, &state).required("remove default entry");
        stream_diagnostics(&root, true);
        assert_eq!(
            read_json(&path)
                .required("read repaired streams")
                .required("streams")["streams"]["default"]["name"],
            "default"
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_stream_fix_reports_unrepaired_current_state() {
        let root = test_repo("stream-current");
        initialize_test_workspace(&root);
        let path = WorkspacePaths::from_repo_root(&root).streams_path();
        let mut state = serde_json::json!({
            "schemaVersion":4,
            "streams":{"default":{"name":"default","createdAt":"fixture"}},
            "current":{"main":"default"}
        });
        state["current"] = Value::String("preserve unknown state".to_owned());
        write_json(&path, &state).required("invalid current map");
        let checks = stream_diagnostics(&root, true);
        assert!(
            checks
                .iter()
                .flat_map(|check| &check.records)
                .any(|record| record["name"] == "streams-current-pointer" && record["ok"] == false),
            "{checks:?}"
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    fn orphan_fixture(label: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = test_repo(label);
        initialize_test_workspace(&root);
        let profile = root.join(".sd").join("profile");
        let orphan = profile.join("sidequests").join("orphan");
        fs::create_dir_all(&orphan).required("empty orphan directory");
        write_json(
            &root.join(".sd").join("config.json"),
            &serde_json::json!({"version":1,"profileDir":profile}),
        )
        .required("configure isolated profile");
        let repository = GitRepository::discover(&root).required("repository");
        let head = repository.info().head.as_deref().required("HEAD");
        write_json(
            &profile.join("sidequests.json"),
            &serde_json::json!({
                "version":2,
                "sidequests":{"orphan":{
                    "name":"orphan","path":orphan,"wtName":"orphan","originWtName":"main",
                    "repoRoot":root,"repoIdentity":fs::read_to_string(root.join(".sd").join("repo-id"))
                        .required("identity").trim(),
                    "stream":"orphan","originStream":"default","originRef":"refs/heads/main",
                    "baseSha":head,"state":"orphaned","createdAt":"fixture","mergedCommit":head
                }}
            }),
        )
        .required("orphan registry");
        (root, profile, orphan)
    }

    #[test]
    fn audit_fix_reclaims_a_merged_orphan_with_a_receipt() {
        let (root, profile, orphan) = orphan_fixture("orphan-root");
        let check = sidequest_root_check(&root, true);
        assert!(
            check
                .records
                .iter()
                .any(|record| record["recordType"] == "fix"
                    && record["ok"] == true
                    && record["path"].as_str() == orphan.to_str()),
            "{:?}",
            check.records
        );
        assert_eq!(
            read_json(&profile.join("sidequests.json"))
                .required("registry")
                .required("registry")["sidequests"],
            serde_json::json!({})
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_fix_reclaims_a_merged_orphan_with_an_empty_native_conflict_store() {
        let (root, profile, orphan) = orphan_fixture("orphan-empty-conflicts");
        let ledger = root.join(".sd").join("worktrees").join("orphan");
        fs::create_dir_all(&ledger).required("orphan ledger");
        fs::write(
            ledger.join("conflicts.json"),
            br#"{"version":3,"conflicts":[]}"#,
        )
        .required("empty native conflict store");
        let check = sidequest_root_check(&root, true);
        assert_eq!(
            (
                check
                    .records
                    .iter()
                    .any(|record| record["recordType"] == "fix"
                        && record["ok"] == true
                        && record["path"].as_str() == orphan.to_str()),
                read_json(&profile.join("sidequests.json"))
                    .required("registry")
                    .required("registry")["sidequests"]
                    .clone(),
            ),
            (true, serde_json::json!({})),
            "{:?}",
            check.records
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_orphan_repair_reports_and_preserves_conflict_data() {
        for (label, contents) in [
            (
                "pending",
                r#"{"version":3,"conflicts":[{"path":"file.txt","cls":["default"],"base":"1111111111111111111111111111111111111111","ours":"2222222222222222222222222222222222222222","theirs":"3333333333333333333333333333333333333333","createdAt":"2026-11-10T00:00:00Z"}]}"#,
            ),
            (
                "extra",
                r#"{"version":3,"conflicts":[],"recovery":{"reason":"preserve"}}"#,
            ),
            ("future", r#"{"version":4,"conflicts":[]}"#),
            ("corrupt", r#"{"version":3,"conflicts":["#),
        ] {
            let (root, profile, orphan) = orphan_fixture(label);
            let ledger = root.join(".sd").join("worktrees").join("orphan");
            fs::create_dir_all(&ledger).required("orphan ledger");
            let path = ledger.join("conflicts.json");
            fs::write(&path, contents).required("conflict data");
            if label == "pending" {
                crate::conflicts::read_conflict_store(&path)
                    .required("valid native conflict fixture");
            }
            let check = sidequest_root_check(&root, true);
            assert_eq!(
                (
                    check.records.iter().any(|record| record["ok"] == false
                        && record["fixStatus"] == "retained"
                        && record["path"].as_str() == orphan.to_str()),
                    read_json(&profile.join("sidequests.json"))
                        .required("registry")
                        .required("registry")["sidequests"]["orphan"]["state"]
                        .clone(),
                    fs::read_to_string(path).required("retained conflict data"),
                ),
                (true, serde_json::json!("orphaned"), contents.to_owned()),
                "{label}: {:?}",
                check.records
            );
            fs::remove_dir_all(root).required("cleanup");
        }
    }

    #[test]
    fn audit_identity_repair_preserves_foreign_repository_entries() {
        let (root, profile, _) = orphan_fixture("foreign-identity");
        let path = profile.join("sidequests.json");
        let mut registry = read_json(&path).required("registry").required("registry");
        let local = &mut registry["sidequests"]["orphan"];
        local["state"] = Value::String("active".to_owned());
        local
            .as_object_mut()
            .required("entry")
            .remove("repoIdentity");
        let mut foreign = local.clone();
        foreign["name"] = Value::String("foreign".to_owned());
        foreign["repoRoot"] = Value::String(root.join("other-repo").to_string_lossy().into_owned());
        registry["sidequests"]["foreign"] = foreign.clone();
        write_json(&path, &registry).required("registries");
        sidequest_identity_check(&root, true);
        let stored = read_json(&path)
            .required("stored registry")
            .required("registry");
        assert_eq!(
            (
                stored["sidequests"]["orphan"]["repoIdentity"].clone(),
                stored["sidequests"]["foreign"].clone()
            ),
            (
                Value::String(
                    fs::read_to_string(root.join(".sd").join("repo-id"))
                        .required("identity")
                        .trim()
                        .to_owned()
                ),
                foreign
            )
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_integrity_checks_the_native_worktree_path() {
        let (root, profile, orphan) = orphan_fixture("native-integrity");
        let path = profile.join("sidequests.json");
        let mut registry = read_json(&path).required("registry").required("registry");
        registry["sidequests"]["orphan"]["state"] = Value::String("active".to_owned());
        write_json(&path, &registry).required("active entry");
        let check = sidequest_integrity_check(&root, false);
        assert!(
            check
                .records
                .iter()
                .any(|record| record["ok"] == false && record["path"].as_str() == orphan.to_str()),
            "{:?}",
            check.records
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_orphan_repair_reports_and_preserves_user_data() {
        let (root, _, orphan) = orphan_fixture("orphan-user-data");
        let path = orphan.join("valuable.txt");
        fs::write(&path, b"unsubmitted user data").required("user file");
        let check = sidequest_root_check(&root, true);
        assert_eq!(
            (
                check
                    .records
                    .iter()
                    .any(|record| record["ok"] == false
                        && record["path"].as_str() == orphan.to_str()),
                fs::read(&path).required("retained user data")
            ),
            (true, b"unsubmitted user data".to_vec())
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_fix_reclaims_authenticated_hook_residue() {
        let (root, profile, orphan) = orphan_fixture("orphan-hooks");
        fs::remove_dir(&orphan).required("prepare linked worktree");
        let repository = GitRepository::discover(&root).required("repository");
        let head =
            Oid::from_str(repository.info().head.as_deref().required("HEAD")).required("HEAD oid");
        repository
            .worktree_add_detached(&orphan, head)
            .required("fixture linked worktree");
        interlock::install_git_interlock(&orphan).required("fixture hooks");
        interlock::install_git_interlock(&root).required("select main hooks");
        fs::remove_file(orphan.join("file.txt")).required("hollow merged checkout");
        let check = sidequest_root_check(&root, true);
        assert_eq!(
            (check.ok, directory_entry_names(&profile.join("sidequests"))),
            (true, Vec::<String>::new()),
            "{:?}",
            check.records
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_orphan_repair_preserves_a_selected_hook_dispatcher() {
        let (root, _, orphan) = orphan_fixture("orphan-selected-hooks");
        let repository = git2::Repository::open(&root).required("repository");
        repository
            .config()
            .required("config")
            .set_str(
                "core.hooksPath",
                &orphan.join(".sd").join("git-hooks").to_string_lossy(),
            )
            .required("selected hooks");
        let check = sidequest_root_check(&root, true);
        assert!(
            check.records.iter().any(|record| record["ok"] == false
                && record["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("selected Git hook"))),
            "{:?}",
            check.records
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_orphan_repair_preserves_unmerged_stream_work() {
        let (root, _, _) = orphan_fixture("orphan-unmerged-stream");
        let repository = git2::Repository::open(&root).required("repository");
        let parent = repository
            .head()
            .required("HEAD")
            .peel_to_commit()
            .required("commit");
        let tree = parent.tree().required("tree");
        let signature =
            Signature::now("Doctor Test", "doctor@example.invalid").required("signature");
        let tip = repository
            .commit(
                None,
                &signature,
                &signature,
                "new unmerged work",
                &tree,
                &[&parent],
            )
            .required("unmerged commit");
        repository
            .reference("refs/sd/streams/orphan", tip, false, "fixture")
            .required("stream ref");
        let check = sidequest_root_check(&root, true);
        assert!(
            check.records.iter().any(|record| record["ok"] == false
                && record["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("unmerged"))),
            "{:?}",
            check.records
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_ledger_repair_reports_and_preserves_unknown_data() {
        let (root, worktrees) = initialized_worktree_ledger_test("unknown-ledger-data");
        let ledger = worktrees.join("orphan-unknown");
        fs::create_dir_all(&ledger).required("ledger");
        let path = ledger.join("valuable.backup");
        fs::write(&path, b"recoverable data").required("user backup");
        let check = worktree_ledger_check(&root, true);
        assert_eq!(
            (
                check
                    .records
                    .iter()
                    .any(|record| record["ok"] == false
                        && record["path"].as_str() == ledger.to_str()),
                fs::read(&path).required("retained backup")
            ),
            (true, b"recoverable data".to_vec())
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn audit_undo_reclamation_returns_a_fix_receipt() {
        let root = test_repo("undo-receipt");
        initialize_test_workspace(&root);
        let undo = WorkspacePaths::from_repo_root(&root).journal_undo_dir();
        fs::create_dir_all(&undo).required("undo directory");
        fs::write(undo.join("history.json.tmp.1.1"), b"stale atomic history")
            .required("stale registered undo temp");
        let check = undo_hygiene_check(&root, true);
        assert_eq!(
            check
                .records
                .iter()
                .find(|record| record["name"] == "undo-hygiene")
                .map(|record| (
                    record["recordType"].clone(),
                    record["ok"].clone(),
                    record["removedObjects"].clone(),
                    record["reclaimedBytes"].clone()
                )),
            Some((
                Value::String("fix".to_owned()),
                Value::Bool(true),
                Value::from(1),
                Value::from(b"stale atomic history".len())
            ))
        );
        fs::remove_dir_all(root).required("cleanup");
    }

    #[test]
    fn doctor_node_check_is_not_applicable_to_the_standalone_binary() {
        let check = node_check();
        assert_eq!(check.name, "node");
        assert!(check.ok);
        assert_eq!(check.detail, "not applicable; standalone Rust binary");
    }

    #[test]
    fn doctor_clean_initialized_repo_returns_ok() {
        let root = test_repo("clean");
        initialize_test_workspace(&root);
        let result = run(&[], &root).required("run doctor");
        assert!(!result.failed);
        assert_eq!(result.data, Value::Array(Vec::new()));
        fs::remove_dir_all(root).required("remove doctor test repository");
    }

    #[test]
    fn doctor_unknown_args_are_invalid() {
        let error = run(&["repair".to_owned()], Path::new(".")).expect_err("unknown doctor arg");
        assert!(matches!(error, DoctorError::Invalid(message) if message.contains("usage")));
    }

    #[test]
    fn doctor_fresh_baseline_options_require_both_paths() {
        for args in [
            vec!["fix".to_owned(), "-p".to_owned(), "baseline".to_owned()],
            vec!["fix".to_owned(), "-o".to_owned(), "backup".to_owned()],
        ] {
            let error = run(&args, Path::new(".")).expect_err("incomplete recovery options");
            assert!(matches!(error, DoctorError::Invalid(message) if message.contains("usage")));
        }
    }

    #[test]
    fn doctor_failing_check_returns_ok_result_with_failed_record() {
        let root = test_repo("failure");
        fs::create_dir_all(root.join(".sd")).required("create doctor failure workspace");
        fs::write(root.join(".sd").join("meta.json"), b"{not-json\n")
            .required("write malformed doctor metadata");
        let result = run(&[], &root).required("doctor reports check failures as data");
        assert!(result.failed);
        assert!(result
            .data
            .as_array()
            .expect("doctor data array")
            .iter()
            .any(|record| record["ok"] == Value::Bool(false)));
        fs::remove_dir_all(root).required("remove doctor failure repository");
    }

    #[test]
    fn audit_reports_orphan_ledgers_without_rewriting_them() {
        let (root, worktrees) = initialized_worktree_ledger_test("ledger-audit");
        let empty = worktrees.join("orphan-empty");
        let pending = worktrees.join("orphan-pending");
        let no_pending = worktrees.join("orphan-no-pending");
        fs::create_dir_all(&empty).required("create empty orphan ledger");
        fs::write(
            empty.join("pending.json"),
            br#"{"version":3,"changelists":{}}"#,
        )
        .required("write empty orphan pending state");
        fs::create_dir_all(&pending).required("create pending orphan ledger");
        fs::write(pending.join("pending.json"), pending_work_ledger_bytes())
            .required("write pending orphan ledger");
        fs::create_dir_all(&no_pending).required("create orphan ledger without pending state");
        fs::write(no_pending.join("state.json"), b"{}").required("write orphan state");

        let empty_bytes = fs::read(empty.join("pending.json")).required("read empty pending state");
        let pending_bytes =
            fs::read(pending.join("pending.json")).required("read pending orphan state");
        let no_pending_state =
            fs::read(no_pending.join("state.json")).required("read orphan state file");
        let main_pending_path = worktrees.join("main").join("pending.json");
        fs::write(&main_pending_path, pending_work_ledger_bytes())
            .required("seed current worktree pending state");
        let main_pending =
            fs::read(&main_pending_path).required("read current worktree pending state");

        let check = worktree_ledger_check(&root, false);

        assert_eq!(check.name, "worktree-ledger");
        assert!(!check.ok);
        assert_eq!(check.records.len(), 3);
        for path in [&empty, &pending, &no_pending] {
            let record = ledger_record_for_path(&check, path);
            assert_eq!(record["name"], "worktree-ledger");
            assert_eq!(record["issueKind"], "orphaned-worktree-ledger");
            assert_eq!(record["recordType"], "issue");
        }
        assert_eq!(
            fs::read(empty.join("pending.json")).required("read empty pending state after audit"),
            empty_bytes
        );
        assert_eq!(
            fs::read(pending.join("pending.json"))
                .required("read pending orphan state after audit"),
            pending_bytes
        );
        assert_eq!(
            fs::read(no_pending.join("state.json")).required("read orphan state after audit"),
            no_pending_state
        );
        assert_eq!(directory_entry_names(&no_pending), ["state.json"]);
        assert_eq!(
            fs::read(&main_pending_path)
                .required("read current worktree pending state after audit"),
            main_pending
        );
        fs::remove_dir_all(root).required("remove doctor test repository");
    }

    #[test]
    fn fix_reclaims_empty_ledgers_and_preserves_pending_work() {
        let (root, worktrees) = initialized_worktree_ledger_test("ledger-fix");
        let empty = worktrees.join("orphan-empty");
        let pending = worktrees.join("orphan-pending");
        let no_pending = worktrees.join("orphan-no-pending");
        fs::create_dir_all(&empty).required("create empty orphan ledger");
        fs::write(
            empty.join("pending.json"),
            br#"{"version":3,"changelists":{}}"#,
        )
        .required("write empty orphan pending state");
        fs::create_dir_all(&pending).required("create pending orphan ledger");
        fs::write(pending.join("pending.json"), pending_work_ledger_bytes())
            .required("write pending orphan ledger");
        fs::create_dir_all(&no_pending).required("create orphan ledger without pending state");
        fs::write(no_pending.join("state.json"), b"{}").required("write orphan state");

        let pending_bytes =
            fs::read(pending.join("pending.json")).required("read pending orphan state");
        let main_pending_path = worktrees.join("main").join("pending.json");
        fs::write(&main_pending_path, pending_work_ledger_bytes())
            .required("seed current worktree pending state");
        let main_pending =
            fs::read(&main_pending_path).required("read current worktree pending state");

        let check = worktree_ledger_check(&root, true);

        assert_eq!(check.name, "worktree-ledger");
        assert!(!check.ok);
        for path in [&empty, &no_pending] {
            let record = ledger_record_for_path(&check, path);
            assert_eq!(record["recordType"], "fix");
            assert_eq!(record["action"], "removed");
            assert_eq!(record["fixStatus"], "removed");
        }
        let pending_record = ledger_record_for_path(&check, &pending);
        assert_eq!(pending_record["name"], "worktree-ledger");
        assert_eq!(pending_record["issueKind"], "orphaned-worktree-ledger");
        assert_eq!(pending_record["recordType"], "fix");
        assert_eq!(pending_record["fixStatus"], "retained");
        assert_eq!(pending_record["ok"], false);
        assert_eq!(
            fs::read(pending.join("pending.json")).required("read pending orphan state after fix"),
            pending_bytes
        );
        assert_eq!(
            fs::read(&main_pending_path).required("read current worktree pending state after fix"),
            main_pending
        );

        assert_eq!(
            directory_entry_names(&worktrees),
            ["main", "orphan-pending"]
        );
        fs::remove_dir_all(root).required("remove doctor test repository");
    }

    #[test]
    fn fix_keeps_corrupt_pending_evidence() {
        let (root, worktrees) = initialized_worktree_ledger_test("ledger-corrupt");
        let corrupt = worktrees.join("orphan-corrupt");
        let corrupt_pending = corrupt.join("pending.json");
        fs::create_dir_all(&corrupt).required("create corrupt orphan ledger");
        fs::write(&corrupt_pending, b"{broken\n").required("write corrupt pending evidence");
        let corrupt_bytes = fs::read(&corrupt_pending).required("read corrupt pending evidence");

        let check = worktree_ledger_check(&root, true);

        assert_eq!(check.name, "worktree-ledger");
        assert!(!check.ok);
        let record = ledger_record_for_path(&check, &corrupt);
        assert_eq!(record["name"], "worktree-ledger");
        assert_eq!(record["issueKind"], "orphaned-worktree-ledger");
        assert_eq!(record["recordType"], "fix");
        assert_eq!(record["fixStatus"], "retained");
        assert_eq!(record["ok"], false);
        assert_eq!(
            fs::read(&corrupt_pending).required("read corrupt pending evidence after fix"),
            corrupt_bytes
        );
        assert_eq!(
            directory_entry_names(&worktrees),
            ["main", "orphan-corrupt"]
        );
        fs::remove_dir_all(root).required("remove doctor test repository");
    }

    #[test]
    fn fix_preserves_short_corrupt_pending_evidence() {
        let (root, worktrees) = initialized_worktree_ledger_test("ledger-short-corrupt");
        let orphan = worktrees.join("orphan");
        fs::create_dir_all(&orphan).required("create short corrupt ledger");
        let path = orphan.join("pending.json");
        fs::write(&path, b"{").required("write short corrupt pending state");

        let check = worktree_ledger_check(&root, true);

        let record = ledger_record_for_path(&check, &orphan);
        assert_eq!(record["recordType"], "fix");
        assert_eq!(record["fixStatus"], "retained");
        assert_eq!(record["ok"], false);
        assert_eq!(
            fs::read(&path).required("read retained short corrupt state"),
            b"{"
        );
        assert_eq!(directory_entry_names(&worktrees), ["main", "orphan"]);
        fs::remove_dir_all(root).required("remove short corrupt ledger fixture");
    }

    #[test]
    fn fix_preserves_live_linked_worktree_ledger() {
        let (root, worktrees) = initialized_worktree_ledger_test("ledger-live-linked");
        let repository = GitRepository::discover(&root).required("open ledger test repository");
        let head = repository.head_commit().required("read ledger test HEAD");
        repository
            .worktree_add_detached(root.join("linked-worktree"), head)
            .required("create live linked worktree");
        let ledger = worktrees.join("linked-worktree");
        fs::create_dir_all(&ledger).required("create live linked ledger");
        let state = ledger.join("state.json");
        fs::write(&state, b"{}\n").required("write live linked ledger evidence");

        let check = worktree_ledger_check(&root, true);

        assert!(check.ok, "{}", check.detail);
        assert_eq!(
            fs::read(&state).required("read live linked ledger after fix"),
            b"{}\n"
        );
        assert_eq!(
            directory_entry_names(&worktrees),
            ["linked-worktree", "main"]
        );
        fs::remove_dir_all(root).required("remove live linked ledger fixture");
    }

    #[test]
    fn fix_preserves_stream_referenced_worktree_ledger() {
        let (root, worktrees) = initialized_worktree_ledger_test("ledger-live-stream");
        crate::stream::run(&["create".to_owned(), "ledger-fixture".to_owned()], &root)
            .required("initialize native stream catalog");
        let streams_path = WorkspacePaths::from_repo_root(&root).streams_path();
        let mut streams = read_json(&streams_path)
            .required("read streams for ledger fixture")
            .required("initialized stream state");
        streams["current"]["stream-owned"] = Value::String("default".to_owned());
        write_json(&streams_path, &streams).required("write stream ownership");
        let ledger = worktrees.join("stream-owned");
        fs::create_dir_all(&ledger).required("create stream-owned ledger");
        let state = ledger.join("state.json");
        fs::write(&state, b"{}\n").required("write stream-owned evidence");

        let check = worktree_ledger_check(&root, true);

        assert!(check.ok, "{}", check.detail);
        assert_eq!(
            fs::read(&state).required("read stream-owned ledger after fix"),
            b"{}\n"
        );
        assert_eq!(directory_entry_names(&worktrees), ["main", "stream-owned"]);
        fs::remove_dir_all(root).required("remove stream-owned ledger fixture");
    }

    #[test]
    fn prunable_registration_reports_and_reclaims_orphan_ledger() {
        let (root, worktrees) = initialized_worktree_ledger_test("ledger-prunable");
        let repository = GitRepository::discover(&root).required("open prunable ledger repository");
        let head = repository
            .head_commit()
            .required("read prunable ledger HEAD");
        let checkout = root.join("linked-worktree");
        repository
            .worktree_add_detached(&checkout, head)
            .required("create worktree registration");
        let ledger = worktrees.join("linked-worktree");
        fs::create_dir_all(&ledger).required("create registered worktree ledger");
        fs::remove_dir_all(&checkout).required("remove linked checkout only");

        let audit = worktree_ledger_check(&root, false);
        let issue = ledger_record_for_path(&audit, &ledger);
        assert_eq!(issue["recordType"], "issue");
        assert_eq!(issue["ok"], false);
        assert_eq!(
            directory_entry_names(&worktrees),
            ["linked-worktree", "main"]
        );

        let fix = worktree_ledger_check(&root, true);
        let removed = ledger_record_for_path(&fix, &ledger);
        assert_eq!(removed["recordType"], "fix");
        assert_eq!(removed["fixStatus"], "removed");
        assert_eq!(removed["ok"], true);
        assert_eq!(directory_entry_names(&worktrees), ["main"]);
        fs::remove_dir_all(root).required("remove prunable ledger fixture");
    }

    #[test]
    fn fix_preserves_unreadable_pending_evidence() {
        let (root, worktrees) = initialized_worktree_ledger_test("ledger-unreadable");
        let ledger = worktrees.join("unreadable");
        let pending = ledger.join("pending.json");
        fs::create_dir_all(&pending).required("create unreadable pending path");
        fs::write(pending.join("evidence.txt"), b"keep\n").required("write unreadable evidence");

        let check = worktree_ledger_check(&root, true);

        let retained = ledger_record_for_path(&check, &ledger);
        assert_eq!(retained["recordType"], "fix");
        assert_eq!(retained["fixStatus"], "retained");
        assert_eq!(retained["ok"], false);
        assert_eq!(
            fs::read(pending.join("evidence.txt")).required("read preserved unreadable evidence"),
            b"keep\n"
        );
        fs::remove_dir_all(root).required("remove unreadable ledger fixture");
    }

    #[test]
    fn workspace_fs_parity_fix_preserves_non_utf8_exclude_bytes_and_surfaces_io_error() {
        let (root, _) = initialized_worktree_ledger_test("exclude-non-utf8");
        let exclude = root.join(".git").join("info").join("exclude");
        let original = b"# local \xff\xfe exclude\n*.tmp";
        fs::write(&exclude, original).required("write non-utf8 exclude");

        let check = workspace_fs_parity_check(&root, true);
        assert!(check.ok, "{}", check.detail);
        let after = fs::read(&exclude).required("read exclude after fix");
        assert_eq!(
            after, b"# local \xff\xfe exclude\n*.tmp\n/.sd/\n",
            "doctor fix must preserve non-UTF-8 bytes verbatim when appending /.sd/"
        );

        // Non-NotFound I/O error (e.g., exclude path is a directory) must fail loudly.
        fs::remove_file(&exclude).required("remove exclude file");
        fs::create_dir(&exclude).required("replace exclude with directory to trigger I/O error");
        let err_check = workspace_fs_parity_check(&root, true);
        assert!(
            !err_check.ok,
            "non-NotFound I/O error on .git/info/exclude must be surfaced instead of ignored"
        );
        assert!(exclude.is_dir());

        fs::remove_dir_all(root).required("remove exclude-non-utf8 fixture");
    }

    #[test]
    fn doctor_migrates_legacy_conflicts_and_resolution_cache() {
        let (root, _) = initialized_worktree_ledger_test("legacy-conflicts-cache");
        let paths = WorkspacePaths::from_repo_root(&root);
        let conflict_path = paths.conflicts_path("main");
        fs::write(
            &conflict_path,
            serde_json::to_vec(&serde_json::json!({
                "version": 3,
                "conflicts": [{
                    "path": "tracked.txt",
                    "currentRef": "refs/heads/main",
                    "otherRef": "refs/heads/topic",
                    "base": "YmFzZQo=",
                    "ours": "b3Vycwo=",
                    "theirs": "dGhlaXJzCg==",
                    "baseMode": 33188,
                    "oursMode": 33188,
                    "theirsMode": 33188
                }]
            }))
            .required("serialize legacy conflict fixture"),
        )
        .required("write legacy conflict fixture");
        let cache_path = paths.resolution_cache_path();
        fs::write(
            &cache_path,
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "entries": {
                    "barehash": {
                        "resolution": "b3Vycwo=",
                        "mode": "100644",
                        "provenance": "test",
                        "recordedAt": "2026-01-01T00:00:00.000Z"
                    }
                }
            }))
            .required("serialize legacy cache fixture"),
        )
        .required("write legacy cache fixture");

        let report = persistent_state_schema_check(&root, false);
        assert!(!report.ok);
        assert!(report
            .records
            .iter()
            .any(|item| item["issueKind"] == "conflict-store"));
        assert!(report
            .records
            .iter()
            .any(|item| item["issueKind"] == "resolution-cache"));

        let fixed = persistent_state_schema_check(&root, true);
        assert!(fixed.ok, "{}", fixed.detail);

        let (store, existed) = crate::conflicts::read_conflict_store(&conflict_path)
            .required("canonical conflict read after doctor fix");
        assert!(existed);
        assert_eq!(store.conflicts.len(), 1);
        assert_eq!(store.conflicts[0].path, "tracked.txt");

        let cache = crate::resolution_cache::read_workspace_resolution_cache(&paths)
            .required("canonical resolution cache read after doctor fix");
        assert_eq!(
            cache.version,
            crate::resolution_cache::RESOLUTION_CACHE_VERSION
        );
        assert!(cache.entries.contains_key("file:barehash"));
        assert!(!cache.entries.contains_key("barehash"));

        fs::remove_dir_all(root).required("remove legacy-conflicts-cache fixture");
    }

    #[test]
    fn doctor_migrates_legacy_config_shelf_undo_and_interlock() {
        let (root, _) = initialized_worktree_ledger_test("legacy-config-shelf-undo-interlock");
        let paths = WorkspacePaths::from_repo_root(&root);
        let profile_dir = root.join(".sd").join("custom-profile");
        fs::create_dir_all(&profile_dir).required("create custom profile dir");

        // 1. Versionless workspace config routing
        let config_path = paths.root().join("config.json");
        fs::write(
            &config_path,
            serde_json::to_vec(&serde_json::json!({
                "profileDir": profile_dir.to_string_lossy()
            }))
            .required("serialize legacy workspace config"),
        )
        .required("write legacy workspace config");

        // 2. Shelf manifest v0
        fs::create_dir_all(paths.shelves_root()).required("create shelves dir");
        fs::write(
            paths.shelf_manifest_path(),
            serde_json::to_vec(&serde_json::json!({
                "formatVersion": 0,
                "shelves": {}
            }))
            .required("serialize v0 shelf manifest"),
        )
        .required("write v0 shelf manifest");

        // 3. Legacy array-format undo snapshot manifest
        let snapshot_dir = paths.journal_undo_snapshots_root().join("snap-legacy-doc");
        fs::create_dir_all(&snapshot_dir).required("create undo snapshot dir");
        fs::write(
            snapshot_dir.join("manifest.json"),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "kind": "soda-undo-snapshot",
                "createdAt": "2026-01-02T03:04:05Z",
                "repoRoot": root.to_string_lossy(),
                "worktree": "default",
                "head": null,
                "refName": "refs/heads/main",
                "stateHash": "state",
                "workspaceFiles": [],
                "worktreeFiles": [],
                "sidequests": []
            }))
            .required("serialize legacy undo snapshot manifest"),
        )
        .required("write legacy undo snapshot manifest");

        // 4. Legacy .disabled interlock marker
        let hooks_dir = paths.git_interlock_hooks_dir();
        let legacy_disabled = hooks_dir.join(".disabled");
        fs::write(&legacy_disabled, "legacy pause\n").required("write legacy .disabled marker");

        let schema_report = persistent_state_schema_check(&root, false);
        assert!(!schema_report.ok);
        assert!(schema_report
            .records
            .iter()
            .any(|item| item["issueKind"] == "workspace-config"));
        assert!(schema_report
            .records
            .iter()
            .any(|item| item["issueKind"] == "shelf-manifest"));
        assert!(schema_report
            .records
            .iter()
            .any(|item| item["issueKind"] == "undo-snapshot-manifest"));

        let interlock_report = git_interlock_check(&root, false, None, None);
        assert!(!interlock_report.ok);
        assert!(interlock_report
            .hint
            .as_deref()
            .is_some_and(|hint| hint.contains("sd doctor fix")));

        let schema_fixed = persistent_state_schema_check(&root, true);
        assert!(schema_fixed.ok, "{}", schema_fixed.detail);
        let interlock_fixed = git_interlock_check(&root, true, None, None);
        assert!(interlock_fixed.ok, "{}", interlock_fixed.detail);

        let config_json: serde_json::Value = serde_json::from_slice(
            &fs::read(&config_path).required("read migrated workspace config"),
        )
        .required("parse migrated workspace config");
        assert_eq!(config_json["version"], crate::config::CONFIG_VERSION);

        let shelf = crate::shelf_manifest::read_manifest(&paths)
            .required("read migrated v1 shelf manifest");
        assert_eq!(
            shelf.format_version,
            crate::shelf_manifest::CURRENT_FORMAT_VERSION
        );

        let undo_manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(snapshot_dir.join("manifest.json")).required("read migrated undo manifest"),
        )
        .required("parse migrated undo manifest");
        assert_eq!(undo_manifest["workspaceFiles"], 0);
        assert_eq!(undo_manifest["worktreeFiles"], 0);
        assert_eq!(undo_manifest["sidequests"], 0);
        let parsed_undo = crate::undo::read_snapshot_manifest(&snapshot_dir)
            .required("normal read succeeds after doctor migrates undo snapshot manifest");
        assert_eq!(parsed_undo.version, 1);

        assert!(!legacy_disabled.exists());
        assert!(hooks_dir.join(".developer-disabled").is_file());
        let dev = crate::interlock::inspect_developer_git_interlock(&root)
            .required("developer interlock inspect succeeds after doctor fix");
        assert!(dev.disabled);
        assert_eq!(dev.reason.as_deref(), Some("legacy pause"));

        fs::remove_dir_all(root).required("remove legacy-config-shelf-undo-interlock fixture");
    }
}

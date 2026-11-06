use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde_json::{Map, Value};

use crate::config::{parse_index_lock_stale_age, ConfigKey, ConfigResolver};
use crate::git_engine::GitRepository;
use crate::interlock;
use crate::reconcile;
use crate::sidecar::{self, PendingState, PENDING_VERSION};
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
        record: Value,
    ) -> Self {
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
    let (fix, recovery) = parse_doctor_args(args)?;

    let mut checks = Vec::new();
    if let Some((baseline, backup)) = recovery {
        let recovery_check = match crate::hook_recovery::recover(
            repo_root,
            Path::new(&baseline),
            Path::new(&backup),
        ) {
            Ok(receipt) => recovery_success_check(receipt),
            Err(error) => recovery_failure_check(error, &baseline),
        };
        checks.push(recovery_check);
        return Ok(result_from_checks(checks));
    }

    checks.extend(stream_diagnostics(repo_root, fix));

    checks.push(node_check());
    checks.push(profile_sd_structure_check(repo_root, fix));
    checks.push(repo_sd_structure_check(repo_root, fix));
    checks.push(registered_temp_residue_check(repo_root, fix));
    checks.push(review_sessions_check(repo_root, fix));
    checks.push(undo_hygiene_check(repo_root, fix));
    checks.push(persistent_state_schema_check(repo_root, fix));
    checks.push(repo_meta_check(repo_root, fix));
    checks.push(repo_identity_check(repo_root, fix));
    checks.push(workspace_fs_parity_check(repo_root, fix));
    checks.push(sidequest_identity_check(repo_root, fix));
    checks.push(sidequest_metadata_check(repo_root, fix));
    checks.push(sidequest_integrity_check(repo_root, fix));
    checks.push(worktree_ledger_check(repo_root, fix));
    checks.push(sidequest_root_check(repo_root, fix));
    checks.push(perf_reports_check(repo_root, fix));
    checks.push(stale_opened_check(repo_root, fix));
    checks.push(sidecar_opened_check(repo_root, fix));
    checks.push(missing_workspace_opened_check(repo_root, fix));
    checks.push(git_index_lock_check(repo_root, fix));
    checks.push(git_index_check(repo_root, fix));
    checks.push(phantom_dirty_check(repo_root, fix));
    checks.push(case_collision_check(repo_root, fix));
    checks.push(ignored_opened_check(repo_root, fix));
    checks.push(git_interlock_check(repo_root, fix));
    checks.push(semantic_recovery_check(repo_root, fix));
    checks.push(oversized_publish_range_check(repo_root));

    Ok(result_from_checks(checks))
}

fn result_from_checks(checks: Vec<Check>) -> DoctorResult {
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
    DoctorResult {
        data: Value::Array(data),
        failed,
    }
}

fn parse_doctor_args(args: &[String]) -> Result<(bool, Option<(String, String)>), DoctorError> {
    if args.is_empty() {
        return Ok((false, None));
    }
    if args == ["fix"] {
        return Ok((true, None));
    }
    if args.first().map(String::as_str) != Some("fix") {
        return Err(DoctorError::Invalid(
            "usage: sd doctor [fix [-p <user-hook-directory> -o <external-backup>]]".to_owned(),
        ));
    }
    let mut baseline = None;
    let mut backup = None;
    let mut index = 1;
    while index < args.len() {
        let flag = args[index].as_str();
        index += 1;
        let Some(value) = args.get(index).filter(|value| !value.is_empty()) else {
            return Err(DoctorError::Invalid(
                "doctor fix -p and -o each require a path".to_owned(),
            ));
        };
        match flag {
            "-p" if baseline.is_none() => baseline = Some(value.clone()),
            "-o" if backup.is_none() => backup = Some(value.clone()),
            _ => {
                return Err(DoctorError::Invalid(
                    "usage: sd doctor [fix [-p <user-hook-directory> -o <external-backup>]]"
                        .to_owned(),
                ))
            }
        }
        index += 1;
    }
    match (baseline, backup) {
        (None, None) => Ok((true, None)),
        (Some(baseline), Some(backup)) => Ok((true, Some((baseline, backup)))),
        _ => Err(DoctorError::Invalid(
            "doctor fix requires -p <user-hook-directory> and -o <external-backup> together"
                .to_owned(),
        )),
    }
}

fn recovery_success_check(receipt: crate::hook_recovery::RecoveryReceipt) -> Check {
    let mut record = fixed_record(
        "git-interlock",
        Some("git-interlock-provenance"),
        "verified an external hook-state backup and repaired managed hooks using the explicit fresh baseline",
        "repaired",
        Some(&receipt.backup),
        "repaired",
    );
    record["action"] = Value::String("repaired".to_owned());
    record["baseline"] = Value::String(receipt.baseline.to_string_lossy().into_owned());
    record["backup"] = Value::String(receipt.backup.to_string_lossy().into_owned());
    record["worktrees"] = recovery_worktrees(&receipt.worktrees);
    record["protected"] = Value::Bool(true);
    record["verified"] = Value::Bool(true);
    Check {
        name: "git-interlock",
        ok: true,
        detail: "fresh baseline recovery is backed up and verified".to_owned(),
        hint: None,
        records: vec![record],
    }
}

fn recovery_failure_check(error: crate::hook_recovery::RecoveryError, baseline: &str) -> Check {
    let mut record = record(
        "issue",
        "git-interlock",
        false,
        Some("git-interlock-recovery"),
        &error.detail,
        "inspect the reported paths and remaining native hook recovery steps",
        error.backup.as_deref(),
    );
    record["baseline"] = Value::String(baseline.to_owned());
    if let Some(backup) = error.backup {
        record["backup"] = Value::String(backup.to_string_lossy().into_owned());
    }
    record["worktrees"] = recovery_worktrees(&error.worktrees);
    Check {
        name: "git-interlock",
        ok: false,
        detail: error.detail,
        hint: Some(
            "inspect the reported paths and remaining native hook recovery steps".to_owned(),
        ),
        records: vec![record],
    }
}

fn recovery_worktrees(worktrees: &[crate::hook_recovery::AffectedWorktree]) -> Value {
    Value::Array(worktrees.iter().map(|worktree| {
        serde_json::json!({"repoRoot": worktree.repo_root.to_string_lossy(), "worktree": worktree.worktree})
    }).collect())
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

fn error_check(name: &'static str, error: impl ToString) -> Check {
    let detail = error.to_string();
    Check::issue(
        name,
        detail.clone(),
        "inspect the reported state and repair it manually",
        record(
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
            "run `sd doctor fix` to repair the stream store",
            record(
                "issue",
                "streams-schema",
                false,
                Some("invalid-streams-store"),
                "workspace streams.json must contain an object",
                "run `sd doctor fix`",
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
            "run `sd doctor fix` to migrate the stream store",
            record(
                "issue",
                "streams-schema",
                false,
                Some("legacy-streams-schema"),
                "workspace streams.json is not at the current schema version",
                "run `sd doctor fix`",
                Some(&path),
            ),
        ));
    }

    let streams = object.get("streams").and_then(Value::as_object).cloned();
    let current = object
        .get("current")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut current_name = current
        .get(&context.worktree)
        .and_then(Value::as_str)
        .map(str::to_owned);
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
                "run `sd doctor fix` to repair the stream binding",
                record(
                    "issue",
                    "streams-current-pointer",
                    false,
                    Some("missing-current-pointer"),
                    "stream state has no current worktree pointer",
                    "run `sd doctor fix`",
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
                "run `sd doctor fix` to repair the stream binding",
                record(
                    "issue",
                    "streams-stream-entry",
                    false,
                    Some("missing-stream-entry"),
                    &format!("current stream {current_name} has no stream entry"),
                    "run `sd doctor fix`",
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
            record(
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
            record(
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
        record(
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

fn profile_sd_structure_check(_repo_root: &Path, _fix: bool) -> Check {
    Check::ok(
        "profile-sd-structure",
        "profile sd layout not present; skipped",
    )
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
        "journal",
        "perf",
        "dev",
        "review",
        "git-hooks",
        "git-hooks-trusted",
        "git-hooks-meta.json",
        "vdiff",
        "resolution-cache.json",
        "unsubmit-guard",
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
        let removed = if fix {
            if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                fs::remove_file(&path).is_ok()
            } else {
                fs::remove_dir(&path).is_ok()
            }
        } else {
            false
        };
        if fix && removed {
            records.push(fixed_record(
                "repo-sd-structure",
                Some("unexpected-entry"),
                &format!("removed safe stray entry {name}"),
                "removed",
                Some(&path),
                "removed",
            ));
        } else {
            retained += 1;
            records.push(record(
                "issue",
                "repo-sd-structure",
                false,
                Some("unexpected-entry"),
                &format!("unexpected entry {name} in the repo sd workspace"),
                if fix {
                    "manual action required"
                } else {
                    "run sd doctor fix"
                },
                Some(&path),
            ));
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
        hint: Some("remove retained paths manually after checking their ownership".to_owned()),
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
    let mut records = Vec::new();
    let mut unresolved = 0;
    for path in residue {
        let removed = fix && fs::remove_file(&path).is_ok();
        if removed {
            records.push(fixed_record(
                "registered-temp-residue",
                Some("registered-temp-residue"),
                &format!(
                    "removed registered atomic temp residue at {}",
                    path.display()
                ),
                "removed",
                Some(&path),
                "removed",
            ));
        } else {
            unresolved += 1;
            records.push(record(
                "issue",
                "registered-temp-residue",
                false,
                Some("registered-temp-residue"),
                &format!("registered atomic temp residue at {}", path.display()),
                if fix {
                    "manual action required"
                } else {
                    "run sd doctor fix"
                },
                Some(&path),
            ));
        }
    }
    Check {
        name: "registered-temp-residue",
        ok: unresolved == 0,
        detail: if fix {
            format!(
                "removed {} registered atomic temp residue file(s)",
                records.len() - unresolved
            )
        } else {
            format!("{unresolved} registered atomic temp residue file(s) to reclaim")
        },
        hint: Some("run `sd doctor fix` to remove safe registered temp residue".to_owned()),
        records,
    }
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
        if file_type.is_file() && name.contains(".tmp.") {
            output.push(path);
        } else if file_type.is_dir() && name != "journal" {
            collect_temp_files(&path, output);
        }
    }
}

fn review_sessions_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => {
            return Check::ok(
                "review-sessions",
                "no soda workspace in scope for review sessions",
            )
        }
        Err(_) => {
            return Check::ok(
                "review-sessions",
                "no soda workspace in scope for review sessions",
            )
        }
    };
    let root = context.workspace.review_sessions_root();
    if !root.exists() {
        return Check::ok(
            "review-sessions",
            "no soda workspace in scope for review sessions",
        );
    }
    let mut records = Vec::new();
    let mut unresolved = 0;
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries.flatten().collect::<Vec<_>>(),
        Err(error) => return error_check("review-sessions", error),
    };
    for entry in entries {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let path = entry.path();
        let session_file = path.join("session.json");
        match read_json(&session_file) {
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => {
                let removed = fix && fs::remove_dir_all(&path).is_ok();
                if removed {
                    records.push(fixed_record(
                        "review-sessions",
                        Some("malformed-session"),
                        &format!("removed malformed review session at {}", path.display()),
                        "removed",
                        Some(&path),
                        "removed",
                    ));
                } else {
                    unresolved += 1;
                    records.push(record(
                        "issue",
                        "review-sessions",
                        false,
                        Some("malformed-session"),
                        &format!("review session at {} is unreadable", path.display()),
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
    }
    if records.is_empty() {
        return Check::ok("review-sessions", "review sessions healthy");
    }
    Check {
        name: "review-sessions",
        ok: unresolved == 0,
        detail: format!("review sessions: {} finding(s)", records.len()),
        hint: Some("run `sd doctor fix` to remove malformed review sessions".to_owned()),
        records,
    }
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
        match undo::reclaim_undo_hygiene(&undo_root, &undo_root, now, UNDO_HYGIENE_GRACE_MS) {
            Ok(result) if result.errors.is_empty() => Check::ok(
                "undo-hygiene",
                format!(
                    "undo hygiene: removed {} object(s), reclaimed {} byte(s)",
                    result.removed_objects, result.reclaimed_bytes
                ),
            ),
            Ok(result) => Check::issue(
                "undo-hygiene",
                "undo hygiene could not reclaim all residue",
                "retry `sd doctor fix` after resolving the reported filesystem errors",
                record(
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
        match undo::scan_undo_hygiene(&undo_root, now, UNDO_HYGIENE_GRACE_MS) {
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
                record(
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

fn persistent_state_schema_check(repo_root: &Path, _fix: bool) -> Check {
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
            inspect_version_file(
                &path.join("pending.json"),
                PENDING_VERSION.into(),
                "pending-state",
                &mut problems,
            );
            inspect_version_file(
                &path.join("state.json"),
                1,
                "workspace-state",
                &mut problems,
            );
        }
    }
    if problems.is_empty() {
        return Check::ok(
            "persistent-state-schema",
            "registered persistent state schemas are current",
        );
    }
    let records = problems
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
        .collect::<Vec<_>>();
    Check {
        name: "persistent-state-schema",
        ok: false,
        detail: format!(
            "{} registered persistent store(s) need schema attention",
            records.len()
        ),
        hint: Some("inspect the reported persistent state before repair".to_owned()),
        records,
    }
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
    let found = value.get("version").and_then(Value::as_u64);
    let supported = if kind == "pending-state" {
        matches!(found, Some(1 | 2 | 3))
    } else {
        found == Some(expected)
    };
    if !supported {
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
            record(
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
    let contents = fs::read_to_string(&exclude).unwrap_or_default();
    if contents.lines().any(|line| line.trim() == "/.sd/") {
        return Check::ok(
            "workspace-fs-parity",
            "workspace exclude and visibility are healthy",
        );
    }
    if fix {
        let mut next = contents;
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str("/.sd/\n");
        match fs::write(&exclude, next) {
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
            record(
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

fn profile_store_path(repo_root: &Path) -> Option<PathBuf> {
    let workspace = WorkspacePaths::from_repo_root(repo_root);
    let config = read_json(&workspace.config_path()).ok()??;
    config
        .get("profileDir")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
}

fn profile_json_check(repo_root: &Path, name: &'static str, relative: &str, _fix: bool) -> Check {
    let Some(profile) = profile_store_path(repo_root) else {
        return Check::ok(name, "profile store not present; skipped");
    };
    let path = profile.join(relative);
    match read_json(&path) {
        Ok(None) => Check::ok(name, "profile store not present; skipped"),
        Ok(Some(_)) => Check::ok(name, "profile store is readable"),
        Err(error) => error_check(name, error),
    }
}

fn sidequest_identity_check(repo_root: &Path, fix: bool) -> Check {
    let Some(profile) = profile_store_path(repo_root) else {
        return Check::ok("sidequest-identity", "sidequest store not present; skipped");
    };
    let path = profile.join("sidequests.json");
    let Some(mut value) = (match read_json(&path) {
        Ok(value) => value,
        Err(error) => return error_check("sidequest-identity", error),
    }) else {
        return Check::ok("sidequest-identity", "sidequest store not present; skipped");
    };
    let Some(sidequests) = value.get_mut("sidequests").and_then(Value::as_object_mut) else {
        return Check::ok(
            "sidequest-identity",
            "sidequest store has no active sidequests",
        );
    };
    let identity = fs::read_to_string(WorkspacePaths::from_repo_root(repo_root).repo_id_path())
        .ok()
        .map(|value| value.trim().to_owned());
    let mut records = Vec::new();
    for (name, entry) in sidequests.iter_mut() {
        let active = matches!(
            entry.get("state").and_then(Value::as_str),
            Some("active" | "finishing")
        );
        if !active || entry.get("repoIdentity").is_some() {
            continue;
        }
        if fix {
            if let Some(identity) = identity.as_deref() {
                if let Some(entry) = entry.as_object_mut() {
                    entry.insert(
                        "repoIdentity".to_owned(),
                        Value::String(identity.to_owned()),
                    );
                }
                records.push(fixed_record(
                    "sidequest-identity",
                    Some("missing-repo-identity"),
                    "backfilled missing repoIdentity from the current repository",
                    "repaired",
                    Some(&path),
                    "fixed",
                ));
                continue;
            }
        }
        records.push(record(
            "issue",
            "sidequest-identity",
            false,
            Some("missing-repo-identity"),
            &format!("sidequest {name} is missing repoIdentity"),
            "run sd doctor fix",
            Some(&path),
        ));
    }
    if fix
        && records
            .iter()
            .all(|record| record["ok"] == Value::Bool(true))
    {
        if let Err(error) = write_json(&path, &value) {
            return error_check("sidequest-identity", error);
        }
    }
    if records.is_empty() {
        Check::ok(
            "sidequest-identity",
            "all active sidequests carry a repo identity",
        )
    } else {
        Check {
            name: "sidequest-identity",
            ok: fix,
            detail: format!(
                "{} active sidequest(s) missing a repo identity backlink",
                records.len()
            ),
            hint: Some("run `sd doctor fix` to backfill the repo identity".to_owned()),
            records,
        }
    }
}

fn sidequest_metadata_check(repo_root: &Path, fix: bool) -> Check {
    let check = profile_json_check(repo_root, "sidequest-metadata", "sidequests.json", fix);
    if !check.ok || check.detail.contains("not present") {
        return check;
    }
    let Some(profile) = profile_store_path(repo_root) else {
        return check;
    };
    let path = profile.join("sidequests.json");
    let value = match read_json(&path) {
        Ok(Some(value)) => value,
        Ok(None) => return Check::ok("sidequest-metadata", "sidequest store not present; skipped"),
        Err(error) => return error_check("sidequest-metadata", error),
    };
    let Some(sidequests) = value.get("sidequests").and_then(Value::as_object) else {
        return Check::ok("sidequest-metadata", "sidequest metadata bags are valid");
    };
    let invalid = sidequests
        .iter()
        .filter(|(_, entry)| {
            entry
                .get("metadata")
                .is_some_and(|metadata| !metadata.is_object())
        })
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    if invalid.is_empty() {
        Check::ok("sidequest-metadata", "sidequest metadata bags are valid")
    } else {
        Check {
            name: "sidequest-metadata",
            ok: false,
            detail: format!("{} sidequest metadata finding(s)", invalid.len()),
            hint: Some("repair the invalid metadata bags manually".to_owned()),
            records: invalid
                .iter()
                .map(|name| {
                    record(
                        "issue",
                        "sidequest-metadata",
                        false,
                        Some("invalid-metadata"),
                        &format!("sidequest {name} metadata must be an object"),
                        "repair metadata manually",
                        Some(&path),
                    )
                })
                .collect(),
        }
    }
}

fn sidequest_integrity_check(repo_root: &Path, _fix: bool) -> Check {
    let Some(profile) = profile_store_path(repo_root) else {
        return Check::ok(
            "sidequest-integrity",
            "sidequest store not present; skipped",
        );
    };
    let path = profile.join("sidequests.json");
    let value = match read_json(&path) {
        Ok(Some(value)) => value,
        Ok(None) => {
            return Check::ok(
                "sidequest-integrity",
                "sidequest store not present; skipped",
            )
        }
        Err(error) => return error_check("sidequest-integrity", error),
    };
    let Some(sidequests) = value.get("sidequests").and_then(Value::as_object) else {
        return Check::ok(
            "sidequest-integrity",
            "no broken active sidequest worktree bookkeeping",
        );
    };
    let broken = sidequests
        .iter()
        .filter_map(|(name, entry)| {
            let active = matches!(
                entry.get("state").and_then(Value::as_str),
                Some("active" | "finishing")
            );
            let path = entry
                .get("worktree")
                .or_else(|| entry.get("worktreePath"))
                .and_then(Value::as_str)?;
            (active && !Path::new(path).exists()).then(|| (name.clone(), path.to_owned()))
        })
        .collect::<Vec<_>>();
    if broken.is_empty() {
        Check::ok(
            "sidequest-integrity",
            "no broken active sidequest worktree bookkeeping",
        )
    } else {
        Check {
            name: "sidequest-integrity",
            ok: false,
            detail: format!("{} broken active sidequest worktree issue(s)", broken.len()),
            hint: Some("repair stale sidequest bookkeeping manually".to_owned()),
            records: broken
                .iter()
                .map(|(name, path)| {
                    record(
                        "issue",
                        "sidequest-integrity",
                        false,
                        Some("missing-worktree"),
                        &format!("sidequest {name} has no worktree at {path}"),
                        "repair sidequest bookkeeping manually",
                        Some(Path::new(path)),
                    )
                })
                .collect(),
        }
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
        match sidecar::read_pending(
            &path.join("pending.json"),
            crate::workspace::default_pending_state(String::new()),
        ) {
            Ok((pending, _)) => {
                if pending.changelists.values().any(|cl| !cl.files.is_empty()) {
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

fn sidequest_root_check(repo_root: &Path, _fix: bool) -> Check {
    profile_json_check(repo_root, "sidequest-root", "sidequests.json", false)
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
            let mut seen = BTreeSet::new();
            for changelist in state.changelists.values_mut() {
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
        record(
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

fn index_lock_is_stale(modified: SystemTime, now: SystemTime, stale_age: Duration) -> bool {
    now.duration_since(modified)
        .is_ok_and(|age| age >= stale_age)
}

fn git_index_lock_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("git-index-lock", "not in a repo; skipped"),
    };
    let lock_path = context.repository.info().git_dir.join("index.lock");
    let metadata = match fs::symlink_metadata(&lock_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::ok("git-index-lock", "no index lock");
        }
        Err(error) => return error_check("git-index-lock", error),
    };
    if !metadata.is_file() {
        return Check::issue(
            "git-index-lock",
            "index lock is not a regular file",
            "inspect the index lock manually",
            record(
                "issue",
                "git-index-lock",
                false,
                Some("unsupported-index-lock"),
                "index lock is not a regular file; retained",
                "inspect the index lock manually",
                Some(&lock_path),
            ),
        );
    }
    let modified = match metadata.modified() {
        Ok(modified) => modified,
        Err(error) => return error_check("git-index-lock", error),
    };
    let stale_age = (|| -> Result<Duration, String> {
        let resolver = ConfigResolver::from_platform(Some(repo_root.to_owned()), BTreeMap::new())
            .map_err(|error| error.to_string())?;
        let configured = resolver
            .resolve(ConfigKey::DoctorIndexLockStaleHours)
            .map_err(|error| error.to_string())?
            .ok_or("doctor.indexLockStaleHours has no effective value")?;
        parse_index_lock_stale_age(&configured.value)
            .map_err(|message| format!("doctor.indexLockStaleHours {message}"))
    })();
    let stale_age = match stale_age {
        Ok(age) => age,
        Err(error) => return error_check("git-index-lock", error),
    };
    let hours = stale_age.as_secs() / (60 * 60);
    let stale = index_lock_is_stale(modified, SystemTime::now(), stale_age);
    if stale && fix {
        let remove = (|| -> Result<(), String> {
            let current = fs::symlink_metadata(&lock_path).map_err(|error| error.to_string())?;
            let current_modified = current.modified().map_err(|error| error.to_string())?;
            if !current.is_file()
                || current.len() != metadata.len()
                || current_modified != modified
                || !index_lock_is_stale(current_modified, SystemTime::now(), stale_age)
            {
                return Err("index lock changed during inspection; retained".to_owned());
            }
            fs::remove_file(&lock_path).map_err(|error| error.to_string())
        })();
        return match remove {
            Ok(()) => Check {
                name: "git-index-lock",
                ok: true,
                detail: format!("removed index lock at least {hours}h old"),
                hint: None,
                records: vec![fixed_record(
                    "git-index-lock",
                    Some("stale-index-lock"),
                    &format!("removed index lock at least {hours}h since its last write"),
                    "removed",
                    Some(&lock_path),
                    "removed",
                )],
            },
            Err(error) => Check::issue(
                "git-index-lock",
                &error,
                "inspect the index lock manually",
                record(
                    "issue",
                    "git-index-lock",
                    false,
                    Some("inspection-error"),
                    &error,
                    "inspect the index lock manually",
                    Some(&lock_path),
                ),
            ),
        };
    }
    let (kind, detail, action) = if stale {
        (
            "stale-index-lock",
            format!("index lock is at least {hours}h old"),
            "run `sd doctor fix` to remove the old index lock",
        )
    } else {
        (
            "index-lock",
            format!(
                "index lock is less than {hours}h old or has a future last-write time; retained"
            ),
            "wait for the index writer to finish or inspect the lock manually",
        )
    };
    Check::issue(
        "git-index-lock",
        &detail,
        action,
        record(
            "issue",
            "git-index-lock",
            false,
            Some(kind),
            &detail,
            action,
            Some(&lock_path),
        ),
    )
}

fn git_index_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) => context,
        Err(_) => return Check::ok("git-index", "not in a repo; skipped"),
    };
    let index_path = context.repository.info().git_dir.join("index");
    if !index_path.exists() {
        return Check::ok("git-index", "no git index; skipped");
    }
    if context.repository.list_index_entries().is_ok() {
        let issues = match context.repository.staged_index_issues() {
            Ok(issues) => issues,
            Err(error) => return error_check("git-index-staged", error),
        };
        if issues.is_empty() {
            return Check::ok("git-index", "git index is readable");
        }
        if fix {
            let paths = issues
                .iter()
                .map(|(path, _)| path.clone())
                .collect::<Vec<_>>();
            let backup = match context.repository.unstage_index_paths(&paths) {
                Ok(backup) => backup,
                Err(error) => return error_check("git-index-staged", error),
            };
            let remaining = match crate::git_engine::GitRepository::discover(repo_root)
                .and_then(|repository| repository.staged_index_issues())
            {
                Ok(remaining) => remaining,
                Err(error) => {
                    return error_check(
                        "git-index-staged",
                        format!("{error}; original index backup: {}", backup.display()),
                    )
                }
            };
            if !remaining.is_empty() {
                return error_check(
                    "git-index-staged",
                    format!(
                        "staged index paths remain after repair; original index backup: {}",
                        backup.display()
                    ),
                );
            }
            return Check {
                name: "git-index-staged",
                ok: true,
                detail: format!("unstaged {} path(s) without changing worktree files", issues.len()),
                hint: None,
                records: issues.into_iter().map(|(path, issue)| {
                    let mut record = fixed_record(
                        "git-index-staged",
                        Some(issue),
                        "unstaged index content without changing worktree files; original index saved in backupPath",
                        "unstaged",
                        Some(&repo_root.join(&path)),
                        "unstaged",
                    );
                    record["backupPath"] = Value::String(backup.to_string_lossy().into_owned());
                    record
                }).collect(),
            };
        }
        return Check {
            name: "git-index-staged",
            ok: false,
            detail: format!("{} path(s) have staged or conflicted index content", issues.len()),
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
                        "run `sd doctor fix` to back up the index and unstage this path without changing worktree files",
                        Some(&repo_root.join(&path)),
                    )
                })
                .collect(),
        };
    }
    if !fix {
        return Check::issue(
            "git-index",
            "git index is unreadable",
            "run `sd doctor fix` to rebuild the git index from HEAD",
            record(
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
    match context.repository.read_tree(head) {
        Ok(()) if context.repository.list_index_entries().is_ok() => Check {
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
        Ok(()) => error_check("git-index", "git index rebuild left the index unreadable"),
        Err(error) => error_check("git-index", error),
    }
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
    let found = state
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .filter_map(|file| {
            if file.auto != Some(true) {
                return None;
            }
            let relative = repo_rel(repo_root, &file.workspace_path)?;
            is_ignored_path(repo_root, &relative).then_some(relative)
        })
        .collect::<Vec<_>>();
    if found.is_empty() {
        return Check::ok("ignored-opened", "no auto-opened ignored paths");
    }
    if fix {
        if let Err(error) = store.with_pending_lock(&timestamp(), |state| {
            for changelist in state.changelists.values_mut() {
                changelist.files.retain(|file| {
                    repo_rel(repo_root, &file.workspace_path).is_none_or(|relative| {
                        !is_ignored_path(repo_root, &relative) || file.auto != Some(true)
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

fn is_ignored_path(repo_root: &Path, relative: &str) -> bool {
    if relative == ".sd" || relative.starts_with(".sd/") {
        return true;
    }
    [
        repo_root.join(".gitignore"),
        repo_root.join(".git").join("info").join("exclude"),
    ]
    .iter()
    .filter_map(|path| fs::read_to_string(path).ok())
    .flat_map(|contents| contents.lines().map(str::to_owned).collect::<Vec<_>>())
    .map(|line| line.trim().trim_end_matches('/').to_owned())
    .any(|pattern| !pattern.is_empty() && !pattern.starts_with('#') && relative == pattern)
}

fn git_interlock_check(repo_root: &Path, fix: bool) -> Check {
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("git-interlock", "not in a repo; skipped"),
        Err(_) => return Check::ok("git-interlock", "not in a repo; skipped"),
    };
    match crate::hook_recovery::diagnose(repo_root) {
        Ok(diagnosis) => {
            if let Some(detail) = diagnosis.issue {
                let hint = "restore the original provenance, or run `sd doctor fix -p <user-hook-directory> -o <new-external-backup>` to capture an explicit fresh baseline";
                let mut issue = record(
                    "issue",
                    "git-interlock",
                    false,
                    Some("git-interlock-provenance"),
                    &detail,
                    hint,
                    None,
                );
                issue["worktrees"] = recovery_worktrees(&diagnosis.worktrees);
                return Check::issue("git-interlock", detail, hint, issue);
            }
        }
        Err(error) => return error_check("git-interlock", error),
    }
    let inspection = match interlock::inspect_git_interlock(repo_root) {
        Ok(inspection) => inspection,
        Err(error) => return error_check("git-interlock", error),
    };
    if inspection.healthy {
        return Check::ok("git-interlock", "git interlock hooks are healthy");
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
        record(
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

fn oversized_publish_range_check(_repo_root: &Path) -> Check {
    Check::ok(
        "oversized-publish-range",
        "publish range diagnostics not available; skipped",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Required;
    use git2::{Repository, Signature};
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST_REPO: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn index_lock_age_policy_includes_the_exact_configured_boundary() {
        let now = UNIX_EPOCH + Duration::from_secs(200_000);
        for seconds in [3_600, 86_400, 172_800] {
            let boundary = Duration::from_secs(seconds);
            assert!(index_lock_is_stale(now - boundary, now, boundary));
            assert!(index_lock_is_stale(
                now - Duration::from_secs(seconds + 1),
                now,
                boundary
            ));
            assert!(!index_lock_is_stale(
                now - Duration::from_secs(seconds - 1),
                now,
                boundary
            ));
            assert!(!index_lock_is_stale(
                now + Duration::from_secs(1),
                now,
                boundary
            ));
        }
    }

    fn test_repo(label: &str) -> PathBuf {
        let id = NEXT_TEST_REPO.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("soda-doctor-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create doctor test repository");
        let repository = Repository::init(&root).expect("initialize doctor test repository");
        fs::write(root.join("file.txt"), b"base\n").expect("write doctor test file");
        let mut index = repository.index().expect("read doctor test index");
        index
            .add_path(Path::new("file.txt"))
            .expect("stage doctor test file");
        let tree_id = index.write_tree().expect("write doctor test tree");
        index.write().expect("persist doctor test index");
        let tree = repository
            .find_tree(tree_id)
            .expect("find doctor test tree");
        let signature =
            Signature::now("Soda Doctor Test", "doctor@example.invalid").expect("doctor signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "doctor test root",
                &tree,
                &[],
            )
            .expect("create doctor test commit");
        root
    }

    fn initialize_test_workspace(root: &Path) {
        workspace_init::initialize(root, timestamp()).expect("initialize doctor workspace");
        interlock::install_git_interlock(root).expect("install doctor test interlock");
        let exclude = root.join(".git").join("info").join("exclude");
        let mut contents = fs::read_to_string(&exclude).unwrap_or_default();
        if !contents.lines().any(|line| line.trim() == "/.sd/") {
            if !contents.is_empty() && !contents.ends_with('\n') {
                contents.push('\n');
            }
            contents.push_str("/.sd/\n");
            fs::write(exclude, contents).expect("write doctor test exclude");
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
        br#"{"version":2,"changelists":{"default":{"description":"wip","createdAt":"2026-10-06T00:00:00.000Z","updatedAt":"2026-10-06T00:00:00.000Z","files":[{"workspacePath":"tracked.txt","depotPath":"//depot/tracked.txt","action":"edit","type":"text","haveRev":"0","openedAt":"2026-10-06T00:00:00.000Z"}]}}}"#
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
        let result = run(&[], &root).expect("run doctor");
        assert!(!result.failed);
        assert_eq!(result.data, Value::Array(Vec::new()));
        fs::remove_dir_all(root).expect("remove doctor test repository");
    }

    #[test]
    fn doctor_unknown_args_are_invalid() {
        let error = run(&["repair".to_owned()], Path::new(".")).expect_err("unknown doctor arg");
        assert!(matches!(error, DoctorError::Invalid(message) if message.contains("usage")));
    }

    #[test]
    fn doctor_failing_check_returns_ok_result_with_failed_record() {
        let root = test_repo("failure");
        fs::create_dir_all(root.join(".sd")).expect("create doctor failure workspace");
        fs::write(root.join(".sd").join("meta.json"), b"{not-json\n")
            .expect("write malformed doctor metadata");
        let result = run(&[], &root).expect("doctor reports check failures as data");
        assert!(result.failed);
        assert!(result
            .data
            .as_array()
            .expect("doctor data array")
            .iter()
            .any(|record| record["ok"] == Value::Bool(false)));
        fs::remove_dir_all(root).expect("remove doctor failure repository");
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
            br#"{"version":2,"changelists":{}}"#,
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
            br#"{"version":2,"changelists":{}}"#,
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
}

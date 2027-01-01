use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde_json::{Map, Value};

use crate::config::{parse_index_lock_stale_age, ConfigKey, ConfigResolver};
pub use crate::git::reference_locks::reference_lock_snapshot;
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
    let options = parse_args(args)?;
    if let Some(folder) = &options.folder {
        return many::run_many(folder, options.fix);
    }
    if let (Some(baseline), Some(backup)) = (&options.hook_baseline, &options.hook_backup) {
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
    run_one(options.fix, repo_root)
}

/// A repair can show or cause other damage, so `fix` looks again after each change. It succeeds only
/// if the last look finds nothing.
fn run_one(fix: bool, repo_root: &Path) -> Result<DoctorResult, DoctorError> {
    // The second pass can repair what the first one uncovered, and the third one confirms it.
    const PASSES: usize = 3;
    let _session = DoctorContextScope::enter(repo_root);
    let mut result = run_checks(fix, repo_root)?;
    let mut repaired = Vec::new();
    for _ in 1..PASSES {
        let records = result.data.as_array().map_or(&[][..], Vec::as_slice);
        let new = records
            .iter()
            .filter(|entry| entry["recordType"] == "fix" && entry["ok"] == true)
            .filter(|entry| !repaired.contains(*entry))
            .cloned()
            .collect::<Vec<_>>();
        if !fix || new.is_empty() {
            break;
        }
        repaired.extend(new);
        invalidate_doctor_context();
        result = run_checks(fix, repo_root)?;
    }
    if let Some(records) = result.data.as_array_mut() {
        records.retain(|entry| !repaired.contains(entry));
        repaired.append(records);
        *records = repaired;
    }
    Ok(result)
}

fn run_checks(fix: bool, repo_root: &Path) -> Result<DoctorResult, DoctorError> {
    let record_step = |check: Check| -> Check {
        if fix && (!check.records.is_empty() || !check.ok) {
            invalidate_doctor_context();
        }
        check
    };

    // A stale lock would stop the repair of a reference, so the locks come first. Git cannot open
    // a repository with a damaged HEAD, and then the locks wait for that repair.
    let locks_first = GitRepository::discover(repo_root).is_ok();
    let mut locks = Vec::new();
    if locks_first {
        locks = git_reference_locks_check(repo_root, fix);
    }

    // The other checks read the same files, so each of them would report the damage again.
    let damaged = damaged_state::damaged_state_check(repo_root, fix).map(record_step);
    if let Some(check) = damaged.as_ref().filter(|check| !fix || !check.ok) {
        // A lock check that could not read the damaged state adds nothing to the finding.
        let found = locks
            .iter()
            .flat_map(|check| &check.records)
            .filter(|entry| entry["issueKind"] != "inspection-error");
        return Ok(DoctorResult {
            data: found.chain(&check.records).cloned().collect(),
            failed: true,
        });
    }

    // The other checks read or change the workspace, so an unsupported format stops them.
    let format = record_step(undo_format_check(repo_root, fix));
    if !format.ok {
        return Ok(DoctorResult {
            data: Value::Array(format.records),
            failed: true,
        });
    }

    let git_index = record_step(git_index_check(repo_root, fix));
    let stat_cache = if git_index.ok {
        record_step(index_stat_cache_check(repo_root, fix))
    } else {
        Check::ok("index-stat-cache", "deferred until the index is repaired")
    };
    let inspect_chunks = git_index.ok;
    let inspect_phantom_edits = git_index.ok && stat_cache.ok;
    let mut checks = damaged.into_iter().collect::<Vec<_>>();
    if !locks_first {
        locks = git_reference_locks_check(repo_root, fix);
    }
    checks.extend([format, git_index, stat_cache]);
    checks.extend(locks);
    crate::progress::phase("Checking repository health");
    for check in stream_diagnostics(repo_root, fix) {
        checks.push(record_step(check));
    }

    checks.push(node_check());
    checks.push(record_step(profile_sd_structure_check(repo_root, fix)));
    checks.extend(shared_checks(repo_root, fix).into_iter().map(record_step));
    checks.push(record_step(stale_opened_check(repo_root, fix)));
    checks.push(record_step(sidecar_opened_check(repo_root, fix)));
    checks.push(record_step(missing_workspace_opened_check(repo_root, fix)));
    checks.push(record_step(ownership_transition_check(repo_root, fix)));
    if inspect_chunks {
        checks.push(record_step(stale_chunk_assignments_check(repo_root, fix)));
    }
    if inspect_phantom_edits {
        checks.push(record_step(phantom_dirty_check(repo_root, fix)));
    }
    checks.push(record_step(case_collision_check(repo_root, fix)));
    checks.push(record_step(ignored_opened_check(repo_root, fix)));
    checks.push(record_step(git_interlock_check(repo_root, fix, None, None)));
    checks.push(record_step(semantic_recovery_check(repo_root, fix)));

    // A linked worktree shares the state folder of the main worktree.
    if let Some(main) = damaged_state::other_main_root(repo_root) {
        let _session = DoctorContextScope::enter(&main);
        checks.extend(shared_checks(&main, fix));
        checks.push(git_interlock_check(&main, fix, None, None));
    }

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
                check.hint.as_deref().unwrap_or(RETRY),
                None,
            ));
        }
        for entry in records {
            if !data.contains(&entry) {
                data.push(entry);
            }
        }
    }

    let failed = data.iter().any(|entry| entry["ok"] == Value::Bool(false));
    Ok(DoctorResult {
        data: Value::Array(data),
        failed,
    })
}

/// The checks of the state that all worktrees share.
fn shared_checks(repo_root: &Path, fix: bool) -> Vec<Check> {
    let checks: [fn(&Path, bool) -> Check; 18] = [
        repo_sd_structure_check,
        journal_structure_check,
        registered_temp_residue_check,
        undo_retention_check,
        undo_storage_check,
        undo_hygiene_check,
        persistent_state_schema_check,
        resolution_cache_retention_check,
        repo_meta_check,
        repo_identity_check,
        workspace_fs_parity_check,
        sidequest_identity_check,
        sidequest_metadata_check,
        sidequest_root_check,
        worktree_ledger_check,
        git_worktrees_check,
        perf_reports_check,
        vdiff_logs_check,
    ];
    let run = |check: &fn(&Path, bool) -> Check| {
        let result = check(repo_root, fix);
        if fix && (!result.records.is_empty() || !result.ok) {
            invalidate_doctor_context();
        }
        result
    };
    checks.iter().map(run).collect()
}

#[derive(Default)]
struct Options {
    fix: bool,
    hook_baseline: Option<PathBuf>,
    hook_backup: Option<PathBuf>,
    folder: Option<PathBuf>,
}

fn parse_args(args: &[String]) -> Result<Options, DoctorError> {
    const USAGE: &str = "usage: sd doctor [fix] [-w <directory>], or sd doctor fix -p <user-hook-directory> -o <external-backup>";
    let invalid = || DoctorError::Invalid(USAGE.to_owned());

    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let slot = match arg.as_str() {
            "fix" if !options.fix => {
                options.fix = true;
                continue;
            }
            "-p" => &mut options.hook_baseline,
            "-o" => &mut options.hook_backup,
            "-w" => &mut options.folder,
            _ => return Err(invalid()),
        };
        let value = args.next().filter(|value| !value.is_empty());
        if slot.replace(value.ok_or_else(invalid)?.into()).is_some() {
            return Err(invalid());
        }
    }
    let recovers_hooks = options.hook_baseline.is_some();
    if recovers_hooks != options.hook_backup.is_some()
        || (recovers_hooks && (!options.fix || options.folder.is_some()))
    {
        return Err(invalid());
    }
    Ok(options)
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
    let _sample = crate::perf::sample("doctor:ownership-transition");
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
    let reclaimed = store.reclaim_completed_ownership_transition(|transition| {
        completed_ownership_transition(&context.repository, transition)
    });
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

/// The next step after a repair stopped, for example because another program has the file open.
const RETRY: &str =
    "resolve the reported cause, then run `sd doctor fix`. If it stays, run `sd report create`";

fn error_check(name: &'static str, error: impl ToString) -> Check {
    let detail = error.to_string();
    Check::issue(
        name,
        detail.clone(),
        RETRY,
        CheckRecord::new(
            "issue",
            name,
            false,
            Some("inspection-error"),
            &detail,
            RETRY,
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
    let _sample = crate::perf::sample("doctor:node");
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

struct DoctorSessionCache {
    repo_root: PathBuf,
    cached: Option<Result<Rc<RepoContext>, String>>,
    opens: usize,
}

thread_local! {
    static DOCTOR_CONTEXT: RefCell<Option<DoctorSessionCache>> = const { RefCell::new(None) };
    #[cfg(test)]
    static LAST_DOCTOR_REPO_OPENS: RefCell<usize> = const { RefCell::new(0) };
}

struct DoctorContextScope {
    previous: Option<DoctorSessionCache>,
}

impl DoctorContextScope {
    fn enter(repo_root: &Path) -> Self {
        let previous = DOCTOR_CONTEXT.with(|slot| {
            slot.borrow_mut().replace(DoctorSessionCache {
                repo_root: repo_root.to_path_buf(),
                cached: None,
                opens: 0,
            })
        });
        Self { previous }
    }
}

impl Drop for DoctorContextScope {
    fn drop(&mut self) {
        let finished = DOCTOR_CONTEXT.with(|slot| {
            let current = slot.borrow_mut().take();
            if let Some(previous) = self.previous.take() {
                *slot.borrow_mut() = Some(previous);
            }
            current
        });
        #[cfg(test)]
        if let Some(cache) = finished {
            LAST_DOCTOR_REPO_OPENS.with(|opens| *opens.borrow_mut() = cache.opens);
        }
        #[cfg(not(test))]
        let _ = finished;
    }
}

fn invalidate_doctor_context() {
    DOCTOR_CONTEXT.with(|slot| {
        if let Some(cache) = slot.borrow_mut().as_mut() {
            cache.cached = None;
        }
    });
}

fn open_repo_context(repo_root: &Path) -> Result<Rc<RepoContext>, String> {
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
    Ok(Rc::new(RepoContext {
        repository,
        workspace: WorkspacePaths::from_repo_root(repo_root),
        worktree,
    }))
}

fn repo_context(repo_root: &Path) -> Result<Rc<RepoContext>, String> {
    DOCTOR_CONTEXT.with(|slot| {
        let mut guard = slot.borrow_mut();
        if let Some(cache) = guard.as_mut() {
            if cache.repo_root == repo_root {
                if let Some(result) = &cache.cached {
                    return result.clone();
                }
                cache.opens += 1;
                let result = open_repo_context(repo_root);
                cache.cached = Some(result.clone());
                return result;
            }
        }
        drop(guard);
        open_repo_context(repo_root)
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
            RETRY,
            CheckRecord::new(
                "issue",
                "streams-schema",
                false,
                Some("invalid-streams-store"),
                "workspace streams.json must contain an object",
                RETRY,
                Some(&path),
            ),
        )];
    };

    let mut checks = Vec::new();
    let schema_version = object.get("schemaVersion").and_then(Value::as_u64);
    if schema_version != Some(u64::from(crate::stream::STREAMS_SCHEMA_VERSION)) {
        checks.push(Check::issue(
            "streams-schema",
            format!(
                "workspace streams.json uses unsupported schema version {}",
                schema_version.map_or_else(|| "missing".to_owned(), |version| version.to_string())
            ),
            RETRY,
            CheckRecord::new(
                "issue",
                "streams-schema",
                false,
                Some("legacy-streams-schema"),
                "workspace streams.json is not at the current schema version",
                RETRY,
                Some(&path),
            ),
        ));
    }

    let fix = fix && schema_version == Some(u64::from(crate::stream::STREAMS_SCHEMA_VERSION));
    if object
        .get("current")
        .is_some_and(|value| !value.is_object())
    {
        checks.push(error_check(
            "streams-current-pointer",
            "the current stream map is not an object; run `sd doctor fix`",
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
    let _sample = crate::perf::sample("doctor:detached-default-head");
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
    let _sample = crate::perf::sample("doctor:profile-sd-structure");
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
        "aborted-conflicts",
        "damaged-state",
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
    let _sample = crate::perf::sample("doctor:repo-sd-structure");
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
            damaged_state::set_aside(repo_root, &path)
                .map(drop)
                .map_err(std::io::Error::other)
        });
        match removal {
            Some(Ok(())) => {
                records.push(fixed_record(
                    "repo-sd-structure",
                    Some("unexpected-entry"),
                    &format!("moved unexpected entry {name} to .sd/damaged-state"),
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
                    if fix { RETRY } else { "run sd doctor fix" },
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
    let _sample = crate::perf::sample("doctor:registered-temp-residue");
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

fn undo_retention_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:undo-retention");
    let context = match repo_context(repo_root) {
        Ok(context) if workspace_present(&context) => context,
        Ok(_) => return Check::ok("undo-retention", "not in a repo; skipped"),
        Err(_) => return Check::ok("undo-retention", "not in a repo; skipped"),
    };
    let undo_root = context.workspace.journal_undo_dir();
    if !undo_root.exists() {
        return Check::ok("undo-retention", "undo retention: within cap");
    }
    let retention = match undo::read_undo_retention(context.workspace.root()) {
        Ok(retention) => retention,
        Err(error) => return error_check("undo-retention", error),
    };
    if fix {
        match undo::enforce_undo_retention(context.workspace.root(), &undo_root, retention) {
            Ok(result) if result.evicted_entries == 0 => {
                Check::ok("undo-retention", "undo retention: within cap")
            }
            Ok(result) => {
                let detail = format!(
                    "pruned {} oldest undo entry(ies), reclaimed {} byte(s)",
                    result.evicted_entries, result.reclaimed_bytes
                );
                let mut receipt = fixed_record(
                    "undo-retention",
                    Some("undo-retention"),
                    &detail,
                    "pruned",
                    Some(&undo_root),
                    "pruned",
                );
                receipt["evictedEntries"] = Value::from(result.evicted_entries);
                receipt["reclaimedBytes"] = Value::from(result.reclaimed_bytes);
                Check {
                    name: "undo-retention",
                    ok: true,
                    detail,
                    hint: None,
                    records: vec![receipt],
                }
            }
            Err(error) => error_check("undo-retention", error),
        }
    } else {
        match undo::inspect_undo_retention(context.workspace.root(), retention) {
            Ok(scan) if scan.evictable_entries == 0 => {
                Check::ok("undo-retention", "undo retention: within cap")
            }
            Ok(scan) => {
                let detail = format!(
                    "undo history ({} entry(ies)) exceeds retention cap ({} oldest entry(ies) prunable)",
                    scan.total_entries, scan.evictable_entries
                );
                Check::issue(
                    "undo-retention",
                    detail.clone(),
                    "run `sd doctor fix`",
                    CheckRecord::new(
                        "issue",
                        "undo-retention",
                        false,
                        Some("undo-retention"),
                        &detail,
                        "run `sd doctor fix`",
                        Some(&undo_root),
                    ),
                )
            }
            Err(error) => error_check("undo-retention", error),
        }
    }
}

fn undo_hygiene_check(repo_root: &Path, fix: bool) -> Check {
    let _sample = crate::perf::sample("doctor:undo-hygiene");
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

mod damaged_state;
mod many;
mod reference_locks;
mod schema_and_sidequests;
mod undo_storage;
mod workspace_and_index;
use reference_locks::{git_reference_locks_check, unowned_lock_stale_age};
use schema_and_sidequests::*;
use undo_storage::{undo_format_check, undo_storage_check};
use workspace_and_index::*;

#[cfg(test)]
mod tests;

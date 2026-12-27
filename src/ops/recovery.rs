use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::Oid;
use serde::Deserialize;
use serde_json::{json, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::journal::{JournalRecord, JournalStatus};
use crate::sidecar::{self, WorkspaceState, STATE_VERSION};
use crate::workspace::default_pending_state;
use crate::workspace_paths::WorkspacePaths;

#[derive(Debug)]
pub enum RecoveryError {
    Invalid(String),
    Failed(String),
}

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for RecoveryError {}

pub fn run(args: &[String], repo_root: &Path) -> Result<Value, RecoveryError> {
    let operation = args.first().map(String::as_str).unwrap_or("scan");
    match operation {
        "scan" => {
            if args.len() > 1 {
                return Err(RecoveryError::Invalid(
                    "usage: recovery [scan|export|import|fix|shelve]".to_owned(),
                ));
            }
            scan(repo_root)
        }
        "export" => {
            let output = parse_path(args, "-o", "export")?;
            export_state(repo_root, &output)
        }
        "import" => {
            let input = parse_path(args, "-i", "import")?;
            import_state(repo_root, &input)
        }
        "fix" => {
            if args.len() != 1 {
                return Err(RecoveryError::Invalid("usage: recovery fix".to_owned()));
            }
            fix(repo_root)
        }
        unknown => Err(RecoveryError::Invalid(format!(
            "soda: unknown recovery operation \"{unknown}\". Use one of: export, import, scan, fix, shelve."
        ))),
    }
}

fn parse_path(args: &[String], flag: &str, operation: &str) -> Result<PathBuf, RecoveryError> {
    if args.len() != 3 || args[1] != flag || args[2].is_empty() {
        return Err(RecoveryError::Invalid(format!(
            "soda: recovery {operation} requires {flag} <file>."
        )));
    }
    let working_dir = std::env::current_dir().map_err(|error| {
        RecoveryError::Failed(format!(
            "soda: could not determine the current directory: {error}"
        ))
    })?;
    Ok(working_dir.join(&args[2]))
}

fn scan(repo_root: &Path) -> Result<Value, RecoveryError> {
    let _sample = crate::perf::sample("recovery:scan");
    let (repository, paths, worktree, _) = workspace_context(repo_root)?;
    let worktree_names = list_worktree_names(&paths)?;

    let sidequests = read_sidequests(repo_root)?;
    let shelves = read_shelves(&paths)?;
    let carry_journals = worktree_names
        .iter()
        .filter(|name| paths.carry_journal_path(name).exists())
        .map(|name| json!({ "kind": "carry-journal", "worktree": name }))
        .collect::<Vec<_>>();
    let stale_checkouts = read_stale_checkouts(&paths, &worktree_names)?;
    let lock_compromises = read_lock_compromises(&paths)?;
    let unsubmits = read_unsubmits(&paths, &worktree_names)?;
    let restores = crate::undo::read_restore_record(&paths.journal_undo_history_path())
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?
        .map(|record| {
            json!({
                "kind": "restore",
                "eventId": record.operation.event_id,
                "worktree": record.operation.worktree,
                "recoveryCommand": record.command(),
            })
        })
        .into_iter()
        .collect::<Vec<_>>();
    let set_aside = crate::ops::set_aside::list(&repository, &paths)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    let count = sidequests.len()
        + shelves.len()
        + carry_journals.len()
        + stale_checkouts.len()
        + lock_compromises.len()
        + unsubmits.len()
        + restores.len()
        + set_aside.len();

    let _ = worktree;
    Ok(json!({
        "sidequests": sidequests,
        "shelves": shelves,
        "carryJournals": carry_journals,
        "staleCheckouts": stale_checkouts,
        "lockCompromises": lock_compromises,
        "unsubmits": unsubmits,
        "restores": restores,
        "setAside": set_aside,
        "count": count,
    }))
}

fn read_sidequests(repo_root: &Path) -> Result<Vec<Value>, RecoveryError> {
    let home = crate::config::platform_home_dir()
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    let registry = crate::sidequest_registry::read_global_sidequests(&home)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    let identity = crate::workspace_init::try_repo_identity(repo_root)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    let Some(identity) = identity else {
        return Ok(Vec::new());
    };
    let identity = identity.into_inner();
    registry
        .sidequests
        .values()
        .filter(|entry| {
            entry
                .repo_identity
                .as_deref()
                .is_some_and(|stored| crate::workspace_init::same_repo_identity(stored, &identity))
        })
        .map(|entry| {
            let stream_tip =
                match GitRepository::discover(&entry.repo_root).and_then(|repository| {
                    repository.resolve_reference_oid(&format!("refs/sd/streams/{}", entry.stream))
                }) {
                    Ok(tip) => Some(tip.to_string()),
                    Err(
                        GitRepositoryError::Discover(error) | GitRepositoryError::Reference(error),
                    ) if error.code == "NotFound" => None,
                    Err(error) => {
                        return Err(RecoveryError::Failed(format!(
                            "soda: could not inspect sidequest {} stream: {error}",
                            entry.name
                        )))
                    }
                };
            let worktree_exists = Path::new(&entry.path)
                .try_exists()
                .map_err(|error| failed_read(Path::new(&entry.path), error))?;
            let issue = if stream_tip.is_none() {
                Some("missing-stream-ref")
            } else if worktree_exists {
                None
            } else {
                Some("missing-worktree")
            };
            let mut row = json!({
                "kind": "sidequest",
                "name": entry.name,
                "state": entry.state,
                "path": entry.path,
                "stream": entry.stream,
                "streamTip": stream_tip,
                "worktreeExists": worktree_exists,
                "issue": issue,
            });
            if let Some(merged_commit) = &entry.merged_commit {
                row["mergedCommit"] = json!(merged_commit);
            }
            Ok(row)
        })
        .collect()
}

fn workspace_context(
    repo_root: &Path,
) -> Result<(GitRepository, WorkspacePaths, String, PathBuf), RecoveryError> {
    let repository = GitRepository::discover(repo_root)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    let info = repository.info();
    let worktree_root = info.worktree.clone().ok_or_else(|| {
        RecoveryError::Failed("soda: the current repository has no worktree".to_owned())
    })?;
    let paths = WorkspacePaths::from_common_git_dir(&info.common_git_dir).ok_or_else(|| {
        RecoveryError::Failed("soda: repository common git directory has no parent".to_owned())
    })?;
    let worktree = if info.git_dir == info.common_git_dir {
        "main".to_owned()
    } else {
        info.git_dir
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                RecoveryError::Failed("soda: worktree name is not valid UTF-8".to_owned())
            })?
    };
    Ok((repository, paths, worktree, worktree_root))
}

fn list_worktree_names(paths: &WorkspacePaths) -> Result<Vec<String>, RecoveryError> {
    let root = paths.worktrees_root();
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    let entries = fs::read_dir(&root).map_err(|error| failed_read(&root, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| failed_read(&root, error))?;
        if entry
            .file_type()
            .map_err(|error| failed_read(&entry.path(), error))?
            .is_dir()
        {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

fn read_shelves(paths: &WorkspacePaths) -> Result<Vec<Value>, RecoveryError> {
    let manifest = crate::shelf_manifest::read_manifest(paths)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    Ok(manifest
        .shelves
        .values()
        .map(|entry| {
            json!({
                "kind": "shelf",
                "id": entry.id,
                "sourceCl": entry.source_cl,
            })
        })
        .collect())
}

fn read_stale_checkouts(
    paths: &WorkspacePaths,
    worktree_names: &[String],
) -> Result<Vec<Value>, RecoveryError> {
    let mut markers = Vec::new();
    for worktree in worktree_names {
        let state_path = paths.state_path(worktree);
        if !state_path.exists() {
            continue;
        }
        let state = read_json(&state_path)?;
        let Some(stale) = state.get("staleCheckout").and_then(Value::as_object) else {
            continue;
        };
        let (Some(from), Some(to)) = (
            stale.get("from").and_then(Value::as_str),
            stale.get("to").and_then(Value::as_str),
        ) else {
            continue;
        };
        markers.push(json!({
            "kind": "stale-checkout-marker",
            "worktree": worktree,
            "from": from,
            "to": to,
            "action": "run sd recovery fix",
        }));
    }
    Ok(markers)
}

fn read_unsubmits(
    paths: &WorkspacePaths,
    worktree_names: &[String],
) -> Result<Vec<Value>, RecoveryError> {
    let mut transactions = Vec::new();
    for worktree in worktree_names {
        let path = paths.unsubmit_transaction_path(worktree);
        if !path.exists() {
            continue;
        }
        let transaction = read_json(&path)?;
        let version = required_u64(&transaction, "version", &path)?;
        if version != 1 && version != 2 {
            return Err(RecoveryError::Failed(format!(
                "soda: unsupported unsubmit transaction version {version} at {}.",
                path.display()
            )));
        }
        let phase = required_string(&transaction, "phase", &path)?;
        if phase == "complete" {
            continue;
        }
        let operation_id = required_string(&transaction, "operationId", &path)?;
        let old_tip = required_string(&transaction, "oldTip", &path)?;
        let target_ref = required_string(&transaction, "targetRef", &path)?;
        let recovery_ref = required_string(&transaction, "recoveryRef", &path)?;
        let base_key = if version == 1 { "parent" } else { "base" };
        let base = required_string(&transaction, base_key, &path)?;
        let changelist = transaction
            .get("changelist")
            .and_then(Value::as_str)
            .map(str::to_owned);

        let mut projection = json!({
            "kind": "unsubmit",
            "operationId": operation_id,
            "worktree": worktree,
            "phase": phase,
            "oldTip": old_tip,
            "parent": base,
            "targetRef": target_ref,
            "recoveryRef": recovery_ref,
            "changelist": changelist,
            "recoveryCommand": "sd unsubmit",
            "inspectionCommand": "sd recovery scan",
        });
        if version == 2 {
            let mode = required_string(&transaction, "mode", &path)?;
            let removed_commits = required_u64(&transaction, "removedCommits", &path)?;
            projection["mode"] = Value::String(mode);
            projection["base"] = Value::String(base);
            projection["removedCommits"] = json!(removed_commits);
        }
        transactions.push(projection);
    }
    Ok(transactions)
}

fn read_lock_compromises(paths: &WorkspacePaths) -> Result<Vec<Value>, RecoveryError> {
    let report = crate::journal::read_records(paths.journal_dir(), 200);
    if let Some(error) = report.io_error {
        return Err(RecoveryError::Failed(format!(
            "soda: could not read journal {}: {error}",
            paths.journal_dir().display()
        )));
    }

    let mut groups: Vec<(String, Option<JournalRecord>, Option<JournalRecord>)> = Vec::new();
    for record in report.records {
        let event_id = match &record {
            JournalRecord::Begin { event_id, .. }
            | JournalRecord::End { event_id, .. }
            | JournalRecord::Sentinel { event_id, .. } => event_id.clone(),
        };
        let Some(index) = groups.iter().position(|group| group.0 == event_id) else {
            groups.push((event_id, None, None));
            continue_record(&mut groups, record);
            continue;
        };
        match record {
            JournalRecord::Begin { .. } => groups[index].1 = Some(record),
            JournalRecord::End { .. } => groups[index].2 = Some(record),
            JournalRecord::Sentinel { .. } => {}
        }
    }

    let mut compromises = Vec::new();
    for (_, begin, end) in groups {
        let Some(JournalRecord::End {
            event_id,
            status: JournalStatus::Error,
            error: Some(error),
            error_message,
            recovery: end_recovery,
            ..
        }) = end
        else {
            continue;
        };
        if error.code.as_deref() != Some("ECOMPROMISED") {
            continue;
        }
        let begin_data = begin.as_ref().and_then(|record| match record {
            JournalRecord::Begin {
                command,
                worktree,
                recovery,
                ..
            } => Some((command, worktree, recovery)),
            _ => None,
        });
        let recovery = end_recovery
            .as_ref()
            .or_else(|| begin_data.and_then(|(_, _, recovery)| recovery.as_ref()));
        let stream = recovery
            .and_then(|value| value.extra.get("stream"))
            .and_then(Value::as_str);
        let head = recovery
            .and_then(|value| value.extra.get("head"))
            .and_then(Value::as_str);
        let command = begin_data
            .map(|(command, _, _)| command.as_str())
            .unwrap_or_default();
        let worktree = begin_data.and_then(|(_, worktree, _)| worktree.clone());
        compromises.push(json!({
            "kind": "journal-lock-compromise",
            "eventId": event_id,
            "command": command,
            "worktree": worktree,
            "stream": stream,
            "head": head,
            "message": error_message.unwrap_or_else(|| "Unable to update lock within the stale threshold".to_owned()),
            "errorName": error.name.unwrap_or_default(),
            "errorCode": error.code.unwrap_or_default(),
            "action": format!("inspect with sd journal {event_id}; do not delete .lock while another sd process may be active"),
        }));
    }
    Ok(compromises)
}

fn continue_record(
    groups: &mut [(String, Option<JournalRecord>, Option<JournalRecord>)],
    record: JournalRecord,
) {
    let index = groups.len() - 1;
    match record {
        JournalRecord::Begin { .. } => groups[index].1 = Some(record),
        JournalRecord::End { .. } => groups[index].2 = Some(record),
        JournalRecord::Sentinel { .. } => {}
    }
}

fn export_state(repo_root: &Path, output: &Path) -> Result<Value, RecoveryError> {
    let _sample = crate::perf::sample("recovery:export");
    let (repository, paths, worktree, worktree_root) = workspace_context(repo_root)?;
    let workspace_root = paths.root().to_path_buf();
    let main_repo_root = workspace_root.parent().ok_or_else(|| {
        RecoveryError::Failed("soda: workspace directory has no parent".to_owned())
    })?;
    let main_repo_root =
        std::path::absolute(main_repo_root).map_err(|error| failed_read(main_repo_root, error))?;
    let home = crate::config::platform_home_dir()
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    let mut sidequests = crate::sidequest_registry::read_global_sidequests(&home)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    let mut scoped = BTreeMap::new();
    for (name, entry) in sidequests.sidequests {
        let root = std::path::absolute(&entry.repo_root)
            .map_err(|error| failed_read(Path::new(&entry.repo_root), error))?;
        if root == main_repo_root {
            scoped.insert(name, entry);
        }
    }
    sidequests.sidequests = scoped;
    let sidequest_count = sidequests.sidequests.len();
    let workspace_entries = workspace_files(&workspace_root)?;
    let worktree_entries = pending_worktree_files(&paths, &worktree, &worktree_root)?;
    let info = repository.info();
    let manifest = json!({
        "kind": "soda-state-export",
        "version": 1,
        "exportedAt": export_timestamp(),
        "repoRoot": main_repo_root,
        "worktree": worktree,
        "head": info.head,
        "ref": info.head_name,
        "workspaceFiles": workspace_entries.len(),
        "worktreeFiles": worktree_entries.len(),
        "sidequests": sidequest_count,
    });

    let mut entries = Vec::with_capacity(2 + workspace_entries.len() + worktree_entries.len());
    entries.push((
        "manifest.json".to_owned(),
        serde_json::to_vec_pretty(&manifest)
            .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?,
        false,
    ));
    entries.push((
        "sidequests.json".to_owned(),
        serde_json::to_vec_pretty(&sidequests)
            .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?,
        false,
    ));
    for (name, source) in workspace_entries {
        entries.push((format!("workspace/{name}"), read_file(&source)?, true));
    }
    for (name, source) in worktree_entries {
        entries.push((format!("worktree/{name}"), read_file(&source)?, true));
    }
    write_archive(output, &entries)?;

    Ok(json!({
        "file": output,
        "workspaceFiles": workspace_entries_count(output, &entries, "workspace/"),
        "sidequests": sidequest_count,
    }))
}

fn workspace_files(root: &Path) -> Result<Vec<(String, PathBuf)>, RecoveryError> {
    let mut files = Vec::new();
    if root.exists() {
        walk_workspace(root, root, &mut files)?;
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(files)
}

fn walk_workspace(
    root: &Path,
    directory: &Path,
    files: &mut Vec<(String, PathBuf)>,
) -> Result<(), RecoveryError> {
    let entries = fs::read_dir(directory).map_err(|error| failed_read(directory, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| failed_read(directory, error))?;
        if entry.file_name() == "journal" {
            continue;
        }
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| failed_read(&path, error))?;
        if file_type.is_dir() {
            walk_workspace(root, &path, files)?;
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
            files.push((path_to_archive_name(relative), path));
        }
    }
    Ok(())
}

fn pending_worktree_files(
    paths: &WorkspacePaths,
    worktree: &str,
    repo_root: &Path,
) -> Result<Vec<(String, PathBuf)>, RecoveryError> {
    let pending_path = paths.pending_path(worktree);
    let pending = sidecar::read_pending(
        &pending_path,
        default_pending_state("1970-01-01T00:00:00.000Z"),
    )
    .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    let mut files = Vec::new();
    for changelist in pending.0.changelists.values() {
        for file in &changelist.files {
            if file.action == "delete" {
                continue;
            }
            let source = PathBuf::from(&file.workspace_path);
            let source = if source.is_absolute() {
                source
            } else {
                repo_root.join(source)
            };
            if !source.exists() {
                continue;
            }
            let Ok(relative) = source.strip_prefix(repo_root) else {
                continue;
            };
            if relative
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
            {
                continue;
            }
            files.push((path_to_archive_name(relative), source));
        }
    }
    Ok(files)
}

fn write_archive(output: &Path, entries: &[(String, Vec<u8>, bool)]) -> Result<(), RecoveryError> {
    let _sample = crate::perf::sample("archive:write");
    let file = File::create(output).map_err(|error| failed_write(output, error))?;
    let mut archive = ZipWriter::new(file);
    for (name, data, compress) in entries {
        let method = if *compress || data.len() > 64 {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        let options = SimpleFileOptions::default().compression_method(method);
        archive.start_file(name, options).map_err(|error| {
            RecoveryError::Failed(format!("soda: cannot write {name}: {error}"))
        })?;
        archive.write_all(data).map_err(|error| {
            RecoveryError::Failed(format!("soda: cannot write {name}: {error}"))
        })?;
    }
    let file = archive.finish().map_err(|error| {
        RecoveryError::Failed(format!("soda: cannot write {}: {error}", output.display()))
    })?;
    file.sync_all()
        .map_err(|error| failed_write(output, error))?;
    Ok(())
}

fn failed_git(error: GitRepositoryError) -> RecoveryError {
    RecoveryError::Failed(error.to_string())
}

pub(crate) fn backup_force_pull(
    context: &crate::workspace_init::WorkspaceContext,
    id: &str,
    head_ref: &str,
    stash_ref: &str,
    replacement: Oid,
) -> Result<PathBuf, RecoveryError> {
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let directory = paths.root().join("recovery").join("force-pull");
    fs::create_dir_all(&directory).map_err(|error| failed_write(&directory, error))?;
    let output = directory.join(format!("{id}.zip"));
    let manifest = json!({
        "kind": "soda-force-pull",
        "version": 1,
        "repoRoot": context.repo_root,
        "worktree": context.worktree,
        "stream": crate::stream::current_stream_name(context, &export_timestamp())
            .map_err(|error| RecoveryError::Failed(error.to_string()))?,
        "headRef": head_ref,
        "stashRef": stash_ref,
        "replacementTip": replacement.to_string(),
        "stashMessage": format!("sd pull -f backup {id}"),
        "hadChanges": context.repository.worktree_status().map_err(failed_git)?
            .iter().any(|entry| !entry.ignored),
    });
    let mut entries = vec![(
        "manifest.json".to_owned(),
        serde_json::to_vec_pretty(&manifest)
            .map_err(|error| RecoveryError::Failed(error.to_string()))?,
        false,
    )];
    for path in [
        context.store.pending_path(),
        paths.streams_path(),
        paths.state_path(&context.worktree),
    ] {
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(failed_read(&path, error)),
        };
        let relative = path.strip_prefix(paths.root()).map_err(|error| {
            RecoveryError::Failed(format!("cannot locate force-pull metadata: {error}"))
        })?;
        entries.push((
            format!("workspace/{}", path_to_archive_name(relative)),
            bytes,
            true,
        ));
    }
    write_archive(&output, &entries)?;
    Ok(output)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StateExportManifest {
    kind: String,
    version: u64,
    #[serde(rename = "exportedAt")]
    _exported_at: String,
    #[serde(rename = "repoRoot")]
    _repo_root: PathBuf,
    worktree: String,
    #[serde(default, rename = "head")]
    _head: Option<String>,
    #[serde(default, rename = "ref")]
    _reference: Option<String>,
    #[serde(rename = "workspaceFiles")]
    _workspace_files: usize,
    #[serde(rename = "worktreeFiles")]
    _worktree_files: usize,
    #[serde(rename = "sidequests")]
    _sidequests: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ForcePullManifest {
    kind: String,
    version: u64,
    #[serde(rename = "repoRoot")]
    repo_root: PathBuf,
    worktree: String,
    stream: String,
    #[serde(rename = "headRef")]
    head_ref: String,
    #[serde(rename = "stashRef")]
    stash_ref: String,
    #[serde(rename = "replacementTip")]
    replacement_tip: String,
    #[serde(rename = "stashMessage")]
    stash_message: String,
    #[serde(rename = "hadChanges")]
    had_changes: bool,
}

enum RecoveryManifest {
    StateExport(StateExportManifest),
    ForcePull(ForcePullManifest),
}

#[derive(Deserialize)]
struct RecoveryManifestHeader {
    kind: Option<String>,
}

fn decode_recovery_manifest(bytes: &[u8]) -> Result<RecoveryManifest, RecoveryError> {
    crate::sidecar::reject_duplicate_json_keys_slice(bytes)
        .map_err(|error| RecoveryError::Failed(format!("invalid recovery manifest: {error}")))?;
    let header: RecoveryManifestHeader = serde_json::from_slice(bytes)
        .map_err(|error| RecoveryError::Failed(format!("invalid recovery manifest: {error}")))?;
    let kind = header
        .kind
        .ok_or_else(|| RecoveryError::Failed("recovery manifest is missing kind".to_owned()))?;
    match kind.as_str() {
        "soda-state-export" => {
            let manifest: StateExportManifest = serde_json::from_slice(bytes).map_err(|error| {
                RecoveryError::Failed(format!("invalid state-export recovery manifest: {error}"))
            })?;
            if manifest.version != 1 {
                return Err(RecoveryError::Failed(format!(
                    "unsupported state-export recovery manifest version {}",
                    manifest.version
                )));
            }
            if manifest.worktree.trim().is_empty() {
                return Err(RecoveryError::Failed(
                    "state-export recovery manifest is missing worktree".to_owned(),
                ));
            }
            let _ = &manifest.kind;
            Ok(RecoveryManifest::StateExport(manifest))
        }
        "soda-force-pull" => {
            let manifest: ForcePullManifest = serde_json::from_slice(bytes).map_err(|error| {
                RecoveryError::Failed(format!("invalid force-pull recovery manifest: {error}"))
            })?;
            if manifest.version != 1 {
                return Err(RecoveryError::Failed(
                    "unsupported force-pull backup version".to_owned(),
                ));
            }
            let _ = &manifest.kind;
            Ok(RecoveryManifest::ForcePull(manifest))
        }
        other => Err(RecoveryError::Failed(format!(
            "unsupported recovery manifest kind '{other}'"
        ))),
    }
}

struct PreparedForcePull {
    context: crate::workspace_init::WorkspaceContext,
    reference: String,
    current: Oid,
    head: Oid,
    stash: Option<Oid>,
}

fn preflight_force_pull(
    repo_root: &Path,
    manifest: &ForcePullManifest,
) -> Result<PreparedForcePull, RecoveryError> {
    if manifest.version != 1 {
        return Err(RecoveryError::Failed(
            "unsupported force-pull backup version".to_owned(),
        ));
    }
    let timestamp = export_timestamp();
    let context =
        crate::workspace_init::cli_workspace_for_transaction_recovery(repo_root, timestamp.clone())
            .map_err(|error| RecoveryError::Failed(error.to_string()))?;
    if manifest.repo_root != context.repo_root || manifest.worktree != context.worktree {
        return Err(RecoveryError::Failed(
            "force-pull backup belongs to a different repository or worktree".to_owned(),
        ));
    }
    let repository = &context.repository;
    if manifest.stream
        != crate::stream::current_stream_name(&context, &timestamp)
            .map_err(|error| RecoveryError::Failed(error.to_string()))?
    {
        return Err(RecoveryError::Failed(
            "switch to the backed-up stream before importing a force-pull backup".to_owned(),
        ));
    }
    let pending = context
        .store
        .read(timestamp.clone())
        .map_err(|error| RecoveryError::Failed(error.to_string()))?;
    if pending
        .changelists
        .values()
        .any(|entry| !entry.files.is_empty())
        || repository
            .worktree_status()
            .map_err(failed_git)?
            .iter()
            .any(|entry| !entry.ignored)
    {
        return Err(RecoveryError::Failed(
            "save current local changes before importing a force-pull backup".to_owned(),
        ));
    }
    let head = repository
        .resolve_reference(&manifest.head_ref)
        .map_err(failed_git)?
        .target
        .ok_or_else(|| RecoveryError::Failed("invalid recovery head".to_owned()))?;
    let stash = match repository.resolve_reference(&manifest.stash_ref) {
        Ok(reference) => reference.target,
        Err(GitRepositoryError::Reference(details)) if details.code == "NotFound" => repository
            .find_recovery_stash(&manifest.stash_message)
            .map_err(failed_git)?,
        Err(error) => return Err(failed_git(error)),
    };
    if manifest.had_changes && stash.is_none() {
        return Err(RecoveryError::Failed(
            "force-pull recovery stash is missing; keep the backup and inspect refs/stash"
                .to_owned(),
        ));
    }
    let target = crate::stream::submit_target(&context, &timestamp)
        .map_err(|error| RecoveryError::Failed(error.to_string()))?;
    let current = repository.head_commit().map_err(failed_git)?;
    let replacement = Oid::from_str(&manifest.replacement_tip)
        .map_err(|error| RecoveryError::Failed(format!("invalid replacement tip: {error}")))?;
    if current != head && current != replacement {
        return Err(RecoveryError::Failed(
            "save later commits before importing this force-pull backup".to_owned(),
        ));
    }
    Ok(PreparedForcePull {
        context,
        reference: target.reference,
        current,
        head,
        stash,
    })
}

fn apply_force_pull(prepared: PreparedForcePull) -> Result<(), RecoveryError> {
    let repository = &prepared.context.repository;
    repository
        .checkout_reference_cas(
            &prepared.reference,
            prepared.current,
            prepared.head,
            repository.info().head_name.is_some(),
        )
        .map_err(failed_git)?;
    if let Some(stash) = prepared.stash {
        repository.apply_recovery_stash(stash).map_err(failed_git)?;
    }
    Ok(())
}

enum PlannedImportWrite {
    RawFile { destination: PathBuf, data: Vec<u8> },
    MergedStreams { destination: PathBuf, value: Value },
}

fn import_state(repo_root: &Path, input: &Path) -> Result<Value, RecoveryError> {
    let _sample = crate::perf::sample("archive:read");
    if !input.is_file() {
        return Err(RecoveryError::Invalid(format!(
            "soda: recovery import archive {} does not exist.",
            input.display()
        )));
    }
    let file = File::open(input).map_err(|error| failed_read(input, error))?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        RecoveryError::Failed(format!("soda: cannot open {}: {error}", input.display()))
    })?;
    let mut entries = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            RecoveryError::Failed(format!("soda: cannot read archive: {error}"))
        })?;
        let name = entry.name().to_owned();
        if name.ends_with('/') {
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).map_err(|error| {
            RecoveryError::Failed(format!("soda: cannot read archive entry {name}: {error}"))
        })?;
        entries.insert(name, data);
    }
    let manifest_bytes = entries.get("manifest.json").ok_or_else(|| {
        RecoveryError::Failed("soda: recovery archive is missing manifest.json.".to_owned())
    })?;
    let manifest = decode_recovery_manifest(manifest_bytes)?;
    let (_, paths, actual_worktree, actual_repo_root) = workspace_context(repo_root)?;

    let (force_pull_stream, prepared_force_pull) = match &manifest {
        RecoveryManifest::StateExport(state_manifest) => {
            if state_manifest.worktree != actual_worktree {
                return Err(RecoveryError::Failed(format!(
                    "soda: recovery archive targets worktree '{}', but current worktree is '{}'.",
                    state_manifest.worktree, actual_worktree
                )));
            }
            (None, None)
        }
        RecoveryManifest::ForcePull(force_manifest) => {
            let prepared = preflight_force_pull(repo_root, force_manifest)?;
            (Some(force_manifest.stream.as_str()), Some(prepared))
        }
    };

    // Preflight-validate every entry path and payload before touching HEAD or writing any file.
    let mut planned_writes = Vec::new();
    let mut workspace_files = 0usize;
    let mut worktree_files = 0usize;
    let mut parsed_sidequests = None;

    for (name, data) in &entries {
        if name == "manifest.json" {
            continue;
        }
        if name == "sidequests.json" {
            let text = std::str::from_utf8(data).map_err(|error| {
                RecoveryError::Failed(format!("soda: invalid sidequests.json: {error}"))
            })?;
            let imported = crate::sidequest_registry::parse_registry(input, text)
                .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
            parsed_sidequests = Some(imported);
            continue;
        }
        if let Some(relative) = name.strip_prefix("workspace/") {
            let relative = safe_archive_path(relative)?;
            let destination = paths.root().join(relative);
            if let Some(stream) = force_pull_stream {
                if destination == paths.streams_path() {
                    let saved: Value = serde_json::from_slice(data)
                        .map_err(|error| RecoveryError::Failed(error.to_string()))?;
                    let mut current: Value = serde_json::from_slice(
                        &fs::read(&destination)
                            .map_err(|error| failed_read(&destination, error))?,
                    )
                    .map_err(|error| RecoveryError::Failed(error.to_string()))?;
                    let saved_stream = saved
                        .get("streams")
                        .and_then(|streams| streams.get(stream))
                        .cloned()
                        .ok_or_else(|| {
                            RecoveryError::Failed(format!(
                                "force-pull backup streams.json is missing stream '{stream}'"
                            ))
                        })?;
                    current["streams"][stream] = saved_stream;
                    planned_writes.push(PlannedImportWrite::MergedStreams {
                        destination,
                        value: current,
                    });
                    workspace_files += 1;
                    continue;
                }
            }
            let data = if destination == paths.meta_path() {
                // The archive has no undo data, so the format of this repository stays.
                let mut metadata: Value = serde_json::from_slice(data)
                    .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
                metadata["version"] = crate::workspace_init::META_VERSION.into();
                serde_json::to_vec_pretty(&metadata)
                    .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?
            } else {
                data.clone()
            };
            planned_writes.push(PlannedImportWrite::RawFile { destination, data });
            workspace_files += 1;
        } else if let Some(relative) = name.strip_prefix("worktree/") {
            let relative = safe_archive_path(relative)?;
            let destination = actual_repo_root.join(relative);
            planned_writes.push(PlannedImportWrite::RawFile {
                destination,
                data: data.clone(),
            });
            worktree_files += 1;
        } else {
            return Err(RecoveryError::Failed(format!(
                "soda: unsupported recovery archive entry '{name}'."
            )));
        }
    }

    let force_pull = prepared_force_pull.is_some();
    if let Some(prepared) = prepared_force_pull {
        apply_force_pull(prepared)?;
    }

    for write in planned_writes {
        match write {
            PlannedImportWrite::RawFile { destination, data } => {
                write_imported_file(&destination, &data)?;
            }
            PlannedImportWrite::MergedStreams { destination, value } => {
                sidecar::write_json_atomic(&destination, &value)
                    .map_err(|error| RecoveryError::Failed(error.to_string()))?;
            }
        }
    }

    let sidequest_count = if let Some(mut imported) = parsed_sidequests {
        let count = imported.sidequests.len();
        if count > 0 {
            let main_repo_root = paths.root().parent().ok_or_else(|| {
                RecoveryError::Failed("soda: workspace directory has no parent".to_owned())
            })?;
            for entry in imported.sidequests.values_mut() {
                entry.repo_root = main_repo_root.to_string_lossy().into_owned();
            }
            let home = crate::config::platform_home_dir()
                .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
            crate::sidequest_registry::mutate_global_sidequests(&home, |registry| {
                registry.sidequests.extend(imported.sidequests);
            })
            .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
        }
        count
    } else {
        0
    };

    let mut result = json!({
        "workspaceFiles": workspace_files,
        "worktreeFiles": worktree_files,
        "sidequests": sidequest_count,
    });
    if force_pull {
        result["forcePullRecovered"] = json!(true);
    }
    Ok(result)
}

fn write_imported_file(path: &Path, data: &[u8]) -> Result<(), RecoveryError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| failed_write(parent, error))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("imported");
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
            Err(error) => return Err(failed_write(path, error)),
        }
    };
    if let Err(error) = file.write_all(data).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temp_path);
        return Err(failed_write(path, error));
    }
    drop(file);
    if let Err(error) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(failed_write(path, error));
    }
    Ok(())
}

fn safe_archive_path(relative: &str) -> Result<&str, RecoveryError> {
    if relative.is_empty()
        || relative.contains('\0')
        || relative.starts_with('/')
        || relative.starts_with('\\')
        || Path::new(relative).is_absolute()
        || relative.split('/').any(|part| part == ".." || part == ".")
        || relative.split('\\').any(|part| part == ".." || part == ".")
        || Path::new(relative)
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(RecoveryError::Failed(format!(
            "soda: unsafe state archive path {relative:?}."
        )));
    }
    Ok(relative)
}

fn fix(repo_root: &Path) -> Result<Value, RecoveryError> {
    let (repository, paths, worktree, _) = workspace_context(repo_root)?;
    let state_path = paths.state_path(&worktree);
    let fallback = WorkspaceState {
        version: STATE_VERSION,
        last_known_head: None,
        last_reconcile_at: None,
        stale_checkout: None,
    };
    let (state, _) = sidecar::read_state_strict(&state_path, fallback)
        .map_err(|error| RecoveryError::Failed(error.to_string()))?;
    let Some(marker) = state.stale_checkout.clone() else {
        return Ok(fix_result(&worktree, false, None));
    };
    let from = parse_oid("stale checkout from", &marker.from)?;
    let to = parse_oid("stale checkout to", &marker.to)?;
    let head = repository.info().head.as_deref().map(|value| {
        Oid::from_str(value)
            .map_err(|error| RecoveryError::Failed(format!("soda: invalid HEAD {value}: {error}")))
    });
    let head = head.transpose()?;
    if head != Some(to) {
        clear_stale_checkout(&state_path, state)?;
        return Ok(fix_result(&worktree, false, None));
    }

    let mismatches = repository
        .diff_commit_to_worktree(from)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    if !mismatches.is_empty() {
        let paths = mismatches
            .iter()
            .filter_map(|entry| entry.new_path.as_deref().or(entry.old_path.as_deref()))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        return Err(RecoveryError::Failed(format!(
            "soda: the origin worktree has uncommitted changes that predate a folded sidequest ({}).",
            paths.join(", ")
        )));
    }

    repository
        .reset_hard(to)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))?;
    clear_stale_checkout(&state_path, state)?;
    Ok(fix_result(&worktree, true, Some((marker.from, marker.to))))
}

fn clear_stale_checkout(state_path: &Path, mut state: WorkspaceState) -> Result<(), RecoveryError> {
    state.stale_checkout = None;
    sidecar::write_state(state_path, &state)
        .map_err(|error| RecoveryError::Failed(format!("soda: {error}")))
}

fn fix_result(worktree: &str, refreshed: bool, change: Option<(String, String)>) -> Value {
    let mut result = json!({
        "op": "fix",
        "worktree": worktree,
        "refreshed": refreshed,
        "action": if refreshed {
            "repaired stale checkout marker"
        } else {
            "no stale checkout marker"
        },
    });
    if let Some((from, to)) = change {
        result["from"] = Value::String(from);
        result["to"] = Value::String(to);
    }
    result
}

fn read_json(path: &Path) -> Result<Value, RecoveryError> {
    let text = fs::read_to_string(path).map_err(|error| failed_read(path, error))?;
    serde_json::from_str(&text).map_err(|error| {
        RecoveryError::Failed(format!("soda: could not parse {}: {error}", path.display()))
    })
}

fn required_string(value: &Value, field: &str, path: &Path) -> Result<String, RecoveryError> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            RecoveryError::Failed(format!(
                "soda: {} is missing string field {field}.",
                path.display()
            ))
        })
}

fn required_u64(value: &Value, field: &str, path: &Path) -> Result<u64, RecoveryError> {
    value.get(field).and_then(Value::as_u64).ok_or_else(|| {
        RecoveryError::Failed(format!(
            "soda: {} is missing numeric field {field}.",
            path.display()
        ))
    })
}

fn read_file(path: &Path) -> Result<Vec<u8>, RecoveryError> {
    fs::read(path).map_err(|error| failed_read(path, error))
}

fn path_to_archive_name(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn parse_oid(label: &str, value: &str) -> Result<Oid, RecoveryError> {
    Oid::from_str(value)
        .map_err(|error| RecoveryError::Failed(format!("soda: invalid {label} {value}: {error}")))
}

fn export_timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    seconds.to_string()
}

fn workspace_entries_count(
    _output: &Path,
    entries: &[(String, Vec<u8>, bool)],
    prefix: &str,
) -> usize {
    entries
        .iter()
        .filter(|(name, _, _)| name.starts_with(prefix))
        .count()
}

fn failed_read(path: &Path, error: std::io::Error) -> RecoveryError {
    RecoveryError::Failed(format!("soda: could not read {}: {error}", path.display()))
}

fn failed_write(path: &Path, error: std::io::Error) -> RecoveryError {
    RecoveryError::Failed(format!("soda: could not write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Required, RequiredErr};
    use git2::{Repository, Signature};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn test_repository(name: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("system clock is before Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("soda-rs-recovery-{name}-{unique}-{id}"));
        fs::create_dir_all(&root).required("create recovery test root");
        let repository = Repository::init(&root).required("initialize recovery test repository");
        fs::write(root.join("tracked.txt"), b"tracked\n").required("write recovery test file");
        let mut index = repository.index().required("read recovery test index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage recovery test file");
        let tree_id = index.write_tree().required("write recovery test tree");
        index.write().required("persist recovery test index");
        let tree = repository
            .find_tree(tree_id)
            .required("find recovery test tree");
        let signature = Signature::now("Soda Recovery Test", "soda-recovery@example.invalid")
            .required("create recovery test signature");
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
                "recovery test commit",
                &tree,
                &parents,
            )
            .required("create recovery test commit");
        drop(parents);
        drop(parent);
        drop(tree);
        drop(repository);
        crate::workspace_init::initialize_workspace(&root, "recovery-test")
            .required("initialize recovery workspace");
        root
    }

    fn remove_repository(root: &Path) {
        fs::remove_dir_all(root).required("remove recovery test repository");
    }

    #[test]
    fn recovery_scan_default_initialized_repo() {
        let root = test_repository("scan");
        let result = run(&[], &root).required("default recovery scan should succeed");
        assert_eq!(result["sidequests"], json!([]));
        assert_eq!(result["shelves"], json!([]));
        assert_eq!(result["carryJournals"], json!([]));
        assert_eq!(result["staleCheckouts"], json!([]));
        assert_eq!(result["lockCompromises"], json!([]));
        assert_eq!(result["unsubmits"], json!([]));
        assert_eq!(result["count"], 0);
        remove_repository(&root);
    }

    #[test]
    fn recovery_unknown_operation_is_invalid() {
        let args = vec!["repair".to_owned()];
        let error = run(&args, Path::new(".")).required_err("unknown recovery operation must fail");
        match error {
            RecoveryError::Invalid(message) => {
                assert!(message.contains("unknown recovery operation"));
                assert!(message.contains("Use one of: export, import, scan, fix, shelve."));
            }
            RecoveryError::Failed(message) => panic!("wrong recovery error: {message}"),
        }
    }

    #[test]
    fn recovery_fix_with_no_marker() {
        let root = test_repository("fix-empty");
        let args = vec!["fix".to_owned()];
        let result = run(&args, &root).required("recovery fix without marker should succeed");
        assert_eq!(
            result,
            json!({
                "op": "fix",
                "worktree": "main",
                "refreshed": false,
                "action": "no stale checkout marker",
            })
        );
        remove_repository(&root);
    }

    #[test]
    fn recovery_export_import_round_trip() {
        let source = test_repository("export");
        let destination = test_repository("import");
        fs::write(source.join("relative.txt"), b"exact relative root bytes")
            .required("write relative recovery pending payload");
        let context = crate::workspace_init::cli_workspace(&source, "recovery-export")
            .required("open relative recovery pending workspace");
        context
            .store
            .open_file(
                "default",
                crate::sidecar::OpenedFile {
                    workspace_path: "relative.txt".to_owned(),
                    depot_path: "//depot/relative.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "recovery-export".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "recovery-export",
            )
            .required("open relative recovery pending payload");
        let archive = source.join("recovery-state.zip");
        let export_args = vec![
            "export".to_owned(),
            "-o".to_owned(),
            archive.to_string_lossy().into_owned(),
        ];
        let exported = run(&export_args, &source).required("recovery export should succeed");
        assert_eq!(exported["file"], json!(archive));
        assert!(archive.is_file());
        let archive_file = File::open(&archive).required("open relative recovery export archive");
        let mut archive_reader =
            ZipArchive::new(archive_file).required("read relative recovery export archive");
        let mut payload = archive_reader
            .by_name("worktree/relative.txt")
            .required("find relative recovery pending payload");
        let mut bytes = Vec::new();
        payload
            .read_to_end(&mut bytes)
            .required("read relative recovery pending payload");
        assert_eq!(bytes, b"exact relative root bytes");

        let import_args = vec![
            "import".to_owned(),
            "-i".to_owned(),
            archive.to_string_lossy().into_owned(),
        ];
        let imported = run(&import_args, &destination).required("recovery import should succeed");
        assert!(imported["workspaceFiles"].as_u64().unwrap_or_default() > 0);
        assert_eq!(imported["sidequests"], 0);

        remove_repository(&source);
        remove_repository(&destination);
    }

    #[test]
    fn recovery_import_rejects_malformed_later_entry_and_wrong_worktree_without_mutating_disk() {
        let dest = test_repository("import-preflight");
        let paths = WorkspacePaths::from_repo_root(&dest);
        sidecar::write_pending(
            &paths.pending_path("main"),
            &default_pending_state("import-preflight"),
        )
        .required("seed pending before import");
        let tracked_before = fs::read(dest.join("tracked.txt")).required("read tracked before");
        let pending_before = fs::read(paths.pending_path("main")).required("read pending before");

        // Case 1: valid earlier worktree + workspace entries followed by a malformed later path.
        let malformed_archive = dest.join("malformed-later.zip");
        let valid_manifest = serde_json::to_vec_pretty(&json!({
            "kind": "soda-state-export",
            "version": 1,
            "exportedAt": "1",
            "repoRoot": dest,
            "worktree": "main",
            "head": null,
            "ref": "refs/heads/main",
            "workspaceFiles": 1,
            "worktreeFiles": 1,
            "sidequests": 0,
        }))
        .required("serialize valid manifest");
        write_archive(
            &malformed_archive,
            &[
                ("manifest.json".to_owned(), valid_manifest, false),
                (
                    "worktree/tracked.txt".to_owned(),
                    b"corrupted by partial import\n".to_vec(),
                    true,
                ),
                (
                    "workspace/worktrees/main/pending.json".to_owned(),
                    b"{\"mutated\":true}\n".to_vec(),
                    true,
                ),
                (
                    "worktree/../escape.txt".to_owned(),
                    b"escape payload\n".to_vec(),
                    true,
                ),
            ],
        )
        .required("write malformed-later archive");

        let import_malformed = vec![
            "import".to_owned(),
            "-i".to_owned(),
            malformed_archive.to_string_lossy().into_owned(),
        ];
        let error = run(&import_malformed, &dest)
            .required_err("archive with malformed later entry must fail");
        assert!(matches!(error, RecoveryError::Failed(_)));
        assert_eq!(
            fs::read(dest.join("tracked.txt")).required("read tracked after malformed import"),
            tracked_before,
            "malformed later entry must not leave partial worktree writes on disk"
        );
        assert_eq!(
            fs::read(paths.pending_path("main")).required("read pending after malformed import"),
            pending_before,
            "malformed later entry must not leave partial workspace writes on disk"
        );

        // Case 2: archive exported from a different worktree must be rejected before writing.
        let wrong_worktree_archive = dest.join("wrong-worktree.zip");
        let wrong_manifest = serde_json::to_vec_pretty(&json!({
            "kind": "soda-state-export",
            "version": 1,
            "exportedAt": "1",
            "repoRoot": dest,
            "worktree": "sidequest-other",
            "head": null,
            "ref": "refs/heads/sidequest-other",
            "workspaceFiles": 0,
            "worktreeFiles": 1,
            "sidequests": 0,
        }))
        .required("serialize wrong-worktree manifest");
        write_archive(
            &wrong_worktree_archive,
            &[
                ("manifest.json".to_owned(), wrong_manifest, false),
                (
                    "worktree/tracked.txt".to_owned(),
                    b"wrong worktree overwrite\n".to_vec(),
                    true,
                ),
            ],
        )
        .required("write wrong-worktree archive");

        let import_wrong = vec![
            "import".to_owned(),
            "-i".to_owned(),
            wrong_worktree_archive.to_string_lossy().into_owned(),
        ];
        let error = run(&import_wrong, &dest)
            .required_err("archive targeting a different worktree must fail");
        assert!(matches!(error, RecoveryError::Failed(_)));
        assert_eq!(
            fs::read(dest.join("tracked.txt")).required("read tracked after wrong-worktree import"),
            tracked_before
        );
        assert_eq!(
            fs::read(paths.pending_path("main"))
                .required("read pending after wrong-worktree import"),
            pending_before
        );

        remove_repository(&dest);
    }

    #[test]
    fn decode_recovery_manifest_rejects_duplicate_json_keys() {
        let duplicate_kind = br#"{
            "kind": "soda-force-pull",
            "kind": "soda-state-export",
            "version": 1,
            "exportedAt": "1",
            "repoRoot": "C:/repo",
            "worktree": "main",
            "head": null,
            "ref": "refs/heads/main",
            "workspaceFiles": 0,
            "worktreeFiles": 0,
            "sidequests": 0
        }"#;
        assert!(
            super::decode_recovery_manifest(duplicate_kind).is_err(),
            "duplicate manifest keys must be rejected"
        );
    }
}

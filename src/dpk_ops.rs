use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{ObjectType, Oid};
use serde_json::{json, Value};

use crate::dpk::{
    read_archive, write_archive, DpkAction, DpkArchive, DpkFileType, DpkManifest, DpkRecord,
};
use crate::dpk_transform::read_diff_bundle;
use crate::git_engine::{rel_repo_path, staged_index_detail, GitFileMode, GitRepository};
use crate::path_policy::resolve_filesystem_artifact_path;
use crate::sidecar::{OpenedFile, PendingChangelist, PendingState};
use crate::workspace::{
    classify_workspace_file, find_opened_file, normalize_workspace_path, validate_changelist_name,
    WorkspaceFileType, DEFAULT_CHANGELIST,
};
use crate::workspace_init::{cli_workspace, read_repo_meta, WorkspaceContext};
use crate::workspace_store::WorkspaceStoreError;

#[derive(Debug)]
pub enum DpkOpsError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for DpkOpsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

#[derive(Debug)]
struct PackOptions {
    changelist: Option<String>,
    sidequest: Option<String>,
    from_diff: Option<PathBuf>,
    output: Option<PathBuf>,
    inspect: Option<PathBuf>,
    verify: Option<PathBuf>,
}

#[derive(Debug)]
struct ApplyOptions {
    archive: PathBuf,
    force: bool,
    dry_run: bool,
    changelist: Option<String>,
    description: Option<String>,
}

#[derive(Debug)]
struct MaterializeOptions {
    operand: String,
    changelist: Option<String>,
    record: Option<u32>,
}

#[derive(Debug)]
struct ApplyStep {
    rel_path: String,
    absolute_path: PathBuf,
    action: DpkAction,
    file_type: DpkFileType,
    content: Option<Vec<u8>>,
}

pub fn run(
    command: &str,
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, DpkOpsError> {
    match command {
        "pack" => run_pack(args, repo_root, journal_event_id),
        "apply" => run_apply(args, repo_root),
        "materialize" => run_materialize(args, repo_root),
        _ => Err(DpkOpsError::Invalid(format!(
            "unsupported DPK command '{command}'"
        ))),
    }
}

fn run_pack(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, DpkOpsError> {
    let options = parse_pack_options(args)?;
    if options.inspect.is_none() && options.verify.is_none() {
        crate::snapshot::assert_native_ownership_before_context(repo_root)
            .map_err(DpkOpsError::Failed)?;
    }
    if let Some(sidequest) = options.sidequest.as_deref() {
        let output = options.output.as_deref().ok_or_else(|| {
            DpkOpsError::Invalid("pack -s requires -o <external-file.dpk>".to_owned())
        })?;
        return crate::dpk_sidequest::run(repo_root, sidequest, output);
    }
    if options.inspect.is_some() || options.verify.is_some() {
        if options.inspect.is_some() && options.verify.is_some()
            || options.changelist.is_some()
            || options.from_diff.is_some()
            || options.output.is_some()
        {
            return Err(DpkOpsError::Invalid(
                "Usage: pack -i <file.dpk> | pack -v <file.dpk>".to_owned(),
            ));
        }
        return inspect_or_verify_pack(&options, repo_root);
    }

    if let Some(bundle) = options.from_diff.as_deref() {
        return run_pack_from_diff(
            bundle,
            options.output.as_deref(),
            repo_root,
            journal_event_id,
        );
    }

    let timestamp = timestamp_now()?;
    let context = workspace_context(repo_root, &timestamp)?;
    crate::locks::run_guarded(
        context.store.lock_path(),
        crate::locks::LockOptions::default(),
        || {
    let pending = context
        .store
        .read(timestamp.clone())
        .map_err(store_failed)?;
    crate::snapshot::assert_native_ownership_supported(&pending)
        .map_err(DpkOpsError::Failed)?;
    let requested = options
        .changelist
        .as_deref()
        .map(|operand| operand.trim_matches(crate::review_file_navigation::is_ecmascript_whitespace))
        .filter(|operand| !operand.is_empty());
    let inferred = requested.is_none();
    let (changelist, description, mut records) = match requested {
        Some(operand)
            if operand != DEFAULT_CHANGELIST
                && !pending.changelists.contains_key(operand) =>
        {
            submitted_pack(&context, operand)?
        }
        _ => {
    let changelist = select_pack_changelist(&pending, requested)?;
    assert_pending_serializable(&context, &pending, &changelist, "pack")
        .map_err(DpkOpsError::Failed)?;
    let changelist_state = pending
        .changelists
        .get(&changelist)
        .ok_or_else(|| DpkOpsError::Invalid(format!("changelist {changelist} is unknown")))?;

    let mut records = Vec::new();
    for file in &changelist_state.files {
        records.extend(pack_records(&context, &pending, &changelist, file)?);
    }
    if records.is_empty() {
        return Err(DpkOpsError::Invalid(format!(
            "changelist {changelist} has no opened files"
        )));
    }
    records.sort_by(|left, right| left.depot_path.cmp(&right.depot_path));
    (changelist, changelist_state.description.clone(), records)
        }
    };
    for (sequence, record) in records.iter_mut().enumerate() {
        record.seqno = u32::try_from(sequence).map_err(|_| {
            DpkOpsError::Invalid("changelist sequence number exceeds u32::MAX".to_owned())
        })?;
    }

    let mut manifest = DpkManifest::new(
        "soda-native",
        "soda",
        "native",
        unix_timestamp_now()?,
        description.lines().map(str::to_owned).collect(),
        records.clone(),
    );
    manifest.provenance = pack_provenance(&context, &timestamp, journal_event_id)?;
    let output = options.output.unwrap_or_else(|| {
        resolve_filesystem_artifact_path(repo_root, Path::new(&format!("{changelist}.dpk")))
    });
    write_archive(&output, &manifest).map_err(|error| DpkOpsError::Failed(error.to_string()))?;

    Ok(json!([{
        "cl": changelist,
        "file": output.to_string_lossy(),
        "fileCount": records.len(),
        "paths": records.iter().map(|record| depot_to_repo_path(&record.depot_path).unwrap_or_default()).collect::<Vec<_>>(),
        "inferred": inferred
    }]))
        },
    )
    .map_err(|error| match error {
        crate::locks::GuardedError::Operation(error) => error,
        error => DpkOpsError::Failed(error.to_string()),
    })
}

fn submitted_pack(
    context: &WorkspaceContext,
    operand: &str,
) -> Result<(String, String, Vec<DpkRecord>), DpkOpsError> {
    use crate::git_engine::GitRepositoryError;

    let commit = context
        .repository
        .resolve_commitish(operand)
        .map_err(|error| {
            let unknown = match &error {
                GitRepositoryError::Reference(details) => matches!(
                    details.code.as_str(),
                    "NotFound" | "Ambiguous" | "InvalidSpec" | "Peel" | "UnbornBranch"
                ),
                GitRepositoryError::InvalidInput(details) => {
                    matches!(
                        details.code.as_str(),
                        "InvalidCommitish" | "UnknownCommitish"
                    )
                }
                _ => false,
            };
            if unknown {
                DpkOpsError::Invalid(format!("Change {operand} unknown."))
            } else {
                git_failed(error)
            }
        })?;
    let parents = context
        .repository
        .commit_parents(commit)
        .map_err(git_failed)?;
    let parent = match parents.as_slice() {
        [parent] => *parent,
        [] => {
            return Err(DpkOpsError::Invalid(format!(
                "cannot pack initial commit {commit} (no parent)."
            )))
        }
        _ => {
            return Err(DpkOpsError::Invalid(format!(
                "cannot pack merge commit {commit} (has {} parents).",
                parents.len()
            )))
        }
    };
    let mut records = Vec::new();
    for entry in context
        .repository
        .diff_commits(parent, commit)
        .map_err(git_failed)?
    {
        let action = match entry.status {
            git2::Delta::Added => DpkAction::Add,
            git2::Delta::Modified => DpkAction::Edit,
            git2::Delta::Deleted => DpkAction::Delete,
            status => {
                return Err(DpkOpsError::Invalid(format!(
                    "unsupported submitted diff status {status:?}"
                )))
            }
        };
        let path = entry
            .new_path
            .as_deref()
            .or(entry.old_path.as_deref())
            .ok_or_else(|| DpkOpsError::Failed("submitted diff has no path".to_owned()))?;
        let depot_path = validate_depot_path(&format!("//depot/{path}"))?;
        let mut orig = entry
            .old_oid
            .map(|oid| context.repository.read_blob(oid).map_err(git_failed))
            .transpose()?;
        let changed = entry
            .new_oid
            .map(|oid| context.repository.read_blob(oid).map_err(git_failed))
            .transpose()?;
        let probe = changed
            .as_deref()
            .or(orig.as_deref())
            .ok_or_else(|| DpkOpsError::Failed(format!("{path} submitted diff has no blob")))?;
        let file_type = committed_file_type(probe);
        let base_rev = if matches!(action, DpkAction::Add) {
            0
        } else {
            1
        };
        if matches!(action, DpkAction::Delete) && matches!(file_type, DpkFileType::Binary) {
            orig = None;
        }
        records.push(DpkRecord::new(
            0,
            action,
            file_type,
            depot_path.clone(),
            base_rev,
            depot_path,
            orig,
            changed,
            None,
        ));
    }
    if records.is_empty() {
        return Err(DpkOpsError::Invalid(format!(
            "changelist {commit} has no files; nothing to pack."
        )));
    }
    let collator = crate::review_file_navigation::task_collator()
        .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
    records.sort_by(|left, right| collator.compare(&left.depot_path, &right.depot_path));
    // Only the selected commit supplies the description, not its ancestors.
    let selected = context
        .repository
        .list_commits(Some(commit), 1)
        .map_err(git_failed)?
        .into_iter()
        .next()
        .ok_or_else(|| DpkOpsError::Failed(format!("could not read submitted commit {commit}")))?;
    Ok((
        commit.to_string(),
        selected.message.trim_end_matches('\n').to_owned(),
        records,
    ))
}

fn committed_file_type(bytes: &[u8]) -> DpkFileType {
    // The submitted DPK contract probes 8192 bytes for NUL, not UTF-8 validity.
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        DpkFileType::Binary
    } else {
        DpkFileType::Text
    }
}

pub(crate) fn assert_pending_serializable(
    context: &WorkspaceContext,
    pending: &PendingState,
    changelist: &str,
    operation: &str,
) -> Result<(), String> {
    crate::snapshot::assert_native_ownership_supported(pending)?;
    let paths = crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root());
    if crate::conflicts::read_carry_journal(&paths.carry_journal_path(&context.worktree))
        .map_err(|error| error.to_string())?
        .is_some()
    {
        return Err(format!(
            "cannot {operation} while carried-worktree recovery is incomplete"
        ));
    }
    let selected = pending
        .changelists
        .get(changelist)
        .ok_or_else(|| format!("changelist '{changelist}' does not exist"))?
        .files
        .iter()
        .map(|file| crate::conflicts::depot_to_repo_relative(&file.depot_path))
        .collect::<BTreeSet<_>>();
    let conflicts =
        crate::conflicts::read_carried_conflicts(&paths.conflicts_path(&context.worktree))
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|conflict| selected.contains(&conflict.path))
            .map(|conflict| conflict.path)
            .collect::<BTreeSet<_>>();
    if !conflicts.is_empty() {
        return Err(format!(
            "cannot {operation} change {changelist}; unresolved carried conflict in {}.",
            conflicts.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(())
}

fn run_pack_from_diff(
    bundle_path: &Path,
    requested_output: Option<&Path>,
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, DpkOpsError> {
    let bundle_path = resolve_filesystem_artifact_path(repo_root, bundle_path);
    let bundle =
        read_diff_bundle(&bundle_path).map_err(|error| DpkOpsError::Invalid(error.to_string()))?;
    if bundle.records.is_empty() {
        return Err(DpkOpsError::Invalid(
            "diff bundle contains no packable records".to_owned(),
        ));
    }

    let timestamp = timestamp_now()?;
    let context = workspace_context(repo_root, &timestamp)?;
    let mut records = bundle.records;
    for (sequence, record) in records.iter_mut().enumerate() {
        record.seqno = u32::try_from(sequence).map_err(|_| {
            DpkOpsError::Invalid("diff bundle sequence number exceeds u32::MAX".to_owned())
        })?;
    }

    let descriptions = bundle
        .description
        .map(|description| description.lines().map(str::to_owned).collect())
        .unwrap_or_default();
    let mut manifest = DpkManifest::new(
        "soda-native",
        "soda",
        "native",
        unix_timestamp_now()?,
        descriptions,
        records.clone(),
    );
    manifest.provenance = pack_provenance(&context, &timestamp, journal_event_id)?;
    let output = requested_output
        .map(|path| resolve_filesystem_artifact_path(repo_root, path))
        .unwrap_or_else(|| resolve_filesystem_artifact_path(repo_root, Path::new("diff.dpk")));
    write_archive(&output, &manifest).map_err(|error| DpkOpsError::Failed(error.to_string()))?;

    Ok(json!([{
        "kind": "pack",
        "fromDiff": bundle_path.to_string_lossy(),
        "file": output.to_string_lossy(),
        "fileCount": records.len(),
        "paths": records.iter().map(|record| depot_to_repo_path(&record.depot_path).unwrap_or_default()).collect::<Vec<_>>()
    }]))
}

fn run_apply(args: &[String], repo_root: &Path) -> Result<Value, DpkOpsError> {
    let options = parse_apply_options(args, repo_root)?;
    crate::snapshot::assert_native_ownership_before_context(repo_root)
        .map_err(DpkOpsError::Failed)?;
    let archive = read_archive(&options.archive).map_err(|error| {
        DpkOpsError::Invalid(format!(
            "invalid .dpk archive {}: {error}",
            options.archive.display()
        ))
    })?;
    let timestamp = timestamp_now()?;
    let context = workspace_context(repo_root, &timestamp)?;
    let mut pending = context
        .store
        .read(timestamp.clone())
        .map_err(store_failed)?;
    crate::snapshot::assert_native_ownership_supported(&pending).map_err(DpkOpsError::Failed)?;
    crate::reconcile_auto_discovered_files(&context, &mut pending, &timestamp).map_err(
        |error| {
            DpkOpsError::Failed(match error {
                crate::CliCommandError::Invalid(message)
                | crate::CliCommandError::Failed(message) => message,
                crate::CliCommandError::FailedWithHint { error, hint }
                | crate::CliCommandError::FailedWithDetail { error, hint, .. } => {
                    format!("{error} {hint}")
                }
            })
        },
    )?;
    let target_cl = select_apply_changelist(&pending, options.changelist.as_deref(), &context)?;
    let plan = preflight_apply(&context, &pending, &archive, options.force)?;

    if options.dry_run {
        return Ok(json!([{
            "dryRun": true,
            "cl": target_cl,
            "changelist": target_cl,
            "fileCount": plan.len(),
            "paths": plan.iter().map(|step| step.rel_path.clone()).collect::<Vec<_>>(),
            "plan": plan.iter().map(|step| json!({
                "path": step.rel_path,
                "action": step.action.as_str(),
                "type": step.file_type.as_str()
            })).collect::<Vec<_>>(),
            "provenance": archive.manifest.provenance
        }]));
    }

    let description = options
        .description
        .or_else(|| {
            (!archive.manifest.descriptions.is_empty())
                .then(|| archive.manifest.descriptions.join("\n"))
        })
        .unwrap_or_else(|| format!("Apply of {}", options.archive.display()));
    let mut backups = Vec::new();
    let mutation = context.store.with_pending_lock(&timestamp, |state| {
        crate::snapshot::assert_native_ownership_supported(state)
            .map_err(WorkspaceStoreError::Reconcile)?;
        for step in &plan {
            if has_pending_untrack(state, &context.repo_root, &step.rel_path) {
                return Err(DpkOpsError::Invalid(format!(
                    "{} has a pending keep-local removal (untrack); submit or revert it before applying a DPK",
                    step.rel_path
                ))
                .into_store_error());
            }
            if pending_owner(state, &context.repo_root, &step.rel_path).is_some() {
                return Err(DpkOpsError::Invalid(format!(
                    "{} is already opened in a changelist",
                    step.rel_path
                ))
                .into_store_error());
            }
        }
        for step in &plan {
            let previous = match fs::read(&step.absolute_path) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    return Err(WorkspaceStoreError::Filesystem {
                        path: step.absolute_path.clone(),
                        source: error,
                    });
                }
            };
            backups.push((step.absolute_path.clone(), previous));
            if let Err(error) = apply_step(&context, step) {
                restore_backups(&backups).map_err(|restore| WorkspaceStoreError::Filesystem {
                    path: restore.0,
                    source: restore.1,
                })?;
                return Err(error);
            }
        }

        let now = timestamp.clone();
        let changelist = state
            .changelists
            .entry(target_cl.clone())
            .or_insert_with(|| PendingChangelist {
                description: description.clone(),
                files: Vec::new(),
                created_at: now.clone(),
                updated_at: now.clone(),
                blocks: None,
            });
        for step in &plan {
            changelist.files.push(OpenedFile {
                workspace_path: step.rel_path.clone(),
                depot_path: format!("//depot/{}", step.rel_path),
                action: step.action.as_str().to_owned(),
                file_type: step.file_type.as_str().to_owned(),
                have_rev: if matches!(step.action, DpkAction::Add) {
                    "0".to_owned()
                } else {
                    "head".to_owned()
                },
                opened_at: now.clone(),
                auto: None,
                moved_from: None,
            });
        }
        changelist.updated_at = now;
        Ok(())
    });

    if let Err(error) = mutation {
        if let Err((path, source)) = restore_backups(&backups) {
            return Err(DpkOpsError::Failed(format!(
                "{error}; rollback of {} failed: {source}",
                path.display()
            )));
        }
        return Err(store_failed(error));
    }

    Ok(json!([{
        "cl": target_cl,
        "fileCount": plan.len(),
        "paths": plan.iter().map(|step| step.rel_path.clone()).collect::<Vec<_>>(),
        "provenance": archive.manifest.provenance
    }]))
}

fn run_materialize(args: &[String], repo_root: &Path) -> Result<Value, DpkOpsError> {
    let options = parse_materialize_options(args)?;
    let operand_path = resolve_filesystem_artifact_path(repo_root, Path::new(&options.operand));
    if operand_path
        .extension()
        .and_then(|extension| extension.to_str())
        == Some("dpk")
        && operand_path.is_file()
    {
        let archive = read_archive(&operand_path).map_err(|error| {
            DpkOpsError::Invalid(format!(
                "invalid .dpk archive {}: {error}",
                operand_path.display()
            ))
        })?;
        return materialize_record(&archive, options.record);
    }

    let timestamp = timestamp_now()?;
    let context = crate::workspace_init::readonly_workspace(repo_root)
        .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
    let mut pending = context
        .store
        .read(timestamp.clone())
        .map_err(store_failed)?;
    crate::reconcile_auto_discovered_files(&context, &mut pending, &timestamp).map_err(
        |error| {
            DpkOpsError::Failed(match error {
                crate::CliCommandError::Invalid(message)
                | crate::CliCommandError::Failed(message) => message,
                crate::CliCommandError::FailedWithHint { error, hint }
                | crate::CliCommandError::FailedWithDetail { error, hint, .. } => {
                    format!("{error} {hint}")
                }
            })
        },
    )?;
    let changelist = options.changelist.as_deref().unwrap_or(DEFAULT_CHANGELIST);
    let changelist_state = pending
        .changelists
        .get(changelist)
        .ok_or_else(|| DpkOpsError::Invalid(format!("changelist {changelist} is unknown")))?;
    let requested = repo_relative_path(repo_root, &options.operand)?;
    let requested_identity = normalize_workspace_path(&requested);
    let file = changelist_state
        .files
        .iter()
        .find(|file| {
            repo_relative_path(repo_root, &file.workspace_path)
                .map(|path| normalize_workspace_path(&path) == requested_identity)
                .unwrap_or(false)
        })
        .ok_or_else(|| {
            if find_opened_file(&pending, &requested).is_some() {
                DpkOpsError::Invalid(format!("{requested} is not opened in change {changelist}"))
            } else {
                DpkOpsError::Invalid(format!("{requested} is not opened"))
            }
        })?;
    let record = materialize_pending_record(&context, &pending, file, &requested, changelist)?;
    Ok(json!([record]))
}

fn parse_pack_options(args: &[String]) -> Result<PackOptions, DpkOpsError> {
    let mut options = PackOptions {
        changelist: None,
        sidequest: None,
        from_diff: None,
        output: None,
        inspect: None,
        verify: None,
    };
    let mut positional = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-s" => {
                index += 1;
                let name = option_value(args, index, "-s")?;
                if name.is_empty() || options.sidequest.replace(name.to_owned()).is_some() {
                    return Err(DpkOpsError::Invalid(
                        "pack accepts one non-empty -s selector".to_owned(),
                    ));
                }
            }
            "-o" | "--output" => {
                index += 1;
                options.output = Some(PathBuf::from(option_value(args, index, "-o")?));
            }
            "-p" | "--from-diff" => {
                index += 1;
                options.from_diff = Some(PathBuf::from(option_value(args, index, "-p")?));
            }
            "-i" | "--inspect" => {
                index += 1;
                options.inspect = Some(PathBuf::from(option_value(args, index, "-i")?));
            }
            "-v" | "--verify" => {
                index += 1;
                options.verify = Some(PathBuf::from(option_value(args, index, "-v")?));
            }
            "--" => positional.extend(args[index + 1..].iter().cloned()),
            value if value.starts_with('-') => {
                return Err(DpkOpsError::Invalid(format!("unknown pack option {value}")));
            }
            value => positional.push(value.to_owned()),
        }
        if args[index] == "--" {
            break;
        }
        index += 1;
    }
    if positional.len() > 1 {
        return Err(DpkOpsError::Invalid(
            "Usage: pack [<changelist>] [--from-diff <bundle.json>] [-o <file.dpk>]".to_owned(),
        ));
    }
    let changelist = positional.into_iter().next();
    if options.sidequest.is_some()
        && (changelist.is_some()
            || options.from_diff.is_some()
            || options.inspect.is_some()
            || options.verify.is_some())
    {
        return Err(DpkOpsError::Invalid(
            "pack -s cannot be combined with a changelist, -p, -i or -v".to_owned(),
        ));
    }
    if changelist.is_some() && options.from_diff.is_some() {
        return Err(DpkOpsError::Invalid(
            "pack accepts either a changelist or --from-diff, not both".to_owned(),
        ));
    }
    options.changelist = changelist;
    Ok(options)
}

fn parse_apply_options(args: &[String], repo_root: &Path) -> Result<ApplyOptions, DpkOpsError> {
    let mut archive = None;
    let mut force = false;
    let mut dry_run = false;
    let mut changelist = None;
    let mut description = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-f" | "--force" => force = true,
            "-n" | "--dry-run" => dry_run = true,
            "-c" | "--changelist" => {
                index += 1;
                changelist = Some(option_value(args, index, "-c")?.to_owned());
            }
            "-d" | "--description" => {
                index += 1;
                description = Some(option_value(args, index, "-d")?.to_owned());
            }
            "--" => {
                if index + 1 < args.len() {
                    archive = Some(args[index + 1].clone());
                }
                break;
            }
            value if value.starts_with('-') => {
                return Err(DpkOpsError::Invalid(format!(
                    "unknown apply option {value}"
                )));
            }
            value => {
                if archive.replace(value.to_owned()).is_some() {
                    return Err(DpkOpsError::Invalid(
                        "Usage: apply <file.dpk> [-f] [-c <cl>] [-n]".to_owned(),
                    ));
                }
            }
        }
        index += 1;
    }
    if !dry_run && description.is_some() {
        return Err(DpkOpsError::Invalid("-d <text> requires -n".to_owned()));
    }
    let archive = archive.ok_or_else(|| {
        DpkOpsError::Invalid("Usage: apply <file.dpk> [-f] [-c <cl>] [-n]".to_owned())
    })?;
    let path = resolve_filesystem_artifact_path(repo_root, Path::new(&archive));
    if !path.is_file() {
        return Err(DpkOpsError::Invalid(format!(
            "{} does not exist",
            path.display()
        )));
    }
    Ok(ApplyOptions {
        archive: path,
        force,
        dry_run,
        changelist,
        description,
    })
}

fn parse_materialize_options(args: &[String]) -> Result<MaterializeOptions, DpkOpsError> {
    let mut operand = None;
    let mut changelist = None;
    let mut record = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-c" | "--changelist" => {
                index += 1;
                changelist = Some(option_value(args, index, "-c")?.to_owned());
            }
            "-r" | "--record" => {
                index += 1;
                let value = option_value(args, index, "-r")?;
                record = Some(value.parse().map_err(|_| {
                    DpkOpsError::Invalid("materialize record must be a decimal sequence".to_owned())
                })?);
            }
            "--" => {
                if index + 1 < args.len() {
                    operand = Some(args[index + 1].clone());
                }
                break;
            }
            value if value.starts_with('-') => {
                return Err(DpkOpsError::Invalid(format!(
                    "unknown materialize option {value}"
                )));
            }
            value => {
                if operand.replace(value.to_owned()).is_some() {
                    return Err(DpkOpsError::Invalid(
                        "Usage: materialize <path> [-c <cl>]".to_owned(),
                    ));
                }
            }
        }
        index += 1;
    }
    Ok(MaterializeOptions {
        operand: operand.ok_or_else(|| {
            DpkOpsError::Invalid("Usage: materialize <path> [-c <cl>]".to_owned())
        })?,
        changelist,
        record,
    })
}

fn option_value<'a>(
    args: &'a [String],
    index: usize,
    option: &str,
) -> Result<&'a str, DpkOpsError> {
    args.get(index)
        .map(String::as_str)
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| DpkOpsError::Invalid(format!("{option} requires a value")))
}

fn inspect_or_verify_pack(options: &PackOptions, repo_root: &Path) -> Result<Value, DpkOpsError> {
    let inspect = options.inspect.is_some();
    let path = options
        .inspect
        .as_ref()
        .or(options.verify.as_ref())
        .ok_or_else(|| DpkOpsError::Invalid("inspect or verify option is required".to_owned()))?;
    let path = resolve_filesystem_artifact_path(repo_root, path);
    let archive = read_archive(&path).map_err(|error| {
        DpkOpsError::Invalid(format!("invalid .dpk archive {}: {error}", path.display()))
    })?;
    let entries = 1 + archive
        .manifest
        .records
        .iter()
        .map(|record| {
            usize::from(record.orig.is_some())
                + usize::from(record.changed.is_some())
                + usize::from(record.diff.is_some())
        })
        .sum::<usize>();
    let summary = if inspect {
        let mut lines = vec![
            format!("DPK inspect: {}", path.display()),
            format!("records: {}", archive.manifest.records.len()),
            format!("entries: {entries}"),
        ];
        for record in &archive.manifest.records {
            lines.push(format!(
                "- {} action={} type={} facets={}",
                depot_to_repo_path(&record.depot_path)
                    .unwrap_or_else(|_| record.depot_path.clone()),
                record.action.as_str(),
                record.file_type.as_str(),
                record.ocd
            ));
        }
        lines.join("\n")
    } else {
        format!(
            "DPK verify: {}\\nrecords: {}\\nentries: {entries}\\nstatus: valid",
            path.display(),
            archive.manifest.records.len()
        )
    };
    Ok(json!([{
        "kind": if inspect { "inspect" } else { "verify" },
        "file": path.to_string_lossy(),
        "records": archive.manifest.records.len(),
        "entries": entries,
        "summary": summary,
        "status": if inspect { Value::Null } else { json!("valid") }
    }]))
}

fn pack_records(
    context: &WorkspaceContext,
    pending: &PendingState,
    changelist: &str,
    file: &OpenedFile,
) -> Result<Vec<DpkRecord>, DpkOpsError> {
    if file.action == "move" {
        let old_workspace = file.moved_from.as_deref().ok_or_else(|| {
            DpkOpsError::Invalid(format!(
                "moved file {} is missing movedFrom metadata",
                file.workspace_path
            ))
        })?;
        let file_type = parse_file_type(&file.file_type)?;
        let old_rel = repo_relative_path(&context.repo_root, old_workspace)?;
        let old_depot = validate_depot_path(&format!("//depot/{old_rel}"))?;
        let new_requested = repo_relative_path(&context.repo_root, &file.workspace_path)?;
        let new_rel = resolve_pack_path(context, &new_requested)?;
        let new_depot = validate_depot_path(&file.depot_path)?;

        ensure_regular_mode(
            context
                .repository
                .read_head_file_mode(&old_rel)
                .map_err(git_failed)?,
            &old_rel,
        )?;
        ensure_regular_mode(
            context
                .repository
                .read_worktree_file_mode(&new_rel)
                .map_err(git_failed)?,
            &new_rel,
        )?;
        let old_head_blob = context
            .repository
            .read_blob_at_head(&old_rel)
            .map_err(git_failed)?;
        let new_worktree = require_worktree(
            context
                .repository
                .read_worktree_bytes(&new_rel)
                .map_err(git_failed)?,
            &new_rel,
        )?;
        let delete_base = if matches!(file_type, DpkFileType::Text) {
            Some(require_head(old_head_blob.clone(), &old_rel)?)
        } else {
            None
        };
        let add_changed = if matches!(file_type, DpkFileType::Text) {
            let assignments = pending
                .chunk_ownership
                .as_ref()
                .and_then(|ownership| ownership.get(&file.depot_path))
                .filter(|assignments| !assignments.is_empty());
            match (
                context
                    .repository
                    .read_head_worktree_form(&old_rel)
                    .map_err(git_failed)?
                    .as_deref(),
                assignments,
            ) {
                (Some(head), Some(assignments)) => crate::chunks::materialize_with_ownership(
                    head,
                    &new_worktree,
                    assignments,
                    changelist,
                    DEFAULT_CHANGELIST,
                ),
                _ => new_worktree,
            }
        } else {
            new_worktree
        };
        let delete_record = DpkRecord::new(
            0,
            DpkAction::Delete,
            file_type.clone(),
            old_depot.clone(),
            1,
            old_depot,
            delete_base,
            None,
            None,
        );
        let add_record = DpkRecord::new(
            0,
            DpkAction::Add,
            file_type,
            new_depot.clone(),
            0,
            new_depot,
            None,
            Some(add_changed),
            None,
        );
        return Ok(vec![delete_record, add_record]);
    }
    Ok(vec![pack_record(context, pending, changelist, file)?])
}

fn pack_record(
    context: &WorkspaceContext,
    pending: &PendingState,
    changelist: &str,
    file: &OpenedFile,
) -> Result<DpkRecord, DpkOpsError> {
    let action = parse_action(&file.action)?;
    let file_type = parse_file_type(&file.file_type)?;
    let requested_path = repo_relative_path(&context.repo_root, &file.workspace_path)?;
    let rel_path = resolve_pack_path(context, &requested_path)?;
    let depot_path = validate_depot_path(&file.depot_path)?;
    let worktree_mode = context
        .repository
        .read_worktree_file_mode(&rel_path)
        .map_err(git_failed)?;
    if !matches!(action, DpkAction::Delete) {
        ensure_regular_mode(worktree_mode, &rel_path)?;
    }
    if !matches!(action, DpkAction::Add) {
        ensure_regular_mode(
            context
                .repository
                .read_head_file_mode(&rel_path)
                .map_err(git_failed)?,
            &rel_path,
        )?;
    }
    let head_blob = context
        .repository
        .read_blob_at_head(&rel_path)
        .map_err(git_failed)?;
    let worktree = context
        .repository
        .read_worktree_bytes(&rel_path)
        .map_err(git_failed)?;

    let (base, changed, base_rev) = match action {
        DpkAction::Add => {
            if head_blob.is_some() {
                return Err(DpkOpsError::Invalid(format!(
                    "add target {rel_path} already exists in HEAD"
                )));
            }
            let changed = require_worktree(worktree, &rel_path)?;
            (None, Some(changed), 0)
        }
        DpkAction::Edit => (
            Some(require_head(head_blob, &rel_path)?),
            Some(pending_changed_facet(
                context,
                &file_type,
                require_worktree(worktree, &rel_path)?,
                pending,
                &file.depot_path,
                changelist,
                &rel_path,
            )?),
            1,
        ),
        DpkAction::Delete => (
            if matches!(file_type, DpkFileType::Text) {
                Some(require_head(head_blob, &rel_path)?)
            } else {
                None
            },
            None,
            1,
        ),
        DpkAction::Branch | DpkAction::Integrate => {
            return Err(DpkOpsError::Invalid(format!(
                "unsupported DPK action {}",
                action.as_str()
            )));
        }
    };
    if let Some(bytes) = changed.as_deref() {
        ensure_payload_type(&file_type, bytes, &rel_path)?;
    }
    if let Some(bytes) = base.as_deref() {
        ensure_payload_type(&file_type, bytes, &rel_path)?;
    }
    Ok(DpkRecord::new(
        0,
        action,
        file_type,
        depot_path.clone(),
        base_rev,
        depot_path,
        base,
        changed,
        None,
    ))
}

fn resolve_pack_path(
    context: &WorkspaceContext,
    requested_path: &str,
) -> Result<String, DpkOpsError> {
    let identity = normalize_workspace_path(requested_path);
    let repository = crate::git_engine::discover_native_repository(&context.repo_root)
        .map_err(|error| DpkOpsError::Failed(error.to_string()))?;

    let head_tree = match repository.head() {
        Ok(head) => Some(
            head.peel_to_commit()
                .and_then(|commit| commit.tree())
                .map_err(|error| DpkOpsError::Failed(error.to_string()))?,
        ),
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => None,
        Err(error) => return Err(DpkOpsError::Failed(error.to_string())),
    };
    let mut head_matches = BTreeSet::new();
    if let Some(tree) = head_tree {
        tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
            if let Ok(name) = entry.name() {
                let path = format!("{root}{name}");
                if normalize_workspace_path(&path) == identity {
                    head_matches.insert(path);
                }
            }
            git2::TreeWalkResult::Ok
        })
        .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
    }

    let mut index_matches = BTreeSet::new();
    let index = repository
        .index()
        .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
    for entry in index.iter() {
        if let Ok(path) = String::from_utf8(entry.path) {
            if normalize_workspace_path(&path) == identity {
                index_matches.insert(path);
            }
        }
    }

    if head_matches.len() > 1 {
        return Err(DpkOpsError::Invalid(format!(
            "ambiguous HEAD paths match {requested_path}"
        )));
    }
    if index_matches.len() > 1 {
        return Err(DpkOpsError::Invalid(format!(
            "ambiguous index paths match {requested_path}"
        )));
    }
    Ok(head_matches
        .into_iter()
        .next()
        .unwrap_or_else(|| requested_path.to_owned()))
}

fn preflight_apply(
    context: &WorkspaceContext,
    pending: &PendingState,
    archive: &DpkArchive,
    force: bool,
) -> Result<Vec<ApplyStep>, DpkOpsError> {
    let staged = context
        .repository
        .staged_index_issues()
        .map_err(git_failed)?
        .into_iter()
        .map(|(path, issue)| (normalize_workspace_path(&path), issue))
        .collect::<BTreeMap<_, _>>();
    let mut targets = BTreeSet::new();
    let mut plan = Vec::with_capacity(archive.manifest.records.len());
    for record in &archive.manifest.records {
        if record.diff.is_some() {
            return Err(DpkOpsError::Invalid(format!(
                "{} - diff facets are not supported by apply",
                record.depot_path
            )));
        }
        let action = record.action.clone();
        if matches!(action, DpkAction::Branch | DpkAction::Integrate) {
            return Err(DpkOpsError::Invalid(format!(
                "{} - action {} is not supported",
                record.depot_path,
                action.as_str()
            )));
        }
        let file_type = record.file_type.clone();
        let rel_path =
            validate_depot_path(&record.depot_path).and_then(|path| depot_to_repo_path(&path))?;
        validate_mapped_path(&record.mapped_path)?;
        if !targets.insert(normalize_workspace_path(&rel_path)) {
            return Err(DpkOpsError::Invalid(format!(
                "duplicate DPK target {rel_path}"
            )));
        }
        if has_pending_untrack(pending, &context.repo_root, &rel_path) {
            return Err(DpkOpsError::Invalid(format!(
                "{rel_path} has a pending keep-local removal (untrack); submit or revert it before applying a DPK"
            )));
        }
        if pending_owner(pending, &context.repo_root, &rel_path).is_some() {
            return Err(DpkOpsError::Invalid(format!(
                "{rel_path} is already opened in a changelist"
            )));
        }
        if let Some(issue) = staged.get(&normalize_workspace_path(&rel_path)) {
            return Err(DpkOpsError::Invalid(staged_index_detail(&rel_path, issue)));
        }
        let absolute_path = context.repo_root.join(&rel_path);
        let mode = context
            .repository
            .read_worktree_file_mode(&rel_path)
            .map_err(git_failed)?;
        let content = match action {
            DpkAction::Add => {
                if !matches!(mode, GitFileMode::Missing) {
                    return Err(DpkOpsError::Invalid(format!(
                        "{rel_path} add target already exists"
                    )));
                }
                let bytes = record.changed.clone().ok_or_else(|| {
                    DpkOpsError::Invalid(format!("{rel_path} is missing its changed facet"))
                })?;
                ensure_payload_type(&file_type, &bytes, &rel_path)?;
                Some(bytes)
            }
            DpkAction::Edit => {
                ensure_regular_mode(mode, &rel_path)?;
                let bytes = record.changed.clone().ok_or_else(|| {
                    DpkOpsError::Invalid(format!("{rel_path} is missing its changed facet"))
                })?;
                let original = record.orig.as_ref().ok_or_else(|| {
                    DpkOpsError::Invalid(format!("{rel_path} is missing its original facet"))
                })?;
                ensure_payload_type(&file_type, &bytes, &rel_path)?;
                ensure_current_type(&context.repository, &file_type, &absolute_path, &rel_path)?;
                if !force {
                    let head = context
                        .repository
                        .read_blob_at_head(&rel_path)
                        .map_err(git_failed)?;
                    let matches_base = if head.as_ref() == Some(original) {
                        true
                    } else {
                        // Checkout facets use HEAD attributes, not pending or archive edits.
                        let commit = context.repository.head_commit().map_err(git_failed)?;
                        let reader = context
                            .repository
                            .checkout_form_reader_at(commit)
                            .map_err(git_failed)?;
                        let checkout = reader
                            .lookup_blob_at(commit, &rel_path)
                            .map_err(git_failed)?
                            .map(|oid| {
                                reader.read_blob_index_worktree_form(oid, Path::new(&rel_path))
                            })
                            .transpose()
                            .map_err(git_failed)?;
                        checkout.as_ref() == Some(original)
                    };
                    if !matches_base {
                        return Err(DpkOpsError::Invalid(format!(
                            "{rel_path} base revision mismatch; use -f to override"
                        )));
                    }
                }
                Some(bytes)
            }
            DpkAction::Delete => {
                if matches!(mode, GitFileMode::Missing) {
                    return Err(DpkOpsError::Invalid(format!(
                        "{rel_path} delete target does not exist"
                    )));
                }
                ensure_regular_mode(mode, &rel_path)?;
                ensure_current_type(&context.repository, &file_type, &absolute_path, &rel_path)?;
                None
            }
            DpkAction::Branch | DpkAction::Integrate => unreachable!(),
        };
        plan.push(ApplyStep {
            rel_path,
            absolute_path,
            action,
            file_type,
            content,
        });
    }
    Ok(plan)
}

fn apply_step(context: &WorkspaceContext, step: &ApplyStep) -> Result<(), WorkspaceStoreError> {
    match step.action {
        DpkAction::Delete => {
            fs::remove_file(&step.absolute_path).map_err(|source| WorkspaceStoreError::Filesystem {
                path: step.absolute_path.clone(),
                source,
            })
        }
        DpkAction::Add | DpkAction::Edit => {
            let content = step.content.as_ref().ok_or_else(|| {
                WorkspaceStoreError::Git(format!(
                    "validated DPK {:?} step for {} has no changed facet",
                    step.action, step.rel_path
                ))
            })?;
            let content = context
                .repository
                .worktree_form_from_bytes(&step.rel_path, content)
                .map_err(|error| git_failed(error).into_store_error())?;
            if let Some(parent) = step.absolute_path.parent() {
                fs::create_dir_all(parent).map_err(|source| WorkspaceStoreError::Filesystem {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            fs::write(&step.absolute_path, content).map_err(|source| {
                WorkspaceStoreError::Filesystem {
                    path: step.absolute_path.clone(),
                    source,
                }
            })
        }
        DpkAction::Branch | DpkAction::Integrate => Err(WorkspaceStoreError::Reconcile(
            "unsupported DPK action".to_owned(),
        )),
    }
}

fn materialize_pending_record(
    context: &WorkspaceContext,
    pending: &PendingState,
    file: &OpenedFile,
    rel_path: &str,
    changelist: &str,
) -> Result<Value, DpkOpsError> {
    let action = if file.action == "move" {
        DpkAction::Edit
    } else {
        parse_action(&file.action)?
    };
    let file_type = parse_file_type(&file.file_type)?;
    let head_rel = if file.action == "move" {
        repo_relative_path(&context.repo_root, file.head_workspace_path())?
    } else {
        rel_path.to_owned()
    };
    let base = if matches!(action, DpkAction::Add) {
        None
    } else {
        context
            .repository
            .read_head_worktree_form(&head_rel)
            .map_err(git_failed)?
    };
    let post = if matches!(action, DpkAction::Delete) {
        None
    } else {
        let mode = context
            .repository
            .read_worktree_file_mode(rel_path)
            .map_err(git_failed)?;
        ensure_regular_mode(mode, rel_path)?;
        let worktree = context
            .repository
            .read_worktree_bytes(rel_path)
            .map_err(git_failed)?
            .ok_or_else(|| {
                DpkOpsError::Failed(format!("{rel_path} is missing from the worktree"))
            })?;
        let assignments = pending
            .chunk_ownership
            .as_ref()
            .and_then(|ownership| ownership.get(&file.depot_path))
            .filter(|assignments| !assignments.is_empty());
        Some(match (base.as_deref(), assignments) {
            (Some(head), Some(assignments)) => crate::chunks::materialize_with_ownership(
                head,
                &worktree,
                assignments,
                changelist,
                DEFAULT_CHANGELIST,
            ),
            _ => worktree,
        })
    };
    let mut value = materialize_value(
        rel_path,
        action.clone(),
        file_type,
        base.clone(),
        post.clone(),
    )?;
    let base_sha = if matches!(action, DpkAction::Add) {
        None
    } else {
        context
            .repository
            .lookup_blob_at(
                context.repository.head_commit().map_err(git_failed)?,
                rel_path,
            )
            .map_err(git_failed)?
            .map(|oid| oid.to_string())
    };
    let post_sha = match post.as_deref() {
        Some(bytes) => {
            let clean = context
                .repository
                .clean_worktree_form(rel_path, bytes)
                .map_err(git_failed)?;
            Some(git_blob_sha(&clean)?)
        }
        None => None,
    };
    value["baseSha"] = base_sha.map_or(Value::Null, Value::String);
    value["postSha"] = post_sha.map_or(Value::Null, Value::String);
    value["cl"] = Value::String(changelist.to_owned());
    Ok(value)
}

fn materialize_record(archive: &DpkArchive, requested: Option<u32>) -> Result<Value, DpkOpsError> {
    let record = match requested {
        Some(sequence) => archive
            .manifest
            .records
            .iter()
            .find(|record| record.seqno == sequence)
            .ok_or_else(|| DpkOpsError::Invalid(format!("DPK record {sequence:02} is unknown")))?,
        None if archive.manifest.records.len() == 1 => &archive.manifest.records[0],
        None => {
            return Err(DpkOpsError::Invalid(
                "materialize of a DPK archive requires -r when it has multiple records".to_owned(),
            ))
        }
    };
    let base = record.orig.clone();
    let post = record.changed.clone();
    let mut value = materialize_value(
        &depot_to_repo_path(&record.depot_path)?,
        record.action.clone(),
        record.file_type.clone(),
        base,
        post,
    )?;
    value["cl"] = Value::String(DEFAULT_CHANGELIST.to_owned());
    Ok(value)
}

fn materialize_value(
    rel_path: &str,
    action: DpkAction,
    file_type: DpkFileType,
    base: Option<Vec<u8>>,
    post: Option<Vec<u8>>,
) -> Result<Value, DpkOpsError> {
    let binary = matches!(file_type, DpkFileType::Binary)
        || base.as_deref().is_some_and(|bytes| !is_text(bytes))
        || post.as_deref().is_some_and(|bytes| !is_text(bytes));
    let base_image = image_value(base.as_deref(), binary);
    let post_image = image_value(post.as_deref(), binary);
    Ok(json!({
        "path": rel_path,
        "action": action.as_str(),
        "type": file_type.as_str(),
        "binary": binary,
        "schemaVersion": 2,
        "base": base_image,
        "post": post_image,
        "baseSize": base.as_ref().map(Vec::len),
        "postSize": post.as_ref().map(Vec::len),
        "baseSha": base.as_deref().map(git_blob_sha).transpose()?,
        "postSha": post.as_deref().map(git_blob_sha).transpose()?,
    }))
}

fn image_value(bytes: Option<&[u8]>, binary: bool) -> Value {
    match bytes {
        None => Value::Null,
        Some(_) if binary => Value::Null,
        Some(bytes) => Value::String(String::from_utf8_lossy(bytes).into_owned()),
    }
}

fn pending_changed_facet(
    context: &WorkspaceContext,
    file_type: &DpkFileType,
    worktree: Vec<u8>,
    pending: &PendingState,
    depot_path: &str,
    changelist: &str,
    rel_path: &str,
) -> Result<Vec<u8>, DpkOpsError> {
    if !matches!(file_type, DpkFileType::Text) {
        return Ok(worktree);
    }
    let Some(assignments) = pending
        .chunk_ownership
        .as_ref()
        .and_then(|ownership| ownership.get(depot_path))
        .filter(|assignments| !assignments.is_empty())
    else {
        return Ok(worktree);
    };
    let Some(head) = context
        .repository
        .read_head_worktree_form(rel_path)
        .map_err(git_failed)?
    else {
        return Ok(worktree);
    };
    let owned = crate::chunks::materialize_with_ownership(
        &head,
        &worktree,
        assignments,
        changelist,
        DEFAULT_CHANGELIST,
    );
    context
        .repository
        .clean_worktree_form(rel_path, &owned)
        .map_err(git_failed)
}

fn select_pack_changelist(
    pending: &PendingState,
    requested: Option<&str>,
) -> Result<String, DpkOpsError> {
    if let Some(requested) = requested {
        validate_changelist_name(requested)
            .map_err(|error| DpkOpsError::Invalid(error.to_string()))?;
        if !pending.changelists.contains_key(requested) {
            return Err(DpkOpsError::Invalid(format!(
                "changelist {requested} is unknown"
            )));
        }
        return Ok(requested.to_owned());
    }
    if pending
        .changelists
        .get(DEFAULT_CHANGELIST)
        .is_some_and(|changelist| !changelist.files.is_empty())
    {
        return Ok(DEFAULT_CHANGELIST.to_owned());
    }
    let mut non_empty = pending
        .changelists
        .iter()
        .filter(|(_, changelist)| !changelist.files.is_empty())
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    match non_empty.as_slice() {
        [name] => Ok(name.clone()),
        [] => Err(DpkOpsError::Invalid(
            "no non-empty pending changelist.".to_owned(),
        )),
        _ => {
            let collator = crate::review_file_navigation::task_collator()
                .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
            non_empty.sort_by(|left, right| collator.compare(left, right));
            Err(DpkOpsError::Invalid(format!(
                "ambiguous pending changelist; candidates: {}.",
                non_empty.join(", ")
            )))
        }
    }
}

fn select_apply_changelist(
    pending: &PendingState,
    requested: Option<&str>,
    context: &WorkspaceContext,
) -> Result<String, DpkOpsError> {
    if let Some(requested) = requested {
        validate_changelist_name(requested)
            .map_err(|error| DpkOpsError::Invalid(error.to_string()))?;
        return Ok(requested.to_owned());
    }
    let prefix = read_repo_meta(&context.repo_root)
        .map_err(|error| DpkOpsError::Failed(error.to_string()))?
        .map(|meta| meta.clone_prefix)
        .unwrap_or_else(|| "native".to_owned());
    let mut sequence = 1u64;
    loop {
        let candidate = format!("{prefix}.{sequence}");
        if !pending.changelists.contains_key(&candidate) {
            return Ok(candidate);
        }
        sequence = sequence
            .checked_add(1)
            .ok_or_else(|| DpkOpsError::Invalid("changelist counter exhausted".to_owned()))?;
    }
}

fn pending_owner(pending: &PendingState, repo_root: &Path, rel_path: &str) -> Option<String> {
    pending.changelists.iter().find_map(|(name, changelist)| {
        changelist
            .files
            .iter()
            .any(|file| {
                repo_relative_path(repo_root, &file.workspace_path)
                    .map(|path| {
                        normalize_workspace_path(&path) == normalize_workspace_path(rel_path)
                    })
                    .unwrap_or(false)
            })
            .then(|| name.clone())
    })
}

fn workspace_context(repo_root: &Path, timestamp: &str) -> Result<WorkspaceContext, DpkOpsError> {
    cli_workspace(repo_root, timestamp.to_owned())
        .map_err(|error| DpkOpsError::Failed(error.to_string()))
}

fn repo_relative_path(repo_root: &Path, value: &str) -> Result<String, DpkOpsError> {
    let path = Path::new(value);
    let relative = if path.is_absolute() {
        rel_repo_path(path, repo_root)
    } else {
        value.replace('\\', "/")
    };
    safe_relative_path(&relative)
}

fn validate_depot_path(value: &str) -> Result<String, DpkOpsError> {
    if !value.starts_with("//depot/") {
        return Err(DpkOpsError::Invalid(format!(
            "{value} - depot prefix not supported; soda maps only //depot/<path>"
        )));
    }
    let path = safe_relative_path(value.trim_start_matches("//depot/"))?;
    Ok(format!("//depot/{path}"))
}

fn depot_to_repo_path(value: &str) -> Result<String, DpkOpsError> {
    validate_depot_path(value).map(|path| path.trim_start_matches("//depot/").to_owned())
}

fn validate_mapped_path(value: &str) -> Result<(), DpkOpsError> {
    if value.starts_with("//depot/") {
        let _ = depot_to_repo_path(value)?;
    } else {
        let _ = safe_relative_path(&value.replace('\\', "/"))?;
    }
    Ok(())
}

fn safe_relative_path(value: &str) -> Result<String, DpkOpsError> {
    if value.is_empty() || value == "." || value.starts_with('/') || value.contains(':') {
        return Err(DpkOpsError::Invalid(format!(
            "unsafe repository path {value:?}"
        )));
    }
    let components = value.split('/').collect::<Vec<_>>();
    if components
        .iter()
        .any(|component| component.is_empty() || *component == "." || *component == "..")
    {
        return Err(DpkOpsError::Invalid(format!(
            "unsafe repository path {value:?}"
        )));
    }
    Ok(components.join("/"))
}

fn has_pending_untrack(pending: &PendingState, repo_root: &Path, rel_path: &str) -> bool {
    let target = normalize_workspace_path(rel_path);
    pending
        .changelists
        .values()
        .flat_map(|cl| cl.files.iter())
        .any(|opened| {
            if opened.action != crate::remove_ops::UNTRACK_ACTION {
                return false;
            }
            let candidate = Path::new(&opened.workspace_path);
            let rel = if candidate.is_absolute() {
                candidate
                    .strip_prefix(repo_root)
                    .map(|stripped| stripped.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| opened.workspace_path.replace('\\', "/"))
            } else {
                opened.workspace_path.replace('\\', "/")
            };
            normalize_workspace_path(&rel) == target
        })
}

fn parse_action(value: &str) -> Result<DpkAction, DpkOpsError> {
    match value {
        "edit" => Ok(DpkAction::Edit),
        "add" => Ok(DpkAction::Add),
        "delete" => Ok(DpkAction::Delete),
        crate::remove_ops::UNTRACK_ACTION => Err(DpkOpsError::Invalid(
            "keep-local removals (untrack) cannot be packed into a DPK; submit or revert them first"
                .to_owned(),
        )),
        "branch" | "integrate" => Err(DpkOpsError::Invalid(format!(
            "unsupported DPK action {value}"
        ))),
        _ => Err(DpkOpsError::Invalid(format!(
            "unsupported DPK action {value}"
        ))),
    }
}

fn parse_file_type(value: &str) -> Result<DpkFileType, DpkOpsError> {
    match value {
        "text" => Ok(DpkFileType::Text),
        "binary" => Ok(DpkFileType::Binary),
        _ => Err(DpkOpsError::Invalid(format!(
            "unsupported DPK file type {value}"
        ))),
    }
}

fn ensure_regular_mode(mode: GitFileMode, path: &str) -> Result<(), DpkOpsError> {
    match mode {
        GitFileMode::Regular | GitFileMode::Executable => Ok(()),
        GitFileMode::Missing => Err(DpkOpsError::Invalid(format!(
            "{path} is missing from the worktree"
        ))),
        GitFileMode::Symlink => Err(DpkOpsError::Invalid(format!(
            "{path} is a symlink, which is not supported"
        ))),
        GitFileMode::Directory => Err(DpkOpsError::Invalid(format!(
            "{path} is a directory, which is not supported"
        ))),
    }
}

fn ensure_current_type(
    repository: &GitRepository,
    expected: &DpkFileType,
    path: &Path,
    rel_path: &str,
) -> Result<(), DpkOpsError> {
    let actual = classify_workspace_file(path)
        .map_err(|error| DpkOpsError::Failed(format!("could not classify {rel_path}: {error}")))?;
    let mut actual = match actual {
        WorkspaceFileType::Text => DpkFileType::Text,
        WorkspaceFileType::Binary => DpkFileType::Binary,
        WorkspaceFileType::Symlink => {
            return Err(DpkOpsError::Invalid(format!(
                "{rel_path} is a symlink, which is not supported"
            )))
        }
    };
    if matches!(expected, DpkFileType::Text) {
        let bytes = fs::read(path)
            .map_err(|error| DpkOpsError::Failed(format!("could not read {rel_path}: {error}")))?;
        actual = committed_file_type(&bytes);
        if matches!(actual, DpkFileType::Binary) {
            let policy = repository
                .checkout_form_policy(rel_path)
                .map_err(git_failed)?;
            if policy.has_encoding() {
                let decoded = policy
                    .clean(&bytes)
                    .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
                actual = committed_file_type(&decoded);
            }
        }
    }
    if &actual != expected {
        return Err(DpkOpsError::Invalid(format!(
            "{rel_path} file type mismatch: archive is {}, target is {}",
            expected.as_str(),
            actual.as_str()
        )));
    }
    Ok(())
}

fn ensure_payload_type(
    expected: &DpkFileType,
    bytes: &[u8],
    path: &str,
) -> Result<(), DpkOpsError> {
    if matches!(expected, DpkFileType::Text)
        && matches!(committed_file_type(bytes), DpkFileType::Binary)
    {
        return Err(DpkOpsError::Invalid(format!(
            "{path} archive text facet contains binary bytes"
        )));
    }
    Ok(())
}

pub(crate) fn is_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

fn require_head(bytes: Option<Vec<u8>>, path: &str) -> Result<Vec<u8>, DpkOpsError> {
    bytes.ok_or_else(|| DpkOpsError::Invalid(format!("{path} is missing from HEAD")))
}

fn require_worktree(bytes: Option<Vec<u8>>, path: &str) -> Result<Vec<u8>, DpkOpsError> {
    bytes.ok_or_else(|| DpkOpsError::Invalid(format!("{path} is missing from the worktree")))
}

fn pack_provenance(
    context: &WorkspaceContext,
    timestamp: &str,
    journal_event_id: Option<&str>,
) -> Result<BTreeMap<String, String>, DpkOpsError> {
    let source_stream = crate::stream::current_stream_name(context, timestamp)
        .map_err(|error| DpkOpsError::Failed(error.to_string()))?;
    let source_repo_root = context
        .repo_root
        .components()
        .map(|component| component.as_os_str())
        .collect::<PathBuf>();
    let mut provenance = BTreeMap::new();
    provenance.insert(
        "sourceRepoRoot".to_owned(),
        source_repo_root.to_string_lossy().into_owned(),
    );
    provenance.insert("sourceWorktree".to_owned(), context.worktree.clone());
    provenance.insert(
        "sourceHead".to_owned(),
        context.repository.info().head.clone().unwrap_or_default(),
    );
    provenance.insert(
        "sourceRef".to_owned(),
        context
            .repository
            .info()
            .head_name
            .clone()
            .unwrap_or_default(),
    );
    provenance.insert(
        "sourceSidequest".to_owned(),
        if source_stream == crate::stream::DEFAULT_STREAM {
            String::new()
        } else {
            source_stream.clone()
        },
    );
    provenance.insert("sourceStream".to_owned(), source_stream);
    provenance.insert(
        "journalEventId".to_owned(),
        journal_event_id.unwrap_or_default().to_owned(),
    );
    Ok(provenance)
}

fn restore_backups(
    backups: &[(PathBuf, Option<Vec<u8>>)],
) -> Result<(), (PathBuf, std::io::Error)> {
    for (path, bytes) in backups.iter().rev() {
        match bytes {
            Some(bytes) => {
                if let Err(error) = fs::write(path, bytes) {
                    return Err((path.clone(), error));
                }
            }
            None => match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err((path.clone(), error)),
            },
        }
    }
    Ok(())
}

fn git_blob_sha(bytes: &[u8]) -> Result<String, DpkOpsError> {
    Oid::hash_object(ObjectType::Blob, bytes)
        .map(|oid| oid.to_string())
        .map_err(|error| DpkOpsError::Failed(format!("could not hash blob: {error}")))
}

fn timestamp_now() -> Result<String, DpkOpsError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .map_err(|_| DpkOpsError::Failed("system clock is before Unix epoch".to_owned()))
}

fn unix_timestamp_now() -> Result<i64, DpkOpsError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_secs()).unwrap_or(i64::MAX))
        .map_err(|_| DpkOpsError::Failed("system clock is before Unix epoch".to_owned()))
}

fn store_failed(error: WorkspaceStoreError) -> DpkOpsError {
    DpkOpsError::Failed(error.to_string())
}

fn git_failed(error: crate::git_engine::GitRepositoryError) -> DpkOpsError {
    DpkOpsError::Failed(error.to_string())
}

trait IntoStoreError {
    fn into_store_error(self) -> WorkspaceStoreError;
}

impl IntoStoreError for DpkOpsError {
    fn into_store_error(self) -> WorkspaceStoreError {
        WorkspaceStoreError::Reconcile(self.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dpk::{decode_archive, DpkAction, DpkFileType, DpkManifest, DpkRecord};
    use crate::test_support::Required;

    #[test]
    fn current_text_type_decodes_explicit_encoding_and_preserves_validation(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let root =
            std::env::temp_dir().join(format!("soda-dpk-encoded-type-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root)?;
        let results = (|| -> Result<_, Box<dyn std::error::Error>> {
            git2::Repository::init(&root)?;
            fs::write(
                root.join(".gitattributes"),
                "tracked.txt text working-tree-encoding=UTF-16LE\n",
            )?;
            let repository = GitRepository::discover(&root)?;
            let path = root.join("tracked.txt");
            fs::write(&path, b"a\0\n\0")?;
            let text = ensure_current_type(&repository, &DpkFileType::Text, &path, "tracked.txt");
            fs::write(&path, [0, 0xd8])?;
            let malformed =
                ensure_current_type(&repository, &DpkFileType::Text, &path, "tracked.txt");
            fs::write(&path, [0, 0])?;
            let binary = ensure_current_type(&repository, &DpkFileType::Text, &path, "tracked.txt");
            fs::write(root.join(".gitattributes"), "tracked.txt -text\n")?;
            let repository = GitRepository::discover(&root)?;
            let raw = ensure_current_type(&repository, &DpkFileType::Binary, &path, "tracked.txt");
            Ok((text, malformed, binary, raw))
        })();
        fs::remove_dir_all(&root)?;
        let (text, malformed, binary, raw) = results?;
        assert!(text.is_ok(), "encoded text: {text:?}");
        assert!(matches!(malformed, Err(DpkOpsError::Failed(_))));
        assert!(matches!(binary, Err(DpkOpsError::Invalid(_))));
        assert!(raw.is_ok(), "unencoded binary: {raw:?}");
        Ok(())
    }

    #[cfg(windows)]
    struct LegacyAliasPackFixture {
        root: PathBuf,
    }

    #[cfg(windows)]
    impl LegacyAliasPackFixture {
        fn new() -> std::io::Result<Self> {
            let root = std::env::temp_dir()
                .join(format!("soda-legacy-alias-pack-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&root)?;
            Ok(Self { root })
        }
    }

    #[cfg(windows)]
    impl Drop for LegacyAliasPackFixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.root).required("remove legacy alias pack fixture");
        }
    }

    #[cfg(windows)]
    #[test]
    fn pack_refuses_case_equivalent_head_file_and_directory(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fixture = LegacyAliasPackFixture::new()?;
        let canonical_relative = Path::new("Case.txt");
        let canonical_absolute = fixture.root.join(canonical_relative);
        std::fs::write(&canonical_absolute, b"original\n")?;

        let git = git2::Repository::init(&fixture.root)?;
        let mut index = git.index()?;
        index.add_path(canonical_relative)?;
        index.write()?;
        let base_tree_id = index.write_tree()?;
        let base_tree = git.find_tree(base_tree_id)?;
        let signature =
            git2::Signature::now("Soda fixture", "case-equivalent-pack@example.invalid")?;
        let original_commit_id = git.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Synthetic Case.txt base",
            &base_tree,
            &[],
        )?;
        let original_blob_id = git
            .find_commit(original_commit_id)?
            .tree()?
            .get_path(canonical_relative)?
            .id();
        drop(index);
        drop(base_tree);
        drop(git);

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .to_string();
        crate::workspace_init::initialize(&fixture.root, timestamp.clone())?;
        let context = crate::workspace_init::cli_workspace(&fixture.root, timestamp)?;

        let git = git2::Repository::open(&fixture.root)?;
        let inside_blob_id = git.blob(b"directory child\n")?;
        let mut directory_builder = git.treebuilder(None)?;
        directory_builder.insert("inside.txt", inside_blob_id, 0o100644)?;
        let directory_tree_id = directory_builder.write()?;
        let mut collision_builder = git.treebuilder(None)?;
        collision_builder.insert("Case.txt", original_blob_id, 0o100644)?;
        collision_builder.insert("case.txt", directory_tree_id, 0o040000)?;
        let collision_tree_id = collision_builder.write()?;
        let collision_tree = git.find_tree(collision_tree_id)?;
        let original_commit = git.find_commit(original_commit_id)?;
        let collision_commit_id = git.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Synthetic case-equivalent file and directory",
            &collision_tree,
            &[&original_commit],
        )?;

        let resolved = resolve_pack_path(&context, "case.txt").map_err(|error| error.to_string());
        let head_commit_id = git.head()?.peel_to_commit()?.id();
        let filesystem_bytes = std::fs::read(&canonical_absolute)?;
        assert_eq!(
            (resolved, head_commit_id, filesystem_bytes,),
            (
                Err("ambiguous HEAD paths match case.txt".to_owned()),
                collision_commit_id,
                b"original\n".to_vec(),
            ),
        );
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn legacy_alias_pack_preserves_canonical_head_and_worktree(
    ) -> Result<(), Box<dyn std::error::Error>> {
        const CANONICAL_PATH: &str = "src/features/integrations/IntegrationsContent.tsx";
        const LOWERCASE_PATH: &str = "src/features/integrations/integrationscontent.tsx";
        const CHANGE: &str = "photon-manual-verified";

        let fixture = LegacyAliasPackFixture::new()?;
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .to_string();
        let canonical_relative = Path::new(CANONICAL_PATH);
        let lowercase_relative = Path::new(LOWERCASE_PATH);
        let canonical_absolute = fixture.root.join(canonical_relative);
        std::fs::create_dir_all(
            canonical_absolute
                .parent()
                .ok_or("canonical fixture path has no parent")?,
        )?;
        std::fs::write(&canonical_absolute, b"base\n")?;

        let git = git2::Repository::init(&fixture.root)?;
        let mut index = git.index()?;
        index.add_path(canonical_relative)?;
        index.write()?;
        let tree_id = index.write_tree()?;
        let tree = git.find_tree(tree_id)?;
        let signature = git2::Signature::now("Soda fixture", "legacy-alias-pack@example.invalid")?;
        let commit_id = git.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "Synthetic canonical base",
            &tree,
            &[],
        )?;
        let original_blob_id = git
            .find_commit(commit_id)?
            .tree()?
            .get_path(canonical_relative)?
            .id();
        drop(index);
        drop(tree);
        drop(git);

        crate::workspace_init::initialize(&fixture.root, timestamp.clone())?;
        let context = crate::workspace_init::cli_workspace(&fixture.root, timestamp.clone())?;

        let lowercase_absolute = fixture.root.join(lowercase_relative);
        std::fs::write(&lowercase_absolute, b"edited\n")?;
        let opened_file = OpenedFile {
            workspace_path: LOWERCASE_PATH.to_owned(),
            depot_path: "//depot/src/features/integrations/integrationscontent.tsx".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: original_blob_id.to_string(),
            opened_at: timestamp.clone(),
            auto: None,
            moved_from: None,
        };
        let changelist = PendingChangelist {
            description: "Legacy lowercase path fixture".to_owned(),
            files: vec![opened_file],
            created_at: timestamp.clone(),
            updated_at: timestamp.clone(),
            blocks: None,
        };
        context
            .store
            .with_pending_lock(&timestamp, move |pending| {
                pending.changelists.insert(CHANGE.to_owned(), changelist);
                pending.chunk_ownership = None;
                Ok(())
            })?;

        let filesystem_bytes = std::fs::read(&lowercase_absolute)?;
        let worktree_lowercase = context
            .repository
            .read_worktree_file_mode(lowercase_relative)?;
        let worktree_canonical = context
            .repository
            .read_worktree_file_mode(canonical_relative)?;
        let head_lowercase = context.repository.read_head_file_mode(lowercase_relative)?;
        let head_canonical = context.repository.read_head_file_mode(canonical_relative)?;
        if filesystem_bytes.as_slice() != b"edited\n" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("lowercase fixture probe did not read edited bytes: {filesystem_bytes:?}"),
            )
            .into());
        }
        if !matches!(head_canonical, GitFileMode::Regular) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("canonical HEAD probe was not regular: {head_canonical:?}"),
            )
            .into());
        }

        let archive_path = fixture.root.join("photon-manual-verified.dpk");
        let arguments = vec![
            CHANGE.to_owned(),
            "-o".to_owned(),
            archive_path.to_string_lossy().into_owned(),
        ];
        let pack_result = run("pack", &arguments, &fixture.root, None);
        let projected_facets = match pack_result {
            Ok(_) => {
                let archive_bytes = std::fs::read(&archive_path)?;
                let archive = decode_archive(&archive_bytes).map_err(|error| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
                })?;
                let record = archive.manifest.records.first().ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "decoded pack archive contains no records",
                    )
                })?;
                Ok((record.orig.clone(), record.changed.clone()))
            }
            Err(error) => Err(error.to_string()),
        };
        assert_eq!(
            projected_facets,
            Ok((Some(b"base\n".to_vec()), Some(b"edited\n".to_vec()))),
            "legacy pack must preserve canonical HEAD and edited worktree facets; filesystem bytes via lowercase={filesystem_bytes:?}; worktree modes lowercase={worktree_lowercase:?}, canonical={worktree_canonical:?}; HEAD modes lowercase={head_lowercase:?}, canonical={head_canonical:?}"
        );
        Ok(())
    }

    #[test]
    fn path_policy_rejects_traversal_and_absolute_paths() {
        assert!(safe_relative_path("../outside").is_err());
        assert!(safe_relative_path("nested/../../outside").is_err());
        assert!(safe_relative_path("/absolute").is_err());
        assert!(safe_relative_path("nested/file.txt").is_ok());
    }

    #[test]
    fn binary_materialization_is_gated_and_hashes_are_stable() {
        let value = materialize_value(
            "image.bin",
            DpkAction::Add,
            DpkFileType::Binary,
            None,
            Some(vec![0, 255, 1]),
        )
        .required("materialize binary");
        assert_eq!(value["base"], Value::Null);
        assert_eq!(value["post"], Value::Null);
        assert_eq!(value["postSize"], 3);
        assert_eq!(value["postSha"], "046f393ee9d8a6a0754b8ddadce727b4ce35f272");
    }

    #[test]
    fn dpk_record_order_and_bytes_are_deterministic() {
        let first = DpkRecord::new(
            1,
            DpkAction::Add,
            DpkFileType::Text,
            "//depot/b.txt",
            0,
            "//depot/b.txt",
            None,
            Some(b"b\n".to_vec()),
            None,
        );
        let second = DpkRecord::new(
            0,
            DpkAction::Add,
            DpkFileType::Text,
            "//depot/a.txt",
            0,
            "//depot/a.txt",
            None,
            Some(b"a\n".to_vec()),
            None,
        );
        let manifest = DpkManifest::new(
            "soda-native",
            "soda",
            "native",
            0,
            vec!["test".to_owned()],
            vec![first, second],
        );
        let encoded = crate::dpk::encode_archive(&manifest).required("encode DPK archive");
        let decoded = decode_archive(&encoded).required("decode DPK archive");
        assert_eq!(decoded.manifest.records[0].depot_path, "//depot/a.txt");
        assert_eq!(decoded.manifest.records[1].depot_path, "//depot/b.txt");
        assert_eq!(
            crate::dpk::encode_archive(&decoded.manifest).required("re-encode DPK archive"),
            encoded
        );
    }

    #[test]
    fn text_materialization_preserves_sizes_and_hashes() {
        let value = materialize_value(
            "file.txt",
            DpkAction::Edit,
            DpkFileType::Text,
            Some(b"base\n".to_vec()),
            Some(b"post\n".to_vec()),
        )
        .required("materialize text");
        assert_eq!(value["base"], "base\n");
        assert_eq!(value["post"], "post\n");
        assert_eq!(value["baseSize"], 5);
        assert_eq!(value["postSize"], 5);
        assert_eq!(value["binary"], false);
        assert_eq!(value["baseSha"], "df967b96a579e45a18b8251732d16804b2e56a55");
        assert_eq!(value["postSha"], "8b1e502f812c151f7787a41e4c49c12862fe3e7e");
    }

    #[test]
    fn dpk_materialize_reports_default_changelist() {
        let archive = DpkArchive {
            manifest: DpkManifest::new(
                "soda-native",
                "soda",
                "native",
                0,
                Vec::new(),
                vec![DpkRecord::new(
                    0,
                    DpkAction::Add,
                    DpkFileType::Text,
                    "//depot/file.txt",
                    0,
                    "//depot/file.txt",
                    None,
                    Some(b"content\n".to_vec()),
                    None,
                )],
            ),
        };
        let value = materialize_record(&archive, None).required("materialize record");
        assert_eq!(value["cl"], DEFAULT_CHANGELIST);
    }
}

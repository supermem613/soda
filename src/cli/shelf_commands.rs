use super::*;

pub(super) fn run_shelf_with_repository(
    args: &[String],
    repo_root: &Path,
    discovered_repository: Option<GitRepository>,
) -> Result<Value, CliCommandError> {
    let Some((subcommand, subcommand_args)) = args.split_first() else {
        return Err(CliCommandError::Invalid(
            "usage: shelf save [cl] | shelf list | shelf show [id] | shelf restore [id] [-c <target-cl>] [-p] [-n] [-d <text>] [-f] | shelf delete <id>".to_owned(),
        ));
    };
    match subcommand.as_str() {
        "save" => run_shelf_save_with_lock_options_and_repository(
            subcommand_args,
            repo_root,
            crate::locks::LockOptions::default(),
            discovered_repository,
            true,
        ),
        "list" if subcommand_args.is_empty() => {
            run_shelf_list_with_repository(repo_root, discovered_repository)
        }
        "show" => run_shelf_show_with_repository(subcommand_args, repo_root, discovered_repository),
        "restore" => crate::shelf_restore::run_with_repository(
            subcommand_args,
            repo_root,
            discovered_repository,
        )
        .map_err(|error| match error {
            crate::shelf_restore::ShelfRestoreError::Invalid(message) => {
                CliCommandError::Invalid(message)
            }
            crate::shelf_restore::ShelfRestoreError::Failed(message) => {
                CliCommandError::Failed(message)
            }
        })
        .and_then(|data| render_shelf_restore_output(&data)),
        "delete" => run_shelf_delete_with_lock_options_and_repository(
            subcommand_args,
            repo_root,
            crate::locks::LockOptions::default(),
            discovered_repository,
            true,
        ),
        _ => Err(CliCommandError::Invalid(
            "usage: shelf save [cl] | shelf list | shelf show [id] | shelf restore [id] [-c <target-cl>] [-p] [-n] [-d <text>] [-f] | shelf delete <id>".to_owned(),
        )),
    }
}

pub(super) fn render_shelf_restore_output(data: &Value) -> Result<Value, CliCommandError> {
    if data
        .as_array()
        .and_then(|records| records.first())
        .and_then(|record| record.get("dryRun"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Ok(data.clone());
    }

    let restores = data.as_array().ok_or_else(|| {
        CliCommandError::Failed("shelf restore result is not a restore receipt list".to_owned())
    })?;
    let mut files = Vec::new();
    for restore in restores {
        let id = restore.get("id").and_then(Value::as_str).ok_or_else(|| {
            CliCommandError::Failed("shelf restore receipt is missing a shelf id".to_owned())
        })?;
        let changelist = restore
            .get("targetCl")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                CliCommandError::Failed(
                    "shelf restore receipt is missing a target changelist".to_owned(),
                )
            })?;
        let inferred = restore
            .get("inferred")
            .and_then(Value::as_bool)
            .ok_or_else(|| {
                CliCommandError::Failed(
                    "shelf restore receipt is missing its inferred flag".to_owned(),
                )
            })?;
        let restored_files = restore
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                CliCommandError::Failed("shelf restore receipt is missing its files".to_owned())
            })?;
        for file in restored_files {
            let path = file.get("path").and_then(Value::as_str).ok_or_else(|| {
                CliCommandError::Failed("shelf restore file is missing its path".to_owned())
            })?;
            let action = file.get("action").and_then(Value::as_str).ok_or_else(|| {
                CliCommandError::Failed("shelf restore file is missing its action".to_owned())
            })?;
            let mut value = json!({
                "path": path,
                "action": action,
                "cl": changelist,
                "id": id,
                "inferred": inferred,
            });
            if let Some(source) = file.get("oldPath") {
                value["oldPath"] = source.clone();
            }
            if file["outcome"] == "conflict" {
                value["conflict"] = json!(true);
            }
            files.push(value);
        }
    }
    Ok(Value::Array(files))
}

pub(super) fn resolve_shelf_changelist(
    state: &PendingState,
    explicit: Option<&str>,
) -> Result<(String, bool), CliCommandError> {
    if let Some(raw) = explicit {
        let name = raw.trim();
        validate_changelist_name(name)
            .map_err(|error| CliCommandError::Invalid(error.to_string()))?;
        let Some(changelist) = state.changelists.get(name) else {
            return Err(CliCommandError::Invalid(format!(
                "changelist '{name}' does not exist"
            )));
        };
        if changelist.files.is_empty() {
            return Err(CliCommandError::Invalid(format!(
                "changelist '{name}' has no opened files"
            )));
        }
        return Ok((name.to_owned(), false));
    }

    let candidates = state
        .changelists
        .iter()
        .filter(|(_, changelist)| !changelist.files.is_empty())
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    if state
        .changelists
        .get(DEFAULT_CHANGELIST)
        .is_some_and(|changelist| !changelist.files.is_empty())
    {
        return Ok((DEFAULT_CHANGELIST.to_owned(), true));
    }
    match candidates.as_slice() {
        [] => Err(CliCommandError::Invalid(
            "no non-empty pending changelist to use".to_owned(),
        )),
        [name] => Ok((name.clone(), true)),
        _ => Err(CliCommandError::Invalid(format!(
            "ambiguous pending changelist; candidates: {}",
            candidates.join(", ")
        ))),
    }
}

fn read_and_classify_shelf_worktree_file(
    context: &WorkspaceContext,
    file: &crate::sidecar::OpenedFile,
    relative: &str,
    absolute_path: &Path,
) -> Result<(ShelfFileType, Vec<u8>), String> {
    let metadata = fs::symlink_metadata(absolute_path).map_err(|error| {
        format!(
            "{} - could not classify working file {}: {error}",
            file.depot_path,
            absolute_path.display()
        )
    })?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "{} - symlink files are not supported by shelf archives",
            file.depot_path
        ));
    }
    let bytes = context
        .repository
        .read_worktree_bytes(Path::new(relative))
        .map_err(|error| error.to_string())?
        .ok_or_else(|| {
            format!(
                "{} - working file is missing; cannot save shelf",
                file.depot_path
            )
        })?;
    let file_type = match crate::workspace::classify_workspace_bytes(absolute_path, &bytes) {
        WorkspaceFileType::Text => ShelfFileType::Text,
        WorkspaceFileType::Binary => ShelfFileType::Binary,
        WorkspaceFileType::Symlink => {
            return Err(format!(
                "{} - symlink files are not supported by shelf archives",
                file.depot_path
            ));
        }
    };
    Ok((file_type, bytes))
}

pub(super) fn shelf_file_type(
    file: &crate::sidecar::OpenedFile,
    absolute_path: &Path,
) -> Result<ShelfFileType, String> {
    if file.action == "delete" {
        return match file.file_type.as_str() {
            "text" => Ok(ShelfFileType::Text),
            "binary" => Ok(ShelfFileType::Binary),
            other => Err(format!(
                "{} - unsupported shelf file type {other}",
                file.depot_path
            )),
        };
    }
    match classify_workspace_file(absolute_path).map_err(|error| {
        format!(
            "{} - could not classify working file {}: {error}",
            file.depot_path,
            absolute_path.display()
        )
    })? {
        WorkspaceFileType::Text => Ok(ShelfFileType::Text),
        WorkspaceFileType::Binary => Ok(ShelfFileType::Binary),
        WorkspaceFileType::Symlink => Err(format!(
            "{} - symlink files are not supported by shelf archives",
            file.depot_path
        )),
    }
}

fn resolve_shelf_head_blob(
    context: &WorkspaceContext,
    tree: &git2::Tree<'_>,
    head: git2::Oid,
    relative: &str,
    depot_path: &str,
) -> Result<(String, Vec<u8>), String> {
    if let Some((_, original)) = context
        .repository
        .read_blob_from_tree(tree, Path::new(relative))
        .map_err(|error| error.to_string())?
    {
        return Ok((relative.to_owned(), original));
    }

    if cfg!(windows) {
        let folded = normalize_workspace_path(relative);
        let entries = context
            .repository
            .list_tree(head)
            .map_err(|error| error.to_string())?;
        let mut matches = entries.into_iter().filter(|entry| {
            entry.kind == Some(git2::ObjectType::Blob)
                && normalize_workspace_path(&entry.path) == folded
        });
        let entry = matches.next();
        if entry.is_some() && matches.next().is_some() {
            return Err(format!(
                "{depot_path} - multiple HEAD paths match '{relative}'"
            ));
        }
        if let Some(entry) = entry {
            let canonical_relative = entry.path;
            let (_, original) = context
                .repository
                .read_blob_from_tree(tree, Path::new(&canonical_relative))
                .map_err(|error| error.to_string())?
                .ok_or_else(|| {
                    format!("{depot_path} - cannot read HEAD blob for shelf original")
                })?;
            return Ok((canonical_relative, original));
        }
    }

    Err(format!(
        "{depot_path} - cannot read HEAD blob for shelf original"
    ))
}

fn shelf_metadata(
    context: &WorkspaceContext,
    description: String,
) -> Result<ShelfMetadata, String> {
    let user = context
        .repository
        .local_config_value("user.name")
        .map_err(|error| error.to_string())?
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "soda".to_owned());
    let client = context
        .repository
        .local_config_value("pack.client")
        .map_err(|error| error.to_string())?
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "SODA-CLIENT".to_owned());
    let datime = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "system clock is before Unix epoch".to_owned())?
            .as_secs(),
    )
    .map_err(|_| "shelf timestamp exceeds supported range".to_owned())?;
    Ok(ShelfMetadata::new(
        "soda:0",
        user,
        client,
        datime,
        vec![description],
    ))
}

/// Stores a rename as an added file that names its source, and a deleted source.
fn shelf_move_records(
    context: &WorkspaceContext,
    state: &PendingState,
    source_cl: &str,
    file: &crate::sidecar::OpenedFile,
    relative: &str,
    head_tree: &git2::Tree<'_>,
    written: &std::collections::HashSet<String>,
) -> Result<Vec<ShelfFileRecord>, String> {
    let refused = |reason: &str| format!("{} - {reason}", file.depot_path);
    let moved_from = file
        .moved_from
        .as_deref()
        .ok_or_else(|| refused("the renamed file does not name its source"))?;
    let folded = normalize_workspace_path(&file.depot_path);
    let shared = state.changelists.iter().any(|(name, changelist)| {
        name != source_cl
            && changelist
                .files
                .iter()
                .any(|other| normalize_workspace_path(&other.depot_path) == folded)
    });
    let split = state
        .chunk_ownership
        .iter()
        .flatten()
        .filter(|(path, _)| normalize_workspace_path(path) == folded)
        .flat_map(|(_, assignments)| assignments)
        .any(|assignment| assignment.cl != source_cl);
    if shared || split {
        return Err(refused(
            "another changelist owns a part of this renamed file; assign the whole file to one changelist before you shelve it",
        ));
    }
    let source = crate::conflicts::depot_to_repo_relative(&format!(
        "//depot/{}",
        moved_from.replace('\\', "/")
    ));
    let mode = GitRepository::read_file_mode_from_tree(head_tree, Path::new(&source))
        .map_err(|error| error.to_string())?;
    // WHY: A restored file on Unix gets the default mode, so the executable bit would be lost.
    let supported = mode == crate::git_engine::GitFileMode::Regular
        || (cfg!(windows) && mode == crate::git_engine::GitFileMode::Executable);
    if !supported {
        return Err(refused(&format!(
            "a shelf cannot hold a renamed file with source mode {mode:?}"
        )));
    }
    let source_depot = format!("//depot/{source}");
    let source_folded = normalize_workspace_path(&source_depot);
    // The source path is absent, unless a second rename or a case-only rename uses it again.
    let reused = written.contains(&source_folded);
    if !reused && fs::symlink_metadata(context.repo_root.join(&source)).is_ok() {
        return Err(refused(&format!(
            "the rename source {source} exists again in the worktree; assign or remove it before you shelve the rename"
        )));
    }
    let (_, original) = context
        .repository
        .read_blob_from_tree(head_tree, Path::new(&source))
        .map_err(|error| error.to_string())?
        .ok_or_else(|| refused(&format!("HEAD does not have the rename source {source}")))?;
    let (file_type, changed) = read_and_classify_shelf_worktree_file(
        context,
        file,
        relative,
        &context.repo_root.join(relative),
    )?;
    let mut records = vec![ShelfFileRecord::new(
        ShelfAction::Add,
        file_type,
        format!("//depot/{relative}"),
        Some(changed),
        None,
    )
    .with_moved_from(source_depot.clone())];
    if !reused {
        let source_type = match crate::workspace::classify_workspace_bytes(
            context.repo_root.join(&source),
            &original,
        ) {
            WorkspaceFileType::Text => ShelfFileType::Text,
            WorkspaceFileType::Binary | WorkspaceFileType::Symlink => ShelfFileType::Binary,
        };
        let original = (source_type == ShelfFileType::Text).then_some(original);
        records.push(ShelfFileRecord::new(
            ShelfAction::Delete,
            source_type,
            source_depot,
            None,
            original,
        ));
    }
    Ok(records)
}

pub(super) fn build_shelf_archive(
    context: &WorkspaceContext,
    state: &PendingState,
    source_cl: &str,
) -> Result<ShelfArchive, String> {
    let changelist = state
        .changelists
        .get(source_cl)
        .ok_or_else(|| format!("changelist '{source_cl}' does not exist"))?;
    let mut files = changelist.files.iter().collect::<Vec<_>>();
    files.sort_by(|left, right| left.depot_path.cmp(&right.depot_path));
    // Refuse before the files are read, because a large changelist takes many seconds to read.
    if let Some(file) = files.iter().find(|file| {
        !matches!(
            file.action.as_str(),
            "add" | "edit" | "delete" | "move" | crate::remove_ops::UNTRACK_ACTION
        )
    }) {
        return Err(format!(
            "{} - shelf save does not support action '{}'",
            file.depot_path, file.action
        ));
    }
    let _sample = crate::perf::sample("shelf:collect-files");

    let mut metadata = shelf_metadata(context, changelist.description.clone())?;
    if let Some(block) = changelist
        .blocks
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find(|block| block.op == "submit")
    {
        metadata
            .provenance
            .insert("BlockedOperations".to_owned(), "submit".to_owned());
        if let Some(reason) = &block.reason {
            metadata
                .provenance
                .insert("BlockSubmitReason".to_owned(), reason.clone());
        }
    }

    if let Some(head) = context
        .repository
        .optional_head_commit()
        .map_err(|error| error.to_string())?
    {
        metadata
            .provenance
            .insert(shelf::BASE_COMMIT.to_owned(), head.to_string());
    }

    let needs_head_tree = files
        .iter()
        .any(|file| matches!(file.action.as_str(), "edit" | "delete" | "move"));
    let head_commit = if needs_head_tree {
        Some(
            context
                .repository
                .head_commit()
                .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    let head_tree = if let Some(head) = head_commit {
        Some(
            context
                .repository
                .tree_for_commit(head)
                .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    let mut checkout_session = None;
    let written = files
        .iter()
        .filter(|file| file.action != "delete")
        .map(|file| normalize_workspace_path(&file.depot_path))
        .collect::<std::collections::HashSet<_>>();

    let mut records = Vec::with_capacity(files.len());
    for file in files {
        if file.action == crate::remove_ops::UNTRACK_ACTION {
            return Err(format!(
                "{} - keep-local removals (untrack) cannot be shelved; submit or revert them first",
                file.depot_path
            ));
        }
        let mut relative =
            repo_relative_argument_preserving_case(&context.repo_root, &file.workspace_path)
                .map_err(|error| match error {
                    CliCommandError::Invalid(message) | CliCommandError::Failed(message) => message,
                    CliCommandError::FailedWithHint { error, hint }
                    | CliCommandError::FailedWithDetail { error, hint, .. } => {
                        format!("{error} {hint}")
                    }
                })?;
        let absolute_path = context.repo_root.join(&relative);
        if file.action == "move" {
            let tree = head_tree.as_ref().ok_or_else(|| {
                format!("{} - cannot read HEAD for a renamed file", file.depot_path)
            })?;
            records.extend(shelf_move_records(
                context, state, source_cl, file, &relative, tree, &written,
            )?);
            continue;
        }
        let (file_type, changed, original) = match file.action.as_str() {
            "add" => {
                let (file_type, changed) = read_and_classify_shelf_worktree_file(
                    context,
                    file,
                    &relative,
                    &absolute_path,
                )?;
                (file_type, Some(changed), None)
            }
            "edit" => {
                let (file_type, worktree) = read_and_classify_shelf_worktree_file(
                    context,
                    file,
                    &relative,
                    &absolute_path,
                )?;
                let tree = head_tree.as_ref().ok_or_else(|| {
                    format!(
                        "{} - cannot read HEAD blob for shelf original",
                        file.depot_path
                    )
                })?;
                let head_commit = head_commit.ok_or_else(|| {
                    format!(
                        "{} - cannot read HEAD blob for shelf original",
                        file.depot_path
                    )
                })?;
                let (canonical_relative, original) = resolve_shelf_head_blob(
                    context,
                    tree,
                    head_commit,
                    &relative,
                    &file.depot_path,
                )?;
                relative = canonical_relative;
                let assignments = state
                    .chunk_ownership
                    .as_ref()
                    .and_then(|ownership| {
                        if let Some(assignments) = ownership.get(&file.depot_path) {
                            return Some(assignments.clone());
                        }
                        if cfg!(windows) {
                            let folded = normalize_workspace_path(&file.depot_path);
                            return ownership
                                .iter()
                                .find(|(key, _)| normalize_workspace_path(key) == folded)
                                .map(|(_, assignments)| assignments.clone());
                        }
                        None
                    })
                    .unwrap_or_default();
                let changed = if file.file_type == "text" && !assignments.is_empty() {
                    let session = match checkout_session.as_mut() {
                        Some(session) => session,
                        None => checkout_session.insert(
                            context
                                .repository
                                .checkout_worktree_form_session()
                                .map_err(|error| error.to_string())?,
                        ),
                    };
                    let head = session
                        .worktree_form_from_bytes(Path::new(&relative), &original)
                        .map_err(|error| error.to_string())?;
                    crate::chunks::materialize_excluding_changelist_strict(
                        &head,
                        &worktree,
                        &assignments,
                        source_cl,
                        DEFAULT_CHANGELIST,
                    )
                    .map_err(|unresolved_chunks| {
                        format!(
                            "{} - {unresolved_chunks} unresolved chunk(s) prevent strict shelf save for changelist '{source_cl}'",
                            file.depot_path
                        )
                    })?;
                    crate::chunks::materialize_with_ownership(
                        &head,
                        &worktree,
                        &assignments,
                        source_cl,
                        DEFAULT_CHANGELIST,
                    )
                } else {
                    worktree
                };
                (file_type, Some(changed), Some(original))
            }
            "delete" => {
                let file_type = shelf_file_type(file, &absolute_path)?;
                if matches!(file_type, ShelfFileType::Binary) {
                    // WHY: DPK binary delete records require OCD `___` (no `original` facet payload).
                    (file_type, None, None)
                } else {
                    let tree = head_tree.as_ref().ok_or_else(|| {
                        format!(
                            "{} - cannot read HEAD blob for shelf original",
                            file.depot_path
                        )
                    })?;
                    let head_commit = head_commit.ok_or_else(|| {
                        format!(
                            "{} - cannot read HEAD blob for shelf original",
                            file.depot_path
                        )
                    })?;
                    let (canonical_relative, original) = resolve_shelf_head_blob(
                        context,
                        tree,
                        head_commit,
                        &relative,
                        &file.depot_path,
                    )?;
                    relative = canonical_relative;
                    (file_type, None, Some(original))
                }
            }
            action => {
                let _ = shelf_file_type(file, &absolute_path)?;
                return Err(format!(
                    "{} - shelf save does not support action '{action}'",
                    file.depot_path
                ));
            }
        };
        let action = match file.action.as_str() {
            "add" => ShelfAction::Add,
            "edit" => ShelfAction::Edit,
            "delete" => ShelfAction::Delete,
            _ => unreachable!("unsupported shelf action was rejected above"),
        };
        let depot_path = format!("//depot/{relative}");
        records.push(ShelfFileRecord::new(
            action, file_type, depot_path, changed, original,
        ));
    }

    crate::perf::event("shelf:files", records.len());
    let size = |bytes: &Option<Vec<u8>>| bytes.as_ref().map_or(0, Vec::len);
    let bytes = records
        .iter()
        .map(|file| size(&file.changed) + size(&file.original))
        .sum();
    crate::perf::event("shelf:bytes", bytes);
    Ok(ShelfArchive::new(metadata, records))
}

fn guarded_shelf_error(error: crate::locks::GuardedError<CliCommandError>) -> CliCommandError {
    match error {
        crate::locks::GuardedError::Operation(command_error) => command_error,
        crate::locks::GuardedError::Acquire(lock_error)
        | crate::locks::GuardedError::Compromised(lock_error) => {
            CliCommandError::Failed(lock_error.to_string())
        }
        crate::locks::GuardedError::Release(release_error) => {
            CliCommandError::Failed(release_error.to_string())
        }
    }
}

fn publish_shelf(
    paths: &WorkspacePaths,
    source_cl: &str,
    timestamp: &str,
    archive: &ShelfArchive,
) -> Result<String, CliCommandError> {
    let manifest = shelf_manifest::read_manifest(paths)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let shelf_id = shelf::mint_shelf_id(|candidate| {
        manifest.shelves.contains_key(candidate) || paths.shelf_archive_path(candidate).exists()
    });
    shelf::write_shelf_archive(paths, &shelf_id, archive)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    shelf_manifest::upsert_manifest_entry(
        paths,
        ShelfManifestEntry {
            id: shelf_id.clone(),
            source_cl: source_cl.to_owned(),
            name: source_cl.to_owned(),
            timestamp: timestamp.to_owned(),
            extra: BTreeMap::new(),
        },
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(shelf_id)
}

/// Turns work that undo or redo set aside into a shelf. It changes no file in the worktree, so
/// `sd shelf restore` stays the only place that merges the work and handles conflicts.
pub(super) fn run_recovery_shelve(
    args: &[String],
    repo_root: &Path,
) -> Result<Value, CliCommandError> {
    let [event_id] = args else {
        return Err(CliCommandError::Invalid(
            "usage: recovery shelve <event-id>".to_owned(),
        ));
    };
    let context = workspace_context_with_repository_and_barrier(repo_root, None)?;
    let timestamp = timestamp_now()?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let failed = |error: String| CliCommandError::Failed(error);
    let history = read_history(context.store.undo_history_path())
        .map_err(|error| failed(error.to_string()))?;
    let entry = history
        .stashes
        .unwrap_or_default()
        .into_iter()
        .find(|entry| entry.event_id == *event_id)
        .ok_or_else(|| {
            failed(format!(
                "no work is set aside for event '{event_id}'. Run 'sd recovery scan' to list it"
            ))
        })?;
    let files =
        crate::ops::set_aside::changed_files(&context.repository, &entry).map_err(failed)?;
    if files.is_empty() {
        return Err(failed(format!(
            "the work that was set aside for event '{event_id}' has no file changes"
        )));
    }
    let description = format!("Work that {} {event_id} set aside.", entry.command);
    let archive = ShelfArchive::new(
        shelf_metadata(&context, description).map_err(failed)?,
        files,
    );
    let source_cl = "set-aside";
    let resource = crate::locks::LockResource::repo_shelves(context.store.workspace_root());
    let shelf_id =
        crate::locks::run_guarded_resource(&resource, crate::locks::LockOptions::default(), || {
            publish_shelf(&paths, source_cl, &timestamp, &archive)
        })
        .map_err(guarded_shelf_error)?;
    // INVARIANT: The shelf was written and read back before the only other copy goes away.
    crate::undo::remove_set_aside(
        context.store.undo_history_path(),
        context.store.undo_lock_path(),
        context.store.undo_snapshot_root(),
        event_id,
    )
    .map_err(|error| {
        failed(format!(
            "shelf {shelf_id} was saved, but the set-aside entry stays: {error}"
        ))
    })?;
    Ok(json!([{
        "action": "shelved",
        "id": shelf_id,
        "sourceCl": source_cl,
        "eventId": event_id,
        "fileCount": archive.files.len(),
        "restoreCommand": format!("sd shelf restore {shelf_id}"),
    }]))
}

#[cfg(test)]
pub(super) fn run_shelf_save_with_lock_options(
    args: &[String],
    repo_root: &Path,
    lock_options: crate::locks::LockOptions,
) -> Result<Value, CliCommandError> {
    run_shelf_save_with_lock_options_and_repository(args, repo_root, lock_options, None, false)
}

fn run_shelf_save_with_lock_options_and_repository(
    args: &[String],
    repo_root: &Path,
    lock_options: crate::locks::LockOptions,
    discovered_repository: Option<GitRepository>,
    enforce_barrier: bool,
) -> Result<Value, CliCommandError> {
    let explicit = match args {
        [] => None,
        [changelist] => Some(changelist.as_str()),
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: shelf save [cl]".to_owned(),
            ));
        }
    };
    if let Some(raw) = explicit {
        validate_changelist_name(raw.trim())
            .map_err(|error| CliCommandError::Invalid(error.to_string()))?;
    }
    let context = if enforce_barrier {
        workspace_context_with_repository_and_barrier(repo_root, discovered_repository)?
    } else {
        workspace_context(repo_root)?
    };
    let timestamp = timestamp_now()?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let resources = [
        crate::locks::LockResource::worktree(context.store.workspace_root(), &context.worktree),
        crate::locks::LockResource::repo_shelves(context.store.workspace_root()),
    ];
    let needs_auto_discover =
        explicit.is_none() || explicit.map(str::trim) == Some(DEFAULT_CHANGELIST);
    let publication = crate::locks::run_guarded_resources(
        &resources,
        lock_options,
        || -> Result<(String, bool, String, ShelfArchive), CliCommandError> {
            let mut state = context
                .store
                .read(timestamp.clone())
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let before_default_count = state
                .changelists
                .get(DEFAULT_CHANGELIST)
                .map_or(0, |changelist| changelist.files.len());
            if needs_auto_discover {
                reconcile_auto_discovered_files(&context, &mut state, &timestamp)?;
            }
            let reconciled_auto_discovered = state
                .changelists
                .get(DEFAULT_CHANGELIST)
                .map_or(0, |changelist| changelist.files.len())
                > before_default_count;
            let (source_cl, inferred) = resolve_shelf_changelist(&state, explicit)?;
            crate::snapshot::assert_native_ownership_supported(&state)
                .map_err(CliCommandError::Failed)?;
            let archive = build_shelf_archive(&context, &state, &source_cl)
                .map_err(CliCommandError::Failed)?;
            if archive.files.is_empty() {
                return Err(CliCommandError::Invalid(format!(
                    "changelist '{source_cl}' has no opened files"
                )));
            }
            let shelf_id = publish_shelf(&paths, &source_cl, &timestamp, &archive)?;
            if reconciled_auto_discovered && source_cl == DEFAULT_CHANGELIST {
                // WHY: Persist reconciled `default` entries after archive/manifest writes so `revert_shelved_files` sees matching targets without mutating `pending.json` on DPK failure.
                context
                    .store
                    .write_pending_state(&state)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            }
            Ok((source_cl, inferred, shelf_id, archive))
        },
    )
    .map_err(guarded_shelf_error)?;
    let (source_cl, inferred, shelf_id, archive) = publication;

    let targets = context
        .store
        .revert_shelved_files_with_repository(
            &context.repo_root,
            &source_cl,
            &archive,
            &timestamp,
            &context.repository,
        )
        .map_err(|error| {
            CliCommandError::Failed(format!(
                "shelf {shelf_id} was published but cleanup failed: {error}"
            ))
        })?;
    let opened_count = archive.opened_files().count();
    if targets.len() != opened_count {
        return Err(CliCommandError::Failed(format!(
            "shelf {shelf_id} was published but cleanup reverted {} of {} opened files",
            targets.len(),
            opened_count
        )));
    }
    verify_shelf_cleanup(&context, &source_cl, &archive, &targets).map_err(|error| {
        CliCommandError::Failed(format!(
            "shelf {shelf_id} was saved but cleanup verification failed: {error}"
        ))
    })?;
    Ok(json!([{
        "action": "shelved",
        "id": shelf_id,
        "sourceCl": source_cl,
        "fileCount": opened_count,
        "inferred": inferred,
    }]))
}

pub(super) fn verify_shelf_cleanup(
    context: &WorkspaceContext,
    source_cl: &str,
    archive: &ShelfArchive,
    reverted: &[workspace_ops::RevertResult],
) -> Result<(), String> {
    let _sample = crate::perf::sample("shelf:verify");
    let context_root = &context.repo_root;
    let state = context
        .store
        .read("shelf-cleanup-verification")
        .map_err(|error| error.to_string())?;
    if state
        .changelists
        .get(source_cl)
        .is_some_and(|changelist| !changelist.files.is_empty())
    {
        return Err(format!(
            "source changelist '{source_cl}' still has opened files"
        ));
    }
    let needs_head_tree = archive
        .files
        .iter()
        .any(|file| matches!(file.action, DpkAction::Edit | DpkAction::Delete));
    let head_tree = if needs_head_tree {
        let head = context
            .repository
            .head_commit()
            .map_err(|error| error.to_string())?;
        Some(
            context
                .repository
                .tree_for_commit(head)
                .map_err(|error| error.to_string())?,
        )
    } else {
        None
    };
    let sources = archive
        .files
        .iter()
        .filter_map(|file| file.moved_from.as_deref())
        .map(normalize_workspace_path)
        .collect::<std::collections::HashSet<_>>();
    let mut reverted_by_path = std::collections::HashMap::with_capacity(reverted.len());
    for result in reverted {
        reverted_by_path.insert(
            normalize_workspace_path(&result.target.file.workspace_path),
            result,
        );
    }
    // WHY: The first read of a file that was just written can wait 9 ms for a virus scanner. One
    // thread took 27 s for 3,000 files.
    let restored = crate::parallel::map_ordered(&archive.files, |file| {
        if matches!(file.action, DpkAction::Add) {
            return Ok(None);
        }
        let relative = crate::conflicts::depot_to_repo_relative(&file.depot_path);
        match std::fs::read(context_root.join(relative)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("could not read {}: {error}", file.depot_path)),
        }
    });
    for (file, restored) in archive.files.iter().zip(restored) {
        let relative = crate::conflicts::depot_to_repo_relative(&file.depot_path);
        let normalized_relative = normalize_workspace_path(&relative);
        let path = Path::new(&relative);
        match file.action {
            // A second rename or a case-only rename put HEAD content back at this path.
            DpkAction::Add if sources.contains(&normalize_workspace_path(&file.depot_path)) => {}
            // The rename replaced a tracked file, and the cleanup brought that file back.
            DpkAction::Add
                if reverted_by_path
                    .get(&normalized_relative)
                    .is_some_and(|result| result.replacement.is_some()) => {}
            DpkAction::Add => {
                if !matches!(
                    context
                        .repository
                        .read_worktree_file_mode(path)
                        .map_err(|error| error.to_string())?,
                    crate::git_engine::GitFileMode::Missing
                ) {
                    return Err(format!(
                        "added file {} remains in the worktree",
                        file.depot_path
                    ));
                }
            }
            DpkAction::Edit | DpkAction::Delete => {
                let actual = restored?.ok_or_else(|| {
                    format!("tracked file {} is missing after cleanup", file.depot_path)
                })?;
                let source_form;
                let expected = if sources.contains(&normalize_workspace_path(&file.depot_path)) {
                    source_form = context
                        .repository
                        .read_head_worktree_form(path)
                        .map_err(|error| error.to_string())?;
                    source_form.as_deref()
                } else {
                    reverted_by_path
                        .get(&normalized_relative)
                        .copied()
                        .ok_or_else(|| {
                            format!("no revert result was recorded for {}", file.depot_path)
                        })?
                        .replacement
                        .as_deref()
                }
                .ok_or_else(|| format!("revert did not restore bytes for {}", file.depot_path))?;
                if actual != expected {
                    return Err(format!(
                        "tracked file {} does not match restored bytes",
                        file.depot_path
                    ));
                }
                let tree = head_tree.as_ref().ok_or_else(|| {
                    format!(
                        "could not read HEAD tree to verify mode for {}",
                        file.depot_path
                    )
                })?;
                let expected_mode = GitRepository::read_file_mode_from_tree(tree, path)
                    .map_err(|error| error.to_string())?;
                let actual_mode = context
                    .repository
                    .read_worktree_file_mode(path)
                    .map_err(|error| error.to_string())?;
                if actual_mode != expected_mode {
                    return Err(format!(
                        "tracked file {} does not match restored HEAD mode",
                        file.depot_path
                    ));
                }
            }
            _ => unreachable!("shelf archives reject unsupported actions"),
        }
    }
    Ok(())
}

pub(super) fn resolve_shelf_id(
    explicit: Option<&str>,
    manifest: &shelf_manifest::ShelfManifest,
) -> Result<(String, bool), CliCommandError> {
    if let Some(raw) = explicit {
        let id = raw.trim();
        if !shelf::is_valid_shelf_id(id) {
            return Err(CliCommandError::Invalid(format!("invalid shelf id {id}")));
        }
        return Ok((id.to_owned(), false));
    }
    let ids = manifest.shelves.keys().cloned().collect::<Vec<_>>();
    match ids.as_slice() {
        [id] => Ok((id.clone(), true)),
        [] => Err(CliCommandError::Invalid("no shelf to show".to_owned())),
        _ => Err(CliCommandError::Invalid(format!(
            "ambiguous shelf; candidates: {}",
            ids.join(", ")
        ))),
    }
}

fn run_shelf_list_with_repository(
    repo_root: &Path,
    discovered_repository: Option<GitRepository>,
) -> Result<Value, CliCommandError> {
    let context = workspace_context_with_repository_and_barrier(repo_root, discovered_repository)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let manifest = shelf_manifest::read_manifest(&paths)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let mut records = Vec::with_capacity(manifest.shelves.len());
    for entry in manifest.shelves.values() {
        let archive = shelf::read_shelf_archive(&paths, &entry.id)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        records.push(json!({
            "id": entry.id,
            "sourceCl": entry.source_cl,
            "fileCount": archive.opened_files().count(),
            "description": archive.metadata.descriptions.join("\n"),
        }));
    }
    Ok(Value::Array(records))
}

fn run_shelf_show_with_repository(
    args: &[String],
    repo_root: &Path,
    discovered_repository: Option<GitRepository>,
) -> Result<Value, CliCommandError> {
    let explicit = match args {
        [] => None,
        [id] => Some(id.as_str()),
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: shelf show [id]".to_owned(),
            ))
        }
    };
    let context = workspace_context_with_repository_and_barrier(repo_root, discovered_repository)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let manifest = shelf_manifest::read_manifest(&paths)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let (shelf_id, inferred) = resolve_shelf_id(explicit, &manifest)?;
    let Some(entry) = manifest.shelves.get(&shelf_id) else {
        return Err(CliCommandError::Failed(format!("no shelf {shelf_id}")));
    };
    let archive = shelf::read_shelf_archive(&paths, &shelf_id)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let mut files = archive.opened_files().collect::<Vec<_>>();
    files.sort_by(|left, right| left.depot_path.cmp(&right.depot_path));
    Ok(Value::Array(
        files
            .into_iter()
            .map(|file| {
                let mut value = json!({
                    "id": shelf_id,
                    "sourceCl": entry.source_cl,
                    "path": crate::conflicts::depot_to_repo_relative(&file.depot_path),
                    "action": file.action.as_str(),
                    "type": file.file_type.as_str(),
                    "inferred": inferred,
                });
                if let Some(source) = &file.moved_from {
                    value["action"] = json!("move");
                    value["oldPath"] = json!(crate::conflicts::depot_to_repo_relative(source));
                }
                value
            })
            .collect(),
    ))
}

#[cfg(test)]
pub(super) fn run_shelf_delete_with_lock_options(
    args: &[String],
    repo_root: &Path,
    lock_options: crate::locks::LockOptions,
) -> Result<Value, CliCommandError> {
    run_shelf_delete_with_lock_options_and_repository(args, repo_root, lock_options, None, false)
}

fn run_shelf_delete_with_lock_options_and_repository(
    args: &[String],
    repo_root: &Path,
    lock_options: crate::locks::LockOptions,
    discovered_repository: Option<GitRepository>,
    enforce_barrier: bool,
) -> Result<Value, CliCommandError> {
    let [id] = args else {
        return Err(CliCommandError::Invalid(
            "usage: shelf delete <id>".to_owned(),
        ));
    };
    if !shelf::is_valid_shelf_id(id) {
        return Err(CliCommandError::Invalid(format!("invalid shelf id {id}")));
    }
    let paths = if enforce_barrier {
        let context =
            workspace_context_with_repository_and_barrier(repo_root, discovered_repository)?;
        WorkspacePaths::new(context.store.workspace_root())
    } else {
        crate::workspace_init::workspace_paths_for_repo_domain(repo_root, timestamp_now()?)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
    };
    let shelves_lock = crate::locks::LockResource::repo_shelves(paths.root());
    let source_cl = crate::locks::run_guarded_resource(
        &shelves_lock,
        lock_options,
        || -> Result<String, String> {
            let manifest =
                shelf_manifest::read_manifest(&paths).map_err(|error| error.to_string())?;
            let source_cl = manifest
                .shelves
                .get(id)
                .map(|entry| entry.source_cl.clone())
                .unwrap_or_default();
            shelf::read_shelf_archive(&paths, id).map_err(|error| error.to_string())?;
            shelf::remove_shelf_archive(&paths, id).map_err(|error| error.to_string())?;
            shelf_manifest::remove_manifest_entry(&paths, id).map_err(|error| error.to_string())?;
            Ok(source_cl)
        },
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(json!([{
        "id": id,
        "sourceCl": source_cl,
        "deleted": true,
    }]))
}

use super::*;

pub fn snapshot_manifest_path(snapshot: impl AsRef<Path>) -> PathBuf {
    let snapshot = snapshot.as_ref();
    if snapshot
        .file_name()
        .is_some_and(|name| name == "manifest.json")
    {
        snapshot.to_path_buf()
    } else {
        snapshot.join("manifest.json")
    }
}

fn is_manifest_file(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "manifest.json")
}

fn read_image_manifest(path: &Path) -> Result<SnapshotManifest, UndoError> {
    let manifest = image::Image::load(path)?.manifest();
    validate_manifest(path, &manifest)?;
    Ok(manifest)
}

pub fn read_snapshot_manifest(snapshot: impl AsRef<Path>) -> Result<SnapshotManifest, UndoError> {
    if snapshot.as_ref().is_file() && !is_manifest_file(snapshot.as_ref()) {
        return read_image_manifest(snapshot.as_ref());
    }
    let (mut manifest, counts) = read_snapshot_manifest_metadata(snapshot.as_ref())?;
    let path = snapshot_manifest_path(snapshot);
    let root = path.parent().ok_or_else(|| {
        validation(
            &path,
            "snapshot",
            "manifest needs a parent directory".to_owned(),
        )
    })?;
    manifest.workspace_files = snapshot_payload_references(root, "workspace")?;
    manifest.worktree_files = snapshot_payload_references(root, "worktree")?;
    validate_snapshot_count(
        &path,
        "workspaceFiles",
        counts.workspace_files,
        manifest.workspace_files.len(),
    )?;
    validate_snapshot_count(
        &path,
        "worktreeFiles",
        counts.worktree_files,
        manifest.worktree_files.len(),
    )?;
    let sidequests_path = root.join("sidequests.json");
    let (sidequests, existed) = sidecar::read_json_strict(&sidequests_path, Value::Null)?;
    let actual_sidequests = if existed {
        manifest.sidequests = vec![snapshot_payload_reference(root, &sidequests_path)?];
        snapshot_sidequest_count(&sidequests_path, &sidequests)?
    } else {
        0
    };
    validate_snapshot_count(&path, "sidequests", counts.sidequests, actual_sidequests)?;
    Ok(manifest)
}

pub(super) fn read_snapshot_manifest_metadata(
    snapshot: impl AsRef<Path>,
) -> Result<(SnapshotManifest, SnapshotFileCounts), UndoError> {
    if snapshot.as_ref().is_file() && !is_manifest_file(snapshot.as_ref()) {
        let manifest = read_image_manifest(snapshot.as_ref())?;
        let counts = SnapshotFileCounts {
            workspace_files: manifest.workspace_files.len(),
            worktree_files: manifest.worktree_files.len(),
            sidequests: manifest.sidequests.len(),
        };
        return Ok((manifest, counts));
    }
    let path = snapshot_manifest_path(snapshot);
    let (mut value, existed) = sidecar::read_json_strict(&path, Value::Null)?;
    if !existed {
        return Err(UndoError::MissingSnapshotManifest { path });
    }
    if value.get("workspaceFiles").is_some_and(Value::is_array)
        || value.get("worktreeFiles").is_some_and(Value::is_array)
        || value.get("sidequests").is_some_and(Value::is_array)
    {
        return Err(validation(
            &path,
            "workspaceFiles",
            "legacy array-format undo snapshot manifest is unsupported; run `sd doctor fix` to migrate"
                .to_owned(),
        ));
    }
    let counts = sidecar::parse_json_value::<SnapshotFileCounts>(&path, &value)?;
    for field in ["workspaceFiles", "worktreeFiles", "sidequests"] {
        value[field] = Value::Array(Vec::new());
    }
    let manifest = sidecar::parse_json_value(&path, &value)?;
    validate_manifest(&path, &manifest)?;
    Ok((manifest, counts))
}

pub(crate) fn inspect_legacy_undo_snapshot_manifests(
    paths: &crate::workspace_paths::WorkspacePaths,
) -> Result<Vec<PathBuf>, UndoError> {
    let snapshots_root = paths.journal_undo_snapshots_root();
    let entries = match fs::read_dir(&snapshots_root) {
        Ok(entries) => entries,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(SidecarError::Read {
                path: snapshots_root,
                source,
            }
            .into())
        }
    };
    let mut legacy = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let manifest_path = entry.path().join("manifest.json");
        let (value, existed) = sidecar::read_json_strict(&manifest_path, Value::Null)?;
        if !existed {
            continue;
        }
        if value.get("workspaceFiles").is_some_and(Value::is_array)
            || value.get("worktreeFiles").is_some_and(Value::is_array)
            || value.get("sidequests").is_some_and(Value::is_array)
        {
            let manifest: SnapshotManifest = sidecar::parse_json_value(&manifest_path, &value)?;
            validate_manifest(&manifest_path, &manifest)?;
            legacy.push(manifest_path);
        }
    }
    legacy.sort();
    Ok(legacy)
}

pub(crate) fn migrate_legacy_undo_snapshot_manifests_for_doctor(
    paths: &crate::workspace_paths::WorkspacePaths,
) -> Result<Vec<PathBuf>, UndoError> {
    let legacy = inspect_legacy_undo_snapshot_manifests(paths)?;
    for manifest_path in &legacy {
        let (value, existed) = sidecar::read_json_strict(manifest_path, Value::Null)?;
        if !existed {
            continue;
        }
        let manifest: SnapshotManifest = sidecar::parse_json_value(manifest_path, &value)?;
        validate_manifest(manifest_path, &manifest)?;
        let snapshot_dir = manifest_path.parent().ok_or_else(|| {
            validation(
                manifest_path,
                "snapshot",
                "manifest needs a parent directory".to_owned(),
            )
        })?;
        write_snapshot_manifest(snapshot_dir, &manifest)?;
    }
    Ok(legacy)
}

pub(super) fn snapshot_payload_references(
    root: &Path,
    group: &str,
) -> Result<Vec<UndoSnapshotRef>, UndoError> {
    fn collect(
        root: &Path,
        directory: &Path,
        references: &mut Vec<UndoSnapshotRef>,
    ) -> Result<(), UndoError> {
        let kind = match fs::symlink_metadata(directory) {
            Ok(metadata) => metadata.file_type(),
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(SidecarError::Read {
                    path: directory.to_path_buf(),
                    source,
                }
                .into())
            }
        };
        if !kind.is_dir() {
            return Err(validation(
                directory,
                "snapshotFile",
                "snapshot payload group must be a directory".to_owned(),
            ));
        }
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(SidecarError::Read {
                    path: directory.to_path_buf(),
                    source,
                }
                .into())
            }
        };
        for entry in entries {
            let entry = entry.map_err(|source| SidecarError::Read {
                path: directory.to_path_buf(),
                source,
            })?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|source| SidecarError::Read {
                path: path.clone(),
                source,
            })?;
            if kind.is_dir() {
                collect(root, &path, references)?;
            } else if kind.is_file() {
                references.push(snapshot_payload_reference(root, &path)?);
            } else {
                return Err(validation(
                    &path,
                    "snapshotFile",
                    "snapshot payload must be a regular file".to_owned(),
                ));
            }
        }
        Ok(())
    }
    let mut references = Vec::new();
    collect(root, &root.join(group), &mut references)?;
    references.sort_by(|left, right| left.rel.cmp(&right.rel));
    Ok(references)
}

pub(super) fn snapshot_payload_reference(
    root: &Path,
    path: &Path,
) -> Result<UndoSnapshotRef, UndoError> {
    let kind = fs::symlink_metadata(path)
        .map_err(|source| SidecarError::Read {
            path: path.to_path_buf(),
            source,
        })?
        .file_type();
    if !kind.is_file() {
        return Err(validation(
            path,
            "snapshotFile",
            "snapshot payload must be a regular file".to_owned(),
        ));
    }
    let relative = path.strip_prefix(root).map_err(|_| {
        validation(
            path,
            "snapshotFile",
            "payload must be inside the snapshot".to_owned(),
        )
    })?;
    let relative = relative
        .to_str()
        .ok_or_else(|| {
            validation(
                path,
                "snapshotFile",
                "payload path must be UTF-8".to_owned(),
            )
        })?
        .replace('\\', "/");
    validate_archive_path(&relative)
        .map_err(|error| validation(path, "snapshotFile", error.to_string()))?;
    let bytes = fs::read(path).map_err(|source| SidecarError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let bytes = if relative == "workspace/streams.json" {
        canonical_json_bytes(&bytes)
    } else {
        bytes
    };
    Ok(UndoSnapshotRef {
        file: root.to_string_lossy().into_owned(),
        state_hash: hash_snapshot_entries([SnapshotHashEntry::new(relative.clone(), bytes)], None),
        rel: relative,
    })
}

pub(super) fn snapshot_sidequest_count(path: &Path, value: &Value) -> Result<usize, UndoError> {
    value
        .get("sidequests")
        .and_then(Value::as_object)
        .map(|entries| entries.len())
        .ok_or_else(|| {
            validation(
                path,
                "sidequests",
                "snapshot sidequests must contain an object".to_owned(),
            )
        })
}

pub(super) fn validate_snapshot_count(
    path: &Path,
    field: &'static str,
    expected: usize,
    actual: usize,
) -> Result<(), UndoError> {
    if actual != expected {
        return Err(validation(
            path,
            field,
            format!("snapshot records {expected} entries but contains {actual}"),
        ));
    }
    Ok(())
}

pub fn write_snapshot_manifest(
    snapshot: impl AsRef<Path>,
    manifest: &SnapshotManifest,
) -> Result<(), UndoError> {
    let path = snapshot_manifest_path(snapshot);
    validate_manifest(&path, manifest)?;
    let sidequests = if manifest.sidequests.is_empty() {
        0
    } else {
        let sidequests_path = path
            .parent()
            .ok_or_else(|| {
                validation(
                    &path,
                    "snapshot",
                    "manifest needs a parent directory".to_owned(),
                )
            })?
            .join("sidequests.json");
        let (value, existed) = sidecar::read_json_strict(&sidequests_path, Value::Null)?;
        if !existed {
            return Err(validation(
                &sidequests_path,
                "sidequests",
                "snapshot sidequest payload is missing".to_owned(),
            ));
        }
        snapshot_sidequest_count(&sidequests_path, &value)?
    };
    let mut value = serde_json::to_value(manifest).map_err(|source| SidecarError::Write {
        path: path.clone(),
        source: Box::new(source),
    })?;
    value["workspaceFiles"] = Value::from(manifest.workspace_files.len());
    value["worktreeFiles"] = Value::from(manifest.worktree_files.len());
    value["sidequests"] = Value::from(sidequests);
    if let Some(root) = path.parent() {
        if let Some(payload_bytes) = measure_declared_payload_bytes(root, manifest) {
            value["totalBytes"] = Value::from(payload_bytes);
            if let Ok(serialized) = serde_json::to_vec_pretty(&value) {
                value["totalBytes"] =
                    Value::from(payload_bytes.saturating_add(serialized.len() as u64 + 1));
            }
        }
    }
    sidecar::write_json_atomic(&path, &value)?;
    Ok(())
}

fn measure_declared_payload_bytes(root: &Path, manifest: &SnapshotManifest) -> Option<u64> {
    let mut total = 0u64;
    for reference in manifest
        .workspace_files
        .iter()
        .chain(manifest.worktree_files.iter())
        .chain(manifest.sidequests.iter())
    {
        let target = reference
            .rel
            .split('/')
            .fold(root.to_path_buf(), |acc, part| acc.join(part));
        let meta = fs::metadata(&target).ok()?;
        if !meta.is_file() {
            return None;
        }
        total = total.saturating_add(meta.len());
    }
    Some(total)
}

pub(super) fn read_persisted_snapshot_bytes(snapshot: &Path) -> Option<u64> {
    let manifest_path = snapshot_manifest_path(snapshot);
    let raw = fs::read(&manifest_path).ok()?;
    let value: Value = serde_json::from_slice(&raw).ok()?;
    value.get("totalBytes").and_then(Value::as_u64)
}

pub(super) fn validate_history(path: &Path, history: &UndoHistory) -> Result<(), UndoError> {
    validate_version(path, history.version, UNDO_VERSION)?;
    for operation in history.undo.iter().chain(history.redo.iter()) {
        validate_operation(path, operation)?;
    }
    if let Some(stashes) = &history.stashes {
        for stash in stashes {
            validate_stash(path, stash)?;
        }
    }
    Ok(())
}

pub(super) fn validate_operation(path: &Path, operation: &UndoOperation) -> Result<(), UndoError> {
    validate_non_empty(path, "eventId", &operation.event_id)?;
    validate_non_empty(path, "command", &operation.command)?;
    validate_non_empty(path, "worktree", &operation.worktree)?;
    validate_non_empty(path, "recordedAt", &operation.recorded_at)?;
    validate_snapshot_ref(path, "before", &operation.before)?;
    validate_snapshot_ref(path, "after", &operation.after)?;
    if let Some(stash) = &operation.stash {
        validate_snapshot_ref(path, "stash", stash)?;
    }
    Ok(())
}

pub(super) fn validate_stash(path: &Path, stash: &UndoStashEntry) -> Result<(), UndoError> {
    validate_non_empty(path, "eventId", &stash.event_id)?;
    validate_non_empty(path, "command", &stash.command)?;
    validate_non_empty(path, "recordedAt", &stash.recorded_at)?;
    validate_non_empty(path, "discardedAt", &stash.discarded_at)?;
    validate_snapshot_ref(path, "stash", &stash.stash)
}

pub(super) fn validate_manifest(path: &Path, manifest: &SnapshotManifest) -> Result<(), UndoError> {
    validate_version(path, manifest.version, SNAPSHOT_VERSION)?;
    if manifest.kind != SNAPSHOT_KIND {
        return Err(validation(
            path,
            "kind",
            format!("expected {SNAPSHOT_KIND:?}, found {:?}", manifest.kind),
        ));
    }
    validate_non_empty(path, "createdAt", &manifest.created_at)?;
    validate_non_empty(path, "repoRoot", &manifest.repo_root)?;
    validate_non_empty(path, "worktree", &manifest.worktree)?;
    validate_non_empty(path, "stateHash", &manifest.state_hash)?;
    if let Some(head) = &manifest.head {
        validate_non_empty(path, "head", head)?;
    }
    if let Some(ref_name) = &manifest.ref_name {
        validate_non_empty(path, "ref", ref_name)?;
    }
    for snapshot_ref in manifest
        .workspace_files
        .iter()
        .chain(manifest.worktree_files.iter())
        .chain(manifest.sidequests.iter())
    {
        validate_snapshot_ref(path, "snapshotFile", snapshot_ref)?;
    }
    for deleted_path in &manifest.deleted_worktree_files {
        validate_deleted_worktree_path(path, deleted_path)?;
    }
    Ok(())
}

pub(super) fn validate_deleted_worktree_path(path: &Path, relative: &str) -> Result<(), UndoError> {
    if relative.is_empty() || relative.contains('\0') {
        return Err(validation(
            path,
            "deletedWorktreeFile",
            "path must be a safe relative path".to_owned(),
        ));
    }
    let relative_path = Path::new(relative);
    if relative == "."
        || relative_path.is_absolute()
        || relative_path.components().any(|component| {
            matches!(
                component,
                Component::CurDir
                    | Component::ParentDir
                    | Component::RootDir
                    | Component::Prefix(_)
            )
        })
    {
        return Err(validation(
            path,
            "deletedWorktreeFile",
            "path must be a safe relative path".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_snapshot_ref(
    path: &Path,
    field: &'static str,
    snapshot_ref: &UndoSnapshotRef,
) -> Result<(), UndoError> {
    validate_non_empty(path, field, &snapshot_ref.file)?;
    validate_non_empty(path, field, &snapshot_ref.rel)?;
    validate_non_empty(path, field, &snapshot_ref.state_hash)?;
    let rel_path = Path::new(&snapshot_ref.rel);
    if rel_path.is_absolute()
        || rel_path
            .components()
            .any(|component| matches!(component, Component::RootDir | Component::Prefix(_)))
        || rel_path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(validation(
            path,
            field,
            "rel must be a safe relative path".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_version(path: &Path, found: u32, expected: u32) -> Result<(), UndoError> {
    if found == expected {
        Ok(())
    } else {
        Err(SidecarError::UnsupportedVersion {
            path: path.to_path_buf(),
            expected,
            found,
        }
        .into())
    }
}

pub(super) fn validate_non_empty(
    path: &Path,
    field: &'static str,
    value: &str,
) -> Result<(), UndoError> {
    if value.is_empty() {
        Err(validation(
            path,
            field,
            "value must not be empty".to_owned(),
        ))
    } else {
        Ok(())
    }
}

pub(super) fn validation(path: &Path, field: &'static str, reason: String) -> UndoError {
    UndoError::Validation {
        path: path.to_path_buf(),
        field,
        reason,
    }
}

pub(super) fn empty_history_restore_journal() -> HistoryRestoreJournal {
    HistoryRestoreJournal {
        version: HISTORY_RESTORE_JOURNAL_VERSION,
        direction: HistoryDirection::Undo,
        event_id: String::new(),
        history_path: String::new(),
        snapshot_dir: String::new(),
        phase: HistoryRestoreJournalPhase::Prepared,
        history_before: UndoHistory::default(),
        history_after: UndoHistory::default(),
    }
}

pub(super) fn empty_redo_retention_journal() -> RedoRetentionJournal {
    RedoRetentionJournal {
        version: REDO_RETENTION_JOURNAL_VERSION,
        history_path: String::new(),
        phase: RedoRetentionJournalPhase::Prepared,
        history_before: UndoHistory::default(),
        history_after: UndoHistory::default(),
        cleanup_roots: Vec::new(),
    }
}

pub(super) fn validate_history_restore_journal(
    path: &Path,
    journal: &HistoryRestoreJournal,
) -> Result<(), UndoError> {
    validate_version(path, journal.version, HISTORY_RESTORE_JOURNAL_VERSION)?;
    validate_non_empty(path, "eventId", &journal.event_id)?;
    validate_non_empty(path, "historyPath", &journal.history_path)?;
    validate_non_empty(path, "snapshotDir", &journal.snapshot_dir)?;
    validate_history(path, &journal.history_before)?;
    validate_history(path, &journal.history_after)?;
    Ok(())
}

pub(super) fn validate_redo_retention_journal(
    path: &Path,
    journal: &RedoRetentionJournal,
) -> Result<(), UndoError> {
    validate_version(path, journal.version, REDO_RETENTION_JOURNAL_VERSION)?;
    validate_non_empty(path, "historyPath", &journal.history_path)?;
    validate_history(path, &journal.history_before)?;
    validate_history(path, &journal.history_after)?;
    for cleanup_root in &journal.cleanup_roots {
        let cleanup_root = cleanup_root.to_str().ok_or_else(|| {
            validation(path, "cleanupRoot", "path must be valid UTF-8".to_owned())
        })?;
        validate_non_empty(path, "cleanupRoot", cleanup_root)?;
        if cleanup_root.contains('\0') {
            return Err(validation(
                path,
                "cleanupRoot",
                "path must not contain NUL".to_owned(),
            ));
        }
    }
    Ok(())
}

pub(super) fn remove_history_restore_journal(path: &Path) -> Result<(), UndoError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(UndoError::JournalIo {
            path: path.to_path_buf(),
            operation: "remove",
            source,
        }),
    }
}

pub(super) fn remove_redo_retention_journal(path: &Path) -> Result<(), UndoError> {
    let _sample = crate::perf::sample("undo:remove-journal");
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(UndoError::RedoRetentionJournalIo {
            path: path.to_path_buf(),
            operation: "remove",
            source,
        }),
    }
}

pub(super) fn unsafe_event_id(event_id: &str, reason: &str) -> UndoError {
    UndoError::UnsafeEventId {
        event_id: event_id.to_owned(),
        reason: reason.to_owned(),
    }
}

pub(super) fn archive_path_error(rel: &str, reason: &str) -> UndoError {
    validation(Path::new(rel), "archivePath", reason.to_owned())
}

pub(super) fn entry_hash_bytes(entry: &SnapshotHashEntry) -> Vec<u8> {
    if entry.name.starts_with("workspace/") && entry.name.ends_with(".json") {
        if let Ok(value) = serde_json::from_slice::<Value>(&entry.bytes) {
            let mut canonical = String::new();
            append_canonical_json(&value, &mut canonical);
            return canonical.into_bytes();
        }
    }
    entry.bytes.clone()
}

pub(crate) fn append_canonical_json(value: &Value, output: &mut String) {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => {
            output.push_str(&serialize_json_string(value));
        }
        Value::String(value) => {
            output.push_str(&serialize_json_string(value));
        }
        Value::Array(values) => {
            output.push('[');
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                append_canonical_json(value, output);
            }
            output.push(']');
        }
        Value::Object(values) => {
            let mut fields: Vec<_> = values
                .iter()
                .filter(|(key, _)| *key != "createdAt" && *key != "updatedAt")
                .collect();
            fields.sort_by_key(|(key, _)| *key);
            output.push('{');
            for (index, (key, value)) in fields.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                output.push_str(&serialize_json_string(key));
                output.push(':');
                append_canonical_json(value, output);
            }
            output.push('}');
        }
    }
}

pub(super) fn serialize_json_string<T: Serialize>(value: &T) -> String {
    match serde_json::to_string(value) {
        Ok(serialized) => serialized,
        Err(error) => panic!("serializing an in-memory JSON value failed: {error}"),
    }
}

pub(super) fn hex_digest(digest: impl AsRef<[u8]>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = digest.as_ref();
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

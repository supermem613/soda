//! Converts version 1 undo folders to recovery images, and sets unreadable operations aside.
//!
//! INVARIANT: The old snapshots are deleted only after every image was compared with them, the files
//! of unreadable operations moved away, and the new workspace version was published. A crash at any
//! point leaves data that a second run completes.

use super::*;

use crate::workspace_paths::WorkspacePaths;

const STAGING_DIR: &str = "snapshots-v2-staging";
const BACKUP_DIR: &str = "snapshots-v1";
const UNREADABLE_DIR: &str = "unreadable";

#[derive(Debug, Default)]
pub(crate) struct UndoStorageChange {
    pub(crate) converted: usize,
    /// Event ids that were removed from undo, with the reason.
    pub(crate) unreadable: Vec<(String, String)>,
    /// Where the files of the unreadable operations are kept.
    pub(crate) kept: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub(crate) struct UndoStorageScan {
    pub(crate) unreadable: Vec<(String, String)>,
    pub(crate) missing_refs: Vec<(PathBuf, git2::Oid)>,
    pub(crate) unused_refs: Vec<String>,
    /// Old snapshot folders that a finished upgrade could not delete.
    pub(crate) old_folders: Vec<PathBuf>,
}

fn text(error: impl fmt::Display) -> String {
    error.to_string()
}

fn io_text(path: &Path, error: &io::Error) -> String {
    format!("{}: {error}", path.display())
}

/// Finds a snapshot by name, because a repository can move after the path was recorded.
fn locate(root: &Path, reference: &UndoSnapshotRef) -> Result<PathBuf, String> {
    let name = Path::new(&reference.file)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{:?} is not a snapshot path", reference.file))?;
    validate_event_id(name).map_err(text)?;
    Ok(root.join(name))
}

pub(crate) fn operations_to_convert(paths: &WorkspacePaths) -> Result<usize, String> {
    let history = read_history(paths.journal_undo_history_path()).map_err(text)?;
    Ok(history.undo.len() + history.redo.len() + history.stashes.map_or(0, |list| list.len()))
}

/// Locks every worktree ledger, then the undo history. Commands take them in the same order.
fn lock_workspace(paths: &WorkspacePaths) -> Result<Vec<LockGuard>, String> {
    let mut guards = Vec::new();
    let mut directories = match fs::read_dir(paths.worktrees_root()) {
        Ok(entries) => entries
            .collect::<Result<Vec<_>, _>>()
            .map_err(text)?
            .into_iter()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect::<Vec<_>>(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(io_text(&paths.worktrees_root(), &error)),
    };
    directories.sort();
    for directory in directories {
        guards.push(LockGuard::acquire(directory).map_err(text)?);
    }
    Ok(guards)
}

/// Converts all undo data, then calls `publish` to write the new workspace version.
pub(crate) fn upgrade_undo_storage(
    paths: &WorkspacePaths,
    publish: impl FnOnce() -> Result<(), String>,
) -> Result<UndoStorageChange, String> {
    let _sample = crate::perf::sample("doctor:upgrade-undo");
    let undo_dir = paths.journal_undo_dir();
    let root = paths.journal_undo_snapshots_root();
    let staging = undo_dir.join(STAGING_DIR);
    let history_path = paths.journal_undo_history_path();
    let mut guards = lock_workspace(paths)?;
    if !undo_dir.exists() {
        publish()?;
        return Ok(UndoStorageChange::default());
    }
    if !root.exists() && staging.exists() {
        // Only a complete staging folder is ever reached by the first rename.
        fs::rename(&staging, &root).map_err(|error| io_text(&staging, &error))?;
    }
    guards.push(LockGuard::acquire(&undo_dir).map_err(text)?);

    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|error| io_text(&staging, &error))?;
    }
    let before = read_history(&history_path).map_err(text)?;
    let mut change = UndoStorageChange::default();
    let mut history = before.clone();
    let unfinished = interrupted_v1::settle(&history_path, &mut history).map_err(text)?;
    let has_folders = match fs::read_dir(&root) {
        Ok(entries) => entries.flatten().any(|entry| entry.path().is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(io_text(&root, &error)),
    };
    if has_folders {
        fs::create_dir_all(&staging).map_err(|error| io_text(&staging, &error))?;
        let repository = git2::Repository::discover(&undo_dir).map_err(text)?;
        let mut converter = Converter {
            root: &root,
            staging: &staging,
            repository: &repository,
            done: HashSet::new(),
        };
        change.unreadable = drop_unreadable(&mut history, |operation| match operation {
            Saved::Operation(operation) => converter.operation(operation),
            Saved::Stash(stash) => converter.independent(&stash.stash),
        });
        let backup = (1..)
            .map(|number| match number {
                1 => undo_dir.join(BACKUP_DIR),
                _ => undo_dir.join(format!("{BACKUP_DIR}-{number}")),
            })
            .find(|path| !path.exists())
            .unwrap_or_else(|| undo_dir.join(BACKUP_DIR));
        fs::rename(&root, &backup).map_err(|error| io_text(&root, &error))?;
        fs::rename(&staging, &root).map_err(|error| io_text(&staging, &error))?;
    } else {
        // An earlier run stopped after the swap, or there is nothing to convert.
        change.unreadable = drop_unreadable(&mut history, |saved| check_saved(&root, &saved));
    }
    let backups = old_folders(&undo_dir)?;
    if history != before {
        // Move these files before the history forgets them, so that no later step can delete them.
        let kept = undo_dir.join(UNREADABLE_DIR);
        for name in names(&before).difference(&names(&history)) {
            for source in backups.iter().map(|backup| backup.join(name)) {
                let target = kept.join(name);
                if source.exists() && !target.exists() {
                    fs::create_dir_all(&kept).map_err(|error| io_text(&kept, &error))?;
                    fs::rename(&source, target).map_err(|error| io_text(&source, &error))?;
                }
            }
        }
        change.kept = Some(kept).filter(|path| path.exists());
        let copy = undo_dir.join("history-v1.json");
        if !copy.exists() {
            fs::copy(&history_path, &copy).map_err(|error| io_text(&copy, &error))?;
        }
        write_history(&history_path, &history).map_err(text)?;
    }
    // Replace the old transaction files only after the history has what they knew.
    let recorded = match &unfinished {
        Some(unfinished) => unfinished.write_record(&history_path, &root, &history)?,
        None => read_restore_record(&history_path).is_ok_and(|record| record.is_some()),
    };
    if !recorded {
        remove_restore_record(&history_path).map_err(text)?;
    }
    let retention = interrupted_v1::retention_journal_path(&history_path);
    if retention.exists() {
        fs::remove_file(&retention).map_err(|error| io_text(&retention, &error))?;
    }
    change.converted =
        history.undo.len() + history.redo.len() + history.stashes.as_ref().map_or(0, Vec::len);
    publish()?;
    // The upgrade is complete. The undo-storage check reports and retries a failed deletion.
    let _ = delete_folders(&backups);
    drop(guards);
    Ok(change)
}

fn old_folders(undo_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(undo_dir).map_err(|error| io_text(undo_dir, &error))? {
        let entry = entry.map_err(text)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_old = name == BACKUP_DIR
            || name
                .strip_prefix(BACKUP_DIR)
                .and_then(|rest| rest.strip_prefix('-'))
                .is_some_and(|number| number.parse::<u32>().is_ok());
        if is_old && entry.file_type().map_err(text)?.is_dir() {
            folders.push(entry.path());
        }
    }
    folders.sort();
    Ok(folders)
}

fn delete_folders(folders: &[PathBuf]) -> Result<(), String> {
    for folder in folders {
        fs::remove_dir_all(folder).map_err(|error| io_text(folder, &error))?;
    }
    Ok(())
}

enum Saved<'a> {
    Operation(&'a UndoOperation),
    Stash(&'a UndoStashEntry),
}

/// Removes unreadable operations from the history. An older operation can be undone only after
/// every newer one, so the operations below an unreadable one go too. Set-aside work of a removed
/// operation moves to the stash list.
fn drop_unreadable(
    history: &mut UndoHistory,
    mut check: impl FnMut(Saved<'_>) -> Result<(), String>,
) -> Vec<(String, String)> {
    let mut dropped = Vec::new();
    let mut stashes = history.stashes.take().unwrap_or_default();
    stashes.retain(|entry| match check(Saved::Stash(entry)) {
        Ok(()) => true,
        Err(reason) => {
            dropped.push((entry.event_id.clone(), reason));
            false
        }
    });
    for stack in [&mut history.undo, &mut history.redo] {
        let results = stack
            .iter()
            .map(|operation| check(Saved::Operation(operation)))
            .collect::<Vec<_>>();
        let Some(last) = results.iter().rposition(Result::is_err) else {
            continue;
        };
        for (operation, result) in stack.drain(..=last).zip(results) {
            let reason = result
                .err()
                .unwrap_or_else(|| "it is older than an unreadable operation".to_owned());
            if let Some(stash) = operation.stash {
                let entry = UndoStashEntry {
                    event_id: operation.event_id.clone(),
                    command: operation.command,
                    recorded_at: operation.recorded_at.clone(),
                    discarded_at: operation.recorded_at,
                    stash,
                };
                if check(Saved::Stash(&entry)).is_ok() {
                    stashes.push(entry);
                }
            }
            dropped.push((operation.event_id, reason));
        }
    }
    history.stashes = (!stashes.is_empty()).then_some(stashes);
    dropped
}

struct Converter<'a> {
    root: &'a Path,
    staging: &'a Path,
    repository: &'a git2::Repository,
    done: HashSet<PathBuf>,
}

impl Converter<'_> {
    fn operation(&mut self, operation: &UndoOperation) -> Result<(), String> {
        let before = locate(self.root, &operation.before)?;
        let after = locate(self.root, &operation.after)?;
        let after_head = self.head(&after)?;
        let before_head = self.head(&before)?;
        // The new commit of a submit also holds most files of its before state.
        let commit = match (before_head, after_head) {
            (Some(before), Some(after)) if protects(self.repository, after, before) => Some(after),
            (before, _) => before,
        };
        self.convert(&before, &operation.before, commit, None)?;
        let base = before.file_name().map(|name| self.staging.join(name));
        self.convert(&after, &operation.after, after_head, base.as_deref())?;
        if let Some(stash) = &operation.stash {
            self.independent(stash)?;
        }
        Ok(())
    }

    /// Returns the commit of a saved state when Git still has it.
    fn head(&self, snapshot: &Path) -> Result<Option<git2::Oid>, String> {
        Ok(read_folder_manifest(snapshot)
            .map_err(text)?
            .head
            .and_then(|head| head.parse::<git2::Oid>().ok())
            .filter(|id| self.repository.find_commit(*id).is_ok()))
    }

    /// Converts set-aside work. It outlives its operation, so it never has a base.
    fn independent(&mut self, reference: &UndoSnapshotRef) -> Result<(), String> {
        let source = locate(self.root, reference)?;
        let commit = self.head(&source)?;
        self.convert(&source, reference, commit, None)
    }

    fn convert(
        &mut self,
        source: &Path,
        reference: &UndoSnapshotRef,
        commit: Option<git2::Oid>,
        base: Option<&Path>,
    ) -> Result<(), String> {
        let name = source.file_name().ok_or("a snapshot has no name")?;
        let target = self.staging.join(name);
        if self.done.contains(&target) {
            return Ok(());
        }
        if source.is_file() {
            // A run that stopped after the swap already converted this one.
            fs::copy(source, &target).map_err(|error| io_text(source, &error))?;
            RecoveryPayload::open(&target)
                .map_err(text)?
                .check()
                .map_err(text)?;
            self.done.insert(target);
            return Ok(());
        }
        if !source.is_dir() {
            return Err(format!("{} is missing", source.display()));
        }
        let manifest = read_folder_manifest(source).map_err(text)?;
        let payload = RecoveryPayload::open(source).map_err(text)?;
        let files = manifest
            .workspace_files
            .iter()
            .chain(&manifest.worktree_files)
            .chain(&manifest.sidequests)
            .map(|file| (file.rel.clone(), payload.label(&file.rel)))
            .collect::<Vec<_>>();
        let saved = crate::parallel::map_ordered(&files, |(rel, path)| {
            fs::read(path)
                .map(|bytes| (rel.clone(), bytes))
                .map_err(|error| io_text(path, &error))
        })
        .into_iter()
        .collect::<Result<BTreeMap<_, _>, _>>()?;
        let intact = manifest.state_hash == reference.state_hash
            && if written_by_first_sd(&manifest) {
                json_files_are_valid(&saved)
            } else {
                let actual =
                    crate::snapshot::recorded_state_hash(&manifest, &saved).map_err(text)?;
                actual == manifest.state_hash
            };
        if !intact {
            return Err(format!(
                "{} does not match its recorded state hash",
                source.display()
            ));
        }

        let tree = commit
            .map(|id| {
                self.repository
                    .find_commit(id)
                    .and_then(|commit| commit.tree())
            })
            .transpose()
            .map_err(text)?;
        let mut entries = Vec::with_capacity(saved.len());
        for (rel, bytes) in &saved {
            let mut entry = ImageEntry::new(rel.clone(), bytes.as_slice().into()).map_err(text)?;
            entry.in_git = rel
                .strip_prefix("worktree/")
                .zip(tree.as_ref())
                .and_then(|(path, tree)| tree.get_path(Path::new(path)).ok())
                .is_some_and(|file| file.id() == entry.id());
            entries.push(entry);
        }
        if let Some(commit) = commit {
            pin_image(self.repository, &target, commit).map_err(text)?;
        }
        write_recovery_image(&target, &manifest, &entries, base, commit).map_err(text)?;
        verify(&target, &manifest, &saved)?;
        self.done.insert(target);
        Ok(())
    }
}

/// WHY: The first sd was written in TypeScript. Its hash covers data that the snapshot does not hold,
/// such as a default stream list, so nothing can calculate it again. The manifest reader checks the
/// file counts for these snapshots. That sd wrote ISO dates, and later ones write milliseconds.
fn written_by_first_sd(manifest: &SnapshotManifest) -> bool {
    manifest.created_at.parse::<u64>().is_err()
}

fn json_files_are_valid(saved: &BTreeMap<String, Vec<u8>>) -> bool {
    saved
        .iter()
        .filter(|(rel, _)| rel.starts_with("workspace/") && rel.ends_with(".json"))
        .all(|(_, bytes)| serde_json::from_slice::<serde_json::Value>(bytes).is_ok())
}

/// Reads the new image from disk and compares every byte with the old snapshot.
fn verify(
    image: &Path,
    expected: &SnapshotManifest,
    saved: &BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    let manifest = read_snapshot_manifest(image).map_err(text)?;
    let same = manifest.created_at == expected.created_at
        && manifest.repo_root == expected.repo_root
        && manifest.worktree == expected.worktree
        && manifest.head == expected.head
        && manifest.ref_name == expected.ref_name
        && manifest.state_hash == expected.state_hash
        && manifest.deleted_worktree_files == expected.deleted_worktree_files;
    let count =
        manifest.workspace_files.len() + manifest.worktree_files.len() + manifest.sidequests.len();
    if !same || count != saved.len() {
        return Err(format!(
            "{} does not match the old snapshot",
            image.display()
        ));
    }
    let payload = RecoveryPayload::open(image).map_err(text)?;
    for (rel, bytes) in saved {
        if payload.read(rel).map_err(text)? != *bytes {
            return Err(format!("{} changed {rel:?}", image.display()));
        }
    }
    Ok(())
}

fn check_reference(root: &Path, reference: &UndoSnapshotRef) -> Result<(), String> {
    let path = locate(root, reference)?;
    if !path.is_file() {
        return Err(format!("{} is missing", path.display()));
    }
    let _sample = crate::perf::sample("undo:check-snapshot");
    let size = fs::metadata(&path).map_or(0, |metadata| metadata.len());
    crate::perf::add(
        "undo:snapshot-bytes",
        usize::try_from(size).unwrap_or(usize::MAX),
    );
    RecoveryPayload::open(&path)
        .map_err(text)?
        .check()
        .map_err(text)
}

fn check_saved(root: &Path, saved: &Saved<'_>) -> Result<(), String> {
    match saved {
        Saved::Stash(entry) => check_reference(root, &entry.stash),
        Saved::Operation(operation) => {
            check_reference(root, &operation.before)?;
            check_reference(root, &operation.after)?;
            operation
                .stash
                .as_ref()
                .map_or(Ok(()), |stash| check_reference(root, stash))
        }
    }
}

/// Checks every saved operation and the Git refs that protect them. It changes nothing.
pub(crate) fn scan_undo_storage(paths: &WorkspacePaths) -> Result<UndoStorageScan, String> {
    let root = paths.journal_undo_snapshots_root();
    let mut history = read_history(paths.journal_undo_history_path()).map_err(text)?;
    let unreadable = drop_unreadable(&mut history, |saved| check_saved(&root, &saved));
    let _step = crate::perf::sample("undo:check-refs");
    let repository = git2::Repository::discover(paths.root()).map_err(text)?;
    let (missing_refs, unused_refs) = pins::inspect_pins(
        &repository,
        &[root, paths.journal_undo_dir().join(UNREADABLE_DIR)],
    )
    .map_err(text)?;
    Ok(UndoStorageScan {
        unreadable,
        missing_refs,
        unused_refs,
        old_folders: old_folders(&paths.journal_undo_dir())?,
    })
}

/// Repairs what [`scan_undo_storage`] reports. The files of removed operations are kept.
pub(crate) fn repair_undo_storage(paths: &WorkspacePaths) -> Result<UndoStorageChange, String> {
    let undo_dir = paths.journal_undo_dir();
    let root = paths.journal_undo_snapshots_root();
    let history_path = paths.journal_undo_history_path();
    let _guard = LockGuard::acquire(&undo_dir).map_err(text)?;
    let scan = scan_undo_storage(paths)?;
    let repository = git2::Repository::discover(paths.root()).map_err(text)?;
    for (image, commit) in &scan.missing_refs {
        pin_image(&repository, image, *commit).map_err(text)?;
    }
    for name in &scan.unused_refs {
        repository
            .find_reference(name)
            .and_then(|mut reference| reference.delete())
            .map_err(text)?;
    }
    delete_folders(&scan.old_folders)?;
    let mut change = UndoStorageChange {
        unreadable: scan.unreadable,
        ..UndoStorageChange::default()
    };
    if change.unreadable.is_empty() {
        return Ok(change);
    }
    let before = read_history(&history_path).map_err(text)?;
    let mut history = before.clone();
    drop_unreadable(&mut history, |saved| check_saved(&root, &saved));
    // Publish the history first, so that it never names a file that moved away.
    write_history(&history_path, &history).map_err(text)?;
    let kept = undo_dir.join(UNREADABLE_DIR);
    fs::create_dir_all(&kept).map_err(|error| io_text(&kept, &error))?;
    let remaining = names(&history);
    for name in names(&before).difference(&remaining) {
        let source = root.join(name);
        if source.exists() {
            fs::rename(&source, kept.join(name)).map_err(|error| io_text(&source, &error))?;
        }
    }
    change.kept = Some(kept);
    Ok(change)
}

fn names(history: &UndoHistory) -> HashSet<String> {
    history
        .undo
        .iter()
        .chain(&history.redo)
        .flat_map(|operation| {
            [&operation.before, &operation.after]
                .into_iter()
                .chain(&operation.stash)
        })
        .chain(history.stashes.iter().flatten().map(|entry| &entry.stash))
        .filter_map(|reference| {
            let name = Path::new(&reference.file).file_name()?;
            Some(name.to_string_lossy().into_owned())
        })
        .collect()
}

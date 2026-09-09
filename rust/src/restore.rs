use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::git_engine::{GitRepository, GitRepositoryError};
use crate::sidecar::PendingState;
use crate::snapshot::{collect_workspace_entries, SnapshotCaptureError};
use crate::undo::{read_snapshot_manifest, validate_archive_path, UndoError};

#[derive(Debug, Eq, PartialEq)]
pub struct SnapshotRestoreInput<'a> {
    pub snapshot_dir: &'a Path,
    pub workspace_root: &'a Path,
    pub repo_root: &'a Path,
    pub pending: &'a PendingState,
    pub sidequests_path: Option<&'a Path>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SnapshotRestoreReport {
    pub workspace_files: usize,
    pub worktree_files: usize,
    pub deleted_worktree_files: usize,
    pub sidequests_restored: bool,
    pub git_state_restored: bool,
}

#[derive(Debug)]
pub enum SnapshotRestoreError {
    Io { path: PathBuf, source: io::Error },
    InvalidReference { rel: String, reason: &'static str },
    InvalidGitState { reason: &'static str },
    Git(GitRepositoryError),
    Manifest(crate::undo::UndoError),
    Snapshot(SnapshotCaptureError),
}

impl fmt::Display for SnapshotRestoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(
                    formatter,
                    "could not restore snapshot path {}: {source}",
                    path.display()
                )
            }
            Self::InvalidReference { rel, reason } => {
                write!(formatter, "invalid snapshot reference {rel:?}: {reason}")
            }
            Self::InvalidGitState { reason } => {
                write!(formatter, "invalid snapshot Git state: {reason}")
            }
            Self::Git(error) => error.fmt(formatter),
            Self::Manifest(error) => error.fmt(formatter),
            Self::Snapshot(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SnapshotRestoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Manifest(error) => Some(error),
            Self::Snapshot(error) => Some(error),
            Self::Git(error) => Some(error),
            Self::InvalidReference { .. } | Self::InvalidGitState { .. } => None,
        }
    }
}

impl From<UndoError> for SnapshotRestoreError {
    fn from(error: UndoError) -> Self {
        Self::Manifest(error)
    }
}

impl From<SnapshotCaptureError> for SnapshotRestoreError {
    fn from(error: SnapshotCaptureError) -> Self {
        Self::Snapshot(error)
    }
}

pub fn restore_snapshot_payload(
    input: &SnapshotRestoreInput<'_>,
) -> Result<SnapshotRestoreReport, SnapshotRestoreError> {
    let manifest = read_snapshot_manifest(input.snapshot_dir)?;
    let git_state_restored = match (manifest.head.as_deref(), manifest.ref_name.as_deref()) {
        (Some(head), ref_name) => {
            GitRepository::discover(input.repo_root)
                .map_err(SnapshotRestoreError::Git)?
                .restore_head(head, ref_name)
                .map_err(SnapshotRestoreError::Git)?;
            true
        }
        (None, None) => false,
        (None, Some(_)) => {
            return Err(SnapshotRestoreError::InvalidGitState {
                reason: "a reference name requires a recorded HEAD",
            });
        }
    };
    let expected_workspace: HashSet<&str> = manifest
        .workspace_files
        .iter()
        .map(|reference| reference.rel.as_str())
        .collect();
    for entry in collect_workspace_entries(input.workspace_root)? {
        if !expected_workspace.contains(entry.name.as_str()) {
            fs::remove_file(&entry.source_path)
                .map_err(|source| io_error(&entry.source_path, source))?;
        }
    }

    for reference in &manifest.workspace_files {
        copy_payload_ref(
            input.snapshot_dir,
            reference,
            "workspace/",
            input.workspace_root,
        )?;
    }
    for reference in &manifest.worktree_files {
        copy_payload_ref(input.snapshot_dir, reference, "worktree/", input.repo_root)?;
    }

    let deleted_worktree_files = remove_pending_deletes(input.repo_root, input.pending)?;
    let sidequests_restored = match input.sidequests_path {
        Some(destination) => match manifest
            .sidequests
            .iter()
            .find(|reference| reference.rel == "sidequests.json")
        {
            Some(reference) => {
                copy_payload_file(input.snapshot_dir, reference, destination)?;
                true
            }
            None => false,
        },
        None => false,
    };

    Ok(SnapshotRestoreReport {
        workspace_files: manifest.workspace_files.len(),
        worktree_files: manifest.worktree_files.len(),
        deleted_worktree_files,
        sidequests_restored,
        git_state_restored,
    })
}

fn copy_payload_ref(
    snapshot_dir: &Path,
    reference: &crate::undo::UndoSnapshotRef,
    prefix: &str,
    destination_root: &Path,
) -> Result<(), SnapshotRestoreError> {
    validate_archive_path(&reference.rel)?;
    let relative = reference
        .rel
        .strip_prefix(prefix)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| SnapshotRestoreError::InvalidReference {
            rel: reference.rel.clone(),
            reason: "reference has an unexpected archive prefix",
        })?;
    let source = join_archive_path(snapshot_dir, &reference.rel);
    let destination = join_archive_path(destination_root, relative);
    copy_bytes(&source, &destination)
}

fn copy_payload_file(
    snapshot_dir: &Path,
    reference: &crate::undo::UndoSnapshotRef,
    destination: &Path,
) -> Result<(), SnapshotRestoreError> {
    validate_archive_path(&reference.rel)?;
    let source = join_archive_path(snapshot_dir, &reference.rel);
    copy_bytes(&source, destination)
}

fn copy_bytes(source: &Path, destination: &Path) -> Result<(), SnapshotRestoreError> {
    let bytes = fs::read(source).map_err(|error| io_error(source, error))?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
    }
    fs::write(destination, bytes).map_err(|source| io_error(destination, source))?;
    Ok(())
}

fn remove_pending_deletes(
    repo_root: &Path,
    pending: &PendingState,
) -> Result<usize, SnapshotRestoreError> {
    let canonical_root =
        fs::canonicalize(repo_root).map_err(|source| io_error(repo_root, source))?;
    let mut removed = 0;
    for changelist in pending.changelists.values() {
        for file in &changelist.files {
            if file.action != "delete" {
                continue;
            }
            let declared = PathBuf::from(&file.workspace_path);
            let candidate = if declared.is_absolute() || declared.exists() {
                declared
            } else {
                repo_root.join(declared)
            };
            if !candidate.exists() {
                continue;
            }
            let canonical =
                fs::canonicalize(&candidate).map_err(|source| io_error(&candidate, source))?;
            let Ok(relative) = canonical.strip_prefix(&canonical_root) else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                continue;
            }
            fs::remove_file(&candidate).map_err(|source| io_error(&candidate, source))?;
            removed += 1;
        }
    }
    Ok(removed)
}

fn join_archive_path(root: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(root.to_path_buf(), |path, component| path.join(component))
}

fn io_error(path: &Path, source: io::Error) -> SnapshotRestoreError {
    SnapshotRestoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::{restore_snapshot_payload, SnapshotRestoreInput, SnapshotRestoreReport};
    use crate::sidecar::{OpenedFile, PendingChangelist, PendingState};
    use crate::test_support::{Required, RequiredErr};
    use crate::undo::{write_snapshot_manifest, SnapshotManifest, UndoSnapshotRef};
    use git2::{Oid, Repository, Signature};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_root(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let root = PathBuf::from("target").join("restore-tests").join(format!(
            "{name}-{}",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        if root.exists() {
            fs::remove_dir_all(&root).required("clean test root");
        }
        fs::create_dir_all(&root).required("create test root");
        root
    }

    fn pending_with_delete(path: &Path) -> PendingState {
        PendingState {
            version: 2,
            changelists: BTreeMap::from([(
                "default".to_owned(),
                PendingChangelist {
                    description: "restore".to_owned(),
                    files: vec![OpenedFile {
                        workspace_path: path.to_string_lossy().into_owned(),
                        depot_path: "//depot/src/deleted.rs".to_owned(),
                        action: "delete".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: "1".to_owned(),
                        opened_at: "2026-09-09T00:00:00Z".to_owned(),
                        auto: None,
                    }],
                    created_at: "2026-09-09T00:00:00Z".to_owned(),
                    updated_at: "2026-09-09T00:00:00Z".to_owned(),
                    blocks: None,
                },
            )]),
            chunk_ownership: None,
        }
    }

    fn manifest(snapshot: &Path) -> SnapshotManifest {
        let file = snapshot.to_string_lossy().into_owned();
        SnapshotManifest {
            version: crate::undo::SNAPSHOT_VERSION,
            kind: crate::undo::SNAPSHOT_KIND.to_owned(),
            created_at: "2026-09-09T00:00:00Z".to_owned(),
            repo_root: "repo".to_owned(),
            worktree: "default".to_owned(),
            head: None,
            ref_name: None,
            state_hash: "state".to_owned(),
            workspace_files: vec![UndoSnapshotRef {
                file: file.clone(),
                rel: "workspace/streams.json".to_owned(),
                state_hash: "streams".to_owned(),
            }],
            worktree_files: vec![UndoSnapshotRef {
                file: file.clone(),
                rel: "worktree/src/main.rs".to_owned(),
                state_hash: "main".to_owned(),
            }],
            sidequests: vec![UndoSnapshotRef {
                file,
                rel: "sidequests.json".to_owned(),
                state_hash: "sidequests".to_owned(),
            }],
        }
    }

    #[test]
    fn restore_applies_payload_and_preserves_non_undoable_workspace_state() {
        let root = test_root("payload");
        let snapshot = root.join("snapshot");
        let workspace = root.join("workspace");
        let repo = root.join("repo");
        let sidequests = root.join("sidequests.json");
        let deleted = repo.join("src").join("deleted.rs");
        fs::create_dir_all(snapshot.join("workspace")).required("create snapshot workspace");
        fs::create_dir_all(snapshot.join("worktree").join("src"))
            .required("create snapshot worktree");
        fs::create_dir_all(workspace.join("journal")).required("create journal");
        fs::create_dir_all(repo.join("src")).required("create repo");
        fs::write(
            snapshot.join("workspace").join("streams.json"),
            b"restored streams",
        )
        .required("write snapshot streams");
        fs::write(
            snapshot.join("worktree").join("src").join("main.rs"),
            b"restored main",
        )
        .required("write snapshot main");
        fs::write(snapshot.join("sidequests.json"), b"restored sidequests")
            .required("write snapshot sidequests");
        fs::write(workspace.join("streams.json"), b"stale streams").required("write stale streams");
        fs::write(workspace.join("old.json"), b"old").required("write old workspace");
        fs::write(workspace.join("meta.json"), b"identity").required("write identity");
        fs::write(workspace.join("journal").join("segment-1"), b"journal")
            .required("write journal");
        fs::write(repo.join("src").join("main.rs"), b"stale main").required("write stale main");
        fs::write(&deleted, b"deleted").required("write deleted file");
        write_snapshot_manifest(&snapshot, &manifest(&snapshot)).required("write manifest");
        let pending = pending_with_delete(&deleted);

        let report = restore_snapshot_payload(&SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &workspace,
            repo_root: &repo,
            pending: &pending,
            sidequests_path: Some(&sidequests),
        })
        .required("restore payload");

        assert_eq!(
            report,
            SnapshotRestoreReport {
                workspace_files: 1,
                worktree_files: 1,
                deleted_worktree_files: 1,
                sidequests_restored: true,
                git_state_restored: false,
            }
        );
        assert_eq!(
            fs::read(workspace.join("streams.json")).required("read streams"),
            b"restored streams"
        );
        assert!(!workspace.join("old.json").exists());
        assert_eq!(
            fs::read(workspace.join("meta.json")).required("read identity"),
            b"identity"
        );
        assert_eq!(
            fs::read(workspace.join("journal").join("segment-1")).required("read journal"),
            b"journal"
        );
        assert_eq!(
            fs::read(repo.join("src").join("main.rs")).required("read main"),
            b"restored main"
        );
        assert!(!deleted.exists());
        assert_eq!(
            fs::read(&sidequests).required("read sidequests"),
            b"restored sidequests"
        );
    }

    #[test]
    fn restore_rejects_unsafe_manifest_reference() {
        let root = test_root("unsafe");
        let snapshot = root.join("snapshot");
        fs::create_dir_all(&snapshot).required("create snapshot");
        let mut invalid = manifest(&snapshot);
        invalid.workspace_files[0].rel = "workspace/../escape".to_owned();
        write_snapshot_manifest(&snapshot, &manifest(&snapshot)).required("write valid manifest");
        fs::write(
            snapshot.join("manifest.json"),
            serde_json::to_vec(&invalid).required("serialize invalid manifest"),
        )
        .required("write invalid manifest");

        let error = restore_snapshot_payload(&SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &root.join("workspace"),
            repo_root: &root.join("repo"),
            pending: &PendingState {
                version: 2,
                changelists: BTreeMap::new(),
                chunk_ownership: None,
            },
            sidequests_path: None,
        })
        .required_err("unsafe manifest must fail");

        assert!(format!("{error:?}").contains("safe relative path"));
    }

    struct GitFixture {
        root: PathBuf,
        first_head: Oid,
        second_head: Oid,
    }

    impl GitFixture {
        fn new(name: &str) -> Self {
            let root = test_root(name).join("repo");
            fs::create_dir_all(&root).required("create git fixture root");
            let repository = Repository::init(&root).required("initialize git fixture");
            repository
                .set_head("refs/heads/main")
                .required("set fixture branch");
            let first_head = commit_file(&repository, "first");
            let second_head = commit_file(&repository, "second");
            Self {
                root,
                first_head,
                second_head,
            }
        }
    }

    fn commit_file(repository: &Repository, contents: &str) -> Oid {
        let worktree = repository.workdir().required("fixture has worktree");
        fs::write(worktree.join("tracked.txt"), contents).required("write fixture file");
        let mut index = repository.index().required("read fixture index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage fixture file");
        let tree_id = index.write_tree().required("write fixture tree");
        index.write().required("write fixture index");
        let tree = repository.find_tree(tree_id).required("find fixture tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("create signature");
        let parent = repository.head().ok().and_then(|head| head.target());
        let parents = parent
            .as_ref()
            .map(|oid| repository.find_commit(*oid).required("find fixture parent"));
        let parent_refs = parents.iter().collect::<Vec<_>>();
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "fixture",
                &tree,
                &parent_refs,
            )
            .required("create fixture commit")
    }

    fn git_manifest(snapshot: &Path, head: &str, ref_name: Option<&str>) -> SnapshotManifest {
        let mut manifest = manifest(snapshot);
        manifest.head = Some(head.to_owned());
        manifest.ref_name = ref_name.map(str::to_owned);
        manifest.workspace_files.clear();
        manifest.worktree_files.clear();
        manifest.sidequests.clear();
        manifest
    }

    fn empty_pending() -> PendingState {
        PendingState {
            version: 2,
            changelists: BTreeMap::new(),
            chunk_ownership: None,
        }
    }

    #[test]
    fn restore_moves_named_branch_and_worktree_to_recorded_head() {
        let fixture = GitFixture::new("git-branch");
        let snapshot = fixture.root.join("snapshot");
        fs::create_dir_all(&snapshot).required("create git snapshot");
        write_snapshot_manifest(
            &snapshot,
            &git_manifest(
                &snapshot,
                &fixture.first_head.to_string(),
                Some("refs/heads/main"),
            ),
        )
        .required("write git manifest");

        let report = restore_snapshot_payload(&SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &fixture.root.join("workspace"),
            repo_root: &fixture.root,
            pending: &empty_pending(),
            sidequests_path: None,
        })
        .required("restore named branch");
        assert!(report.git_state_restored);

        let repository = Repository::open(&fixture.root).required("open restored repository");
        assert_eq!(
            repository
                .head()
                .required("read restored head")
                .name()
                .required("read restored reference name"),
            "refs/heads/main"
        );
        assert_eq!(
            repository
                .head()
                .required("read restored target")
                .target()
                .required("restored target exists"),
            fixture.first_head
        );
        assert_eq!(
            fs::read(fixture.root.join("tracked.txt")).required("read restored file"),
            b"first"
        );
    }

    #[test]
    fn restore_detaches_head_without_moving_existing_branch_ref() {
        let fixture = GitFixture::new("git-detached");
        let snapshot = fixture.root.join("snapshot");
        fs::create_dir_all(&snapshot).required("create detached snapshot");
        write_snapshot_manifest(
            &snapshot,
            &git_manifest(&snapshot, &fixture.first_head.to_string(), None),
        )
        .required("write detached manifest");

        let report = restore_snapshot_payload(&SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &fixture.root.join("workspace"),
            repo_root: &fixture.root,
            pending: &empty_pending(),
            sidequests_path: None,
        })
        .required("restore detached head");
        assert!(report.git_state_restored);

        let repository = Repository::open(&fixture.root).required("open detached repository");
        assert!(repository.head_detached().required("read detached state"));
        assert_eq!(
            repository
                .head()
                .required("read detached target")
                .target()
                .required("detached target exists"),
            fixture.first_head
        );
        assert_eq!(
            repository
                .find_reference("refs/heads/main")
                .required("read existing branch")
                .target()
                .required("existing branch target exists"),
            fixture.second_head
        );
    }

    #[test]
    fn restore_rejects_missing_git_target_before_mutation() {
        let fixture = GitFixture::new("git-invalid");
        let snapshot = fixture.root.join("snapshot");
        fs::create_dir_all(&snapshot).required("create invalid snapshot");
        let missing_head = "0123456789012345678901234567890123456789";
        write_snapshot_manifest(
            &snapshot,
            &git_manifest(&snapshot, missing_head, Some("refs/heads/main")),
        )
        .required("write invalid git manifest");

        let error = restore_snapshot_payload(&SnapshotRestoreInput {
            snapshot_dir: &snapshot,
            workspace_root: &fixture.root.join("workspace"),
            repo_root: &fixture.root,
            pending: &empty_pending(),
            sidequests_path: None,
        })
        .required_err("missing git target must fail");

        assert!(format!("{error:?}").contains("Git"));
        let repository = Repository::open(&fixture.root).required("open unchanged repository");
        assert_eq!(
            repository
                .head()
                .required("read unchanged head")
                .target()
                .required("unchanged target exists"),
            fixture.second_head
        );
        assert_eq!(
            fs::read(fixture.root.join("tracked.txt")).required("read unchanged file"),
            b"second"
        );
    }
}

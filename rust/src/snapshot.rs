use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::sidecar::PendingState;
use crate::undo::{
    hash_snapshot_entries, write_snapshot_manifest, SnapshotHashEntry, SnapshotManifest, UndoError,
    UndoSnapshotRef,
};

const WORKSPACE_PREFIX: &str = "workspace/";
const WORKTREE_PREFIX: &str = "worktree/";
const SIDEQUESTS_FILE: &str = "sidequests.json";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnapshotEntry {
    pub name: String,
    pub source_path: PathBuf,
}

#[derive(Debug)]
pub enum SnapshotCaptureError {
    Io { path: PathBuf, source: io::Error },
    NonUtf8Path { path: PathBuf },
    Undo(UndoError),
}

impl fmt::Display for SnapshotCaptureError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(
                    formatter,
                    "could not capture snapshot path {}: {source}",
                    path.display()
                )
            }
            Self::NonUtf8Path { path } => {
                write!(
                    formatter,
                    "snapshot path is not valid UTF-8: {}",
                    path.display()
                )
            }
            Self::Undo(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SnapshotCaptureError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Undo(error) => Some(error),
            Self::NonUtf8Path { .. } => None,
        }
    }
}

impl From<UndoError> for SnapshotCaptureError {
    fn from(error: UndoError) -> Self {
        Self::Undo(error)
    }
}

pub struct SnapshotCaptureInput<'a> {
    pub workspace_root: &'a Path,
    pub repo_root: &'a Path,
    pub worktree: &'a str,
    pub head: Option<&'a str>,
    pub ref_name: Option<&'a str>,
    pub created_at: &'a str,
    pub pending: &'a PendingState,
    pub sidequests_json: &'a [u8],
    pub state_info: Option<&'a str>,
}

pub fn collect_workspace_entries(
    workspace_root: impl AsRef<Path>,
) -> Result<Vec<SnapshotEntry>, SnapshotCaptureError> {
    let workspace_root = workspace_root.as_ref();
    if !workspace_root.exists() {
        return Ok(Vec::new());
    }

    let mut entries = Vec::new();
    walk_workspace(workspace_root, "", &mut entries)?;
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

pub fn collect_pending_worktree_entries(
    repo_root: impl AsRef<Path>,
    pending: &PendingState,
) -> Result<Vec<SnapshotEntry>, SnapshotCaptureError> {
    let repo_root = repo_root.as_ref();
    let canonical_root =
        fs::canonicalize(repo_root).map_err(|source| io_error(repo_root, source))?;
    let mut entries = Vec::new();

    for changelist in pending.changelists.values() {
        for file in &changelist.files {
            if file.action == "delete" {
                continue;
            }

            let declared = PathBuf::from(&file.workspace_path);
            let source_path = if declared.is_absolute() || declared.exists() {
                declared
            } else {
                repo_root.join(declared)
            };
            if !source_path.exists() {
                continue;
            }

            let canonical_path =
                fs::canonicalize(&source_path).map_err(|source| io_error(&source_path, source))?;
            let Ok(relative) = canonical_path.strip_prefix(&canonical_root) else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                continue;
            }
            let relative = slash_path(relative)?;
            if relative.is_empty() || relative == "." {
                continue;
            }
            entries.push(SnapshotEntry {
                name: format!("{WORKTREE_PREFIX}{relative}"),
                source_path: canonical_path,
            });
        }
    }

    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

pub fn capture_snapshot(
    snapshot_dir: impl AsRef<Path>,
    input: &SnapshotCaptureInput<'_>,
) -> Result<SnapshotManifest, SnapshotCaptureError> {
    let snapshot_dir = snapshot_dir.as_ref();
    if snapshot_dir.exists() {
        fs::remove_dir_all(snapshot_dir).map_err(|source| io_error(snapshot_dir, source))?;
    }
    fs::create_dir_all(snapshot_dir).map_err(|source| io_error(snapshot_dir, source))?;

    let workspace_entries = collect_workspace_entries(input.workspace_root)?;
    let worktree_entries = collect_pending_worktree_entries(input.repo_root, input.pending)?;
    let mut hash_entries = Vec::new();
    let mut workspace_files = Vec::new();
    let mut worktree_files = Vec::new();

    for entry in workspace_entries.into_iter().chain(worktree_entries) {
        let bytes = match fs::read(&entry.source_path) {
            Ok(bytes) => bytes,
            Err(source) if source.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => return Err(io_error(&entry.source_path, source)),
        };
        let destination = snapshot_dir.join(entry.name.split('/').collect::<PathBuf>());
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|source| io_error(parent, source))?;
        }
        fs::write(&destination, &bytes).map_err(|source| io_error(&destination, source))?;

        let state_hash = hash_snapshot_entries(
            [SnapshotHashEntry::new(entry.name.clone(), bytes.clone())],
            None,
        );
        let reference = UndoSnapshotRef {
            file: snapshot_dir.to_string_lossy().into_owned(),
            rel: entry.name.clone(),
            state_hash,
        };
        if entry.name.starts_with(WORKSPACE_PREFIX) {
            workspace_files.push(reference);
        } else {
            worktree_files.push(reference);
        }
        hash_entries.push(SnapshotHashEntry::new(entry.name, bytes));
    }

    let sidequests_path = snapshot_dir.join(SIDEQUESTS_FILE);
    fs::write(&sidequests_path, input.sidequests_json)
        .map_err(|source| io_error(&sidequests_path, source))?;
    let sidequests = vec![UndoSnapshotRef {
        file: snapshot_dir.to_string_lossy().into_owned(),
        rel: SIDEQUESTS_FILE.to_owned(),
        state_hash: hash_snapshot_entries(
            [SnapshotHashEntry::new(
                SIDEQUESTS_FILE,
                input.sidequests_json.to_vec(),
            )],
            None,
        ),
    }];

    let manifest = SnapshotManifest {
        version: crate::undo::SNAPSHOT_VERSION,
        kind: crate::undo::SNAPSHOT_KIND.to_owned(),
        created_at: input.created_at.to_owned(),
        repo_root: input.repo_root.to_string_lossy().into_owned(),
        worktree: input.worktree.to_owned(),
        head: input.head.map(str::to_owned),
        ref_name: input.ref_name.map(str::to_owned),
        state_hash: hash_snapshot_entries(hash_entries, input.state_info),
        workspace_files,
        worktree_files,
        sidequests,
    };
    write_snapshot_manifest(snapshot_dir, &manifest)?;
    Ok(manifest)
}

fn walk_workspace(
    directory: &Path,
    prefix: &str,
    output: &mut Vec<SnapshotEntry>,
) -> Result<(), SnapshotCaptureError> {
    let mut children = fs::read_dir(directory)
        .map_err(|source| io_error(directory, source))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|source| io_error(directory, source))?;
    children.sort_by_key(|entry| entry.file_name());

    for entry in children {
        let name =
            entry
                .file_name()
                .into_string()
                .map_err(|name| SnapshotCaptureError::NonUtf8Path {
                    path: directory.join(name),
                })?;
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let source_path = directory.join(&name);
        let file_type = entry
            .file_type()
            .map_err(|source| io_error(&source_path, source))?;
        if file_type.is_dir() {
            if !is_excluded_directory(&name) {
                walk_workspace(&source_path, &relative, output)?;
            }
        } else if file_type.is_file() && !is_excluded_file(&name, &relative) {
            output.push(SnapshotEntry {
                name: format!("{WORKSPACE_PREFIX}{relative}"),
                source_path,
            });
        }
    }
    Ok(())
}

fn is_excluded_directory(name: &str) -> bool {
    matches!(name, "journal" | "carry-guard" | "git-hooks" | "vdiff")
}

fn is_excluded_file(name: &str, relative: &str) -> bool {
    matches!(
        name,
        "journal"
            | "carry-guard"
            | "unsubmit-guard"
            | "git-hooks"
            | "vdiff"
            | "meta.json"
            | "repo-id"
            | ".lock"
            | "state.json"
    ) || relative.split('/').any(|part| part == "carry-guard")
}

fn slash_path(path: &Path) -> Result<String, SnapshotCaptureError> {
    let value = path
        .to_str()
        .ok_or_else(|| SnapshotCaptureError::NonUtf8Path {
            path: path.to_path_buf(),
        })?;
    Ok(value.replace('\\', "/"))
}

fn io_error(path: &Path, source: io::Error) -> SnapshotCaptureError {
    SnapshotCaptureError::Io {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        capture_snapshot, collect_pending_worktree_entries, collect_workspace_entries,
        SnapshotCaptureInput,
    };
    use crate::sidecar::{OpenedFile, PendingChangelist, PendingState};
    use crate::test_support::Required;
    use crate::undo::read_snapshot_manifest;
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_root(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let root = PathBuf::from("target").join("snapshot-tests").join(format!(
            "{name}-{}",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).required("create test root");
        root
    }

    #[test]
    fn workspace_entries_are_sorted_and_exclude_undo_bookkeeping() {
        let root = test_root("workspace-entries");
        fs::create_dir_all(root.join("nested")).required("create nested workspace");
        fs::create_dir_all(root.join("journal")).required("create journal");
        fs::create_dir_all(root.join("carry-guard")).required("create carry guard");
        fs::write(root.join("z.json"), b"z").required("write z");
        fs::write(root.join("nested").join("a.json"), b"a").required("write a");
        fs::write(root.join("journal").join("segment-1"), b"journal").required("write journal");
        fs::write(root.join("meta.json"), b"meta").required("write meta");

        let entries = collect_workspace_entries(&root).required("collect workspace entries");

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            vec!["workspace/nested/a.json", "workspace/z.json"]
        );
    }

    #[test]
    fn pending_entries_skip_deletes_missing_files_and_paths_outside_repo() {
        let root = test_root("pending-entries");
        let inside = root.join("src").join("main.rs");
        fs::create_dir_all(inside.parent().required("main parent")).required("create main parent");
        fs::write(&inside, b"main").required("write main");
        let pending = PendingState {
            version: 2,
            changelists: BTreeMap::from([(
                "default".to_owned(),
                PendingChangelist {
                    description: "test".to_owned(),
                    files: vec![
                        OpenedFile {
                            workspace_path: inside.to_string_lossy().into_owned(),
                            depot_path: "//depot/src/main.rs".to_owned(),
                            action: "edit".to_owned(),
                            file_type: "text".to_owned(),
                            have_rev: "1".to_owned(),
                            opened_at: "2026-09-09T00:00:00Z".to_owned(),
                            auto: None,
                        },
                        OpenedFile {
                            workspace_path: root.join("missing.rs").to_string_lossy().into_owned(),
                            depot_path: "//depot/missing.rs".to_owned(),
                            action: "edit".to_owned(),
                            file_type: "text".to_owned(),
                            have_rev: "1".to_owned(),
                            opened_at: "2026-09-09T00:00:00Z".to_owned(),
                            auto: None,
                        },
                        OpenedFile {
                            workspace_path: inside.to_string_lossy().into_owned(),
                            depot_path: "//depot/src/main.rs".to_owned(),
                            action: "delete".to_owned(),
                            file_type: "text".to_owned(),
                            have_rev: "1".to_owned(),
                            opened_at: "2026-09-09T00:00:00Z".to_owned(),
                            auto: None,
                        },
                        OpenedFile {
                            workspace_path: root
                                .parent()
                                .required("root parent")
                                .join("outside.rs")
                                .to_string_lossy()
                                .into_owned(),
                            depot_path: "//depot/outside.rs".to_owned(),
                            action: "edit".to_owned(),
                            file_type: "text".to_owned(),
                            have_rev: "1".to_owned(),
                            opened_at: "2026-09-09T00:00:00Z".to_owned(),
                            auto: None,
                        },
                    ],
                    created_at: "2026-09-09T00:00:00Z".to_owned(),
                    updated_at: "2026-09-09T00:00:00Z".to_owned(),
                    blocks: None,
                },
            )]),
            chunk_ownership: None,
        };
        fs::write(
            root.parent().required("root parent").join("outside.rs"),
            b"outside",
        )
        .required("write outside");

        let entries =
            collect_pending_worktree_entries(&root, &pending).required("collect pending entries");

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "worktree/src/main.rs");
    }

    #[test]
    fn capture_writes_exact_bytes_and_manifest() {
        let root = test_root("capture");
        let workspace = root.join("workspace");
        let repo = root.join("repo");
        let snapshot = root.join("snapshot");
        fs::create_dir_all(&workspace).required("create workspace");
        fs::create_dir_all(repo.join("src")).required("create repo");
        fs::write(workspace.join("streams.json"), br#"{"current":{}}"#).required("write streams");
        fs::write(repo.join("src").join("main.rs"), b"fn main() {}").required("write source");
        let pending = PendingState {
            version: 2,
            changelists: BTreeMap::from([(
                "default".to_owned(),
                PendingChangelist {
                    description: "test".to_owned(),
                    files: vec![OpenedFile {
                        workspace_path: repo
                            .join("src")
                            .join("main.rs")
                            .to_string_lossy()
                            .into_owned(),
                        depot_path: "//depot/src/main.rs".to_owned(),
                        action: "edit".to_owned(),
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
        };
        let input = SnapshotCaptureInput {
            workspace_root: &workspace,
            repo_root: &repo,
            worktree: "default",
            head: Some("abc"),
            ref_name: Some("refs/heads/main"),
            created_at: "2026-09-09T00:00:00Z",
            pending: &pending,
            sidequests_json: br#"{"version":1,"sidequests":{}}"#,
            state_info: Some("state"),
        };

        let manifest = capture_snapshot(&snapshot, &input).required("capture snapshot");

        assert_eq!(
            fs::read(snapshot.join("workspace").join("streams.json")).required("read workspace"),
            br#"{"current":{}}"#
        );
        assert_eq!(
            fs::read(snapshot.join("worktree").join("src").join("main.rs"))
                .required("read worktree"),
            b"fn main() {}"
        );
        assert_eq!(
            fs::read(snapshot.join("sidequests.json")).required("read sidequests"),
            br#"{"version":1,"sidequests":{}}"#
        );
        assert_eq!(manifest.kind, "soda-undo-snapshot");
        assert_eq!(manifest.workspace_files.len(), 1);
        assert_eq!(manifest.worktree_files.len(), 1);
        assert_eq!(manifest.sidequests.len(), 1);
        assert!(!manifest.state_hash.is_empty());
        assert_eq!(
            read_snapshot_manifest(&snapshot).required("read snapshot manifest"),
            manifest
        );
    }
}

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{DiffFormat, DiffOptions, ErrorCode, Oid, Repository};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::chunks::ChunkView;
use crate::dpk_diff;
use crate::git_engine::{GitDiffEntry, GitRepository};
use crate::sidecar::OpenedFile;
use crate::workspace::{normalize_workspace_path, DEFAULT_CHANGELIST};
use crate::workspace_ops::chunks_for_file;

#[derive(Debug)]
pub enum DiffError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for DiffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for DiffError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, DiffError> {
    if let Some(path) = parse_dpk_path(args)? {
        return dpk_diff::render(&path, requested_root).map_err(|error| match error {
            dpk_diff::DpkDiffError::Invalid(message) => DiffError::Invalid(message),
            dpk_diff::DpkDiffError::Failed(message) => DiffError::Failed(message),
        });
    }
    if let [path] = args {
        if path.starts_with('-') {
            return Err(DiffError::Invalid("usage: diff [<path>]".to_owned()));
        }
        return render_pending_path_diff(path, requested_root);
    }
    if !args.is_empty() {
        return Err(DiffError::Invalid("usage: diff [<path>]".to_owned()));
    }

    let discovered = GitRepository::discover(requested_root)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    let repo_root =
        discovered.info().worktree.clone().ok_or_else(|| {
            DiffError::Failed("the current repository has no worktree".to_owned())
        })?;
    let head = discovered
        .info()
        .head
        .as_deref()
        .ok_or_else(|| DiffError::Failed("the repository has no HEAD commit".to_owned()))?;
    let head = Oid::from_str(head)
        .map_err(|error| DiffError::Failed(format!("could not read HEAD commit: {error}")))?;
    let entries = discovered
        .diff_commit_to_worktree(head)
        .map_err(|error| DiffError::Failed(error.to_string()))?;
    let repository = Repository::open(&repo_root)
        .map_err(|error| DiffError::Failed(format!("could not open repository: {error}")))?;
    let tree = repository
        .find_commit(head)
        .and_then(|commit| commit.tree())
        .map_err(|error| DiffError::Failed(format!("could not read HEAD tree: {error}")))?;
    let patches = native_patch_bodies(&repository, &tree)?;

    let mut records = vec![json!({
        "kind": "meta",
        "head": head.to_string(),
        "previewKind": "worktree",
        "readOnly": true,
    })];
    for (record_index, entry) in entries.iter().enumerate() {
        if is_workspace_path(entry) {
            continue;
        }
        records.push(render_file(
            entry,
            record_index,
            &repo_root,
            &repository,
            &tree,
            patches.get(&entry_key(entry)).map(String::as_str),
        )?);
    }
    Ok(Value::Array(records))
}

fn parse_dpk_path(args: &[String]) -> Result<Option<PathBuf>, DiffError> {
    let mut dpk_path = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-p" | "--from-dpk" => {
                if dpk_path.is_some() {
                    return Err(DiffError::Invalid(
                        "diff accepts only one DPK source".to_owned(),
                    ));
                }
                index += 1;
                let path = args
                    .get(index)
                    .filter(|value| !value.starts_with('-'))
                    .ok_or_else(|| {
                        DiffError::Invalid(format!("{} requires a DPK path", args[index - 1]))
                    })?;
                dpk_path = Some(PathBuf::from(path));
            }
            "-c" | "--changelist" | "-s" | "--stream" | "-i" | "--from" | "-t" | "--to" => {
                if dpk_path.is_some() {
                    return Err(DiffError::Invalid(
                        "-p cannot be combined with other diff source selectors".to_owned(),
                    ));
                }
                return Ok(None);
            }
            value if value.starts_with('-') => {
                if dpk_path.is_some() {
                    return Err(DiffError::Invalid(
                        "-p cannot be combined with other diff source selectors".to_owned(),
                    ));
                }
                return Ok(None);
            }
            _ => {
                if dpk_path.is_some() {
                    return Err(DiffError::Invalid(
                        "-p cannot be combined with other diff source selectors".to_owned(),
                    ));
                }
                return Ok(None);
            }
        }
        index += 1;
    }
    Ok(dpk_path)
}

fn render_file(
    entry: &GitDiffEntry,
    record_index: usize,
    repo_root: &Path,
    repository: &Repository,
    tree: &git2::Tree<'_>,
    raw_patch: Option<&str>,
) -> Result<Value, DiffError> {
    let path = entry_key(entry);
    let old_path = entry.old_path.as_deref().map(normalize_path);
    let new_path = entry.new_path.as_deref().map(normalize_path);
    let old_bytes = match old_path.as_deref() {
        Some(path) => read_head_blob(repository, tree, path)?,
        None => None,
    };
    let new_bytes = match new_path.as_deref() {
        Some(path) => read_worktree_file(repo_root, path)?,
        None => None,
    };
    let file_type = if old_bytes
        .as_deref()
        .into_iter()
        .chain(new_bytes.as_deref())
        .any(is_binary)
    {
        "binary"
    } else {
        "text"
    };
    let action = action_for(entry);
    let patch = raw_patch.map(chunk_only).unwrap_or_default();
    let (additions, deletions) = count_line_changes(&patch);
    let produced_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DiffError::Failed("system clock is before Unix epoch".to_owned()))?
        .as_millis()
        .to_string();
    let old_path_value = old_path.as_deref().unwrap_or("/dev/null");
    let new_path_value = new_path.as_deref().unwrap_or("/dev/null");
    let depot_spec = path.clone();
    let old_content = old_bytes
        .as_deref()
        .and_then(text_content)
        .map(Value::String)
        .unwrap_or(Value::Null);
    let new_content = new_bytes
        .as_deref()
        .and_then(text_content)
        .map(Value::String)
        .unwrap_or(Value::Null);

    Ok(json!({
        "kind": "file",
        "path": path,
        "action": action,
        "oldPath": old_path_value,
        "newPath": new_path_value,
        "format": "unified",
        "additions": additions,
        "deletions": deletions,
        "diff": patch,
        "type": file_type,
        "ocd": ocd_for(action),
        "depotSpec": depot_spec,
        "baseRev": if action == "add" { 0 } else { 1 },
        "mappedSpec": path,
        "oldContent": old_content,
        "newContent": new_content,
        "source": {
            "kind": "sd-diff",
            "formatVersion": 1,
            "origin": "worktree",
            "producedAt": produced_at,
        },
        "readOnly": true,
        "context": {
            "recordIndex": record_index,
            "pendingCl": "default",
            "workspacePath": path,
            "depotPath": depot_spec,
            "action": action,
            "type": file_type,
        },
        "cl": "default",
        "orig": content_reference(old_bytes.as_deref(), old_path_value),
        "changed": content_reference(new_bytes.as_deref(), new_path_value),
    }))
}

fn native_patch_bodies(
    repository: &Repository,
    tree: &git2::Tree<'_>,
) -> Result<BTreeMap<String, String>, DiffError> {
    let mut options = DiffOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let diff = repository
        .diff_tree_to_workdir_with_index(Some(tree), Some(&mut options))
        .map_err(|error| DiffError::Failed(format!("could not render worktree diff: {error}")))?;
    let mut patches = BTreeMap::new();
    diff.print(DiffFormat::Patch, |delta, _, line| {
        let Some(path) = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .and_then(|path| path.to_str())
        else {
            return true;
        };
        let patch = patches
            .entry(normalize_path(path))
            .or_insert_with(String::new);
        let content = String::from_utf8_lossy(line.content());
        match line.origin() {
            'H' => patch.push_str(&content),
            ' ' | '+' | '-' | '=' | '>' | '<' => {
                patch.push(line.origin());
                patch.push_str(&content);
            }
            _ => patch.push_str(&content),
        }
        true
    })
    .map_err(|error| DiffError::Failed(format!("could not read worktree diff patch: {error}")))?;
    Ok(patches)
}

fn read_head_blob(
    repository: &Repository,
    tree: &git2::Tree<'_>,
    path: &str,
) -> Result<Option<Vec<u8>>, DiffError> {
    let entry = match tree.get_path(Path::new(path)) {
        Ok(entry) => entry,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => {
            return Err(DiffError::Failed(format!(
                "could not read HEAD path {path}: {error}"
            )));
        }
    };
    let blob = repository.find_blob(entry.id()).map_err(|error| {
        DiffError::Failed(format!("could not read HEAD content for {path}: {error}"))
    })?;
    Ok(Some(blob.content().to_vec()))
}

fn read_worktree_file(repo_root: &Path, path: &str) -> Result<Option<Vec<u8>>, DiffError> {
    let path = repo_root.join(path);
    match fs::read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(DiffError::Failed(format!(
            "could not read worktree file {}: {error}",
            path.display()
        ))),
    }
}

fn content_reference(bytes: Option<&[u8]>, path: &str) -> Value {
    let Some(bytes) = bytes else {
        return Value::Null;
    };
    let encoding = if is_binary(bytes) { "base64" } else { "utf8" };
    let content = if encoding == "utf8" {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        base64_encode(bytes)
    };
    json!({
        "kind": "inline",
        "content": content,
        "path": path,
        "encoding": encoding,
        "sha256": sha256(bytes),
        "size": bytes.len(),
    })
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        result.push(TABLE[(first >> 2) as usize] as char);
        result.push(TABLE[((first & 0x03) << 4 | second >> 4) as usize] as char);
        result.push(if chunk.len() > 1 {
            TABLE[((second & 0x0f) << 2 | third >> 6) as usize] as char
        } else {
            '='
        });
        result.push(if chunk.len() > 2 {
            TABLE[(third & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    result
}

fn text_content(bytes: &[u8]) -> Option<String> {
    (!is_binary(bytes)).then(|| String::from_utf8(bytes.to_vec()).ok())?
}

fn sha256(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0) || std::str::from_utf8(bytes).is_err()
}

fn entry_key(entry: &GitDiffEntry) -> String {
    entry
        .new_path
        .as_deref()
        .or(entry.old_path.as_deref())
        .map(normalize_path)
        .unwrap_or_default()
}

fn is_workspace_path(entry: &GitDiffEntry) -> bool {
    [entry.old_path.as_deref(), entry.new_path.as_deref()]
        .into_iter()
        .flatten()
        .map(normalize_path)
        .any(|path| path == ".sd" || path.starts_with(".sd/"))
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn action_for(entry: &GitDiffEntry) -> &'static str {
    match entry.status {
        git2::Delta::Added | git2::Delta::Untracked => "add",
        git2::Delta::Deleted => "delete",
        _ => "edit",
    }
}

fn ocd_for(action: &str) -> &'static str {
    match action {
        "add" => "_c_",
        "delete" => "o__",
        _ => "oc_",
    }
}

fn chunk_only(raw_patch: &str) -> String {
    let Some((offset, _)) = raw_patch.match_indices("@@ ").next() else {
        return raw_patch
            .lines()
            .find(|line| line.starts_with("Binary files "))
            .unwrap_or_default()
            .to_owned();
    };
    raw_patch[offset..].to_owned()
}

fn count_line_changes(patch: &str) -> (usize, usize) {
    let additions = patch
        .lines()
        .filter(|line| line.starts_with('+') && !line.starts_with("+++"))
        .count();
    let deletions = patch
        .lines()
        .filter(|line| line.starts_with('-') && !line.starts_with("---"))
        .count();
    (additions, deletions)
}

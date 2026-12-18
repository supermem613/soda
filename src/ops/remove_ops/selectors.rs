use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::git_engine::{GitRepository, GitTreeEntry};
use crate::workspace::normalize_workspace_path;

use super::{RemoveError, TreeIndex};

fn add_exact(exact: &mut BTreeMap<String, Vec<String>>, canonical: &str) {
    let entries = exact
        .entry(normalize_workspace_path(canonical))
        .or_default();
    if !entries.iter().any(|existing| existing == canonical) {
        entries.push(canonical.to_owned());
    }
}

pub(super) fn build_index(entries: Vec<GitTreeEntry>) -> TreeIndex {
    let mut exact: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut prefixes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut dirs = BTreeSet::new();
    let mut modes = BTreeMap::new();
    let mut oids = BTreeMap::new();
    for entry in entries {
        let canonical = entry.path.replace('\\', "/");
        let is_dir = entry.mode == 0o040000 || entry.kind == Some(git2::ObjectType::Tree);
        if is_dir {
            dirs.insert(canonical.clone());
            add_exact(&mut exact, &canonical);
        } else {
            modes.insert(canonical.clone(), entry.mode);
            oids.insert(canonical.clone(), entry.oid.to_string());
            add_exact(&mut exact, &canonical);
            prefixes
                .entry(String::new())
                .or_default()
                .insert(canonical.clone());
        }
        let components: Vec<&str> = canonical.split('/').collect();
        let mut parent = String::new();
        for component in components.iter().take(components.len().saturating_sub(1)) {
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(component);
            dirs.insert(parent.clone());
            add_exact(&mut exact, &parent);
            if !is_dir {
                prefixes
                    .entry(normalize_workspace_path(&parent))
                    .or_default()
                    .insert(canonical.clone());
            }
        }
    }
    TreeIndex {
        exact,
        prefixes,
        dirs,
        modes,
        oids,
    }
}

fn validate_raw_operand(raw: &str) -> Result<(), RemoveError> {
    let normalized = raw.replace('\\', "/");
    if normalized == "//depot"
        || normalized == "//depot/"
        || normalized.starts_with("//depot/")
        || normalized.split('/').any(|component| {
            component.eq_ignore_ascii_case(".git") || component.eq_ignore_ascii_case(".sd")
        })
    {
        return Err(RemoveError::Invalid(format!("path '{raw}' is not allowed")));
    }
    Ok(())
}

pub(super) fn validate_tracked_mode(
    index: &TreeIndex,
    path: &str,
    operand: &str,
    keep_local: bool,
) -> Result<(), RemoveError> {
    match index.modes.get(path).copied() {
        Some(0o100644) => Ok(()),
        Some(0o100755) if keep_local => Ok(()),
        Some(0o100755) => Err(RemoveError::Invalid(format!(
            "executable Git file '{path}' is unsupported in plain remove"
        ))),
        Some(0o120000) => Err(RemoveError::Invalid(format!(
            "symlink selection '{path}' is unsupported"
        ))),
        Some(0o160000) => Err(RemoveError::Invalid(format!(
            "Gitlink selection '{path}' is unsupported"
        ))),
        Some(_) => Err(RemoveError::Invalid(format!(
            "non-regular Git selection '{path}' is unsupported"
        ))),
        None => Err(RemoveError::Invalid(format!(
            "no tracked file matches '{operand}'"
        ))),
    }
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(_metadata: &fs::Metadata) -> bool {
    false
}

pub(super) fn validate_worktree_file(root: &Path, relative: &str) -> Result<(), RemoveError> {
    if relative.is_empty()
        || relative.split('/').any(|component| {
            matches!(component, "." | ".." | "")
                || component.eq_ignore_ascii_case(".git")
                || component.eq_ignore_ascii_case(".sd")
        })
    {
        return Err(RemoveError::Invalid(format!(
            "unsafe remove path '{relative}'"
        )));
    }
    let components: Vec<&str> = relative.split('/').collect();
    let mut current = root.to_path_buf();
    for (position, component) in components.iter().enumerate() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_reparse_point(&metadata) {
                    return Err(RemoveError::Invalid(format!(
                        "reparse-point remove path '{relative}' is unsupported"
                    )));
                }
                if metadata.file_type().is_symlink() {
                    return Err(RemoveError::Invalid(format!(
                        "symlink remove path '{relative}' is unsupported"
                    )));
                }
                if position + 1 < components.len() && !metadata.is_dir() {
                    return Err(RemoveError::Invalid(format!(
                        "remove path '{relative}' crosses a non-directory component"
                    )));
                }
                if position + 1 == components.len() && !metadata.is_file() {
                    return Err(RemoveError::Invalid(format!(
                        "remove path '{relative}' is not a regular worktree file"
                    )));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(RemoveError::Invalid(format!(
                    "remove path '{relative}' is missing from the worktree"
                )));
            }
            Err(error) => return Err(RemoveError::Failed(error.to_string())),
        }
    }
    Ok(())
}

fn relative_from_invocation(
    raw: &str,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<String, RemoveError> {
    validate_raw_operand(raw)?;
    let repo_root =
        repository.info().worktree.as_ref().ok_or_else(|| {
            RemoveError::Failed("the current repository has no worktree".to_owned())
        })?;
    let relative =
        crate::path_policy::repo_relative_literal_for_root(raw, repo_root, requested_root)
            .map_err(|error| match error {
                crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                    RemoveError::Invalid(message)
                }
                crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                    RemoveError::Failed(message)
                }
            })?;
    if !relative.is_empty()
        && relative.split('/').any(|component| {
            matches!(component, "." | ".." | "")
                || component.eq_ignore_ascii_case(".git")
                || component.eq_ignore_ascii_case(".sd")
        })
    {
        return Err(RemoveError::Invalid(format!("path '{raw}' is not allowed")));
    }
    Ok(relative)
}

pub(super) fn scope_queries_for_operands(
    repository: &GitRepository,
    requested_root: &Path,
    operands: &[String],
) -> Option<Vec<(String, bool)>> {
    if operands.is_empty() {
        return None;
    }
    let repo_root = repository.info().worktree.as_ref()?;
    let mut queries: Vec<(String, bool)> = Vec::with_capacity(operands.len());
    for operand in operands {
        if operand.contains('\0') || validate_raw_operand(operand).is_err() {
            return None;
        }
        let normalized = operand.replace('\\', "/");
        if normalized.contains('*')
            || normalized.contains('?')
            || (normalized.contains("...") && normalized != "..." && !normalized.ends_with("/..."))
        {
            let patterns = crate::path_policy::resolve_tracked_selector_patterns(
                operand,
                repo_root,
                requested_root,
                |_| false,
            )
            .ok()?;
            for pattern in patterns {
                let selector = crate::path_policy::OpenedSelector::Pattern(pattern);
                let prefix = selector.scope_pathspec()?;
                if prefix.is_empty() {
                    return None;
                }
                let direct_only = selector.is_direct_children_only();
                queries.push((prefix, direct_only));
            }
            continue;
        }
        let base = if normalized == "." || normalized == "..." {
            return None;
        } else if let Some(prefix) = normalized.strip_suffix("/...") {
            let trimmed = prefix.trim_end_matches('/');
            if trimmed.is_empty() {
                return None;
            }
            trimmed.to_owned()
        } else if normalized.ends_with('/') {
            let trimmed = normalized.trim_end_matches('/');
            if trimmed.is_empty() {
                return None;
            }
            trimmed.to_owned()
        } else {
            normalized
        };
        let relative = relative_from_invocation(&base, repository, requested_root).ok()?;
        if relative.is_empty() {
            return None;
        }
        queries.push((relative, false));
    }
    if queries.is_empty() {
        return None;
    }
    let mut merged: BTreeMap<String, bool> = BTreeMap::new();
    for (prefix, direct_only) in queries {
        merged
            .entry(prefix)
            .and_modify(|existing| *existing = *existing && direct_only)
            .or_insert(direct_only);
    }
    Some(merged.into_iter().collect())
}

pub(super) fn resolve_operand(
    operand: &str,
    repository: &GitRepository,
    requested_root: &Path,
    index: &TreeIndex,
) -> Result<Vec<String>, RemoveError> {
    validate_raw_operand(operand)?;
    let normalized = operand.replace('\\', "/");
    if normalized.contains('*')
        || normalized.contains('?')
        || (normalized.contains("...") && normalized != "..." && !normalized.ends_with("/..."))
    {
        let repo_root = repository.info().worktree.as_ref().ok_or_else(|| {
            RemoveError::Failed("the current repository has no worktree".to_owned())
        })?;
        let patterns = crate::path_policy::resolve_tracked_selector_patterns(
            operand,
            repo_root,
            requested_root,
            |_| false,
        )
        .map_err(|error| match error {
            crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                RemoveError::Invalid(message)
            }
            crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                RemoveError::Failed(message)
            }
        })?;
        for pattern in &patterns {
            if pattern.split('/').any(|component| {
                component.eq_ignore_ascii_case(".git") || component.eq_ignore_ascii_case(".sd")
            }) {
                return Err(RemoveError::Invalid(format!(
                    "path '{operand}' is not allowed"
                )));
            }
        }
        let mut matches = index
            .modes
            .keys()
            .filter(|path| {
                let folded_path = normalize_workspace_path(path);
                patterns.iter().any(|pattern| {
                    let folded_pattern = normalize_workspace_path(pattern);
                    crate::path_policy::glob_match(&folded_pattern, &folded_path)
                })
            })
            .cloned()
            .collect::<Vec<_>>();
        matches.sort();
        matches.dedup();
        if matches.is_empty() {
            return Err(RemoveError::Invalid(format!(
                "no tracked file matches '{operand}'"
            )));
        }
        return Ok(matches);
    }
    let (base, recursive) = if normalized == "." || normalized == "..." {
        (".".to_owned(), true)
    } else if let Some(prefix) = normalized.strip_suffix("/...") {
        let trimmed = prefix.trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(RemoveError::Invalid(format!(
                "path '{operand}' is not allowed"
            )));
        }
        (trimmed.to_owned(), true)
    } else if normalized.ends_with('/') {
        let trimmed = normalized.trim_end_matches('/');
        if trimmed.is_empty() {
            return Err(RemoveError::Invalid(format!(
                "path '{operand}' is not allowed"
            )));
        }
        (trimmed.to_owned(), true)
    } else {
        (normalized, false)
    };
    let relative = relative_from_invocation(&base, repository, requested_root)?;
    let key = normalize_workspace_path(&relative);
    let candidates = index.exact.get(&key).map(Vec::as_slice).unwrap_or(&[]);
    if candidates.len() > 1 {
        return Err(RemoveError::Invalid(format!(
            "remove path is ambiguous: '{operand}'"
        )));
    }
    if recursive {
        if !relative.is_empty()
            && !candidates
                .first()
                .is_some_and(|candidate| index.dirs.contains(candidate))
        {
            return Err(RemoveError::Invalid(format!(
                "no tracked file matches '{operand}'"
            )));
        }
        let prefix = if relative.is_empty() { "" } else { &key };
        let matches = index.prefixes.get(prefix).cloned().unwrap_or_default();
        if matches.is_empty() {
            return Err(RemoveError::Invalid(format!(
                "no tracked file matches '{operand}'"
            )));
        }
        return Ok(matches.into_iter().collect());
    }
    match candidates.first() {
        Some(candidate) if index.dirs.contains(candidate) => {
            let matches = index.prefixes.get(&key).cloned().unwrap_or_default();
            if matches.is_empty() {
                Err(RemoveError::Invalid(format!(
                    "no tracked file matches '{operand}'"
                )))
            } else {
                Ok(matches.into_iter().collect())
            }
        }
        Some(candidate) => Ok(vec![candidate.clone()]),
        None => Err(RemoveError::Invalid(format!(
            "no tracked file matches '{operand}'"
        ))),
    }
}

pub(super) fn check_case_ambiguity(
    index: &TreeIndex,
    selected: &BTreeSet<String>,
) -> Result<(), RemoveError> {
    for canonical in selected {
        let key = normalize_workspace_path(canonical);
        if index.exact.get(&key).is_some_and(|items| items.len() > 1) {
            return Err(RemoveError::Invalid(format!(
                "remove path is ambiguous: '{canonical}'"
            )));
        }
        let components: Vec<&str> = canonical.split('/').collect();
        let mut parent = String::new();
        for component in components.iter().take(components.len().saturating_sub(1)) {
            if !parent.is_empty() {
                parent.push('/');
            }
            parent.push_str(component);
            let dirs = index
                .exact
                .get(&normalize_workspace_path(&parent))
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| index.dirs.contains(*item))
                        .count()
                })
                .unwrap_or(0);
            if dirs > 1 {
                return Err(RemoveError::Invalid(format!(
                    "remove path is ambiguous: '{canonical}'"
                )));
            }
        }
    }
    Ok(())
}

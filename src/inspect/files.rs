use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use git2::{ObjectType, Oid};
use serde_json::{json, Value};

use crate::git_engine::GitRepository;

#[derive(Debug)]
pub enum FilesError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for FilesError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) | Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for FilesError {}

pub fn run(args: &[String], requested_root: &Path) -> Result<Value, FilesError> {
    if args.is_empty() {
        return Err(FilesError::Invalid("usage: files <pattern>...".to_owned()));
    }

    let repository = GitRepository::discover(requested_root)
        .map_err(|error| FilesError::Failed(error.to_string()))?;
    let mut revision = None;
    let mut selectors = Vec::new();
    for argument in args {
        let (path, requested_revision) = split_path_revision(argument);
        if let Some(requested_revision) = requested_revision {
            if revision.is_some_and(|previous| previous != requested_revision) {
                return Err(FilesError::Invalid(
                    "one revision per files query.".to_owned(),
                ));
            }
            revision = Some(requested_revision);
        }
        selectors.push(if path.is_empty() { "**" } else { path });
    }
    let commit = resolve_revision(&repository, revision)?;
    let mut patterns = Vec::new();
    for selector in selectors {
        patterns.extend(tracked_path_patterns_at(
            selector,
            requested_root,
            &repository,
            commit,
        )?);
    }
    let records = matched_tracked_blobs_at(&repository, commit, &patterns)?
        .into_iter()
        .map(|(path, _)| json!({ "path": path }))
        .collect();

    Ok(Value::Array(records))
}

pub(crate) fn split_path_revision(argument: &str) -> (&str, Option<&str>) {
    match argument.split_once('@') {
        Some((path, "")) => (path, None),
        Some((path, revision)) => (path, Some(revision)),
        None => (argument, None),
    }
}

pub(crate) fn resolve_revision(
    repository: &GitRepository,
    revision: Option<&str>,
) -> Result<Oid, FilesError> {
    match revision {
        Some(revision) => repository.resolve_commitish(revision).map_err(|error| {
            FilesError::Invalid(format!("cannot resolve revision @{revision}: {error}"))
        }),
        None => repository
            .head_commit()
            .map_err(|error| FilesError::Failed(error.to_string())),
    }
}

fn pattern_tree_scope(pattern: &str) -> (Option<&str>, bool) {
    if pattern.is_empty() || pattern.contains("//") {
        return (None, false);
    }
    let first_wildcard = [pattern.find('*'), pattern.find('?'), pattern.find("...")]
        .into_iter()
        .flatten()
        .min();
    let Some(wildcard_index) = first_wildcard else {
        return (Some(pattern), true);
    };
    let (prefix, remainder) = match pattern[..wildcard_index].rfind('/') {
        Some(slash) => (Some(&pattern[..slash]), &pattern[slash + 1..]),
        None => (None, pattern),
    };
    // `?` can match `/` in Soda's JS-compatible glob contract; only single-segment `*`
    // without `/`, `...`, `?`, or `**` is bounded to direct children of `prefix`.
    let direct_children_only = !remainder.contains('/')
        && !remainder.contains("...")
        && !remainder.contains('?')
        && !remainder.contains("**");
    (prefix, direct_children_only)
}

fn matched_tracked_blobs_at(
    repository: &GitRepository,
    commit: Oid,
    patterns: &[String],
) -> Result<Vec<(String, Oid)>, FilesError> {
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let mut full_tree = false;
    let mut recursive_prefixes: BTreeSet<String> = BTreeSet::new();
    let mut direct_scopes: BTreeSet<Option<String>> = BTreeSet::new();
    for pattern in patterns {
        match pattern_tree_scope(pattern) {
            (None, false) => {
                full_tree = true;
                break;
            }
            (Some(prefix), false) => {
                recursive_prefixes.insert(prefix.to_owned());
            }
            (prefix, true) => {
                direct_scopes.insert(prefix.map(str::to_owned));
            }
        }
    }

    let mut matched: BTreeMap<String, Oid> = BTreeMap::new();
    if full_tree {
        for entry in repository
            .list_tree(commit)
            .map_err(|error| FilesError::Failed(error.to_string()))?
        {
            if entry.kind == Some(ObjectType::Blob)
                && patterns
                    .iter()
                    .any(|pattern| glob_match(pattern, &entry.path))
            {
                matched.insert(entry.path, entry.oid);
            }
        }
        return Ok(matched.into_iter().collect());
    }

    for prefix in &recursive_prefixes {
        for entry in repository
            .list_tree_prefix(commit, Some(prefix), false)
            .map_err(|error| FilesError::Failed(error.to_string()))?
        {
            if entry.kind == Some(ObjectType::Blob)
                && patterns
                    .iter()
                    .any(|pattern| glob_match(pattern, &entry.path))
            {
                matched.insert(entry.path, entry.oid);
            }
        }
    }

    for scope in direct_scopes {
        if let Some(prefix) = scope.as_deref() {
            if recursive_prefixes.contains(prefix) {
                continue;
            }
        }
        for entry in repository
            .list_tree_prefix(commit, scope.as_deref(), true)
            .map_err(|error| FilesError::Failed(error.to_string()))?
        {
            if entry.kind == Some(ObjectType::Blob)
                && patterns
                    .iter()
                    .any(|pattern| glob_match(pattern, &entry.path))
            {
                matched.insert(entry.path, entry.oid);
            }
        }
    }

    Ok(matched.into_iter().collect())
}

pub(crate) fn expand_tracked_blobs_at(
    raw_path: &str,
    commit: Oid,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<Vec<(String, Oid)>, FilesError> {
    let patterns = tracked_path_patterns_at(raw_path, requested_root, repository, commit)?;
    matched_tracked_blobs_at(repository, commit, &patterns)
}

pub(crate) fn expand_tracked_paths_at(
    raw_path: &str,
    commit: Oid,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<Vec<String>, FilesError> {
    Ok(
        expand_tracked_blobs_at(raw_path, commit, repository, requested_root)?
            .into_iter()
            .map(|(path, _)| path)
            .collect(),
    )
}

fn tracked_path_patterns_at(
    raw_path: &str,
    requested_root: &Path,
    repository: &GitRepository,
    commit: Oid,
) -> Result<Vec<String>, FilesError> {
    let repo_root =
        repository.info().worktree.as_ref().ok_or_else(|| {
            FilesError::Failed("the current repository has no worktree".to_owned())
        })?;
    crate::path_policy::resolve_tracked_selector_patterns(
        raw_path,
        repo_root,
        requested_root,
        |relative| matches!(repository.tree_has_directory(commit, relative), Ok(true)),
    )
    .map_err(|error| match error {
        crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
            FilesError::Invalid(message)
        }
        crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
            FilesError::Failed(message)
        }
    })
}

pub(crate) fn repo_relative_literal(
    raw_path: &str,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<String, FilesError> {
    let repo_root =
        repository.info().worktree.as_ref().ok_or_else(|| {
            FilesError::Failed("the current repository has no worktree".to_owned())
        })?;
    crate::path_policy::repo_relative_literal_for_root(raw_path, repo_root, requested_root).map_err(
        |error| match error {
            crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                FilesError::Invalid(message)
            }
            crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                FilesError::Failed(message)
            }
        },
    )
}

pub(crate) use crate::path_policy::glob_match;

#[cfg(test)]
mod tests {
    use super::glob_match;

    #[test]
    fn depot_ellipsis_matches_tree_under_prefix() {
        assert!(
            glob_match("src/...", "src/foo.ts"),
            "src/... must match src/foo.ts"
        );
        assert!(
            glob_match("src/...", "src/bar.ts"),
            "src/... must match src/bar.ts"
        );
        assert!(
            !glob_match("src/...", "README.md"),
            "src/... must not match README.md"
        );
    }

    #[test]
    fn wildcard_width_matches_source_utf16_units() {
        let paths = ["\u{e9}\u{1f980}.txt", "\u{e9}ab.txt", "dir/\u{e9}ab.txt"];
        let matches: Vec<_> = paths
            .into_iter()
            .filter(|path| glob_match("\u{e9}??.txt", path))
            .collect();
        assert_eq!(matches, ["\u{e9}\u{1f980}.txt", "\u{e9}ab.txt"]);
    }

    #[test]
    fn recursive_wildcard_preserves_source_line_terminator_semantics() {
        let paths = ["a\nb.txt", "a\u{2028}b.txt", "ab.txt", "a/b.txt"];
        let recursive: Vec<_> = paths
            .into_iter()
            .filter(|path| glob_match("a...b.txt", path))
            .collect();
        assert_eq!(recursive, ["ab.txt", "a/b.txt"]);
        let single_segment: Vec<_> = paths
            .into_iter()
            .filter(|path| glob_match("a*b.txt", path))
            .collect();
        assert_eq!(single_segment, ["a\nb.txt", "a\u{2028}b.txt", "ab.txt"]);
    }
}

use std::fmt;
use std::path::{Component, Path};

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
    let paths = tracked_paths_at(&repository, commit)?;
    let mut patterns = Vec::new();
    for selector in selectors {
        patterns.extend(tracked_path_patterns(
            selector,
            requested_root,
            &repository,
            &paths,
        )?);
    }
    let records = paths
        .iter()
        .filter(|path| patterns.iter().any(|pattern| glob_match(pattern, path)))
        .map(|path| json!({ "path": path }))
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

fn tracked_paths_at(repository: &GitRepository, commit: Oid) -> Result<Vec<String>, FilesError> {
    let mut paths: Vec<_> = repository
        .list_tree(commit)
        .map_err(|error| FilesError::Failed(error.to_string()))?
        .into_iter()
        .filter(|entry| entry.kind == Some(ObjectType::Blob))
        .map(|entry| entry.path)
        .collect();
    paths.sort();
    Ok(paths)
}

pub(crate) fn expand_tracked_paths_at(
    raw_path: &str,
    commit: Oid,
    repository: &GitRepository,
    requested_root: &Path,
) -> Result<Vec<String>, FilesError> {
    let paths = tracked_paths_at(repository, commit)?;
    let patterns = tracked_path_patterns(raw_path, requested_root, repository, &paths)?;
    Ok(paths
        .into_iter()
        .filter(|path| patterns.iter().any(|pattern| glob_match(pattern, path)))
        .collect())
}

fn tracked_path_patterns(
    raw_path: &str,
    requested_root: &Path,
    repository: &GitRepository,
    tracked_paths: &[String],
) -> Result<Vec<String>, FilesError> {
    let normalized = raw_path.replace('\\', "/");
    let cleaned = normalized.strip_prefix("//depot/").unwrap_or(&normalized);
    let cleaned = cleaned.strip_prefix("./").unwrap_or(cleaned);
    if matches!(cleaned, "" | "." | "...") {
        let prefix = repo_relative_literal(".", repository, requested_root)?;
        return Ok(vec![if prefix.is_empty() {
            "...".to_owned()
        } else {
            format!("{prefix}/...")
        }]);
    }
    if cleaned.contains('*') || cleaned.contains('?') || cleaned.contains("...") {
        return Ok(vec![cleaned.to_owned()]);
    }
    let relative = repo_relative_literal(cleaned, repository, requested_root)?;
    if relative.is_empty() {
        return Ok(vec!["...".to_owned()]);
    }
    let prefix = format!("{relative}/");
    let is_directory =
        cleaned.ends_with('/') || tracked_paths.iter().any(|path| path.starts_with(&prefix));
    let mut patterns = vec![relative];
    if is_directory {
        patterns.push(format!("{prefix}..."));
    }
    Ok(patterns)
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
    let repo_root = repo_root.canonicalize().map_err(|error| {
        FilesError::Failed(format!("could not resolve repository root: {error}"))
    })?;
    let cwd = requested_root.canonicalize().map_err(|error| {
        FilesError::Failed(format!("could not resolve invocation directory: {error}"))
    })?;
    let normalized = raw_path.replace('\\', "/");
    let cleaned = normalized.strip_prefix("//depot/").unwrap_or(&normalized);
    let joined = cwd.join(cleaned);
    let mut absolute = std::path::PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !absolute.pop() {
                    return Err(FilesError::Invalid(format!(
                        "path '{raw_path}' must stay inside the repository"
                    )));
                }
            }
            component => absolute.push(component.as_os_str()),
        }
    }
    let relative = absolute.strip_prefix(&repo_root).map_err(|_| {
        FilesError::Invalid(format!("path '{raw_path}' must stay inside the repository"))
    })?;
    relative
        .to_str()
        .map(|path| path.replace('\\', "/"))
        .ok_or_else(|| FilesError::Invalid(format!("path '{raw_path}' is not valid UTF-8")))
}

enum GlobToken {
    Recursive,
    Star,
    One,
    Literal(u16),
}

pub(crate) fn glob_match(pattern: &str, value: &str) -> bool {
    let mut tokens = Vec::new();
    let mut remaining = pattern;
    while !remaining.is_empty() {
        if let Some(rest) = remaining.strip_prefix("...") {
            tokens.push(GlobToken::Recursive);
            remaining = rest;
        } else if let Some(character) = remaining.chars().next() {
            match character {
                '*' => tokens.push(GlobToken::Star),
                '?' => tokens.push(GlobToken::One),
                _ => tokens.extend(
                    remaining[..character.len_utf8()]
                        .encode_utf16()
                        .map(GlobToken::Literal),
                ),
            }
            remaining = &remaining[character.len_utf8()..];
        }
    }
    let pattern = tokens;
    // Preserve the source JavaScript regex contract: UTF-16 widths and
    // non-dotall `.` for `?`/`...`, but `[^/]*` for `*`.
    let value: Vec<_> = value.encode_utf16().collect();
    let mut table = vec![vec![false; value.len() + 1]; pattern.len() + 1];
    table[0][0] = true;
    for index in 1..=pattern.len() {
        if matches!(pattern[index - 1], GlobToken::Star | GlobToken::Recursive) {
            table[index][0] = table[index - 1][0];
        }
    }
    for row in 1..=pattern.len() {
        for column in 1..=value.len() {
            let dot_matches = !matches!(value[column - 1], 0x000a | 0x000d | 0x2028 | 0x2029);
            table[row][column] = match pattern[row - 1] {
                GlobToken::Recursive => {
                    table[row - 1][column] || (dot_matches && table[row][column - 1])
                }
                GlobToken::Star => {
                    table[row - 1][column]
                        || (value[column - 1] != u16::from(b'/') && table[row][column - 1])
                }
                GlobToken::One => dot_matches && table[row - 1][column - 1],
                GlobToken::Literal(character) => {
                    table[row - 1][column - 1] && character == value[column - 1]
                }
            };
        }
    }
    table[pattern.len()][value.len()]
}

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

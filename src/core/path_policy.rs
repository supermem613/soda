use std::error::Error;
use std::fmt;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PathPolicyFamily {
    OpenedFileSet,
    TrackedFileSet,
    SingleRepoFile,
    FilesystemArtifact,
    RepoWorktreePath,
    StreamNameAlias,
    Identifier,
    ShelfId,
}

impl PathPolicyFamily {
    pub const ALL: [Self; 8] = [
        Self::OpenedFileSet,
        Self::TrackedFileSet,
        Self::SingleRepoFile,
        Self::FilesystemArtifact,
        Self::RepoWorktreePath,
        Self::StreamNameAlias,
        Self::Identifier,
        Self::ShelfId,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenedFileSet => "opened-file-set",
            Self::TrackedFileSet => "tracked-file-set",
            Self::SingleRepoFile => "single-repo-file",
            Self::FilesystemArtifact => "filesystem-artifact",
            Self::RepoWorktreePath => "repo-worktree-path",
            Self::StreamNameAlias => "stream-name-alias",
            Self::Identifier => "identifier",
            Self::ShelfId => "shelf-id",
        }
    }

    pub const fn spec(self) -> PathPolicyFamilySpec {
        match self {
            Self::OpenedFileSet => PathPolicyFamilySpec {
                family: self,
                dot_meaning: "opened files under the invocation working directory",
                ellipsis_meaning: "opened files recursively under the invocation working directory",
                bare_directory_meaning:
                    "rejected: a bare directory is not a selector, use dir/... to select the opened files under it",
            },
            Self::TrackedFileSet => PathPolicyFamilySpec {
                family: self,
                dot_meaning: "tracked files under the invocation working directory",
                ellipsis_meaning: "tracked files recursively under the invocation working directory",
                bare_directory_meaning: "accepted as a directory selector for tracked files under it",
            },
            Self::SingleRepoFile => PathPolicyFamilySpec {
                family: self,
                dot_meaning: "invalid because the command requires one concrete repo file",
                ellipsis_meaning: "invalid because the command requires one concrete repo file",
                bare_directory_meaning: "invalid because the command requires one concrete repo file",
            },
            Self::FilesystemArtifact => PathPolicyFamilySpec {
                family: self,
                dot_meaning: "literal filesystem path resolved from the invocation working directory",
                ellipsis_meaning: "literal filesystem path segment, not a recursive selector",
                bare_directory_meaning: "literal path segment, not a directory selector",
            },
            Self::RepoWorktreePath => PathPolicyFamilySpec {
                family: self,
                dot_meaning: "the invocation working directory",
                ellipsis_meaning: "literal filesystem path segment, not a recursive selector",
                bare_directory_meaning: "literal path segment, not a directory selector",
            },
            Self::StreamNameAlias => PathPolicyFamilySpec {
                family: self,
                dot_meaning: "the current stream",
                ellipsis_meaning: "literal stream name",
                bare_directory_meaning: "literal value, not a directory selector",
            },
            Self::Identifier => PathPolicyFamilySpec {
                family: self,
                dot_meaning: "literal identifier",
                ellipsis_meaning: "literal identifier",
                bare_directory_meaning: "literal value, not a directory selector",
            },
            Self::ShelfId => PathPolicyFamilySpec {
                family: self,
                dot_meaning: "literal shelf id",
                ellipsis_meaning: "literal shelf id",
                bare_directory_meaning: "literal value, not a directory selector",
            },
        }
    }
}

pub const PATH_POLICY_FAMILY_NAMES: [&str; 8] = [
    "opened-file-set",
    "tracked-file-set",
    "single-repo-file",
    "filesystem-artifact",
    "repo-worktree-path",
    "stream-name-alias",
    "identifier",
    "shelf-id",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PathPolicyFamilySpec {
    pub family: PathPolicyFamily,
    pub dot_meaning: &'static str,
    pub ellipsis_meaning: &'static str,
    pub bare_directory_meaning: &'static str,
}

pub const PATH_POLICY_FAMILIES: [PathPolicyFamilySpec; 8] = [
    PathPolicyFamily::OpenedFileSet.spec(),
    PathPolicyFamily::TrackedFileSet.spec(),
    PathPolicyFamily::SingleRepoFile.spec(),
    PathPolicyFamily::FilesystemArtifact.spec(),
    PathPolicyFamily::RepoWorktreePath.spec(),
    PathPolicyFamily::StreamNameAlias.spec(),
    PathPolicyFamily::Identifier.spec(),
    PathPolicyFamily::ShelfId.spec(),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandPathPolicy {
    pub command: &'static [&'static str],
    pub argument: &'static str,
    pub family: PathPolicyFamily,
}

pub const COMMAND_PATH_POLICIES: [CommandPathPolicy; 51] = [
    CommandPathPolicy {
        command: &["schema"],
        argument: "path",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["revert"],
        argument: "file",
        family: PathPolicyFamily::OpenedFileSet,
    },
    CommandPathPolicy {
        command: &["revert"],
        argument: "change",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["assign"],
        argument: "files",
        family: PathPolicyFamily::OpenedFileSet,
    },
    CommandPathPolicy {
        command: &["chunk"],
        argument: "spec",
        family: PathPolicyFamily::SingleRepoFile,
    },
    CommandPathPolicy {
        command: &["chunks"],
        argument: "file",
        family: PathPolicyFamily::OpenedFileSet,
    },
    CommandPathPolicy {
        command: &["resolve"],
        argument: "file",
        family: PathPolicyFamily::SingleRepoFile,
    },
    CommandPathPolicy {
        command: &["merge"],
        argument: "stream",
        family: PathPolicyFamily::StreamNameAlias,
    },
    CommandPathPolicy {
        command: &["stream", "create"],
        argument: "name",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["stream", "switch"],
        argument: "name",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["stream", "delete"],
        argument: "name",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["diff"],
        argument: "files",
        family: PathPolicyFamily::OpenedFileSet,
    },
    CommandPathPolicy {
        command: &["diff"],
        argument: "-s",
        family: PathPolicyFamily::StreamNameAlias,
    },
    CommandPathPolicy {
        command: &["vdiff"],
        argument: "-s",
        family: PathPolicyFamily::StreamNameAlias,
    },
    CommandPathPolicy {
        command: &["vdiff"],
        argument: "-p",
        family: PathPolicyFamily::FilesystemArtifact,
    },
    CommandPathPolicy {
        command: &["reword"],
        argument: "commit-ish",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["reword"],
        argument: "-c",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["journal"],
        argument: "eventId",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["journal"],
        argument: "-o",
        family: PathPolicyFamily::FilesystemArtifact,
    },
    CommandPathPolicy {
        command: &["journal"],
        argument: "-i",
        family: PathPolicyFamily::FilesystemArtifact,
    },
    CommandPathPolicy {
        command: &["init"],
        argument: "path",
        family: PathPolicyFamily::RepoWorktreePath,
    },
    CommandPathPolicy {
        command: &["connect"],
        argument: "remote",
        family: PathPolicyFamily::RepoWorktreePath,
    },
    CommandPathPolicy {
        command: &["connect"],
        argument: "path",
        family: PathPolicyFamily::RepoWorktreePath,
    },
    CommandPathPolicy {
        command: &["clone"],
        argument: "remote",
        family: PathPolicyFamily::RepoWorktreePath,
    },
    CommandPathPolicy {
        command: &["clone"],
        argument: "path",
        family: PathPolicyFamily::RepoWorktreePath,
    },
    CommandPathPolicy {
        command: &["rewind"],
        argument: "path@rev",
        family: PathPolicyFamily::TrackedFileSet,
    },
    CommandPathPolicy {
        command: &["change"],
        argument: "cl",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["files"],
        argument: "patterns",
        family: PathPolicyFamily::TrackedFileSet,
    },
    CommandPathPolicy {
        command: &["print"],
        argument: "files",
        family: PathPolicyFamily::TrackedFileSet,
    },
    CommandPathPolicy {
        command: &["materialize"],
        argument: "path",
        family: PathPolicyFamily::SingleRepoFile,
    },
    CommandPathPolicy {
        command: &["materialize"],
        argument: "-c",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["describe"],
        argument: "cls",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["filelog"],
        argument: "files",
        family: PathPolicyFamily::TrackedFileSet,
    },
    CommandPathPolicy {
        command: &["pack"],
        argument: "change",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["pack"],
        argument: "-o",
        family: PathPolicyFamily::FilesystemArtifact,
    },
    CommandPathPolicy {
        command: &["pack"],
        argument: "-p",
        family: PathPolicyFamily::FilesystemArtifact,
    },
    CommandPathPolicy {
        command: &["apply"],
        argument: "file",
        family: PathPolicyFamily::FilesystemArtifact,
    },
    CommandPathPolicy {
        command: &["apply"],
        argument: "-c",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["recovery"],
        argument: "op",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["recovery"],
        argument: "-o",
        family: PathPolicyFamily::FilesystemArtifact,
    },
    CommandPathPolicy {
        command: &["recovery"],
        argument: "-i",
        family: PathPolicyFamily::FilesystemArtifact,
    },
    CommandPathPolicy {
        command: &["sidequest"],
        argument: "op",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["sidequest"],
        argument: "name",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["sidequest"],
        argument: "-l",
        family: PathPolicyFamily::RepoWorktreePath,
    },
    CommandPathPolicy {
        command: &["sidequest"],
        argument: "-O",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["sidequest"],
        argument: "-t",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["shelf", "save"],
        argument: "cl",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["shelf", "show"],
        argument: "id",
        family: PathPolicyFamily::ShelfId,
    },
    CommandPathPolicy {
        command: &["shelf", "restore"],
        argument: "id",
        family: PathPolicyFamily::ShelfId,
    },
    CommandPathPolicy {
        command: &["shelf", "restore"],
        argument: "-c",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["shelf", "delete"],
        argument: "id",
        family: PathPolicyFamily::ShelfId,
    },
];

pub fn lookup_command_path_policies(
    command: &[&str],
    argument: &str,
) -> Vec<&'static CommandPathPolicy> {
    COMMAND_PATH_POLICIES
        .iter()
        .filter(|policy| policy.command == command && policy.argument == argument)
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathSelectorKind {
    Dot,
    Ellipsis,
    Wildcard,
    QuestionMark,
    TrailingEllipsis,
}

pub type RepoFileSetSelector = PathSelectorKind;

pub fn normalize_selector(value: &str) -> String {
    value.replace('\\', "/")
}

pub fn classify_selector(value: &str) -> Option<PathSelectorKind> {
    let normalized = normalize_selector(value);
    if normalized == "." {
        return Some(PathSelectorKind::Dot);
    }
    if normalized == "..." {
        return Some(PathSelectorKind::Ellipsis);
    }
    if normalized.contains('*') {
        return Some(PathSelectorKind::Wildcard);
    }
    if normalized.contains('?') {
        return Some(PathSelectorKind::QuestionMark);
    }
    if normalized.ends_with("/...") {
        return Some(PathSelectorKind::TrailingEllipsis);
    }
    None
}

pub fn classify_repo_file_selector(value: &str) -> Option<PathSelectorKind> {
    classify_selector(value)
}

pub fn is_repo_file_set_selector(value: &str) -> bool {
    classify_selector(value).is_some()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConcreteRepoFileError {
    command: String,
    value: String,
}

impl ConcreteRepoFileError {
    pub fn command(&self) -> &str {
        &self.command
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn sd_message(&self) -> String {
        format!(
            "soda: {} needs one concrete file; selectors such as \".\", \"...\", \"*\" and \"?\" are not accepted.",
            self.command
        )
    }

    pub const fn hint(&self) -> &'static str {
        "Pass a concrete repo file path. Use set-oriented commands such as files, diff, or chunks when you need selectors."
    }
}

impl fmt::Display for ConcreteRepoFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.sd_message())
    }
}

impl Error for ConcreteRepoFileError {}

pub fn assert_concrete_repo_file_arg(
    command: &str,
    value: &str,
) -> Result<(), ConcreteRepoFileError> {
    if is_repo_file_set_selector(value) {
        return Err(ConcreteRepoFileError {
            command: command.to_owned(),
            value: value.to_owned(),
        });
    }
    Ok(())
}

pub fn validate_concrete_repo_file_arg(
    command: &str,
    value: &str,
) -> Result<(), ConcreteRepoFileError> {
    assert_concrete_repo_file_arg(command, value)
}

pub fn invocation_working_dir(working_dir: Option<&Path>, fallback_process_dir: &Path) -> PathBuf {
    working_dir.unwrap_or(fallback_process_dir).to_path_buf()
}

pub fn resolve_filesystem_artifact_path(working_dir: &Path, user_path: &Path) -> PathBuf {
    resolve_path(working_dir, user_path)
}

pub fn resolve_repo_worktree_path(working_dir: &Path, user_path: &Path) -> PathBuf {
    resolve_path(working_dir, user_path)
}

fn resolve_path(working_dir: &Path, user_path: &Path) -> PathBuf {
    let joined = if user_path.is_absolute() {
        user_path.to_path_buf()
    } else {
        working_dir.join(user_path)
    };
    normalize_path(&joined)
}

fn normalize_path(path: &Path) -> PathBuf {
    let absolute = path.is_absolute();
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                normalized.push(component.as_os_str());
            }
            Component::CurDir => {}
            Component::Normal(value) => normalized.push(value),
            Component::ParentDir => {
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    normalized.pop();
                } else if !absolute {
                    normalized.push(component.as_os_str());
                }
            }
        }
    }

    normalized
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum RepoRelativeLiteralError {
    Invalid(String),
    Failed(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum OpenedSelector {
    Literal(String),
    Pattern(String),
}

impl OpenedSelector {
    pub(crate) fn is_pattern(&self) -> bool {
        matches!(self, Self::Pattern(_))
    }

    pub(crate) fn scope_pathspec(&self) -> Option<String> {
        match self {
            Self::Literal(path) => {
                let trimmed = path.trim_matches('/');
                (!trimmed.is_empty() && !trimmed.contains('\0')).then(|| trimmed.to_owned())
            }
            Self::Pattern(pattern) => {
                if pattern.contains('\0') {
                    return None;
                }
                let mut literal_segments = Vec::new();
                for segment in pattern.split('/') {
                    if segment.is_empty() {
                        continue;
                    }
                    if segment.contains('*') || segment.contains('?') || segment.contains("...") {
                        break;
                    }
                    literal_segments.push(segment);
                }
                (!literal_segments.is_empty()).then(|| literal_segments.join("/"))
            }
        }
    }

    /// Returns true when this selector can only match direct children of
    /// `scope_pathspec()` (or repository root when `scope_pathspec()` is `None`).
    pub(crate) fn is_direct_children_only(&self) -> bool {
        let Self::Pattern(pattern) = self else {
            return false;
        };
        if pattern.contains("...") {
            return false;
        }
        let remainder = match self.scope_pathspec() {
            Some(prefix) => pattern
                .strip_prefix(&prefix)
                .and_then(|rest| rest.strip_prefix('/'))
                .unwrap_or(""),
            None => pattern.as_str(),
        };
        !remainder.is_empty() && !remainder.contains('/')
    }

    pub(crate) fn matches(&self, candidate_repo_rel: &str) -> bool {
        let candidate = crate::workspace::normalize_workspace_path(candidate_repo_rel);
        match self {
            Self::Literal(literal) => {
                candidate == crate::workspace::normalize_workspace_path(literal)
            }
            Self::Pattern(pattern) => {
                let normalized_pattern = crate::workspace::normalize_workspace_path(pattern);
                glob_match(&normalized_pattern, &candidate)
            }
        }
    }
}

pub(crate) fn scope_pathspecs_for_selectors(selectors: &[OpenedSelector]) -> Option<Vec<String>> {
    if selectors.is_empty() {
        return None;
    }
    let mut prefixes = Vec::with_capacity(selectors.len());
    for selector in selectors {
        let prefix = selector.scope_pathspec()?;
        if !prefixes.contains(&prefix) {
            prefixes.push(prefix);
        }
    }
    Some(prefixes)
}

#[derive(Clone, Copy)]
enum GlobToken {
    Recursive,
    RecursiveDirSegment,
    Star,
    One,
    Literal(u16),
}

pub(crate) fn glob_match(pattern: &str, value: &str) -> bool {
    let mut tokens = Vec::new();
    let mut remaining = pattern;
    let mut at_segment_start = true;
    while !remaining.is_empty() {
        if at_segment_start && remaining.starts_with(".../") {
            tokens.push(GlobToken::RecursiveDirSegment);
            remaining = &remaining[4..];
            at_segment_start = true;
        } else if let Some(rest) = remaining.strip_prefix("...") {
            tokens.push(GlobToken::Recursive);
            remaining = rest;
            at_segment_start = false;
        } else if let Some(character) = remaining.chars().next() {
            match character {
                '*' => {
                    tokens.push(GlobToken::Star);
                    at_segment_start = false;
                }
                '?' => {
                    tokens.push(GlobToken::One);
                    at_segment_start = false;
                }
                _ => {
                    tokens.extend(
                        remaining[..character.len_utf8()]
                            .encode_utf16()
                            .map(GlobToken::Literal),
                    );
                    at_segment_start = character == '/';
                }
            }
            remaining = &remaining[character.len_utf8()..];
        }
    }
    let pattern = tokens;
    // Preserve the source JavaScript regex contract: UTF-16 widths and
    // non-dotall `.` for `?`/`...`, `[^/]*` for `*`, and zero-or-more
    // directory segments for `.../` at segment boundaries.
    let value: Vec<_> = value.encode_utf16().collect();
    let mut table = vec![vec![false; value.len() + 1]; pattern.len() + 1];
    table[0][0] = true;
    for index in 1..=pattern.len() {
        if matches!(
            pattern[index - 1],
            GlobToken::Star | GlobToken::Recursive | GlobToken::RecursiveDirSegment
        ) {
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
                GlobToken::RecursiveDirSegment => {
                    // Match empty (zero intermediate dirs), or consume any prefix
                    // ending at `/` whose characters all satisfy `dot_matches`.
                    if table[row - 1][column] {
                        true
                    } else if value[column - 1] == u16::from(b'/') {
                        let mut matched = false;
                        let mut start = column - 1;
                        loop {
                            if table[row - 1][start] {
                                matched = true;
                                break;
                            }
                            if start == 0 {
                                break;
                            }
                            start -= 1;
                            if matches!(value[start], 0x000a | 0x000d | 0x2028 | 0x2029) {
                                break;
                            }
                        }
                        matched
                    } else {
                        false
                    }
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

pub(crate) fn repo_relative_literal_for_root(
    raw_path: &str,
    repo_root: &Path,
    requested_root: &Path,
) -> Result<String, RepoRelativeLiteralError> {
    LiteralRoots::resolve(repo_root, requested_root)?.repo_relative_literal(raw_path)
}

/// Canonical roots for a path list. Resolving them once keeps a long list off the filesystem.
pub(crate) struct LiteralRoots<'a> {
    repo_root: &'a Path,
    canonical_repo_root: PathBuf,
    canonical_cwd: PathBuf,
}

impl<'a> LiteralRoots<'a> {
    pub(crate) fn resolve(
        repo_root: &'a Path,
        requested_root: &Path,
    ) -> Result<Self, RepoRelativeLiteralError> {
        let canonical_repo_root = repo_root.canonicalize().map_err(|error| {
            RepoRelativeLiteralError::Failed(format!("could not resolve repository root: {error}"))
        })?;
        let canonical_cwd = requested_root.canonicalize().map_err(|error| {
            RepoRelativeLiteralError::Failed(format!(
                "could not resolve invocation directory: {error}"
            ))
        })?;
        Ok(Self {
            repo_root,
            canonical_repo_root,
            canonical_cwd,
        })
    }

    pub(crate) fn repo_relative_literal(
        &self,
        raw_path: &str,
    ) -> Result<String, RepoRelativeLiteralError> {
        let Self {
            repo_root,
            canonical_repo_root,
            canonical_cwd,
        } = self;
        let normalized = raw_path.replace('\\', "/");
        let (depot_anchored, cleaned) = match normalized.strip_prefix("//depot/") {
            Some(rest) => (true, rest),
            None => (false, normalized.as_str()),
        };
        if !depot_anchored && Path::new(cleaned).is_absolute() {
            let normalized_abs = normalize_path(Path::new(cleaned));
            let relative = crate::git_engine::rel_repo_path(&normalized_abs, repo_root);
            if relative == ".." || relative.starts_with("../") {
                let canonical_rel =
                    crate::git_engine::rel_repo_path(&normalized_abs, canonical_repo_root);
                if canonical_rel == ".." || canonical_rel.starts_with("../") {
                    return Err(RepoRelativeLiteralError::Invalid(format!(
                        "path '{raw_path}' must stay inside the repository"
                    )));
                }
                return Ok(if canonical_rel == "." {
                    String::new()
                } else {
                    canonical_rel
                });
            }
            return Ok(if relative == "." {
                String::new()
            } else {
                relative
            });
        }
        let anchor = if depot_anchored {
            canonical_repo_root
        } else {
            canonical_cwd
        };
        let joined = anchor.join(cleaned);
        let mut absolute = PathBuf::new();
        for component in joined.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !absolute.pop() {
                        return Err(RepoRelativeLiteralError::Invalid(format!(
                            "path '{raw_path}' must stay inside the repository"
                        )));
                    }
                }
                component => absolute.push(component.as_os_str()),
            }
        }
        let relative = absolute.strip_prefix(canonical_repo_root).map_err(|_| {
            RepoRelativeLiteralError::Invalid(format!(
                "path '{raw_path}' must stay inside the repository"
            ))
        })?;
        relative
            .to_str()
            .map(|path| path.replace('\\', "/"))
            .ok_or_else(|| {
                RepoRelativeLiteralError::Invalid(format!("path '{raw_path}' is not valid UTF-8"))
            })
    }
}

fn segment_has_wildcard(segment: &str) -> bool {
    segment.contains('*') || segment.contains('?') || segment.contains("...")
}

fn resolve_wildcard_pattern(
    raw_path: &str,
    repo_root: &Path,
    requested_root: &Path,
) -> Result<Option<String>, RepoRelativeLiteralError> {
    let normalized = raw_path.replace('\\', "/");
    let (depot_anchored, cleaned_raw) = match normalized.strip_prefix("//depot/") {
        Some(rest) => (true, rest),
        None => (false, normalized.as_str()),
    };
    let anchor_root = if depot_anchored {
        repo_root
    } else {
        requested_root
    };
    let mut trimmed = cleaned_raw;
    if !depot_anchored && !Path::new(trimmed).is_absolute() {
        while let Some(rest) = trimmed.strip_prefix("./") {
            trimmed = rest;
        }
    }
    if matches!(trimmed, "" | "." | "...") {
        if depot_anchored {
            return Ok(Some("...".to_owned()));
        }
        let prefix = repo_relative_literal_for_root(".", repo_root, anchor_root)?;
        return Ok(Some(if prefix.is_empty() {
            "...".to_owned()
        } else {
            format!("{prefix}/...")
        }));
    }
    if !segment_has_wildcard(trimmed) {
        return Ok(None);
    }

    let is_absolute = !depot_anchored && Path::new(trimmed).is_absolute();
    let segments = trimmed.split('/').collect::<Vec<_>>();
    let Some(first_wildcard_index) = segments
        .iter()
        .position(|segment| segment_has_wildcard(segment))
    else {
        return Ok(None);
    };

    let mut suffix = Vec::new();
    for segment in &segments[first_wildcard_index..] {
        if *segment == ".." {
            return Err(RepoRelativeLiteralError::Invalid(format!(
                "path '{raw_path}' must stay inside the repository"
            )));
        }
        if segment.is_empty() || *segment == "." {
            continue;
        }
        suffix.push(*segment);
    }
    if suffix.is_empty() {
        return Ok(None);
    }

    let resolved_prefix = if first_wildcard_index == 0 {
        if depot_anchored {
            String::new()
        } else {
            repo_relative_literal_for_root(".", repo_root, anchor_root)?
        }
    } else {
        let prefix_raw = if is_absolute {
            let joined = segments[..first_wildcard_index].join("/");
            if joined.is_empty() {
                "/".to_owned()
            } else if joined.ends_with(':') {
                format!("{joined}/")
            } else {
                joined
            }
        } else {
            segments[..first_wildcard_index].join("/")
        };
        let literal_input = if depot_anchored {
            format!("//depot/{prefix_raw}")
        } else {
            prefix_raw
        };
        repo_relative_literal_for_root(&literal_input, repo_root, anchor_root).map_err(|error| {
            match error {
                RepoRelativeLiteralError::Invalid(_) => RepoRelativeLiteralError::Invalid(format!(
                    "path '{raw_path}' must stay inside the repository"
                )),
                RepoRelativeLiteralError::Failed(message) => {
                    RepoRelativeLiteralError::Failed(message)
                }
            }
        })?
    };

    let suffix_joined = suffix.join("/");
    Ok(Some(if resolved_prefix.is_empty() {
        suffix_joined
    } else {
        format!("{resolved_prefix}/{suffix_joined}")
    }))
}

pub(crate) fn resolve_opened_selector(
    raw_path: &str,
    repo_root: &Path,
    requested_root: &Path,
    is_known_dir: impl Fn(&str) -> bool,
) -> Result<OpenedSelector, RepoRelativeLiteralError> {
    if raw_path.trim().is_empty() {
        return Err(RepoRelativeLiteralError::Invalid(
            "file path must not be empty".to_owned(),
        ));
    }
    if let Some(pattern) = resolve_wildcard_pattern(raw_path, repo_root, requested_root)? {
        return Ok(OpenedSelector::Pattern(pattern));
    }

    let normalized = raw_path.replace('\\', "/");
    let explicit_trailing_slash = normalized.ends_with('/');
    let relative = repo_relative_literal_for_root(raw_path, repo_root, requested_root)?;
    let bare_directory_hint = |raw: &str| {
        let trimmed = raw.replace('\\', "/");
        let trimmed = trimmed.trim_end_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            "...".to_owned()
        } else {
            format!("{trimmed}/...")
        }
    };
    if relative.is_empty() {
        return Err(RepoRelativeLiteralError::Invalid(format!(
            "a bare directory is not a selector; use {}",
            bare_directory_hint(raw_path)
        )));
    }
    if explicit_trailing_slash || repo_root.join(&relative).is_dir() || is_known_dir(&relative) {
        return Err(RepoRelativeLiteralError::Invalid(format!(
            "a bare directory is not a selector; use {}",
            bare_directory_hint(raw_path)
        )));
    }
    Ok(OpenedSelector::Literal(relative))
}

pub(crate) fn resolve_opened_filter_selector(
    raw_path: &str,
    repo_root: &Path,
    requested_root: &Path,
    is_known_dir: impl Fn(&str) -> bool,
) -> Result<OpenedSelector, RepoRelativeLiteralError> {
    if raw_path.trim().is_empty() {
        return Err(RepoRelativeLiteralError::Invalid(
            "file path must not be empty".to_owned(),
        ));
    }
    if let Some(pattern) = resolve_wildcard_pattern(raw_path, repo_root, requested_root)? {
        return Ok(OpenedSelector::Pattern(pattern));
    }

    let normalized = raw_path.replace('\\', "/");
    let explicit_trailing_slash = normalized.ends_with('/');
    let relative = repo_relative_literal_for_root(raw_path, repo_root, requested_root)?;
    if relative.is_empty() {
        return Ok(OpenedSelector::Pattern("...".to_owned()));
    }
    if explicit_trailing_slash || repo_root.join(&relative).is_dir() || is_known_dir(&relative) {
        return Ok(OpenedSelector::Pattern(format!("{relative}/...")));
    }
    Ok(OpenedSelector::Literal(relative))
}

pub(crate) fn resolve_tracked_selector_patterns(
    raw_path: &str,
    repo_root: &Path,
    requested_root: &Path,
    is_known_dir: impl Fn(&str) -> bool,
) -> Result<Vec<String>, RepoRelativeLiteralError> {
    if raw_path.trim().is_empty() {
        return Err(RepoRelativeLiteralError::Invalid(
            "file path must not be empty".to_owned(),
        ));
    }
    if let Some(pattern) = resolve_wildcard_pattern(raw_path, repo_root, requested_root)? {
        return Ok(vec![pattern]);
    }

    let normalized = raw_path.replace('\\', "/");
    let explicit_trailing_slash = normalized.ends_with('/');
    let relative = repo_relative_literal_for_root(raw_path, repo_root, requested_root)?;
    if relative.is_empty() {
        return Ok(vec!["...".to_owned()]);
    }
    let is_directory =
        explicit_trailing_slash || repo_root.join(&relative).is_dir() || is_known_dir(&relative);
    let mut patterns = vec![relative.clone()];
    if is_directory {
        patterns.push(format!("{relative}/..."));
    }
    Ok(patterns)
}

#[cfg(test)]
mod path_policy_tests {
    use super::{
        assert_concrete_repo_file_arg, classify_selector, invocation_working_dir,
        is_repo_file_set_selector, lookup_command_path_policies, resolve_filesystem_artifact_path,
        resolve_repo_worktree_path, PathPolicyFamily, PathSelectorKind, COMMAND_PATH_POLICIES,
        PATH_POLICY_FAMILIES, PATH_POLICY_FAMILY_NAMES,
    };
    use crate::test_support::{Required, RequiredErr};
    use std::path::{Path, PathBuf};

    #[test]
    fn command_path_policy_table_matches_typescript_rows() {
        assert_eq!(COMMAND_PATH_POLICIES.len(), 51);
        assert_eq!(COMMAND_PATH_POLICIES[0].command, ["schema"]);
        assert_eq!(COMMAND_PATH_POLICIES[0].argument, "path");
        assert_eq!(
            COMMAND_PATH_POLICIES[0].family,
            PathPolicyFamily::Identifier
        );
        assert_eq!(COMMAND_PATH_POLICIES[8].command, ["stream", "create"]);
        assert_eq!(COMMAND_PATH_POLICIES[8].argument, "name");
        assert_eq!(
            COMMAND_PATH_POLICIES[8].family,
            PathPolicyFamily::Identifier
        );
        assert_eq!(COMMAND_PATH_POLICIES[50].command, ["shelf", "delete"]);
        assert_eq!(COMMAND_PATH_POLICIES[50].argument, "id");
        assert_eq!(COMMAND_PATH_POLICIES[50].family, PathPolicyFamily::ShelfId);
    }

    #[test]
    fn command_path_policy_switches_are_published() {
        for policy in COMMAND_PATH_POLICIES
            .iter()
            .filter(|policy| policy.argument.starts_with('-'))
        {
            assert!(
                crate::command_contract::accepts_switch(policy.command, policy.argument),
                "{:?} has no switch {}",
                policy.command,
                policy.argument
            );
        }
    }

    #[test]
    fn command_path_policy_lookup_is_deterministic_for_single_and_multi_word_commands() {
        let single_word = lookup_command_path_policies(&["vdiff"], "-p");
        assert_eq!(single_word.len(), 1);
        assert_eq!(single_word[0].family, PathPolicyFamily::FilesystemArtifact);

        let multi_word = lookup_command_path_policies(&["shelf", "restore"], "-c");
        assert_eq!(multi_word.len(), 1);
        assert_eq!(multi_word[0].argument, "-c");
        assert_eq!(multi_word[0].family, PathPolicyFamily::Identifier);

        let unknown = lookup_command_path_policies(&["unknown"], "value");
        assert!(unknown.is_empty());
        let wrong_argument = lookup_command_path_policies(&["shelf", "restore"], "missing");
        assert!(wrong_argument.is_empty());
    }

    #[test]
    fn path_policy_families_match_typescript_names_and_descriptions() {
        assert_eq!(
            PathPolicyFamily::ALL
                .iter()
                .map(|family| family.as_str())
                .collect::<Vec<_>>(),
            PATH_POLICY_FAMILY_NAMES
        );
        assert_eq!(PATH_POLICY_FAMILIES.len(), 8);
        assert_eq!(
            PathPolicyFamily::OpenedFileSet
                .spec()
                .bare_directory_meaning,
            "rejected: a bare directory is not a selector, use dir/... to select the opened files under it"
        );
        assert_eq!(
            PathPolicyFamily::SingleRepoFile.spec().dot_meaning,
            "invalid because the command requires one concrete repo file"
        );
        assert_eq!(
            PathPolicyFamily::FilesystemArtifact.spec().ellipsis_meaning,
            "literal filesystem path segment, not a recursive selector"
        );
    }

    #[test]
    fn path_policy_selector_classification_normalizes_backslashes() {
        assert_eq!(classify_selector("."), Some(PathSelectorKind::Dot));
        assert_eq!(classify_selector("..."), Some(PathSelectorKind::Ellipsis));
        assert_eq!(
            classify_selector("src\\**\\*.rs"),
            Some(PathSelectorKind::Wildcard)
        );
        assert_eq!(
            classify_selector("src\\file?.rs"),
            Some(PathSelectorKind::QuestionMark)
        );
        assert_eq!(
            classify_selector("src\\..."),
            Some(PathSelectorKind::TrailingEllipsis)
        );
    }

    #[test]
    fn path_policy_selector_classification_accepts_concrete_paths() {
        assert_eq!(classify_selector("src/main.rs"), None);
        assert!(!is_repo_file_set_selector("src/main.rs"));
        assert!(!is_repo_file_set_selector("src\\main.rs"));
    }

    #[test]
    fn path_policy_concrete_file_validation_accepts_an_ordinary_path() {
        assert_concrete_repo_file_arg("resolve", "src/main.rs")
            .required("ordinary concrete paths are valid");
    }

    #[test]
    fn path_policy_concrete_file_validation_refuses_selectors_with_typed_error() {
        let error = assert_concrete_repo_file_arg("resolve", "src\\...")
            .required_err("repo-file selectors must be refused");

        assert_eq!(error.command(), "resolve");
        assert_eq!(error.value(), "src\\...");
        assert_eq!(
            error.to_string(),
            "soda: resolve needs one concrete file; selectors such as \".\", \"...\", \"*\" and \"?\" are not accepted."
        );
        assert_eq!(
            error.hint(),
            "Pass a concrete repo file path. Use set-oriented commands such as files, diff, or chunks when you need selectors."
        );
    }

    #[test]
    fn path_policy_invocation_working_dir_uses_only_supplied_paths() {
        let fallback = Path::new("explicit-process-dir");
        let invocation = Path::new("explicit-invocation-dir");

        assert_eq!(invocation_working_dir(None, fallback), fallback);
        assert_eq!(
            invocation_working_dir(Some(invocation), fallback),
            invocation
        );
    }

    #[test]
    fn path_policy_resolves_filesystem_artifacts_without_ambient_configuration() {
        let working_dir = Path::new("repo").join("worktree");
        let expected = PathBuf::from("repo").join("worktree").join("artifact");

        assert_eq!(
            resolve_filesystem_artifact_path(&working_dir, Path::new("./tmp/../artifact")),
            expected
        );
    }

    #[test]
    fn path_policy_resolves_repo_worktree_paths_without_ambient_configuration() {
        let working_dir = Path::new("repo").join("worktree");
        let expected = PathBuf::from("repo").join("sibling");

        assert_eq!(
            resolve_repo_worktree_path(&working_dir, Path::new("../sibling/.")),
            expected
        );
    }

    #[test]
    fn glob_match_distinguishes_single_dir_star_from_recursive_ellipsis() {
        use super::glob_match;

        assert!(glob_match("foo/*", "foo/a.rs"));
        assert!(!glob_match("foo/*", "foo/sub/b.rs"));
        assert!(glob_match("foo/...", "foo/a.rs"));
        assert!(glob_match("foo/...", "foo/sub/b.rs"));
        assert!(!glob_match("foo/...", "foobar/a.rs"));
        assert!(glob_match("foo/.../*.rs", "foo/a.rs"));
        assert!(glob_match("foo/.../*.rs", "foo/sub/b.rs"));
        assert!(glob_match("foo/.../*.rs", "foo/sub/deep/c.rs"));
        assert!(!glob_match("foo/.../*.rs", "foo/sub/b.txt"));
        assert!(glob_match(".../*.rs", "root.rs"));
        assert!(glob_match(".../*.rs", "foo/sub/b.rs"));
    }

    #[test]
    fn resolve_opened_selector_handles_subdir_globs_depot_and_bare_dir_rejection() {
        use super::{
            resolve_opened_filter_selector, resolve_opened_selector,
            resolve_tracked_selector_patterns, OpenedSelector, RepoRelativeLiteralError,
        };
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let unique = format!(
            "soda-path-policy-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        );
        let root = std::env::temp_dir().join(unique);
        let foo = root.join("foo");
        let sub = foo.join("sub");
        std::fs::create_dir_all(&sub).required("create temp dirs");

        assert_eq!(
            resolve_opened_selector("./foo/...", &root, &root, |_| false).required("dir/..."),
            OpenedSelector::Pattern("foo/...".to_owned())
        );
        assert_eq!(
            resolve_opened_selector("./foo/*", &root, &root, |_| false).required("dir/*"),
            OpenedSelector::Pattern("foo/*".to_owned())
        );
        assert_eq!(
            resolve_opened_selector("*", &root, &foo, |_| false).required("subdir *"),
            OpenedSelector::Pattern("foo/*".to_owned())
        );
        assert_eq!(
            resolve_opened_selector(".", &root, &foo, |_| false).required("subdir ."),
            OpenedSelector::Pattern("foo/...".to_owned())
        );
        assert_eq!(
            resolve_opened_selector("//depot/foo/*", &root, &sub, |_| false)
                .required("depot anchor"),
            OpenedSelector::Pattern("foo/*".to_owned())
        );
        let bare = resolve_opened_selector("foo", &root, &root, |_| false)
            .required_err("bare dir rejected");
        assert_eq!(
            bare,
            RepoRelativeLiteralError::Invalid(
                "a bare directory is not a selector; use foo/...".to_owned()
            )
        );
        let escape = resolve_opened_selector("../outside/*", &root, &root, |_| false)
            .required_err("escape rejected");
        assert!(matches!(escape, RepoRelativeLiteralError::Invalid(_)));

        assert_eq!(
            resolve_opened_filter_selector("foo/", &root, &root, |_| false)
                .required("opened accepts bare dir"),
            OpenedSelector::Pattern("foo/...".to_owned())
        );
        assert_eq!(
            resolve_tracked_selector_patterns("*.rs", &root, &foo, |_| false)
                .required("tracked subdir wildcard"),
            vec!["foo/*.rs".to_owned()]
        );

        assert_eq!(
            OpenedSelector::Pattern("foo/*".to_owned()).scope_pathspec(),
            Some("foo".to_owned())
        );
        assert_eq!(
            OpenedSelector::Pattern("foo/sub/...".to_owned()).scope_pathspec(),
            Some("foo/sub".to_owned())
        );
        assert_eq!(
            OpenedSelector::Pattern("foo/sub/f*.rs".to_owned()).scope_pathspec(),
            Some("foo/sub".to_owned())
        );
        assert_eq!(
            OpenedSelector::Pattern("...".to_owned()).scope_pathspec(),
            None
        );
        assert_eq!(
            OpenedSelector::Pattern("*.rs".to_owned()).scope_pathspec(),
            None
        );
        assert_eq!(
            super::scope_pathspecs_for_selectors(&[
                OpenedSelector::Pattern("foo/*".to_owned()),
                OpenedSelector::Literal("bar/a.rs".to_owned()),
                OpenedSelector::Pattern("foo/...".to_owned()),
            ]),
            Some(vec!["foo".to_owned(), "bar/a.rs".to_owned()])
        );
        assert_eq!(
            super::scope_pathspecs_for_selectors(&[
                OpenedSelector::Pattern("foo/*".to_owned()),
                OpenedSelector::Pattern("*.rs".to_owned()),
            ]),
            None
        );

        assert!(OpenedSelector::Pattern("foo/*".to_owned()).is_direct_children_only());
        assert!(OpenedSelector::Pattern("*.rs".to_owned()).is_direct_children_only());
        assert!(!OpenedSelector::Pattern("foo/sub/...".to_owned()).is_direct_children_only());
        assert!(!OpenedSelector::Pattern("foo/*/bar.rs".to_owned()).is_direct_children_only());
        assert!(!OpenedSelector::Literal("foo/a.rs".to_owned()).is_direct_children_only());

        let _ = std::fs::remove_dir_all(&root);
    }
}

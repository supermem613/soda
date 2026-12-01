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

pub const COMMAND_PATH_POLICIES: [CommandPathPolicy; 53] = [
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
        command: &["change"],
        argument: "-b",
        family: PathPolicyFamily::Identifier,
    },
    CommandPathPolicy {
        command: &["change"],
        argument: "-a",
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
        argument: "-r",
        family: PathPolicyFamily::RepoWorktreePath,
    },
    CommandPathPolicy {
        command: &["sidequest"],
        argument: "-o",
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

#[derive(Debug)]
pub(crate) enum RepoRelativeLiteralError {
    Invalid(String),
    Failed(String),
}

pub(crate) fn repo_relative_literal_for_root(
    raw_path: &str,
    repo_root: &Path,
    requested_root: &Path,
) -> Result<String, RepoRelativeLiteralError> {
    let repo_root = repo_root.canonicalize().map_err(|error| {
        RepoRelativeLiteralError::Failed(format!("could not resolve repository root: {error}"))
    })?;
    let cwd = requested_root.canonicalize().map_err(|error| {
        RepoRelativeLiteralError::Failed(format!("could not resolve invocation directory: {error}"))
    })?;
    let normalized = raw_path.replace('\\', "/");
    let cleaned = normalized.strip_prefix("//depot/").unwrap_or(&normalized);
    let joined = cwd.join(cleaned);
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
    let relative = absolute.strip_prefix(&repo_root).map_err(|_| {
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
        assert_eq!(COMMAND_PATH_POLICIES.len(), 53);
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
        assert_eq!(COMMAND_PATH_POLICIES[52].command, ["shelf", "delete"]);
        assert_eq!(COMMAND_PATH_POLICIES[52].argument, "id");
        assert_eq!(COMMAND_PATH_POLICIES[52].family, PathPolicyFamily::ShelfId);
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
}

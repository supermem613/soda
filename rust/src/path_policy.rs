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

#[cfg(test)]
mod path_policy_tests {
    use super::{
        assert_concrete_repo_file_arg, classify_selector, invocation_working_dir,
        is_repo_file_set_selector, resolve_filesystem_artifact_path, resolve_repo_worktree_path,
        PathPolicyFamily, PathSelectorKind, PATH_POLICY_FAMILIES, PATH_POLICY_FAMILY_NAMES,
    };
    use crate::test_support::{Required, RequiredErr};
    use std::path::{Path, PathBuf};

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
